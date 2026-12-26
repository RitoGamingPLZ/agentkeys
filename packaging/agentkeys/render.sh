#!/bin/sh
# Write the Homebrew cask and the Scoop manifest for one release.
#
#   render.sh VERSION SHA256SUMS OWNER/NAME [OUTPUT_ROOT]
#
# BASE_URL overrides where the files are downloaded from (tests).
# WINGET_OUT=<folder> also fills in the winget manifests there.
set -eu
version=${1:?VERSION} sums=${2:?SHA256SUMS} repo=${3:?OWNER/NAME}
here=$(cd "$(dirname "$0")" && pwd)
out=${4:-$here/../..}

hash_of() {
	h=$(awk -v f="$1" '$2 == f || $2 == "*" f { print $1; exit }' "$sums")
	printf '%s' "$h" | grep -Eqx '[0-9a-f]{64}' || { echo "no SHA-256 for $1 in $sums" >&2; exit 1; }
	printf '%s' "$h"
}
dmg=$(hash_of agentkeys-macos-arm64.dmg)
zip=$(hash_of agentkeys-windows-x64-portable.zip)

# #{version} is Ruby's, filled in by Homebrew.
cask_url=${BASE_URL:-"https://github.com/$repo/releases/download/app-v#{version}"}
zip_url=${BASE_URL:-"https://github.com/$repo/releases/download/app-v$version"}

mkdir -p "$out/Casks" "$out/bucket"
cat >"$out/Casks/agentkeys.rb" <<CASK
# Written by packaging/agentkeys/render.sh on every release. Do not edit.
cask "agentkeys" do
  version "$version"
  sha256 "$dmg"

  url "$cask_url/agentkeys-macos-arm64.dmg"
  name "agentkeys"
  desc "Decide which AI agent may use which of your API keys"
  homepage "https://github.com/$repo"

  depends_on arch: :arm64
  depends_on macos: :big_sur

  app "agentkeys.app"

  uninstall quit: "dev.agentkeys.app"

  zap trash: [
    "~/Library/Application Support/agentkeys",
    "~/Library/Caches/dev.agentkeys.app",
    "~/Library/LaunchAgents/agentkeys.plist",
    "~/Library/WebKit/dev.agentkeys.app",
  ]

  caveats <<~EOS
    agentkeys is not signed or notarized by Apple yet, so macOS blocks the
    first start. Either open it once, then go to System Settings > Privacy &
    Security and click "Open Anyway", or run:

      xattr -dr com.apple.quarantine /Applications/agentkeys.app

    Only do this if you trust this download.
  EOS
end
CASK

cat >"$out/bucket/agentkeys.json" <<JSON
{
    "version": "$version",
    "description": "Decide which AI agent may use which of your API keys",
    "homepage": "https://github.com/$repo",
    "license": "GPL-3.0-only",
    "notes": "agentkeys is not signed yet. It needs the WebView2 runtime, which Windows 11 has.",
    "architecture": {
        "64bit": {
            "url": "$zip_url/agentkeys-windows-x64-portable.zip",
            "hash": "$zip"
        }
    },
    "bin": "agentkeys.exe",
    "shortcuts": [["agentkeys.exe", "agentkeys"]]
}
JSON

if [ -n "${WINGET_OUT:-}" ]; then
	setup=$(hash_of agentkeys-windows-x64-setup.exe)
	owner=${repo%%/*}
	mkdir -p "$WINGET_OUT"
	for template in "$here"/winget/*.yaml.in; do
		name=$(basename "$template" .in)
		sed -e "s|@VERSION@|$version|g" -e "s|@REPO@|$repo|g" -e "s|@OWNER@|$owner|g" \
			-e "s|@SHA256@|$setup|g" "$template" >"$WINGET_OUT/$owner.$name"
	done
fi
