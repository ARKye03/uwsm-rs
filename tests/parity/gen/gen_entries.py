#!/usr/bin/env python3
"""Generate tests/parity/fixtures/entries.json and src/entry/locale_alias.tsv.

Usage: python3 -I tests/parity/gen/gen_entries.py --upstream ../uwsm
"""

import encodings.aliases
import json
import locale
import os
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from upstream import build_tree, capture, cli, notify_recorder, set_env, upstream_main, write_fixture  # noqa: E402

REPO = Path(__file__).resolve().parents[3]
CORPUS = json.loads((Path(__file__).resolve().parent / "entries_corpus.json").read_text())
SPLIT_LIST = ["", ";", "a;", "a;;", "a;b", "a\\;b;c", "a|b", "a,b", "a\\,b", "a;b|c,d", "a|b,c", "\\;"]

NORMALIZE = ["de", "de_DE", "de_DE.UTF-8", "de_DE.utf8", "DE_de", "pt", "pt_BR", "sr@latin", "sr_RS@latin", "C",
             "POSIX", "C.UTF-8", "en_us.utf8", "de_DE@euro", "de_DE.utf8@euro", "de_DE.ISO-8859-1@euro",
             "fr_FR.latin1@euro", "ca_ES@valencia", "ca_ES.UTF-8@valencia", "xx_YY", "xx_YY.UTF-8@mod", "",
             "en_US:UTF-8", "zh_TW.Big5", "ja_JP.eucJP", "uz_UZ@cyrillic", "be_BY@latin", "nb_NO", "no"]
LANGS = [{}, {"LANGUAGE": "de_DE:de:en"}, {"LANGUAGE": "", "LANG": "pt_BR.UTF-8"}, {"LC_ALL": "C"},
         {"LC_MESSAGES": "sr@latin", "LANG": "en_US.UTF-8"}, {"LANGUAGE": "de::en"}, {"LANG": "de"}]


def write_alias_tsv():
    rows = []
    for table, data in (("a", locale.locale_alias), ("c", encodings.aliases.aliases),
                        ("e", locale.locale_encoding_alias)):
        rows += [f"{table}\t{k}\t{v}" for k, v in sorted(data.items())]
    path = REPO / "src" / "entry" / "locale_alias.tsv"
    path.parent.mkdir(exist_ok=True)
    path.write_text("\n".join(rows) + "\n")
    print(f"wrote {len(rows)} aliases to {path}")


def gen_locale():
    import xdg.Locale

    normalize = [[s, locale.normalize(s), xdg.Locale.expand_languages([s])] for s in NORMALIZE]
    langs = []
    for env in LANGS:
        set_env(env)
        langs.append({"env": env, "langs": list(xdg.Locale.langs)})
    set_env({})
    return {"normalize": normalize, "langs": langs}

EXPAND = ["", "plain", "a\\sb", "\\n\\t\\r\\\\", "\\x", "trail\\", "\\;", "ü\\s"]
TOKENIZE = ["", "a", "  a  b  ", "a\tb", "a\xa0b", "a\x1cb", '"a b"', '"a"b"c d"', '"un', 'a ""', '"\\$x"', '"\\\\"',
            '"a$"', '"a\x60"', "a$", "a'b", "a\\b", "a>b", "a<b", "~", "a|b", "a&b", "a;b", "a*b", "a?b", "#a",
            "(a)", "a\x60b", '"x\\y"']
PATH2URL = ["/abs/path", "/a b/ü", "/%41~x", "rel.txt", "~/x", "http://x", "HTTP://X", " http://x", "\thttp://x",
            "\x01http://x", "notes:1.txt", "1abc:x", "-a:b", "a+b.c-d:x", "c:\\win", "file:///x", "/?q#f", "/a;b",
            "http://[x", "//[x"]
