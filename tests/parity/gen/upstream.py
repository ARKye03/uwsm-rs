"""Shared helpers for parity fixture generators (dev-only)."""

import argparse
import contextlib
import io
import json
import os
import shutil
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
PARITY = HERE.parent
FIXTURES = PARITY / "fixtures"

PARAMS = """\
PROJECT_NAME = "uwsm"
PROJECT_VERSION = "0.28.0"
BIN_NAME = "uwsm"
BIN_PATH = "/usr/bin/uwsm"
SH_BIN = "sh"
WAITPID_BIN = "waitpid"
WHIPTAIL_BIN = "whiptail"
PKG_LIBEXEC_DIR = "/usr/libexec/uwsm"
"""


def cli():
    ap = argparse.ArgumentParser()
    ap.add_argument("--upstream", required=True, type=Path)
    return ap.parse_args()


def clean_env(env):
    for key in [k for k in os.environ if k.startswith("UWSM_") or k in ("DEBUG", "XDG_RUNTIME_DIR")]:
        del os.environ[key]
    os.environ.update(env)


ENTRY_KEYS = ["LANGUAGE", "LC_ALL", "LC_MESSAGES", "LANG", "PATH", "HOME", "XDG_CURRENT_DESKTOP", "XDG_DATA_HOME",
              "XDG_DATA_DIRS", "XDG_CONFIG_HOME", "XDG_CONFIG_DIRS", "XDG_CACHE_HOME"]
DESKTOP_ENTRY_VARS = ["DESKTOP_ENTRY_ID", "DESKTOP_ENTRY_PATH", "DESKTOP_ENTRY_NAME", "DESKTOP_ENTRY_NAME_L",
                      "DESKTOP_ENTRY_COMMENT", "DESKTOP_ENTRY_COMMENT_L", "DESKTOP_ENTRY_GENERICNAME",
                      "DESKTOP_ENTRY_GENERICNAME_L", "DESKTOP_ENTRY_ICON", "DESKTOP_ENTRY_ACTION",
                      "DESKTOP_ENTRY_ACTION_NAME", "DESKTOP_ENTRY_ACTION_NAME_L", "DESKTOP_ENTRY_ACTION_ICON"]
SESSION_SPECIFIC = ["XDG_SEAT", "XDG_SEAT_PATH", "XDG_SESSION_ID", "XDG_SESSION_PATH", "XDG_VTNR"]


def set_env(env):
    """clean_env plus locale/XDG/PATH keys, then reload pyxdg's import-time state."""
    import importlib

    import xdg.BaseDirectory
    import xdg.Locale

    for key in ENTRY_KEYS + DESKTOP_ENTRY_VARS + SESSION_SPECIFIC:
        os.environ.pop(key, None)
    clean_env(env)
    importlib.reload(xdg.BaseDirectory)
    xdg.Locale.update()


def build_tree(root, tree):
    """Materialize a tree spec: dirs, files (content/bytes, mode, mtime) and symlinks ($ROOT in targets)."""
    root = Path(root)
    modes = []
    for e in tree:
        p = root / e["path"]
        p.parent.mkdir(parents=True, exist_ok=True)
        if e["kind"] == "dir":
            p.mkdir(exist_ok=True)
        elif e["kind"] == "symlink":
            p.symlink_to(e["target"].replace("$ROOT", str(root)))
        else:
            p.write_bytes(bytes(e["bytes"]) if "bytes" in e else e.get("content", "").replace("$ROOT", str(root)).encode())
            mtime = e.get("mtime", 1700000000.0)
            os.utime(p, (mtime, mtime))
            modes.append((p, e.get("mode", 0o644)))
    for p, mode in modes:
        p.chmod(mode)


@contextlib.contextmanager
def upstream_main(upstream):
    with tempfile.TemporaryDirectory() as tmp:
        pkg = Path(tmp) / "uwsm"
        pkg.mkdir()
        for src in (Path(upstream) / "uwsm").glob("*.py"):
            shutil.copy(src, pkg)
        (pkg / "params.py").write_text(PARAMS)
        clean_env({})
        sys.path.insert(0, tmp)
        try:
            import uwsm.main as m

            yield m
        finally:
            sys.path.remove(tmp)


def write_fixture(name, data):
    path = FIXTURES / f"{name}.json"
    path.parent.mkdir(exist_ok=True)
    path.write_text(json.dumps(data, indent=1, sort_keys=True, ensure_ascii=True) + "\n")
    print(f"wrote {len(data)} cases to {path}")
    return path


class _TtyIO(io.StringIO):
    def __init__(self, tty):
        super().__init__()
        self._tty = tty

    def isatty(self):
        return self._tty


@contextlib.contextmanager
def capture(tty):
    out, err = _TtyIO(tty), _TtyIO(tty)
    old = sys.stdout, sys.stderr
    sys.stdout, sys.stderr = out, err
    try:
        yield out, err
    finally:
        sys.stdout, sys.stderr = old


@contextlib.contextmanager
def notify_recorder():
    import uwsm.dbus as d

    calls = []

    class Fake:
        def __init__(self, *args, **kwargs):
            pass

        def notify(self, summary, app_icon, body, urgency, **kwargs):
            calls.append({"summary": summary, "icon": app_icon, "body": body, "urgency": urgency})

    old = d.DbusInteractions
    d.DbusInteractions = Fake
    try:
        yield calls
    finally:
        d.DbusInteractions = old
