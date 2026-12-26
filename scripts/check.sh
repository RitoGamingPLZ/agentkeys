#!/bin/sh
# One-command local quality gate for agentkeys contributors and CI parity.
# Usage: sh scripts/check.sh [--ui] [--smoke]
set -eu

run_ui=0
run_smoke=0
for arg in "$@"; do
	case "$arg" in
	--ui) run_ui=1 ;;
	--smoke) run_smoke=1 ;;
	-h | --help)
		echo "Usage: sh scripts/check.sh [--ui] [--smoke]"
		exit 0
		;;
	*)
		echo "Unknown option: $arg" >&2
		exit 1
		;;
	esac
done

root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"

echo "==> Formatting"
cargo fmt --all -- --check
cargo fmt --manifest-path app/Cargo.toml -- --check

echo "==> Clippy (root workspace + agentkeys-cli)"
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo clippy -p mcp-warden --no-default-features -- -D warnings

echo "==> Tests (root workspace + broker + cli)"
cargo test --workspace --all-features --no-fail-fast
cargo test -p mcp-warden --no-default-features --no-fail-fast
cargo test -p agentkeys-broker --no-fail-fast
cargo test -p agentkeys-cli --no-fail-fast

echo "==> Clippy and tests (desktop app)"
cargo clippy --locked --manifest-path app/Cargo.toml --all-targets -- -D warnings
cargo test --locked --manifest-path app/Cargo.toml

if command -v cargo-deny >/dev/null 2>&1; then
	echo "==> cargo-deny"
	cargo-deny check
	cargo-deny --manifest-path app/Cargo.toml --config deny.toml check
else
	echo "skip: cargo-deny not installed"
fi

if command -v shellcheck >/dev/null 2>&1; then
	echo "==> shellcheck"
	shellcheck install.sh install-agentkeys.sh scripts/check.sh packaging/*.sh packaging/agentkeys/*.sh
else
	echo "skip: shellcheck not installed"
fi

echo "==> winget manifests"
tmp=$(mktemp -d)
sh packaging/agentkeys/check-winget.sh "$tmp"
rm -rf "$tmp"

echo "==> Install script check"
sh packaging/agentkeys/test-install.sh

if command -v jq >/dev/null 2>&1; then
	echo "==> JSON manifests"
	jq empty bucket/agentkeys.json app/tauri.conf.json .claude-plugin/marketplace.json plugins/agentkeys/.claude-plugin/plugin.json
fi

if command -v ruby >/dev/null 2>&1; then
	echo "==> Homebrew cask"
	ruby -c Casks/agentkeys.rb
fi

if [ "$run_ui" = 1 ]; then
	echo "==> Headless UI checks"
	NO_SHOTS=1 node app/ui-dev/check.js
fi

if [ "$run_smoke" = 1 ]; then
	echo "==> Release build, linkage, smoke and battle tests"
	cargo build --locked --release --manifest-path app/Cargo.toml
	python3 packaging/agentkeys/linked.py app/target/release
	sh packaging/agentkeys/smoke-linux.sh app/target/release/agentkeys
	TEST=battle.py sh packaging/agentkeys/smoke-linux.sh app/target/release/agentkeys
fi

echo "All checks passed."