ACTION_KEYS = [("actions", None), ("actions", "new-window"), ("actions", "private"), ("actions", "noexec"),
               ("actions", "missing"), ("actions", "bogus"), ("escapes", None), ("badquote", None), ("kde", "x"),
               ("kde", "x")]
GEN_EXECS = ["okbin %f", "okbin %F", "okbin %u", "okbin %U", "okbin --file=%f", "okbin --url=%u", "okbin %f %u",
             "okbin %F %f", "okbin x%F", "okbin x%U", "okbin %%f", "okbin a%f%u", "okbin %f%u",
             "okbin %d %D --n=%n %v %m %k", "okbin %c %i", "okbin %c %i|ic", "okbin %x 100%", "okbin",
             "okbin %i|ic|a"]
GEN_ARGS = [[], ["a"], ["/x/a b", "/x/ü"], ["http://h/p", "/abs"]]
SCHEME_CHARS = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789+-."
CWD = "/work"


def args_entry(n, spec):
    parts = spec.split("|")
    exec_, icon, action = parts[0], parts[1] if len(parts) > 1 else "", parts[2] if len(parts) > 2 else None
    text = f"[Desktop Entry]\nType=Application\nName=Args{n}\nExec={exec_}\n"
    if icon:
        text += f"Icon={icon}\n"
    if action:
        text += f"Actions={action};\n\n[Desktop Action {action}]\nName=Act\nExec=okbin -a %i\nIcon=ai\n"
    return {"path": f"corpus/args-{n}.desktop", "kind": "file", "content": text}, action


ARGS_ENTRIES = [args_entry(n, s) for n, s in enumerate(GEN_EXECS)]
CORPUS += [e for e, _ in ARGS_ENTRIES]


def has_scheme(s):
    s = s.lstrip("".join(chr(c) for c in range(0x21)))
    s = s.replace("\t", "").replace("\r", "").replace("\n", "")
    i = s.find(":")
    return i > 0 and s[0].isascii() and s[0].isalpha() and all(c in SCHEME_CHARS for c in s[:i])


def dev_path2url(arg):
    "D-013 (cwd for relative paths) and D-016 (no netloc check)"
    from urllib.parse import quote

    if has_scheme(arg):
        return arg
    return "file://" + quote(arg if arg.startswith("/") else CWD + "/" + arg)


def gen_expand(m):
    return [[s, m.entry_expand_str(s)] for s in EXPAND]


def gen_tokenize(m):
    out = []
    for s in TOKENIZE:
        try:
            out.append([s, {"ok": m.entry_tokenize_exec(s)}])
        except ValueError as e:
            out.append([s, {"error": str(e)}])
    return out


def gen_path2url(m):
    out = []
    for s in PATH2URL:
        try:
            row = [s, m.path2url(s)]
            if not has_scheme(s) and not s.startswith("/"):
                row = [s, dev_path2url(s), "D-013"]
        except ValueError:
            row = [s, dev_path2url(s), "D-016"]
        out.append(row)
    return out


def gen_action_keys(m, root):
    import tempfile as tf

    from xdg.DesktopEntry import DesktopEntry

    out = []
    entries = {}
    for name, action in ACTION_KEYS:
        path = os.path.join(root, f"corpus/{name}.desktop")
        entry = entries.setdefault(name, DesktopEntry(path))
        try:
            result = m.entry_action_keys(entry, action)
            result = {"name": result["Name"], "exec": result["Exec"], "icon": result["Icon"]}
        except ValueError as e:
            result = {"error": str(e).replace(root, "$ROOT")}
        case = {"file": f"corpus/{name}.desktop", "action": action, "result": result}
        if name == "kde":
            with tf.TemporaryDirectory() as d:
                p = os.path.join(d, "kde.desktop")
                with open(path) as src, open(p, "w") as dst:
                    dst.write(src.read().replace("[KDE Desktop Entry]", "[Desktop Entry]"))
                r = m.entry_action_keys(DesktopEntry(p), action)
            case["result"] = {"name": r["Name"], "exec": r["Exec"], "icon": r["Icon"]}
            case["deviation"] = "D-014"
        out.append(case)
    return out


