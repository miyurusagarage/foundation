# Docket native screenshot paste with vision

Status: implemented and verified MVP contract
Scope: Docket Notes
Date: 2026-08-04

## Product decision

A pasted screenshot is note content, not an Inbox item or a detached capture.
In **Edit**, Docket inserts it at the active caret, stores an owned local copy,
and renders an inline screenshot block. The current note is the default
destination.

Vision is optional. Docket asks for explicit consent for an exact, verified
model profile before sending the image. The result is an editable caption,
description, and text extraction inside the same block. The user may keep the
image without vision, keep the reviewed details here, or put an unsaved block
into a locally suggested note.

The normal note Save action is the acceptance boundary. There is no independent
AI save and no automatic filing.

## Day-one flow

1. The user puts the caret in a note line in **Edit** and pastes one PNG or JPEG.
2. Docket inserts a `docket-pending://` marker at that exact caret before async
   work starts. The inline block says that the image is being saved locally.
3. The backend decodes the image, enforces limits, removes source metadata by
   normalizing it to PNG, hashes the normalized bytes, and atomically publishes
   an immutable Docket-owned asset.
4. The pending marker becomes an image-only `docket-asset://` marker. Normal
   note save is available from this point even if vision is skipped or fails.
5. The block asks the user to choose a vision profile. An unverified profile
   must pass a generated-image capability probe first.
6. The user chooses **Analyze once**, **Always allow this profile**, or **Not
   now / Add details manually**. No model request happens before this choice.
7. A valid model result appears as editable Caption, Description, and Extracted
   text fields with an **AI draft** label.
8. Local Docket search produces related-note suggestions from the returned
   caption, description, and search terms. Candidate notes are never sent to the
   vision model.
9. **Keep here** serializes the reviewed details at the current cursor. Choosing
   a suggestion appends the unsaved block to that note with a revision check and
   removes it from the current draft only after the destination save succeeds.
10. The normal note Save action creates the canonical revision.

## Editor modes

### Edit

Edit is the native paste surface. It renders the image, storage and analysis
status, consent controls, editable fields, local destination suggestions, retry,
and remove actions inline with the rest of the note.

Only a paste handled by an active editable line is intercepted. Text-only paste
keeps the existing behavior. Image paste in Source, Read, tables, or outside the
note body is not part of this MVP.

### Source

Source exposes the canonical Markdown. It does not render the screenshot block
or intercept image paste. This is deliberate: Source remains the literal note
representation.

### Read

Read resolves the owned asset and renders the saved caption, description, and
optional extracted text without edit controls.

## Canonical note representation

An image can be saved without model analysis:

```md
![Screenshot — Aug 4, 2026, 14:20](docket-asset://ASSET_ID)
```

Reviewed model details add an immutable analysis reference:

```md
![Invoice screen](docket-asset://ASSET_ID "docket-analysis:ANALYSIS_ID")
```

Readable user-reviewed fields immediately follow the marker in a Docket-owned
range. Model-backed details use the analysis ID:

````md
<!-- docket-analysis:ANALYSIS_ID:details:start -->
A billing page showing invoice 1042 as paid.

**Extracted text**

```text
Invoice 1042
Paid
```
<!-- docket-analysis:ANALYSIS_ID:details:end -->
````

Manual details use the same readable shape without inventing an analysis:

```md
![Manual caption](docket-asset://ASSET_ID)

<!-- docket-asset:ASSET_ID:details:start -->
User-written description.
<!-- docket-asset:ASSET_ID:details:end -->
```

The serializer chooses an OCR fence longer than any backtick run in the OCR
text. Caption, description, and OCR are length-limited and the owned-range end
sentinel is escaped if it appears in user text.

Rules:

- asset and analysis IDs are opaque Docket IDs, not paths or remote URLs;
- only known asset records may be referenced by a saved note;
- an analysis reference must exist and belong to the same asset;
- the first saved note to accept an analysis owns that analysis ID;
- another note cannot later claim the same accepted analysis ID;
- later saves do not rewrite the analysis's first accepted note, revision, or
  timestamp;
