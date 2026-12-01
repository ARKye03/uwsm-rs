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
import re  # noqa: E402
import copy  # noqa: E402
import subprocess  # noqa: E402
from upstream import build_tree, capture, cli, notify_recorder, upstream_main, write_fixture  # noqa: E402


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



class ExecCalled(BaseException):
    def __init__(self, argv):
        super().__init__(argv)
        self.argv = argv


class _TtyStream:
    def __init__(self, name, tty):
        self._name, self._tty = name, tty

    def isatty(self):
        return self._tty

    def __getattr__(self, attr):
        return getattr(getattr(sys, self._name), attr)


class _SysProxy:
    def __init__(self, tty):
        tin, tout = tty if isinstance(tty, list) else (tty, tty)
        self.stdin = _TtyStream("stdin", tin)
        self.stdout = _TtyStream("stdout", tout)

    def __getattr__(self, attr):
        return getattr(sys, attr)


PREFIX = re.compile(r"^<[0-7]>", re.M)
SET_HEADERS = ("Exporting variables to systemd user manager:", "Removing variables from systemd user manager:")
SET_MSGS = ("Expected variables appeared in activation environment:", "Still expecting:",
            "Expecting variables to appear in activation environment:",
            "Still waiting for variables in activation environment, nearing timeout:",
            "Timed out waiting for variables in activation environment:")


def normalize(text):
    "Strip journal prefixes; sort lines and lists that python prints in set order."
    lines = PREFIX.sub("", text).split("\n")
    out, i = [], 0
    while i < len(lines):
        line = lines[i]
        out.append(line)
        i += 1
        if line in SET_HEADERS:
            j = i
            while j < len(lines) and lines[j].startswith("  "):
                j += 1
            out.extend(sorted(lines[i:j]))
            i = j
        elif line in SET_MSGS and i < len(lines) and lines[i].startswith("  "):
            out.append("  " + ", ".join(sorted(lines[i][2:].split(", "))))
            i += 1
    return "\n".join(out)


def snapshot_files(root):
    files = {}
    for top in ("run", "home/.config"):
        base = Path(root, top)
        if not base.exists():
            continue
        for p in sorted(base.rglob("*")):
            if p.is_file():
                text = p.read_bytes().decode(errors="replace")
                if p.name in ("env_pre", "env_login") and text:
                    # D-009: env files are written in key order
                    text = "\0".join(sorted(text.split("\0"), key=lambda i: i.split("=", 1)[0]))
                files[str(p.relative_to(root))] = text.replace(str(root), "$ROOT")
    return files


