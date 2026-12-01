#!/usr/bin/env python3
"""Generate tests/parity/fixtures/units.json. Usage: python3 -I tests/parity/gen/gen_units.py --upstream ../uwsm"""

import os
import shlex
import sys
import tempfile
import types
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from upstream import capture, clean_env, cli, upstream_main, write_fixture  # noqa: E402

SHLEX = ["", "a", "a b", "it's", "%I", "-eD", "a:b", "ü", "$HOME", "a\nb", "@+=:,./-_", "~x", "*", "x=1", "a\\b", "'"]


PLAIN = {"cmdline": ["sway"], "cli_args": [], "id": "sway", "id_unit_string": "sway", "bin_name": "sway",
         "bin_id": "sway", "desktop_names": ["sway"], "cli_desktop_names": [], "cli_desktop_names_exclusive": False,
         "name": None, "cli_name": None, "description": None, "cli_description": None}
COMPS = {k: dict(PLAIN, **v) for k, v in {
    "plain": {},
    "full": {"cmdline": ["/usr/bin/sway", "-d"], "cli_args": ["-d"], "name": "Sway", "description": "tiling"},
    "exclusive": {"cli_desktop_names": ["a", "b"], "cli_desktop_names_exclusive": True, "desktop_names": ["a", "b"]},
    "names_differ": {"desktop_names": ["sway", "wlroots"], "name": "Sway", "cli_args": ["--unsupported-gpu"],
                     "cmdline": ["sway", "--unsupported-gpu"]},
    "description_only": {"name": "", "description": "tiling"},
    "quoting": {"cmdline": ["sway", "x y", "it's", "", "$HOME", "%h", "a\\b"],
                "cli_args": ["x y", "it's", "", "$HOME", "%h", "a\\b"]},
    "entry": {"id": "hyprland.desktop", "id_unit_string": "hyprland.desktop", "bin_name": "Hyprland",
              "bin_id": "Hyprland", "cmdline": ["Hyprland"], "desktop_names": ["Hyprland"], "name": "Hyprland",
              "description": "An intelligent dynamic tiling Wayland compositor"},
    "escaped_id": {"id": "my-wm", "id_unit_string": "my\\x2dwm", "bin_name": "my-wm", "bin_id": "my_wm",
                   "cmdline": ["my-wm"], "desktop_names": ["my-wm"]},
    "abs_no_args": {"cmdline": ["/opt/sway"]},
    "newline_arg": {"cmdline": ["/usr/bin/sway", "a\nb"], "cli_args": ["a\nb"]},
}.items()}
WAITENV = [None, "30", "45", "007", "0", "000", "-1", "abc", "", " 5", "99999999999999999999"]


def apply_comp(m, comp):
    for k, v in comp.items():
        setattr(m.CompGlobals, k, list(v) if isinstance(v, list) else v)


def timeout_env(value):
    clean_env({} if value is None else {"UWSM_WAIT_VARNAMES_TIMEOUT": value})


def record_ops(m, fn):
    ops = []
    orig = m.update_unit, m.remove_unit
    m.update_unit = lambda unit, data, rung="run": ops.append(["update", unit, data])
    m.remove_unit = lambda unit, rung="run": ops.append(["remove", unit])
    try:
        with capture(False) as (o, _):
            fn()
    finally:
        m.update_unit, m.remove_unit = orig
    return ops, o.getvalue()


def gen_ops(m):
    out = []
    for name, comp in COMPS.items():
        for t in [None, "45"]:
            apply_comp(m, comp)
            timeout_env(t)
            ops, stdout = record_ops(m, lambda: m.generate_dropins(rung="run"))
            case = {"comp": name, "timeout_env": t, "ops": ops, "stdout": stdout}
            if name == "newline_arg":
                for op in ops:
                    if op[0] == "update":
                        op[2] = op[2].replace("\n" + " " * 16, "\n")
                case["deviation"] = "D-022"
            out.append(case)
    clean_env({})
    ops, stdout = record_ops(m, lambda: m.generate_tweaks(rung="run"))
    out.append({"comp": None, "tweaks": True, "timeout_env": None, "ops": ops, "stdout": stdout})
    return out


def gen_waitenv(m):
    out = []
    for v in WAITENV:
        timeout_env(v)
        with capture(False) as (o, _):
            r = m.get_waitenv_timeout()
        out.append({"value": v, "result": min(r, 2**64 - 1), "stdout": o.getvalue()})
    clean_env({})
    return out


