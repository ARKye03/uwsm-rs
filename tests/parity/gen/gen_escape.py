#!/usr/bin/env python3
"""Generate tests/parity/fixtures/escape.json. Usage: python3 -I tests/parity/gen/gen_escape.py --upstream ../uwsm"""

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from upstream import cli, upstream_main, write_fixture  # noqa: E402

INPUTS = ["", ".", ".hidden", "..double", "a.b", "sway", "Hyprland", "/usr/bin/sway", "foo-bar", "-lead",
          "with space", "a:b", "x@y", "%i", "\t\n", "UPPER_lower_123", "ünïcödé", "日本", "emoji 🎉", "a\\b"]


def main():
    args = cli()
    with upstream_main(args.upstream) as m:
        data = [{"s": s, "cesc": m.char2cesc(s), "start": m.simple_systemd_escape(s),
                 "nostart": m.simple_systemd_escape(s, start=False)} for s in INPUTS]
    write_fixture("escape", data)


if __name__ == "__main__":
    main()
