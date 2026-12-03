use std::{
    collections::BTreeSet,
    fs,
    io::{Cursor, Read, Write},
    path::Path,
    sync::LazyLock,
    time::Instant,
};

#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64_STANDARD};
use chrono::DateTime;
use image::{DynamicImage, ImageFormat, ImageReader, Limits, Rgb, RgbImage};
use regex::Regex;
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{
    AnalyzeScreenshotInput, DocketCore, DocketError, ModelProfile, ModelVisionCapability, Result,
    ScreenshotAnalysis, ScreenshotModelEvidence, SourceAsset, UpdateScreenshotAnalysisInput, id,
    now, profile_snapshot, secure_private_directory,
};

const MAX_ASSET_BYTES: usize = 20 * 1024 * 1024;
const MAX_IMAGE_DIMENSION: u32 = 12_000;
const MAX_IMAGE_PIXELS: u64 = 40_000_000;
const MAX_CAPTION_CHARS: usize = 160;
const MAX_DESCRIPTION_CHARS: usize = 1_200;
const MAX_OCR_CHARS: usize = 20_000;
const MAX_SEARCH_TERMS: usize = 24;

static ASSET_MARKER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"!\[((?:\\.|[^\]\r\n])*)\]\(docket-asset://([A-Za-z0-9_-]+)(?: "docket-analysis:([A-Za-z0-9_-]+)")?\)"#,
    )
    .expect("asset marker regex")
});
static INTERNAL_ASSET_URL_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"docket-asset://[^\s)\"']+"#).expect("internal asset URL regex"));
static RELATIVE_IMAGE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"!\[((?:\\.|[^\]\r\n])*)\]\((<?[^)\s>]+>?)(?:\s+\"[^\"\r\n]*\")?\)"#)
        .expect("relative Markdown image regex")
});

#[derive(Debug)]
struct StoredAsset {
    public: SourceAsset,
    width: u32,
    height: u32,
    relative_path: String,
}

#[derive(Debug)]
struct AssetMarker {
    caption: String,
    asset_id: String,
    analysis_id: Option<String>,
}

