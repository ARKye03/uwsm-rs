#!/usr/bin/env python3
"""Generate tests/parity/fixtures/session.json by driving python uwsm's session code.

Usage: python3 -I tests/parity/gen/gen_session.py --upstream ../uwsm
"""

import importlib
import io
import os
import sys
import tempfile
import types
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import gen_units  # noqa: E402
from upstream import build_tree, capture, cli, upstream_main, write_fixture  # noqa: E402


class Bus(gen_units.FakeBus):
    "gen_units.FakeBus plus the fields plan 5 needs."

    def __init__(self, script=None, calls=None):
        script = script or {}
        super().__init__(script, calls)
        self.vars_seq = [dict(v) for v in script.get("vars_seq", [])]
        self.unit_props = {(u, p): v for u, p, v in script.get("unit_props", [])}
        self.jobs = [[tuple(j) for j in js] for js in script.get("jobs", [[]])]
        self.sessions = [tuple(s) for s in script.get("sessions", [])]
        self.session_props = {(i, p): v for i, p, v in script.get("session_props", [])}

    def list_systemd_jobs(self):
        self.calls.append(["list_systemd_jobs"])
        out = []
        for j in self._pop(self.jobs):
            unit, jtype = j[0], j[1]
            path = j[2] if len(j) > 2 else ""
            out.append((0, unit, jtype, "", path, ""))
        return out

    def get_systemd_vars(self):
        self.calls.append(["get_systemd_vars"])
        if self.vars_seq:
            return dict(self._pop(self.vars_seq))
        return dict(self.systemd_vars)

    def get_unit_property(self, unit_id, unit_property, skip_generic=False):
        self.calls.append(["get_unit_property", unit_id, unit_property, skip_generic])
        if unit_id == "dbus.service" and unit_property == "Id":
            return self.dbus_unit_id
        if (unit_id, unit_property) in self.unit_props:
            return self.unit_props[(unit_id, unit_property)]
        raise RuntimeError("no such property")

    def list_login_sessions_ex(self):
        return [(i, uid, user, seat, leader, cls, tty, False, 0, "/") for i, uid, user, seat, leader, cls, tty in
                self.sessions]

    def get_session_property(self, session_id, prop):
        if (session_id, prop) in self.session_props:
            return self.session_props[(session_id, prop)]
        raise RuntimeError("no such property")


FG_VT = ["tty1\n", "tty12", " tty3 ", "ttyS0", "pts/1", "", "tty", {"error": "ENOENT"}]
S = lambda i, uid, user, cls: [i, uid, user, "seat0", 1, cls, "tty1"]
SESSION_BY_VT = [
    {"login": "u", "sessions": [S("c1", 1000, "u", "user"), S("c2", 1000, "u", "user")],
     "props": [["c1", "VTNr", 1], ["c2", "VTNr", 2]], "vtnr": 2},
    {"login": "u", "sessions": [S("g1", 1000, "u", "greeter"), S("c2", 1000, "u", "user")],
     "props": [["g1", "VTNr", 1], ["c2", "VTNr", 1]], "vtnr": 1},
    {"login": "u", "sessions": [S("o1", 1001, "other", "user"), S("c2", 1000, "u", "user")],
     "props": [["o1", "VTNr", 1], ["c2", "VTNr", 1]], "vtnr": 1},
    {"login": "u", "sessions": [S("c1", 1000, "u", "user")], "props": [["c1", "VTNr", 1]], "vtnr": 3},
    {"login": None, "sessions": [S("c1", 1000, "u", "user")], "props": [["c1", "VTNr", 1]], "vtnr": 1},
]


def gen_fg_vt(m):
    out = []
    for content in FG_VT:
        def fake_open(*a, **k):
            if isinstance(content, dict):
                raise FileNotFoundError(2, "No such file or directory", a[0])
            return io.StringIO(content)

        m.open = fake_open
        try:
            with capture(False) as (_, err):
                r = m.get_fg_vt()
        finally:
            del m.open
        out.append([content, r, err.getvalue()])
    return out


def gen_session_by_vt(m):
    out = []
    orig = m.os.getlogin
    for case in SESSION_BY_VT:
        bus = Bus({"sessions": case["sessions"], "session_props": case["props"]})

        def getlogin(login=case["login"]):
            if login is None:
                raise OSError(6, "No such device or address")
            return login

        m.os.getlogin = getlogin
        try:
            with capture(False) as (_, err):
                r = m.get_session_by_vt(case["vtnr"], bus_system=bus)
        finally:
            m.os.getlogin = orig
        out.append(dict(case, result=list(r) if r else None, stderr=err.getvalue()))
    return out