DEFAULT_INITIAL = {"run/systemd": None, "home/.config/systemd": None}


def build_initial(root, initial):
    for rel, content in sorted(initial.items()):
        p = Path(root) / rel
        if content is None:
            p.mkdir(parents=True, exist_ok=True)
        else:
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_bytes(content.encode())


def snapshot(root):
    out = {}
    for d, dirs, files in os.walk(root):
        for n in dirs:
            out[os.path.relpath(os.path.join(d, n), root)] = None
        for n in files:
            out[os.path.relpath(os.path.join(d, n), root)] = Path(d, n).read_bytes().decode()
    return dict(sorted(out.items()))


def run_tree(m, initial, steps, dry_run=False, runtime_empty=False, pre=None):
    with tempfile.TemporaryDirectory() as root:
        build_initial(root, initial)
        if pre:
            pre(root)
        run = "" if runtime_empty else os.path.join(root, "run")
        old_home = m.BaseDirectory.xdg_config_home
        m.BaseDirectory.xdg_config_home = os.path.join(root, "home/.config")
        if not hasattr(m.Args, "parsed") or m.Args.parsed is None:
            m.Args.parsed = types.SimpleNamespace()
        m.Args.parsed.dry_run = dry_run
        m.UnitsState.changed = False
        error = None
        try:
            with capture(False) as (o, _):
                try:
                    for s in steps:
                        env = {"XDG_RUNTIME_DIR": run}
                        if s.get("timeout_env"):
                            env["UWSM_WAIT_VARNAMES_TIMEOUT"] = s["timeout_env"]
                        clean_env(env)
                        if s["fn"] == "dropins":
                            apply_comp(m, COMPS[s["comp"]])
                            m.generate_dropins(rung=s["rung"])
                        elif s["fn"] == "tweaks":
                            m.generate_tweaks(rung=s["rung"])
                        else:
                            m.remove_units(only=s["only"], rung=s["rung"])
                except Exception as e:
                    error = str(e).replace(root, "$ROOT")
        finally:
            m.BaseDirectory.xdg_config_home = old_home
            clean_env({})
        return {"tree": snapshot(root), "stdout": o.getvalue().replace(root, "$ROOT"),
                "changed": m.UnitsState.changed, "error": error}


def step(fn, rung, comp=None, only=None, timeout_env=None):
    s = {"fn": fn, "rung": rung}
    if fn == "dropins":
        s.update(comp=comp, timeout_env=timeout_env)
    if fn == "remove_units":
        s["only"] = only
    return s


