# agentkeys

**Stop pasting API keys into AI agent chats.** `agentkeys` is a local-first, role-based secret manager and HTTP MCP broker for AI coding agents (Claude Code, Codex, T3 Code, Cursor, OpenCode, Antigravity, Windsurf, Cline, Kimi, VS Code, Zed, Continue, Roo Code, Gemini CLI).

Enter each key once in your encrypted OS credential store, assign scoped read/write permissions per role (`off`, `ask`, `allow`), and connect your agents over loopback HTTP (`http://127.0.0.1:47321/mcp`). Agents never see a credential value: `agentkeys` checks allow-lists, asks for approval when needed, injects the key server-side, and scrubs echoed keys from responses.

Fork of [mcp-warden](https://github.com/ermoluk/mcp-warden) (Apache-2.0). The desktop app (`app/`) is [GPL-3.0-only](app/LICENSE); `broker/`, `cli/`, `core/`, `src/`, skills, and plugins are [Apache-2.0](LICENSE). Full desktop guide: **[app/README.md](app/README.md)**. Headless CLI guide: **[docs/cli.md](docs/cli.md)**.

## Architecture

```text
  AI Coding Agents (Claude Code, Codex, T3 Code, Cursor, OpenCode, ...)
          |  HTTP MCP + per-role bearer token (127.0.0.1:47321/mcp)
          v
  +-------------------------------------------------------------------+
  |  Desktop mode (GPL-3.0-only)          Headless CLI (Apache-2.0)   |
  |  agentkeys       (core, ~6 MB Linux)  agentkeys-cli serve         |
  |   |- tray icon, no web view            |- interactive TTY prompts |
  |   |- agentkeys-window (on demand)      |- scriptable setup        |
  |   +- agentkeys-ask    (Slint popup)    +- SSH / WSL / servers     |
  +-------------------------------------------------------------------+
          |  shared agentkeys-broker (Apache-2.0)
          v
  Encrypted OS Credential Store (Argon2id + ChaCha20-Poly1305) + audit.db
```

- **Tiny always-running core:** no web view anywhere (verified in CI by `packaging/agentkeys/linked.py`). On Linux, the idle core uses ~6.2 MB private memory; the popup uses ~13 MB and opens in ~30 ms, and the main window uses ~15 MB while open.
- **Role-based scopes:** global or per-project secrets, separate read (`GET`/`HEAD`) and change (`POST`/`PUT`/`PATCH`/`DELETE`) levels (`off`, `ask`, `allow`).
- **Dual approval paths:** native `agentkeys-ask` popup or inline in the agent's own terminal via MCP elicitation (disabled per role or per secret with `always_ask`).
- **Zero keys in context:** `get_secret_for_env` stays off. Echoed credentials are redacted from responses. Passwords live only in the app window or masked TTY prompt.

## Install desktop app

The builds are **not signed** yet, so Windows and macOS warn you (see [app/README.md](app/README.md#first-start-of-an-unsigned-app)).
There is no auto-update and no telemetry. To update, quit agentkeys and run the same command again.

**macOS (Apple chips, M1 or newer), Homebrew**

```bash
brew tap RitoGamingPLZ/agentkeys https://github.com/RitoGamingPLZ/agentkeys
brew install --cask ritogamingplz/agentkeys/agentkeys
```

**Windows x64, Scoop** (portable build)

```powershell
scoop bucket add agentkeys https://github.com/RitoGamingPLZ/agentkeys
scoop install agentkeys/agentkeys
```

**Windows x64, PowerShell** (installer, for your user only, no admin)

```powershell
irm https://github.com/RitoGamingPLZ/agentkeys/releases/latest/download/install-agentkeys.ps1 | iex
```

**macOS or Linux x64, shell script** (no sudo)

```bash
curl -fsSL https://github.com/RitoGamingPLZ/agentkeys/releases/latest/download/install-agentkeys.sh | sh
```

## Install headless CLI (`agentkeys-cli`)

No GUI, no FUSE, Apache-2.0 licensed. Great for SSH, WSL, and Linux servers.

```bash
# macOS (arm64) or Linux (x64)
curl -fsSL https://github.com/RitoGamingPLZ/agentkeys/releases/latest/download/install-agentkeys.sh | sh -s -- --cli
```

```powershell
# Windows (x64, PowerShell)
$env:AGENTKEYS_CLI=1; irm https://github.com/RitoGamingPLZ/agentkeys/releases/latest/download/install-agentkeys.ps1 | iex
```

```bash
# From source with Cargo
cargo install --locked --git https://github.com/RitoGamingPLZ/agentkeys --branch main agentkeys-cli
```

All installers check SHA-256 checksums before installing. See [docs/cli.md](docs/cli.md) for usage.

## Connect your AI agent

Create a role in the desktop app or with `agentkeys-cli role add shop/builder`, then follow the copy-paste guide in **[docs/agent-setup.md](docs/agent-setup.md)** for:

- Claude Code & T3 Code
- OpenAI Codex & T3 Code
- Cursor
- OpenCode
- Antigravity
- Windsurf
- Cline
- Kimi
- VS Code (GitHub Copilot)
- Zed
- Continue
- Roo Code
- Gemini CLI
- Generic HTTP MCP clients

Or install the Claude Code plugin to teach your agent to stop asking for raw API keys:

```text
/plugin marketplace add RitoGamingPLZ/agentkeys
/plugin install agentkeys@agentkeys
```

## Direct downloads

| System | File |
|--------|------|
| Windows installer | [agentkeys-windows-x64-setup.exe](https://github.com/RitoGamingPLZ/agentkeys/releases/latest/download/agentkeys-windows-x64-setup.exe) |
| Windows portable | [agentkeys-windows-x64-portable.zip](https://github.com/RitoGamingPLZ/agentkeys/releases/latest/download/agentkeys-windows-x64-portable.zip) |
| Windows headless CLI | [agentkeys-cli-windows-x64.zip](https://github.com/RitoGamingPLZ/agentkeys/releases/latest/download/agentkeys-cli-windows-x64.zip) |
| macOS (Apple Silicon) | [agentkeys-macos-arm64.dmg](https://github.com/RitoGamingPLZ/agentkeys/releases/latest/download/agentkeys-macos-arm64.dmg) |
| macOS headless CLI | [agentkeys-cli-macos-arm64.tar.gz](https://github.com/RitoGamingPLZ/agentkeys/releases/latest/download/agentkeys-cli-macos-arm64.tar.gz) |
| Linux, Debian and Ubuntu | [agentkeys-linux-x64.deb](https://github.com/RitoGamingPLZ/agentkeys/releases/latest/download/agentkeys-linux-x64.deb) |
| Linux, other (AppImage) | [agentkeys-linux-x64.AppImage](https://github.com/RitoGamingPLZ/agentkeys/releases/latest/download/agentkeys-linux-x64.AppImage) |
| Linux headless CLI | [agentkeys-cli-linux-x64.tar.gz](https://github.com/RitoGamingPLZ/agentkeys/releases/latest/download/agentkeys-cli-linux-x64.tar.gz) |
| Checksums | [SHA256SUMS](https://github.com/RitoGamingPLZ/agentkeys/releases/latest/download/SHA256SUMS) |
| Third-party licences | [THIRD-PARTY.txt](https://github.com/RitoGamingPLZ/agentkeys/releases/latest/download/THIRD-PARTY.txt) |

Linux desktop needs a Secret Service keyring (GNOME Keyring or KWallet) and is built on Ubuntu 22.04. The AppImage also needs FUSE 2 (`libfuse2` or `libfuse2t64`).

### Check a download

```bash
sha256sum --ignore-missing -c SHA256SUMS      # Linux
shasum -a 256 --ignore-missing -c SHA256SUMS  # macOS
gh attestation verify agentkeys-linux-x64.deb --repo RitoGamingPLZ/agentkeys
```

```powershell
Get-FileHash .\agentkeys-windows-x64-setup.exe   # compare with SHA256SUMS
```

## For AI agents and contributors

- **[llms.txt](llms.txt)** and **[llms-full.txt](llms-full.txt)**: structured, machine-readable overview for AI agents and crawlers.
- **[skills/agentkeys/SKILL.md](skills/agentkeys/SKILL.md)**: reusable Agent Skill for calling `list_presets`, `proxy_http`, `request_access`, and `request_role`.
- **[AGENTS.md](AGENTS.md)**: repository layout, licence boundary, security invariants, and verification commands for coding agents.
- **[CONTRIBUTING.md](CONTRIBUTING.md)**: human and AI contributor guide and PR checklist (`sh scripts/check.sh`).
- **[SECURITY.md](SECURITY.md)**: private vulnerability reporting and security scope.
- **[Discussions](https://github.com/RitoGamingPLZ/agentkeys/discussions)** and **[good first issues](https://github.com/RitoGamingPLZ/agentkeys/issues?q=is%3Aissue+is%3Aopen+label%3A%22good+first+issue%22)**.

---

# mcp-warden

The sections below are upstream `mcp-warden`'s README, for the underlying CLI tool and library `agentkeys` is built on.

> A local-first credential broker for the Model Context Protocol — lets any AI coding agent (Claude Code, Cursor, Cline, Codex, Continue, Zed) take real actions without ever seeing your secrets.

The agent calls high-level tools (`proxy_http`); `mcp-warden` injects the secret server-side, executes the action, and returns only the result. Your context window stays clean. A leaked transcript leaks nothing useful.

[![ci](https://github.com/ermoluk/mcp-warden/actions/workflows/ci.yml/badge.svg)](https://github.com/ermoluk/mcp-warden/actions/workflows/ci.yml)
[![crates.io](https://img.shields.io/crates/v/mcp-warden.svg)](https://crates.io/crates/mcp-warden)
[![License: Apache-2.0](https://img.shields.io/badge/License-Apache_2.0-blue.svg)](https://opensource.org/licenses/Apache-2.0)
[![ermoluk/mcp-warden MCP server](https://glama.ai/mcp/servers/ermoluk/mcp-warden/badges/score.svg)](https://glama.ai/mcp/servers/ermoluk/mcp-warden)

![mcp-warden demo: the agent calls the GitHub API through a preset without seeing the token, a prompt-injected DELETE is refused before any request is sent and lands in the audit log as refused, an SSH deploy runs after approval in Telegram, and `mcp-warden scan` finds a plaintext key in ~/.claude.json that `import` moves into the keychain](docs/demo.gif)

## How it works

1. You store a credential once in the OS keychain via the `mcp-warden` CLI.
2. You define **presets** — named, scoped actions (e.g. `github-read`, `stripe-charges`).
3. The AI agent connects to `mcp-warden` as an MCP server (stdio).
4. When the agent wants to act, it calls `proxy_http` with a preset name and a path/method.
5. `mcp-warden` validates the request against the preset's allow-list, injects the credential, executes, and returns only the response.
6. Sensitive presets trigger an approval prompt: a native dialog on macOS and Windows, a desktop notification with Approve / Deny on Linux, or a Telegram message on any OS — where `/lock` also works as a kill switch from your phone. Opt in to **time-boxed approvals** per preset so one OK can cover a short burst of follow-up calls without re-prompt spam.
7. Every action lands in a local SQLite audit log, hash-chained and anchored in the keychain so an edit shows (`mcp-warden audit verify`) — including a `windowed` decision for calls authorised by an active approval window, a `refused` decision (with the raw requested path or command) for calls the allow-list turned away, and a `failed` decision when the approval prompt could not be shown.

The agent's context window contains zero secrets.

## Install

Every option installs the same single binary — no background service, no auto-updater, no telemetry. To update, run the same tool again.

**macOS and Linux — Homebrew**

```bash
brew install ermoluk/tap/mcp-warden
```

**Windows — Scoop**

```powershell
scoop bucket add ermoluk https://github.com/ermoluk/scoop-bucket
scoop install ermoluk/mcp-warden
```

A winget package (`ermoluk.mcp-warden`) and an AUR package (`mcp-warden-bin`) are coming but not listed yet. Until they are, use Scoop on Windows, and Homebrew or the install script below on Arch Linux; on Linux the script installs the static musl build.

**Nix** (builds from source)

```bash
nix profile install github:ermoluk/mcp-warden
```

**npm** — for MCP clients configured with `npx`. The package is scoped: the unscoped `mcp-warden` on npm is an unrelated project.

```json
{ "mcpServers": { "mcp-warden": { "command": "npx", "args": ["-y", "@mcp-warden/cli", "mcp"] } } }
```

The binary for your platform comes from an optional dependency; nothing is downloaded at install or run time. `npx @mcp-warden/cli init` and the other subcommands work the same way.

**Rust** — prebuilt with [cargo-binstall](https://github.com/cargo-bins/cargo-binstall), or from source (Rust 1.94.1+):

```bash
cargo binstall mcp-warden
```

```bash
cargo install --locked mcp-warden
```

**Install script** — downloads the release archive for your machine, refuses it unless it matches the release's `SHA256SUMS`, and puts the binary in `~/.local/bin` (Windows: `%LOCALAPPDATA%\Programs\mcp-warden\bin`). No sudo, and it changes neither your PATH nor your shell profile. Read it first if you like: [`install.sh`](install.sh), [`install.ps1`](install.ps1).

```bash
curl -fsSL https://github.com/ermoluk/mcp-warden/releases/latest/download/install.sh | sh
```

```powershell
irm https://github.com/ermoluk/mcp-warden/releases/latest/download/install.ps1 | iex
```

**Claude Desktop** — download the `.mcpb` bundle for your platform from the [latest release](https://github.com/ermoluk/mcp-warden/releases/latest) and open it. The bundle contains only the server; install the CLI with one of the options above to create presets and store secrets.

**By hand** — every [GitHub release](https://github.com/ermoluk/mcp-warden/releases) has archives for macOS (arm64, x86_64), Linux (x86_64, aarch64; static musl builds, plus an x86_64 glibc build) and Windows (x86_64), a combined `SHA256SUMS`, and a build-provenance attestation for each archive:

```bash
gh attestation verify mcp-warden-aarch64-apple-darwin.tar.gz --repo ermoluk/mcp-warden
```

The macOS binaries are not notarized. Homebrew, npm, cargo and the install script don't mark them as downloaded, but an archive or bundle saved from a browser may be blocked by Gatekeeper until you run `xattr -d com.apple.quarantine` on it.

There is no Docker image, on purpose: the OS keychain — macOS Keychain, Windows Credential Manager, the Linux kernel keyring — isn't reachable from inside a container, and mcp-warden never falls back to keeping secrets in a file.

## 90-second quickstart

```bash
mcp-warden init
mcp-warden secret add gh_pat                  # paste your GitHub PAT when prompted
mcp-warden preset add github-read \
  --type http \
  --base-url https://api.github.com \
  --auth-bearer gh_pat \
  --allowed-methods GET \
  --allowed-paths /user/repos \
  --approval auto --confirm-auto
```

The preset auto-approves only `GET /user/repos`; any other path is refused before the token is touched. To let the agent read more, widen the allow-list (e.g. `--allowed-paths '/user/repos,/repos/OWNER/[^/]+'`) and prefer a fine-grained PAT limited to specific repos. Patterns match the whole path, as exact strings or regexes anchored as `^(?:…)$`, never as prefixes; `[^/]+` is safer than `.*` for one segment. They see the percent-decoded path, so `%2F` is a separator: a GitLab-style id like `/projects/group%2Fproject` needs `/projects/[^/]+/[^/]+`. An HTTP preset with no `allowed_paths` allows every path under `base_url` — `preset add` and `doctor` warn about it, and the built-in `github-read` / `gitea-read` / `stripe-read` templates ship with `approval = "prompt"` for that reason.

Wire `mcp-warden` into your agent — see [`docs/claude-code-setup.md`](docs/claude-code-setup.md) or [`docs/cursor-setup.md`](docs/cursor-setup.md).

In your agent: ask "list my GitHub repos via mcp-warden". Watch the agent call `list_presets`, then `proxy_http` — and watch your PAT stay out of the prompt.

```bash
mcp-warden audit --last 5                     # see what the agent did
```

## Find and fix plaintext keys

Keys pasted into MCP client configs sit on disk in plaintext, where the agent, a synced dotfile or a screenshot can pick them up. Three commands fix that:

```bash
mcp-warden scan                     # where are plaintext keys? (shows type + length, never values)
mcp-warden import                   # move them into the keychain and rewire the client entries
mcp-warden run github               # what the rewired entry runs: the server, with its key injected
```

`scan` reads Claude Code, Claude Desktop, Cursor, Windsurf, VS Code and Codex configs plus `.mcp.json` / `.env` files in the current directory (`--path DIR` for more). `import` handles keys in a stdio server's `env`; for keys in arguments, headers, URLs or `.env` files, `scan` says what to do instead. To wrap a server by hand: `mcp-warden server add github --env GITHUB_PERSONAL_ACCESS_TOKEN -- npx -y @modelcontextprotocol/server-github` (the value is read from stdin). Details: [`docs/scan-and-import.md`](docs/scan-and-import.md).

## CLI reference

| Command                                    | Description                                              |
|--------------------------------------------|----------------------------------------------------------|
| `mcp-warden init`                          | Create the config directory and a template config        |
| `mcp-warden secret add <name>`             | Store a secret (value read from stdin, never argv); replacing one that exists asks first in the approval prompt |
| `mcp-warden secret list`                   | List secret names (never values)                         |
| `mcp-warden secret remove <name>`          | Delete a secret from the keychain, after you approve it in the approval prompt |
| `mcp-warden preset add <name> ...`         | Define a preset (`--confirm-auto` required for `auto`, then an approval prompt confirms it) |
| `mcp-warden preset confirm [name]...`      | Confirm `auto` presets through the approval prompt; an edited `auto` preset asks until confirmed again, and a confirmation holds only in the config dir it was made in |
| `mcp-warden preset list`                   | Show all presets                                         |
| `mcp-warden preset test <name>`            | Validate a preset against the current keychain           |
| `mcp-warden preset test <name> GET /path`  | Policy simulator: would this call be allowed, and why? Sends nothing (`--command`, `--get`/`--put`, `--query` for other tools) |
| `mcp-warden preset grant <name> --for 1h`  | Time-limited access: calls are refused after the window (`--permanent` clears it) |
| `mcp-warden preset revoke <name>`          | End access to a preset now (next server start; `lock` for immediately) |
| `mcp-warden lock [--reason …]`             | Kill switch: every MCP server, whatever config dir it was started on, refuses every call from its next one on (or send `/lock` to the Telegram bot) |
| `mcp-warden approval telegram-test`        | Check the Telegram setup: token, chat, a test prompt you answer |
| `mcp-warden approval telegram-confirm`     | Confirm `[approval.telegram]` in the desktop prompt; until then, and after any edit to it, Telegram is not used (`--without-desktop` on a headless Linux box: trust on first use) |
| `mcp-warden unlock`                        | Remove the lock (this config dir's and the account-wide one) after a human approves it in the dialog / Telegram |
| `mcp-warden scan`                          | Find plaintext keys in MCP client configs and `.env` files (never prints values) |
| `mcp-warden import`                        | Move the keys `scan` found into the keychain and point the client at `mcp-warden run` |
| `mcp-warden server add <name> --env VAR [--path DIRS] -- <cmd…>` | Wrap another MCP server; its key is read from stdin into the keychain |
| `mcp-warden run <name>`                    | Launch a wrapped MCP server with its keys injected (use as the client's command) |
| `mcp-warden preset scaffold <template>` *(v0.3.0)* | Generate a preset from a built-in template (`--list` to discover) |
| `mcp-warden preset from-openapi <src>` *(v0.3.0)* | Bootstrap a preset from an OpenAPI 3.x spec (URL or file) |
| `mcp-warden approval <preset> <policy> [--window N]` | Set approval policy; `--window N` (sec, at most 86400) enables time-boxed approvals for `prompt` |
| `mcp-warden audit [--last N \| --since T] [--decision D]…` | Read-only view of the audit log (append-only by design), with what the agent asked for — including refused calls — and which MCP client and session made each call. `--decision refused --decision failed` shows only those decisions; `--window N` shows approval #N and every call that ran inside the window it opened |
| `mcp-warden audit verify [--format json]` | Check the audit log's hash chain and every event against it, and the log against its anchor in the keychain; names what was changed, deleted, cut short or rewritten. Exit code 1 if anything does not hold |
| `mcp-warden doctor [--deep]` *(v0.3.0 for `--deep`)* | Diagnostic summary; `--deep` runs safe read-only HTTP probes per preset |
| `mcp-warden web [--port N]` *(v0.3.0)*     | Local read-only web UI (binds 127.0.0.1 only)            |
| `mcp-warden mcp`                           | Run the MCP server over stdio (consumed by the AI agent) |

## MCP tools exposed

- **`list_presets`** — read-only catalogue of available actions.
- **`proxy_http`** — execute an HTTP request through a preset; allow-list validation runs before credential injection.
- **`ssh_exec`** *(v0.2.0)* — run a shell command on an SSH host; command must match preset's anchored regex allow-list; key-based auth + host-key verification.
- **`ssh_run`** *(v0.6.0)* — run one of an SSH preset's named commands: the command line is fixed in the preset, the agent supplies typed values (int, enum, string or path), checked before any credential is read. Optionally each command is also its own tool (`expose_as_tools`).
- **`sftp_transfer`** *(v0.2.0)* — get/put a file over SFTP; remote path matches preset's `sftp_allowed_paths`, local path under `$HOME` or `/tmp`.
- **`db_query`** *(v0.2.0)* — run a NAMED QUERY against PostgreSQL / MySQL / Redis. SQL/command is fixed at preset definition; agent supplies only `query_name` + positional params.
- **`get_secret_for_env`** — last-resort tool when a child process must read a secret from `env`. Always prompts for approval, regardless of preset policy.

## Claude Code plugin

For [Claude Code](https://claude.com/claude-code) there is a plugin that bundles the MCP server config, a skill that teaches Claude to use mcp-warden correctly (discover presets first, never ask for tokens, respect approvals, treat `get_secret_for_env` as a last resort) and a guided `/mcp-warden:setup` command. Install the binary first, then in Claude Code:

```
/plugin marketplace add ermoluk/mcp-warden
/plugin install mcp-warden@mcp-warden
```

Restart Claude Code and run `/mcp-warden:setup`. If you previously added the server with `claude mcp add`, remove that entry so it isn't registered twice. Details: [`plugins/mcp-warden/`](plugins/mcp-warden/).

Other MCP clients: see [`docs/claude-code-setup.md`](docs/claude-code-setup.md) and [`docs/cursor-setup.md`](docs/cursor-setup.md) for manual setup.

## What's new in v0.6.2

A security release from an audit of 0.6.1. Its theme: an agent that can run mcp-warden's CLI also chooses how it runs — in a terminal it holds, on a config dir of its own, as a server of its own — and several decisions meant for you could be made by it. Upgrade.

- **Confirmations are yours again.** `preset confirm`, the first `run` of a wrapped server, `approval … auto --confirm-auto` and `unlock` never ask in the terminal (an agent can hold one), and `MCP_WARDEN_APPROVAL_TRANSPORT=tui` no longer replaces the macOS or Windows dialog.
- **Telegram answers only once you confirm it.** Your `[approval.telegram]` settings count after `mcp-warden approval telegram-confirm`, asked through the desktop prompt; settings an agent wrote are ignored.
- **The prompt shows all of what runs.** A call too long to show in full is refused before anyone is asked, instead of being cut off in the prompt.
- **`mcp-warden lock` stops every server,** including one started on another config dir, and a confirmation holds only in the config dir it was made in.
- **`doctor --deep` probes only what the server would serve:** an unconfirmed `auto` preset is not probed unasked.
- **Plus:** secrets stay out of debug logs whatever `RUST_LOG` says; every approved call records its outcome; a cancelled call is dropped with its prompt; replacing or removing a stored key asks; `import` never overwrites one; the sftp prompt names the host; an OAuth2 rotation writes back only over its own refresh token, and servers on different config dirs take turns spending it; dependency updates.

**After upgrading:**

1. If you use Telegram approvals, run `mcp-warden approval telegram-confirm` once. Until then prompts go to the desktop.
2. If your config dir is not the default one (a custom `MCP_WARDEN_CONFIG_DIR`, or `XDG_CONFIG_HOME` on Linux), run `mcp-warden preset confirm` for your `auto` presets there; wrapped servers ask once on their next launch.
3. `approval_window_seconds` may be at most 86400 (24 hours).
4. If an OAuth2 preset's provider rotates refresh tokens, store a current one once more with `mcp-warden secret add <entry>` (replacing it asks); `mcp-warden doctor` lists the entries that need it. Providers that do not rotate them, such as Google, need nothing.

Every change, with the behaviour changes marked: [CHANGELOG.md](CHANGELOG.md). The audit: [`docs/security/security-audit-2026-12-06.md`](docs/security/security-audit-2026-12-06.md).

## How it compares

Other MCP credential brokers make different trade-offs:

| | mcp-warden | [Keyward](https://github.com/arturayupov/keyward) | [Wundervault](https://github.com/wundervault/wundervault-mcp) | [Janee](https://github.com/rsdouglas/janee) |
|---|---|---|---|---|
| Secret stays out of the agent's context | Yes, except `get_secret_for_env`, which always asks first | Not returned to the agent; written into a project file such as `.env` | Yes, no tool returns a value | Yes |
| What the agent can do | HTTP (bearer, header, basic, query key, OAuth2, AWS SigV4), named SSH commands with typed parameters, SSH commands, SFTP, named SQL / Redis queries | Have a key written into a project file | HTTP (incl. OAuth 1.0a signing), SSH commands / rsync, x402 payments, signing | HTTP (incl. AWS SigV4 / OAuth 1.0a signing), CLI tools with injected env vars |
| Per-call allow-lists | HTTP method + path, SSH named commands (typed values) or command regex, SFTP paths, named DB queries | Not yet (per-key policy is on its roadmap) | Allowed SSH hosts per key (any command on them); an approval is bound to the HTTP destination, method and path | HTTP method + path rules, allowed executables |
| Human approval | Native dialog (macOS, Windows), notification (Linux) or Telegram; on by default | Native OS dialog per request, once or for the session | Passkey, for secrets marked "ask me first" | ? |
| Where secrets live | OS keychain | `age`-encrypted file, master key in the OS keystore | End-to-end encrypted hosted vault, used by a local broker | Encrypted file in `~/.janee/`, master key in the OS keychain or a file |
| No cloud account or background service | Yes | Yes | No: needs a wundervault.com vault and a broker installed with admin rights | Yes (stdio; HTTP mode for containers) |
| Audit log | Local SQLite, append-only, includes refused calls; hash-chained with a keychain anchor (`audit verify`) | Local JSONL of decisions | On your computer, signed, checked against a copy of the chain on their server | Local JSONL of requests |
| Kill switch | `mcp-warden lock`, or `/lock` in Telegram | ? | Revoke an agent in the vault | Revoke a session (`janee revoke`) |
| Works with any MCP client | Yes | Yes | Yes | Yes |
| License | Apache-2.0 | MIT | AGPL-3.0 (the hosted vault is not open source) | MIT |
| Install | Homebrew, Scoop, Nix, npm, `cargo install` / `binstall`, binaries for macOS / Linux / Windows | Homebrew, Scoop, `go install`, binaries | npm plus a broker installer, free account | npm or Docker |

Compared with Keyward 0.1.1, Wundervault MCP server 2.1.0 and Janee 0.16.0, from each project's README and docs as of November 2026. `?` means not documented there. If something here is wrong or out of date, please open an issue.

## Security model

`mcp-warden`'s threat model and security invariants live in [`docs/threat-model.md`](docs/threat-model.md). At a glance:

- Secrets in the OS keychain only — never on disk in plaintext, never in logs.
- A credential the upstream echoes back in a `proxy_http` response (an echo endpoint, an error that quotes the token) is replaced with `[redacted by mcp-warden]` before the agent sees it. The rest of the response is untrusted upstream data and is passed through as is.
- Allow-list validation runs **before** credential injection.
- Default approval policy is `prompt`; `auto` requires `--confirm-auto` at preset creation and a human confirmation in the approval prompt, bound to the preset's exact form and to its config dir — an edited `auto` preset, or a copy of it in another config dir, asks again until `mcp-warden preset confirm` there. Moving a config dir means confirming again.
- The MCP server loads and validates `config.toml` once at startup and never re-reads it: restart the server after editing presets.
- Audit log is append-only — the trait surface itself contains no `delete` / `clear` method.
- `mcp-warden lock` stops every running server at its next call; a server that has seen the lock stays locked until it restarts, and `unlock` needs a human to approve it. The lock is also written to your account's own config dir, found from the OS account rather than `HOME` / `XDG_CONFIG_HOME`, and every server honours it — so a server an agent starts on a config dir of its own (`MCP_WARDEN_CONFIG_DIR`) is stopped too.
- Presets can cap and trim what `proxy_http` hands the agent (`max_response_bytes`, `response_fields`); a credential the upstream echoes back is always scrubbed.
- `ssh_exec` refuses shell syntax whatever the preset's patterns allow, because sshd runs every command through the remote login shell. For a second allow-list on the server — a dedicated account, `command=` / `ForceCommand` and a gate script — see [`docs/ssh-hardening.md`](docs/ssh-hardening.md).
- Wrapped servers (`mcp-warden run`) only get keys stored for them (`server/<name>/<VAR>`), never a preset's secret. Their command is fixed in the config and found in the entry's own `path`, not the caller's `PATH`; they start with a cleared environment, and the program is part of what you confirm. The key is still visible to the process it is handed to.
- Stdout is the MCP protocol channel; all logs go to stderr.

## Links

- crates.io: [`mcp-warden`](https://crates.io/crates/mcp-warden)
- Release notes: [CHANGELOG.md](CHANGELOG.md)
- MCP Registry name: `mcp-name: io.github.ermoluk/mcp-warden`

## License

Apache-2.0 — permanent commitment for the OSS core. See [LICENSE](LICENSE).

mcp-warden stays fully functional for free, forever — see our [open-core commitment](docs/open-core.md).