def run_main(m, case):
    "Run uwsm.main.main() for one case with every side effect faked; returns the recording."
    calls = {"session": [], "system": []}
    sleeps, proc, dup2 = [], [], []
    old_cwd, old_env = os.getcwd(), dict(os.environ)
    saved_sets = {s: set(getattr(m.Varnames, s)) for s in ("always_export", "never_export", "always_cleanup",
                                                           "never_cleanup")}
    patched = {}

    def patch(obj, name, value):
        patched.setdefault((obj, name), getattr(obj, name, None))
        setattr(obj, name, value)

    with tempfile.TemporaryDirectory() as root:
        build_tree(root, CORPUS + case.get("tree", []))
        env = {"MANAGERPID": "4243", **case.get("env", {})}
        set_os_env(root, env)
        rel = lambda v: v.replace(root, "$ROOT") if isinstance(v, str) else (
            [rel(x) for x in v] if isinstance(v, list) else ({k: rel(x) for k, x in v.items()} if isinstance(v, dict) else v))
        script = case.get("script", {})
        buses = {lvl: Bus(script.get(lvl), calls[lvl]) for lvl in ("session", "system")}
        reset_comp(m)
        m.UnitsState.changed = False
        m.LogFlag.log = m.LogFlag.prefix = False
        m.NoStdOutFlag.nostdout = m.NoStdOutFlag.nowarn = False

        def fake_run(argv, *a, **k):
            name = os.path.basename(argv[0])
            if name == "systemctl":
                proc.append(["run", list(argv)])
                rc = case.get("systemctl_rc", 0)
                if k.get("check") and rc:
                    raise subprocess.CalledProcessError(rc, argv)
                return subprocess.CompletedProcess(argv, rc)
            if name == "whiptail":
                proc.append(["whiptail", list(argv)])
                rc, err = case.get("whiptail", [1, ""])
                return subprocess.CompletedProcess(argv, rc, b"", err.encode() if k.get("text") is not True else err)
            proc.append(["capture", list(argv), dict(k.get("env") or {})])
            rc, out, err = case.get("shell", [0, "", ""])
            if k.get("text"):
                return subprocess.CompletedProcess(argv, rc, out, err)
            return subprocess.CompletedProcess(argv, rc, out.encode(), err.encode())

        def fake_execlp(file, *args):
            raise ExecCalled(list(args))

        def fake_getlogin():
            if case.get("login") is None:
                raise OSError(6, "No such device or address")
            return case["login"]

        def fake_terminal_size(*a):
            if case.get("columns") is None:
                raise OSError(25, "Inappropriate ioctl for device")
            return os.terminal_size((case["columns"], 24))

        forks = list(case.get("fork", []))
        patch(m, "DbusInteractions", lambda level: buses[level])
        def fake_sleep(s):
            s = float(s)
            if s < 0 or s != s or s == float("inf"):
                raise ValueError("sleep length must be non-negative")
            sleeps.append(s)

        patch(m.time, "sleep", fake_sleep)
        patch(m.subprocess, "run", fake_run)
        patch(m.os, "execlp", fake_execlp)
        patch(m.os, "dup2", lambda a, b: dup2.append([a, b]))
        def fake_fork():
            pid = forks.pop(0)
            if pid and case.get("record_spawn"):
                vars0 = buses["session"].systemd_vars
                proc.append(["spawn_autoready", {"mainpid": 4242, "id": m.CompGlobals.id,
                                                 "id_unit_string": m.CompGlobals.id_unit_string,
                                                 "env_pre": m.filter_varnames(dict(vars0))}])
            return pid

        patch(m.os, "fork", fake_fork)
        patch(m.os, "waitpid", lambda *a: (0, 0))
        patch(m.os, "kill", lambda pid, sig: proc.append(["kill", pid, sig.name]))
        patch(m.os, "getpid", lambda: 4242)
        patch(m.os, "getppid", lambda: 4243)
        patch(m.os, "getlogin", fake_getlogin)
        patch(m.os, "get_terminal_size", fake_terminal_size)
        patch(m, "get_fg_vt", lambda: case.get("fg_vt"))
        patch(m, "random_hex", lambda *a: "0123456789abcdef")
        patch(m, "sys", _SysProxy(case.get("tty", False)))
        old_argv = sys.argv
        sys.argv = ["uwsm"] + [a.replace("$ROOT", root) for a in case["argv"]]
        rec = {"exit": 0, "exec": None, "raises": None}
        try:
            with notify_recorder() as notes, capture(False) as (o, e):
                try:
                    m.main()
                except SystemExit as ex:
                    rec["exit"] = ex.code or 0
                except ExecCalled as ex:
                    rec["exec"] = {"argv": rel(ex.argv)}
                    sh_env = {k: os.environ[k] for k in ("UWSM_SH_NO_STDOUT", "UWSM_SH_NO_WARN") if k in os.environ}
                    if sh_env:
                        rec["exec"]["env"] = sh_env
                except Exception as ex:
                    rec["exit"] = 1
                    rec["raises"] = f"{type(ex).__name__}: {rel(str(ex))}"
        finally:
            sys.argv = old_argv
            for (obj, name), value in patched.items():
                setattr(obj, name, value)
            for s, v in saved_sets.items():
                setattr(m.Varnames, s, v)
            os.chdir(old_cwd)
            os.environ.clear()
            os.environ.update(old_env)
        rec.update({
            "name": case["name"], "argv": case["argv"], "env": case.get("env", {}), "tree": case.get("tree", []),
            "script": script, "stdout": normalize(rel(o.getvalue())), "stderr": normalize(rel(e.getvalue())),
            "notify": rel(notes), "calls": rel(calls), "sleeps": sleeps, "proc": rel(proc), "files": snapshot_files(root),
        })
        for k in ("fg_vt", "login", "shell", "systemctl_rc", "whiptail", "columns", "tty", "fork"):
            if k in case:
                rec[k] = rel(case[k])
        if dup2:
            rec["dup2"] = dup2
        return rec


