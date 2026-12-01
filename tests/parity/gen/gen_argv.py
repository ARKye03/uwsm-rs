#!/usr/bin/env python3
"""Generate tests/parity/fixtures/argv.json from python uwsm's argparse setup.

Dev-only. Usage: python3 -I tests/parity/gen/gen_argv.py --upstream ../uwsm
"""

import argparse
import contextlib
import json
import os
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from upstream import PARITY, clean_env, cli, upstream_main, write_fixture  # noqa: E402


def apply_deviations(case, result):
    # D-001: python waitenv uses type=list, splitting each name into characters
    parsed = result.get("parsed", {})
    if parsed.get("aux_action") == "waitenv":
        parsed["env_names"] = ["".join(n) for n in parsed["env_names"]]
        case["deviation"] = "D-001"


def run_case(m, case):
    clean_env(case["env"])
    with open(os.devnull, "w") as null, contextlib.redirect_stdout(null), contextlib.redirect_stderr(null):
        try:
            a = m.Args(custom_args=list(case["argv"]), exit_on_error=False)
        except SystemExit as e:
            return {"exit": e.code or 0}
        except argparse.ArgumentError:
            return {"exit": 2}
    return {
        "parsed": vars(a.parsed),
        "terminal_opts": list(m.Terminal.opts),
        "terminal_print_opts": list(m.Terminal.print_opts),
    }


def main():
    args = cli()
    with upstream_main(args.upstream) as m:
        cases = json.loads((PARITY / "argv_cases.json").read_text())
        out = []
        for case in cases:
            result = run_case(m, case)
            apply_deviations(case, result)
            out.append({**case, **result})
    write_fixture("argv", out)


if __name__ == "__main__":
    main()
