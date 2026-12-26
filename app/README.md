# agentkeys

Your coding agents ask you for API keys again and again. With agentkeys you
enter each key once, decide which agent may use it, and the agents stop asking.
They never see a key: agentkeys makes the API call for them.

## How it works

1. **Add a secret**: the key, and the one API address it may be sent to. A
   secret is global or belongs to one project.
2. **Add a role** for each agent job in a project, such as `shop/builder`. For
   each secret, choose *No*, *Ask me* or *Yes*, separately for reading and for
   changing things.
3. **Connect the agent**: the app shows the command or setting for Claude Code,
   Codex, OpenCode, Antigravity, Kimi and others. It contains the role's token,
   which is shown once.
4. When a role says *Ask me*, a window opens: allow once, allow for 15 minutes,
   or deny. No answer in two minutes means no.

An agent that lacks access calls `request_access`, and the app shows you what it
needs and why. You never paste a key into a chat.

## Where things are

| What | Where |
|------|-------|
| Secret values | The system's credential store: Windows Credential Manager, macOS Keychain, or the Linux Secret Service (GNOME Keyring, KWallet) |
| Secrets' settings, roles | `agentkeys.toml` in your config folder (shown in Settings), without any value or token |
| Activity | `audit.db` in the same folder |
| Agents connect to | `http://127.0.0.1:47321/mcp`, this computer only |

One program, no Docker, no database server, no account, no network service of
ours. Closing the window leaves only the tray icon and the local server.

## What it does not protect against

- Agents run as you. A program that runs as you can read another role's token
  from that project's settings, and could read the credential store itself.
  Roles keep an agent to its job; they are not a wall against malware.
- An agent that controls your screen could click *Allow*.
- An allowed call can still do harm with what the API permits. Give keys the
  least rights the service offers.
- The question shows the method and address of a call, not its search terms or
  the data it sends.

## Limits of this version

- It covers API calls with JSON data. `git push`, `gh` and other command line
  tools do not go through it yet. Neither do APIs that need form data (Stripe
  changes) or an extra header (Anthropic, Notion).
- Keys that your own app needs to run (`.env`) are not its job.

## Build

Needs Rust and [Tauri's system packages](https://tauri.app/start/prerequisites/).

```bash
cargo build --release --manifest-path app/Cargo.toml
```