pub(crate) struct ExportScreenshotBundle {
    pub rewritten_bodies: Vec<String>,
    pub source_assets: Vec<Value>,
    pub screenshot_analyses: Vec<Value>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VisionProbeOutput {
    primary_color: String,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScreenshotOutput {
    caption: String,
    description: String,
    #[serde(default, alias = "ocrText")]
    extracted_text: String,
    #[serde(default)]
    search_terms: Vec<String>,
}

pub fn source_asset_marker(
    asset_id: &str,
    caption: &str,
    analysis_id: Option<&str>,
) -> Result<String> {
    validate_marker_id(asset_id, "asset")?;
    if let Some(analysis_id) = analysis_id {
        validate_marker_id(analysis_id, "analysis")?;
    }
    let caption = caption
        .trim()
        .replace('\\', "\\\\")
        .replace(']', "\\]")
        .replace(['\r', '\n'], " ");
    Ok(match analysis_id {
        Some(analysis_id) => {
            format!("![{caption}](docket-asset://{asset_id} \"docket-analysis:{analysis_id}\")")
        }
        None => format!("![{caption}](docket-asset://{asset_id})"),
    })
}

impl DocketCore {
    pub fn create_source_asset(
        &self,
        bytes: Vec<u8>,
        claimed_media_type: &str,
        origin: &str,
    ) -> Result<SourceAsset> {
        let origin = origin.trim();
        if origin.is_empty() || origin.chars().count() > 120 {
            return Err(DocketError::Validation(
                "Screenshot origin is required and limited to 120 characters".into(),
            ));
        }
        let validated = validate_image(&bytes, claimed_media_type)?;
        let bytes = validated.normalized_bytes;
        let sha256 = format!("{:x}", Sha256::digest(&bytes));
        let extension = extension_for_media_type(validated.media_type);
        let relative_path = format!("assets/{sha256}.{extension}");
        let created_at = now();

        let mut connection = self.connection()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(existing) = query_asset_by_hash(&transaction, &sha256)? {
            verify_asset_bytes(&self.data_dir, &existing)?;
            transaction.commit()?;
            return Ok(existing.public);
        }

        let assets_dir = canonical_asset_root(&self.data_dir, true)?;
        let final_path = assets_dir.join(format!("{sha256}.{extension}"));
        write_immutable_asset(&final_path, &bytes, &sha256)?;

        let asset_id = id("asset");
        transaction.execute(
            "INSERT INTO source_assets
             (id, workspace_id, sha256, media_type, byte_length, width, height, relative_path, origin, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                asset_id,
                crate::WORKSPACE_ID,
                sha256,
                validated.media_type,
                bytes.len() as i64,
                validated.width,
                validated.height,
                relative_path,
                origin,
                created_at
            ],
        )?;
        transaction.commit()?;
        self.source_asset(&asset_id)
    }

    pub fn source_asset(&self, asset_id: &str) -> Result<SourceAsset> {
        let connection = self.connection()?;
        let asset = query_asset(&connection, asset_id)?;
        verify_asset_bytes(&self.data_dir, &asset)?;
        Ok(asset.public)
    }

    pub fn source_asset_data_url(&self, asset_id: &str) -> Result<String> {
        let connection = self.connection()?;
        let asset = query_asset(&connection, asset_id)?;
        let bytes = verify_asset_bytes(&self.data_dir, &asset)?;
        Ok(format!(
            "data:{};base64,{}",
            asset.public.media_type,
            BASE64_STANDARD.encode(bytes)
        ))
    }

    pub fn screenshot_analysis(&self, analysis_id: &str) -> Result<ScreenshotAnalysis> {
        let connection = self.connection()?;
        let stored = connection
            .query_row(
                "SELECT asset_id, profile_id, result_json, profile_snapshot_json,
                        model_run_id, created_at, accepted_at
                 FROM screenshot_analyses WHERE id = ?1",
                [analysis_id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, Option<String>>(4)?,
                        row.get::<_, String>(5)?,
                        row.get::<_, Option<String>>(6)?,
                    ))
                },
            )
            .optional()?
            .ok_or_else(|| DocketError::NotFound(format!("screenshot analysis {analysis_id}")))?;
        let output: ScreenshotOutput = serde_json::from_str(&stored.2)?;
        let snapshot: Value = serde_json::from_str(&stored.3)?;
        let provider_kind = snapshot
            .get("providerKind")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string();
        let model = snapshot
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string();
        let profile_fingerprint = snapshot
            .pointer("/vision/profileFingerprint")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| {
                model_profile_fingerprint(
                    &provider_kind,
                    snapshot
                        .get("baseUrl")
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                    &model,
                )
            });
        let vision_verified_at = snapshot
            .pointer("/vision/verifiedAt")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        Ok(ScreenshotAnalysis {
            id: analysis_id.into(),
            asset_id: stored.0,
            profile_id: stored.1,
            caption: output.caption,
            description: output.description,
            ocr_text: output.extracted_text,
            search_terms: output.search_terms,
            model: ScreenshotModelEvidence {
                provider_kind,
                model,
                profile_fingerprint,
                profile_snapshot: snapshot,
                model_run_id: stored.4.unwrap_or_default(),
                vision_verified_at,
            },
            created_at: stored.5,
            accepted_at: stored.6,
        })
    }

    pub fn update_screenshot_analysis(
        &self,
        input: &UpdateScreenshotAnalysisInput,
    ) -> Result<ScreenshotAnalysis> {
        let analysis_id = input.analysis_id.trim();
        let mut connection = self.connection()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let stored: Option<(String, String)> = transaction
            .query_row(
                "SELECT status, result_json FROM screenshot_analyses WHERE id = ?1",
                [analysis_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let (status, result_json) = stored
            .ok_or_else(|| DocketError::NotFound(format!("screenshot analysis {analysis_id}")))?;
        let mut output: ScreenshotOutput = serde_json::from_str(&result_json)?;
        output.caption = truncate(input.caption.trim(), MAX_CAPTION_CHARS);
        if output.caption.is_empty() {
            output.caption = "Screenshot".into();
        }
        output.description = truncate(input.description.trim(), MAX_DESCRIPTION_CHARS);
        output.extracted_text = truncate(input.ocr_text.trim(), MAX_OCR_CHARS);
        let result_json = serde_json::to_string(&output)?;
        let result_id = if status == "proposed" {
            transaction.execute(
                "UPDATE screenshot_analyses SET result_json = ?2
                 WHERE id = ?1 AND status = 'proposed'",
                params![analysis_id, result_json],
            )?;
            analysis_id.to_string()
        } else if status == "accepted" {
            let fork_id = id("analysis");
            let created_at = now();
            let inserted = transaction.execute(
                "INSERT INTO screenshot_analyses
                 (id, workspace_id, asset_id, asset_sha256, profile_id, note_id, base_revision,
                  model_run_id, profile_snapshot_json, consent_json, result_json, status,
                  parent_analysis_id, created_at)
                 SELECT ?2, workspace_id, asset_id, asset_sha256, profile_id, note_id, base_revision,
                        model_run_id, profile_snapshot_json, consent_json, ?3, 'proposed', id, ?4
                 FROM screenshot_analyses WHERE id = ?1 AND status = 'accepted'",
                params![analysis_id, fork_id, result_json, created_at],
            )?;
            if inserted != 1 {
                return Err(DocketError::Conflict(
                    "Screenshot analysis changed while it was being edited".into(),
                ));
            }
            fork_id
        } else {
            return Err(DocketError::Conflict(format!(
                "Screenshot analysis {analysis_id} is {status}"
            )));
        };
        transaction.commit()?;
        self.screenshot_analysis(&result_id)
    }

    pub async fn verify_vision_profile(&self, profile_id: &str) -> Result<ModelVisionCapability> {
        let initial_profile = self.get_model_profile(profile_id)?;
        require_supported_vision_provider(&initial_profile)?;
        let credential = self.model_credential(&initial_profile).await?;
        let profile = self.get_model_profile(profile_id)?;
        require_supported_vision_provider(&profile)?;
        require_chatgpt_account_scope(self, &profile)?;
        let probe = vision_probe_png()?;
        let data_url = format!("data:image/png;base64,{}", BASE64_STANDARD.encode(probe));
        let started = Instant::now();
        let response = crate::model_adapter::request_image(
            &profile,
            credential,
            "Inspect the supplied test image. Return only JSON with primaryColor set to one of red, green, or blue.",
            "This is a Docket vision capability test using a generated non-user image. Return only the requested JSON.",
            &data_url,
            Some(vision_probe_schema()),
        )
        .await;
        let message = match response {
            Ok(text) => {
                let parsed: VisionProbeOutput = match parse_model_json(&text, "vision verification")
                {
                    Ok(parsed) => parsed,
                    Err(error) => {
                        let message = format!("Vision verification failed: {error}");
                        return self.fail_vision_verification(&profile, &message);
                    }
                };
                if !parsed.primary_color.trim().eq_ignore_ascii_case("blue") {
                    return self.fail_vision_verification(
                        &profile,
                        "The model accepted an image but did not identify the generated blue test image.",
                    );
                }
                format!(
                    "Vision verified with a generated test image in {} ms.",
                    started.elapsed().as_millis()
                )
            }
            Err(error) => {
                let message = format!("Vision verification failed: {error}");
                return self.fail_vision_verification(&profile, &message);
            }
        };
        let fingerprint = profile.vision.profile_fingerprint.clone();
        let verified_at = now();
        let connection = self.connection()?;
        let changed = connection.execute(
            "UPDATE model_profiles
             SET vision_verified_fingerprint = ?2, vision_verified_at = ?3,
                 vision_verification_message = ?4
             WHERE id = ?1 AND deleted_at IS NULL
               AND provider_kind = ?5 AND base_url = ?6 AND model = ?7 AND updated_at = ?8",
            params![
                profile.id,
                fingerprint,
                verified_at,
                message,
                profile.provider_kind,
                profile.base_url,
                profile.model,
                profile.updated_at
            ],
        )?;
        if changed != 1 {
            return Err(DocketError::Conflict(
                "The model profile changed while vision verification was running".into(),
            ));
        }
        Ok(self.get_model_profile(profile_id)?.vision)
    }

    pub async fn analyze_screenshot(
        &self,
        input: &AnalyzeScreenshotInput,
    ) -> Result<ScreenshotAnalysis> {
        let initial_profile = self.get_model_profile(input.profile_id.trim())?;
        require_supported_vision_provider(&initial_profile)?;
        let credential = self.model_credential(&initial_profile).await?;
        let profile = self.get_model_profile(input.profile_id.trim())?;
        require_supported_vision_provider(&profile)?;
        require_chatgpt_account_scope(self, &profile)?;
        if profile.vision.status != "verified" {
            return Err(DocketError::Validation(
                "Verify this exact model profile for vision before analyzing screenshots".into(),
            ));
        }
        validate_consent(input, &profile)?;
        let (note_id, base_revision) = validate_analysis_note(self, input)?;
        let surrounding_text = input.surrounding_text.as_deref().unwrap_or("").trim();
        if !surrounding_text.is_empty() {
            return Err(DocketError::Validation(
                "Screenshot analysis currently sends the image only; surroundingText is not supported"
                    .into(),
            ));
        }

        let connection = self.connection()?;
        let asset = query_asset(&connection, input.asset_id.trim())?;
        let bytes = verify_asset_bytes(&self.data_dir, &asset)?;
        drop(connection);
        let data_url = format!(
            "data:{};base64,{}",
            asset.public.media_type,
            BASE64_STANDARD.encode(bytes)
        );
        let prompt = "Analyze this screenshot for a private note. Describe only visible evidence. Transcribe visible text faithfully. Return JSON with caption, description, extractedText, and searchTerms fields.";
        let run_id = id("modelrun");
        let created_at = now();
        let started = Instant::now();
        let response = crate::model_adapter::request_image(
            &profile,
            credential,
            prompt,
            "Return only JSON matching the supplied schema. Do not infer private facts, identities, or hidden content. Use empty strings when text is unreadable.",
            &data_url,
            Some(screenshot_analysis_schema()),
        )
        .await;
        let latency_ms = started.elapsed().as_millis() as i64;
        let raw_text = match response {
            Ok(text) => text,
            Err(error) => {
                let _ = self.record_model_run(
                    &run_id,
                    &profile,
                    note_id.as_deref(),
                    "screenshot_analysis",
                    "failed",
                    Some(latency_ms),
                    Some(&error.to_string()),
                    &created_at,
                );
                return Err(error);
            }
        };
        let output: ScreenshotOutput = match parse_model_json(&raw_text, "screenshot analysis") {
            Ok(output) => normalize_screenshot_output(output),
            Err(error) => {
                let _ = self.record_model_run(
                    &run_id,
                    &profile,
                    note_id.as_deref(),
                    "screenshot_analysis",
                    "failed",
                    Some(latency_ms),
                    Some(&error.to_string()),
                    &created_at,
                );
                return Err(error);
            }
        };
        self.store_screenshot_analysis(
            &profile,
            &asset,
            input,
            note_id.as_deref(),
            base_revision,
            &run_id,
            latency_ms,
            &created_at,
            output,
        )
    }

    fn fail_vision_verification(
        &self,
        profile: &ModelProfile,
        message: &str,
    ) -> Result<ModelVisionCapability> {
        let connection = self.connection()?;
        connection.execute(
            "UPDATE model_profiles
             SET vision_verified_fingerprint = NULL, vision_verified_at = NULL,
                 vision_verification_message = ?2
             WHERE id = ?1 AND deleted_at IS NULL
               AND provider_kind = ?3 AND base_url = ?4 AND model = ?5 AND updated_at = ?6",
            params![
                profile.id,
                truncate(message, 1_000),
                profile.provider_kind,
                profile.base_url,
                profile.model,
                profile.updated_at
            ],
        )?;
        Err(DocketError::Model(message.into()))
    }

    #[allow(clippy::too_many_arguments)]
    fn store_screenshot_analysis(
        &self,
        profile: &ModelProfile,
        asset: &StoredAsset,
        input: &AnalyzeScreenshotInput,
        note_id: Option<&str>,
        base_revision: Option<i64>,
        run_id: &str,
        latency_ms: i64,
        created_at: &str,
        output: ScreenshotOutput,
    ) -> Result<ScreenshotAnalysis> {
        let mut connection = self.connection()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        #[allow(clippy::type_complexity)]
        let current_profile: Option<(
            String,
            String,
            String,
            String,
            Option<String>,
            String,
            String,
            Option<String>,
            Option<String>,
        )> = transaction
            .query_row(
                "SELECT provider_kind, base_url, model, credential_kind, api_key_env,
                        custom_headers_json, updated_at,
                        vision_verified_fingerprint, vision_verified_at
                 FROM model_profiles WHERE id = ?1 AND deleted_at IS NULL",
                [&profile.id],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                        row.get(7)?,
                        row.get(8)?,
                    ))
                },
            )
            .optional()?;
        let (
            provider_kind,
            base_url,
            model,
            credential_kind,
            api_key_env,
            custom_headers,
            profile_updated_at,
            verified_fingerprint,
            verified_at,
        ) = current_profile.ok_or_else(|| {
            DocketError::Conflict("The model profile was deleted during analysis".into())
        })?;
        let (account_id, account_label) = if provider_kind == crate::openai_chatgpt::PROVIDER_KIND {
            transaction
                .query_row(
                    "SELECT account_id, account_label
                     FROM auth_connections WHERE id = ?1 AND state = 'connected'",
                    [crate::OPENAI_CHATGPT_CONNECTION_ID],
                    |row| {
                        Ok((
                            row.get::<_, Option<String>>(0)?,
                            row.get::<_, Option<String>>(1)?,
                        ))
                    },
                )
                .optional()?
                .unwrap_or((None, None))
        } else {
            (None, None)
        };
        let custom_headers: Value = serde_json::from_str(&custom_headers)?;
        let current_vision = vision_capability(
            &profile.id,
            &provider_kind,
            &base_url,
            &model,
            &credential_kind,
            api_key_env.as_deref(),
            &custom_headers,
            &profile_updated_at,
            verified_fingerprint.as_deref(),
            verified_at,
            None,
            account_id,
            account_label,
        );
        let fingerprint = current_vision.profile_fingerprint.clone();
        if current_vision.status != "verified" || fingerprint != profile.vision.profile_fingerprint
        {
            return Err(DocketError::Conflict(
                "The model profile changed during screenshot analysis; verify it again".into(),
            ));
        }
        let verified_at = current_vision.verified_at.ok_or_else(|| {
            DocketError::Conflict("Vision verification was cleared during analysis".into())
        })?;
        if let (Some(note_id), Some(base_revision)) = (note_id, base_revision) {
            let current_revision: Option<i64> = transaction
                .query_row(
                    "SELECT revision FROM notes WHERE id = ?1 AND archived = 0",
                    [note_id],
                    |row| row.get(0),
                )
                .optional()?;
            if current_revision != Some(base_revision) {
                return Err(DocketError::Conflict(
                    "The target note changed during screenshot analysis".into(),
                ));
            }
        }

        let snapshot = profile_snapshot(profile);
        transaction.execute(
            "INSERT INTO model_runs
             (id, profile_id, note_id, source_object_id, purpose, status, latency_ms, error, profile_snapshot_json, created_at)
             VALUES (?1, ?2, ?3, ?4, 'screenshot_analysis', 'completed', ?5, NULL, ?6, ?7)",
            params![
                run_id,
                profile.id,
                note_id,
                asset.public.id,
                latency_ms,
                snapshot.to_string(),
                created_at
            ],
        )?;
        let analysis_id = id("analysis");
        let result_json = serde_json::to_string(&output)?;
        let consent_json = serde_json::to_string(&input.consent)?;
        transaction.execute(
            "INSERT INTO screenshot_analyses
             (id, workspace_id, asset_id, asset_sha256, profile_id, note_id, base_revision,
              model_run_id, profile_snapshot_json, consent_json, result_json, status, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 'proposed', ?12)",
            params![
                analysis_id,
                crate::WORKSPACE_ID,
                asset.public.id,
                asset.public.sha256,
                profile.id,
                note_id,
                base_revision,
                run_id,
                snapshot.to_string(),
                consent_json,
                result_json,
                created_at
            ],
        )?;
        transaction.commit()?;
        Ok(ScreenshotAnalysis {
            id: analysis_id,
            asset_id: asset.public.id.clone(),
            profile_id: profile.id.clone(),
            caption: output.caption,
            description: output.description,
            ocr_text: output.extracted_text,
            search_terms: output.search_terms,
            model: ScreenshotModelEvidence {
                provider_kind: profile.provider_kind.clone(),
                model: profile.model.clone(),
                profile_fingerprint: fingerprint,
                profile_snapshot: snapshot,
                model_run_id: run_id.into(),
                vision_verified_at: verified_at,
            },
            created_at: created_at.into(),
            accepted_at: None,
        })
    }
}

