# Gaveta plugins — API guide (api_version 1)

This guide is for people **and for AIs** that will generate plugins. Everything here is implemented; what is
under "Reserved" does **not** work yet — do not use it.

## 1. Concept

A plugin is a **folder** with a `plugin.toml` and, if needed, scripts in any language (shell, Python, ...).
No `.so` and no embedded Python: Gaveta only **runs external programs**, in their own processes.

```
~/.local/share/gaveta/plugins/<id>/
├── plugin.toml          # manifest (required)
├── send.sh              # scripts, icons, etc.
└── languages/           # optional: en.toml, pt-BR.toml ...
```

- The **Open plugins folder** button (Preferences ▸ Plugins) opens that folder.
- Install = copy the folder there. Enable = check it in Preferences ▸ Plugins and click **Apply**.
- Delete = the **Delete** button (removes the plugin folder).
- Plugins run with the **user's own privileges**. `permissions` only limits what *Gaveta* does at the plugin's
  request (clipboard, notification, open, sidebar, passing the selection); **it is not a sandbox**. Only enable
  plugins you trust.

Two layers:

| Layer | What it is | What for |
|---|---|---|
| 1 — declarative | manifest only (+ scripts called by command) | menu actions, folder icons/emblems, sidebar entries, thumbnailers |
| 2 — process | a program that keeps running and talks JSON (one message per line) over stdin/stdout | dynamic things: mounted accounts in the "Network" section, actions handled by the process |

## 2. The `plugin.toml` manifest

Top-level fields:

| Field | Required | Description |
|---|---|---|
| `id` | no | letters, digits, `_`, `-`, `.`. Default: folder name without the `@Author`. Unique. |
| `name` | recommended | name in the list (or `"@key"`, see §7) |
| `description` | recommended | description in the list |
| `author` | recommended | **Origin** column. If empty, uses what comes after `@` in the folder name (`Plugin@Author`) |
| `version` | no | free text |
| `api_version` | yes | `1`. Higher than supported = plugin refused |
| `permissions` | as needed | list; see §3 |

Extension points (all optional): `[[menu]]`, `[[folder_rule]]`, `[[sidebar]]`, `[[thumbnailer]]`, `[process]`,
`[[setting]]`.

### 2.1 `[[menu]]` — menu actions (layer 1 or 2)

```toml
[[menu]]
id        = "send"                   # unique within the plugin
label     = "Send to Pastebin"       # or "@key"
icon      = "send-to"                # theme name or path (relative to the plugin folder)
command   = "./send.sh %F"           # layer 1: runs with `sh -c`, in the plugin folder
# handler = "process"                # layer 2: hands the action to the process (use instead of `command`)
where     = ["context", "menubar"]   # context | background | menubar   (default: ["context"])
selection = "single"                 # none | single | multiple | any    (default: any)
types     = ["text/*", ".log", "dir"]# optional; every selected item must match one of them
folder    = ["~/Projects/**"]        # optional; globs for the current folder
min_items = 1                        # optional
max_items = 5                        # optional
timeout   = 60                       # seconds (default 120); past that, the process is killed
```

- `where`: `context` = right-click menu on items; `background` = right-click on empty area (requires
  `selection = "none"`); `menubar` = the **Plugins** menu in the top menu bar (items that do not apply are dimmed).
- `types`: mime with wildcard (`text/*`, `image/png`), extension (`.txt` or `txt`), `dir` (folder) or `file` (file).
- `folder`: `*` matches within one level, `**` matches several levels, `?` one character; `~` works.
- Use **`command` or `handler = "process"`**, never both.

`command` placeholders (already shell-quoted — do **not** put quotes around them):

| | |
|---|---|
| `%F` | paths of the selected items |
| `%U` | URIs of the items |
| `%P` | folder of the first item |
| `%d` | folder open in Gaveta |
| `%f` / `%e` | name / name without extension of the first item |
| `%%` | a literal `%` |