def gen_trees(m):
    out = []

    def case(name, initial, steps, **kw):
        res = run_tree(m, initial, steps, kw.get("dry_run", False), kw.get("runtime_empty", False))
        row = {"name": name, "initial": initial, "dry_run": kw.get("dry_run", False),
               "runtime_empty": kw.get("runtime_empty", False), "steps": steps, **res}
        out.append(row)
        return row

    start = [step("dropins", "run", "plain"), step("tweaks", "run"), step("remove_units", "home")]
    c1 = case("start_plain", DEFAULT_INITIAL, start)
    case("rerun_unchanged", c1["tree"], start)
    run_tree1 = dict(DEFAULT_INITIAL, **{k: v for k, v in c1["tree"].items() if k.startswith("run")})
    c3 = case("start_full_home", run_tree1, [step("dropins", "home", "full", timeout_env="45"), step("tweaks", "home"),
                                            step("remove_units", "run")])
    case("update_changed_content", dict(DEFAULT_INITIAL, **{
        "run/systemd/user/wayland-wm@sway.service.d/50_custom.conf": "old\n"}), [step("dropins", "run", "names_differ")])
    case("dry_run_empty", DEFAULT_INITIAL, [step("dropins", "run", "full", timeout_env="45"), step("tweaks", "run")],
         dry_run=True)
    case("dry_run_existing", c3["tree"], [step("dropins", "home", "plain"), step("remove_units", "home", only=["tweaks"])],
         dry_run=True)
    t45 = "# injected by uwsm, do not edit\n[Unit]\nX-UWSMMark=generic\n[Service]\nTimeoutStartSec=45\n"
    case("timeout_back_to_default_keeps_user_file", dict(DEFAULT_INITIAL, **{
        "run/systemd/user/wayland-wm@.service.d/50_timeout.conf": t45,
        "run/systemd/user/wayland-session-waitenv.service.d/50_timeout.conf": t45,
        "run/systemd/user/wayland-wm@.service.d/override.conf": "[Service]\n"}), [step("dropins", "run", "plain")])
    case("tweaks_disabled", c1["tree"], [step("remove_units", "run", only=["tweaks"])])
    base = run_tree(m, DEFAULT_INITIAL, [step("dropins", "run", "full"), step("tweaks", "run")])["tree"]
    stop_tree = dict(base, **{"run/systemd/user/foo.service": "[Unit]\n  X-UWSMMark=custom  \n",
                              "run/systemd/user/bar.service": "[Unit]\nDescription=no mark\n",
                              "run/systemd/user/crlf.service": "[Unit]\r\nX-UWSMMark=x\r\n"})
    case("stop_remove_all", stop_tree, [step("remove_units", "run")])
    case("stop_remove_marks", stop_tree, [step("remove_units", "run", only=[" tweaks ", "sway"])])
    case("stop_remove_empty_mark", stop_tree, [step("remove_units", "run", only=[""])])
    case("backup_file_aborts", dict(DEFAULT_INITIAL, **{
        "run/systemd/user/wayland-wm@sway.service.d/50_custom.conf~": "[Unit]\nX-UWSMMark=sway\n"}),
         [step("remove_units", "run")])
    case("empty_runtime_dir", DEFAULT_INITIAL, [step("dropins", "run", "full")], runtime_empty=True)
    no_sd = {"run/systemd": None, "home/.config": None}
    row = case("home_without_systemd_dir", no_sd, [step("dropins", "home", "full")])
    dev = run_tree(m, no_sd, row["steps"], pre=lambda r: os.makedirs(os.path.join(r, "home/.config/systemd")))
    row.update(dev)
    row["deviation"] = "D-023"
    case("escaped_id_unit", dict(DEFAULT_INITIAL, **{
        "run/systemd/user/wayland-wm@my\\x2dwm.service.d/50_custom.conf": "[Unit]\nX-UWSMMark=my-wm\n"}),
         [step("remove_units", "run", only=["my-wm"])])
    return out


class FakeBus:
    "Scripted stand-in for DbusInteractions('session'); plan 5's gen_session.py subclasses it."

    def __init__(self, script=None, calls=None):
        script = script or {}
        self.units = [list(u) for u in script.get("units", [[]])]
        self.jobs = [list(j) for j in script.get("jobs", [[]])]
        self.systemd_vars = dict(script.get("systemd_vars", {}))
        self.dbus_unit_id = script.get("dbus_unit_id", "dbus-broker.service")
        self.stop_job = script.get("stop_job", "")
        self.calls = [] if calls is None else calls

    @staticmethod
    def _pop(q):
        return q.pop(0) if len(q) > 1 else (q[0] if q else [])

    def list_units_by_patterns(self, states, patterns):
        self.calls.append(["list_units_by_patterns", list(states), list(patterns)])
        return [(n, d, "", s, "", "", "", 0, "", "") for n, d, s in self._pop(self.units)]

    def list_systemd_jobs(self):
        self.calls.append(["list_systemd_jobs"])
        return [(0, u, t, "", "", "") for u, t in self._pop(self.jobs)]

    def reload_systemd(self):
        self.calls.append(["reload_systemd"])
        return None

    def get_systemd_vars(self):
        self.calls.append(["get_systemd_vars"])
        return dict(self.systemd_vars)

    def set_systemd_vars(self, vars_dict):
        self.calls.append(["set_systemd_vars", dict(vars_dict)])

    def unset_systemd_vars(self, vars_list):
        self.calls.append(["unset_systemd_vars", sorted(vars_list)])

    def set_dbus_vars(self, vars_dict):
        self.calls.append(["set_dbus_vars", dict(vars_dict)])

    def get_unit_property(self, unit_id, unit_property, skip_generic=False):
        self.calls.append(["get_unit_property", unit_id, unit_property, skip_generic])
        return self.dbus_unit_id

    def stop_unit(self, unit, job_mode="fail"):
        self.calls.append(["stop_unit", unit, job_mode])
        return self.stop_job


def u(name, state, desc=None):
    return [name, desc if desc is not None else name.split(".")[0], state]


