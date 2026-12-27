# Contributing to agentkeys

Contributions from both humans and AI coding agents are welcome. Read [AGENTS.md](AGENTS.md) and [CLAUDE.md](CLAUDE.md) before opening a pull request.

## Prerequisites

- **Rust** 1.101.0 (see `rust-toolchain.toml`)
- **Desktop app builds (`app/`):** on Linux `libfontconfig1-dev`, `libdbus-1-dev`, `libxkbcommon-dev`, `pkg-config`, and runtime `libxkbcommon-x11-0`.
- **Root workspace (`core/`, `src/`, `broker/`, `cli/`):** no web view or GTK packages needed (only `libdbus-1-dev` and `pkg-config` on Linux for Secret Service).
- **Optional checks:** `cargo-deny`, `shellcheck`, `jq`, `ruby`, `python3`, `xvfb` + `openbox` + `xdotool` + ImageMagick + `x11-utils` (for `app/slint/dev/`).

## Licence boundary

- `app/` (and distributed desktop bundles) is **GPL-3.0-only** (`app/LICENSE`).
- `core/`, `src/`, `broker/`, `cli/`, `skills/`, `plugins/`, `packaging/`, and docs are **Apache-2.0** (`LICENSE`).
- Do **not** copy code from `app/` into the Apache-2.0 crates. `cargo-deny` enforces licence compatibility for both workspaces.

## Development workflow

1. Find an open issue (check `good first issue` and `help wanted`).
2. Keep changes focused. One logical change per PR.
3. Add tests for executable code and regression tests for bug fixes.
4. Run the local quality gate:

```sh
sh scripts/check.sh
```

`app/` is a separate Cargo workspace, so format-check it with `cargo fmt --manifest-path app/Cargo.toml -- --check` or run `sh scripts/check.sh`.

For changes to the main window (`app/slint/`, `app/src/window/`), `cargo test`
clicks through it without a screen. For pictures of every screen, light and
dark:

```sh
cargo build --locked --manifest-path app/Cargo.toml
xvfb-run -a sh -c 'openbox & sleep 1; cd app/slint/dev && python3 fakemain.py shots ../../target/debug/agentkeys-window /tmp/shots'
```

For popup changes in `app/src/ask/` or `app/slint/ask.slint`:

```sh
cargo build --locked --release --manifest-path app/Cargo.toml --bin agentkeys-ask
xvfb-run -a sh -c 'openbox & sleep 1; python3 app/slint/dev/fakecore.py check app/target/release/agentkeys-ask'
# On Linux with Wayland compositors (sway/weston) installed:
python3 app/slint/dev/wayland.py app/target/release/agentkeys-ask
```

For headless CLI changes in `cli/`:

```sh
cargo test -p agentkeys-cli
cargo run -p agentkeys-cli -- --help
```

## Security rules for PRs

- Never print, log, or commit API keys, passwords, role tokens, or request bodies.
- Never accept passwords from argv or piped stdin.
- Keep every program free of web view libraries (`python3 packaging/agentkeys/linked.py app/target/release`).
- Release updates must stay opt-out (`AGENTKEYS_NO_UPDATE_CHECK=1` and Settings toggle), query only GitHub Releases for `RitoGamingPLZ/agentkeys`, verify `SHA256SUMS`, wait for user confirmation, lock the vault before applying, and never run via MCP or `agentkeys-ask`.
- Follow plain short English in UI copy and docs (avoid em dashes).

## Reporting security issues

Do not open a public issue. Use GitHub's private **Security -> Report a vulnerability** advisory form. See [SECURITY.md](SECURITY.md).