def run_gen_args(m, root, path, args, action):
    from xdg.DesktopEntry import DesktopEntry

    try:
        cmd, out = m.gen_entry_args(DesktopEntry(path), list(args), entry_action=action)
    except RuntimeError as e:
        return {"error": str(e).replace(root, "$ROOT")}
    rel = lambda v: [rel(x) for x in v] if isinstance(v, list) else v.replace(root, "$ROOT")
    return {"cmd": cmd, "args": rel(out)}


def gen_gen_args(m, root):
    out = []
    for n, (entry, action) in enumerate(ARGS_ENTRIES):
        path = os.path.join(root, entry["path"])
        for args in GEN_ARGS:
            result = run_gen_args(m, root, path, args, action)
            case = {"file": entry["path"], "exec": GEN_EXECS[n], "action": action, "args": args, "result": result}
            orig = m.path2url
            m.path2url = dev_path2url
            try:
                dev = run_gen_args(m, root, path, args, action)
                leaked = len(args) > 1 and "args" in dev and any(
                    isinstance(x, str) and ("%f" in x or "%u" in x) for x in dev["args"])
                if leaked:
                    dev = {"cmd": dev["cmd"],
                           "args": [run_gen_args(m, root, path, [a], action)["args"] for a in args]}
            finally:
                m.path2url = orig
            if leaked:
                case["result"], case["deviation"] = dev, "D-012"
            elif dev != result:
                case["result"], case["deviation"] = dev, "D-013"
            out.append(case)
    return out


CTX_ENV = {"PATH": "$ROOT/bin", "HOME": "$ROOT/home", "XDG_DATA_HOME": "$ROOT/home/.local/share",
           "XDG_DATA_DIRS": "$ROOT/usr/share"}
MAINARGS = [None, "foo.desktop", "foo.desktop:new-window", "foo.desktop:", "foo.desktop:bad_action",
            "a.desktop:b.desktop:c", "-bad.desktop", "bad id.desktop", "$ROOT/usr/share/applications/sub/foo.desktop",
            "$ROOT/usr/share/applications/../applications/sub/foo.desktop", "$ROOT/elsewhere/bad id.desktop",
            "~/x.desktop", "sway", "okbin", "nobin", "$ROOT/bin/../bin/okbin", "./run.sh", "./noexec.sh",
            "./missing.sh", "x.desktop.bak", "foo.Desktop"]
ACTION_CHECKS = [("actions", a) for a in ("new-window", "private", "noexec", "missing", "bogus")] + [
    ("basic", "x"), ("kde", "x")]
SHOWIN_FILES = ["onlyshowin", "notshowin", "comma-showin", "basic"]
XCDS = ["", "GNOME", "sway:GNOME", "X-Foo", "Hyprland", "a::b", "sway"]


def ctx_env(root, extra=None):
    env = {k: v.replace("$ROOT", root) for k, v in CTX_ENV.items()}
    env.update(extra or {})
    set_env(env)
    os.chdir(os.path.join(root, "cwd"))


def sort_err_lines(msg):
    lines = msg.split("\n")
    head = [l for l in lines if not l.startswith("  err: ")]
    errs = sorted(l for l in lines if l.startswith("  err: "))
    return "\n".join(head + errs)


def gen_mainarg(m, root):
    ctx_env(root)
    rel = lambda s: s.replace(root, "$ROOT") if isinstance(s, str) else s
    out = []
    for arg in MAINARGS:
        a = arg.replace("$ROOT", root) if arg else arg
        case = {"arg": arg}
        with notify_recorder() as notes, capture(False) as (o, _):
            try:
                ma = m.MainArg(a)
                case["result"] = {k: rel(getattr(ma, k)) for k in ("entry_id", "entry_action", "executable", "path")}
                case["result"]["str"] = rel(str(ma))
                for check in ("check_path", "check_exec"):
                    try:
                        getattr(ma, check)()
                        case[check] = "ok"
                    except (ValueError, OSError) as e:
                        case[check] = rel(str(e))
            except ValueError as e:
                case["result"] = {"error": rel(str(e))}
        case["stdout"] = rel(o.getvalue())
        case["notify"] = [rel(n["body"]) for n in notes]
        out.append(case)
    return out