pub(crate) fn sync_note_assets(
    transaction: &Transaction<'_>,
    note_id: &str,
    body: &str,
    revision: i64,
    updated_at: &str,
) -> Result<()> {
    let markers = parse_asset_markers(body)?;
    transaction.execute("DELETE FROM note_assets WHERE note_id = ?1", [note_id])?;
    for marker in markers {
        let asset_exists: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM source_assets WHERE id = ?1)",
            [&marker.asset_id],
            |row| row.get(0),
        )?;
        if !asset_exists {
            return Err(DocketError::Validation(format!(
                "Note references unknown screenshot asset {}",
                marker.asset_id
            )));
        }
        if let Some(analysis_id) = marker.analysis_id.as_deref() {
            #[allow(clippy::type_complexity)]
            let analysis_state: Option<(
                String,
                Option<String>,
                Option<String>,
                Option<i64>,
                String,
            )> = transaction
                .query_row(
                    "SELECT asset_id, accepted_note_id, note_id, base_revision, status
                     FROM screenshot_analyses WHERE id = ?1",
                    [analysis_id],
                    |row| {
                        Ok((
                            row.get(0)?,
                            row.get(1)?,
                            row.get(2)?,
                            row.get(3)?,
                            row.get(4)?,
                        ))
                    },
                )
                .optional()?;
            match analysis_state {
                Some((asset_id, accepted_note_id, intended_note_id, base_revision, status))
                    if asset_id == marker.asset_id =>
                {
                    if accepted_note_id
                        .as_deref()
                        .is_some_and(|accepted_note_id| accepted_note_id != note_id)
                    {
                        return Err(DocketError::Conflict(format!(
                            "Screenshot analysis {analysis_id} was already accepted into another note"
                        )));
                    }
                    if status == "proposed"
                        && let Some(intended_note_id) = intended_note_id
                    {
                        if intended_note_id != note_id {
                            return Err(DocketError::Conflict(format!(
                                "Screenshot analysis {analysis_id} was created for another note"
                            )));
                        }
                        if base_revision != revision.checked_sub(1) {
                            return Err(DocketError::Conflict(format!(
                                "Screenshot analysis {analysis_id} is stale for this note revision"
                            )));
                        }
                    }
                }
                Some(_) => {
                    return Err(DocketError::Validation(format!(
                        "Screenshot analysis {analysis_id} belongs to a different asset"
                    )));
                }
                None => {
                    return Err(DocketError::Validation(format!(
                        "Note references unknown screenshot analysis {analysis_id}"
                    )));
                }
            }
        }
        transaction.execute(
            "INSERT INTO note_assets
             (note_id, asset_id, analysis_id, caption, revision, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                note_id,
                marker.asset_id,
                marker.analysis_id,
                marker.caption,
                revision,
                updated_at
            ],
        )?;
        if let Some(analysis_id) = marker.analysis_id {
            transaction.execute(
                "UPDATE screenshot_analyses
                 SET status = 'accepted',
                     accepted_note_id = COALESCE(accepted_note_id, ?2),
                     accepted_revision = COALESCE(accepted_revision, ?3),
                     accepted_at = COALESCE(accepted_at, ?4)
                 WHERE id = ?1",
                params![analysis_id, note_id, revision, updated_at],
            )?;
        }
    }
    Ok(())
}

