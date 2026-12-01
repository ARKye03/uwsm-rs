#!/usr/bin/env python3
"""Generate tests/parity/fixtures/xdg.json. Usage: python3 -I tests/parity/gen/gen_xdg.py --upstream ../uwsm"""

import importlib
import os
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from upstream import clean_env, cli, upstream_main, write_fixture  # noqa: E402

XDG_KEYS = ["HOME", "XDG_DATA_HOME", "XDG_DATA_DIRS", "XDG_CONFIG_HOME", "XDG_CONFIG_DIRS", "XDG_CACHE_HOME"]
BASE_CASES = [
    {"HOME": "/home/u"},
    {"HOME": "/home/u//"},
    {"HOME": ""},
    {"HOME": "/home/u", "XDG_DATA_HOME": "", "XDG_CONFIG_HOME": ""},
    {"HOME": "/home/u", "XDG_DATA_DIRS": "::/a::/b/", "XDG_CONFIG_DIRS": ":"},
    {"HOME": "/home/u", "XDG_CACHE_HOME": "rel/cache"},
    {"HOME": "/home/u", "XDG_DATA_HOME": "/d", "XDG_DATA_DIRS": "/dd1:/dd2", "XDG_CONFIG_HOME": "/c",
     "XDG_CONFIG_DIRS": "/cd", "XDG_CACHE_HOME": "/k"},
]
LOAD_TREE = [
    {"path": "home/.config/uwsm", "kind": "dir"},
    {"path": "etc/xdg/uwsm", "kind": "dir"},
    {"path": "home/.local/share/applications", "kind": "dir"},
    {"path": "usr/share/applications", "kind": "dir"},
    {"path": "usr/share/wayland-sessions", "kind": "dir"},
    {"path": "etc/xdg/uwsm/default-id", "kind": "file", "mode": 0o644},
    {"path": "usr/share/broken", "kind": "symlink", "target": "nowhere"},
]
WHICH_TREE = [
    {"path": "bin1/exe", "kind": "file", "mode": 0o755},
    {"path": "bin1/noexec", "kind": "file", "mode": 0o644},
    {"path": "bin1/dir", "kind": "dir"},
    {"path": "bin2/exe", "kind": "file", "mode": 0o755},
    {"path": "bin2/only2", "kind": "file", "mode": 0o755},
    {"path": "bin1/link", "kind": "symlink", "target": "exe"},
    {"path": "bin1/broken", "kind": "symlink", "target": "nowhere"},
]
WHICH_CASES = [
    ("exe", "$ROOT/bin1:$ROOT/bin2"), ("exe", "$ROOT/bin2:$ROOT/bin1"), ("exe", "$ROOT/bin1/"),
    ("exe", "$ROOT/none:$ROOT/bin1"), ("only2", "$ROOT/bin1:$ROOT/bin2"), ("noexec", "$ROOT/bin1:$ROOT/bin2"),
    ("dir", "$ROOT/bin1:$ROOT/bin2"), ("link", "$ROOT/bin1"), ("broken", "$ROOT/bin1"),
    ("missing", "$ROOT/bin1:$ROOT/bin2"), ("$ROOT/bin1/exe", "$ROOT/bin2"), ("$ROOT/bin1/noexec", "$ROOT/bin2"),
    ("exe", ""),
]


def build(root, tree):
    for e in tree:
        p = Path(root) / e["path"]
        p.parent.mkdir(parents=True, exist_ok=True)
        if e["kind"] == "dir":
            p.mkdir(exist_ok=True)
        elif e["kind"] == "file":
            p.write_text("")
            p.chmod(e["mode"])
        else:
            p.symlink_to(e["target"])


def snapshot(bd):
    return {
        "data_home": bd.xdg_data_home, "data_dirs": bd.xdg_data_dirs, "config_home": bd.xdg_config_home,
        "config_dirs": bd.xdg_config_dirs, "cache_home": bd.xdg_cache_home,
    }


def set_xdg(env):
    clean_env({})
    for k in XDG_KEYS:
        os.environ.pop(k, None)
    os.environ.update(env)


def main():
    args = cli()
    saved = {k: os.environ.get(k) for k in XDG_KEYS}
    with upstream_main(args.upstream):
        import xdg.BaseDirectory as bd
        from xdg.util import which

        base = []
        for env in BASE_CASES:
            set_xdg(env)
            importlib.reload(bd)
            base.append({"env": env, **snapshot(bd)})

        with tempfile.TemporaryDirectory() as root:
            build(root, LOAD_TREE)
            env = {"HOME": "$ROOT/home", "XDG_CONFIG_HOME": "$ROOT/home/.config",
                   "XDG_CONFIG_DIRS": "$ROOT/etc/xdg:$ROOT/missing", "XDG_DATA_HOME": "$ROOT/home/.local/share",
                   "XDG_DATA_DIRS": "$ROOT/usr/share"}
            set_xdg({k: v.replace("$ROOT", root) for k, v in env.items()})
            importlib.reload(bd)
            rel = lambda ps: [p.replace(root, "$ROOT") for p in ps]
            loads = []
            for res in ["uwsm", "uwsm/default-id", "applications", "wayland-sessions", "broken", "nope"]:
                loads.append({"resource": res, "config": rel(bd.load_config_paths(res)),
                              "data": rel(bd.load_data_paths(res))})
            load = {"tree": LOAD_TREE, "env": env, "cases": loads}

        with tempfile.TemporaryDirectory() as root:
            build(root, WHICH_TREE)
            cases = []
            for cmd, path in WHICH_CASES:
                r = which(cmd.replace("$ROOT", root), path=path.replace("$ROOT", root))
                cases.append({"cmd": cmd, "path": path, "result": r and r.replace(root, "$ROOT")})
            wh = {"tree": WHICH_TREE, "cases": cases}
        set_xdg({k: v for k, v in saved.items() if v is not None})
        importlib.reload(bd)
    write_fixture("xdg", {"base_dirs": base, "load_paths": load, "which": wh})


if __name__ == "__main__":
    main()
