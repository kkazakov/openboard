#!/usr/bin/env bash
# Builds the Linux release tarball locally: the GTK app, the CLI, a .desktop file, and the icon.
# Usage: tools/linux-package.sh [--no-build]
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"
if [[ "${1:-}" != "--no-build" ]]; then
  cargo build --release --manifest-path core/Cargo.toml --bin openboard
  cargo build --release --manifest-path gtk/Cargo.toml --bin openboard-gtk
fi
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
name=OpenBoard-linux-x86_64
out="dist"
mkdir -p "$out" "$stage/$name/bin"
install -m 755 gtk/target/release/openboard-gtk "$stage/$name/bin/openboard-gtk"
install -m 755 core/target/release/openboard "$stage/$name/bin/openboard"
install -m 644 packaging/linux/openboard.desktop "$stage/$name/openboard.desktop"
install -m 644 packaging/linux/openboard.png "$stage/$name/openboard.png"
cat > "$stage/$name/README.txt" <<'TXT'
OpenBoard for Linux

Install the system libraries first:
  Debian/Ubuntu: sudo apt install libgtk-4-1 libadwaita-1-0 git
  Fedora:        sudo dnf install gtk4 libadwaita git
  Arch:          sudo pacman -S gtk4 libadwaita git

Run bin/openboard-gtk, or install the desktop file and icon:
  install -Dm644 openboard.desktop ~/.local/share/applications/openboard.desktop
  install -Dm644 openboard.png ~/.local/share/icons/hicolor/256x256/apps/openboard.png
The openboard command is the CLI and MCP server. It shares the same git repository.
TXT
tar -C "$stage" -czf "$out/$name.tar.gz" "$name"
cp "$out/$name.tar.gz" "$out/OpenBoard-linux.tar.gz"
ls -lh "$out/$name.tar.gz" "$out/OpenBoard-linux.tar.gz"
