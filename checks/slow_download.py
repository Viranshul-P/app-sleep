"""Check Chrome during a local 10 KiB/s download and with three quiet tabs.

Windows 11: cargo build; python checks/slow_download.py
Uses private Chrome profiles and a private desktop, like checks/app.py.
"""
import contextlib
import ctypes as C
import ctypes.wintypes as W
import json
import os
from pathlib import Path
import shutil
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

import psutil

from hidden import App, u, windows

ROOT = Path(__file__).resolve().parents[1]
BUILD = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target"))
SLEEPER = Path(os.environ.get("APP_SLEEP", BUILD / "debug" / "app-sleep.exe"))
CHROME = Path(os.environ.get("CHROME_EXE", r"C:\Program Files\Google\Chrome\Application\chrome.exe"))
u.ShowWindowAsync.argtypes = [W.HWND, C.c_int]
u.GetClassNameW.argtypes = [W.HWND, W.LPWSTR, C.c_int]


class Server(ThreadingHTTPServer):
    daemon_threads = True

    def __init__(self):
        super().__init__(("127.0.0.1", 0), Handler)
        self.started = threading.Event()
        self.finished = threading.Event()
        self.stop = threading.Event()


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_GET(self):
        if self.path == "/download":
            self.send_response(200)
            self.send_header("Content-Type", "application/octet-stream")
            self.send_header("Content-Disposition", 'attachment; filename="test.bin"')
            self.send_header("Content-Length", str(10240 * 240))
            self.end_headers()
            self.server.started.set()
            try:
                for _ in range(240):
                    if self.server.stop.is_set():
                        break
                    self.wfile.write(b"x" * 10240)
                    self.wfile.flush()
                    time.sleep(1)
            except (BrokenPipeError, ConnectionResetError, ConnectionAbortedError):
                pass
            finally:
                self.server.finished.set()
        else:
            body = b"<!doctype html><title>Quiet tab</title><p>Static test page</p>"
            self.send_response(200)
            self.send_header("Content-Type", "text/html")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)


def root_process(app):
    pids = set(app.pids())
    for pid in pids:
        with contextlib.suppress(psutil.Error):
            p = psutil.Process(pid)
            if p.name().lower() == "chrome.exe" and p.ppid() not in pids:
                return pid
    return None


def until(fn, seconds):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        if value := fn():
            return value
        time.sleep(0.25)
    raise TimeoutError("Timed out waiting for Chrome")


def minimize(pid):
    for hwnd, owner in windows().items():
        if owner == pid:
            name = C.create_unicode_buffer(64)
            u.GetClassNameW(hwnd, name, len(name))
            if name.value == "Chrome_WidgetWin_1":
                u.ShowWindowAsync(hwnd, 6)


def suspended(app):
    found = []
    for pid in app.pids():
        with contextlib.suppress(psutil.Error):
            if psutil.Process(pid).status() == psutil.STATUS_STOPPED:
                found.append(pid)
    return found


def check(download):
    server = Server()
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    profile = Path(tempfile.mkdtemp(prefix="appsleep_check_"))
    try:
        default = profile / "Default"
        default.mkdir()
        (default / "Preferences").write_text(json.dumps({"download": {"default_directory": str(profile)}}))
        base = f"http://127.0.0.1:{server.server_port}"
        urls = [base + "/download"] if download else [base + f"/quiet/{i}" for i in range(3)]
        with App([str(CHROME), f"--user-data-dir={profile}", "--no-first-run", "--no-default-browser-check", *urls]) as app:
            pid = until(lambda: root_process(app), 30)
            if download:
                until(server.started.is_set, 30)
            time.sleep(10)
            minimize(pid)
            with App([str(SLEEPER), "--always", "--unused", "0", "--only", str(pid)]) as sleeper:
                deadline = time.monotonic() + 120
                while time.monotonic() < deadline:
                    frozen = suspended(app)
                    if download and (frozen or server.finished.is_set()):
                        raise AssertionError(f"Download stopped or Chrome was suspended: {frozen}")
                    if not download and frozen:
                        return {"case": "idle", "slept": True, "processes": len(frozen)}
                    time.sleep(1)
                if not download:
                    raise AssertionError("Quiet Chrome did not sleep within 120 seconds")
                return {"case": "download", "stayed_awake": True, "payload_KiB_per_second": 10}
    finally:
        server.stop.set()
        server.shutdown()
        server.server_close()
        thread.join()
        time.sleep(1)
        shutil.rmtree(profile, ignore_errors=True)


if __name__ == "__main__":
    if not CHROME.is_file() or not SLEEPER.is_file():
        raise SystemExit(f"Check CHROME_EXE and build the program first: {CHROME}, {SLEEPER}")
    for download in (True, False):
        print(json.dumps(check(download)), flush=True)