pub(crate) fn searchable_note_body(transaction: &Transaction<'_>, body: &str) -> Result<String> {
    let mut searchable = body.to_string();
    for marker in parse_asset_markers(body)? {
        searchable.push('\n');
        searchable.push_str(&marker.caption);
        if let Some(analysis_id) = marker.analysis_id {
            let result_json: Option<String> = transaction
                .query_row(
                    "SELECT result_json FROM screenshot_analyses WHERE id = ?1",
                    [analysis_id],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(result_json) = result_json {
                let output: ScreenshotOutput = serde_json::from_str(&result_json)?;
                searchable.push('\n');
                searchable.push_str(&output.description);
                searchable.push('\n');
                searchable.push_str(&output.extracted_text);
                searchable.push('\n');
                searchable.push_str(&output.search_terms.join(" "));
            }
        }
    }
    Ok(searchable)
}

pub(crate) fn export_screenshot_bundle(
    core: &DocketCore,
    export_directory: &Path,
    bodies: &[String],
) -> Result<ExportScreenshotBundle> {
    let connection = core.connection()?;
    let mut assets = std::collections::BTreeMap::<String, (StoredAsset, String)>::new();
    let mut analysis_ids = BTreeSet::new();
    for body in bodies {
        for marker in parse_asset_markers(body)? {
            if !assets.contains_key(&marker.asset_id) {
                let asset = query_asset(&connection, &marker.asset_id)?;
                let bytes = verify_asset_bytes(&core.data_dir, &asset)?;
                let export_path = format!(
                    "assets/{}.{}",
                    asset.public.sha256,
                    extension_for_media_type(&asset.public.media_type)
                );
                let target = export_directory.join(&export_path);
                if let Some(parent) = target.parent() {
                    secure_private_directory(parent)?;
                }
                write_immutable_asset(&target, &bytes, &asset.public.sha256)?;
                assets.insert(marker.asset_id.clone(), (asset, export_path));
            }
            if let Some(analysis_id) = marker.analysis_id {
                analysis_ids.insert(analysis_id);
            }
        }
    }

    let rewritten_bodies = bodies
        .iter()
        .map(|body| {
            ASSET_MARKER_RE
                .replace_all(body, |captures: &regex::Captures<'_>| {
                    let asset_id = &captures[2];
                    let export_path = &assets[asset_id].1;
                    match captures.get(3) {
                        Some(analysis_id) => format!(
                            "![{}]({export_path} \"docket-analysis:{}\")",
                            &captures[1],
                            analysis_id.as_str()
                        ),
                        None => format!("![{}]({export_path})", &captures[1]),
                    }
                })
                .into_owned()
        })
        .collect();
    let source_assets = assets
        .values()
        .map(|(asset, export_path)| {
            json!({
                "id": asset.public.id,
                "mediaType": asset.public.media_type,
                "byteLength": asset.public.byte_length,
                "sha256": asset.public.sha256,
                "origin": asset.public.origin,
                "createdAt": asset.public.created_at,
                "width": asset.width,
                "height": asset.height,
                "exportPath": export_path,
            })
        })
        .collect();
    let mut screenshot_analyses = Vec::new();
    for analysis_id in analysis_ids {
        let analysis: Option<Value> = connection
            .query_row(
                "SELECT asset_id, asset_sha256, profile_id, note_id, base_revision, model_run_id,
                        profile_snapshot_json, consent_json, result_json, status,
                        accepted_note_id, accepted_revision, accepted_at, parent_analysis_id, created_at
                 FROM screenshot_analyses WHERE id = ?1",
                [&analysis_id],
                |row| {
                    let profile_snapshot: String = row.get(6)?;
                    let consent: String = row.get(7)?;
                    let result: String = row.get(8)?;
                    Ok(json!({
                        "id": analysis_id,
                        "assetId": row.get::<_, String>(0)?,
                        "assetSha256": row.get::<_, String>(1)?,
                        "profileId": row.get::<_, String>(2)?,
                        "noteId": row.get::<_, Option<String>>(3)?,
                        "baseRevision": row.get::<_, Option<i64>>(4)?,
                        "modelRunId": row.get::<_, Option<String>>(5)?,
                        "profileSnapshot": serde_json::from_str::<Value>(&profile_snapshot).unwrap_or(Value::Null),
                        "consent": serde_json::from_str::<Value>(&consent).unwrap_or(Value::Null),
                        "result": serde_json::from_str::<Value>(&result).unwrap_or(Value::Null),
                        "status": row.get::<_, String>(9)?,
                        "acceptedNoteId": row.get::<_, Option<String>>(10)?,
                        "acceptedRevision": row.get::<_, Option<i64>>(11)?,
                        "acceptedAt": row.get::<_, Option<String>>(12)?,
                        "parentAnalysisId": row.get::<_, Option<String>>(13)?,
                        "createdAt": row.get::<_, String>(14)?,
                    }))
                },
            )
            .optional()?;
        if let Some(analysis) = analysis {
            screenshot_analyses.push(analysis);
        }
    }
    Ok(ExportScreenshotBundle {
        rewritten_bodies,
        source_assets,
        screenshot_analyses,
    })
}

