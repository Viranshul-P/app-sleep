"""Try the real app-sleep.exe on a throwaway copy of an app.

  cargo build
  python checks/app.py vscode 30     sleep for 30 seconds, then wake
  python checks/app.py chrome 30
  python checks/app.py edge 30
  python checks/app.py vscode test   the menu's "Test an app for 1 minute"

Runs where nobody sees it, and app-sleep is told to touch only the copy. There is no screen there, so this cannot check
the rule that an app you can see stays awake.
"""
import contextlib
import ctypes as C
import ctypes.wintypes as W
import os
import shutil
import sys
import tempfile
import time

import psutil
import websocket

import wake
from processes import role
from hidden import App, u, windows
from page import Page, targets, until

BUILD = os.environ.get("CARGO_TARGET_DIR") or os.path.join(os.path.dirname(__file__), "..", "target")
SLEEPER = os.environ.get("APP_SLEEP") or os.path.join(BUILD, "debug", "app-sleep.exe")
BROWSERS = {"chrome": r"C:\Program Files\Google\Chrome\Application\chrome.exe",
            "edge": r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe"}
MINIMIZE, RESTORE = 6, 9
u.ShowWindowAsync.argtypes = [W.HWND, C.c_int]


@contextlib.contextmanager
def browser(exe):
    """A fresh browser with a real site and a page we can type in."""
    port, profile = wake.PORT, tempfile.mkdtemp(prefix="appsleep_")
    note = os.path.join(profile, "note.html")
    with open(note, "w") as f:
        f.write("<title>note</title><textarea autofocus></textarea><script>let n = 0; setInterval(() => n++, 100)</script>")
    try:
        with App([exe, "--mute-audio", f"--remote-debugging-port={port}", "--user-data-dir=" + profile, "--no-first-run",
                  "--no-default-browser-check", "https://github.com/microsoft/vscode", "file:///" + note]) as app:
            page = Page(until(lambda: [t for t in targets(port) if t["title"] == "note"][0], 60))
            time.sleep(8)
            yield app, page, None
    finally:
        time.sleep(1)
        shutil.rmtree(profile, ignore_errors=True)


def kind(window):
    name = C.create_unicode_buffer(64)
    u.GetClassNameW(W.HWND(window), name, 64)
    return name.value


def frozen(app):
    states = {}
    for p in app.pids():
        with contextlib.suppress(psutil.Error):
            states[p] = psutil.Process(p).status() == psutil.STATUS_STOPPED
    return states


def reason(first):
    """What app-sleep says about the copy."""
    out = os.path.join(tempfile.gettempdir(), f"appsleep_status_{first}.txt")
    asked = App(["cmd", "/c", os.path.abspath(SLEEPER), "--status", "--only", str(first), ">", out, "2>&1"])
    try:
        # Status samples activity over several polling intervals.
        until(lambda: not asked.pids(), 45)
    finally:
        asked.close()
    with open(out) as f:
        text = f.read().strip()
    os.remove(out)
    return text


def step(what, value):
    print(f"{'ok  ' if value else 'FAIL'} {what}", flush=True)
    if not value:
        sys.exit(1)


def works(name, page, file, i, before_text):
    """Unsaved text is still there, and the app does its job again."""
    if name == "vscode":
        step("unsaved text is still there", page.js(wake.TEXT) == before_text)
        good = f"const n: number = {i};"
        wake.replace_all(page, good)
        until(lambda: page.js(wake.TEXT) == good and not page.js(wake.ERRORS), 60)
        page.key("s", "KeyS", 83, ctrl=True)
        until(lambda: open(file).read().strip() == good, 30)
        step("typing, error checking and saving work", True)
    else:
        step("typed text is still there", page.js("document.querySelector('textarea').value") == before_text)
        page.call("Page.bringToFront")  # browsers slow down the timers of a tab that is not in front
        n = page.js("n")
        step("the page runs again", until(lambda: page.js("n") > n, 10))
        t = Page(until(lambda: [t for t in targets(wake.PORT) if "github" in t["url"]][0], 10))
        t.call("Page.navigate", url="https://example.com")
        step("another site loads", until(lambda: "Example" in (t.js("document.title") or ""), 30))


def minute(app, first, main_window):
    exe, out = psutil.Process(first).name(), os.path.join(tempfile.gettempdir(), f"appsleep_test_{first}.txt")
    u.ShowWindowAsync(main_window, MINIMIZE)
    time.sleep(1)
    sleeper = App(["cmd", "/c", os.path.abspath(SLEEPER), "--test", exe, "--only", str(first), ">", out, "2>&1"])
    try:
        until(lambda: any(frozen(app).values()), 20)
        start = time.time()
        step("asleep", True)
        until(lambda: not any(frozen(app).values()), 90)
        step(f"woke by itself after {time.time() - start:.0f} s", 50 < time.time() - start < 75)
    finally:
        sleeper.close()
        with open(out) as f:
            print("     it said:", f.read().strip())
        os.remove(out)


def main(name, seconds):
    with (wake.vscode() if name == "vscode" else browser(BROWSERS[name])) as (app, page, file):
        first = next(p for p in app.pids() if psutil.Process(p).ppid() not in app.pids())
        main_window = [h for h, p in windows().items() if p == first and kind(h) == "Chrome_WidgetWin_1"][0]
        text = 'const n: number = "not saved";'
        if name == "vscode":
            wake.replace_all(page, text)
        else:
            page.js("document.querySelector('textarea').focus()")
            page.type(text)
        if seconds == "test":
            return minute(app, first, main_window)
        sleeper = App([SLEEPER, "--always", "--unused", "60", "--only", str(first)])
        try:
            u.ShowWindowAsync(main_window, MINIMIZE)
            time.sleep(1)
            # Edge starts other programs for a moment now and then, and rightly stays awake for that long.
            until(lambda: "can sleep" in reason(first), 60)
            step("minimized it says that it can sleep", True)
            ram = wake.ram_mb(app.pids())
            start = time.time()
            until(lambda: any(frozen(app).values()), 150)
            time.sleep(1)
            state = frozen(app)
            step(f"it fell asleep after {time.time() - start:.0f} s: {sum(state.values())} of {len(state)} processes, "
                 f"{ram:.0f} -> {wake.ram_mb(app.pids()):.0f} MB in RAM", True)
            step("the process with the window stayed awake", not state[first])
            print("     awake:", ", ".join(role(p) for p, asleep in state.items() if not asleep))
            time.sleep(seconds)
            step(f"still asleep after {seconds:.0f} s", any(frozen(app).values()))
            start = time.time()
            u.ShowWindowAsync(main_window, RESTORE)
            until(lambda: not any(frozen(app).values()), 20, step=0.02)
            step(f"opening the window woke it in {time.time() - start:.2f} s", True)
            try:
                works(name, page, file, 1, text)
            except (TimeoutError, websocket.WebSocketException):
                step(f"it works after waking, {sum(frozen(app).values())} processes were asleep again", False)
            u.ShowWindowAsync(main_window, MINIMIZE)
            until(lambda: any(frozen(app).values()), 150)
            sleeper.close()
            time.sleep(1)
            step("killing app-sleep wakes everything", not any(frozen(app).values()))
        finally:
            sleeper.close()


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2] if sys.argv[2] == "test" else float(sys.argv[2]))
