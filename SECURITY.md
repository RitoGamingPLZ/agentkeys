# Security policy

`agentkeys` and `mcp-warden` are local credential brokers, so security reports are the most valuable contribution you can make.

## Reporting a vulnerability

Please **do not open a public issue** for security problems.

Use GitHub's private vulnerability reporting:
**Security -> Report a vulnerability** on [RitoGamingPLZ/agentkeys](https://github.com/RitoGamingPLZ/agentkeys/security/advisories/new).

Include what you can: affected version (`app-v0.1.x`, CLI version, or commit SHA), a description of the issue, steps to reproduce, and the impact you believe it has.

## Scope

In scope: anything that breaks the invariants in [AGENTS.md](AGENTS.md), [CLAUDE.md](CLAUDE.md), or [docs/threat-model.md](docs/threat-model.md), including:

- a secret value, vault password, role token, or request payload reaching an agent, logs, audit DB, error message, or tool description;
- an action running while the vault is locked, paused, or without its required approval;
- a bypass of `Host` / `Origin` checks, role-token auth, allow-lists, or approval-window scoping (read vs change, session, preset revision);
- a program of the app loading a web view library;
- cross-process channel issues between `agentkeys`, `agentkeys-window`, and `agentkeys-ask` (`app/src/channel.rs`);
- `agentkeys-cli` accepting passwords on argv or piped stdin, or racing with a running desktop instance on `agentkeys.lock`;
- release-update issues: bypassing the GitHub Release host/URL allow-list or `SHA256SUMS` verification, overwriting a foreign install or AppImage path, installing without user confirmation or without locking the vault, or exposing update commands via MCP or `agentkeys-ask`;
- tampering with or deleting audit log entries through `agentkeys` or `mcp-warden`.

Out of scope: a compromised OS user account, malware reading process memory while the vault is unlocked, or an agent performing actions legitimately granted to its role. Honest limits are documented in [app/README.md](app/README.md#what-it-does-not-protect-against).

## Supported versions

Only the latest release receives security fixes. Every commit on `main` builds, smoke-tests, battle-tests, and publishes a new release with SHA-256 checksums and GitHub build provenance attestations.

## Audit reports

- [December 6, 2026](docs/security/security-audit-2026-12-06.md): upstream `mcp-warden` audit that shipped as 0.6.2.
- [November 9, 2026](docs/security/security-audit-2026-11-09.md): upstream `mcp-warden` audit that shipped as 0.6.1.
- [November 2026](docs/security/security-audit-2026-11.md): upstream `mcp-warden` audit that shipped as 0.5.4.