pub(crate) fn import_relative_assets(
    core: &DocketCore,
    markdown_path: &Path,
    body: &str,
) -> Result<String> {
    let Some(parent) = markdown_path.parent() else {
        return Ok(body.into());
    };
    let canonical_parent = match fs::canonicalize(parent) {
        Ok(path) => path,
        Err(_) => return Ok(body.into()),
    };
    let mut rewritten = String::with_capacity(body.len());
    let mut cursor = 0;
    for captures in RELATIVE_IMAGE_RE.captures_iter(body) {
        let full = captures.get(0).expect("full image capture");
        rewritten.push_str(&body[cursor..full.start()]);
        cursor = full.end();
        let raw_target = captures[2].trim_matches(['<', '>']);
        if raw_target.starts_with("docket-asset://")
            || raw_target.starts_with("data:")
            || raw_target.starts_with('#')
            || raw_target.contains("://")
            || Path::new(raw_target).is_absolute()
        {
            rewritten.push_str(full.as_str());
            continue;
        }
        let candidate = parent.join(raw_target);
        let Ok(canonical_candidate) = fs::canonicalize(&candidate) else {
            rewritten.push_str(full.as_str());
            continue;
        };
        if !canonical_candidate.starts_with(&canonical_parent) || !canonical_candidate.is_file() {
            rewritten.push_str(full.as_str());
            continue;
        }
        let Some(media_type) = media_type_for_path(&canonical_candidate) else {
            rewritten.push_str(full.as_str());
            continue;
        };
        if fs::metadata(&canonical_candidate)?.len() > MAX_ASSET_BYTES as u64 {
            return Err(DocketError::Validation(format!(
                "Referenced image {} exceeds the screenshot byte limit",
                canonical_candidate.display()
            )));
        }
        let bytes = fs::read(&canonical_candidate)?;
        let asset = core.create_source_asset(bytes, media_type, "markdown_import")?;
        let marker = source_asset_marker(&asset.id, &unescape_caption(&captures[1]), None)?;
        rewritten.push_str(&marker);
    }
    rewritten.push_str(&body[cursor..]);
    Ok(rewritten)
}

