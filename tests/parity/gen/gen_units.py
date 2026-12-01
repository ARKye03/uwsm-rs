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


def main():
    args = cli()
    with upstream_main(args.upstream) as m:
        data = {"shlex": [[s, shlex.quote(s)] for s in SHLEX], "comps": COMPS, "ops": gen_ops(m),
                "waitenv_timeout": gen_waitenv(m), "trees": gen_trees(m)}
    write_fixture("units", data)


if __name__ == "__main__":
    main()
