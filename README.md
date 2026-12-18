# Gaveta

A GTK4 file manager written in Rust, without libadwaita, so it follows your
GTK theme. Think of it as a cross between Nemo and Dolphin: it looks at home
on Cinnamon, Xfce and KDE, as long as your GTK theme ships a proper GTK4
version.

Gaveta is built to stay fast in large folders and to respect the theme you
already use, instead of imposing its own look.

![Gaveta with a neon GTK theme](docs/screenshots/theme-1.png)

The same window under seven different GTK themes — Gaveta follows yours:

| | | |
|---|---|---|
| ![Theme 2](docs/screenshots/theme-2.png) | ![Theme 3](docs/screenshots/theme-3.png) | ![Theme 4](docs/screenshots/theme-4.png) |
| ![Theme 5](docs/screenshots/theme-5.png) | ![Theme 6](docs/screenshots/theme-6.png) | ![Theme 7](docs/screenshots/theme-7.png) |

## Features

- Tabs and split view (two panels per tab), grid, list and compact modes
- Type-to-filter in the active panel, plus advanced search by name and content
- Undo/redo for file operations (move, copy, rename, trash, create, links)
- Bulk rename, duplicate, copy/move to, create link, paste as link
- Fast local copy/move (`copy_file_range`/reflink); honest sync progress
  for removable and network destinations, conflict dialog, trash support
- Drag an image or link from the browser into a folder and Gaveta
  downloads it there
- Sidebar with places, devices, bookmarks/favorites (Nemo/Cinnamon compatible,
  with optional sync), a network place (SMB, MTP, cameras, Bluetooth, online
  accounts, connect to server) and a trash place
- Breadcrumb path bar with context menu and drag-and-drop onto ancestors
- Freedesktop thumbnail cache and external thumbnailers, folder thumbnail
  mosaic, per-folder color (hue/brightness) and emblems
- Customizable rounded corners with SVG presets, effects and blend modes
- `.nemo_action` actions in the context menu, plus Gaveta's own plugin system
  (see `docs/PLUGINS.md`, with examples in `plugins-example/`)
- Compress/extract (7-Zip by default, other archivers configurable)
- "Open terminal here" / "Run in terminal" use the session's default terminal
- Remappable shortcuts, per-folder view memory, pinning, sorting and grouping
- 15 interface languages (TOML catalogs in `languages/`, embedded in the
  binary and copied to `~/.local/share/gaveta/languages/` for editing)
- D-Bus `org.freedesktop.FileManager1` service, so it can be the default
  file manager

## Install

Download the `.deb` or the AppImage from the
[releases page](https://github.com/VictorVoltzz/Gaveta/releases).

- Debian/Ubuntu and derivatives: `sudo apt install ./gaveta_*.deb`
  (needs GTK ≥ 4.12; 7-Zip, GVfs and curl are recommended for
  compress/extract, network places and browser drag-and-drop).
- AppImage: `chmod +x Gaveta-*.AppImage && ./Gaveta-*.AppImage`. It uses
  the current static AppImage runtime, so it does not need the old
  `libfuse2` package.

Packaging scripts live in `packaging/` (`build-deb.sh`,
`build-appimage.sh`).

## Building

Requirements:

- Rust ≥ 1.85 (tested with 1.91)
- GTK ≥ 4.12 development files

On Debian/Ubuntu:

```sh
sudo apt install build-essential pkg-config libgtk-4-dev
cargo build --release
./target/release/Gaveta ~/Pictures
```

The optional argument is the folder to open at startup.

## License

GPL-3.0. See [LICENSE](LICENSE).