def check_one(m, root, f, action):
    from xdg.DesktopEntry import DesktopEntry

    try:
        m.check_entry_basic(DesktopEntry(os.path.join(root, f)), action)
        return "ok"
    except (RuntimeError, ValueError) as e:
        return {"error": sort_err_lines(str(e).replace(root, "$ROOT"))}


def gen_check_basic(m, root, parsed):
    ctx_env(root)
    out = []
    for f in parsed:
        case = {"file": f, "action": None, "result": check_one(m, root, f, None)}
        if f == "corpus/implements.desktop":
            case["result"], case["deviation"] = "ok", "D-017"
        if f == "corpus/keys.desktop":
            for line in ("\n  err: '[' is not a valid regex", "\n  err: Invalid key: Implements"):
                case["result"]["error"] = case["result"]["error"].replace(line, "")
            case["deviation"] = "D-011, D-017"
        out.append(case)
    for name, action in ACTION_CHECKS:
        f = f"corpus/{name}.desktop"
        out.append({"file": f, "action": action, "result": check_one(m, root, f, action)})
    return out


def gen_showin(m, root):
    from xdg.DesktopEntry import DesktopEntry

    out = []
    for name in SHOWIN_FILES:
        for xcd in XCDS:
            ctx_env(root, {"XDG_CURRENT_DESKTOP": xcd})
            f = f"corpus/{name}.desktop"
            try:
                m.check_entry_showin(DesktopEntry(os.path.join(root, f)))
                result = "ok"
            except RuntimeError as e:
                result = {"error": str(e).replace(root, "$ROOT")}
            out.append({"file": f, "xcd": xcd, "result": result})
    return out



def app_text(name, extra="", exec_="okbin"):
    return f"[Desktop Entry]\nType=Application\nName={name}\nExec={exec_}\n{extra}"


FIND_ENV = {"PATH": "$ROOT/bin", "HOME": "$ROOT/home", "XDG_DATA_HOME": "$ROOT/home/.local/share",
            "XDG_DATA_DIRS": "$ROOT/usr/share"}
