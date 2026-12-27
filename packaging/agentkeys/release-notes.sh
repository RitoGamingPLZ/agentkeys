#!/bin/sh
# Writes the text of a release to stdout.
# release-notes.sh <version> <SHA256SUMS> <owner/name> <commit> [previous tag]
# PRIVATE=true leaves out the attestation command (not offered there).
set -eu
version=$1 sums=$2 repo=$3 commit=$4 previous=${5:-}
tag="app-v$version"
files="https://github.com/$repo/releases/download/$tag"

# Commit subjects of one kind since the previous release, as a list.
changes() { # <title> <type pattern>
	list=$(git log --no-merges --format='%s (%h)' ${previous:+"$previous.."}"$commit" |
		grep -E "^($2)(\([^)]*\))?!?: " | sed -E 's/^[a-z]+(\([^)]*\))?!?: /- /') || true
	[ -z "$list" ] || printf '### %s\n\n%s\n\n' "$1" "$list"
}

row() { # <system> <file>
	hash=$(awk -v f="$2" '$2 == f {print $1}' "$sums")
	[ -n "$hash" ] || { echo "no checksum for $2" >&2; exit 1; }
	# shellcheck disable=SC2016 # backticks are Markdown
	printf '| %s | [%s](%s/%s) | `%s` |\n' "$1" "$2" "$files" "$2" "$hash"
}

cat <<EOF
agentkeys keeps your API keys and decides which AI agent may use which one.
New here? Read the [guide](https://github.com/$repo/blob/$commit/app/README.md).

## What changed

EOF
if [ -n "$previous" ]; then
	all=$(changes New feat; changes Fixed fix; changes Faster perf; changes Documentation docs)
	if [ -n "$all" ]; then
		printf '%s\n\n' "$all"
	else
		printf 'Nothing a user notices: only internal changes.\n\n'
	fi
	printf 'All changes: https://github.com/%s/compare/%s...%s\n' "$repo" "$previous" "$tag"
else
	echo "The first release."
fi

cat <<EOF

## Install or update

\`\`\`sh
# macOS (Apple chips), Homebrew
brew tap $repo https://github.com/$repo
brew install --cask $(echo "$repo" | tr '[:upper:]' '[:lower:]')/agentkeys

# macOS or Linux, script (desktop app)
curl -fsSL https://github.com/$repo/releases/latest/download/install-agentkeys.sh | sh

# macOS or Linux, headless CLI only (no GUI or FUSE needed)
curl -fsSL https://github.com/$repo/releases/latest/download/install-agentkeys.sh | sh -s -- --cli
\`\`\`

\`\`\`powershell
# Windows, Scoop
scoop bucket add agentkeys https://github.com/$repo
scoop install agentkeys/agentkeys

# Windows, script (no admin rights)
irm https://github.com/$repo/releases/latest/download/install-agentkeys.ps1 | iex

# Windows, headless CLI only
\$env:AGENTKEYS_CLI=1; irm https://github.com/$repo/releases/latest/download/install-agentkeys.ps1 | iex
\`\`\`

Already installed: click **Update now** in the app (Windows installer/portable,
macOS \`.app\`, or Linux AppImage), run \`brew upgrade --cask agentkeys\` or
\`scoop update agentkeys\` for package manager installs, or run
\`agentkeys-cli update\` for the headless CLI. Your keys, roles and password stay.

## Files

| System | File | SHA-256 |
|---|---|---|
EOF
row "Windows x64, installer" agentkeys-windows-x64-setup.exe
row "Windows x64, portable" agentkeys-windows-x64-portable.zip
row "Windows x64, headless CLI" agentkeys-cli-windows-x64.zip
row "macOS 11+, Apple chips" agentkeys-macos-arm64.dmg
row "macOS 11+, headless CLI" agentkeys-cli-macos-arm64.tar.gz
row "Debian 12+, Ubuntu 22.04+" agentkeys-linux-x64.deb
row "Other Linux" agentkeys-linux-x64.AppImage
row "Linux x64, headless CLI" agentkeys-cli-linux-x64.tar.gz

cat <<EOF

**These files are not signed yet**, so Windows and macOS warn at the first start:
[what to click](https://github.com/$repo/blob/$commit/app/README.md#first-start-of-an-unsigned-app).
EOF
if [ "${PRIVATE:-}" != true ]; then
	cat <<EOF

To check that GitHub built a file from this repository:
\`gh attestation verify <file> --repo $repo\`
EOF
fi
cat <<EOF

Built and tested on Windows, macOS and Linux from commit $commit.
Licence: desktop app [GPL-3.0-only](https://github.com/$repo/blob/$commit/app/LICENSE), headless CLI [Apache-2.0](https://github.com/$repo/blob/$commit/LICENSE). The source code
is at that commit and in the archives below; the licences of all parts inside the desktop app are in \`THIRD-PARTY.txt\`.
EOF