WAIT_PROP = [["wayland-session-waitenv.service", "TimeoutStartUSec", 30000000]]
WD = {"WAYLAND_DISPLAY": "wayland-1"}
WAITENV_CASES = [
    {"name": "immediate", "script": {"session": {"unit_props": WAIT_PROP, "systemd_vars": WD}}},
    {"name": "progress", "env": {"UWSM_WAIT_VARNAMES": "BAR FOO"}, "script": {"session": {
        "unit_props": WAIT_PROP, "vars_seq": [{}, WD, dict(WD, BAR="1"), dict(WD, BAR="1", FOO="2")]}}},
    {"name": "timeout", "env": {"UWSM_WAIT_VARNAMES_TIMEOUT": "2"}, "script": {"session": {}}},
    {"name": "timeout_zero", "env": {"UWSM_WAIT_VARNAMES_TIMEOUT": "0"}, "script": {"session": {"vars_seq": [{}, WD]}}},
    {"name": "settle_invalid", "env": {"UWSM_WAIT_VARNAMES_SETTLETIME": "abc"},
     "script": {"session": {"unit_props": WAIT_PROP, "systemd_vars": WD}}},
    {"name": "settle_spaces", "env": {"UWSM_WAIT_VARNAMES_SETTLETIME": " 1.5 "},
     "script": {"session": {"unit_props": WAIT_PROP, "systemd_vars": WD}}},
    {"name": "settle_negative", "env": {"UWSM_WAIT_VARNAMES_SETTLETIME": "-1"}, "builtin_error": True,
     "script": {"session": {"unit_props": WAIT_PROP, "systemd_vars": WD}}},
    {"name": "illegal_name", "env": {"UWSM_WAIT_VARNAMES": "1BAD OK"},
     "script": {"session": {"unit_props": WAIT_PROP, "systemd_vars": dict(WD, OK="1")}}},
    {"name": "not_manager", "env": {"MANAGERPID": "1"}, "script": {"session": {"systemd_vars": WD}}},
]


def gen_waitenv(m):
    out = []
    for case in WAITENV_CASES:
        rec = run_main(m, dict(case, argv=["aux", "waitenv"]))
        if case.get("builtin_error"):
            rec["builtin_error"] = True
        out.append(rec)
    cli = run_main(m, {"name": "cli_names", "argv": ["aux", "waitenv"], "env": {"UWSM_WAIT_VARNAMES": "BAR FOO"},
                       "script": {"session": {"unit_props": WAIT_PROP, "systemd_vars": dict(WD, BAR="1", FOO="2")}}})
    cli.update(argv=["aux", "waitenv", "BAR", "FOO"], env={}, deviation="D-001")
    out.append(cli)
    ut = run_main(m, {"name": "unit_timeout", "argv": ["aux", "waitenv"], "env": {"UWSM_WAIT_VARNAMES_TIMEOUT": "2"},
                      "script": {"session": {}}})
    ut.update(env={}, script={"session": {"unit_props": [["wayland-session-waitenv.service", "TimeoutStartUSec", 2000000]]}},
              deviation="D-028")
    out.append(ut)
    for rec in out:
        rec["calls"]["session"] = [c for c in rec["calls"]["session"] if c[0] != "get_unit_property"]
        rec["omit_calls"] = ["get_unit_property"]
    return out



MARK = "0123456789abcdef"
SYS = {"sessions": [["3", 1000, "u", "seat0", 777, "user", "tty2"]], "session_props": [["3", "VTNr", 2], ["3", "Leader", 777]]}
LOGIN_OK = {"XDG_SEAT": "seat0", "XDG_SESSION_ID": "3", "XDG_VTNR": "2", "XDG_CURRENT_DESKTOP": "GNOME", "LANG": "C"}
PRE = {"PATH": "/usr/bin", "HOME": "$ROOT/home", "LANG": "C"}
DUMP = ("PATH=/usr/bin:/opt\0HOME=$ROOT/home\0LANG=C\0XDG_CURRENT_DESKTOP=GNOME:sway\0XDG_SESSION_TYPE=wayland\0FOO=1\0"
        "XDG_SEAT=seat0\0TERM=linux\0")
BASIC_SHELL = [0, "Loading plugin\nSourcing x\n" + MARK + DUMP, "warn\n"]


def env_login_file(env):
    return {"path": "run/uwsm/env_login", "kind": "file", "content": "\0".join(f"{k}={v}" for k, v in sorted(env.items()))}


def prep(name, args=("sway",), login=LOGIN_OK, pre=PRE, shell=BASIC_SHELL, session=None, system=None, **kw):
    s = {"dbus_unit_id": "dbus-broker.service", "systemd_vars": pre}
    s.update(session or {})
    tree = [env_login_file(login)] if login is not None else []
    tree += kw.pop("tree", [])
    return dict({"name": name, "argv": ["aux", "prepare-env", *args], "login": "u", "shell": shell, "tree": tree,
                 "script": {"session": s, "system": system or SYS}}, **kw)


