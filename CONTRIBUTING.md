# Contributing

Thanks for helping build Foundation. Small, focused pull requests land fastest.

## Set up

You need macOS 11 or later, [Node.js](https://nodejs.org) 22.12+, and
[Rust](https://rustup.rs) (stable).

```bash
npm install
npm run dev
```

`npm run dev` starts the desktop app with hot reload. For UI work you can also
run `npm run dev:web`, which serves the interface in a browser against mock
data, with no Rust build.

## Before you open a pull request

```bash
npm run check
npm test
```

`check` runs the TypeScript compiler, `cargo fmt`, and Clippy with warnings as
errors. `test` runs the packaging tests and the Rust test suite. CI runs the
same commands.

## Guidelines

- **One change per pull request.** Explain what it does and why in the
  description, and include a screenshot for visible changes.
- **Match the surrounding code.** Same naming, comment density, and idioms.
  Comments explain why, not what.
- **Keep the trust boundaries.** Generated apps only get the capabilities
  their release declares and the user grants. Read
  [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) before touching the kernel,
  the sandbox, or the MCP server.
- **Local first.** Foundation must work fully offline. Network calls need an
  explicit user action.
- **Tests for behavior.** Bug fixes come with a test that fails without the fix.

## Project layout

| Path | What it is |
| --- | --- |
| `src/` | React interface: the shell, Docket, Canvas, and the Now window |
| `src-tauri/` | Desktop app: windows, commands, packaging |
| `crates/foundation-core` | Kernel: apps, releases, artifacts, capability grants |
| `crates/docket-core` | Docket: notes, tasks, knowledge, search, models |
| `crates/docket-mcp` | Docket's MCP server for AI clients |
| `scripts/` | Build, packaging, and signing helpers, and the Claude Code model worker |

## License

By contributing, you agree that your contributions are licensed under the
[GNU Affero General Public License v3.0](LICENSE).
