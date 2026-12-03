# Agent guide

Instructions for AI coding agents working in this repository.

## Project

Foundation is a local-first desktop app built with Tauri 2, React, and Rust. It
hosts two first-party apps (Docket and Canvas) and sandboxed generated apps.
Read [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) before changing the kernel,
the generated-app sandbox, capability grants, or the MCP server.

## Commands

- `npm run dev` runs the desktop app with hot reload.
- `npm run dev:web` serves the UI in a browser against mock data (`src/mock.ts`).
- `npm run check` runs TypeScript, `cargo fmt --check`, and Clippy (`-D warnings`).
- `npm test` runs the packaging tests and `cargo test --workspace`.

Run `check` and `test` before declaring a change done.

## Conventions

- Match the surrounding code: naming, comment density, idioms. Comments say why.
- UI colors, spacing, radii, and type come from the tokens in `src/styles.css`.
  Never hard-code a color that a token already covers, and keep light and dark
  themes working.
- New native commands need a matching mock in `src/mock.ts` (Foundation and
  Canvas commands in `src/foundation/mock.ts`) so `dev:web` keeps working.
- Generated apps get only the capabilities their release declares and the user
  grants. Do not widen that boundary.
- Foundation must work offline. Do not add network calls without an explicit
  user action.