def _x(path):
    return {"path": path, "kind": "file", "content": "#!/bin/sh\n", "mode": 0o755}


def _ws(name, body):
    return {"path": f"usr/share/wayland-sessions/{name}", "kind": "file",
            "content": "[Desktop Entry]\nType=Application\n" + body}


CORPUS = [_x(p) for p in ("bin/sway", "bin/Hyprland", "bin/uwsm", "menu/whiptail", "bin/sh", "bin/systemd-cat",
                          "bin/1-My.WM")] + [
    _ws("sway.desktop", "Name=Sway\nComment=An i3-compatible Wayland compositor\nExec=sway\nDesktopNames=sway;wlroots;\n"),
    _ws("hypr.desktop", "Name=Hyprland\nGenericName=Tiling\nComment=Dynamic tiling\nExec=Hyprland\nActions=debug;broken;\n"
        "\n[Desktop Action debug]\nName=Debug\nExec=Hyprland --debug\n\n[Desktop Action broken]\nName=Broken\nExec=nobin\n"),
    _ws("nocomment.desktop", "Name=Plain\nExec=sway\n"),
    _ws("multiline.desktop", "Name=Multi\nComment=line\\nbreak\nExec=sway\n"),
    _ws("uwsm-wrap.desktop", "Name=Wrap\nExec=uwsm start -D nested -N Nested -- sway.desktop --extra\n"),
    _ws("uwsm-self.desktop", "Name=Self\nExec=uwsm start uwsm-self.desktop\n"),
    _ws("uwsm-dry.desktop", "Name=Dry\nExec=uwsm start -n sway\n"),
    _ws("uwsm-only.desktop", "Name=Only\nExec=uwsm start -o sway\n"),
    _ws("uwsm-bad-dn.desktop", "Name=BadDn\nExec=uwsm start -D \"a b\" sway\n"),
    _ws("uwsm-notstart.desktop", "Name=NotStart\nExec=uwsm stop\n"),
    _ws("uwsm-alone.desktop", "Name=Alone\nExec=uwsm\n"),
    _ws("uwsm-chain.desktop", "Name=Chain\nExec=uwsm start uwsm-wrap.desktop\n"),
    _ws("uwsm-excl-empty.desktop", "Name=ExclEmpty\nExec=uwsm start -e sway\n"),
    _ws("uwsm-excl.desktop", "Name=Excl\nExec=uwsm start -e -D x:y sway.desktop\n"),
    _ws("uwsm-badargs.desktop", "Name=BadArgs\nExec=uwsm start --bogus sway\n"),
    _ws("uwsm-hardcode.desktop", "Name=Hardcode\nExec=uwsm start -F sway\n"),
]
BASE_ENV = {"HOME": "$ROOT/home", "PATH": "$ROOT/bin:$ROOT/menu", "XDG_CONFIG_HOME": "$ROOT/home/.config",
            "XDG_CONFIG_DIRS": "$ROOT/etc/xdg", "XDG_DATA_HOME": "$ROOT/home/.local/share",
            "XDG_DATA_DIRS": "$ROOT/usr/share", "XDG_RUNTIME_DIR": "$ROOT/run"}
COMP_FIELDS = ["cmdline", "cli_args", "id", "id_unit_string", "bin_name", "bin_id", "desktop_names",
               "cli_desktop_names", "cli_desktop_names_exclusive", "name", "cli_name", "description",
               "cli_description"]


def set_os_env(root, env):
    import xdg.BaseDirectory
    import xdg.Locale

    os.environ.clear()
    os.environ.update({k: v.replace("$ROOT", root) for k, v in dict(BASE_ENV, **env).items()})
    importlib.reload(xdg.BaseDirectory)
    xdg.Locale.update()
    os.chdir(root)


def reset_comp(m):
    for k in COMP_FIELDS:
        setattr(m.CompGlobals, k, [] if k in ("cmdline", "cli_args", "desktop_names", "cli_desktop_names") else None)


def comp_snapshot(m, root):
    rel = lambda v: [rel(x) for x in v] if isinstance(v, list) else (v.replace(root, "$ROOT") if isinstance(v, str) else v)
    out = {k: rel(getattr(m.CompGlobals, k)) for k in COMP_FIELDS}
    for k in ("id", "id_unit_string", "bin_name", "bin_id"):
        out[k] = out[k] or ""
    out["cli_desktop_names_exclusive"] = bool(out["cli_desktop_names_exclusive"])
    out["cmdline"] = list(out["cmdline"])
    out["hardcode"] = bool(getattr(m.Args.parsed, "hardcode", False))
    return out


