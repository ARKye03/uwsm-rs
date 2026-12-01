#!/usr/bin/env python3
"""Generate tests/parity/fixtures/argv.json from python uwsm's argparse setup.

Dev-only. Usage: python3 -I tests/parity/gen/gen_argv.py --upstream ../uwsm
"""

import argparse
import contextlib
import json
import os
import shutil
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
PARITY = HERE.parent

PARAMS = """\
PROJECT_NAME = "uwsm"
PROJECT_VERSION = "0.28.0"
BIN_NAME = "uwsm"
BIN_PATH = "/usr/bin/uwsm"
SH_BIN = "sh"
WAITPID_BIN = "waitpid"
WHIPTAIL_BIN = "whiptail"
PKG_LIBEXEC_DIR = "/usr/libexec/uwsm"
"""


def apply_deviations(case, result):
    # D-001: python waitenv uses type=list, splitting each name into characters
    parsed = result.get("parsed", {})
    if parsed.get("aux_action") == "waitenv":
        parsed["env_names"] = ["".join(n) for n in parsed["env_names"]]
        case["deviation"] = "D-001"


def run_case(m, case):
    for key in [k for k in os.environ if k.startswith("UWSM_") or k == "DEBUG"]:
        del os.environ[key]
    os.environ.update(case["env"])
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
    ap = argparse.ArgumentParser()
    ap.add_argument("--upstream", required=True, type=Path)
    args = ap.parse_args()

    with tempfile.TemporaryDirectory() as tmp:
        pkg = Path(tmp) / "uwsm"
        pkg.mkdir()
        for src in (args.upstream / "uwsm").glob("*.py"):
            shutil.copy(src, pkg)
        (pkg / "params.py").write_text(PARAMS)
        sys.path.insert(0, tmp)
        import uwsm.main as m

        cases = json.loads((PARITY / "argv_cases.json").read_text())
        out = []
        for case in cases:
            result = run_case(m, case)
            apply_deviations(case, result)
            out.append({**case, **result})

    fixtures = PARITY / "fixtures" / "argv.json"
    fixtures.parent.mkdir(exist_ok=True)
    fixtures.write_text(json.dumps(out, indent=1, sort_keys=True) + "\n")
    print(f"wrote {len(out)} cases to {fixtures}")


if __name__ == "__main__":
    main()
