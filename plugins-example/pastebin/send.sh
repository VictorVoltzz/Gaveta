#!/bin/sh
# Uploads the file ($1) to a pastebin compatible with `curl --data-binary` (paste.rs by default).
# Settings arrive as environment variables: GAVETA_SETTING_SERVER and GAVETA_SETTING_MAX_KB.
# Whatever comes out on stdout as "clipboard: ..." / "notify: ..." is executed by Gaveta.
file="$1"
server="${GAVETA_SETTING_SERVER:-https://paste.rs}"
max_kb="${GAVETA_SETTING_MAX_KB:-512}"

size_kb=$(( ($(wc -c < "$file") + 1023) / 1024 ))
if [ "$size_kb" -gt "$max_kb" ]; then
  echo "notify: $(basename "$file"): ${size_kb} KB (limit: ${max_kb} KB)"
  exit 0
fi
url=$(curl -fsS --max-time 30 --data-binary @"$file" "$server") || { echo "error sending to $server" >&2; exit 1; }
url=$(printf '%s' "$url" | tr -d '\r\n')
echo "clipboard: $url"
echo "notify: $url"
