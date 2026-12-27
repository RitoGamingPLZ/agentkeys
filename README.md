# agentkeys

**Stop pasting API keys into AI agent chats.** `agentkeys` is a local-first, role-based secret manager and HTTP MCP broker for AI coding agents (Claude Code, Codex, T3 Code, Cursor, OpenCode, Antigravity, Windsurf, Cline, Kimi, VS Code, Zed, Continue, Roo Code, Gemini CLI).

Enter each key once into your encrypted OS credential store, assign scoped read and write permissions per role (`off`, `ask`, `allow`), and connect your agents over loopback HTTP (`http://127.0.0.1:47321/mcp`). Agents never see a secret value: `agentkeys` checks allow-lists, asks for approval when needed, injects the key server-side, and scrubs echoed keys from responses.

Full desktop guide: **[app/README.md](app/README.md)**. Headless CLI guide: **[docs/cli.md](docs/cli.md)**. Agent setup snippets: **[docs/agent-setup.md](docs/agent-setup.md)**.

## How it works

1. **Create a password-locked vault.** Choose a password (at least 10 characters). `agentkeys` wraps a random 256-bit vault key with Argon2id and ChaCha20-Poly1305 and keeps encrypted secrets in your OS credential store (Windows Credential Manager, macOS Keychain, or Linux Secret Service).
2. **Add scoped secrets.** Each secret is global or tied to one project, pinned to one HTTPS base URL, and can limit allowed path regexes, require `always_ask`, attach static non-secret headers (for example Anthropic or Notion version headers), or encode request bodies as form data (for example Stripe). 17 built-in service templates fill in common API addresses and auth headers automatically.
3. **Create roles for each job.** Roles (`<project>/<name>`) get their own bearer token (`ak_...`) and separate `read` (`GET`/`HEAD`) and `write` (`POST`/`PUT`/`PATCH`/`DELETE`) grants (`off`, `ask`, `allow`). A session starts with its token's role, and you can grant extra roles of the same project for one session or permanently (`also`), either from the role panel or when an agent calls `request_role`.
4. **Approve sensitive calls.** When a grant is `ask`, you approve in the native Slint popup (`agentkeys-ask`, with a 900 ms accidental-click guard, scroll-to-end gate, and Wayland layer-shell support that does not steal keyboard focus) or inline in the agent's terminal via MCP form elicitation (Claude Code, Codex, T3 Code). "Allow for 15 minutes" covers one secret, one session, and reading or changing separately. Denials apply backoff cooldowns (5 s, 15 s, 1 min, 5 min).
5. **Add missing keys without chat leaks.** When an agent lacks access, it calls `request_access`. Clicking **Add secret** opens the form prefilled with the project, name, auth type, and role grant (using `agentkeys`' own URL for known services; an agent-suggested URL is filled in only if you click **Use this address**). You paste the key once, save, and the waiting agent continues.

## MCP tools

Agents connected to `http://127.0.0.1:47321/mcp` see four tools:

| Tool | Purpose |
|------|---------|
| `list_presets` | List the secrets and read/write permissions available to the session. |
| `proxy_http` | Send an HTTP request through a permitted secret preset with server-side credential injection and response redaction. |
| `request_role` | List other roles in the project or ask the user to grant one for this session or for good (never answered in the agent's terminal). |
| `request_access` | Ask the user to add a missing secret or grant access; accepts no secret value. |

`get_secret_for_env` stays disabled in both `agentkeys` and `agentkeys-cli`.

## Architecture

```text
  AI Coding Agents (Claude Code, Codex, T3 Code, Cursor, OpenCode, ...)
          |  HTTP MCP + per-role bearer token (127.0.0.1:47321/mcp)
          v
  +-------------------------------------------------------------------+
  |  Desktop app (GPL-3.0-only)           Headless CLI (Apache-2.0)   |
  |  agentkeys       (core, ~6.6 MB)      agentkeys-cli serve         |
  |   |- tray icon, no web view            |- interactive TTY prompts |
  |   |- agentkeys-window (Slint, demand)  |- scriptable setup        |
  |   +- agentkeys-ask    (Slint popup)    +- SSH / WSL / servers     |
  +-------------------------------------------------------------------+
          |  shared agentkeys-broker (Apache-2.0, agentkeys.lock)
          v
  Encrypted OS Credential Store (Argon2id + ChaCha20-Poly1305)
  agentkeys.toml (settings, no values/tokens) + audit.db + agentkeys.log
```

- **No web view or GTK:** all desktop UI is software-rendered with Slint 1.19. Every release is checked by [packaging/agentkeys/linked.py](packaging/agentkeys/linked.py). On Linux, the idle core uses ~6.6 MB private memory (~7.1 MB PSS) and negligible CPU; the popup and main window run only when needed.
- **Local-only server:** listens strictly on `127.0.0.1:47321`, requires a per-role bearer token, checks `Host`, and refuses any `Origin` header.
- **Exclusive coordination:** both `agentkeys` and `agentkeys-cli serve` hold `agentkeys.lock` in the data folder so mutating CLI commands never overwrite `agentkeys.toml` concurrently.
- **No cloud, no telemetry.** Release update checks are opt-out (Settings toggle or `AGENTKEYS_NO_UPDATE_CHECK=1`), query only GitHub Releases for this repo, verify SHA-256 checksums, wait for confirmation, and lock the vault before applying.

## Install desktop app

The builds are **not signed** yet, so Windows and macOS show a warning on first launch (see [app/README.md](app/README.md#first-start-of-an-unsigned-app)). On supported desktop installs, `agentkeys` can notify you and apply verified updates after confirmation (see [app/README.md](app/README.md#updates); or run `agentkeys-cli update [--check]` for the CLI). For Homebrew, Scoop, or `.deb` installs, update with the same tool you used to install.

**macOS (Apple Silicon, M1 or newer), Homebrew**

```bash
brew tap RitoGamingPLZ/agentkeys https://github.com/RitoGamingPLZ/agentkeys
brew install --cask ritogamingplz/agentkeys/agentkeys
```

**Windows x64, Scoop** (portable build)

```powershell
scoop bucket add agentkeys https://github.com/RitoGamingPLZ/agentkeys
scoop install agentkeys/agentkeys
```

**Windows x64, PowerShell** (per-user installer, no admin required)

```powershell
irm https://github.com/RitoGamingPLZ/agentkeys/releases/latest/download/install-agentkeys.ps1 | iex
```

**macOS or Linux x64, shell script** (no sudo)

```bash
curl -fsSL https://github.com/RitoGamingPLZ/agentkeys/releases/latest/download/install-agentkeys.sh | sh
```

## Install headless CLI (`agentkeys-cli`)

No GUI, no FUSE, Apache-2.0 licensed. Built for SSH sessions, WSL, and Linux servers.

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

All install scripts verify SHA-256 checksums before installing. See [docs/cli.md](docs/cli.md) for the full command reference.

## Connect your AI agent

Create a role in the desktop app or with `agentkeys-cli role add shop/builder`, then generate its config snippet with `agentkeys-cli connect shop/builder --client <client>` or copy it from **[docs/agent-setup.md](docs/agent-setup.md)**.

Supported clients: Claude Code & T3 Code, OpenAI Codex & T3 Code, Cursor, OpenCode, Antigravity, Windsurf, Cline, Kimi Code, VS Code (GitHub Copilot), Zed, Continue, Roo Code, Gemini CLI, and generic HTTP MCP clients.

You can also install the Claude Code plugin to teach Claude to use `agentkeys` instead of asking for raw keys:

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

Linux desktop builds target Ubuntu 22.04 or newer and need a Secret Service keyring (GNOME Keyring or KWallet). The AppImage also needs FUSE 2 (`libfuse2` or `libfuse2t64`).

### Check a download

```bash
sha256sum --ignore-missing -c SHA256SUMS      # Linux
shasum -a 256 --ignore-missing -c SHA256SUMS  # macOS
gh attestation verify agentkeys-linux-x64.deb --repo RitoGamingPLZ/agentkeys
```

```powershell
Get-FileHash .\agentkeys-windows-x64-setup.exe   # compare with SHA256SUMS
```

## Security model and limits

- **No secrets in context or logs:** API keys, vault passwords, role tokens, and call query/body payloads are kept out of agent context, error messages, `Debug` output, and `agentkeys.log`. Echoed credentials in API responses are scrubbed.
- **Interactive password entry only:** vault passwords are never accepted via CLI arguments or piped stdin. While locked, no secret can be used, approved, viewed, or modified, and quitting locks the vault.
- **Untrusted agent text:** text from agents renders strictly as plain text, and suggested API URLs are never auto-filled.
- **Honest scope and limits:** `agentkeys` currently covers HTTP APIs with JSON or form data (not `git push`, `gh`, or `.env` files). Agents running as your OS user may read their own role token and answer that role's terminal questions, so enable `always_ask` or disable terminal answers for sensitive keys. Full threat limits: [app/README.md](app/README.md#what-it-does-not-protect-against). Report vulnerabilities privately per [SECURITY.md](SECURITY.md).

## Repository layout and build from source

| Path | Purpose | Licence |
|------|---------|---------|
| `app/` | Desktop workspace: `agentkeys` core, `agentkeys-window`, and `agentkeys-ask` (Slint 1.19 software renderer). | GPL-3.0-only |
| `broker/` | Shared `agentkeys-broker` library (vault, roles, grants, approvals, terminal elicitation, loopback MCP server, OS keychain adapter, verified release updates). | Apache-2.0 |
| `cli/` | Headless `agentkeys-cli` binary sharing `agentkeys-broker`. | Apache-2.0 |
| `core/`, `src/` | Upstream `mcp-warden` core and CLI, kept minimal for security merges. | Apache-2.0 |
| `skills/agentkeys/`, `plugins/agentkeys/` | Reusable Agent Skill and Claude Code plugin. | Apache-2.0 |
| `packaging/agentkeys/` | Linkage check, smoke/battle tests, release notes, Homebrew/Scoop/winget packaging. | Apache-2.0 |

Requires Rust 1.101.0 (see `rust-toolchain.toml`).

```bash
# Headless CLI (on Linux install libdbus-1-dev pkg-config)
cargo build --locked --release -p agentkeys-cli

# Desktop app (on Linux also install libfontconfig1-dev libxkbcommon-dev; runtime needs libxkbcommon-x11-0)
cargo build --locked --release --manifest-path app/Cargo.toml

# Full local check suite
sh scripts/check.sh
```

## For AI agents and contributors

- **[llms.txt](llms.txt)** and **[llms-full.txt](llms-full.txt)**: structured overview for AI agents.
- **[skills/agentkeys/SKILL.md](skills/agentkeys/SKILL.md)**: reusable Agent Skill for `list_presets`, `proxy_http`, `request_role`, and `request_access`.
- **[AGENTS.md](AGENTS.md)**: licence boundary, security invariants, and verification commands for coding agents.
- **[CONTRIBUTING.md](CONTRIBUTING.md)**: contributor workflow and PR checklist.
- **[SECURITY.md](SECURITY.md)**: private vulnerability reporting.
- **[Discussions](https://github.com/RitoGamingPLZ/agentkeys/discussions)** and **[good first issues](https://github.com/RitoGamingPLZ/agentkeys/issues?q=is%3Aissue+is%3Aopen+label%3A%22good+first+issue%22)**.

## Built on mcp-warden

`agentkeys` is a fork of [mcp-warden](https://github.com/ermoluk/mcp-warden) (Apache-2.0). It reuses `mcp-warden`'s core HTTP proxy, allow-list enforcement, response credential scrubbing, and tamper-evident SQLite audit log (`core/` and `src/`), which are kept close to upstream so security fixes merge cleanly. On top of that foundation, `agentkeys` adds a multi-role loopback HTTP MCP broker, a password-locked encrypted vault in the OS credential store, an Apache-2.0 headless CLI, and a lightweight Slint desktop app with native and terminal approvals.

## Licence

The desktop app in `app/`, and therefore every desktop download, is [GPL-3.0-only](app/LICENSE). The shared library, headless CLI, upstream core, skills, plugins, and packaging (`broker/`, `cli/`, `core/`, `src/`, `skills/`, `plugins/`, `packaging/`) are [Apache-2.0](LICENSE).
