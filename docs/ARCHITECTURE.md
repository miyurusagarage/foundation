# Foundation architecture

> Foundation owns the shell, kernel, hosting, app state, artifacts, releases,
> and capability grants. Docket owns knowledge. Canvas owns app creation.

Foundation is a Tauri 2 desktop app with a React interface and a Rust core. It
ships two trusted first-party apps, **Docket** and **Canvas**. Apps built in
Canvas are untrusted static releases. Foundation hosts them in a sandbox, and
every host service they use crosses a capability check in Rust.

```mermaid
flowchart TB
    SHELL["Foundation shell<br/>Tauri 2 + React"]

    subgraph FIRST["Trusted first-party apps"]
        DOCKET["Docket<br/>notes, tasks, knowledge"]
        CANVAS["Canvas<br/>app projects and releases"]
    end

    subgraph GENERATED["Generated app boundary"]
        FRAME["Sandboxed srcdoc iframe<br/>allow-scripts + deny-by-default CSP"]
        BRIDGE["window.foundation bridge<br/>allowlisted methods"]
    end

    KERNEL["foundation-core<br/>apps, releases, grants,<br/>app state, artifacts"]
    DCORE["docket-core"]
    MCP["docket-mcp"]
    CLIENTS["AI clients<br/>(Codex, Claude Code)"]
    FDB[("foundation/foundation.sqlite3")]
    DDB[("docket.sqlite3")]

    SHELL --> DOCKET
    SHELL --> CANVAS
    SHELL --> FRAME
    DOCKET --> DCORE
    CANVAS --> KERNEL
    FRAME --> BRIDGE
    BRIDGE -->|"declared + granted + in scope"| KERNEL
    BRIDGE -->|"docket.note.get"| DCORE
    KERNEL --> FDB
    DCORE --> DDB
    CLIENTS -->|"stdio"| MCP
    MCP --> DCORE
```

## Code map

| Path | What it does |
| --- | --- |
| `src/` | React UI: the shell (app rail, launcher), Docket, Canvas, the generated-app host (`src/foundation/GeneratedAppHost.tsx`), and the quick-capture and Now windows. `src/mock.ts` backs `npm run dev:web`. |
| `src-tauri/src/lib.rs` | Tauri entry point: windows, Docket commands, the quick-capture shortcut, the Now window, and supervision of the loopback MCP service. |
| `src-tauri/src/foundation.rs` | Canvas and generated-app commands. Maps UI calls onto `foundation-core` and answers bridge requests. |
| `src-tauri/src/model_runtime.rs` | The Claude Code connection and model worker used by Docket's `claude_code` profiles. |
| `crates/foundation-core` | The kernel: apps, Canvas projects, builds, releases, installations, grants, app state, artifacts, and action runs. |
| `crates/docket-core` | Docket's domain: notes, revisions, tasks, inbox, knowledge, search, screenshots, model profiles, and the HTTP model adapters. |
| `crates/docket-mcp` | The MCP server over `docket-core`. Bundled as a sidecar binary. |
| `scripts/` | Build, signing, and packaging, plus the Node scripts the Claude Code worker runs. |

## Ownership boundaries

| Layer | Owns | Must not own |
| --- | --- | --- |
| **Foundation** | The local principal and workspace, the app registry and trust classes, Canvas builds, hosting, capability grants, private app state, and artifact custody. | Docket's knowledge semantics or model-provider behavior. |
| **Docket** | Notes, revisions, tasks, inbox, journal, accepted knowledge, relations, search, proposals and review, model profiles, export, and the MCP server. | Foundation installation policy or grants. |
| **Canvas** | Generated-app projects, manifests, previews, builds, release review, and the install UI. | Runtime privilege, raw host resources, or bypasses around Foundation grants. |
| **Generated app** | Its own static UI, using its private state and the host methods it was granted. | Tauri IPC, the host DOM, network, filesystem, shell, secrets, databases, another app's state or artifacts, or undeclared capabilities. |

## Data on disk

`docket-core` resolves the data directory: `FOUNDATION_DATA_DIR` if set,
otherwise `~/Library/Application Support/app.foundation.desktop`. Foundation's
kernel store lives in a `foundation/` subdirectory.

```text
<data>/
  docket.sqlite3              Docket's canonical store
  .mcp-auth-token             bearer token for the loopback MCP service
  assets/                     pasted screenshots, named by SHA-256
  model-runtime/              Claude Code verification record (no tokens)
  foundation/
    foundation.sqlite3        kernel store
    releases/<release_id>/    immutable release files
    artifacts/<artifact_id>/  immutable artifact files
    staging/                  release files before atomic rename
```

Directories are created `0700` and files `0600`. Both stores reject symlinked
roots and open SQLite with `NOFOLLOW`. Only `docket-core` writes
`docket.sqlite3`; only `foundation-core` writes `foundation.sqlite3`.

