#!/usr/bin/env python3
"""Generate tests/parity/fixtures/units.json. Usage: python3 -I tests/parity/gen/gen_units.py --upstream ../uwsm"""

import shlex
import sys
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


def main():
    args = cli()
    with upstream_main(args.upstream) as m:
        data = {"shlex": [[s, shlex.quote(s)] for s in SHLEX], "comps": COMPS, "ops": gen_ops(m),
                "waitenv_timeout": gen_waitenv(m)}
    write_fixture("units", data)


if __name__ == "__main__":
    main()