pub(crate) fn model_profile_fingerprint(
    provider_kind: &str,
    base_url: &str,
    model: &str,
) -> String {
    let mut hasher = Sha256::new();
    for value in [provider_kind.trim(), base_url.trim(), model.trim()] {
        hasher.update((value.len() as u64).to_le_bytes());
        hasher.update(value.as_bytes());
    }
    format!("{:x}", hasher.finalize())
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn vision_capability(
    profile_id: &str,
    provider_kind: &str,
    base_url: &str,
    model: &str,
    credential_kind: &str,
    api_key_env: Option<&str>,
    custom_headers: &Value,
    profile_updated_at: &str,
    stored_fingerprint: Option<&str>,
    verified_at: Option<String>,
    message: Option<String>,
    account_id: Option<String>,
    account_label: Option<String>,
) -> ModelVisionCapability {
    let profile_fingerprint = consent_profile_fingerprint(
        profile_id,
        provider_kind,
        base_url,
        model,
        credential_kind,
        api_key_env,
        custom_headers,
        profile_updated_at,
        account_id.as_deref(),
    );
    let supported = vision_provider_supported(provider_kind);
    let account_scoped = provider_kind != crate::openai_chatgpt::PROVIDER_KIND
        || account_id
            .as_deref()
            .is_some_and(|account_id| !account_id.trim().is_empty());
    let fingerprint_matches = stored_fingerprint == Some(profile_fingerprint.as_str());
    let verified = supported && account_scoped && fingerprint_matches && verified_at.is_some();
    let (locality, endpoint_label) = endpoint_evidence(provider_kind, base_url);
    ModelVisionCapability {
        status: if !supported {
            "unsupported"
        } else if verified {
            "verified"
        } else {
            "unverified"
        }
        .into(),
        profile_fingerprint,
        locality,
        endpoint_label,
        account_label,
        verified_at: verified.then_some(verified_at).flatten(),
        message: if !supported {
            Some("This provider adapter does not support screenshot input in this release.".into())
        } else if !account_scoped {
            Some("Reconnect ChatGPT so Docket can bind vision consent to the account ID.".into())
        } else if fingerprint_matches {
            message
        } else if stored_fingerprint.is_none() {
            message.or_else(|| {
                Some("Vision verification is required for this exact profile configuration.".into())
            })
        } else {
            Some("Vision verification is required for this exact profile configuration.".into())
        },
    }
}

#[allow(clippy::too_many_arguments)]
fn consent_profile_fingerprint(
    profile_id: &str,
    provider_kind: &str,
    base_url: &str,
    model: &str,
    credential_kind: &str,
    api_key_env: Option<&str>,
    custom_headers: &Value,
    profile_updated_at: &str,
    account_id: Option<&str>,
) -> String {
    let mut hasher = Sha256::new();
    for value in [
        profile_id.trim(),
        provider_kind.trim(),
        base_url.trim(),
        model.trim(),
        credential_kind.trim(),
        api_key_env.unwrap_or("").trim(),
        profile_updated_at.trim(),
    ] {
        hasher.update((value.len() as u64).to_le_bytes());
        hasher.update(value.as_bytes());
    }
    let custom_header_scope = custom_headers.to_string();
    hasher.update((custom_header_scope.len() as u64).to_le_bytes());
    hasher.update(custom_header_scope.as_bytes());
    if provider_kind == crate::openai_chatgpt::PROVIDER_KIND {
        let account_id = account_id.unwrap_or("unidentified-account").trim();
        hasher.update((account_id.len() as u64).to_le_bytes());
        hasher.update(account_id.as_bytes());
    }
    format!("{:x}", hasher.finalize())
}

fn validate_analysis_note(
    core: &DocketCore,
    input: &AnalyzeScreenshotInput,
) -> Result<(Option<String>, Option<i64>)> {
    match (input.note_id.as_deref(), input.base_revision) {
        (None, None) => Ok((None, None)),
        (Some(note_id), Some(base_revision)) if !note_id.trim().is_empty() => {
            let connection = core.connection()?;
            let state: Option<(i64, bool)> = connection
                .query_row(
                    "SELECT revision, archived FROM notes WHERE id = ?1",
                    [note_id.trim()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let (revision, archived) =
                state.ok_or_else(|| DocketError::NotFound(format!("note {}", note_id.trim())))?;
            if archived {
                return Err(DocketError::Conflict(
                    "An archived note cannot receive screenshot analysis".into(),
                ));
            }
            if revision != base_revision {
                return Err(DocketError::Conflict(format!(
                    "note {} is at revision {revision}, not {base_revision}",
                    note_id.trim()
                )));
            }
            Ok((Some(note_id.trim().into()), Some(base_revision)))
        }
        _ => Err(DocketError::Validation(
            "Screenshot analysis noteId and baseRevision must be supplied together".into(),
        )),
    }
}

fn validate_consent(input: &AnalyzeScreenshotInput, profile: &ModelProfile) -> Result<()> {
    if !input.consent.granted {
        return Err(DocketError::Validation(
            "Explicit consent is required before sending a screenshot to a model".into(),
        ));
    }
    if input.consent.profile_fingerprint != profile.vision.profile_fingerprint {
        return Err(DocketError::Conflict(
            "Consent was granted for a different model profile configuration".into(),
        ));
    }
    DateTime::parse_from_rfc3339(input.consent.granted_at.trim()).map_err(|_| {
        DocketError::Validation("Screenshot consent grantedAt must be an RFC 3339 timestamp".into())
    })?;
    Ok(())
}

fn parse_asset_markers(body: &str) -> Result<Vec<AssetMarker>> {
    let marker_spans = ASSET_MARKER_RE
        .find_iter(body)
        .map(|marker| marker.range())
        .collect::<Vec<_>>();
    for asset_url in INTERNAL_ASSET_URL_RE.find_iter(body) {
        if !marker_spans
            .iter()
            .any(|span| span.start <= asset_url.start() && asset_url.end() <= span.end)
        {
            return Err(DocketError::Validation(
                "Malformed docket-asset URL; use Docket's screenshot marker syntax".into(),
            ));
        }
    }
    let mut seen = BTreeSet::new();
    let mut markers = Vec::new();
    for captures in ASSET_MARKER_RE.captures_iter(body) {
        let asset_id = captures[2].to_string();
        if !seen.insert(asset_id.clone()) {
            return Err(DocketError::Validation(format!(
                "Screenshot asset {asset_id} appears more than once in one note"
            )));
        }
        markers.push(AssetMarker {
            caption: unescape_caption(&captures[1]),
            asset_id,
            analysis_id: captures.get(3).map(|value| value.as_str().to_string()),
        });
    }
    Ok(markers)
}

fn unescape_caption(value: &str) -> String {
    let mut result = String::with_capacity(value.len());
    let mut escaped = false;
    for character in value.chars() {
        if escaped {
            result.push(character);
            escaped = false;
        } else if character == '\\' {
            escaped = true;
        } else {
            result.push(character);
        }
    }
    if escaped {
        result.push('\\');
    }
    result
}

fn validate_marker_id(value: &str, kind: &str) -> Result<()> {
    if value.is_empty()
        || value.len() > 160
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    {
        return Err(DocketError::Validation(format!(
            "Invalid screenshot {kind} identifier"
        )));
    }
    Ok(())
}

struct ValidatedImage {
    media_type: &'static str,
    width: u32,
    height: u32,
    normalized_bytes: Vec<u8>,
}

fn validate_image(bytes: &[u8], claimed_media_type: &str) -> Result<ValidatedImage> {
    if bytes.is_empty() || bytes.len() > MAX_ASSET_BYTES {
        return Err(DocketError::Validation(format!(
            "Screenshot must be between 1 byte and {MAX_ASSET_BYTES} bytes"
        )));
    }
    let claimed_media_type = claimed_media_type.trim().to_ascii_lowercase();
    let claimed_format = match claimed_media_type.as_str() {
        "image/png" => ImageFormat::Png,
        "image/jpeg" => ImageFormat::Jpeg,
        "image/webp" => ImageFormat::WebP,
        _ => {
            return Err(DocketError::Validation(
                "Screenshots must be PNG, JPEG, or WebP".into(),
            ));
        }
    };
    let detected_format = image::guess_format(bytes)
        .map_err(|error| DocketError::Validation(format!("Invalid screenshot image: {error}")))?;
    if detected_format != claimed_format {
        return Err(DocketError::Validation(
            "Claimed screenshot media type does not match its bytes".into(),
        ));
    }
    let limits = image_limits();
    let mut dimensions_reader = ImageReader::with_format(Cursor::new(bytes), detected_format);
    dimensions_reader.limits(limits.clone());
    let (width, height) = dimensions_reader
        .into_dimensions()
        .map_err(|error| DocketError::Validation(format!("Invalid screenshot image: {error}")))?;
    if u64::from(width) * u64::from(height) > MAX_IMAGE_PIXELS {
        return Err(DocketError::Validation(format!(
            "Screenshot exceeds the {MAX_IMAGE_PIXELS} pixel limit"
        )));
    }
    let mut decode_reader = ImageReader::with_format(Cursor::new(bytes), detected_format);
    decode_reader.limits(limits);
    let decoded = decode_reader
        .decode()
        .map_err(|error| DocketError::Validation(format!("Invalid screenshot image: {error}")))?;
    let mut normalized = Cursor::new(Vec::new());
    decoded
        .write_to(&mut normalized, ImageFormat::Png)
        .map_err(|error| {
            DocketError::Validation(format!("Could not normalize screenshot image: {error}"))
        })?;
    let normalized_bytes = normalized.into_inner();
    if normalized_bytes.len() > MAX_ASSET_BYTES {
        return Err(DocketError::Validation(format!(
            "Normalized screenshot exceeds the {MAX_ASSET_BYTES} byte limit"
        )));
    }
    Ok(ValidatedImage {
        media_type: "image/png",
        width,
        height,
        normalized_bytes,
    })
}

fn image_limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_DIMENSION);
    limits.max_image_height = Some(MAX_IMAGE_DIMENSION);
    limits.max_alloc = Some(MAX_IMAGE_PIXELS * 4);
    limits
}

fn extension_for_media_type(media_type: &str) -> &'static str {
    match media_type {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/webp" => "webp",
        _ => unreachable!("media type was validated"),
    }
}

