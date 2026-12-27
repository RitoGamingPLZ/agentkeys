# agentkeys

Your coding agents ask you for API keys again and again. With agentkeys you
enter each key once, decide which agent may use it, and the agents stop asking.
They never see a key: agentkeys makes the API call for them.

For SSH, WSL, or servers without a desktop, use the headless CLI: **[docs/cli.md](../docs/cli.md)**. Agent setup snippets: **[docs/agent-setup.md](../docs/agent-setup.md)**.

## Install

The builds are **not signed** yet, so Windows and macOS warn you (see below).
There is no telemetry. `agentkeys` checks GitHub Releases for updates once a
day (or you can turn checks off in Settings or set
`AGENTKEYS_NO_UPDATE_CHECK=1`) and asks before installing. For Homebrew or
Scoop, update with `brew upgrade --cask agentkeys` or
`scoop update agentkeys`.

**macOS (Apple chips, M1 or newer), Homebrew**

```bash
brew tap RitoGamingPLZ/agentkeys https://github.com/RitoGamingPLZ/agentkeys
brew install --cask ritogamingplz/agentkeys/agentkeys
```

Use the full name in the second line: Homebrew only runs a cask from another
repository when you name it like this (or after `brew trust`).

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

Both scripts check the SHA-256 of the download before they install it.

**Direct download**

