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
            import xdg.Locale

            xdg.Locale.update()
    write_fixture("entries", data)


if __name__ == "__main__":
    main()
