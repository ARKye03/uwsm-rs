#!/usr/bin/env python3
"""Generate tests/parity/fixtures/env.json. Usage: python3 -I tests/parity/gen/gen_env.py --upstream ../uwsm"""

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from upstream import capture, cli, upstream_main, write_fixture  # noqa: E402

SETS = ["always_export", "never_export", "always_cleanup", "never_cleanup"]
FILTER_INPUTS = [
    ["A", "_", "SHELL", "PWD", "OLDWD", "OLDPWD", "1X", "a b", "_X", "X_1", ""],
    ["Z", "A", "Z"],
    [],
]
UPDATE_CASES = [
    [{}],
    [{"UWSM_ALWAYS_EXPORT_VARNAMES": "FOO +BAR -PATH"}],
    [{"UWSM_NEVER_EXPORT_VARNAMES": "\tA\x1cB  -TERM"}],
    [{"UWSM_ALWAYS_CLEANUP_VARNAMES": "X -X"}],
    [{"UWSM_NEVER_CLEANUP_VARNAMES": "-SSH_AUTH_SOCK -NOTTHERE"}],
    [{"UWSM_ALWAYS_EXPORT_VARNAMES": "-"}],
    [{"UWSM_ALWAYS_EXPORT_VARNAMES": "--X"}],
    [{"UWSM_ALWAYS_EXPORT_VARNAMES": "+-X"}],
    [{"UWSM_ALWAYS_EXPORT_VARNAMES": "FOO"}, {"UWSM_ALWAYS_EXPORT_VARNAMES": "FOO"}],
    [{"UWSM_ALWAYS_EXPORT_VARNAMES": "FOO"}, {"UWSM_ALWAYS_EXPORT_VARNAMES": "-FOO"}],
    [{"UWSM_NEVER_EXPORT_VARNAMES": "-XDG_SEAT"}],
]


class Sets:
    def __init__(self, m):
        self.m = m
        self.saved = {s: set(getattr(m.Varnames, s)) for s in SETS}

    def restore(self):
        for s, v in self.saved.items():
            setattr(self.m.Varnames, s, set(v))


def apply_deviations(section, case):
    if section == "filter" and "OLDPWD" in case["input"]:
        case["list"] = [v for v in case["list"] if v != "OLDPWD"]
        case["dict"] = [v for v in case["dict"] if v != "OLDPWD"]
        case["deviation"] = "D-005"


def gen_filter(m, sets):
    out = []
    for inp in FILTER_INPUTS:
        sets.restore()
        with capture(False) as (o, _):
            lst = m.filter_varnames(list(inp))
            dct = sorted(m.filter_varnames({k: "v" for k in sorted(set(inp))}))
        case = {"input": inp, "list": lst, "dict": dct, "stdout": o.getvalue()}
        apply_deviations("filter", case)
        out.append(case)
    return out


def gen_update(m, sets):
    out = []
    for calls in UPDATE_CASES:
        sets.restore()
        with capture(False) as (o, _):
            for env in calls:
                m.update_varnames_sets(env)
        out.append({"calls": calls, "sets": {s: sorted(getattr(m.Varnames, s)) for s in SETS},
                    "stdout": o.getvalue()})
    sets.restore()
    return out


def main():
    args = cli()
    with upstream_main(args.upstream) as m:
        sets = Sets(m)
        data = {"filter": gen_filter(m, sets), "update": gen_update(m, sets)}
    write_fixture("env", data)


if __name__ == "__main__":
    main()