- an image-only asset may be referenced without an analysis;
- changed pixels create a different content hash; identical normalized bytes
  reuse the immutable asset;
- the same asset cannot appear twice in one note in this MVP. A second paste is
  removed with an explicit message until markers have stable occurrence IDs.

## Inline block states

| State | Inline behavior | Save behavior |
| --- | --- | --- |
| `staging` | Placeholder and local-save progress | Save is paused to prevent a pending URI entering a revision |
| `consent-needed` | Preview, profile selection, verify, analyze, or manual details | Image-only save is allowed |
| `analyzing` | A generated non-user verification probe or the screenshot request is in flight, with explicit progress copy | Image-only save is allowed |
| `suggested` | Editable AI draft and local destinations | Details enter the body only after **Keep here** or a destination choice |
| `accepted` | Reviewed or manual fields are ordinary note content | Normal revision-checked save |
| `failed` | Image remains with error, retry, manual-details, and remove actions | Image-only save remains available after local staging succeeded |

Vision completion never writes a saved revision. It only updates the live block;
the user still has to insert the details and save the note.

## Owned asset boundary

The backend, not the browser, owns canonical image bytes.

- accepted input: PNG, JPEG, or WebP at the core boundary; the paste UI accepts
  PNG and JPEG;
- maximum encoded input: 20 MiB;
- maximum dimension: 12,000 pixels on either side;
- maximum decoded area: 40 megapixels;
- output: normalized PNG with source metadata removed;
- identity: SHA-256 of normalized bytes;
- path: generated below Docket's asset directory, never derived from clipboard
  metadata;
- publication: write a temporary contained file, sync it, and atomically
  publish the immutable hash path;
- read: recheck the database record, contained path, byte hash, and image decode
  before producing a preview or model payload.

The note never stores a blob URL, base64 image, external URL, or original file
path. A browser data URL exists only as a render transport after the backend has
validated the owned asset.

## Vision capability and consent

Docket does not infer vision support from a model name.

**Verify vision support** sends a small generated blue PNG and requires a valid
structured response identifying blue. A profile becomes verified only after the
actual configured transport succeeds. Failed verification remains explicit and
does not fall back to another profile.

Consent is scoped by a fingerprint of the material profile boundary, including
the profile ID, provider kind, endpoint, model, credential kind and environment
slot, custom-header scope, and connected ChatGPT account identity where
applicable. A material change produces a different fingerprint, invalidating
stored automatic consent.

The backend independently requires:

- `granted: true`;
- the exact current verified fingerprint;
- an RFC 3339 grant timestamp;
- the selected verified profile;
- a still-current note revision when note context IDs are supplied.

Persistent consent is a local UI preference keyed by that exact fingerprint.
The analysis record stores the granted fingerprint and timestamp. It never
stores a model secret.

Consent copy distinguishes a remote endpoint, a loopback/on-device endpoint,
and an unknown endpoint boundary. Unknown is never described as local.

## Vision request boundary

The model receives only:

- the normalized screenshot as an image data URL;
- a bounded instruction to describe visible evidence and transcribe visible
  text;
- a structured response schema.

The backend rejects non-empty `surroundingText`. It does not send the note body,
title, workspace results, suggested destinations, or accepted knowledge. The
request has no Docket tools. Prompt-like text visible in the screenshot is
untrusted image content and cannot trigger note edits or filing actions.

Implemented transports:

- OpenAI-compatible Chat Completions content with `text` and `image_url` parts;
- Ollama through its OpenAI-compatible endpoint;
- Docket's ChatGPT Responses transport with `input_text` and `input_image`
  parts.

All paths are subject to the same generated-image verification. A transport
being implemented is not a claim that every model behind it supports images.

Validated output:

| Field | Limit |
| --- | --- |
| `caption` | 160 characters, single line |
| `description` | 1,200 characters |
| `extractedText` | 20,000 characters |
| `searchTerms` | bounded array of short strings |

