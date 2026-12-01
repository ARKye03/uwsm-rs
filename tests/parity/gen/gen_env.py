#!/usr/bin/env python3
"""Generate tests/parity/fixtures/env.json. Usage: python3 -I tests/parity/gen/gen_env.py --upstream ../uwsm"""

import os
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from upstream import capture, clean_env, cli, upstream_main, write_fixture  # noqa: E402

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


SAVE_CASES = [
    ({"A": "1", "B": "x=y", "C": ""}, "\0", None),
    ({"A": "1", "B": "x=y", "C": ""}, "\n", None),
    ({"1BAD": "x", "A": "1"}, "\0", None),
    ({}, "\0", None),
    ({"_": "x"}, "\0", None),
    ({}, "\0", "old"),
    ({"A": "multi\nline"}, "\n", None),
]
LOAD_CASES = [
    (None, False),
    ("A=1\0B=x=y\0C=", False),
    ("", False),
    ("A=1\0garbage\0B=2", False),
    ("1BAD=x\0A=1", False),
    ("1BAD=x\0garbage", False),
    ("A=x\ry\0B=1\r\n2", False),
    ("A=1", True),
    ("garbage", True),
]
APPEND_CASES = [
    ({}, None, ["B", "A", "A"], False, True),
    ({}, None, ["A"], False, False),
    ({}, "A\n", ["A", "C"], False, True),
    ({}, "A\n", ["A"], False, True),
    ({}, "A", ["B"], False, True),
    ({}, "A\r\n\n  B  \n1BAD\n", ["C"], False, True),
    ({}, None, ["SSH_AUTH_SOCK", "1X", "_", "D"], False, True),
    ({}, None, ["PATH", "FOO"], True, True),
    ({}, "<DIR>", ["A"], False, True),
    ({"UWSM_NEVER_CLEANUP_VARNAMES": "FOO"}, None, ["FOO", "BAR"], False, True),
    ({}, None, ["_", "SHELL"], False, True),
]


def runtime_case(fn):
    with tempfile.TemporaryDirectory() as tmp:
        clean_env({"XDG_RUNTIME_DIR": tmp})
        d = Path(tmp) / "uwsm"
        rel = lambda s: s.replace(tmp, "$RUNTIME") if isinstance(s, str) else s
        return fn(d, rel)


def gen_save(m, sets):
    out = []
    for env, sep, initial in SAVE_CASES:
        sets.restore()

        def run(d, rel):
            if initial is not None:
                d.mkdir(parents=True)
                (d / "env_test").write_text(initial)
            with capture(False) as (o, _):
                m.save_env("env_test", dict(env), sep)
            f = d / "env_test"
            return {"env": env, "separator": sep, "initial": initial,
                    "file": f.read_text() if f.exists() else None, "stdout": rel(o.getvalue())}

        out.append(runtime_case(run))
    return out


def gen_load(m, sets):
    out = []
    for content, delete in LOAD_CASES:
        sets.restore()

        def run(d, rel):
            f = d / "env_test"
            if content is not None:
                d.mkdir(parents=True)
                f.write_bytes(content.encode())
            with capture(False) as (o, _):
                env = m.load_env("env_test", delete=delete)
            case = {"content": content, "delete": delete, "env": env, "stdout": rel(o.getvalue()),
                    "exists_after": f.exists()}
            apply_deviations("load", case)
            return case

        out.append(runtime_case(run))
    return out


def gen_append(m, sets):
    out = []
    for env, initial, names, skip, create in APPEND_CASES:
        sets.restore()

        def run(d, rel):
            os.environ.update(env)
            f = d / "env_cleanup.list"
            if initial == "<DIR>":
                f.mkdir(parents=True)
            elif initial is not None:
                d.mkdir(parents=True)
                f.write_bytes(initial.encode())
            error = None
            with capture(False) as (o, _):
                try:
                    m.append_to_cleanup_file(list(names), skip_always_cleanup=skip, create=create)
                except OSError as e:
                    error = rel(str(e))
            final = f.read_bytes().decode() if f.is_file() else ("<DIR>" if f.is_dir() else None)
            return {"env": env, "initial": initial, "names": names, "skip": skip, "create": create,
                    "final": final, "stdout": rel(o.getvalue()), "error": error}

        out.append(runtime_case(run))
    sets.restore()
    return out


def apply_deviations(section, case):
    if section == "load" and case["content"] == "A=x\ry\0B=1\r\n2":
        case["env"] = {"A": "x\ry", "B": "1\r\n2"}
        case["deviation"] = "D-007"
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
        data = {"filter": gen_filter(m, sets), "update": gen_update(m, sets), "save": gen_save(m, sets),
                "load": gen_load(m, sets), "append": gen_append(m, sets)}
        clean_env({})
    write_fixture("env", data)


if __name__ == "__main__":
    main()