BINS = [{"path": f"bin/{b}", "kind": "file", "content": "#!/bin/sh\n", "mode": 0o755} for b in ("okbin", "sway", "hypr")]
UA = "home/.local/share/applications/"
SA = "usr/share/applications/"
WS = "usr/share/wayland-sessions/"
FIND_CASES = [
    {"name": "main", "tree": BINS + [
        {"path": UA + "user.desktop", "kind": "file", "content": app_text("User")},
        {"path": UA + "dup.desktop", "kind": "file", "content": app_text("Dup", "Hidden=true\n")},
        {"path": UA + "sub/nested.desktop", "kind": "file", "content": app_text("Nested")},
        {"path": UA + "bad id.desktop", "kind": "file", "content": app_text("Bad")},
        {"path": UA + "notes.txt", "kind": "file", "content": "x"},
        {"path": UA + "0lead.desktop", "kind": "file", "content": app_text("Lead")},
        {"path": SA + "dup.desktop", "kind": "file", "content": app_text("Dup")},
        {"path": SA + "sys.desktop", "kind": "file",
         "content": app_text("Sys", "Actions=act;\n\n[Desktop Action act]\nName=Act\nExec=okbin -a\n")},
        {"path": SA + "sub-nested.desktop", "kind": "file", "content": app_text("SubNested")},
        {"path": SA + "broken.desktop", "kind": "symlink", "target": "$ROOT/nowhere"},
        {"path": SA + "unreadable.desktop", "kind": "file", "content": app_text("U"), "mode": 0},
        {"path": SA + "dir.desktop", "kind": "dir"},
        {"path": "extra/extra.desktop", "kind": "file", "content": app_text("Extra")},
        {"path": SA + "linked", "kind": "symlink", "target": "$ROOT/extra"},
        {"path": WS + "sway.desktop", "kind": "file", "content": app_text("Sway", "", "sway")},
        {"path": WS + "hypr.desktop", "kind": "file",
         "content": app_text("Hypr", "Actions=a;\n\n[Desktop Action a]\nName=A\nExec=hypr -a\n", "hypr")},
        {"path": WS + "hidden.desktop", "kind": "file", "content": app_text("H", "Hidden=true\n", "sway")},
        {"path": WS + "nobin.desktop", "kind": "file", "content": app_text("N", "", "nobin")},
        {"path": WS + "onlyx.desktop", "kind": "file", "content": app_text("O", "OnlyShowIn=X-None\n", "sway")},
    ], "by_ids": [("applications", i, a) for i, a in (
        ("dup.desktop", None), ("sys.desktop", None), ("sys.desktop", "act"), ("sys.desktop", "nope"),
        ("sub-nested.desktop", None), ("linked-extra.desktop", None), ("missing.desktop", None),
        ("unreadable.desktop", None), ("broken.desktop", None))] + [("wayland-sessions", "hypr.desktop", "a")]},
    {"name": "loop", "tree": BINS + [
        {"path": SA + "a.desktop", "kind": "file", "content": app_text("A")},
        {"path": SA + "loop", "kind": "symlink", "target": "."},
    ], "by_ids": []},
    {"name": "badexec", "tree": BINS + [
        {"path": WS + "sway.desktop", "kind": "file", "content": app_text("Sway", "", "sway")},
        {"path": WS + "bad.desktop", "kind": "file", "content": app_text("Bad", "", "sway a|b")},
    ], "by_ids": []},
]


def run_find(m, root, case):
    from xdg.DesktopEntry import DesktopEntry

    set_env({k: v.replace("$ROOT", root) for k, v in FIND_ENV.items()})
    rel = lambda s: s.replace(root, "$ROOT")
    out = {"list": sorted([i, rel(p)] for i, p in m.find_entries("applications"))}
    try:
        out["session"] = sorted(i for i, _ in m.find_entries("wayland-sessions", parser=m.entry_parser_session))
    except (RuntimeError, ValueError) as e:
        out["session"] = {"error": rel(str(e))}
    by_ids = []
    for subpath, eid, action in case["by_ids"]:
        try:
            r = m.find_entries(subpath, parser=m.entry_parser_by_ids,
                               parser_args={"match_entry_id": eid, "match_entry_action": action})
            result = {"filename": rel(r[0].getFileName())} if r else {"none": True}
        except (RuntimeError, ValueError) as e:
            result = {"error": sort_err_lines(rel(str(e)))}
        by_ids.append({"subpath": subpath, "id": eid, "action": action, "result": result})
    out["by_ids"] = by_ids
    return out


def gen_find(m):
    out = []
    for case in FIND_CASES:
        with tempfile.TemporaryDirectory() as root:
            build_tree(root, case["tree"])
            res = run_find(m, root, case)
        row = {"name": case["name"], "env": FIND_ENV, "tree": case["tree"], **res}
        if case["name"] == "loop":
            # D-021: a symlink back to an ancestor dir is not walked again
            row["list"] = [r for r in row["list"] if "/loop/" not in r[1]]
            row["deviation"] = "D-021"
        if case["name"] == "badexec":
            tree = [dict(e, content=app_text("Bad", "Hidden=true\n", "sway a|b")) if e["path"].endswith("bad.desktop")
                    else e for e in case["tree"]]
            with tempfile.TemporaryDirectory() as root:
                build_tree(root, tree)
                row["session"] = run_find(m, root, case)["session"]
            row["deviation"] = "D-019"
        out.append(row)
    set_env({})
    return out