Without the `read_selection` permission, `%F %U %P %f %e` expand to empty.

**Environment variables** (actions and processes): `GAVETA_API`, `GAVETA_PLUGIN_ID`, `GAVETA_PLUGIN_DIR`,
`GAVETA_DATA_DIR` (folder for the plugin to store data), `GAVETA_CONFIG_FILE`, `GAVETA_LANG` (e.g. `en`),
`GAVETA_FOLDER`, `GAVETA_SELECTION` (paths separated by line breaks; only with `read_selection`) and one
`GAVETA_SETTING_<KEY_IN_UPPERCASE>` per setting (§2.6). The working directory is the plugin folder, so
`./script.sh` works.

**Replies on stdout** (one per line; other lines are ignored):

```
clipboard: <text>      # copies to the clipboard              (permission: clipboard)
notify: <text>         # desktop notification                 (permission: notify)
open: <path>           # folder: navigates in Gaveta; file: opens in the default app (permission: open)
```

If the command exits with a code ≠ 0, the user gets a notification with the last line of stderr.

### 2.2 `[[folder_rule]]` — folder icon and emblems

```toml
[[folder_rule]]
match   = "name"               # name (exact name, case-insensitive) | glob | path
pattern = "Projects"           # a glob without "/" matches the name; with "/" it matches the full path
icon    = "icons/projects.svg" # optional: theme name, or a file (SVG/PNG) relative to the plugin
emblems = ["emblem-favorite"]  # optional: theme emblem names (up to 3 per folder)
```

Requires `icon` or `emblems`. A custom icon set by the user on the folder takes priority. Several rules can
match: the icon comes from the first one; emblems add up. An emblem that does not exist in the icon theme is
simply omitted.

### 2.3 `[[sidebar]]` — sidebar entries

```toml
[[sidebar]]
section = "network"         # "network" = the "Network" section (translated title); another id creates its own section
section_title = "My places"    # optional (sections other than "network")
label = "Server"
path  = "~/mnt/server"
icon  = "folder-remote"
```

Gaveta works with **real paths**: point to a folder (a mount point). Dynamic entries: §4.

### 2.4 `[[thumbnailer]]`

```toml
[[thumbnailer]]
mime    = ["application/x-mything", "image/x-foo"]
command = "./thumb.sh %i %o %s"    # %i file, %o output PNG, %s size (freedesktop standard)
```

A leading `./` becomes the plugin's absolute path. Requires `run_commands`. Takes priority over the system thumbnailers.

### 2.5 `[process]` — layer 2

```toml
[process]
command         = "python3 main.py"   # run with `sh -c`, in the plugin folder
startup_timeout = 10                  # seconds to send {"type":"ready"} (default 10, max 120)
```

Requires `run_commands`. Protocol in §4.

### 2.6 `[[setting]]` — generated settings window

The author **does not write GTK**: they declare the fields and Gaveta generates the window (gear button in the plugin list).

```toml
[[setting]]
key         = "server"            # letters, digits and _
type        = "text"              # switch | text | password | number | choice | folder | file
label       = "Server"            # or "@key"
description = "Help text"         # optional
default     = "https://paste.rs"  # optional
placeholder = "https://..."       # optional (text, folder, file)
# number:  min = 1  max = 100  step = 1     (integer step => integer value)
# choice:  choices = [ { value = "a", label = "Option A" }, "b" ]   (an item may be just a string)
```

Values live in `~/.config/gaveta/plugins/<id>.toml` (mode 0600; **passwords are stored as plain text**). The plugin receives them:
via `GAVETA_SETTING_*` variables (layers 1 and 2), via `init` and via `settings` messages (layer 2). In `folder`/`file`, `~` is
expanded.

## 3. Permissions

`network` (informational), `run_commands`, `read_selection`, `clipboard`, `notify`, `open`, `sidebar`.

