#!/bin/sh
# Rux32 installer for Linux and macOS.
#
#   curl -fsSL https://raw.githubusercontent.com/yonisubin/OS/HEAD/install/install.sh | sh
#
# Installs the latest release bundle (kernel, disk image and the rux-emu
# emulator, so QEMU is not needed) into ~/.local/share/rux32 and a `rux32`
# command into ~/.local/bin. Settings (environment variables):
#   RUX32_REPO     GitHub repository (default yonisubin/OS)
#   RUX32_BUNDLE   install from this local .tar.gz (or URL) instead
#   RUX32_PREFIX   install directory (default ~/.local/share/rux32)
#   RUX32_BIN      directory for the `rux32` command (default ~/.local/bin)
set -eu

REPO="${RUX32_REPO:-yonisubin/OS}"
PREFIX="${RUX32_PREFIX:-$HOME/.local/share/rux32}"
BIN="${RUX32_BIN:-$HOME/.local/bin}"

say() { printf 'rux32-install: %s\n' "$*"; }
die() { say "error: $*" >&2; exit 1; }

case "$(uname -s)" in
Linux) os=linux ;;
Darwin) os=macos ;;
*) die "unsupported system $(uname -s) (on Windows use install.ps1)" ;;
esac
case "$(uname -m)" in
x86_64 | amd64) arch=x86_64 ;;
aarch64 | arm64) arch=aarch64 ;;
*) die "unsupported CPU $(uname -m)" ;;
esac
platform="$os-$arch"

fetch() {
    if command -v curl >/dev/null 2>&1; then
        curl -fsSL "$1" -o "$2"
    elif command -v wget >/dev/null 2>&1; then
        wget -q "$1" -O "$2"
    else
        die "need curl or wget"
    fi
}

tmp=$(mktemp -d "${TMPDIR:-/tmp}/rux32-install.XXXXXX")
trap 'rm -rf "$tmp"' EXIT

src="${RUX32_BUNDLE:-https://github.com/$REPO/releases/latest/download/rux32-$platform.tar.gz}"
say "downloading $src"
case "$src" in
http://* | https://*) fetch "$src" "$tmp/bundle.tar.gz" || die "download failed (is there a release for $platform?)" ;;
*) [ -f "$src" ] || die "$src not found"; cp "$src" "$tmp/bundle.tar.gz" ;;
esac

mkdir -p "$tmp/x"
tar -xzf "$tmp/bundle.tar.gz" -C "$tmp/x"
dir=$(find "$tmp/x" -mindepth 1 -maxdepth 1 -type d | head -n 1)
[ -n "$dir" ] && [ -x "$dir/bin/rux-emu" ] || die "the bundle looks broken"

rm -rf "$PREFIX"
mkdir -p "$(dirname "$PREFIX")" "$BIN"
mv "$dir" "$PREFIX"
ln -sf "$PREFIX/rux32" "$BIN/rux32"

say "installed $(cat "$PREFIX/VERSION") into $PREFIX"
case ":$PATH:" in
*":$BIN:"*) ;;
*) say "note: add $BIN to your PATH, e.g.: export PATH=\"$BIN:\$PATH\"" ;;
esac
say "run 'rux32' to start Rux32, or 'rux32 test' to run its self-tests"
