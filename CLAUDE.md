# CLAUDE.md — agent context for the mcp-warden codebase

This file is loaded automatically when an AI coding agent is working in this
repository. Read it first; it's the source of truth for what this project is,
how it's structured, and what the security invariants are.

## What this is

`mcp-warden` is a local-first credential broker for the Model Context
Protocol. It lets any MCP-compatible AI coding agent (Claude Code, Cursor,
Cline, Codex, Continue, Zed, …) take real, scoped actions against a user's
services — deploys, API calls, SSH commands — without ever seeing the
underlying credential. The agent calls high-level tools (`proxy_http`,
`ssh_exec`); `mcp-warden` injects the secret server-side, executes the
action, and returns only the result.

The agent's context window contains zero secrets. A leaked transcript leaks
nothing useful.

It is **not** "Claude Warden" or "Anthropic Warden". It works with any MCP
client. README and marketing position this as agent-agnostic.

## This fork: agentkeys

This repository is a fork that adds **agentkeys**, a tray app in which one
person manages which agent may use which secret. Read `app/README.md` for
what it does. The layers:

- `core/`, `src/`: mcp-warden, kept as close to upstream as possible so its
  security fixes merge. Change these only when the broker cannot do without
  it, in small additions. Remote `upstream` is `ermoluk/mcp-warden`.
- `broker/`: `book.rs` secrets, roles and grants (turned into presets, so
  mcp-warden still makes every decision); `broker.rs` their one owner;
  `vault.rs` the password and the encryption of stored values;
  `approvals.rs` open questions, in the app and in an agent's terminal;
  `server.rs` the one local HTTP MCP server; `keychain.rs` the OS store
  under the service name `agentkeys`; `update.rs` GitHub Releases checker
  and SHA-256-verified downloader.
- `cli/`: `agentkeys-cli` headless binary sharing `agentkeys-broker` and
  `agentkeys.lock`, with interactive terminal prompts and `update [--check]`.
- `app/`: the desktop app, a workspace of its own with three binaries talking
  over stdin/stdout pipes (`app/src/channel.rs`): `agentkeys` (the core: tray,
  broker, local server, no web view), `agentkeys-window` (the main window) and
  `agentkeys-ask` (the approval and unlock popup). Both are Slint with the
  software renderer: `app/slint/`, `app/src/window/`, `app/src/ask/`, and
  what they share in `app/src/shared/`.

Licences: `app/` is GPL-3.0-only (`app/LICENSE`), all the rest Apache-2.0.
Never move code from `app/` into the other crates.

Rules of the fork, on top of the invariants below (where they differ, these
win for `broker/` and `app/`):

- Roles belong to `broker/` and `app/` only. They serve one person on one
  computer: no accounts, no sync, no team features.
- No command of the app returns a secret value, and no tool offered to an
  agent does (`get_secret_for_env` stays off).
- Vetted RustCrypto crates (`argon2`, `chacha20poly1305`) are allowed for
  the vault only. No other cryptography of our own, and no home-made
  primitive or mode anywhere.
- Values of `secret/*` entries are encrypted under a random vault key,
  wrapped by a key derived from the person's password. The vault key is the
  one secret kept in memory between calls, only until the unlock ends.
- A value is sealed to its name and to where and how it may go (address, how it is
  sent, project, paths, `always_ask`, fixed headers, form). The settings file also carries a tag
  under a key derived from the vault key, checked at unlock.
- While locked no secret is used and nothing is approved, viewed or changed.
- The password is typed only in the app's own window (or in an interactive
  terminal with echo disabled in `agentkeys-cli`): never via CLI arguments,
  piped stdin, or MCP.
- An "allow for a while" is kept by the broker, never by mcp-warden's
  executor: it holds for one session and preset, only while the preset and
  token are as approved and until any lock, pause, reset or change. Read and
  change are one preset only when both are "allow".
- Just before a key is read the call must still be allowed what it was allowed
  when it arrived, also after waiting for the person.
- A role token decides the session's default role. The person can add other
  roles of the same project: to one session (in memory only, gone with the
  session and on any lock, also by time, pause, reset, accepted change or
  deletion of the role), or to the default role for good (`also`, not
  transitive). Per secret the higher level of read and of write counts.
- An agent only asks for a role (`request_role`). Only the person gives one,
  in the app or `agentkeys-cli serve`, never in the agent's terminal. A call
  is asked in the terminal only if every role the session has allows that.
