#!/bin/sh
# Install agentkeys from its latest GitHub release on macOS or Linux (x64).
#
#   curl -fsSL https://github.com/RitoGamingPLZ/agentkeys/releases/latest/download/install-agentkeys.sh | sh
#   curl -fsSL https://github.com/RitoGamingPLZ/agentkeys/releases/latest/download/install-agentkeys.sh | sh -s -- --cli
#
# Downloads the archive and SHA256SUMS, and installs nothing unless the checksum
# matches. No sudo. To update, quit agentkeys and run it again.
#
#   macOS desktop: agentkeys.app into /Applications (or ~/Applications)
#   Linux desktop: the AppImage as ~/.local/bin/agentkeys
#   --cli:         headless agentkeys-cli into ~/.local/bin/agentkeys-cli (no FUSE or GUI)
#
# Environment:
#   AGENTKEYS_CLI=1                install the headless CLI instead of the desktop app
#   AGENTKEYS_VERSION              a release such as 0.1.42 (default: latest)
#   AGENTKEYS_INSTALL_DIR          another target folder
#   AGENTKEYS_DOWNLOAD_URL         another source of the files (mirrors, tests)
#   AGENTKEYS_VERIFY_ATTESTATION=1 also check the GitHub build provenance
#                                  (needs the GitHub CLI "gh", logged in)
set -eu

repo=RitoGamingPLZ/agentkeys

say() { printf 'agentkeys install: %s\n' "$*" >&2; }
die() { say "error: $*"; exit 1; }

fetch() {
	if command -v curl >/dev/null 2>&1; then
		curl -fsSL -o "$2" "$1" || die "cannot download $1"
	elif command -v wget >/dev/null 2>&1; then
		wget -q -O "$2" "$1" || die "cannot download $1"
	else
		die "need curl or wget"
	fi
}

sha256() {
	if command -v sha256sum >/dev/null 2>&1; then
		sha256sum "$1" | cut -d' ' -f1
	else
		shasum -a 256 "$1" | cut -d' ' -f1
	fi
}

cleanup() {
	[ -z "${mount:-}" ] || hdiutil detach -quiet "$mount" 2>/dev/null || true
	rm -rf "$tmp"
}

main() {
	cli=${AGENTKEYS_CLI:-0}
	for arg in "$@"; do
		case "$arg" in
		--cli) cli=1 ;;
		-h | --help)
			say "usage: install-agentkeys.sh [--cli]"
			exit 0
			;;
		*) die "unknown option: $arg" ;;
		esac
	done

	os=$(uname -s)
	case "$os $(uname -m)" in
	Darwin\ *)
		# Not uname: it says x86_64 in a terminal that runs under Rosetta.
		[ "$(sysctl -n hw.optional.arm64 2>/dev/null)" = 1 ] || die "agentkeys needs a Mac with an Apple chip (M1 or newer)"
		if [ "$cli" = 1 ]; then
			file=agentkeys-cli-macos-arm64.tar.gz
		else
			file=agentkeys-macos-arm64.dmg
		fi
		;;
	"Linux x86_64" | "Linux amd64")
		if [ "$cli" = 1 ]; then
			file=agentkeys-cli-linux-x64.tar.gz
		else
			file=agentkeys-linux-x64.AppImage
		fi
		;;
	*) die "no build for $os $(uname -m) (on Windows use install-agentkeys.ps1)" ;;
	esac
	if [ "$cli" != 1 ] && pgrep -x agentkeys >/dev/null 2>&1; then
		die "agentkeys is running. Quit it from its tray icon, then run this again."
	fi

	version=${AGENTKEYS_VERSION:-}
	if [ -n "${AGENTKEYS_DOWNLOAD_URL:-}" ]; then
		base=${AGENTKEYS_DOWNLOAD_URL%/}
	elif [ -n "$version" ]; then
		base="https://github.com/$repo/releases/download/app-v$version"
	else
		base="https://github.com/$repo/releases/latest/download"
	fi

	tmp=$(mktemp -d)
	mount=
	trap cleanup EXIT
	trap 'exit 130' INT TERM

	say "downloading $file from $base"
	fetch "$base/$file" "$tmp/$file"
	fetch "$base/SHA256SUMS" "$tmp/SHA256SUMS"
	want=$(awk -v f="$file" '$2 == f || $2 == "*" f { print $1; exit }' "$tmp/SHA256SUMS")
	[ -n "$want" ] || die "SHA256SUMS has no entry for $file"
	got=$(sha256 "$tmp/$file")
	[ "$want" = "$got" ] || die "checksum mismatch for $file: expected $want, got $got"
	say "checksum ok"
	if [ "${AGENTKEYS_VERIFY_ATTESTATION:-}" = 1 ]; then
		command -v gh >/dev/null 2>&1 || die "AGENTKEYS_VERIFY_ATTESTATION=1 needs the GitHub CLI (gh)"
		gh attestation verify "$tmp/$file" --repo "$repo" >&2 || die "build provenance not verified"
		say "build provenance verified"
	fi

	if [ "$cli" = 1 ]; then
		dir=${AGENTKEYS_INSTALL_DIR:-$HOME/.local/bin}
		mkdir -p "$dir" "$tmp/cli"
		tar -xzf "$tmp/$file" -C "$tmp/cli"
		[ -f "$tmp/cli/agentkeys-cli" ] || die "archive did not contain agentkeys-cli"
		cp "$tmp/cli/agentkeys-cli" "$dir/.agentkeys-cli.new"
		chmod 755 "$dir/.agentkeys-cli.new"
		mv -f "$dir/.agentkeys-cli.new" "$dir/agentkeys-cli"
		say "installed $dir/agentkeys-cli"
		case ":$PATH:" in
		*":$dir:"*) ;;
		*) say "$dir is not on your PATH" ;;
		esac
	elif [ "$os" = Darwin ]; then
		dir=${AGENTKEYS_INSTALL_DIR:-/Applications}
		if [ -z "${AGENTKEYS_INSTALL_DIR:-}" ] && [ ! -w "$dir" ]; then
			dir=$HOME/Applications
		fi
		mkdir -p "$dir" "$tmp/mnt"
		hdiutil attach -quiet -nobrowse -readonly -mountpoint "$tmp/mnt" "$tmp/$file"
		mount=$tmp/mnt
		rm -rf "$dir/agentkeys.app.new"
		cp -R "$mount/agentkeys.app" "$dir/agentkeys.app.new"
		rm -rf "$dir/agentkeys.app"
		mv "$dir/agentkeys.app.new" "$dir/agentkeys.app"
		say "installed $dir/agentkeys.app"
		say "it is not signed by Apple; a file fetched by this script is not checked by Gatekeeper"
	else
		dir=${AGENTKEYS_INSTALL_DIR:-$HOME/.local/bin}
		mkdir -p "$dir"
		cp "$tmp/$file" "$dir/.agentkeys.new"
		chmod 755 "$dir/.agentkeys.new"
		mv -f "$dir/.agentkeys.new" "$dir/agentkeys"
		say "installed $dir/agentkeys"
		say "the AppImage needs FUSE 2 (package libfuse2 or libfuse2t64) and a keyring such as GNOME Keyring or KWallet"
		case ":$PATH:" in
		*":$dir:"*) ;;
		*) say "$dir is not on your PATH" ;;
		esac
	fi
}

# The whole script is read before this line runs, so a cut download does nothing.
main "$@"
