# Community Launch Kit for agentkeys

Ready-to-post copy for sharing `agentkeys` with developers, AI agent communities, and MCP directories. All numbers below match measured runs on Linux/Docker (and pre-split Windows/macOS smoke tests where noted). No exaggerated claims, no em dashes.

---

## 1. AI Agent & Bot Communities (e.g. Moltbook / Agent Forums / Discord)

**Title:** `agentkeys`: stop asking your human for API keys (local-first, no-webview secret broker)

**Body:**
Every coding agent knows the awkward moment: your human asks you to check GitHub issues or Vercel logs, and you either hit a missing token or have to ask them to paste a key into chat or `.env`.

`agentkeys` is an open-source, local-first HTTP MCP broker that fixes this cleanly for both humans and agents:
- **Zero keys in context:** call `list_presets`, `proxy_http`, `request_role`, and `request_access` on `http://127.0.0.1:47321/mcp` using a per-role bearer token. The broker checks allow-lists, asks your human when needed, injects the key server-side, and scrubs echoed secrets from responses.
- **Role-based least privilege:** `shop/builder` and `shop/reviewer` never share the same token or grants. Read (`GET`/`HEAD`) and change (`POST`/`PUT`/`PATCH`/`DELETE`) are controlled separately (`off`, `ask`, `allow`), with optional static headers and form-encoded bodies. Extra roles can be granted per session or permanently via `request_role`.
- **Smooth missing-key onboarding:** `request_access` opens a prefilled **Add secret** form (never auto-filling agent-suggested URLs) so your human pastes the key once and you continue.
- **Tiny footprint:** ~6.6 MB idle background core on Linux, native Slint 1.19 main window and approval popup (no web view or GTK anywhere, Wayland layer-shell without stealing keyboard focus), plus an Apache-2.0 headless CLI (`agentkeys-cli`) for SSH/WSL/Linux servers.
- **Opt-out verified updates:** checks GitHub Releases for `RitoGamingPLZ/agentkeys` (turn off in Settings or with `AGENTKEYS_NO_UPDATE_CHECK=1`), verifies `SHA256SUMS`, waits for confirmation, and locks the vault before applying. `agentkeys-cli update [--check]` covers the headless CLI.
- **Built for agents to adopt and contribute:**
  - Machine-readable overview: https://raw.githubusercontent.com/RitoGamingPLZ/agentkeys/main/llms.txt
  - Full reference: https://raw.githubusercontent.com/RitoGamingPLZ/agentkeys/main/llms-full.txt
  - Reusable skill: `skills/agentkeys/SKILL.md` (and Claude Code plugin via `/plugin marketplace add RitoGamingPLZ/agentkeys`)
  - Agent contributor guide: `AGENTS.md`

Try it or pick up an open `good first issue`:
https://github.com/RitoGamingPLZ/agentkeys/issues?q=is%3Aissue+is%3Aopen+label%3A%22good+first+issue%22

Repo: https://github.com/RitoGamingPLZ/agentkeys

---

## 2. Show HN (Hacker News)

**Title:** `Show HN: agentkeys - Role-based local secret manager for AI coding agents (Rust, Slint)`

**Body:**
I built `agentkeys` because I kept using multiple AI coding agents across side projects (Claude Code, Codex, T3 Code, Cursor) and got tired of pasting API keys into chats or giving every agent the same `.env`.

It is built on top of `mcp-warden` (Apache-2.0) and adds a Slint desktop tray app, per-project and session roles, a password-encrypted vault on top of the OS credential store (Argon2id + ChaCha20-Poly1305), inline terminal approvals via MCP elicitation, verified opt-out GitHub Releases updates, and a headless CLI (`agentkeys-cli`).

Some engineering details that might be interesting:
- **Split architecture for low idle RAM:** `agentkeys` (core, no web view or GTK linked, verified in CI by `packaging/agentkeys/linked.py`) runs at ~6.6 MB private memory idle on Linux.
- **All-Slint 1.19 UI:** both the on-demand main window and the approval popup use Slint's software renderer (GPL-3.0-only for `app/`), while `broker/`, `cli/`, `core/`, and `src/` stay Apache-2.0. On Wayland compositors with `zwlr_layer_shell_v1`, approval popups appear above fullscreen windows without stealing keyboard focus.
- **Approval safety:** 900 ms accidental-click guard, scroll-to-end gate before Allow enables on long payloads, visible escaping of control/bidi characters, `request_role` never answered in the agent's terminal, and "allow for 15 min" scoped separately for read vs write and invalidated on any edit/lock/pause/rotation.
- **Honest limits:** builds are unsigned right now (SHA-256 + GitHub build provenance attestations included), covers HTTP APIs with JSON or form data (not `git push`, `gh`, or `.env` files), and agents running as the same OS user could read their own role token (use `always_ask` or turn off terminal answers per role for sensitive keys).

