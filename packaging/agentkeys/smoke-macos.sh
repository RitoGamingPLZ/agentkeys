#!/bin/sh
# Smoke test on a macOS CI runner. The app opens the default keychain at
# start and would wait forever behind a password dialog that nobody can see,
# so it gets a new, unlocked keychain that never locks by itself.
# Usage: smoke-macos.sh <app>   (for a throwaway machine only: it changes the
# account's default keychain)
set -eu
here=$(cd "$(dirname "$0")" && pwd)
[ "${CI:-}" = true ] || { echo "this changes your default keychain; CI only" >&2; exit 1; }
kc="$(mktemp -d)/smoke.keychain-db"
security create-keychain -p smoke-test "$kc"
security set-keychain-settings "$kc"
security unlock-keychain -p smoke-test "$kc"
security list-keychains -d user -s "$kc" login.keychain-db
security default-keychain -d user -s "$kc"
exec python3 "$here/${TEST:-smoke.py}" "$@"
