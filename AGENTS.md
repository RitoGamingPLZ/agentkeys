# AGENTS.md

Guide for AI coding agents working in `RitoGamingPLZ/agentkeys`.

## What this repo is

`agentkeys` is a local-first, role-based secret manager and HTTP MCP broker for AI coding agents (Claude Code, Codex, T3 Code, Cursor, OpenCode, Antigravity, Windsurf, Cline, Kimi, VS Code, Zed, Continue, Roo Code, Gemini CLI). Agents call scoped API tools over loopback HTTP (`http://127.0.0.1:47321/mcp`) using a per-role bearer token; real credentials stay encrypted in the OS credential store and never enter the agent's context window.

## Repository layout and licence boundary

| Path | Purpose | Licence |
|---|---|---|
| `core/`, `src/` | Forked `mcp-warden` core and CLI. Keep changes minimal so upstream security fixes merge cleanly. | Apache-2.0 |
| `broker/` | Shared `agentkeys-broker` library: vault (Argon2id + ChaCha20-Poly1305), roles, grants, approvals, terminal elicitation, loopback MCP server, OS keychain adapter. | Apache-2.0 |
| `cli/` | Headless `agentkeys-cli` binary sharing `agentkeys-broker`. | Apache-2.0 |
| `app/` | Separate Cargo workspace with three binaries communicating over stdin/stdout pipes (`app/src/channel.rs`): `agentkeys` (core, no web view), `agentkeys-window` (Tauri main window, plain HTML/CSS/JS in `app/ui/`), `agentkeys-ask` (Slint software-rendered popup in `app/src/ask/` and `app/ask-ui/`). | GPL-3.0-only |
| `skills/agentkeys/`, `plugins/agentkeys/` | Reusable AI agent skill and Claude Code plugin. | Apache-2.0 |
| `packaging/agentkeys/` | Smoke tests, battle tests, linkage check, licence bundle, release-notes generator, Homebrew/Scoop/winget rendering. | Apache-2.0 |

**Hard rule:** Never move or copy code from `app/` (GPL-3.0-only) into `core/`, `src/`, `broker/`, or `cli/` (Apache-2.0).

## Non-negotiable security invariants

1. Never return, log, or print secret values, vault passwords, role tokens, or call query/body payloads.
2. Never accept vault passwords via CLI arguments or piped stdin. Passwords are only typed in the app window or an interactive terminal with echo disabled.
3. Never expose `get_secret_for_env` through `agentkeys` or `agentkeys-cli`.
4. While locked, no secret may be used, approved, viewed, or changed.
5. Loopback only (`127.0.0.1`), bearer role token required, `Host` checked, any `Origin` refused.
6. Treat all text from agents as untrusted plain text (never HTML or markup). Never auto-fill a suggested URL from an agent.
7. Do not add custom cryptography, telemetry, auto-update, cloud sync, or multi-user/team accounts.

## Commands to verify changes

Run everything at once with:

```sh
sh scripts/check.sh            # Rust fmt, clippy, tests, cargo-deny, shellcheck, install tests, JSON/cask checks
sh scripts/check.sh --ui       # Also run headless Chromium UI checks (29 checks)
sh scripts/check.sh --smoke    # Also build release app and run linked.py, smoke.py, battle.py
```

Key individual commands:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --all-features
cargo test -p agentkeys-broker
cargo test -p agentkeys-cli
cargo clippy --locked --manifest-path app/Cargo.toml --all-targets -- -D warnings
cargo test --locked --manifest-path app/Cargo.toml
cargo deny check
cargo-deny --manifest-path app/Cargo.toml --config deny.toml check
NO_SHOTS=1 node app/ui-dev/check.js
python3 app/ask-ui/dev/fakecore.py check app/target/release/agentkeys-ask
```

## Style and commit conventions

- Plain, short English in UI text, docs, and error messages. No em dashes in UI text or docs.
- Conventional Commits (`feat:`, `fix:`, `docs:`, `ci:`, `refactor:`, `test:`, `chore:`).
- Read `CLAUDE.md` for deeper `mcp-warden` internals and invariants.
