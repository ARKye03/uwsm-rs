#!/usr/bin/env python3
"""Generate tests/parity/fixtures/units.json. Usage: python3 -I tests/parity/gen/gen_units.py --upstream ../uwsm"""

import shlex
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from upstream import capture, clean_env, cli, upstream_main, write_fixture  # noqa: E402

SHLEX = ["", "a", "a b", "it's", "%I", "-eD", "a:b", "ü", "$HOME", "a\nb", "@+=:,./-_", "~x", "*", "x=1", "a\\b", "'"]


def main():
    args = cli()
    with upstream_main(args.upstream) as m:
        data = {"shlex": [[s, shlex.quote(s)] for s in SHLEX]}
    write_fixture("units", data)


if __name__ == "__main__":
    main()