fn media_type_for_path(path: &Path) -> Option<&'static str> {
    match path
        .extension()
        .and_then(|extension| extension.to_str())?
        .to_ascii_lowercase()
        .as_str()
    {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        _ => None,
    }
}

fn query_asset(connection: &rusqlite::Connection, asset_id: &str) -> Result<StoredAsset> {
    connection
        .query_row(
            "SELECT id, media_type, byte_length, sha256, origin, created_at,
                    width, height, relative_path
             FROM source_assets WHERE id = ?1",
            [asset_id],
            asset_from_row,
        )
        .optional()?
        .ok_or_else(|| DocketError::NotFound(format!("source asset {asset_id}")))
}

fn query_asset_by_hash(transaction: &Transaction<'_>, sha256: &str) -> Result<Option<StoredAsset>> {
    transaction
        .query_row(
            "SELECT id, media_type, byte_length, sha256, origin, created_at,
                    width, height, relative_path
             FROM source_assets WHERE workspace_id = ?1 AND sha256 = ?2",
            params![crate::WORKSPACE_ID, sha256],
            asset_from_row,
        )
        .optional()
        .map_err(Into::into)
}

fn asset_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<StoredAsset> {
    Ok(StoredAsset {
        public: SourceAsset {
            id: row.get(0)?,
            media_type: row.get(1)?,
            byte_length: row.get(2)?,
            sha256: row.get(3)?,
            origin: row.get(4)?,
            created_at: row.get(5)?,
        },
        width: row.get::<_, i64>(6)? as u32,
        height: row.get::<_, i64>(7)? as u32,
        relative_path: row.get(8)?,
    })
}

fn verify_asset_bytes(data_dir: &Path, asset: &StoredAsset) -> Result<Vec<u8>> {
    let expected_relative_path = format!(
        "assets/{}.{}",
        asset.public.sha256,
        extension_for_media_type(&asset.public.media_type)
    );
    if asset.relative_path != expected_relative_path {
        return Err(DocketError::Conflict(format!(
            "Source asset {} has an invalid storage path",
            asset.public.id
        )));
    }
    let asset_root = canonical_asset_root(data_dir, false)
        .map_err(|_| asset_integrity_error(&asset.public.id))?;
    let path = data_dir.join(&expected_relative_path);
    let path_metadata =
        fs::symlink_metadata(&path).map_err(|_| asset_integrity_error(&asset.public.id))?;
    if path_metadata.file_type().is_symlink() || !path_metadata.is_file() {
        return Err(asset_integrity_error(&asset.public.id));
    }
    let canonical_path =
        fs::canonicalize(&path).map_err(|_| asset_integrity_error(&asset.public.id))?;
    if canonical_path.parent() != Some(asset_root.as_path())
        || !canonical_path.starts_with(&asset_root)
    {
        return Err(asset_integrity_error(&asset.public.id));
    }

    let mut file =
        fs::File::open(&canonical_path).map_err(|_| asset_integrity_error(&asset.public.id))?;
    let metadata = file
        .metadata()
        .map_err(|_| asset_integrity_error(&asset.public.id))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;

        if metadata.dev() != path_metadata.dev() || metadata.ino() != path_metadata.ino() {
            return Err(asset_integrity_error(&asset.public.id));
        }
    }
    if metadata.len() != asset.public.byte_length as u64 || metadata.len() > MAX_ASSET_BYTES as u64
    {
        return Err(asset_integrity_error(&asset.public.id));
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    (&mut file)
        .take(MAX_ASSET_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| asset_integrity_error(&asset.public.id))?;
    if bytes.len() as u64 != metadata.len() {
        return Err(asset_integrity_error(&asset.public.id));
    }
    let actual_hash = format!("{:x}", Sha256::digest(&bytes));
    if actual_hash != asset.public.sha256 {
        return Err(asset_integrity_error(&asset.public.id));
    }
    let validated = validate_image(&bytes, &asset.public.media_type)?;
    if validated.width != asset.width || validated.height != asset.height {
        return Err(asset_integrity_error(&asset.public.id));
    }
    Ok(bytes)
}

fn canonical_asset_root(data_dir: &Path, create: bool) -> Result<std::path::PathBuf> {
    let configured_root = data_dir.join("assets");
    let root_metadata = match fs::symlink_metadata(&configured_root) {
        Ok(metadata) => metadata,
        Err(error) if create && error.kind() == std::io::ErrorKind::NotFound => {
            secure_private_directory(&configured_root)?;
            fs::symlink_metadata(&configured_root)?
        }
        Err(error) => return Err(error.into()),
    };
    if root_metadata.file_type().is_symlink() || !root_metadata.is_dir() {
        return Err(DocketError::Conflict(
            "Source asset storage root is not a safe directory".into(),
        ));
    }
    secure_private_directory(&configured_root)?;

    let canonical_data_dir = fs::canonicalize(data_dir)?;
    let canonical_root = fs::canonicalize(&configured_root)?;
    if canonical_root.parent() != Some(canonical_data_dir.as_path())
        || !canonical_root.starts_with(&canonical_data_dir)
    {
        return Err(DocketError::Conflict(
            "Source asset storage root escapes the Docket data directory".into(),
        ));
    }
    Ok(canonical_root)
}

fn asset_integrity_error(asset_id: &str) -> DocketError {
    DocketError::Conflict(format!(
        "Source asset {asset_id} failed its integrity check"
    ))
}

fn write_immutable_asset(path: &Path, bytes: &[u8], expected_sha256: &str) -> Result<()> {
    if path.exists() {
        return verify_existing_immutable_file(path, expected_sha256);
    }
    let parent = path.parent().ok_or_else(|| {
        DocketError::Validation("Immutable asset path has no parent directory".into())
    })?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| DocketError::Validation("Immutable asset path is invalid".into()))?;
    let temporary = parent.join(format!(".{file_name}.{}.tmp", id("write")));
    let write_result = (|| -> Result<()> {
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        options
            .mode(crate::PRIVATE_FILE_MODE)
            .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW);
        let mut file = options.open(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        match fs::hard_link(&temporary, path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                verify_existing_immutable_file(path, expected_sha256)
            }
            Err(error) => Err(error.into()),
        }
    })();
    let _ = fs::remove_file(&temporary);
    write_result
}