NEG_READ = ["/a;1.5\n/b;1700000000.0\n", "/a;1.5\n\n", "/a;x\n", "/a;b;1\n", "/a;1.5", "/a ; 2\n"]
NEG_WRITE = [{"/a": 1.5, "/b": 1700000000.0, "/c": 1700000000.123456}, {}]
TERM_ENV = {"HOME": "$ROOT/home", "XDG_CONFIG_HOME": "$ROOT/home/.config", "XDG_CONFIG_DIRS": "$ROOT/etc/xdg",
            "XDG_DATA_HOME": "$ROOT/home/.local/share", "XDG_DATA_DIRS": "$ROOT/usr/share:$ROOT/home/other/share",
            "XDG_CACHE_HOME": "$ROOT/home/.cache", "PATH": "$ROOT/bin"}
HA = "home/.local/share/applications/"
CACHE = "home/.cache/uwsm-not-terminals"


def term(name, extra=""):
    return f"[Desktop Entry]\nType=Application\nName={name}\nExec=term\nCategories=System;TerminalEmulator;\n{extra}"


def tfile(path, content, **kw):
    return dict({"path": path, "kind": "file", "content": content}, **kw)


TBIN = [tfile("bin/term", "#!/bin/sh\n", mode=0o755)]
NOTTERM = tfile(HA + "notterm.desktop", app_text("NotTerm"))
TERM_A_SYS = tfile(SA + "term-a.desktop", term("A"))
TERM_CASES = [
    {"name": "search", "tree": [NOTTERM, TERM_A_SYS]},
    {"name": "explicit", "tree": [TERM_A_SYS, tfile(SA + "term-b.desktop", term(
        "B", "Actions=new-window;\n\n[Desktop Action new-window]\nName=NW\nExec=term --nw\n")),
        tfile("home/.config/xdg-terminals.list",
              "# c\n\nterm-b.desktop:new-window\nterm-a.desktop\n-term-c.desktop\n+term-a.desktop\n-term-a.desktop\n"
              "/execarg_default:term-a.desktop:--exec\n/execarg_default:term-a.desktop:-x\ngarbage line\n"
              "0bad.desktop\nx.desktop:bad_action\nterm-a.desktop\n")]},
    {"name": "explicit-fallthrough", "tree": [TERM_A_SYS, tfile(SA + "term-t.desktop", term("T", "TryExec=nobin\n")),
        tfile("home/.config/xdg-terminals.list", "gone.desktop\nterm-t.desktop\nterm-a.desktop\n")]},
    {"name": "exclude", "tree": [tfile(HA + "term-a.desktop", term("A")), tfile(SA + "term-z.desktop", term("Z")),
        tfile("home/.config/xdg-terminals.list", "-term-a.desktop\n")]},
    {"name": "desktop-list", "env": {"XDG_CURRENT_DESKTOP": "sway:GNOME"}, "tree": [
        tfile(SA + f"term-{x}.desktop", term(x)) for x in "shuo"] + [
        tfile("etc/xdg/sway-xdg-terminals.list", "term-s.desktop\n"),
        tfile("home/.config/xdg-terminals.list", "term-h.desktop\n"),
        tfile("usr/share/xdg-terminal-exec/xdg-terminals.list", "term-u.desktop\n"),
        tfile("home/other/share/xdg-terminal-exec/xdg-terminals.list", "term-o.desktop\n")]},
    {"name": "none", "tree": [NOTTERM]},
    {"name": "cache-hit", "tree": [tfile(HA + "term-a.desktop", term("A")), tfile(SA + "term-z.desktop", term("Z")),
        tfile(CACHE, f"$ROOT/{HA}term-a.desktop;1700000000.0\n")]},
    {"name": "cache-stale", "tree": [tfile(HA + "term-a.desktop", term("A")), tfile(SA + "term-z.desktop", term("Z")),
        tfile(CACHE, f"$ROOT/{HA}term-a.desktop;1.0\n")]},
    {"name": "showin", "tree": [tfile(HA + "term-a.desktop", term("A", "OnlyShowIn=X-Other;\n")),
        tfile(SA + "term-z.desktop", term("Z"))]},
    {"name": "crlf-bom", "tree": [TERM_A_SYS, tfile(SA + "term-x.desktop", term("X")),
        tfile("home/.config/xdg-terminals.list", "﻿term-x.desktop\r\nterm-a.desktop\r\n")]},
    {"name": "list-is-dir", "stdout_builtin": True, "tree": [TERM_A_SYS,
        {"path": "home/.config/xdg-terminals.list", "kind": "dir"}]},
    {"name": "broken-link", "tree": [TERM_A_SYS, {"path": HA + "dangling.desktop", "kind": "symlink",
                                                 "target": "$ROOT/nowhere"}]},
    {"name": "badexec", "tree": [TERM_A_SYS, tfile(HA + "term-q.desktop", term("Q").replace("Exec=term", "Exec=term a|b"))]},
]