PREPARE_CASES = [
    prep("basic"),
    prep("deduce", login={"XDG_VTNR": "x"}, fg_vt=2),
    prep("deduce_bindpid_running", login={"XDG_VTNR": "x"}, fg_vt=2,
         session={"units": [[["wayland-session-bindpid@777.service", "bindpid", "active"]]]}),
    prep("no_env_login", login=None, fg_vt=2),
    prep("no_fg_vt", login={"LANG": "C"}, fg_vt=None),
    prep("no_session", login={"XDG_VTNR": "5"}),
    prep("no_mark", shell=[1, "oops\n", "boom\n"]),
    prep("shell_fail", shell=[3, "msg\n" + MARK + "A=1\0", ""]),
    prep("no_value", shell=[0, MARK + "A=1\0garbage\0_=/x\0\0", ""]),
    prep("varnames_from_dump", pre=dict(PRE, BAR="2"),
         shell=[0, MARK + "UWSM_NEVER_EXPORT_VARNAMES=FOO\0UWSM_ALWAYS_EXPORT_VARNAMES=BAR\0FOO=1\0BAR=2\0PATH=/usr/bin\0", ""]),
    prep("unset", pre={"OLDVAR": "1", "DISPLAY": ":0", "XDG_SEAT": "seat0", "PATH": "/usr/bin"},
         shell=[0, MARK + "PATH=/usr/bin\0", ""]),
    prep("entry", args=("-D", "extra", "hypr.desktop")),
    prep("exclusive_empty", args=("-e", "sway"), builtin_error=True),
    prep("dbus_daemon", session={"dbus_unit_id": "dbus.service"}),
    prep("existing_cleanup", tree=[{"path": "run/uwsm/env_cleanup.list", "kind": "file", "content": "FOO\n"}]),
    prep("resolve_error", args=("$ROOT/bin/sway",)),
]
FULL_FILES = [{"path": "run/uwsm/env_cleanup.list", "kind": "file", "content": "FOO\nBAR\n"},
              {"path": "run/uwsm/env_pre", "kind": "file", "content": "PATH=/usr/bin"},
              {"path": "run/uwsm/env_session.conf", "kind": "file", "content": "XDG_SEAT=seat0\n"}]
FULL_VARS = {"FOO": "1", "BAR": "2", "PATH": "/opt", "DISPLAY": ":0", "SSH_AUTH_SOCK": "/s", "XDG_SEAT": "seat0"}


def clean(name, tree=FULL_FILES, units=None, **kw):
    return dict({"name": name, "argv": ["aux", "cleanup-env"], "tree": tree, "script": {"session": {
        "units": units or [[]], "systemd_vars": FULL_VARS, "dbus_unit_id": "dbus-broker.service"}}}, **kw)


CLEANUP_CASES = [
    clean("full"),
    clean("no_files", tree=[]),
    clean("compositor_running", units=[[["wayland-wm@sway.service", "Main service for sway", "active"]]]),
    clean("never_cleanup_env", env={"UWSM_NEVER_CLEANUP_VARNAMES": "FOO"}),
    clean("crlf_list", tree=[{"path": "run/uwsm/env_cleanup.list", "kind": "file", "content": "FOO\r\n\r\n  BAR \n"}]),
]


def gen_prepare(m):
    out = []
    for case in PREPARE_CASES:
        rec = run_main(m, case)
        if case.get("builtin_error"):
            rec["builtin_error"] = True
        if case["name"] == "no_session":
            for k in ("stdout", "stderr"):
                rec[k] = rec[k].replace("{v_term}", "5")
            rec["deviation"] = "D-029"
        out.append(rec)
    return out


def gen_cleanup(m):
    return [run_main(m, c) for c in CLEANUP_CASES]



EXEC_PROPS = [["wayland-wm@sway.service", "TimeoutStartUSec", 30000000], ["wayland-wm@sway.service", "NotifyAccess", "all"]]
W = {"A": "1", "WAYLAND_DISPLAY": "w"}
ACTIVATING = [[["wayland-wm@sway.service", "x", "activating"]]]
RUN_DIR = [{"path": "run/uwsm", "kind": "dir"}]


def leaf(name, seq, units=None, props=EXEC_PROPS, **kw):
    return dict({"name": name, "args": ["sway"], "fork": [0, 0], "leaf": True, "tree": RUN_DIR,
                 "script": {"session": {"vars_seq": seq, "units": units or [[]], "unit_props": props}}}, **kw)


