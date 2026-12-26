#!/bin/sh
# Put the programs cargo-packager builds the installers with where it looks
# for them: each at a fixed version, downloaded with retries and checked.
# By itself it takes some of them unchecked. Run before the packaging.
set -eu

get() { # target file, address, SHA-256
	mkdir -p "$(dirname "$1")"
	curl -fsSL --retry 5 --retry-all-errors -o "$1" "$2"
	printf '%s  %s\n' "$3" "$1" >"$1.sha256"
	if command -v sha256sum >/dev/null 2>&1; then
		sha256sum -c "$1.sha256" >/dev/null
	else
		shasum -a 256 -c "$1.sha256" >/dev/null
	fi
	rm "$1.sha256"
	chmod 755 "$1"
}

tauri=https://github.com/tauri-apps
case $(uname -s) in
Linux)
	dir=${XDG_CACHE_HOME:-$HOME/.cache}/.cargo-packager/AppImage
	linuxdeploy=$tauri/binary-releases/releases/download/linuxdeploy
	plugin=https://github.com/linuxdeploy/linuxdeploy-plugin-appimage/releases/download/1-alpha-20250213-1
	runtime=https://github.com/AppImage/type2-runtime/releases/download/20251108
	get "$dir/AppRun-x86_64" "$tauri/binary-releases/releases/download/apprun-old/AppRun-x86_64" \
		f30140a43a0a59e46db21bdefdf749b9e9f2c6946e92afabbacf98b8ae73fb4f
	get "$dir/linuxdeploy-x86_64.AppImage" "$linuxdeploy/linuxdeploy-x86_64.AppImage" \
		e762bea85c8eb0d4b3508d46e5c1f037f717d0f9303ae3b4aafc8b04991fa1ef
	get "$dir/linuxdeploy-plugin-appimage.AppImage" "$plugin/linuxdeploy-plugin-appimage-x86_64.AppImage" \
		992d502a248e14ab185448ddf6f6e7d25558cb84d4623c354c3af350c25fccb3
	# Else the newest one is downloaded while the AppImage is made. The
	# build step names this file in LDAI_RUNTIME_FILE.
	get "$dir/runtime-x86_64" "$runtime/runtime-x86_64" \
		2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d
	;;
Darwin)
	get "$HOME/Library/Caches/.cargo-packager/DMG/script/create-dmg" \
		https://raw.githubusercontent.com/create-dmg/create-dmg/28867ba3563ddef62f55dcf130677103b4296c42/create-dmg \
		d4be62531a0d4d4524d34fe0599b4ebdddd6f664931b4e0832536d1f0fd92b26
	;;
MINGW* | MSYS*)
	dir=$(cygpath -u "$LOCALAPPDATA")/.cargo-packager
	tmp=$(mktemp -d)
	get "$tmp/nsis.zip" "$tauri/binary-releases/releases/download/nsis-3.9/nsis-3.09.zip" \
		f5dc52eef1f3884230520199bac6f36b82d643d86b003ce51bd24b05c6ba7c91
	get "$tmp/appid.zip" "$tauri/binary-releases/releases/download/nsis-plugins-v0/NSIS-ApplicationID.zip" \
		1c2772b0edfb0f96a7524734d6c8fac1fc011f26221faf88f3ed2c950f0c06c0
	rm -rf "$dir/NSIS"
	mkdir -p "$dir"
	# The runners have no unzip; the tar of Windows itself reads zip files.
	untar=$(cygpath -u "$SYSTEMROOT")/System32/tar.exe
	"$untar" -xf "$(cygpath -w "$tmp/nsis.zip")" -C "$(cygpath -w "$tmp")"
	mv "$tmp/nsis-3.09" "$dir/NSIS"
	"$untar" -xf "$(cygpath -w "$tmp/appid.zip")" -C "$(cygpath -w "$tmp")" ReleaseUnicode/ApplicationID.dll
	mkdir -p "$dir/NSIS/Plugins/x86-unicode"
	cp "$tmp/ReleaseUnicode/ApplicationID.dll" "$dir/NSIS/Plugins/x86-unicode/"
	get "$dir/NSIS/Plugins/x86-unicode/nsis_tauri_utils.dll" \
		"$tauri/nsis-tauri-utils/releases/download/nsis_tauri_utils-v0.2.1/nsis_tauri_utils.dll" \
		0eed48313a7f904d7cc1977b70000ab3f11f18cadc8e6a69b807d288ca71f9db
	rm -rf "$tmp"
	;;
*)
	echo "no packaging tools for $(uname -s)" >&2
	exit 1
	;;
esac
