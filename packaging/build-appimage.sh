#!/bin/bash
# Build an AppImage with the current static type2 runtime (no libfuse2 needed
# on the host; only the fusermount3 helper every desktop ships):
#   packaging/build-appimage.sh [output-dir]
set -euo pipefail
umask 022
cd "$(dirname "$0")/.."
OUT="${1:-dist}"
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"
TOOLS="packaging/.tools"
mkdir -p "$TOOLS" "$OUT"

fetch() { # url file
    [ -f "$TOOLS/$2" ] || curl -fL --retry 3 -o "$TOOLS/$2" "$1"
}
fetch "https://github.com/linuxdeploy/linuxdeploy/releases/download/continuous/linuxdeploy-x86_64.AppImage" linuxdeploy-x86_64.AppImage
fetch "https://github.com/linuxdeploy/linuxdeploy-plugin-gtk/raw/master/linuxdeploy-plugin-gtk.sh" linuxdeploy-plugin-gtk.sh
fetch "https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-x86_64.AppImage" appimagetool-x86_64.AppImage
# Static runtime: statically linked FUSE, works with FUSE 3 hosts and does
# not require libfuse.so.2 (the old AppImageKit runtime did).
fetch "https://github.com/AppImage/type2-runtime/releases/download/continuous/runtime-x86_64" runtime-x86_64
chmod +x "$TOOLS"/linuxdeploy-x86_64.AppImage "$TOOLS"/appimagetool-x86_64.AppImage "$TOOLS"/linuxdeploy-plugin-gtk.sh

cargo build --release
APPDIR="$(mktemp -d)/Gaveta.AppDir"
mkdir -p "$APPDIR/usr/bin" "$APPDIR/usr/share/applications" \
         "$APPDIR/usr/share/icons/hicolor/scalable/apps" \
         "$APPDIR/usr/share/dbus-1/services"
install -m755 target/release/Gaveta "$APPDIR/usr/bin/gaveta"
install -m644 Gaveta.desktop "$APPDIR/usr/share/applications/dev.VictorVoltzz.Gaveta.desktop"
mkdir -p "$APPDIR/usr/share/metainfo"
install -m644 packaging/dev.VictorVoltzz.Gaveta.metainfo.xml "$APPDIR/usr/share/metainfo/dev.VictorVoltzz.Gaveta.metainfo.xml"
install -m644 packaging/dev.VictorVoltzz.Gaveta.svg \
    "$APPDIR/usr/share/icons/hicolor/scalable/apps/dev.VictorVoltzz.Gaveta.svg"
cat > "$APPDIR/usr/share/dbus-1/services/org.freedesktop.FileManager1.service" <<'EOF'
[D-BUS Service]
Name=org.freedesktop.FileManager1
Exec=gaveta --fm-dbus
EOF

# Bundle 7-Zip so compress/extract works without a system package.
if [ ! -f "$TOOLS/7zz" ]; then
    curl -fL --retry 3 -o "$TOOLS/7z.tar.xz" "https://www.7-zip.org/a/7z2501-linux-x64.tar.xz"
    tar -xJf "$TOOLS/7z.tar.xz" -C "$TOOLS" 7zz
fi
install -m755 "$TOOLS/7zz" "$APPDIR/usr/bin/7zz"

export PATH="$PWD/$TOOLS:$PATH"
export APPIMAGE_EXTRACT_AND_RUN=1
"$TOOLS/linuxdeploy-x86_64.AppImage" --appdir "$APPDIR" \
    --executable "$APPDIR/usr/bin/gaveta" \
    --desktop-file "$APPDIR/usr/share/applications/dev.VictorVoltzz.Gaveta.desktop" \
    --icon-file "$APPDIR/usr/share/icons/hicolor/scalable/apps/dev.VictorVoltzz.Gaveta.svg" \
    --plugin gtk

find "$APPDIR" -type d -exec chmod 755 {} +
chmod -R a+rX "$APPDIR"
APPIMAGE="$OUT/Gaveta-${VERSION}-x86_64.AppImage"
ARCH=x86_64 "$TOOLS/appimagetool-x86_64.AppImage" --runtime-file "$TOOLS/runtime-x86_64" \
    "$APPDIR" "$APPIMAGE"
chmod +x "$APPIMAGE"
echo "$APPIMAGE"
