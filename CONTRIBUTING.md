# Contributing to agentkeys

Contributions from both humans and AI coding agents are welcome. Read [AGENTS.md](AGENTS.md) and [CLAUDE.md](CLAUDE.md) before opening a pull request.

## Prerequisites

- **Rust** 1.94.1+ (see `rust-toolchain.toml`)
- **Desktop app builds (`app/`):** [Tauri system prerequisites](https://tauri.app/start/prerequisites/) plus `libxkbcommon-x11-0` and `libfontconfig1` on Linux.
- **Root workspace (`core/`, `src/`, `broker/`, `cli/`):** no web view or GTK packages needed (only `libdbus-1-dev` and `pkg-config` on Linux for Secret Service).
- **Optional checks:** `cargo-deny`, `shellcheck`, `jq`, `ruby`, `python3`, Node 22 + `puppeteer-core` + Chromium (for `app/ui-dev/check.js`), `xvfb` + `openbox` + `xdotool` + ImageMagick + `x11-utils` (for `app/ask-ui/dev/fakecore.py`).

## Licence boundary

- `app/` (and distributed desktop bundles) is **GPL-3.0-only** (`app/LICENSE`).
- `core/`, `src/`, `broker/`, `cli/`, skills, and docs are **Apache-2.0** (`LICENSE`).
- Do **not** copy code from `app/` into the Apache-2.0 crates. `cargo-deny` enforces licence compatibility for both workspaces.

## Development workflow

1. Find an open issue (check `good first issue` and `help wanted`).
2. Keep changes focused. One logical change per PR.
3. Add tests for executable code and regression tests for bug fixes.
4. Run the local quality gate:

```sh
sh scripts/check.sh
```

For UI changes in `app/ui/`:

```sh
node app/ui-dev/serve.js               # preview at http://127.0.0.1:8080/index.html?s=filled
NODE_PATH=<node_modules> node app/ui-dev/check.js
```

For native popup changes in `app/src/ask/` or `app/ask-ui/`:

```sh
cargo build --locked --release --manifest-path app/Cargo.toml --bin agentkeys-ask
xvfb-run -a sh -c 'openbox & sleep 1; python3 app/ask-ui/dev/fakecore.py check app/target/release/agentkeys-ask'
```

For headless CLI changes in `cli/`:

```sh
cargo test -p agentkeys-cli
cargo run -p agentkeys-cli -- --help
```

## Security rules for PRs

- Never print, log, or commit API keys, passwords, role tokens, or request bodies.
- Never accept passwords from argv or piped stdin.
- Keep `agentkeys` and `agentkeys-ask` free of web view libraries (`python3 packaging/agentkeys/linked.py app/target/release`).
- Follow plain short English in UI copy and docs (avoid em dashes).

## Reporting security issues

Do not open a public issue. Use GitHub's private **Security -> Report a vulnerability** advisory form. See [SECURITY.md](SECURITY.md).
