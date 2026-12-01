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
            import xdg.Locale

            xdg.Locale.update()
    write_fixture("entries", data)


if __name__ == "__main__":
    main()