ACT = u("wayland-wm@sway.service", "active")
BUS_CASES = [
    {"name": "reload_dry", "fn": "reload", "args": {}, "dry_run": True},
    {"name": "reload", "fn": "reload", "args": {}},
    {"name": "set_verbose", "fn": "set", "args": {"vars": {"A": "1", "B": "3", "C": "4"}, "dbus_only": False, "verbose": True},
     "script": {"systemd_vars": {"A": "1", "B": "2"}}},
    {"name": "set_quiet", "fn": "set", "args": {"vars": {"A": "1", "B": "3", "C": "4"}, "dbus_only": False, "verbose": False},
     "script": {"systemd_vars": {"A": "1", "B": "2"}}},
    {"name": "set_all_already", "fn": "set", "args": {"vars": {"A": "1"}, "dbus_only": False, "verbose": False},
     "script": {"systemd_vars": {"A": "1", "B": "2"}}},
    {"name": "set_empty", "fn": "set", "args": {"vars": {}, "dbus_only": False, "verbose": True}},
    {"name": "set_dbus_daemon", "fn": "set", "args": {"vars": {"A": "1"}, "dbus_only": False, "verbose": True},
     "script": {"dbus_unit_id": "dbus.service"}},
    {"name": "set_dbus_only", "fn": "set", "args": {"vars": {"A": "1"}, "dbus_only": True, "verbose": True},
     "script": {"dbus_unit_id": "dbus.service"}},
    {"name": "unset_broker", "fn": "unset", "args": {"names": ["A", "B"]}},
    {"name": "unset_dbus_daemon", "fn": "unset", "args": {"names": ["A", "B"]}, "script": {"dbus_unit_id": "dbus.service"}},
    {"name": "wait_already_active", "fn": "wait", "args": {"unit": "wayland-wm@sway.service", "timeout": 10,
     "states": ["active"], "quiet": False}, "script": {"units": [[ACT]]}},
    {"name": "wait_timeout_zero", "fn": "wait", "args": {"unit": "wayland-wm@sway.service", "timeout": 0,
     "states": ["active"], "quiet": False}},
    {"name": "wait_queued_then_active", "fn": "wait", "args": {"unit": "wayland-wm@sway.service", "timeout": 12,
     "states": ["active"], "quiet": False},
     "script": {"units": [[], [ACT]], "jobs": [[["wayland-wm@sway.service", "start"]]] * 4 + [[]]}},
    {"name": "wait_countdown_timeout", "fn": "wait", "args": {"unit": "wayland-wm@sway.service", "timeout": 16,
     "states": ["active"], "quiet": False}, "script": {"units": [[]], "jobs": [[["wayland-wm@sway.service", "start"]]]}},
    {"name": "wait_not_queued", "fn": "wait", "args": {"unit": "wayland-wm@sway.service", "timeout": 10,
     "states": ["active"], "quiet": False}},
    {"name": "wait_quiet", "fn": "wait", "args": {"unit": "wayland-wm@sway.service", "timeout": 3,
     "states": ["active"], "quiet": True}, "script": {"units": [[]], "jobs": [[["wayland-wm@sway.service", "start"]]]}},
    {"name": "wait_negative_timeout", "fn": "wait", "args": {"unit": "wayland-wm@sway.service", "timeout": -1,
     "states": ["active"], "quiet": False}, "script": {"jobs": [[["wayland-wm@sway.service", "start"]]]}},
    {"name": "wait_bad_states", "fn": "wait", "args": {"unit": "x.service", "timeout": 1,
     "states": ["active", "inactive"], "quiet": False}},
    {"name": "wait_stop_job", "fn": "wait", "args": {"unit": "x.service", "timeout": 5, "states": ["inactive"],
     "quiet": False}, "script": {"units": [[], [u("x.service", "inactive")]],
                                  "jobs": [[["x.service", "start"], ["x.service", "stop"]], []]}},
    {"name": "active_wm_none", "fn": "active_wm", "args": {"active": True, "activating": True}},
    {"name": "active_wm_one", "fn": "active_wm", "args": {"active": True, "activating": True}, "script": {"units": [[ACT]]}},
    {"name": "active_wm_two", "fn": "active_wm", "args": {"active": True, "activating": True},
     "script": {"units": [[u("wayland-wm@a.service", "active"), u("wayland-wm@b.service", "active")]]}},
    {"name": "activating_only", "fn": "active_wm", "args": {"active": False, "activating": True},
     "script": {"units": [[u("wayland-wm@a.service", "activating")]]}},
    {"name": "is_active_generic_quiet", "fn": "is_active", "args": {"check_wm_id": "", "verbose": False, "verbose_active": False},
     "script": {"units": [[u("graphical-session.target", "active"), u("wayland-wm@sway.service", "inactive")]]}},
    {"name": "is_active_generic_verbose", "fn": "is_active", "args": {"check_wm_id": "", "verbose": True, "verbose_active": False},
     "script": {"units": [[u("graphical-session.target", "active"), u("wayland-wm@sway.service", "inactive")]]}},
    {"name": "is_active_verbose_active", "fn": "is_active", "args": {"check_wm_id": "", "verbose": False, "verbose_active": True},
     "script": {"units": [[u("graphical-session.target", "active"), u("wayland-wm@sway.service", "inactive")]]}},
    {"name": "is_active_activating", "fn": "is_active", "args": {"check_wm_id": "", "verbose": True, "verbose_active": False},
     "script": {"units": [[u("wayland-wm@sway.service", "activating")]]}},
    {"name": "is_active_wm_id_listing", "fn": "is_active", "args": {"check_wm_id": "foo-bar", "verbose": True, "verbose_active": False},
     "script": {"units": [[], [u("graphical-session-pre.target", "active"), u("wayland-wm@x.service", "inactive")]]}},
    {"name": "is_active_compositor_only_none", "fn": "is_active",
     "args": {"check_wm_id": "compositor-only", "verbose": True, "verbose_active": False}},
]
EXTRACT = ["", "wayland-wm@sway.service", "wayland-wm@foo\\x2dbar.service", "wayland-wm@\\xc3\\xa9.service",
           "wayland-wm@a\\x20b.service", "wayland-wm@hyprland.desktop.service"]