def gen_neg_cache(m):
    reads, writes = [], []
    for content in NEG_READ:
        with tempfile.TemporaryDirectory() as root:
            set_env({"XDG_CACHE_HOME": root, "HOME": root})
            p = Path(root) / "uwsm-not-terminals"
            p.write_text(content)
            reads.append({"content": content, "result": m.read_neg_cache("not-terminals"), "exists_after": p.exists()})
    for data in NEG_WRITE:
        with tempfile.TemporaryDirectory() as root:
            set_env({"XDG_CACHE_HOME": root + "/sub", "HOME": root})
            m.write_neg_cache("not-terminals", data)
            p = Path(root) / "sub" / "uwsm-not-terminals"
            writes.append({"data": data, "content": p.read_text() if p.exists() else None})
    set_env({})
    return {"read": reads, "write": writes}


def run_terminal(m, root, case):
    env = {k: v.replace("$ROOT", root) for k, v in TERM_ENV.items()}
    env.update(case.get("env", {}))
    set_env(env)
    os.chdir(root)
    m.Terminal.default_execargs = {}
    m.Terminal.neg_cache = {}
    rel = lambda s: s.replace(root, "$ROOT")
    with notify_recorder(), capture(False) as (o, _):
        try:
            entry, eid, action = m.find_terminal_entry()
            result = {"entry_id": eid, "action": action, "filename": rel(entry.getFileName()),
                      "default_execargs": dict(m.Terminal.default_execargs)}
        except (RuntimeError, ValueError, OSError) as e:
            result = {"error": rel(str(e))}
    cache = Path(root) / CACHE
    lines = sorted(rel(l) for l in cache.read_text().splitlines()) if cache.exists() else None
    return {"result": result, "neg_cache": lines, "stdout": rel(o.getvalue())}


def gen_terminal(m):
    out = []
    for case in TERM_CASES:
        tree = TBIN + case["tree"]
        with tempfile.TemporaryDirectory() as root:
            build_tree(root, tree)
            res = run_terminal(m, root, case)
        row = {"name": case["name"], "env": dict(TERM_ENV, **case.get("env", {})), "tree": tree, **res}
        if case.get("stdout_builtin"):
            row["stdout_builtin"] = True
        dev_tree = None
        if case["name"] == "broken-link":
            dev_tree, row["deviation"] = [e for e in tree if e["kind"] != "symlink"], "D-020"
        if case["name"] == "badexec":
            dev_tree = [tfile(e["path"], e["content"].replace("Exec=term a|b", "Hidden=true\nExec=term a|b"))
                        if e["path"].endswith("term-q.desktop") else e for e in tree]
            row["deviation"] = "D-019"
        if dev_tree is not None:
            with tempfile.TemporaryDirectory() as root:
                build_tree(root, dev_tree)
                row.update(run_terminal(m, root, case))
        out.append(row)
    os.chdir(REPO)
    set_env({})
    return out


