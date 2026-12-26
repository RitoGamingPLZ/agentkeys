#!/bin/sh
# Test the download-and-verify part of install-agentkeys.sh on Linux against a
# local web server with fake files. The fake app is never started.
# Needs: curl python3. Usage: sh packaging/agentkeys/test-install.sh
set -eu
root=$(cd "$(dirname "$0")/../.." && pwd)
tmp=$(mktemp -d)
server=
trap '[ -z "$server" ] || kill "$server" 2>/dev/null; rm -rf "$tmp"' EXIT
mkdir "$tmp/files"
file=agentkeys-linux-x64.AppImage
printf 'not a real app\n' >"$tmp/files/$file"
(cd "$tmp/files" && sha256sum "$file" >SHA256SUMS)
python3 -I -m http.server 8765 --bind 127.0.0.1 --directory "$tmp/files" >/dev/null 2>&1 &
server=$!
sleep 1

install() {
	AGENTKEYS_DOWNLOAD_URL=http://127.0.0.1:8765 AGENTKEYS_INSTALL_DIR="$tmp/$1" \
		sh "$root/install-agentkeys.sh"
}
fail() { echo "FAIL: $*" >&2; exit 1; }

install good || fail "a matching file is refused"
cmp "$tmp/good/agentkeys" "$tmp/files/$file" || fail "wrong file installed"
echo "ok: a matching file is installed"

printf 'changed\n' >>"$tmp/files/$file"
if install bad 2>"$tmp/err"; then fail "a wrong hash is accepted"; fi
grep -q 'checksum mismatch' "$tmp/err" || fail "not refused for its checksum"
[ ! -e "$tmp/bad" ] || fail "something was installed after a wrong hash"
echo "ok: a wrong hash is refused"

: >"$tmp/files/SHA256SUMS"
if install none 2>"$tmp/err"; then fail "a missing hash is accepted"; fi
grep -q 'no entry' "$tmp/err" || fail "not refused for the missing entry"
echo "ok: a missing hash is refused"

rm "$tmp/files/SHA256SUMS"
if install gone 2>/dev/null; then fail "a missing SHA256SUMS is accepted"; fi
[ ! -e "$tmp/gone" ] || fail "something was installed without SHA256SUMS"
echo "ok: a missing SHA256SUMS is refused"
