#!/bin/sh
# Installs Rusty Downloader for the current user (~/.local).
set -e
HERE="$(cd "$(dirname "$0")" && pwd)"
mkdir -p "$HOME/.local/bin" "$HOME/.local/share/applications"
install -m 755 "$HERE/rusty-downloader" "$HOME/.local/bin/rusty-downloader"
install -m 644 "$HERE/rusty-downloader.desktop" "$HOME/.local/share/applications/rusty-downloader.desktop"
echo "Installed to ~/.local/bin/rusty-downloader (make sure ~/.local/bin is on your PATH)."