EXEC_CASES = [
    {"name": "parent", "args": ["--", "sway", "sway", "-d"], "fork": [99], "record_spawn": True,
     "script": {"session": {"systemd_vars": {"A": "1"}, "unit_props": EXEC_PROPS}}},
    {"name": "parent_entry", "args": ["hypr.desktop"], "fork": [99], "record_spawn": True,
     "script": {"session": {"systemd_vars": {"A": "1"}}}},
    {"name": "parent_resolve_error", "args": ["nobin"], "fork": [99], "script": {"session": {}}},
    leaf("leaf_activating", [{"A": "1"}, {"A": "1"}, W, W], units=ACTIVATING),
    leaf("leaf_active_all", [{"A": "1"}, {"A": "1"}, W, W]),
    leaf("leaf_active_restricted", [{"A": "1"}, {"A": "1"}, W, W],
         props=[EXEC_PROPS[0], ["wayland-wm@sway.service", "NotifyAccess", "exec"]]),
    leaf("leaf_timeout", [{"A": "1"}], props=[["wayland-wm@sway.service", "TimeoutStartUSec", 1000000]]),
    leaf("leaf_no_delta", [W, W, W], units=ACTIVATING),
    leaf("leaf_bad_settle", [{"A": "1"}, W, W], units=ACTIVATING, env={"UWSM_WAIT_VARNAMES_SETTLETIME": "x"}),
    leaf("leaf_extra_vars", [{"A": "1"}, W, dict(W, FOO="f"), dict(W, FOO="f")], units=ACTIVATING,
         env={"UWSM_WAIT_VARNAMES": "FOO"}),
]


def gen_exec(m):
    out = []
    for case in EXEC_CASES:
        rec = run_main(m, dict(case, argv=["aux", "exec", *case["args"]]))
        if case.get("leaf"):
            seq = case["script"]["session"]["vars_seq"]
            rec["leaf"] = True
            rec["env_pre"] = {k: v for k, v in seq[0].items()}
            rec["script"] = {"session": dict(case["script"]["session"], vars_seq=seq[1:])}
            lines = rec["stdout"].split("\n")
            rec["stdout"] = "\n".join(lines[1:])
            rec["calls"]["session"] = rec["calls"]["session"][1:]
        out.append(rec)
    return out



SHORTEN = [("", 10), ("short", 10), ("x", 4), ("", 3), ("abc", 0), ("abc", -3), ("An i3-compatible Wayland compositor", 20),
           ("one two three four five", 12), ("supercalifragilistic word", 10), ("abc def", 5), ("a  b\tc", 20),
           ("Hello wayland-compositor thing", 20), ("re-do it now", 9), ("a-b-c-d word", 9), ("ab cd", 6),
           ("Ünïcödé wörds here", 12), ("foo--bar baz qux", 12)]


def gen_shorten():
    import textwrap

    out = []
    for text, width in SHORTEN:
        try:
            r = textwrap.shorten(text, width)
        except ValueError as e:
            r = {"error": str(e)}
        row = [text, width, r]
        if text == "foo--bar baz qux":
            row = [text, width, "[...]", "D-032"]
        out.append(row)
    return out


DROP = "\x00DROP\x00"


def sel(name, **kw):
    return dict({"name": name, "argv": ["select"], "tty": [True, True], "columns": 80}, **kw)


def default_id(path, content):
    return [{"path": path, "kind": "file", "content": content}]


ZZ = "usr/share/wayland-sessions/zz.desktop"
SELECT_CASES = [
    sel("menu_save", whiptail=[0, "sway.desktop\n"]),
    sel("unchanged", tree=default_id("home/.config/uwsm/default-id", "\n  sway.desktop \n"), whiptail=[0, "sway.desktop\n"]),
    sel("system_default", tree=default_id("usr/share/uwsm/default-id", "hypr.desktop:debug\n"), whiptail=[0, "hypr.desktop:debug"]),
    sel("cancel", whiptail=[1, ""]),
    sel("default_missing", tree=default_id("home/.config/uwsm/default-id", "gone.desktop\n"), whiptail=[1, ""]),
    sel("no_tty", tty=[False, True]),
    sel("no_tty_both", tty=[False, False]),
    sel("no_whiptail", env={"PATH": "$ROOT/bin"}),
    sel("columns_error", columns=None, whiptail=[1, ""]),
    sel("narrow", columns=28, whiptail=[1, ""]),
    sel("no_entries", env={"XDG_DATA_DIRS": "$ROOT/empty"}),
    sel("bad_action_quoting", whiptail=[1, ""], tree=[{"path": ZZ, "kind": "file", "content":
        "[Desktop Entry]\nType=Application\nName=ZZ\nExec=sway\nActions=q;\n\n[Desktop Action q]\nName=Q\nExec=sway a|b\n"}]),
]


