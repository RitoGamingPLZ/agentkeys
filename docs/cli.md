# Headless CLI Guide (`agentkeys-cli`)

`agentkeys-cli` is the Apache-2.0 headless command-line interface and local MCP server for `agentkeys`. It shares the exact same encrypted vault (`agentkeys.toml` + OS credential store), roles, tokens, audit log, and loopback MCP server (`http://127.0.0.1:47321/mcp`) as the desktop app.

Use it on SSH boxes, WSL, Linux servers without a desktop, or whenever you prefer managing keys from the terminal.

## Install

**macOS (Apple Silicon) or Linux (x64), no FUSE or GUI required:**

```sh
curl -fsSL https://github.com/RitoGamingPLZ/agentkeys/releases/latest/download/install-agentkeys.sh | sh -s -- --cli
```

**Windows (x64, PowerShell, no admin rights):**

```powershell
$env:AGENTKEYS_CLI=1; irm https://github.com/RitoGamingPLZ/agentkeys/releases/latest/download/install-agentkeys.ps1 | iex
```

**From source (Cargo):**

```sh
cargo install --locked --git https://github.com/RitoGamingPLZ/agentkeys --branch main agentkeys-cli
```

## Quickstart

```sh
# 1. Check your environment and OS credential store
agentkeys-cli doctor
agentkeys-cli status

# 2. Initialize the encrypted vault (password typed hidden in terminal, 10+ chars)
agentkeys-cli vault init

# 3. Store an API key (value read hidden on TTY or from a single line on stdin)
agentkeys-cli secret add github \
  --url https://api.github.com \
  --project shop \
  --description "Issues and pull requests" \
  --path "/repos/me/shop/.*"

# 4. Create a role and print its one-time token + setup snippet
agentkeys-cli role add shop/builder --client claude-code

# 5. Grant read-only auto access and ask for writes
agentkeys-cli role grant shop/builder github --read allow --write ask

# 6. Run the local HTTP MCP server with interactive terminal approvals
agentkeys-cli serve
```

## Command reference

| Command | Description |
|---|---|
| `status [--json]` | Show vault state, data folder, lock state, and server reachability. Never reveals secret names or values while locked. |
| `doctor` | Check the OS credential store, config file, outside-change flag, lock, and port `47321`. |
| `vault init` | Create the vault password (interactive hidden TTY prompt only). |
| `vault change-password` | Re-encrypt every stored secret under a new vault key and password. |
| `vault set-timeout <60\|480\|1440\|7200>` | Choose how many minutes an unlock lasts. |
| `vault accept-outside-change` | Accept external edits to `agentkeys.toml` and rotate all role tokens. |
| `vault reset --yes` | Delete all stored key values and clear the password (keeps roles and settings). |
| `secret list` | Unlock and list secret names, scopes, base URLs, and whether a value is stored. |
| `secret add <name> --url <https://...> [...]` | Add (or `--update`) a secret. Supports `--send bearer\|header\|basic\|query` (with `--header-name`, `--header-prefix`, `--basic-user`, `--query-name`; see `agentkeys-cli secret add --help`), `--path`, `--always-ask`, `--header 'Name: value'` (repeatable) and `--form`. |
| `secret remove <name>` | Delete a secret and revoke it from every role. |
| `role list` | Unlock and list roles, terminal switch state, grants, and the roles each also has. |
| `role add <project>/<name> [--no-terminal] [--client <c>]` | Create a role and print its one-time token and agent snippet. |
| `role grant <project>/<name> <secret> [--read l] [--write l]` | Set `read` (GET/HEAD) and `write` (POST/PUT/PATCH/DELETE) to `off`, `ask`, or `allow`. |
| `role terminal <project>/<name> <on\|off>` | Toggle MCP elicitation approvals inside the agent's terminal. |
| `role token <project>/<name> [--client <c>]` | Rotate a role's token immediately and print the new snippet once. |
| `role remove <project>/<name>` | Delete a role. |
| `connect <project>/<name> [--client <c>] [--rotate] [--port <p>]` | Print MCP config for `claude-code`, `codex`, `t3-code`, `cursor`, `opencode`, `antigravity`, `windsurf`, `cline`, `kimi`, `vscode`, `zed`, `continue`, `roo-code`, `gemini-cli`, or `json`. |
| `audit [--last <N>] [--json]` | Unlock and inspect recent decisions (`answered_in`: `app` or `terminal`). Never prints payloads or secrets. |
| `pause` / `resume` | Stop or resume serving every agent. |
| `update [--check]` | Check GitHub Releases for a newer `agentkeys-cli`; without `--check`, verify `SHA256SUMS` and replace the binary. |
| `serve [--port 47321]` | Run the loopback MCP server headless and answer approval prompts in the terminal (`a`, `w`, `d`). Locks on Ctrl+C. |

