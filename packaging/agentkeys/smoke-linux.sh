#!/bin/sh
# Smoke test on Linux without a screen: virtual X server, a D-Bus session and
# an unlocked GNOME Keyring as the Secret Service. Usage: smoke-linux.sh <app>
# Needs: xvfb xauth dbus gnome-keyring python3. For a throwaway machine only.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
XDG_RUNTIME_DIR=$(mktemp -d)
export XDG_RUNTIME_DIR
# Virtual screens have no GPU.
export WEBKIT_DISABLE_DMABUF_RENDERER=1 WEBKIT_DISABLE_COMPOSITING_MODE=1
# shellcheck disable=SC2016 # expanded by the inner shell
exec xvfb-run -a dbus-run-session -- sh -ec '
	printf %s smoke-test | gnome-keyring-daemon --unlock --components=secrets >/dev/null
	python3 "$0/${TEST:-smoke.py}" "$@"
' "$here" "$@"
