#!/usr/bin/env python3
"""Generate tests/parity/fixtures/validate.json. Usage: python3 -I tests/parity/gen/gen_validate.py --upstream ../uwsm"""

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from upstream import cli, upstream_main, write_fixture  # noqa: E402

INPUTS = {
    "wm_id": ["", "sway", "Hyprland", "a:b.c-d_e", "a b", "a/b", "a\n", "é", "-x"],
    "dn_colon": ["", "GNOME", "a:b", "a::b", ":a", "a:", "a b", "a:b:c", "a\n"],
    "entry_id": ["", "a.desktop", "_a.desktop", "-a.desktop", ".desktop", "a", "aXdesktop", "mydesktop",
                 "ab.desktop\n", "a b.desktop", "a.b-c.desktop", "a\ndesktop"],
    "action_id": ["", "new-window", "new_window", "a.b", "A1"],
    "unit_ext": ["", "a.service", "x@.service", "@.service", "a@b.service", "a b.service", "/a/../x.slice",
                 "a.service\n", "a.d/b.conf", "a.d/bXconf", "a.d/b/conf", "a@.d/b.conf", ".service", "a.target",
                 "a.socket", "a.scope", "a.timer", "a\\b.slice", "a.d/.conf", "a.d/b\nconf"],
    "sh_varname": ["", "_", "_X", "__", "A", "a1", "1A", "A-B", "A B", "Ä", "A\n"],
    "invalid_locale_key_error": ["Invalid key: Name[de]", "Invalid key: Name[de]\n", "Invalid key: Name[]",
                                 "Invalid key: [de]", "Invalid key: Näme[de]", "Invalid key: Name[a]b]",
                                 "Invalid key: Name[de]x", "Invalid key: Na me[de]", "xInvalid key: Name[de]",
                                 "Invalid key: Name[d\ne]"],
}


def main():
    args = cli()
    with upstream_main(args.upstream):
        from uwsm.misc import Val

        data = {"wm_id_pattern": Val.wm_id.pattern}
        for name, inputs in INPUTS.items():
            pat = getattr(Val, name)
            op = pat.match if name == "invalid_locale_key_error" else pat.search
            data[name] = [[s, op(s) is not None] for s in inputs]
    write_fixture("validate", data)


if __name__ == "__main__":
    main()