| System | File |
|--------|------|
| Windows installer | [agentkeys-windows-x64-setup.exe](https://github.com/RitoGamingPLZ/agentkeys/releases/latest/download/agentkeys-windows-x64-setup.exe) |
| Windows portable | [agentkeys-windows-x64-portable.zip](https://github.com/RitoGamingPLZ/agentkeys/releases/latest/download/agentkeys-windows-x64-portable.zip) |
| macOS | [agentkeys-macos-arm64.dmg](https://github.com/RitoGamingPLZ/agentkeys/releases/latest/download/agentkeys-macos-arm64.dmg) |
| Linux, Debian and Ubuntu | [agentkeys-linux-x64.deb](https://github.com/RitoGamingPLZ/agentkeys/releases/latest/download/agentkeys-linux-x64.deb) |
| Linux, other | [agentkeys-linux-x64.AppImage](https://github.com/RitoGamingPLZ/agentkeys/releases/latest/download/agentkeys-linux-x64.AppImage) |
| Checksums | [SHA256SUMS](https://github.com/RitoGamingPLZ/agentkeys/releases/latest/download/SHA256SUMS) |

Linux needs a Secret Service keyring (GNOME Keyring or KWallet). The files are
built on Ubuntu 22.04 and need a system at least that new. The AppImage also
needs FUSE 2 (`libfuse2` or `libfuse2t64`).

### First start of an unsigned app

- **Windows:** if you downloaded the file in a browser, SmartScreen says
  "Windows protected your PC". Click **More info**, then **Run anyway**. If
  *Smart App Control* is on, Windows blocks unsigned apps and there is no
  button to allow one. Then agentkeys does not run on that computer for now.
- **macOS:** open the app once. macOS blocks it. Go to **System Settings >
  Privacy & Security**, scroll down and click **Open Anyway** (the button stays
  for about an hour). Or run
  `xattr -dr com.apple.quarantine /Applications/agentkeys.app`.
  You may have to do this again after each update.

The scripts do not set the "downloaded from the internet" mark, so these
warnings usually do not appear. Nobody checked the app for you then: the
checksum is your check.

### Check a download

Put the file and `SHA256SUMS` in one folder.

```bash
sha256sum --ignore-missing -c SHA256SUMS      # Linux
shasum -a 256 --ignore-missing -c SHA256SUMS  # macOS
```

```powershell
Get-FileHash .\agentkeys-windows-x64-setup.exe   # compare with SHA256SUMS
```

A checksum only shows the file arrived complete. To check that GitHub Actions
built it from this repository, use the [GitHub CLI](https://cli.github.com):

```bash
gh attestation verify agentkeys-linux-x64.deb --repo RitoGamingPLZ/agentkeys
```

## How it works

1. **Choose a password** at the first start (at least 10 characters, and not a
   very common or repeating one). It protects your stored keys.
2. **Add a secret**: the key, and the one API address it may be sent to. A
   secret is global or belongs to one project.
3. **Add a role** for each agent job in a project, such as `shop/builder`. For
   each secret, choose *No*, *Ask me* or *Yes*, separately for reading and for
   changing things.
4. **Connect the agent**: the app shows the command or setting for Claude Code,
   Codex, VS Code, Zed, Gemini CLI and others. It contains the role's token,
   which is shown once.
5. When a role says *Ask me*, you get a question: allow once, allow for 15
   minutes, or deny. It shows what the agent sends. No answer in two minutes
   means no.
6. **Give more roles** when a job needs it. The token's role is the default of
   a session. An agent can ask with `request_role` for another role of the same
   project, and you see why it asks and what that role may do. Choose *This
   session only*, *Always* (every session with this role's token gets it) or
   *Deny*.

A role's panel shows who is connected. There you can also add roles to one
session (*Connected now*) or to every session (*Also gets*). A session may then
do all that any of its roles allows. Roles added to one session end when the
agent disconnects, when you lock or pause agentkeys, or when that role is
deleted. This question is never asked in the agent's terminal.

"Allow for 15 minutes" covers one secret, one agent session, and only reading
or only changing things. Any change in the app, a lock or a pause ends it. After
you deny, the same role cannot ask for the same secret again for 5 seconds, then
15 seconds, 1 minute and 5 minutes.

Some APIs need more than the key. Under *Advanced* a secret can have extra
headers and send bodies as form data:

| Service | How the key is sent | Also |
|---|---|---|
| Anthropic | header `x-api-key` | `anthropic-version: 2026-10-21` |
| Notion | `Authorization: Bearer` | `Notion-Version: 2026-12-01` |
| Stripe | `Authorization: Bearer` | form data |

17 known services (GitHub, Anthropic, OpenAI, Stripe, Vercel, Cloudflare,
Linear, Notion, Supabase, and others) fill in their address and auth settings
automatically. Header values are not secret: they are stored in clear and shown
in every question.

## When an agent needs a new key

An agent that lacks access calls `request_access`, and the app shows you what it
needs and why. **Add secret** opens the form with all but the key filled in. You
paste the key, check the rest and press **Save** once. The secret is added, the
role that asked gets it, and the waiting agent goes on. You never paste a key
into a chat.

The agent may say which service it needs, why, a name for the secret, whether it
only reads or also changes things, how the API takes the key, and the API's
address. The form fills in:

- the name, and the project of the role that asked;
- for a service agentkeys knows, its own address and way to send the key, not
  what the agent says;
- for another service, the way to send the key as the agent says;
- the access for the role: *Ask me* for what was asked, *No* for the rest.
  Every session of this role gets it.

It never fills in the key or the description. It fills in the agent's address
only when you click **Use this address**. For a known service with another
address, the app says so and does not offer the button. Nor does it offer it for
an address that is long or not plain to read.

The agent waits up to two minutes and can call again to go on waiting. The
request stays open for a day. **Done** closes it and tells the agent that you
have seen to it. **Dismiss** in the question window refuses it.

## The password lock

- You unlock agentkeys for 1 hour, 8 hours, 24 hours (the default) or 5 days.
  The time counts from the unlock. **Lock now** ends it at once. Quitting
  (**Tray > Quit**), updating, or restarting the app also locks it.
- While locked, no agent can use any key, also a role that says *Yes*. A call
  opens the unlock window and waits up to two minutes.
- You type the password only in the app's own window. agentkeys never asks for
  it in a terminal or in a chat. Do not give it to an agent.
- Changing the password encrypts every stored key again under a new key.
- If the settings file changed outside the app, or the password entry
  disappeared without a reset, nothing is used until you look and accept.
  Accepting replaces every role's token: connect your agents again.
- **There is no way to get a forgotten password back.** You can only reset
  agentkeys, which deletes every stored key. Your roles and settings stay, but
  every role gets a new token: connect your agents again.

## Answering in the terminal

Some agents (Claude Code, Codex, T3 Code) can show the question in their own
terminal. The app shows it too, and the first answer counts. In the terminal you
can allow once or deny. "Allow for 15 minutes" is only in the app. An answer
that comes in under a second does not count: the question goes to the app.

- You can switch this off for each role: **Answer in the agent's terminal**.
- A secret with **Always ask me** is asked only in the app.
- **Limit:** a program that runs as you and has a role's token could answer that
  role's terminal questions itself. Use **Always ask me** for important keys,
  or switch terminal answers off for the role.

## Linux: the question window on Wayland

On compositors with the layer shell protocol (`zwlr_layer_shell_v1`), the
question appears above other windows, also above a full screen one, and does
**not** take your keyboard. What you type keeps going to the program you were
in.

- To type the password, click the window first. It then keeps the keyboard
  until you unlock, press **Esc** (gives it back) or close it. A click in
  another window does not take it back.
- A question to allow or deny never takes the keyboard: answer with the
  pointer or by touch. There is no Tab, Enter or scroll key.
- The window has its own close button. It cannot be moved. It is in the middle
  of the screen that has the focus.
- **Screen readers cannot read this window**, and input methods (IME) do not
  work in its password field. Pasting does. To get an ordinary window as on
  other desktops, set `AGENTKEYS_POPUP=window` for agentkeys (for example
  `AGENTKEYS_POPUP=window agentkeys`) and quit and start it again. An ordinary
  window may take the keyboard when it appears.

| Compositor | State |
|---|---|
| Sway 1.7 and 1.10 (wlroots), without a screen | tested automatically |
| KWin 6 (KDE), virtual screen | starts and draws; clicks and keys not tested |
| Hyprland, river, labwc, Wayfire, niri, COSMIC | have the protocol; not tested |
| GNOME, Weston, X11 | no layer shell: an ordinary window, as before |

It needs `libxkbcommon.so.0`, which desktops have. Wayland libraries are only
loaded on Wayland. The checks are in `app/slint/dev/wayland.py`.

## Where things are

| What | Where |
|------|-------|
| Secret values, encrypted with your password | The system's credential store: Windows Credential Manager, macOS Keychain, or the Linux Secret Service (GNOME Keyring, KWallet) |
| Secrets' settings, roles | `agentkeys.toml` in your config folder (shown in Settings), without any value or token |
| Activity | `audit.db` in the same folder |
| Warnings and errors | `agentkeys.log` in the same folder, 128 KB at most, without values, tokens or what calls send |
| Agents connect to | `http://127.0.0.1:47321/mcp`, this computer only |

No Docker, no database server, no account, no network service of ours.
Closing the window leaves only the small background core and its tray icon.

## What it does not protect against

- Agents run as you. An agent can usually read its own role's token, and then
  answer its own terminal questions. A program that runs as you can also read
  another role's token from that project's settings. Roles keep an agent to its
  job; they are not a wall against malware.
- A program that runs as you can replace the app or show a window that looks
  like it. It can copy the encrypted keys and guess your password on its own
  computer, so use a long one.
- Someone who can write your credential store and settings file can put back an
  older pair of both.
- While you type the password, and while agentkeys is unlocked, the password and
  keys may stay in the memory of the app, in swap, in the
  hibernation file or in a crash dump.
- agentkeys removes the key from what an API sends back, but misses it if the
  API splits, cuts or changes it.
- A program that runs as you can edit the activity list.
- A token you paste into a terminal may stay in the shell history or the
  clipboard history.
- A download's checksum and attestation do not help if the repository itself is
  taken over. Whoever can push to its `main` branch can publish a build.
- If another program takes agentkeys' port, agents send it their token.
  agentkeys warns you; make new tokens if you did not expect that.
- The password protects the keys while agentkeys is locked. Malware that
  records your typing, or reads the app's memory while it is unlocked, can get
  them.
- An agent that controls your screen could click *Allow*.
- An allowed call can still do harm with what the API permits. Give keys the
  least rights the service offers.

## Updates

- In release builds, `agentkeys` checks GitHub Releases for
  `RitoGamingPLZ/agentkeys` 120 seconds after startup and then every 24 hours.
  It sends only the app version in the request.
- Update settings and actions require an unlocked vault and are never exposed
  through MCP or `agentkeys-ask`.
- When a newer version exists, a banner offers **Update now**, **Release
  notes**, and **Dismiss**. Nothing downloads or installs until you click
  **Update now**.
- After you click **Update now**, the download and `SHA256SUMS` check run while
  you keep working. Once verified, `agentkeys` locks the vault (denying any
  waiting approvals and ending active agent sessions), swaps in the new build
  (Windows installer, Windows portable zip, macOS `.app`, or Linux AppImage),
  and restarts locked. Click **Update now** when no agent call is mid-flight.
- Installs managed by Homebrew, Scoop, or `.deb` packages show the command or
  download hint instead of replacing files underneath the package manager.
- Turn automatic checks off in **Settings > Updates** or by setting
  `AGENTKEYS_NO_UPDATE_CHECK=1`. **Check now** remains available. Turning
  them off in Settings writes `no_update_check = true` to `agentkeys.toml`,
  which older versions cannot read.
- **Limit:** `SHA256SUMS` is fetched from the same GitHub Release as the
  download, so it detects broken or altered transfers rather than a takeover of
  the release itself.

## Limits of this version

- It covers API calls with JSON or form data. `git push`, `gh` and other
  command line tools do not go through it yet.
- Keys that your own app needs to run (`.env`) are not its job.
- One role can have 20 agent sessions and 5 waiting questions at a time.
- Subagents use the main agent's connection, so they also get its extra roles.
- An API's answer larger than 1 MB is left out whole, and the agent is told to
  ask for less.
- The builds are unsigned.

## Build from source

Needs Rust 1.101.0 (see `rust-toolchain.toml`). On Linux also
`libfontconfig1-dev`, `libdbus-1-dev`, `libxkbcommon-dev` and `pkg-config`, and
to run it `libxkbcommon-x11-0`.

```bash
cargo build --locked --release --manifest-path app/Cargo.toml
```

The installers are made by [cargo-packager](https://crates.io/crates/cargo-packager)
0.11.8, set up in `app/Cargo.toml`; the steps are in
`.github/workflows/app-release.yml`.

The screens are drawn by [Slint](https://slint.dev) (`app/slint/`) with the
software renderer. `app/slint/dev/` has a made-up core to see them and check
them without the app.

Releases, signing and package managers:
[packaging/agentkeys/README.md](../packaging/agentkeys/README.md).

## Licence

The app in `app/`, and so every agentkeys download, is
[GPL-3.0-only](LICENSE). The rest of the repository (`core/`, `src/`,
`broker/`, `cli/`, `skills/`, `plugins/`, and `packaging/`) is
[Apache-2.0](../LICENSE).