- A question is answered in the app's process. It may also be answered over
  the agent's own MCP session (form elicitation with no fields) when the
  role allows terminal answers, the secret is not `always_ask` and the
  terminal text holds all the data; never
  over any other network path. A cancel, an error or any answer within a
  second is not an answer.
- A call's query and body are shown in the question and never written to
  the audit log or any file.
- The server listens on loopback only, needs a role token, checks `Host` and
  refuses any `Origin`.
- Text from an agent goes into the screens as text, never as HTML, and an
  address an agent suggests is filled in only when the person clicks.
- No argument of an agent's tool takes a key. A secret added for a request is
  saved with the access of the role that asked, in one change
  (`add_requested_secret`).
- A settings file changed outside the app, or one that has no password and was
  not left by a reset, serves nobody until accepted; accepting replaces every
  role token. So does a reset.
- The log file (`agentkeys.log`) holds warnings of agentkeys and mcp-warden
  only, never a value, token, password or what a call sent.
- The app and the broker build mcp-warden without its default features (`cli`,
  `remote`, `aws`), so that only what agentkeys uses is linked. The app stays
  small and idle: nothing polls windows, and only `app/src/windows.rs` tells
  the windows of a change. Release update checks run only on a long timer
  (120 s initial delay, then every 24 hours, skipped in debug/dev builds or
  with `AGENTKEYS_NO_UPDATE_CHECK=1`), check only GitHub Releases for
  `RitoGamingPLZ/agentkeys`, verify SHA-256 checksums, never install without
  user confirmation, lock the vault before applying an update, and are never
  exposed through MCP or `agentkeys-ask`.
- No web view and no GTK in any program of the app.
- `cargo test --workspace` covers `core/`, `src/`, `broker/`, and `cli/`. The
  app is checked with `cargo clippy --locked --manifest-path app/Cargo.toml
  --all-targets -- -D warnings` and `cargo test --locked --manifest-path
  app/Cargo.toml`, or run everything at once with `sh scripts/check.sh`.

Limits, to be stated honestly:

- A program running as the person that has a role's token can open its own
  session and answer that role's terminal questions itself. So can a client
  set up to accept elicitations automatically (a hook, for example). Secrets
  marked `always_ask` are therefore asked in the app only, and a role's
  terminal switch turns the terminal off.
- The encryption protects values in the credential store, for example
  against a program that reads it. It does not protect against a program
  that can read this app's memory while it is unlocked, or that replaces the
  app to catch the password.
- Whoever can write the credential store and the settings file can still put
  back an older pair of both, or delete the password entry so that the person
  sets a new one over settings they did not check.

## Tech stack

| Concern                    | Crate                          |
|----------------------------|--------------------------------|
| Cross-platform keychain    | `keyring-core` 1 + the OS stores (`apple-native-keyring-store`, `windows-native-keyring-store`, `linux-keyutils-keyring-store`) |
| CLI                        | `clap` 4 (derive)              |
| MCP server (stdio)         | `rmcp` 3.9 (official SDK)      |
| Async runtime              | `tokio` 1                      |
| HTTP client                | `reqwest` 0.12 (rustls)        |
| SSH client                 | `russh` 0.65                   |
| AWS request signing        | `aws-sigv4` 1.6                |
| SQLite                     | `rusqlite` (bundled)           |
| Desktop notifications      | `notify-rust` 4.18             |
| TOML                       | `serde` + `toml`               |
| Logging                    | `tracing` (always to stderr)   |
| Secret zeroing             | `zeroize`                      |
| Snapshot tests             | `insta`                        |
| CLI integration tests      | `assert_cmd` + `predicates`    |

Single static binary. No daemon, no Docker, no Postgres, no external
services.

## Architecture

```
┌──────────────┐    stdio MCP    ┌─────────────────┐
│  AI Agent    │ <-------------> │   mcp-warden    │
│ (any client) │                 │  (single proc)  │
└──────────────┘                 │                 │
                                 │  ┌───────────┐  │
                                 │  │  keyring  │  │
                                 │  └───────────┘  │
                                 │  ┌───────────┐  │
                                 │  │  SQLite   │  │
                                 │  └───────────┘  │
                                 └────────┬────────┘
                                          │
                                          v
                                  desktop notification
                                  (approval flow)
```

