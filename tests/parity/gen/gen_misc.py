#!/usr/bin/env python3
"""Generate tests/parity/fixtures/misc.json. Usage: python3 -I tests/parity/gen/gen_misc.py --upstream ../uwsm"""

import os
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from upstream import cli, upstream_main, write_fixture  # noqa: E402

BOOLS = ["", "0", "1", "00", "42", "007", "yes", "YES", "Yes", "y", "Y", "true", "True", "no", "n", "N",
         "false", "FALSE", "maybe", " 1", "-1", "1.0", "99999999999999999999999"]
SPLITS = [("", ":"), ("a", ":"), ("a:b", ":"), (":", ":"), ("a::b", ":"), ("a\0b", "\0"), ("", "\0")]
STRS = ["", " a  b ", "a\tb\nc", "x\x1cy", "x\x1fy", "a\xa0b", "a\u200bb", "a\x85b", "\x1c a \x1d"]


NORMPATHS = ["", ".", "/", "//", "///", "//a", "a/./b", "a/../b", "../a", "/../a", "a/b/../../..", "a//b/", "./", "~/x",
             "/usr/bin/../bin/sway", "./bad id.desktop", "///a", "/..", "rel/x/..", "/run/user/1000/systemd/user",
             "wayland-wm@.service.d/50_timeout.conf", "x.d//y.conf"]
EXPANDS = [("~", "/home/u"), ("~/x", "/home/u/"), ("~/x", ""), ("~", ""), ("x~", "/h"), ("/a/~", "/h"), ("~root/x", "/h")]
RELPATHS = [("/a/b/c.desktop", "/a"), ("/a/b", "/a/b"), ("/x/y", "/a/b"), ("/a", "/a/b"), ("rel/x", "/"),
            ("/a/./b/../c", "/a")]


def expanduser(p, home):
    old = os.environ.get("HOME")
    os.environ["HOME"] = home
    try:
        out = os.path.expanduser(p)
    finally:
        if old is None:
            del os.environ["HOME"]
        else:
            os.environ["HOME"] = old
    row = [p, home, out]
    if p.startswith("~root"):
        row[2] = p  # D-010: ~user is not expanded
        row.append("D-010")
    return row


def relpaths():
    old = os.getcwd()
    os.chdir("/")
    try:
        return [[p, s, os.path.relpath(p, s)] for p, s in RELPATHS]
    finally:
        os.chdir(old)


FLOATS = ["0.2", " 1.5 ", "1_0", "1__0", "_1", "inf", "-Infinity", "NaN", "1e3", "", "abc", "0x10"]


def py_float(s):
    try:
        v = float(s)
    except ValueError:
        return None
    if v != v:
        return "nan"
    if v in (float("inf"), float("-inf")):
        return "inf" if v > 0 else "-inf"
    return v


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
            "normpath": [[p, os.path.normpath(p)] for p in NORMPATHS],
            "expanduser": [expanduser(p, h) for p, h in EXPANDS],
            "relpath": relpaths(),
            "float": [[s, py_float(s)] for s in FLOATS],
        }
    write_fixture("misc", data)


if __name__ == "__main__":
    main()
