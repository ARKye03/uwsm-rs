#!/usr/bin/env python3
"""Generate tests/parity/fixtures/entries.json and src/entry/locale_alias.tsv.

Usage: python3 -I tests/parity/gen/gen_entries.py --upstream ../uwsm
"""

import encodings.aliases
import locale
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from upstream import cli, set_env, upstream_main, write_fixture  # noqa: E402

REPO = Path(__file__).resolve().parents[3]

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


def main():
    args = cli()
    with upstream_main(args.upstream):
        write_alias_tsv()
        data = gen_locale()
    write_fixture("entries", data)


if __name__ == "__main__":
    main()