Two roles in one binary:
- `mcp-warden <subcommand>` — interactive CLI for setup (init, secret, preset, audit, approval, doctor).
- `mcp-warden mcp` — MCP server over stdio, consumed by the AI agent.

## The four trait seams

These traits exist with **one implementation each in OSS** but **must remain
abstract**. They are the open-core seams; future paid features (Team Mode,
Cloud Approval Relay, Compliance) attach as alternate implementations.

| Trait                | OSS impl              | Future paid impl ideas                  |
|----------------------|-----------------------|-----------------------------------------|
| `KeychainStore`      | `SystemKeychain`      | HSM, 1Password Connect, Vault           |
| `ApprovalTransport`  | desktop (macOS / Windows dialog, Linux notification), `TuiApproval`, `TelegramApproval` | mobile push, web UI |
| `AuditSink`          | `LocalSqlite`         | Cloud audit log, SIEM forwarding        |
| `PresetSource`       | `TomlSource` + `FrozenSource` (MCP server) | Org-managed central preset registry |

Do **not** delete or weaken these traits when you only have one impl. The
abstraction is the product.

## Security invariants — non-negotiable

1. **Secrets never appear in logs** — ever. The audit log records action,
   preset name, and result. It never records the secret value or response
   bodies that could echo it. Sanitise.
2. **Secrets never appear in tool descriptions or error messages** returned
   to the agent.
3. **Allow-lists are enforced before credential injection**, not after.
   Validation failure → return an error to the agent, never invoke the
   upstream service.
4. **Default approval policy is `prompt`**. `auto` must be set explicitly
   per preset, with a CLI confirmation flag (`--confirm-auto`).
5. **SSH commands** (Phase 2): validate against the preset's regex
   allow-list. Use `russh`'s exec channel with the matched command — never
   `sh -c`. Strict char-class allow-list per arg, not `shell_escape`.
6. **HTTP**: validate `path` against `allowed_paths`, `method` against
   `allowed_methods`. Body is JSON; refuse non-JSON bodies in MVP. Use the
   `url` crate for parsing — never substring-match.
7. **Audit log is append-only**. No `audit clear`, no `audit delete`,
   ever. The trait surface enforces this — no `fn delete` / `fn clear`.
8. **Keychain access prompts the OS unlock dialog**. Don't cache secrets
   in process memory beyond a single tool call's lifetime. `zeroize` after
   use via the `Secret` newtype.
9. **No telemetry**. No analytics. No "phone home" check-for-updates. The
   user updates via package manager. (The fork's app differs: see the
   release-update rule under "This fork: agentkeys".)
10. **Refuse to start** if any preset references a secret name that does
    not exist in the keychain. Fail loudly, never silently. Load-once-and-
    freeze the config in the MCP server to defeat TOCTOU.
11. **The free OSS binary remains fully functional forever**. No artificial
    gating, no "premium feature flags" baked in. Trust is the moat.

## What NOT to do

