#!/usr/bin/env python3
"""Gaveta Google Drive (rclone) plugin — layer 2 example (one JSON object per line on stdin/stdout).

Gaveta -> plugin: init, settings, action, shutdown     Plugin -> Gaveta: ready, sidebar.set, notify, log
Rules: never write anything but JSON to stdout (use stderr for debugging); exit on EOF.
"""
import json, os, shlex, shutil, subprocess, sys, threading, time

DIR = os.path.dirname(os.path.abspath(__file__))
lock = threading.Lock()
S = {}            # current settings
T = {}            # translated strings
proc = None       # the rclone process
stopping = False


def send(**msg):
    with lock:
        sys.stdout.write(json.dumps(msg, ensure_ascii=False) + "\n")
        sys.stdout.flush()


def load_texts(lang):
    try:
        import tomllib
    except ImportError:          # Python < 3.11: falls back to the English strings below
        tomllib = None
    names = [lang, lang.split("-")[0], "en"]
    for n in reversed(names):
        p = os.path.join(DIR, "languages", n + ".toml")
        if tomllib and os.path.exists(p):
            with open(p, "rb") as f:
                T.update(tomllib.load(f))


def t(key, **kw):
    s = T.get(key, key)
    for k, v in kw.items():
        s = s.replace("{" + k + "}", str(v))
    return s


def mount_point():
    return os.path.expanduser(S.get("mount_point") or "~/GoogleDrive")


def publish(on):
    items = [{"label": t("label"), "path": mount_point(), "icon": "folder-remote"}] if on else []
    send(type="sidebar.set", section="network", items=items)


def do_mount():
    global proc, stopping
    if proc and proc.poll() is None:
        return
    if not shutil.which("rclone"):
        send(type="notify", text=t("rclone_missing"))
        return
    mp = mount_point()
    os.makedirs(mp, exist_ok=True)
    if os.path.ismount(mp):                       # already mounted (some other way): just register it
        publish(True)
        return
    stopping = False
    args = ["rclone", "mount", (S.get("remote") or "gdrive") + ":", mp,
            "--vfs-cache-mode", S.get("cache_mode") or "writes"] + shlex.split(S.get("extra_args") or "")
    proc = subprocess.Popen(args, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True)
    me = proc
    threading.Thread(target=watch, args=(me, mp), daemon=True).start()


def watch(me, mp):
    # wait for the mount to appear (up to 30 s) or for rclone to die
    for _ in range(60):
        if me.poll() is not None or os.path.ismount(mp):
            break
        time.sleep(0.5)
    ok = me.poll() is None and os.path.ismount(mp)
    if ok:
        publish(True)
        send(type="notify", text=t("mounted", path=mp))
    elif me.poll() is None:                     # did not mount in time: give up
        me.terminate()
    me.wait()
    err = (me.stderr.read() or "").strip().splitlines()[-1:] if me.stderr else []
    publish(False)
    if not stopping:
        text = t("dropped", error=err[0] if err else "") if ok else t("mount_failed", error=err[0] if err else "?")
        send(type="notify", text=text)


def do_unmount():
    global proc, stopping
    stopping = True
    mp = mount_point()
    for tool in ("fusermount3", "fusermount"):
        if shutil.which(tool):
            subprocess.run([tool, "-u", mp], stderr=subprocess.DEVNULL)
            break
    if proc and proc.poll() is None:
        proc.terminate()
        try:
            proc.wait(5)
        except subprocess.TimeoutExpired:
            proc.kill()
    publish(False)
    send(type="notify", text=t("unmounted"))


def main():
    for line in sys.stdin:                     # EOF = Gaveta closed: leave the loop and unmount
        try:
            m = json.loads(line)
        except ValueError:
            continue
        kind = m.get("type")
        if kind == "init":
            S.update(m.get("settings", {}))
            load_texts(m.get("lang", "en"))
            send(type="ready")                  # answer fast: Gaveta disables plugins that never send ready
            if S.get("auto_mount"):
                threading.Thread(target=do_mount, daemon=True).start()
        elif kind == "settings":
            S.update(m.get("settings", {}))     # takes effect on the next mount
        elif kind == "action":
            if m.get("id") == "mount":
                threading.Thread(target=do_mount, daemon=True).start()
            elif m.get("id") == "unmount":
                threading.Thread(target=do_unmount, daemon=True).start()
        elif kind == "shutdown":
            break
    if proc and proc.poll() is None:
        do_unmount()


if __name__ == "__main__":
    main()
