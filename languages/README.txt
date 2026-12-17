Gaveta — languages
==================

Each language is a plain-text .toml file. Open it in an editor, translate the
quoted values and save.

The file name is the language code: pt-BR.toml, en.toml, de.toml, sv.toml…
The language_name key is the name shown in the list, written in that language.

Placeholders in braces must stay as they are: {name} {n} {path} {error} {size}.
Line breaks are written as \n.

Plurals:
  "key.one"  — when the number is 1 (in French, also 0)
  "key.few"  — Russian, Ukrainian and Polish: 2, 3, 4 (except 12–14)
  "key.many" — all other cases
If .few is missing, Gaveta uses .many.

An empty language in Preferences means the system language.
Missing lines fall back to English (en.toml), then to the copy built into the program.

Delete a file that shipped with Gaveta to restore the original translation on the next start.
Files you create (a new language) are never deleted or overwritten.

Bulk rename tokens work in every language:
  [nome] and [name]  original name without extension
  [ext]              extension
  [data] and [date]  modification date (YYYY-MM-DD)
  #                  number (### becomes 001)