Use `--dir <PATH>` on any command to target an isolated config folder.

### Extra headers and form data

Some APIs need a fixed header or form data. Both belong to the secret. An agent
cannot set headers, and still gives the body as a JSON object.

```sh
# Anthropic: its own key header and a version header
agentkeys-cli secret add anthropic --url https://api.anthropic.com \
  --send header --header-name x-api-key --header 'anthropic-version: 2026-10-21'

# Notion
agentkeys-cli secret add notion --url https://api.notion.com \
  --header 'Notion-Version: 2026-12-01'

# Stripe: bodies go out as form data, `{"items":[{"price":"p"}]}` as `items[0][price]=p`
agentkeys-cli secret add stripe --url https://api.stripe.com --form
```

Header values are **not encrypted**. They are kept in the settings file and
shown in every question, so never put a secret in one. At most 10 headers of
1024 bytes each. Headers that could change where a request goes, how it is sent
or which key it carries (`Host`, `Authorization`, `Cookie`, `Content-Type`,
`X-Forwarded-*` and others) are refused.

With `--form` a body must be an object. `null`, empty lists and objects inside
it, and field names with `[` or `]` are refused.

`--update` keeps the headers and form setting unless you give new ones.
`--no-headers` and `--no-form` remove them.

## Extra roles

An agent can ask with `request_role` for another role of its project. `agentkeys-cli serve` shows the question: type `a` to allow it for that session, `always` to add it to the agent's default role (saved as `also` in the settings), or `d` to deny. A session's extra roles end with the session and when `serve` stops. Such a question is never asked in the agent's terminal.

An agent asks with `request_access` for a secret it does not have. `serve` shows the service, the reason, what it needs and what it suggests (name, address, how the key is sent). It has no form: type `d` to refuse, or stop `serve`, add the secret with `secret add` and grant it with `role grant`. The agent's waiting call ends when `serve` stops.

## Updating

`agentkeys-cli update --check` checks GitHub Releases for `RitoGamingPLZ/agentkeys` on demand (never in the background) and prints whether a newer version exists. Prebuilt archives are available for `linux/x86_64`, `macos/aarch64`, and `windows/x86_64`. Running `agentkeys-cli update` checks folder write permissions before downloading, downloads the archive for your platform, verifies its SHA-256 against the release's `SHA256SUMS`, extracts only `agentkeys-cli`, and replaces the current executable without touching the vault or taking `agentkeys.lock`. On Unix the swap is an atomic rename; on Windows the new executable is staged as `.agentkeys-cli.exe.new` and swapped via two renames with rollback (renaming the running `.exe` aside to `.exe.old` and removing it on the next `agentkeys-cli update` run). A running `agentkeys-cli serve` keeps the old version until restarted. If you installed through Homebrew or Scoop, prefer your package manager so its recorded version stays current. `SHA256SUMS` is fetched from the same GitHub Release as the archive, so it detects broken or altered transfers rather than a takeover of the release itself.

## Locking with the desktop app

Both the desktop app (`agentkeys`) and `agentkeys-cli serve` hold an exclusive file lock (`agentkeys.lock`) in the data folder. Mutating CLI commands refuse to run while the desktop app or `serve` holds that lock, so `agentkeys.toml` is never overwritten by two processes at once. Stop the tray app or `serve` first, edit via CLI, then restart.

## Security notes

- Vault passwords are never accepted as command-line arguments or from piped stdin.
- Secret values are never printed by any command.
- `agentkeys-cli serve` listens on `127.0.0.1` only, checks `Host`, refuses any `Origin`, and requires a valid role bearer token.
- Ctrl+C or `SIGTERM` locks the vault immediately before exiting.