| Permission | Required by |
|---|---|
| `run_commands` | any `command`, `[process]`, `[[thumbnailer]]` |
| `read_selection` | passing selected files (`%F`, `GAVETA_SELECTION`, the `paths` field) |
| `clipboard` / `notify` / `open` | the matching stdout lines and protocol messages |
| `sidebar` | `sidebar.set` (dynamic entries). A static `[[sidebar]]` does not need it |

An item that requires a missing permission is **ignored** and shows as a warning in the plugin name's tooltip.

## 4. Layer 2 protocol

Both ends exchange **one JSON object per line** (UTF-8, no line breaks inside the JSON).

Golden rules: **write only JSON to stdout** (debugging goes to stderr); **answer `ready` right away**; **exit on
`shutdown` or EOF on stdin**; never block reading stdin for long.

### Gaveta → plugin

```json
{"type":"init","api_version":1,"id":"google-drive","lang":"en","dir":"/…/plugins/google-drive","data_dir":"/…","config_file":"/…","settings":{"remote":"gdrive"}}
{"type":"settings","settings":{"remote":"gdrive"}}
{"type":"action","id":"mount","paths":["/home/x/a.txt"],"folder":"/home/x"}
{"type":"shutdown"}
```

- `init` is always the first message.
- `settings`: the user saved the settings window.
- `action`: the user picked a `[[menu]]` with `handler = "process"` (`paths` only comes with `read_selection`).
- `shutdown`: clean up and exit (Gaveta kills the process after ~3 s).

### Plugin → Gaveta

```json
{"type":"ready"}
{"type":"sidebar.set","section":"network","section_title":"","items":[{"label":"Google Drive","path":"/home/x/GoogleDrive","icon":"folder-remote"}]}
{"type":"notify","text":"Drive mounted"}
{"type":"clipboard","text":"https://…"}
{"type":"open","path":"/home/x/GoogleDrive"}
{"type":"log","text":"message for the terminal"}
```

- `sidebar.set` **replaces** all of the plugin's entries in that `section`; `items: []` removes them.
- Messages without permission are ignored; an unknown message only logs a warning to Gaveta's stderr.

### Failures and timeouts — the app never freezes

All plugin I/O runs on its own threads; the window never waits for a plugin. The plugin is **disabled**
(process killed, state unchecked, user notified) if: it does not send `ready` within `startup_timeout`, the
process exits on its own, or it fails to start. Layer 1 actions have a `timeout` and are killed (whole process
group) when they overrun. Set `GAVETA_PLUGIN_DEBUG=1` when opening Gaveta from a terminal to see every
command received from plugins on stderr.

## 5. Copyable examples

They are complete in `plugins-example/` (copy the folder to `~/.local/share/gaveta/plugins/`):

- `folder-icon/` — layer 1, manifest only: custom SVG icon, emblem by glob and by path.
- `pastebin/` — layer 1: a menu action that runs `send.sh` and replies with `clipboard:` + `notify:`; has settings.
- `google-drive/` — layer 2 (Python): mounts with `rclone`, registers the folder in the **Network** section and handles the
  Mount/Unmount actions. Requires `rclone` with a Drive remote (`rclone config`) and FUSE.

Smallest possible plugin (action on text files):

```toml
id = "count-lines"
name = "Count lines"
description = "Shows how many lines the file has."
author = "Me"
api_version = 1
permissions = ["run_commands", "read_selection", "notify"]

[[menu]]
id = "count"
label = "Count lines"
command = "./count.sh %F"
selection = "single"
types = ["text/*"]
```
```sh
#!/bin/sh
echo "notify: $(wc -l < "$1") lines"
```
(remember `chmod +x count.sh`)

Smallest layer 2 process (Python, standard library only):

```python
import sys, json
def send(**m): print(json.dumps(m), flush=True)
for line in sys.stdin:
    m = json.loads(line)
    if m["type"] == "init":
        send(type="ready")
        send(type="sidebar.set", section="network",
             items=[{"label": "My server", "path": "/mnt/server", "icon": "folder-remote"}])
    elif m["type"] == "shutdown":
        break
```