def gen_select(m):
    import textwrap

    out = []
    for case in SELECT_CASES:
        rec = run_main(m, case)
        if case["name"] == "narrow":
            orig = textwrap.shorten

            def lenient(text, width, **k):
                try:
                    return orig(text, width, **k)
                except ValueError:
                    return DROP

            m.textwrap.shorten = lenient
            try:
                rec = run_main(m, case)
            finally:
                m.textwrap.shorten = orig
            for p in rec["proc"]:
                if p[0] == "whiptail":
                    p[1] = [a[: -len("  " + DROP)].rstrip(" ") if a.endswith("  " + DROP) else a for a in p[1]]
            rec["deviation"] = "D-030"
        if case["name"] == "bad_action_quoting":
            dev = dict(case, tree=[{"path": ZZ, "kind": "file", "content":
                                    "[Desktop Entry]\nType=Application\nName=ZZ\nExec=sway\n"}])
            rec = run_main(m, dev)
            rec["tree"] = case["tree"]
            rec["deviation"] = "D-031"
        out.append(rec)
    return out



GRAPHICAL_OK = {"units": [[["graphical.target", "x", "active"]]]}
GRAPHICAL_NEVER = {"units": [[]], "jobs": [[["graphical.target", "start"]]]}
START_ENV = {"XDG_SEAT": "seat0", "XDG_VTNR": "1"}
MARKED = [{"path": "run/systemd/user/wayland-wm@sway.service.d/50_custom.conf", "kind": "file",
           "content": "[Unit]\nX-UWSMMark=sway\n"}]


SYSTEMD_DIRS = [{"path": "run/systemd", "kind": "dir"}, {"path": "home/.config/systemd", "kind": "dir"}]


def st(name, args, system=GRAPHICAL_OK, session=None, **kw):
    env = dict(START_ENV, **kw.pop("env", {}))
    kw["tree"] = SYSTEMD_DIRS + kw.get("tree", [])
    return dict({"name": name, "argv": ["start", *args], "systemctl_rc": 0, "env": env,
                 "script": {"system": system, "session": session or {}}}, **kw)


START_CASES = [
    st("plain", ["sway"]),
    st("dry_run", ["-n", "hypr.desktop"]),
    st("only_generate", ["-o", "sway"]),
    st("already_active", ["sway"], session={"units": [[["graphical-session.target", "x", "active"]]]}),
    st("already_active_dry", ["-n", "sway"], session={"units": [[["graphical-session.target", "x", "active"]]]}),
    st("graphical_abort", ["-G", "2", "sway"], system=GRAPHICAL_NEVER),
    st("graphical_warn", ["-g", "1", "sway"], system=GRAPHICAL_NEVER),
    st("silent", ["-g", "1", "sway"], system=GRAPHICAL_NEVER, env={"UWSM_SILENT_START": "2"}),
    st("silent_invalid", ["sway"], env={"UWSM_SILENT_START": "maybe"}),
    st("select_default", ["default", "--", "-ignored"], tree=default_id("home/.config/uwsm/default-id", "sway.desktop\n")),
    st("select_menu", ["select"], tty=[True, True], columns=80, whiptail=[0, "hypr.desktop:debug"]),
    st("select_none", ["select"], tty=[True, True], columns=80, whiptail=[1, ""]),
    st("hardcode_path", ["--", "$ROOT/bin/sway", "-d"]),
    st("home_rung", ["-U", "home", "sway"], tree=MARKED),
    st("no_tweaks", ["-t", "sway"]),
    st("quoting", ["--", "sway", "x y", "it's", ""]),
    st("entry_nested", ["uwsm-wrap.desktop"]),
    st("description_none", ["nocomment.desktop"]),
    st("multiline_comment", ["multiline.desktop"]),
    st("bindpid_fails", ["sway"], systemctl_rc=1, builtin_error=True),
]
WRAPPER = 'exec 3>&1 4>&2; exec "$@"'


def gen_start(m):
    out = []
    for case in START_CASES:
        rec = run_main(m, case)
        if case.get("builtin_error"):
            rec["builtin_error"] = True
        devs = []
        if rec["exec"] and rec["exec"]["argv"][0] == "systemd-cat":
            sh = "$ROOT/bin/sh"
            rec["exec"]["argv"] = [sh, "-c", WRAPPER, sh] + rec["exec"]["argv"]
            rec.pop("dup2", None)
            devs.append("D-035")
        if case["name"] == "multiline_comment":
            rec["stdout"] = "\n".join(l[20:] if l.startswith(" " * 20) else l for l in rec["stdout"].split("\n"))
            devs.append("D-034")
        if devs:
            rec["deviation"] = ", ".join(devs)
        out.append(rec)
    return out


WM_ACTIVE = [["wayland-wm@sway.service", "x", "active"]]


def sp(name, args=(), session=None, **kw):
    return dict({"name": name, "argv": ["stop", *args], "script": {"session": session or {}}}, **kw)


