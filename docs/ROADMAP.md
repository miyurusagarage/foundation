# Roadmap

Foundation grows in small, useful steps. Each step must make the daily loop of
capturing, deciding, and doing better before new platform surface is added.

## Now

- Docket: tasks, Now canvas with a floating Now window, quick capture, notes,
  journal, knowledge review, connections, and the MCP server.
- Canvas: create, preview, build, install, update, and roll back sandboxed apps
  with explicit capability grants.
- Optional models through local rules, Claude Code, ChatGPT (experimental),
  Ollama, Anthropic, or OpenAI-compatible endpoints.

## Next: trustworthy releases

- Signed and notarized macOS releases with in-app updates.
- User-facing backup and restore, with migration fixtures for every released
  schema.
- Clear recovery when a Docket or Foundation database is unavailable or damaged.
- Tests for release updates, grant revocation, app-private state, artifact
  ownership, path containment, and sandbox request rejection.
- A keyboard and accessibility pass, and performance checks on large
  workspaces.
- End-to-end tests for capture, review, export, and MCP revision conflicts.

## Then: Canvas apps worth keeping

- Grant inspection and revocation from each installed app.
- Export and backup for Canvas projects, releases, grants, state, and
  artifacts.
- A reviewable way for apps to propose Docket changes, with full provenance.
  Apps never write to Docket directly.
- Typed host jobs, added only when a real app needs one.

## Later

- Windows and Linux builds.
- Optional end-to-end encrypted sync across your devices.
- Richer attachments and local retrieval.
- Shared workspaces.

## Not planned

Public app hosting, arbitrary backend processes for generated apps, native
plugins, and unrestricted network access for apps. These would break the
local-first, least-privilege model that Foundation is built on.