## 6. Common mistakes

1. **Forgetting `api_version = 1`** → warning; always include it.
2. **Menu item does not appear**: missing `run_commands`; wrong `where` (`background` requires `selection = "none"`);
   `types` does not match *every* selected item; `folder` does not match the folder.
3. **Script without execute permission** (`chmod +x`) → the action fails with "Permission denied".
4. **Quotes around `%F`**: it already comes quoted; `"%F"` breaks names with spaces.
5. **`command` and `handler` together**, or `handler = "process"` without `[process]`.
6. **Printing anything that is not JSON to the process's stdout** (use stderr).
7. **Not answering `ready`** → the plugin is disabled after `startup_timeout`. Do slow work after `ready`,
   in another thread.
8. **Not exiting on EOF/`shutdown`** → Gaveta has to kill the process; clean up mounts first.
9. **Expecting a sandbox**: `permissions` does not isolate the plugin from the system.
10. **Passing files without `read_selection`** → `%F` expands to empty.
11. **Emblem/icon missing from the theme** → it silently disappears; use one the theme has or an SVG from the plugin.
12. **`clipboard:`/`notify:`/`open:` without the permission** → ignored (see `GAVETA_PLUGIN_DEBUG`).
13. **Relative path in `icon`/`path`** only works for plugin icons; in `[[sidebar]] path` use an absolute path or `~`.
14. **Changing the manifest with Gaveta open**: reopen Preferences ▸ Plugins and click **Apply** (it rereads the folder).

## 7. Translatable strings

In `name`, `description`, `author`, `label`, `description` and `placeholder` of settings, `section_title` and `choices`
labels, a value of `"@key"` is looked up in the plugin's `languages/<language>.toml` (order: full language `pt-BR`, short
`pt`, then `en`). A flat file of key = "text":

```toml
# languages/en.toml
name = "Pastebin"
menu_send = "Send to Pastebin"
```
```toml
# plugin.toml
name  = "@name"
label = "@menu_send"
```
A key that does not exist shows as the key name itself. The plugin's notification strings are its own responsibility
(the process receives `lang` in `init`; scripts receive `GAVETA_LANG`).

## 8. Reserved (not implemented yet)

Menu items computed by the process from the selection, computed emblems, extra tabs in Properties and a
virtual provider (list/read without mounting). Integrations such as Google Drive use a **mount** (rclone/FUSE or GVfs) and
register the mount point in the "Network" section.

## 9. Template prompt for asking an AI for a plugin

Paste the contents of this file (or §2 to §6) and then:

```text
You will create a plugin for Gaveta (a file manager), following EXACTLY the documentation above (api_version 1).
Use only what is documented; do not invent fields, messages or permissions.

What I want the plugin to do:
<describe in plain language: e.g. "a right-click action on images that converts to WebP and notifies when done">

Requirements:
- Prefer layer 1 (manifest + script). Use layer 2 only if it is truly dynamic (mounted account, changing state).
- Declare in `permissions` only what is needed.
- If there are options (server, folder, password...), declare them in [[setting]] and read them via GAVETA_SETTING_<KEY>
  (or via the `settings` in init on layer 2).
- User-visible strings in languages/en.toml and languages/pt-BR.toml, referenced by "@key".
- Scripts in <shell | Python 3 with no external dependencies>, with a `#!` and ready for `chmod +x`.
- Handle errors: a short message on stderr and an exit code ≠ 0.

Deliver, in this order: (1) the file tree; (2) the full contents of each file in separate code blocks,
with the path in the title; (3) how to install and test (copy to ~/.local/share/gaveta/plugins/<id>/,
enable in Preferences ▸ Plugins and click Apply); (4) what you assumed where the description was ambiguous.
```