Model API keys are not in the data directory. They live in the macOS keychain
(service `app.foundation.desktop`, or `app.foundation.desktop.dev` in debug
builds) or in an environment variable the profile names.

## Trust classes and hosting

| Trust class | Runtime | Host treatment |
| --- | --- | --- |
| `first_party` | `shell` | A compiled frontend route. Docket and Canvas only, seeded at startup. |
| `generated` | `static` | An immutable HTML/CSS/JavaScript release loaded into a sandboxed iframe. |

Generated apps cannot publish a `shell` runtime. Slugs are unique per
workspace and first-party apps are seeded before any project exists, so a
generated project cannot take `docket` or `canvas`.

A generated app runs in an iframe with:

- `sandbox="allow-scripts"` only: no same-origin, forms, popups, or top-level
  navigation;
- a generated `srcdoc` with `default-src 'none'`, `connect-src 'none'`,
  `data:`/`blob:` images and media, `data:` fonts, inline scripts and styles,
  and no frames, objects, base URL, or form actions;
- a per-mount session ID and a versioned `postMessage` protocol;
- host-side validation of message shape, method allowlist, request ID length,
  route length, and serialized size (256 KB).

The frame gets no Tauri API. The only injected object is a frozen
`window.foundation` with `request`, `navigate`, and `getContext`.

## Capability request path

Each bridge method maps to one capability:

| Method | Capability | Extra enforcement |
| --- | --- | --- |
| `appState.get` | `foundation.state.read` | Keys are forced under the app's `ui/` namespace. |
| `appState.set` | `foundation.state.write` | App-private, 256 KiB max, revision-checked, forced under `ui/`. |
| `docket.note.get` | `docket.knowledge.read` | The grant scope must list the note in `noteIds` (or set `allNotes`). |
| `artifact.list` | `foundation.artifacts.read` | Returns only the calling app's artifacts. |
| `artifact.open` | `foundation.artifacts.read` | Ownership is checked before the shell opens the file. |

The frontend checks grants first, but that is a convenience. The Tauri command
`foundation_generated_request` builds a principal from the app's active release
and `foundation-core` checks, for every call:

```text
app is active
-> principal's release is the app's active release
-> release manifest declares the capability
-> an unrevoked grant exists
-> the resource, if any, is inside the grant's scope
-> the operation touches only app-owned, path-contained data
```

The kernel knows other capabilities that no bridge method exposes:
`foundation.identity.read`, `foundation.artifacts.write`,
`foundation.jobs.run`, `docket.proposals.create`, and
`dispatch.actions.request`. Canvas refuses to grant `foundation.jobs.run`, and
grants `docket.knowledge.read` only when the project carries a Docket note
binding. The desktop does not yet expose a command that creates one.

## Foundation data model

`foundation.sqlite3` is at schema version 4 and contains:

- `principals`, `workspaces`, and `workspace_memberships` (one local user, one
  workspace);
- `apps` with trust kind, status, and active release;
- `app_projects` and revision-checked `app_project_files`;
- `app_builds`, immutable `app_build_files`, and append-only `app_build_events`;
- immutable `app_releases`;
- `app_installations`, one per installed app, including apps with no
  capabilities;
- `app_capability_grants` with JSON scopes and `revoked_at`;
- per-app, revisioned `app_state`;
- immutable per-app `artifacts`;
- durable, idempotent `action_runs` (caller, target, payload, result, key).

SQLite triggers reject changes to releases, build files, build inputs, and
artifacts.

Artifact and action-run support is kernel-only today. No shipping surface
creates artifacts, and no app starts actions. Action runs require
`dispatch.actions.request` scoped to an exact `<target_app_id>:<action>`
string; an empty scope authorizes nothing.

Migrations run in one transaction. Before upgrading an older store, Foundation
checkpoints the WAL, then writes and validates `foundation.sqlite3.pre-v4-backup`
next to it. This is a safety copy, not a backup feature.

- **v3** added explicit installation records. First-party apps keep their
  active release. A generated app keeps the newest release whose capabilities
  all still had live grants; other builds stay published but inactive.
- **v4** retired the former first-party apps `app_patchbay` and
  `app_video_production_workspace`: their grants are revoked and their app and
  project rows archived. Their rows and any files they left on disk are kept.

## Canvas build and installation path

```text
Canvas project + revisioned source files
-> immutable build snapshot
-> manifest and path validation (static runtime, index.html entrypoint)
-> files written to staging, renamed into releases/<id>/
-> immutable release with per-file SHA-256 and bundle digest
-> release is published but inactive
-> capability review for a chosen release
-> one transaction: revoke old grants, insert new grants,
   set active release, write installation record
-> sandboxed host
```

New projects start from a starter template: `index.html`, `styles.css`,
`app.js`, and a `manifest.json` that requests app state read and write. Users
edit files by hand. Builds run locally and synchronously.

