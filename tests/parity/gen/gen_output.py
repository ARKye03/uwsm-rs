#!/usr/bin/env python3
"""Generate tests/parity/fixtures/output.json. Usage: python3 -I tests/parity/gen/gen_output.py --upstream ../uwsm"""

import itertools
import sys
import syslog
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from upstream import capture, cli, notify_recorder, upstream_main, write_fixture  # noqa: E402

FUNCS = {
    "normal": lambda mi, msg: mi.print_normal(msg),
    "normal_end": lambda mi, msg: mi.print_normal(msg, end=""),
    "normal_stderr": lambda mi, msg: mi.print_normal(msg, file=sys.stderr),
    "ok": lambda mi, msg: mi.print_ok(msg),
    "warning": lambda mi, msg: mi.print_warning(msg),
    "error": lambda mi, msg: mi.print_error(msg),
    "warning_notify": lambda mi, msg: mi.print_warning(msg, notify=1),
    "error_notify": lambda mi, msg: mi.print_error(msg, notify=1),
}
NOSTD = [(False, False), (True, False), (True, True)]


def run(mi, func, msg, tty, log, prefix, nostdout, nowarn):
    mi.LogFlag.log, mi.LogFlag.prefix = log, prefix
    mi.NoStdOutFlag.nostdout, mi.NoStdOutFlag.nowarn = nostdout, nowarn
    logged = []
    orig = syslog.syslog
    syslog.syslog = lambda pri, m: logged.append([pri, m])
    try:
        with notify_recorder() as notes, capture(tty) as (out, err):
            FUNCS[func](mi, msg)
    finally:
        syslog.syslog = orig
        mi.LogFlag.log = mi.LogFlag.prefix = False
        mi.NoStdOutFlag.nostdout = mi.NoStdOutFlag.nowarn = False
    return {
        "func": func, "msg": msg, "tty": tty, "log": log, "prefix": prefix,
        "nostdout": nostdout, "nowarn": nowarn,
        "stdout": out.getvalue(), "stderr": err.getvalue(), "syslog": logged, "notify": notes,
    }


def main():
    args = cli()
    with upstream_main(args.upstream):
        from uwsm import misc as mi

        cases = []
        for func, msg, tty, log, prefix, (ns, nw) in itertools.product(
            FUNCS, ["hello", "a\nb"], [False, True], [False, True], [False, True], NOSTD
        ):
            if func == "normal_stderr" and log:
                # python raises TypeError (print got "file" twice); only app-daemon uses it, never with log on
                continue
            cases.append(run(mi, func, msg, tty, log, prefix, ns, nw))
        for func, msg in itertools.product(["normal", "ok"], ["", "tail\n", "cr\rsplit", " pad ", "x\x1cy"]):
            cases.append(run(mi, func, msg, False, True, True, False, False))
    write_fixture("output", cases)


if __name__ == "__main__":
    main()
