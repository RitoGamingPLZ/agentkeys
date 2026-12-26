#!/bin/sh
# Test the download-and-verify part of install-agentkeys.sh on Linux against a
# local web server with fake files (desktop AppImage and --cli archive).
# Needs: curl python3 tar. Usage: sh packaging/agentkeys/test-install.sh
set -eu
root=$(cd "$(dirname "$0")/../.." && pwd)
tmp=$(mktemp -d)
server=
trap '[ -z "$server" ] || kill "$server" 2>/dev/null; rm -rf "$tmp"' EXIT
mkdir "$tmp/files" "$tmp/cli-src"
file=agentkeys-linux-x64.AppImage
cli_file=agentkeys-cli-linux-x64.tar.gz
printf 'not a real app\n' >"$tmp/files/$file"
printf '#!/bin/sh\necho fake-cli\n' >"$tmp/cli-src/agentkeys-cli"
chmod 755 "$tmp/cli-src/agentkeys-cli"
tar -czf "$tmp/files/$cli_file" -C "$tmp/cli-src" agentkeys-cli
(cd "$tmp/files" && sha256sum "$file" "$cli_file" >SHA256SUMS)
python3 -I -m http.server 8765 --bind 127.0.0.1 --directory "$tmp/files" >/dev/null 2>&1 &
server=$!
curl -fsS --retry 20 --retry-delay 1 --retry-all-errors -o /dev/null http://127.0.0.1:8765/SHA256SUMS

install() {
	dir=$1
	shift
	AGENTKEYS_DOWNLOAD_URL=http://127.0.0.1:8765 AGENTKEYS_INSTALL_DIR="$tmp/$dir" \
		sh "$root/install-agentkeys.sh" "$@"
}
fail() { echo "FAIL: $*" >&2; exit 1; }

install good || fail "a matching file is refused"
cmp "$tmp/good/agentkeys" "$tmp/files/$file" || fail "wrong file installed"
echo "ok: a matching file is installed"

install good-cli --cli || fail "a matching cli archive is refused"
cmp "$tmp/good-cli/agentkeys-cli" "$tmp/cli-src/agentkeys-cli" || fail "wrong cli file installed"
[ -x "$tmp/good-cli/agentkeys-cli" ] || fail "installed cli is not executable"
echo "ok: a matching cli archive is installed"

printf 'changed\n' >>"$tmp/files/$cli_file"
if install bad-cli --cli 2>"$tmp/err"; then fail "a wrong cli hash is accepted"; fi
grep -q 'checksum mismatch' "$tmp/err" || fail "cli not refused for its checksum"
[ ! -e "$tmp/bad-cli" ] || fail "something was installed after a wrong cli hash"
echo "ok: a wrong cli hash is refused"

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
