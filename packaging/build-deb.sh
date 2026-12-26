#!/bin/bash
# Build a .deb package: packaging/build-deb.sh [output-dir]
set -euo pipefail
umask 022
cd "$(dirname "$0")/.."
OUT="${1:-dist}"
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"
ARCH="$(dpkg --print-architecture)"

cargo build --release
ROOT="$(mktemp -d)"
trap 'rm -rf "$ROOT"' EXIT

install -Dm755 target/release/Gaveta "$ROOT/usr/bin/gaveta"
install -Dm644 Gaveta.desktop "$ROOT/usr/share/applications/dev.VictorVoltzz.Gaveta.desktop"
install -Dm644 packaging/dev.VictorVoltzz.Gaveta.svg \
    "$ROOT/usr/share/icons/hicolor/scalable/apps/dev.VictorVoltzz.Gaveta.svg"
mkdir -p "$ROOT/usr/share/dbus-1/services"
printf '[D-BUS Service]\nName=org.freedesktop.FileManager1\nExec=/usr/bin/gaveta --fm-dbus\n' \
    > "$ROOT/usr/share/dbus-1/services/org.freedesktop.FileManager1.service"
chmod 644 "$ROOT/usr/share/dbus-1/services/org.freedesktop.FileManager1.service"
install -Dm644 packaging/dev.VictorVoltzz.Gaveta.metainfo.xml "$ROOT/usr/share/metainfo/dev.VictorVoltzz.Gaveta.metainfo.xml"
install -Dm644 README.md "$ROOT/usr/share/doc/gaveta/README.md"
[ -f LICENSE ] && install -Dm644 LICENSE "$ROOT/usr/share/doc/gaveta/copyright"

mkdir -p "$ROOT/DEBIAN"
cat > "$ROOT/DEBIAN/control" <<EOF
Package: gaveta
Version: $VERSION
Section: utils
Priority: optional
Architecture: $ARCH
Depends: libgtk-4-1 (>= 4.12), libc6
Recommends: p7zip-full | 7zip, gvfs, curl
Maintainer: VictorVoltzz
Homepage: https://github.com/VictorVoltzz/Gaveta
Description: GTK4 file manager written in Rust, without libadwaita
 Gaveta follows your GTK theme and feels at home on Cinnamon, Xfce and
 KDE. Tabs and split view, grid/list/compact modes, type-to-filter and
 advanced search, undo/redo, bulk rename, fast local copy with honest
 sync progress for removable and network destinations, browser
 drag-and-drop download, Nemo-compatible bookmarks and actions, and
 its own plugin system.
EOF
cat > "$ROOT/DEBIAN/postinst" <<'EOF'
#!/bin/sh
set -e
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database -q /usr/share/applications || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -q -t -f /usr/share/icons/hicolor || true
fi
EOF
chmod 755 "$ROOT/DEBIAN/postinst"

find "$ROOT" -type d -exec chmod 755 {} +
mkdir -p "$OUT"
DEB="$OUT/gaveta_${VERSION}_${ARCH}.deb"
dpkg-deb --root-owner-group --build "$ROOT" "$DEB"
echo "$DEB"