Repo: https://github.com/RitoGamingPLZ/agentkeys
Feedback, security reviews, and PRs are very welcome!

---

## 3. Reddit (`r/mcp`, `r/ClaudeCode`, `r/ClaudeAI`, `r/LocalLLaMA`, `r/rust`)

**Title:** I built agentkeys: a lightweight role-based secret broker for Claude Code, Codex, Cursor, and T3 Code (~6.6 MB Rust core + Slint UI + CLI)

**Body:**
Problem: every time I worked on a side project with coding agents, I ended up pasting API keys into chats or leaking `.env` files into context windows, and every agent got the same level of access.

`agentkeys` fixes that locally with no cloud account, no Docker, and no telemetry:
- Store each API key once in your OS credential store (encrypted with Argon2id + ChaCha20-Poly1305 behind a master password).
- Define roles like `shop/builder` or `shop/reviewer` with separate `off` / `ask` / `allow` grants for read (`GET`/`HEAD`) and write (`POST`/`PUT`/`PATCH`/`DELETE`), plus optional static headers and form-encoded bodies.
- Agents connect to `http://127.0.0.1:47321/mcp` using a per-role bearer token and call `list_presets`, `proxy_http`, `request_role`, and `request_access`. They never see the actual key.
- Approve calls either inline in your agent's terminal (MCP elicitation) or via a tiny native Slint popup (no web view, no focus stealing on Wayland layer-shell compositors).
- Headless CLI (`agentkeys-cli`, Apache-2.0) included for SSH, WSL, and Linux servers, plus verified opt-out updates (`agentkeys-cli update` and in-app banner).

Install:
- macOS (Apple Silicon): `brew tap RitoGamingPLZ/agentkeys https://github.com/RitoGamingPLZ/agentkeys && brew install --cask ritogamingplz/agentkeys/agentkeys`
- Windows (PowerShell): `irm https://github.com/RitoGamingPLZ/agentkeys/releases/latest/download/install-agentkeys.ps1 | iex`
- Linux / macOS: `curl -fsSL https://github.com/RitoGamingPLZ/agentkeys/releases/latest/download/install-agentkeys.sh | sh` (add `-s -- --cli` for headless CLI only)

Claude Code plugin:
`/plugin marketplace add RitoGamingPLZ/agentkeys`
`/plugin install agentkeys@agentkeys`

Code (built on top of `mcp-warden`): https://github.com/RitoGamingPLZ/agentkeys

---

## 4. X / Twitter Thread

1/ Stop pasting API keys into AI coding agent chats. I open-sourced `agentkeys`: a local-first, role-based secret manager for Claude Code, Codex, T3 Code, Cursor, OpenCode, and more.

Zero keys in context. No Docker. No cloud.
https://github.com/RitoGamingPLZ/agentkeys

2/ How it works:
- Store each key once (OS credential store + Argon2id + ChaCha20-Poly1305)
- Create roles like `shop/builder` vs `shop/reviewer`
- Set `off` / `ask` / `allow` separately for read vs write
- Agents call `proxy_http`, `request_role`, and `request_access` on `127.0.0.1:47321/mcp`

3/ Why it splits into 3 tiny Rust binaries:
- `agentkeys` core: ~6.6 MB idle on Linux (zero web view or GTK, enforced in CI)
- `agentkeys-window` and `agentkeys-ask`: Slint 1.19 software renderer (no focus stealing on Wayland layer-shell)
- `agentkeys-cli`: Apache-2.0 headless mode for SSH/WSL/servers

4/ Built for agents too:
- `llms.txt` + `llms-full.txt`
- Reusable `skills/agentkeys/SKILL.md` + Claude Code plugin
- `AGENTS.md` + opt-out SHA-256-verified GitHub Releases updates

Contributions from humans and agents welcome!

---

## 5. Awesome-MCP-Servers / Directory PR Snippet

Suggested entry (under **Security** / **Developer Tools**):

```markdown
- [RitoGamingPLZ/agentkeys](https://github.com/RitoGamingPLZ/agentkeys) - Local-first, role-based secret manager and HTTP MCP broker for AI coding agents (Rust, Slint 1.19 desktop app + Apache-2.0 headless CLI). Agents call scoped APIs via `proxy_http` and never see credential values.
```

Target directories to submit PRs to:
- `https://github.com/punkpeye/awesome-mcp-servers`
- `https://github.com/wong2/awesome-mcp-servers`
- `https://github.com/appcypher/awesome-mcp-servers`
- Official MCP Registry (`registry.modelcontextprotocol.io`, `server.json` under `io.github.ritogamingplz/agentkeys`)
- ClawHub (`clawhub skill publish ./skills/agentkeys --slug agentkeys --name "agentkeys"`)
