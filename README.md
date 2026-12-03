<h1 align="center">Foundation</h1>

<p align="center">
  <strong>A calm, local-first home for your notes, tasks, and the apps you build.</strong><br>
  Private by default. Works offline. Yours to extend.
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/foundation-dark.png">
    <img src="docs/images/foundation.png" alt="Foundation showing the Tasks view with the Now canvas" width="880">
  </picture>
</p>

Foundation is a macOS desktop app that keeps everything on your machine. It
ships with two apps, **Docket** for thinking and doing and **Canvas** for
building your own tools, and runs every generated app in a sandbox that only
sees what you allow.

## Docket

- **Tasks** grouped by when they matter: overdue, today, upcoming, anytime.
  Drag to set priority or move a task to another day.
- **Now**: drag the few things you are juggling onto a playful canvas and click
  the one you are working on. Switching is always deliberate. Minimize
  Foundation and a small Now window floats above your other apps so you can
  switch with one click.
- **Quick capture** from anywhere with a global shortcut. Captures land in an
  inbox you sort into tasks, notes, or the journal.
- **Notes and journal** in Markdown, with `[[wiki links]]`, backlinks,
  full-text search, revision history, and inline screenshots.
- **Knowledge**: optional AI organization turns notes into decisions, tasks,
  projects, and open questions. Nothing changes until you review it.
- **Connections**: a navigable graph of how your notes and knowledge relate.
- **MCP server** so AI tools such as Claude Code and Codex can read and write
  your Docket workspace with the same revisions and provenance as the app.

## Canvas

Create small HTML, CSS, and JavaScript apps from a starter template, preview
them live, and install them into Foundation. Each app runs in a sandboxed
frame with a strict content security policy and gets only the capabilities its
release declares and you grant. Releases are immutable, so you can roll back
at any time.

## Models

AI is optional. Docket organizes notes with built-in local rules and no
network. To use a model, add a profile in **Models**: Claude Code with your
Claude subscription, ChatGPT with your ChatGPT subscription (experimental),
Ollama, Anthropic, or any OpenAI-compatible endpoint.

## Get started

Foundation builds from source on macOS 11 or later. You need
[Node.js](https://nodejs.org) 22.12+ and [Rust](https://rustup.rs).

```bash
git clone https://github.com/miyurusagarage/foundation.git
cd foundation
npm install
npm run dev
```

To build a local app bundle:

```bash
npm run build:local
open target/release/bundle/macos/Foundation.app
```

`build:local` signs with a code-signing certificate named
`Foundation Local Development`, or the identity in `APPLE_SIGNING_IDENTITY`.
Create one once in Keychain Access under **Certificate Assistant → Create a
Certificate**, with the certificate type set to **Code Signing**. Release builds (`npm run build`) need a Developer ID
Application certificate and notarization credentials; see
[scripts/tauri-build.mjs](scripts/tauri-build.mjs).

## Your data

Everything lives in `~/Library/Application Support/app.foundation.desktop`:
Docket's database, pasted screenshots, and Foundation's apps, releases, and
artifacts. Export your workspace as Markdown plus JSON from Docket at any time.
Set `FOUNDATION_DATA_DIR` to use a different folder.

## Connect an AI client

Open **Integrations** in Docket and copy the generated block into Codex's
`~/.codex/config.toml`. It looks like this:

```toml
[mcp_servers.docket]
command = "/Applications/Foundation.app/Contents/MacOS/docket-mcp"
args = ["--stdio", "--data-dir", "/Users/you/Library/Application Support/app.foundation.desktop"]
```

Other MCP clients, such as Claude Code, can launch the same command with the
same arguments. The client runs its own server process over stdio, so it needs
no port and no credential. Foundation's internal loopback service on
`127.0.0.1:43117` is separate and token-protected.

## How it works

Foundation is a Tauri 2 app with a React interface and a Rust core:

- **Kernel** (`crates/foundation-core`): apps, immutable releases and
  artifacts, private app state, and revocable capability grants.
- **Docket** (`crates/docket-core`, `crates/docket-mcp`): notes, tasks,
  knowledge, search, model profiles, and the MCP server, on SQLite.
- **Desktop** (`src-tauri`, `src`): windows, native commands, and the interface.

Read [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for the trust boundaries and
[docs/ROADMAP.md](docs/ROADMAP.md) for what comes next.

## Contributing

Issues and pull requests are welcome. Start with
[CONTRIBUTING.md](CONTRIBUTING.md). Report security issues privately as
described in [SECURITY.md](SECURITY.md).

## License

Foundation is free software under the
[GNU Affero General Public License v3.0](LICENSE).