- Do **not** implement your own crypto. Use the OS keychain. (The fork's
  vault adds vetted crates on top of it; see the fork's rules.)
- Do **not** add cloud sync, even as opt-in, in the OSS binary. Hosted
  services are a separate (closed-source) product.
- Do **not** add multi-user or team features. Roles for one person's agents
  are the fork's purpose and live in `broker/`, not here.
- Do **not** auto-update. (The fork's app installs a release only when the
  person asks; see the release-update rule under "This fork: agentkeys".)
- Do **not** depend on Docker, Postgres, Redis, or any external service.
- Do **not** make the binary larger than ~20 MB.
- Do **not** add a "store anything" mode. Only secrets that map to presets
  or to wrapped servers (`server/<name>/<VAR>`) get stored.
- Do **not** let a config entry name the keychain entry a wrapped server
  (`mcp-warden run`) receives, or take secret values as CLI arguments.
  Otherwise anyone who can edit the config or run the CLI — the agent
  included — can bind a preset's secret to a command of their choosing.
- Do **not** cripple the OSS version to drive paid upgrades. Paid features
  must be additive (hosted infrastructure, team coordination), never gates
  on local single-user functionality.
- Do **not** take a security decision from the inherited environment
  (`HOME`, `PATH`, `SystemRoot`, proxies, …): whoever starts the process —
  the agent included — chooses it. Use `src/osenv.rs` (account home,
  Windows known folders), and start child processes with a cleared or
  pinned environment (threat model T11).
- Do **not** print to **stdout** in the MCP server. stdout is the JSON-RPC
  protocol channel. Logs go to stderr only. There is an integration test
  (`tests/mcp_integration.rs::stdout_contains_only_json`) that pins this.

## How to navigate this repo

The trait seams and everything config validation needs live in the
`mcp-warden-core` crate (`core/src/`); the binary crate (`src/`) has the
implementations that talk to the outside world.

- `core/src/secret.rs` — `Secret` newtype, the zeroize boundary.
- `core/src/keychain/` — `KeychainStore` trait + impls.
- `core/src/config.rs` — TOML schema, validation, `load_and_validate`.
- `core/src/commands.rs` — named SSH commands: template checks at startup,
  `render` for `ssh_run`.
- `core/src/stamp.rs` — confirmations of `auto` presets and wrapped servers
  (HMAC stamps), records of stored OAuth2 refresh tokens (rotation writes
  back only over a recorded value); `is_reserved_name` (`stamp/`, `audit/`).
- `core/src/audit/` — append-only event log; `chain.rs` is the hash chain,
  `anchor.rs` its keychain anchor.
- `core/src/presets/` — preset source abstraction.
- `core/src/fslock.rs` — lock files shared between mcp-warden processes.
- `core/src/approval/` and `src/approval/` — the transport trait and
  sanitisation helpers; the dialog, notification, TUI and Telegram
  transports.
- `src/executor/` — composition root for action execution;
  `policy.rs` decides "would this call be allowed" for the tools and the
  `preset test` simulator alike, `auth.rs` / `oauth2.rs` carry HTTP
  credentials, `lock.rs` is the kill switch.
- `src/osenv.rs` — the account's home directory, its own config dir (where
  the kill switch also lives) and Windows system directories from the OS,
  never from environment variables.
- `src/logging.rs` — the stderr log filter: other crates are capped at
  INFO whatever `RUST_LOG` says (they log payloads at debug).
- `src/scan/` — `mcp-warden scan` (read-only plaintext-key finder; output
  never carries secret material).
- `src/mcp/` — `rmcp` server wiring + tool definitions; `generated.rs`
  builds the per-command tools.
- `src/cli/` — `clap` subcommands (`import`, `run` / `server` for wrapped
  MCP servers, `lock` / `unlock`, `audit verify`, …).
- `tests/` — CLI integration (`assert_cmd`) + MCP integration (raw stdio
  framing); `tests/corpus/` holds the hostile-input corpora.
- `fuzz/` — cargo-fuzz targets (own workspace, nightly).

## Conventions

- **Commit messages**: Conventional Commits (`feat:`, `fix:`, `test:`,
  `refactor:`, `docs:`, `chore:`). Reference spec or invariant numbers in
  the body when implementing security-critical code.
- **One logical change per commit**.
- **Per-step quality gate**: `cargo fmt --check && cargo clippy
  --all-targets -- -D warnings && cargo test`. Never `--no-verify`.
- **TDD for executable code**. Setup-only tasks (scaffold, docs, CI) skip
  TDD.
- **Tool descriptions are pinned with `insta` snapshots** — they're
  user-facing security copy.

## Release scope

The first release of `mcp-warden mcp` ships the following MCP tools:

- `list_presets` — enumerate scoped actions.
- `proxy_http` — credential-injected HTTP request against an allow-listed
  base URL / method / path.
- `get_secret_for_env` — reveal a single secret to the agent on explicit
  approval (escape hatch for legacy CLI tools that read from env).
- `ssh_exec` — run a regex-allow-listed command on a host whose key is
  pinned in `~/.ssh/known_hosts`.
- `ssh_run` — run one of an SSH preset's named commands (fixed template,
  typed parameters); with `expose_as_tools` also one tool per command.
- `sftp_transfer` — get/put a file along an allow-listed path.
- `db_query` — execute a named query (Postgres, MySQL, Redis) defined in
  the preset.

The `ssh_exec` / `sftp_transfer` / `db_query` tools were originally tagged
Phase 2 and gated on explicit human sign-off; that sign-off has been given
and they are part of the first release. Time-boxed approval windows, the
TUI approval transport, and host-key verification ship with them.

Future, still-gated work (NOT in this release without renewed sign-off):
Homebrew tap and packaging, multi-IDE deep setup guides, `doctor`
expansion (auto-fix), and any hosted/closed-source paid features
described in `docs/open-core.md`.