def corpus_files():
    return [e["path"] for e in CORPUS if e["path"].startswith("corpus/") and e["path"].endswith(".desktop")]


def entry_result(root, path, langs):
    import xdg.Locale
    from xdg.DesktopEntry import DesktopEntry
    from xdg.Exceptions import ParsingError

    xdg.Locale.langs = list(langs)
    rel = lambda s: s.replace(root, "$ROOT")
    try:
        e = DesktopEntry(path)
    except ParsingError as err:
        return {"error": rel(str(err))}
    return {
        "filename": rel(e.getFileName()),
        "default_group": e.defaultGroup,
        "groups": [[g, [[k, v] for k, v in keys.items()]] for g, keys in e.content.items()],
        "get": {
            "name": e.getName(), "generic_name": e.getGenericName(), "comment": e.getComment(),
            "icon": e.getIcon(), "exec": e.getExec(), "path": e.getPath(), "hidden": e.getHidden(),
            "terminal": e.getTerminal(), "actions": e.getActions(), "categories": e.getCategories(),
            "only_show_in": e.getOnlyShowIn(), "not_show_in": e.getNotShowIn(),
        },
    }


def gen_parse(root, langs_cases):
    out = []
    for f in corpus_files():
        out.append({"file": f, "langs": [], "result": entry_result(root, os.path.join(root, f), [])})
    for case in langs_cases:
        f = "corpus/localized.desktop"
        out.append({"file": f, "langs": case["langs"],
                    "result": entry_result(root, os.path.join(root, f), case["langs"])})
    return out


def gen_validate(root):
    import xdg.Locale
    from xdg.DesktopEntry import DesktopEntry
    from xdg.Exceptions import ParsingError, ValidationError

    xdg.Locale.langs = []
    out = []
    for f in corpus_files():
        try:
            e = DesktopEntry(os.path.join(root, f))
        except ParsingError:
            continue
        try:
            e.validate()
        except ValidationError:
            pass
        case = {"file": f, "errors": list(e.errors)}
        if f == "corpus/keys.desktop":
            case["errors"].remove("'[' is not a valid regex")
            case["deviation"] = "D-011"
        out.append(case)
    return out


def gen_split_list():
    from xdg.IniFile import IniFile

    return [[s, IniFile().getList(s)] for s in SPLIT_LIST]


def main():
    args = cli()
    with upstream_main(args.upstream):
        write_alias_tsv()
        data = gen_locale()
        with tempfile.TemporaryDirectory() as root:
            build_tree(root, CORPUS)
            data["corpus"] = CORPUS
            data["parse"] = gen_parse(root, data["langs"])
            data["split_list"] = gen_split_list()
            data["validate"] = gen_validate(root)
            import uwsm.main as m

            data["expand"] = gen_expand(m)
            data["tokenize"] = gen_tokenize(m)
            data["path2url"] = gen_path2url(m)
            data["action_keys"] = gen_action_keys(m, root)
            data["gen_args"] = gen_gen_args(m, root)
            data["ctx_env"] = CTX_ENV
            data["mainarg"] = gen_mainarg(m, root)
            data["check_basic"] = gen_check_basic(m, root, [c["file"] for c in data["validate"]])
            data["showin"] = gen_showin(m, root)
            data["find"] = gen_find(m)
            data["neg_cache"] = gen_neg_cache(m)
            data["terminal"] = gen_terminal(m)
            os.chdir(REPO)
            set_env({})
            import xdg.Locale

            xdg.Locale.update()
    write_fixture("entries", data)


if __name__ == "__main__":
    main()
