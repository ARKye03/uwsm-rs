#!/usr/bin/env python3
"""Generate tests/parity/fixtures/misc.json. Usage: python3 -I tests/parity/gen/gen_misc.py --upstream ../uwsm"""

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from upstream import cli, upstream_main, write_fixture  # noqa: E402

BOOLS = ["", "0", "1", "00", "42", "007", "yes", "YES", "Yes", "y", "Y", "true", "True", "no", "n", "N",
         "false", "FALSE", "maybe", " 1", "-1", "1.0", "99999999999999999999999"]
SPLITS = [("", ":"), ("a", ":"), ("a:b", ":"), (":", ":"), ("a::b", ":"), ("a\0b", "\0"), ("", "\0")]
STRS = ["", " a  b ", "a\tb\nc", "x\x1cy", "x\x1fy", "a\xa0b", "a\u200bb", "a\x85b", "\x1c a \x1d"]


def safe(f, *a, **k):
    try:
        return f(*a, **k)
    except ValueError:
        return None


def clamp(v):
    return None if v is None else min(v, 2**64 - 1)


def main():
    args = cli()
    with upstream_main(args.upstream):
        from uwsm import misc

        data = {
            "str2bool": [[s, safe(misc.str2bool_plus, s)] for s in BOOLS],
            "str2bool_numeric": [[s, clamp(safe(misc.str2bool_plus, s, numeric=True))] for s in BOOLS],
            "sane_split": [[s, d, misc.sane_split(s, d)] for s, d in SPLITS],
            "split": [[s, s.split()] for s in STRS],
            "strip": [[s, s.strip()] for s in STRS],
        }
    write_fixture("misc", data)


if __name__ == "__main__":
    main()
