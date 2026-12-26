#!/bin/sh
# Render the winget manifests of a made-up release and check their fields.
#
#   check-winget.sh OUTPUT_FOLDER
#
# The manifests are left in OUTPUT_FOLDER/manifests for a schema check or
# "winget validate".
set -eu
out=${1:?OUTPUT_FOLDER}
here=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$out/manifests"

hash=$(printf 'a%.0s' $(seq 64))
for file in agentkeys-macos-arm64.dmg agentkeys-windows-x64-portable.zip agentkeys-windows-x64-setup.exe; do
	echo "$hash  $file"
done >"$out/SHA256SUMS"
WINGET_OUT="$out/manifests" sh "$here/render.sh" 0.1.999 "$out/SHA256SUMS" example-owner/agentkeys "$out/rest"

fail() {
	echo "winget manifests: $1" >&2
	exit 1
}
# has FILE LINE: the file has exactly this line.
has() {
	grep -Fxq -- "$2" "$out/manifests/$1" || fail "$1 lacks: $2"
}

name=example-owner.agentkeys
for file in "$name.yaml" "$name.installer.yaml" "$name.locale.en-US.yaml"; do
	[ -f "$out/manifests/$file" ] || fail "$file is missing"
	! grep -q '@[A-Z0-9_]*@' "$out/manifests/$file" || fail "$file has an unfilled placeholder"
	has "$file" "PackageIdentifier: $name"
	has "$file" "PackageVersion: 0.1.999"
	has "$file" "ManifestVersion: 1.28.0"
done
has "$name.yaml" "DefaultLocale: en-US"
has "$name.yaml" "ManifestType: version"
has "$name.installer.yaml" "ManifestType: installer"
has "$name.installer.yaml" "InstallerType: nullsoft"
has "$name.installer.yaml" "  InstallerUrl: https://github.com/example-owner/agentkeys/releases/download/app-v0.1.999/agentkeys-windows-x64-setup.exe"
has "$name.installer.yaml" "  InstallerSha256: $hash"
has "$name.locale.en-US.yaml" "ManifestType: defaultLocale"
has "$name.locale.en-US.yaml" "PackageLocale: en-US"
has "$name.locale.en-US.yaml" "Publisher: example-owner"
has "$name.locale.en-US.yaml" "PackageName: agentkeys"
has "$name.locale.en-US.yaml" "License: GPL-3.0-only"
grep -q '^ShortDescription: .' "$out/manifests/$name.locale.en-US.yaml" || fail "no ShortDescription"
grep -q 'not code signed' "$out/manifests/$name.locale.en-US.yaml" || fail "does not say the build is unsigned"
echo "winget manifests: ok"
