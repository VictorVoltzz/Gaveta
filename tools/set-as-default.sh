#!/bin/bash
# Makes Gaveta the user's default file manager (no root needed).
# Requirement: the "Gaveta" executable must be on the PATH (e.g. ~/.local/bin/Gaveta).
set -e
D="$(cd "$(dirname "$0")/.." && pwd)"
mkdir -p ~/.local/share/applications ~/.local/share/dbus-1/services
cp "$D/Gaveta.desktop" ~/.local/share/applications/dev.VictorVoltzz.Gaveta.desktop
rm -f ~/.local/share/applications/Gaveta.desktop ~/.local/share/applications/dev.example.Gaveta.desktop
cp "$D/tools/org.freedesktop.FileManager1.service" ~/.local/share/dbus-1/services/
update-desktop-database ~/.local/share/applications 2>/dev/null || true
xdg-mime default dev.VictorVoltzz.Gaveta.desktop inode/directory
echo "Done. Restart the session (or the user dbus) for the FileManager1 service to take effect."