UW = ["uwsm-wrap", "uwsm-self", "uwsm-dry", "uwsm-only", "uwsm-bad-dn", "uwsm-notstart", "uwsm-alone", "uwsm-chain",
      "uwsm-excl-empty", "uwsm-excl", "uwsm-badargs", "uwsm-hardcode"]
GNOME_LOGIN = {"XDG_CURRENT_DESKTOP": "GNOME"}
RESOLVE_CASES = [
    {"argv": ["start", "sway"]},
    {"argv": ["start", "sway", "-d"]},
    {"argv": ["start", "-D", "a:b:a", "sway"], "env": {"XDG_CURRENT_DESKTOP": "GNOME:a"}},
    {"argv": ["start", "-e", "-D", "a:b", "sway"]},
    {"argv": ["start", "-e", "sway"]},
    {"argv": ["start", "-F", "sway"]},
    {"argv": ["start", "$ROOT/bin/sway", "-d"]},
    {"argv": ["start", "nobin"]},
    {"argv": ["start", "Bad Id"]},
    {"argv": ["start", "1-My.WM"]},
    {"argv": ["start", "sway.desktop"], "env": {"XDG_CURRENT_DESKTOP": "GNOME:sway"}},
    {"argv": ["start", "-N", "Custom", "-C", "Desc", "sway.desktop", "--x"]},
    {"argv": ["start", "hypr.desktop:debug"]},
    {"argv": ["start", "hypr.desktop:nope"]},
    {"argv": ["start", "missing.desktop"]},
    {"argv": ["start", "nocomment.desktop"]},
    {"argv": ["start", "-D", "a::b", "sway.desktop"]},
    {"argv": ["start", "-e", "sway.desktop"]},
    {"argv": ["start", "$ROOT/usr/share/wayland-sessions/sway.desktop"]},
] + [{"argv": ["start", f + ".desktop"]} for f in UW] + [
    {"argv": ["aux", "prepare-env", "sway"], "env_login": GNOME_LOGIN},
    {"argv": ["aux", "prepare-env", "-D", "x", "hypr.desktop"], "env_login": GNOME_LOGIN},
    {"argv": ["aux", "prepare-env", "--", "sway", "$ROOT/bin/sway"]},
    {"argv": ["aux", "prepare-env", "$ROOT/bin/sway"]},
    {"argv": ["aux", "exec", "sway"]},
    {"argv": ["aux", "exec", "--", "sway", "sway", "-d"]},
    {"argv": ["aux", "exec", "--", "sway", "", "-d"]},
    {"argv": ["aux", "exec", "hypr.desktop"]},
]


def gen_resolve(m):
    out = []
    old_cwd = os.getcwd()
    old_env = dict(os.environ)
    orig_dbus = m.DbusInteractions
    m.DbusInteractions = lambda level: Bus()
    try:
        for case in RESOLVE_CASES:
            with tempfile.TemporaryDirectory() as root:
                build_tree(root, CORPUS)
                set_os_env(root, case.get("env", {}))
                if "env_login" in case:
                    d = Path(root, "run/uwsm")
                    d.mkdir(parents=True)
                    (d / "env_login").write_text("\0".join(f"{k}={v}" for k, v in case["env_login"].items()))
                reset_comp(m)
                argv = [a.replace("$ROOT", root) for a in case["argv"]]
                row = {"name": " ".join(case["argv"]), "argv": case["argv"], "env": case.get("env", {}),
                       "env_login": case.get("env_login")}
                with capture(False) as (o, e):
                    try:
                        m.Args.parsed = m.Args(custom_args=argv).parsed
                        m.fill_comp_globals()
                        result = comp_snapshot(m, root)
                    except SystemExit as ex:
                        lines = e.getvalue().strip().splitlines()
                        if ex.code == 1 and lines:
                            result = {"error": lines[-1].replace(root, "$ROOT")}
                        else:
                            result = {"exit": ex.code}
                    except Exception as ex:
                        result = {"error": str(ex).replace(root, "$ROOT")}
                row["result"] = result
                row["stdout"] = o.getvalue().replace(root, "$ROOT")
                if case["argv"][-1] == "uwsm-alone.desktop":
                    row["builtin_error"] = True
                out.append(row)
    finally:
        m.DbusInteractions = orig_dbus
        os.chdir(old_cwd)
        os.environ.clear()
        os.environ.update(old_env)
    return out


def main():
    args = cli()
    with upstream_main(args.upstream) as m:
        data = {"fg_vt": gen_fg_vt(m), "session_by_vt": gen_session_by_vt(m), "corpus": CORPUS,
                "base_env": BASE_ENV, "resolve": gen_resolve(m)}
    write_fixture("session", data)


if __name__ == "__main__":
    main()
