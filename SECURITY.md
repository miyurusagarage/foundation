# Security

Foundation runs generated apps, a local MCP server, and model integrations on
your machine, so we take security reports seriously.

## Reporting a vulnerability

Please report vulnerabilities privately through GitHub's
**Security → Report a vulnerability** form on this repository. Do not open a
public issue.

Include what you found, how to reproduce it, and the impact you expect. We aim
to acknowledge reports within three working days.

## Scope

In scope:

- Escaping the generated-app sandbox or reading another app's state.
- Capability grants being bypassed, widened, or kept after revocation.
- The local MCP server accepting requests it should reject.
- Leaking notes, credentials, or model output to anything outside the machine.

Out of scope: issues that require an already compromised machine or user
account, and denial of service against your own local app.

## Supported versions

Only the latest release receives security fixes.