Publishing never changes the installed release. Canvas offers the latest
release as an update and older successful releases as rollbacks; both go
through the same review. The desktop requires every capability a release
requests to be granted, so review is all or nothing. A rejected review leaves
the current release and grants untouched.

At startup Foundation loads each installed generated app's entrypoint HTML and
all of its CSS and JavaScript, checking every file's size and SHA-256 against
the release record. Only those three file types reach the frame.

## Docket knowledge write path

```text
capture or import a note
-> immutable source revision
-> run the selected organizer profile
-> pending proposal tied to that source revision
-> the user or an MCP client selects, edits, or rejects items
-> transactional apply
-> accepted knowledge + provenance + relations + search index
```

Apply fails if the note has moved past the proposal's source revision. The
built-in `local_rules` profile organizes without a network or a model.

Generated apps can read a granted note but cannot write to Docket.
`docket.proposals.create` exists in the vocabulary, but no bridge method
exposes it.

## Model runtime

Model profiles are configured in **Models** in Docket's sidebar. Supported
provider kinds are `local_rules`, `openai_compatible`, `ollama`, `anthropic`,
`openai_chatgpt` (experimental, ChatGPT sign-in), and `claude_code`.
`docket-core` calls HTTP providers directly from `model_adapter.rs`.

`claude_code` runs through `src-tauri/src/model_runtime.rs`:

- It finds the user's Claude Code CLI and Node.js. Neither is bundled.
- It runs `scripts/claude-connection-probe.mjs` and
  `scripts/claude-model-worker.mjs`, which `scripts/prepare-model-runtime.mjs`
  packages with `@anthropic-ai/claude-agent-sdk` into the app's
  `Resources/model-runtime`.
- It strips Anthropic API-key and cloud-provider environment variables so
  requests use the Claude subscription login.
- The worker runs with no tools, no MCP servers, and no settings sources.
- It records that the connection was verified, never the token.

Organizing produces a pending proposal and screenshot analysis produces an
editable draft; neither changes a note or accepted knowledge until the user
acts. Note chat is the one direct write: it edits a note only when the user's
latest message explicitly asks for a change, and then saves a new revision
through the loopback MCP service with a revision check.

## MCP security model

`docket-mcp` serves the same `docket-core` workspace in two modes.

**Stdio (AI clients).** Docket's **Integrations** screen generates a Codex
block for `~/.codex/config.toml` that launches the bundled binary with
`--stdio --data-dir <data>`. The client owns the process. There is no port and
no credential in the client's configuration. The trust boundary is the OS user:
anything that can run that binary against the data directory already has the
same access as the files.

**Loopback HTTP (the desktop app).** At startup Foundation launches and
supervises `docket-mcp` as a Streamable HTTP service on `127.0.0.1:43117`. The
app uses it to refresh the UI on MCP activity (`/events`) and to apply note
chat edits. It enforces:

- a bearer token from `<data>/.mcp-auth-token` on every route except
  `/challenge`;
- an HMAC challenge, so the app proves the listener's identity before it sends
  the token to whatever holds the port;
- an exact `Host` of `127.0.0.1:43117` and no `Origin` other than
  `http://127.0.0.1:43117`;
- a session ID on every request after `initialize`;
- shutdown when the app's watchdog pipe closes.

In both modes, read tools (`status`, `list`, `search`, `get`, `tasks`,
`context`) never mutate. Write tools are `create`, `update`, `archive`,
`restore`, `organize`, `apply`, and `reject`. Note writes and applies are
recorded with actor `docket-mcp`. `update` requires a current `baseRevision`,
`archive` is reversible, and `organize` only creates a proposal. Generated apps
never reach the MCP server.

## Security and trust invariants

- Docket works without network access, an account, or a model.
- Generated apps have no raw access to Docket, Foundation stores, OS
  credentials, Tauri IPC, the shell, the filesystem, or the network.
- Generated releases cannot use the first-party shell runtime.
- A release declaration alone grants nothing. The release must be active and
  an unrevoked grant must exist. Principals from older releases are rejected.
- Resource scopes are enforced in Rust, never trusted to iframe code.
- Generated-app state and artifacts are private to the app.
- State writes and Canvas source writes use optimistic revision checks.
- Releases, build snapshots, and artifacts are immutable, and their files are
  verified against recorded hashes when read.
- Release and artifact paths are validated and contained below
  Foundation-owned directories.
- Provider secrets stay in the keychain or the environment. They never enter
  app state, releases, artifacts, or bridge messages.
- Organizer output changes accepted knowledge only through a reviewed apply.

## Deliberately absent

- Cloud identity, sync, teams, or remote workspaces.
- Public hosting, custom domains, or an app marketplace.
- Backend processes, native plugins, jobs, shell, filesystem, credentials, or
  network for generated apps.
- Artifact writes or Docket writes from generated apps.
- Windows or Linux release packaging.