fn verify_existing_immutable_file(path: &Path, expected_sha256: &str) -> Result<()> {
    let path_metadata = fs::symlink_metadata(path)?;
    if path_metadata.file_type().is_symlink() || !path_metadata.is_file() {
        return Err(DocketError::Conflict(format!(
            "An immutable asset path at {} is not a regular file",
            path.display()
        )));
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    options.custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW);
    let mut file = options.open(path)?;
    let metadata = file.metadata()?;
    #[cfg(unix)]
    file.set_permissions(fs::Permissions::from_mode(crate::PRIVATE_FILE_MODE))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;

        if metadata.dev() != path_metadata.dev() || metadata.ino() != path_metadata.ino() {
            return Err(DocketError::Conflict(format!(
                "An immutable asset path at {} changed while it was being checked",
                path.display()
            )));
        }
    }
    if metadata.len() > MAX_ASSET_BYTES as u64 {
        return Err(DocketError::Conflict(format!(
            "An immutable asset file at {} exceeds the asset byte limit",
            path.display()
        )));
    }
    let mut existing = Vec::with_capacity(metadata.len() as usize);
    (&mut file)
        .take(MAX_ASSET_BYTES as u64 + 1)
        .read_to_end(&mut existing)?;
    if existing.len() as u64 != metadata.len() {
        return Err(DocketError::Conflict(format!(
            "An immutable asset file at {} changed while it was being checked",
            path.display()
        )));
    }
    if format!("{:x}", Sha256::digest(&existing)) == expected_sha256 {
        Ok(())
    } else {
        Err(DocketError::Conflict(format!(
            "An immutable asset file already exists at {} with different bytes",
            path.display()
        )))
    }
}

fn vision_provider_supported(provider_kind: &str) -> bool {
    matches!(provider_kind, "openai_compatible" | "ollama")
        || provider_kind == crate::openai_chatgpt::PROVIDER_KIND
}

fn require_supported_vision_provider(profile: &ModelProfile) -> Result<()> {
    if vision_provider_supported(&profile.provider_kind) {
        Ok(())
    } else {
        Err(DocketError::Validation(format!(
            "Provider {} does not support screenshot input in this release",
            profile.provider_kind
        )))
    }
}

fn require_chatgpt_account_scope(core: &DocketCore, profile: &ModelProfile) -> Result<()> {
    if profile.provider_kind != crate::openai_chatgpt::PROVIDER_KIND {
        return Ok(());
    }
    let connection = core.connection()?;
    let account_id: Option<String> = connection
        .query_row(
            "SELECT account_id FROM auth_connections
             WHERE id = ?1 AND state = 'connected'",
            [crate::OPENAI_CHATGPT_CONNECTION_ID],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    if account_id
        .as_deref()
        .is_some_and(|id| !id.trim().is_empty())
    {
        Ok(())
    } else {
        Err(DocketError::Validation(
            "Reconnect ChatGPT so Docket can bind screenshot consent to the account ID.".into(),
        ))
    }
}

fn endpoint_evidence(provider_kind: &str, base_url: &str) -> (String, Option<String>) {
    if provider_kind == crate::openai_chatgpt::PROVIDER_KIND {
        return ("remote".into(), Some("ChatGPT".into()));
    }
    let Ok(url) = reqwest::Url::parse(base_url) else {
        return ("unknown".into(), None);
    };
    let host = url.host_str().unwrap_or_default();
    let locality = if host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|address| address.is_loopback())
    {
        "local"
    } else {
        "remote"
    };
    let label = match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_string(),
    };
    (locality.into(), (!label.is_empty()).then_some(label))
}

fn vision_probe_png() -> Result<Vec<u8>> {
    let image = RgbImage::from_pixel(24, 24, Rgb([24, 92, 214]));
    let mut cursor = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(image)
        .write_to(&mut cursor, ImageFormat::Png)
        .map_err(|error| {
            DocketError::Validation(format!("Could not create vision probe: {error}"))
        })?;
    Ok(cursor.into_inner())
}

fn vision_probe_schema() -> Value {
    json!({
        "type": "json_schema",
        "name": "docket_vision_probe",
        "strict": true,
        "schema": {
            "type": "object",
            "additionalProperties": false,
            "required": ["primaryColor"],
            "properties": {
                "primaryColor": {"type": "string", "enum": ["red", "green", "blue"]}
            }
        }
    })
}

fn screenshot_analysis_schema() -> Value {
    json!({
        "type": "json_schema",
        "name": "docket_screenshot_analysis",
        "strict": true,
        "schema": {
            "type": "object",
            "additionalProperties": false,
            "required": ["caption", "description", "extractedText", "searchTerms"],
            "properties": {
                "caption": {"type": "string", "maxLength": MAX_CAPTION_CHARS},
                "description": {"type": "string", "maxLength": MAX_DESCRIPTION_CHARS},
                "extractedText": {"type": "string", "maxLength": MAX_OCR_CHARS},
                "searchTerms": {
                    "type": "array",
                    "maxItems": MAX_SEARCH_TERMS,
                    "items": {"type": "string"}
                }
            }
        }
    })
}

fn parse_model_json<T: for<'de> Deserialize<'de>>(content: &str, purpose: &str) -> Result<T> {
    let trimmed = content.trim();
    let without_prefix = trimmed
        .strip_prefix("```json")
        .or_else(|| trimmed.strip_prefix("```"))
        .unwrap_or(trimmed);
    let without_fence = without_prefix
        .strip_suffix("```")
        .unwrap_or(without_prefix)
        .trim();
    let json_slice = match (without_fence.find('{'), without_fence.rfind('}')) {
        (Some(start), Some(end)) if start <= end => &without_fence[start..=end],
        _ => without_fence,
    };
    serde_json::from_str(json_slice).map_err(|error| {
        DocketError::Model(format!("Model returned invalid {purpose} JSON: {error}"))
    })
}

fn normalize_screenshot_output(mut output: ScreenshotOutput) -> ScreenshotOutput {
    output.caption = truncate(
        &output
            .caption
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" "),
        MAX_CAPTION_CHARS,
    );
    if output.caption.is_empty() {
        output.caption = "Screenshot".into();
    }
    output.description = truncate(output.description.trim(), MAX_DESCRIPTION_CHARS);
    output.extracted_text = truncate(output.extracted_text.trim(), MAX_OCR_CHARS);
    let mut seen = BTreeSet::new();
    output.search_terms = output
        .search_terms
        .into_iter()
        .map(|term| truncate(term.trim(), 120))
        .filter(|term| !term.is_empty())
        .filter(|term| seen.insert(term.to_ascii_lowercase()))
        .take(MAX_SEARCH_TERMS)
        .collect();
    output
}

fn truncate(value: &str, max_chars: usize) -> String {
    value.chars().take(max_chars).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screenshot_output_is_single_line_and_bounded_at_the_core_boundary() {
        let output = normalize_screenshot_output(ScreenshotOutput {
            caption: format!("first line\n{}", "x".repeat(MAX_CAPTION_CHARS + 20)),
            description: "d".repeat(MAX_DESCRIPTION_CHARS + 20),
            extracted_text: "o".repeat(MAX_OCR_CHARS + 20),
            search_terms: Vec::new(),
        });

        assert!(!output.caption.contains('\r'));
        assert!(!output.caption.contains('\n'));
        assert_eq!(output.caption.chars().count(), MAX_CAPTION_CHARS);
        assert_eq!(output.description.chars().count(), MAX_DESCRIPTION_CHARS);
        assert_eq!(output.extracted_text.chars().count(), MAX_OCR_CHARS);
    }
}
