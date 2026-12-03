use std::{
    fs,
    io::{Cursor, Read, Write},
    net::TcpListener,
    sync::{Arc, Mutex},
    thread,
};

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64_STANDARD};
use chrono::Utc;
use docket_core::{
    AnalyzeScreenshotInput, DocketCore, DocketError, ModelProfileInput, ScreenshotConsent,
    UpdateScreenshotAnalysisInput, source_asset_marker,
};
use image::{DynamicImage, ImageFormat, Rgb, RgbImage};
use serde_json::{Value, json};
use tempfile::tempdir;

#[test]
fn source_assets_are_normalized_deduplicated_bounded_and_integrity_checked() {
    let directory = tempdir().expect("temporary Docket directory");
    let core = DocketCore::open(directory.path()).expect("open Docket");

    for (format, media_type) in [
        (ImageFormat::Png, "image/png"),
        (ImageFormat::Jpeg, "image/jpeg"),
        (ImageFormat::WebP, "image/webp"),
    ] {
        let asset = core
            .create_source_asset(encoded_image(8, 6, format), media_type, "clipboard")
            .expect("create supported screenshot asset");
        assert_eq!(asset.media_type, "image/png");
        assert!(asset.byte_length > 0);
    }

    let original = encoded_image(12, 9, ImageFormat::Png);
    let mut with_trailing_metadata = original.clone();
    with_trailing_metadata.extend_from_slice(b"private trailing metadata");
    let first = core
        .create_source_asset(with_trailing_metadata, "image/png", "clipboard")
        .expect("normalize screenshot");
    let duplicate = core
        .create_source_asset(original, "image/png", "clipboard")
        .expect("deduplicate normalized screenshot");
    assert_eq!(duplicate.id, first.id);

    let data_url = core
        .source_asset_data_url(&first.id)
        .expect("read data URL");
    let encoded = data_url
        .strip_prefix("data:image/png;base64,")
        .expect("normalized PNG data URL");
    let stored = BASE64_STANDARD.decode(encoded).expect("decode data URL");
    assert!(
        !stored
            .windows(b"private trailing metadata".len())
            .any(|window| window == b"private trailing metadata")
    );

    assert!(matches!(
        core.create_source_asset(
            encoded_image(2, 2, ImageFormat::Png),
            "image/jpeg",
            "clipboard"
        ),
        Err(DocketError::Validation(_))
    ));
    assert!(matches!(
        core.create_source_asset(
            encoded_image(12_001, 1, ImageFormat::Png),
            "image/png",
            "clipboard"
        ),
        Err(DocketError::Validation(_))
    ));

    let stored_path = directory
        .path()
        .join("assets")
        .join(format!("{}.png", first.sha256));
    #[cfg(unix)]
    {
        assert_eq!(
            fs::metadata(directory.path().join("assets"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
        assert_eq!(
            fs::metadata(&stored_path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    fs::write(stored_path, b"tampered").expect("tamper isolated test asset");
    assert!(matches!(
        core.source_asset(&first.id),
        Err(DocketError::Conflict(_))
    ));
}

#[cfg(unix)]
#[test]
fn source_asset_reads_reject_symlinks_even_when_target_bytes_match() {
    use std::os::unix::fs::symlink;

    let directory = tempdir().expect("temporary Docket directory");
    let core = DocketCore::open(directory.path()).expect("open Docket");
    let asset = core
        .create_source_asset(
            encoded_image(7, 5, ImageFormat::Png),
            "image/png",
            "clipboard",
        )
        .expect("create screenshot asset");
    let asset_path = directory
        .path()
        .join("assets")
        .join(format!("{}.png", asset.sha256));
    let outside_path = directory.path().join("outside-asset.png");
    fs::rename(&asset_path, &outside_path).expect("move matching bytes outside asset root");
    symlink(&outside_path, &asset_path).expect("replace asset with symlink");

    assert!(matches!(
        core.source_asset(&asset.id),
        Err(DocketError::Conflict(_))
    ));
    assert!(matches!(
        core.source_asset_data_url(&asset.id),
        Err(DocketError::Conflict(_))
    ));
}

#[test]
fn chatgpt_vision_scope_changes_for_different_account_ids_with_the_same_label() {
    let directory = tempdir().expect("temporary Docket directory");
    let core = DocketCore::open(directory.path()).expect("open Docket");
    let profile = core
        .save_model_profile(&chatgpt_profile_input())
        .expect("save ChatGPT vision profile");
    assert_eq!(profile.vision.status, "unverified");

    let connection = rusqlite::Connection::open(core.db_path()).expect("open Docket database");
    for connection_id in ["openai_chatgpt", "openai_chatgpt_dev"] {
        connection
            .execute(
                "INSERT INTO auth_connections
                 (id, state, account_id, account_label, expires_at, updated_at)
                 VALUES (?1, 'connected', 'account-a', 'Same Person', NULL, ?2)
                 ON CONFLICT(id) DO UPDATE SET
                   state = excluded.state,
                   account_id = excluded.account_id,
                   account_label = excluded.account_label,
                   updated_at = excluded.updated_at",
                rusqlite::params![connection_id, Utc::now().to_rfc3339()],
            )
            .expect("connect first test account");
    }
    let first_account = core
        .get_model_profile(&profile.id)
        .expect("load first account scope");
    assert_eq!(
        first_account.vision.account_label.as_deref(),
        Some("Same Person")
    );
    let first_fingerprint = first_account.vision.profile_fingerprint.clone();
    connection
        .execute(
            "UPDATE model_profiles
             SET vision_verified_fingerprint = ?2, vision_verified_at = ?3
             WHERE id = ?1",
            rusqlite::params![profile.id, first_fingerprint, Utc::now().to_rfc3339()],
        )
        .expect("persist first account verification");
    assert_eq!(
        core.get_model_profile(&profile.id)
            .expect("load verified first account")
            .vision
            .status,
        "verified"
    );

    connection
        .execute(
            "UPDATE auth_connections
             SET account_id = 'account-b', account_label = 'Same Person', updated_at = ?1
             WHERE id IN ('openai_chatgpt', 'openai_chatgpt_dev')",
            [Utc::now().to_rfc3339()],
        )
        .expect("reconnect a different account with the same label");
    let second_account = core
        .get_model_profile(&profile.id)
        .expect("load second account scope");
    assert_eq!(
        second_account.vision.account_label.as_deref(),
        Some("Same Person")
    );
    assert_ne!(second_account.vision.profile_fingerprint, first_fingerprint);
    assert_eq!(second_account.vision.status, "unverified");
    assert!(second_account.vision.verified_at.is_none());
}

#[tokio::test]
async fn verified_vision_analysis_is_consent_scoped_reviewable_searchable_and_portable() {
    let directory = tempdir().expect("temporary Docket directory");
    let export_root = tempdir().expect("temporary export directory");
    let import_directory = tempdir().expect("temporary import Docket directory");
    let responses = vec![
        json!({"primaryColor": "blue"}),
        json!({
            "caption": "Invoice screenshot",
            "description": "A billing page showing a paid invoice.",
            "extractedText": "Invoice 1042 paid",
            "searchTerms": ["invoice", "billing", "paid"]
        }),
        Value::String("not-json".into()),
    ];
    let (address, requests, server) = spawn_model_server(responses);
    let core = DocketCore::open(directory.path()).expect("open Docket");
    let profile = core
        .save_model_profile(&profile_input(
            &format!("http://{address}/v1"),
            None,
            "vision-model",
        ))
        .expect("save vision profile");
    assert_eq!(profile.vision.status, "unverified");

    let verified = core
        .verify_vision_profile(&profile.id)
        .await
        .expect("verify vision profile");
    assert_eq!(verified.status, "verified");
    assert_eq!(verified.locality, "local");
    assert!(verified.verified_at.is_some());

    let same_transport_profile = core
        .save_model_profile(&profile_input(
            &format!("http://{address}/v1"),
            None,
            "vision-model",
        ))
        .expect("save second profile");
    assert_ne!(
        same_transport_profile.vision.profile_fingerprint,
        verified.profile_fingerprint
    );

    let asset = core
        .create_source_asset(
            encoded_image(18, 12, ImageFormat::Png),
            "image/png",
            "clipboard",
        )
        .expect("create source asset");
    let consent = ScreenshotConsent {
        granted: true,
        profile_fingerprint: verified.profile_fingerprint.clone(),
        granted_at: Utc::now().to_rfc3339(),
    };
    let mut input = AnalyzeScreenshotInput {
        asset_id: asset.id.clone(),
        profile_id: profile.id.clone(),
        note_id: None,
        base_revision: None,
        surrounding_text: None,
        consent,
    };
    input.consent.granted = false;
    assert!(matches!(
        core.analyze_screenshot(&input).await,
        Err(DocketError::Validation(_))
    ));
    input.consent.granted = true;
    input.consent.profile_fingerprint = same_transport_profile.vision.profile_fingerprint.clone();
    assert!(matches!(
        core.analyze_screenshot(&input).await,
        Err(DocketError::Conflict(_))
    ));
    input.consent.profile_fingerprint = verified.profile_fingerprint.clone();
    input.surrounding_text = Some("do not send this note text".into());
    assert!(matches!(
        core.analyze_screenshot(&input).await,
        Err(DocketError::Validation(_))
    ));
    input.surrounding_text = None;

    let analysis = core
        .analyze_screenshot(&input)
        .await
        .expect("analyze screenshot");
    assert_eq!(analysis.caption, "Invoice screenshot");
    assert_eq!(analysis.ocr_text, "Invoice 1042 paid");
    assert_eq!(
        analysis.model.profile_fingerprint,
        verified.profile_fingerprint
    );

    let marker = source_asset_marker(&asset.id, &analysis.caption, Some(&analysis.id))
        .expect("format screenshot marker");
    let note = core
        .create_note("Receipts", &marker, "user", "desktop", "screenshot paste")
        .expect("commit screenshot marker");
    let accepted = core
        .screenshot_analysis(&analysis.id)
        .expect("reload accepted analysis");
    assert!(accepted.accepted_at.is_some());
    assert_eq!(
        core.search("Invoice 1042", 10).expect("search OCR")[0].note_id,
        note.note.summary.id
    );
    let first_acceptance: (String, i64) = rusqlite::Connection::open(core.db_path())
        .expect("inspect first acceptance")
        .query_row(
            "SELECT accepted_note_id, accepted_revision FROM screenshot_analyses WHERE id = ?1",
            [&analysis.id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("first acceptance provenance");
    let note = core
        .update_note(
            &note.note.summary.id,
            &note.note.summary.title,
            &format!("{marker}\n"),
            note.note.summary.revision,
            "user",
            "desktop",
            "save unchanged screenshot marker",
        )
        .expect("save unchanged marker");
    let repeated_acceptance: (String, i64) = rusqlite::Connection::open(core.db_path())
        .expect("inspect repeated acceptance")
        .query_row(
            "SELECT accepted_note_id, accepted_revision FROM screenshot_analyses WHERE id = ?1",
            [&analysis.id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("repeated acceptance provenance");
    assert_eq!(repeated_acceptance, first_acceptance);
    assert!(matches!(
        core.create_note(
            "Invalid copied analysis",
            &marker,
            "user",
            "desktop",
            "copy accepted marker"
        ),
        Err(DocketError::Conflict(_))
    ));

    let fork = core
        .update_screenshot_analysis(&UpdateScreenshotAnalysisInput {
            analysis_id: analysis.id.clone(),
            caption: "Edited invoice".into(),
            description: "Edited durable description".into(),
            ocr_text: "Invoice 1042 paid in full".into(),
        })
        .expect("fork accepted analysis");
    assert_ne!(fork.id, analysis.id);
    assert!(fork.accepted_at.is_none());
    assert!(
        core.screenshot_analysis(&analysis.id)
            .expect("original accepted analysis")
            .accepted_at
            .is_some()
    );

    let fork_marker =
        source_asset_marker(&asset.id, &fork.caption, Some(&fork.id)).expect("format fork marker");
    let note = core
        .update_note(
            &note.note.summary.id,
            &note.note.summary.title,
            &fork_marker,
            note.note.summary.revision,
            "user",
            "desktop",
            "accept edited screenshot details",
        )
        .expect("commit fork marker");
    assert!(
        core.screenshot_analysis(&fork.id)
            .expect("accepted fork")
            .accepted_at
            .is_some()
    );
    assert_eq!(note.note.summary.revision, 3);

    let exported = core
        .export_workspace(export_root.path())
        .expect("export workspace with assets");
    let export_directory = std::path::PathBuf::from(exported.directory);
    let markdown_path = fs::read_dir(&export_directory)
        .expect("list export")
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .find(|path| path.extension().and_then(|value| value.to_str()) == Some("md"))
        .expect("exported Markdown");
    let exported_markdown = fs::read_to_string(&markdown_path).expect("read exported Markdown");
    assert!(!exported_markdown.contains("docket-asset://"));
    assert!(exported_markdown.contains("assets/"));
    assert!(
        export_directory
            .join("assets")
            .join(format!("{}.png", asset.sha256))
            .exists()
    );
    let manifest: Value = serde_json::from_slice(
        &fs::read(export_directory.join("docket-export.json")).expect("read manifest"),
    )
    .expect("parse manifest");
    assert_eq!(manifest["sourceAssets"].as_array().map(Vec::len), Some(1));
    assert_eq!(
        manifest["screenshotAnalyses"].as_array().map(Vec::len),
        Some(1)
    );

    let imported_core = DocketCore::open(import_directory.path()).expect("open import Docket");
    let imported = imported_core
        .import_markdown(&[markdown_path], "user", "desktop")
        .expect("import exported Markdown and relative asset");
    let imported_note = imported_core
        .get_note(&imported.note_ids[0])
        .expect("read imported note");
    assert!(imported_note.note.body.contains("docket-asset://asset_"));
    assert!(!imported_note.note.body.contains("docket-analysis:"));

    assert!(matches!(
        core.verify_vision_profile(&profile.id).await,
        Err(DocketError::Model(_))
    ));
    let failed_verification = core
        .get_model_profile(&profile.id)
        .expect("reload failed verification");
    assert_eq!(failed_verification.vision.status, "unverified");
    assert!(failed_verification.vision.verified_at.is_none());

    server.join().expect("join model server");
    let requests = requests.lock().expect("model requests");
    assert_eq!(requests.len(), 3);
    for request in requests.iter() {
        let content = request["messages"][1]["content"]
            .as_array()
            .expect("multimodal content array");
        assert_eq!(content[1]["type"], "image_url");
        assert_eq!(request["response_format"]["type"], "json_schema");
        assert!(
            content[1]["image_url"]["url"]
                .as_str()
                .is_some_and(|url| url.starts_with("data:image/png;base64,"))
        );
        assert!(!request.to_string().contains("do not send this note text"));
    }
    drop(requests);

    let changed = core
        .save_model_profile(&profile_input(
            &format!("http://{address}/v1"),
            Some(profile.id),
            "different-model",
        ))
        .expect("change verified profile model");
    assert_eq!(changed.vision.status, "unverified");
    assert!(changed.vision.verified_at.is_none());
}

#[test]
fn note_asset_markers_fail_closed_for_unknown_or_malformed_internal_references() {
    let directory = tempdir().expect("temporary Docket directory");
    let core = DocketCore::open(directory.path()).expect("open Docket");
    let asset = core
        .create_source_asset(
            encoded_image(3, 3, ImageFormat::Png),
            "image/png",
            "clipboard",
        )
        .expect("create image-only asset");
    let marker =
        source_asset_marker(&asset.id, "Image only", None).expect("format image-only marker");
    let note = core
        .create_note("Image only", &marker, "user", "desktop", "test")
        .expect("commit image-only marker");
    let connection = rusqlite::Connection::open(core.db_path()).expect("inspect note assets");
    let association: (String, Option<String>) = connection
        .query_row(
            "SELECT asset_id, analysis_id FROM note_assets WHERE note_id = ?1",
            [&note.note.summary.id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("image-only note asset association");
    assert_eq!(association, (asset.id, None));
    assert!(matches!(
        core.create_note(
            "Unknown",
            "![x](docket-asset://asset_missing)",
            "user",
            "desktop",
            "test"
        ),
        Err(DocketError::Validation(_))
    ));
    assert!(matches!(
        core.create_note(
            "Malformed",
            "docket-asset://asset_missing",
            "user",
            "desktop",
            "test"
        ),
        Err(DocketError::Validation(_))
    ));
}

fn profile_input(base_url: &str, id: Option<String>, model: &str) -> ModelProfileInput {
    ModelProfileInput {
        id,
        name: "Vision profile".into(),
        provider_kind: "openai_compatible".into(),
        base_url: base_url.into(),
        model: model.into(),
        effort: "high".into(),
        api_key_env: None,
        api_key: None,
        clear_api_key: false,
        temperature: 0.2,
        max_tokens: 1_024,
        json_mode: false,
        is_default: false,
        system_prompt: None,
        custom_headers: json!({}),
    }
}

fn chatgpt_profile_input() -> ModelProfileInput {
    ModelProfileInput {
        id: None,
        name: "ChatGPT vision profile".into(),
        provider_kind: "openai_chatgpt".into(),
        base_url: String::new(),
        model: "gpt-5.4".into(),
        effort: "high".into(),
        api_key_env: None,
        api_key: None,
        clear_api_key: false,
        temperature: 0.2,
        max_tokens: 1_024,
        json_mode: true,
        is_default: false,
        system_prompt: None,
        custom_headers: json!({}),
    }
}

fn encoded_image(width: u32, height: u32, format: ImageFormat) -> Vec<u8> {
    let image = RgbImage::from_pixel(width, height, Rgb([42, 93, 176]));
    let mut cursor = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(image)
        .write_to(&mut cursor, format)
        .expect("encode test image");
    cursor.into_inner()
}

fn spawn_model_server(
    responses: Vec<Value>,
) -> (
    std::net::SocketAddr,
    Arc<Mutex<Vec<Value>>>,
    thread::JoinHandle<()>,
) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind model server");
    let address = listener.local_addr().expect("model server address");
    let requests = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&requests);
    let server = thread::spawn(move || {
        for response_content in responses {
            let (mut stream, _) = listener.accept().expect("accept model request");
            let request = read_http_request(&mut stream);
            let header_end = request
                .windows(4)
                .position(|window| window == b"\r\n\r\n")
                .expect("HTTP request headers");
            let request_body: Value =
                serde_json::from_slice(&request[header_end + 4..]).expect("model request JSON");
            captured.lock().expect("capture request").push(request_body);
            let response_body = json!({
                "choices": [{"message": {"content": response_content.to_string()}}]
            })
            .to_string();
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                response_body.len(),
                response_body
            );
            stream
                .write_all(response.as_bytes())
                .expect("write model response");
        }
    });
    (address, requests, server)
}

fn read_http_request(stream: &mut std::net::TcpStream) -> Vec<u8> {
    let mut request = Vec::new();
    let mut buffer = [0_u8; 8_192];
    loop {
        let read = stream.read(&mut buffer).expect("read model request");
        if read == 0 {
            break;
        }
        request.extend_from_slice(&buffer[..read]);
        let Some(header_end) = request.windows(4).position(|window| window == b"\r\n\r\n") else {
            continue;
        };
        let headers = String::from_utf8_lossy(&request[..header_end]);
        let content_length = headers
            .lines()
            .find_map(|line| {
                line.to_ascii_lowercase()
                    .strip_prefix("content-length:")
                    .map(str::trim)
                    .and_then(|value| value.parse::<usize>().ok())
            })
            .unwrap_or(0);
        if request.len() >= header_end + 4 + content_length {
            break;
        }
    }
    request
}