STOP_CASES = [
    sp("not_running"),
    sp("running", session={"units": [WM_ACTIVE], "stop_job": "/job/1",
                           "jobs": [[["wayland-wm@sway.service", "stop", "/job/1"]], []]}),
    sp("dry_run", ["-n"], session={"units": [WM_ACTIVE]}),
    sp("bad_job_mode", env={"UWSM_STOP_JOB_MODE": "bogus"}, session={"units": [WM_ACTIVE], "stop_job": "/job/1"}),
    sp("multiple", session={"units": [WM_ACTIVE + [["wayland-wm@hypr.service", "y", "active"]]], "stop_job": "/job/1"}),
    sp("remove_all", ["-r"], tree=MARKED),
    sp("remove_marks_unchanged", ["-r", "tweaks"]),
]
FIN_ENV = {"WAYLAND_DISPLAY": "wayland-1", "DISPLAY": ":0", "FOO": "1"}
CLEANUP_LIST = [{"path": "run/uwsm/env_cleanup.list", "kind": "file", "content": "OLD\n"}]


def fin(name, args=(), units=None, props=None, tree=CLEANUP_LIST, env=None, **kw):
    return dict({"name": name, "argv": ["finalize", *args], "env": dict(FIN_ENV, **(env or {})), "tree": tree,
                 "script": {"session": {"units": units or [[]], "unit_props": props or []}}}, **kw)


FINALIZE_CASES = [
    fin("activating", ["FOO", "BAR=2", "WAYLAND_DISPLAY=x", "1BAD", "FOO"], env={"UWSM_FINALIZE_VARNAMES": "BAZ"},
        units=[[["wayland-wm@sway.service", "x", "activating"]]]),
    fin("active_notify_all", units=[WM_ACTIVE, []], props=[["wayland-wm@sway.service", "NotifyAccess", "all"]]),
    fin("active_restricted", units=[WM_ACTIVE, []], props=[["wayland-wm@sway.service", "NotifyAccess", "exec"]]),
    fin("no_wayland_display", env={"WAYLAND_DISPLAY": ""}),
    fin("no_unit"),
    fin("conflict", units=[[["wayland-wm@a.service", "x", "active"]], [["wayland-wm@b.service", "y", "activating"]]]),
    fin("no_cleanup_file", tree=[], units=[[["wayland-wm@sway.service", "x", "activating"]]]),
]


def gen_finalize(m):
    out = []
    for case in FINALIZE_CASES:
        rec = run_main(m, case)
        devs = []
        for k in ("stdout", "stderr"):
            new = re.sub(r"wayland-wm@([^.\"]+)\.service", r"\1", rec[k])
            if new != rec[k]:
                rec[k] = new
                if "D-024" not in devs:
                    devs.append("D-024")
        for n in rec["notify"]:
            n["body"] = re.sub(r"wayland-wm@([^.\"]+)\.service", r"\1", n["body"])
        if case["name"] == "no_wayland_display":
            rec["exit"] = 1
            devs.append("D-033")
        if devs:
            rec["deviation"] = ", ".join(devs)
        out.append(rec)
    return out


DBUS = {"DBUS_SESSION_BUS_ADDRESS": "unix:path=/x"}
IS_ACTIVE_CASES = [
    {"name": "no_dbus", "argv": ["check", "is-active"]},
    {"name": "active", "argv": ["check", "is-active"], "env": DBUS,
     "script": {"session": {"units": [[["graphical-session.target", "x", "active"]]]}}},
    {"name": "inactive_verbose", "argv": ["check", "is-active", "-v", "sway"], "env": DBUS,
     "script": {"session": {"units": [[], [["graphical-session.target", "x", "inactive"]]]}}},
]



MAY_DEFAULT = {"euid": 1000, "dbus": True, "session_id": "3", "parent": "-bash", "active": False, "fg_vt": 1,
               "vtnr": 1, "remote": False, "gst": True}