Malformed, oversized, or non-JSON output is rejected and never inserted into
the note.

## Provenance and user edits

The analysis table retains the model-original bounded result, asset hash,
profile ID and non-secret profile snapshot, model run, consent evidence,
verification time, and first acceptance coordinates.

The inline Markdown range retains the user's reviewed fields. Editing a saved
description or OCR therefore changes the normal note body and revision while
the referenced analysis remains an immutable record of what the model
originally proposed. This is the MVP provenance boundary; the desktop UI does
not create a second analysis record for every field edit.

## Save, search, import, and export

On create or update, the core:

1. parses screenshot markers;
2. rejects unknown assets, unknown analyses, asset/analysis mismatches, and
   cross-note reuse of an accepted analysis;
3. writes the normal note revision in the existing transaction;
4. records current note-to-asset references and first analysis acceptance;
5. rebuilds local search from the note body plus the referenced model result.

The readable details range means user-reviewed description and OCR participate
in existing full-text search and survive without a model connection.

Workspace export copies only referenced owned bytes to `assets/<sha>.png`,
rewrites internal asset URIs to relative files, and adds source-asset and
analysis provenance to the manifest. Markdown import ingests contained local
image paths into owned assets and rewrites them to image-only markers. Remote
image URLs are not fetched.

## Failure guarantees

- Local staging failure keeps the placeholder and the original note draft; the
  user can retry or remove it.
- Unsupported or oversized clipboard images are rejected before the note is
  changed.
- Vision failure never removes the locally stored image.
- Missing or declined consent causes no image network request.
- A note revision conflict leaves the editor draft and owned asset intact.
- Destination append is revision-checked. The current draft is changed only
  after the destination save succeeds.
- The backend revalidates marker ownership and asset integrity on every save and
  read boundary.

## Implemented acceptance criteria

1. A valid PNG/JPEG paste in an active Edit line inserts at the exact caret and
   immediately renders a local-staging block.
2. Save cannot persist a temporary `docket-pending://` marker.
3. The canonical saved image is a validated, normalized, content-addressed,
   immutable Docket asset.
4. Image-only markers save without vision.
5. Model calls require a verified exact profile and explicit exact-fingerprint
   consent.
6. The request sends the image, bounded instructions, and structured schema;
   note context is rejected.
7. Caption, description, and OCR are editable inline and are inert note text.
8. Vision/model errors keep the image and expose retry or manual details.
9. The current note is the default; any shown destination comes from local
   search and requires an explicit click.
10. A suggested destination append is revision-checked and does not mutate the
    current saved note.
11. Normal note save validates asset and analysis references and preserves first
    acceptance provenance.
12. Read resolves saved images; Source exposes the raw representation; Edit
    restores the interactive block after reload.
13. Search can match the readable reviewed fields and the model-original result.
14. Export includes referenced image bytes, readable Markdown, and provenance;
    import owns contained local images.
15. Focus-visible controls, persistent field labels, image alt text, textual
    progress/error states, and keyboard-operable actions are present.

## Explicitly deferred

These are useful follow-ups, but they are not required for this day-one MVP and
must not be implied by the current UI:

- moving a screenshot that is already committed in one note;
- multiple occurrences of the same asset in one note; this needs a block
  occurrence ID instead of asset ID as the note-local identity;
- a two-note atomic move, move-to-new-note, move undo, and destination search
  popover;
- background cancellation tokens and scheduled deletion of unreferenced staged
  assets;
- a field-edit command that forks accepted model analyses in the desktop UI;
- drag-and-drop, file picker, camera, PDF, multi-image paste, crop, annotation,
  or redaction;
- automatic tags, tasks, entities, organizer proposals, or model-selected
  destinations;
- remote destination ranking or any transfer of note candidates to a model;
- arbitrary remote-image fetching, sync, or collaborative asset transfer.

The narrow MVP is intentional: native inline paste, safe owned storage,
consented vision, review, normal save, local suggestions, search, and portable
export are the complete first release.
