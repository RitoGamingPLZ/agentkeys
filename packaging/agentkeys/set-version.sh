#!/bin/sh
# Set the app's version for one build, without committing it. The installers take the
# version from app/Cargo.toml; the lockfile is kept in step so that
# `--locked` still works. Usage: set-version.sh 0.1.42
set -eu
version=${1:?usage: set-version.sh VERSION}
root=$(cd "$(dirname "$0")/../.." && pwd)
awk -v v="$version" '!done && /^version = / { $0 = "version = \"" v "\""; done = 1 } { print }' \
	"$root/app/Cargo.toml" >"$root/app/Cargo.toml.new"
mv "$root/app/Cargo.toml.new" "$root/app/Cargo.toml"
awk -v v="$version" '/^version = / && mine { sub(/"[^"]*"/, "\"" v "\""); mine = 0 } /^name = / { mine = ($0 ~ /^name = "agentkeys"\r?$/) } { print }' \
	"$root/app/Cargo.lock" >"$root/app/Cargo.lock.new"
mv "$root/app/Cargo.lock.new" "$root/app/Cargo.lock"
grep -q "^version = \"$version\"" "$root/app/Cargo.toml"
grep -A1 '^name = "agentkeys"' "$root/app/Cargo.lock" | grep -q "^version = \"$version\""
awk -v v="$version" '!done && /^version = / { $0 = "version = \"" v "\""; done = 1 } { print }' \
	"$root/cli/Cargo.toml" >"$root/cli/Cargo.toml.new"
mv "$root/cli/Cargo.toml.new" "$root/cli/Cargo.toml"
awk -v v="$version" '/^version = / && mine { sub(/"[^"]*"/, "\"" v "\""); mine = 0 } /^name = / { mine = ($0 ~ /^name = "agentkeys-cli"\r?$/) } { print }' \
	"$root/Cargo.lock" >"$root/Cargo.lock.new"
mv "$root/Cargo.lock.new" "$root/Cargo.lock"
grep -q "^version = \"$version\"" "$root/cli/Cargo.toml"
grep -A1 '^name = "agentkeys-cli"' "$root/Cargo.lock" | grep -q "^version = \"$version\""