BOOM = "boom"
MAY_CASES = [
    ("root", [], {"euid": 0}), ("no_dbus", [], {"dbus": False}), ("not_login_shell", [], {"parent": "bash"}),
    ("not_login_shell_verbose", ["-v"], {"parent": "bash", "fg_vt": 2}), ("nologin", ["-i"], {"parent": "bash"}),
    ("all_pass", [], {}), ("all_pass_verbose", ["-v"], {}), ("active", [], {"active": True}),
    ("active_quiet", ["-q"], {"active": True}), ("fg_vt_none", [], {"fg_vt": None}), ("fg_vt_mismatch", [], {"fg_vt": 2}),
    ("allowed_list", ["1", "2"], {"fg_vt": 2, "vtnr": 2}),
    ("vt_checks_off", ["0"], {"fg_vt": None, "session_id": ""}), ("zero_plus_one", ["0", "1"], {}),
    ("session_vt_zero", [], {"vtnr": 0}), ("session_vt_mismatch", [], {"vtnr": 4}),
    ("no_session_id", ["-v"], {"session_id": ""}), ("remote", [], {"remote": True}), ("remote_allowed", ["-r"], {"remote": True}),
    ("gst_disabled", ["-g", "0"], {}), ("gst_not_reached", [], {"gst": False}), ("gst_quiet", ["-q", "-g", "5"], {"gst": False}),
    ("parent_error", [], {"parent": BOOM}), ("is_active_error", [], {"active": BOOM}), ("vtnr_error", [], {"vtnr": BOOM}),
    ("remote_error", [], {"remote": BOOM}), ("gst_error", [], {"gst": BOOM}),
]
ERROR_HEADERS = {"parent_error": "Could not determine parent process command!",
                 "is_active_error": "Could not check for active compositor!", "vtnr_error": "Could not get session VTNr!",
                 "remote_error": "Could not get session Remote attr!",
                 "gst_error": "Could not check if graphical.target is reached!"}


def run_may(m, name, args, overrides):
    facts = dict(MAY_DEFAULT, **overrides)
    proc = []

    def answer(v):
        if v == BOOM:
            raise RuntimeError(BOOM)
        return v

    real_open = open

    def fake_open(path, *a, **k):
        if str(path) == "/proc/4243/cmdline":
            return io.StringIO(answer(facts["parent"]))
        return real_open(path, *a, **k)

    class SysBus(Bus):
        def get_session_property(self, session_id, prop):
            return answer(facts["vtnr"] if prop == "VTNr" else facts["remote"])

    def fake_wait(unit, bus, timeout, states=None, quiet=False):
        proc.append(["graphical_target", timeout, quiet, states])
        return answer(facts["gst"])

    env = {"XDG_SESSION_ID": facts["session_id"]}
    if facts["dbus"]:
        env["DBUS_SESSION_BUS_ADDRESS"] = "unix:path=/x"
    patches = {"geteuid": (m.os, lambda: facts["euid"]), "open": (m, fake_open),
               "is_active": (m, lambda *a, **k: answer(facts["active"])), "get_fg_vt": (m, lambda: facts["fg_vt"]),
               "wait_for_unit": (m, fake_wait), "DbusInteractions": (m, lambda level: SysBus())}
    saved = {k: getattr(o, k, None) for k, (o, _) in patches.items()}
    old_env = dict(os.environ)
    for k, (o, v) in patches.items():
        setattr(o, k, v)
    m.os.getppid = lambda: 4243
    os.environ.update(env)
    if not facts["dbus"]:
        os.environ.pop("DBUS_SESSION_BUS_ADDRESS", None)
    sys.argv = ["uwsm", "check", "may-start", *args]
    rec = {"name": name, "argv": ["check", "may-start", *args], "facts": facts, "exit": 0, "raises": None}
    try:
        with capture(False) as (out, err):
            try:
                m.main()
            except SystemExit as ex:
                rec["exit"] = ex.code or 0
            except Exception as ex:
                rec["exit"] = 1
                rec["raises"] = f"{type(ex).__name__}: {ex}"
    finally:
        for k, (o, _) in patches.items():
            if k == "open":
                del m.open
            else:
                setattr(o, k, saved[k])
        os.environ.clear()
        os.environ.update(old_env)
    rec.update(stdout=sorted(out.getvalue().splitlines()), stderr=sorted(err.getvalue().splitlines()), proc=proc)
    if name in ERROR_HEADERS:
        rec.update(exit=1, raises=None, stdout=[], deviation="D-037",
                   stderr=sorted(["Got errors while checking if may start compositor:", ERROR_HEADERS[name], BOOM]))
    return rec


def gen_may_start(m):
    return [run_may(m, *c) for c in MAY_CASES]


def main():
    args = cli()
    with upstream_main(args.upstream) as m:
        data = {"fg_vt": gen_fg_vt(m), "session_by_vt": gen_session_by_vt(m), "corpus": CORPUS,
                "base_env": BASE_ENV, "resolve": gen_resolve(m), "waitenv": gen_waitenv(m),
                "prepare": gen_prepare(m), "cleanup": gen_cleanup(m),
                "exec": gen_exec(m),
                "shorten": gen_shorten(), "select": gen_select(m),
                "start": gen_start(m), "stop": [run_main(m, c) for c in STOP_CASES],
                "finalize": gen_finalize(m), "is_active": [run_main(m, c) for c in IS_ACTIVE_CASES],
                "may_start": gen_may_start(m)}
    write_fixture("session", data)


if __name__ == "__main__":
    main()