EXTRACT_DEV = ["", "sway", "foo-bar", "é", "a b", "hyprland.desktop"]


def run_bus_case(m, case):
    calls = []
    fake = FakeBus(case.get("script"), calls)
    orig = m.DbusInteractions, m.time.sleep
    m.DbusInteractions = lambda level: fake
    m.time.sleep = lambda s: calls.append(["sleep", float(s)])
    if not hasattr(m.Args, "parsed") or m.Args.parsed is None:
        m.Args.parsed = types.SimpleNamespace()
    m.Args.parsed.dry_run = case.get("dry_run", False)
    m.UnitsState.changed = True
    a = case["args"]
    result = error = None
    try:
        with capture(False) as (o, _):
            try:
                if case["fn"] == "reload":
                    m.reload_systemd()
                elif case["fn"] == "set":
                    m.set_systemd_vars(dict(a["vars"]), dbus_only=a["dbus_only"], verbose=a["verbose"])
                elif case["fn"] == "unset":
                    m.unset_systemd_vars(list(a["names"]))
                elif case["fn"] == "wait":
                    result = m.wait_for_unit(a["unit"], fake, a["timeout"], states=list(a["states"]), quiet=a["quiet"])
                elif case["fn"] == "active_wm":
                    result = m.get_active_wm_unit(active=a["active"], activating=a["activating"])
                else:
                    result = m.is_active(check_wm_id=a["check_wm_id"], verbose=a["verbose"],
                                         verbose_active=a["verbose_active"])
            except Exception as e:
                error = str(e)
    finally:
        m.DbusInteractions, m.time.sleep = orig
    row = {"name": case["name"], "fn": case["fn"], "args": a, "script": case.get("script", {}),
           "dry_run": case.get("dry_run", False), "result": result, "error": error, "stdout": o.getvalue(),
           "calls": calls, "changed": m.UnitsState.changed}
    if case["name"] == "active_wm_two":
        row.update(error=None, result="wayland-wm@a.service", deviation="D-025",
                   stdout="Got more than 1 active wayland-wm@*.service: wayland-wm@a.service, wayland-wm@b.service\n")
    return row


def gen_bus(m):
    return [run_bus_case(m, c) for c in BUS_CASES]


def gen_extract(m):
    return [[s, d, "D-024"] for s, d, py in ((s, d, m.extract_wm_id(s)) for s, d in zip(EXTRACT, EXTRACT_DEV))]


def main():
    args = cli()
    with upstream_main(args.upstream) as m:
        data = {"shlex": [[s, shlex.quote(s)] for s in SHLEX], "comps": COMPS, "ops": gen_ops(m),
                "waitenv_timeout": gen_waitenv(m), "trees": gen_trees(m), "bus": gen_bus(m),
                "extract_wm_id": gen_extract(m)}
    write_fixture("units", data)


if __name__ == "__main__":
    main()
