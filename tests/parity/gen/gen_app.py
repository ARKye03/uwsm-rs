#!/usr/bin/env python3
"""Generate tests/parity/fixtures/app.json. Usage: python3 -I tests/parity/gen/gen_app.py --upstream ../uwsm"""

import os
import sys
import tempfile
import warnings
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from upstream import build_tree, capture, cli, set_env, upstream_main, write_fixture  # noqa: E402

REPO = Path(__file__).resolve().parents[3]
BASE_ENV = {"PATH": "$ROOT/bin", "HOME": "$ROOT/home", "XDG_DATA_HOME": "$ROOT/home/.local/share",
            "XDG_DATA_DIRS": "$ROOT/usr/share", "XDG_CONFIG_HOME": "$ROOT/home/.config",
            "XDG_CONFIG_DIRS": "$ROOT/etc/xdg", "XDG_CACHE_HOME": "$ROOT/home/.cache"}
APPS = "home/.local/share/applications/"
TERM_KEYS = "Name=Term\nGenericName=Terminal\nExec=term\nCategories=System;TerminalEmulator;\n"


def x(path, mode=0o755):
    return {"path": path, "kind": "file", "content": "#!/bin/sh\n", "mode": mode}


def e(path, body):
    full = path if path.startswith(("elsewhere/", "usr/")) else APPS + path
    return {"path": full, "kind": "file", "content": "[Desktop Entry]\nType=Application\n" + body}


TREE = [x("bin/okbin"), x("bin/term"), x("bin/noexec", 0o644), {"path": "cwd/work", "kind": "dir"},
        {"path": "empty", "kind": "dir"},
        {"path": "home/.config/xdg-terminals.list", "kind": "file", "content": "term-plain.desktop\n"},
        e("plain.desktop", "Name=Plain\nGenericName=Gen\nExec=okbin %F\n"),
        e("same.desktop", "Name=Same\nGenericName=Same\nExec=okbin\n"),
        e("action.desktop", "Name=Act\nExec=okbin\nActions=new;\n\n[Desktop Action new]\nName=New\nExec=okbin --new\n"),
        e("sub/nested.desktop", "Name=Nested\nExec=okbin\n"),
        e("hidden.desktop", "Name=H\nExec=okbin\nHidden=true\n"),
        e("path.desktop", "Name=P\nExec=okbin\nPath=$ROOT/cwd/work\n"),
        e("badpath.desktop", "Name=P\nExec=okbin\nPath=$ROOT/nowhere\n"),
        e("url.desktop", "Name=U\nExec=okbin %u\n"),
        e("file.desktop", "Name=U\nExec=okbin %f\n"),
        e("term-app.desktop", "Name=TApp\nExec=okbin\nTerminal=true\n"),
        e("term-plain.desktop", TERM_KEYS),
        e("term-keys.desktop", TERM_KEYS + "TerminalArgExec=--\nTerminalArgAppId=--class=\nTerminalArgTitle=--title\n"
          "TerminalArgDir=--working-directory=\nTerminalArgHold=--hold\n"),
        e("term-x.desktop", TERM_KEYS + "X-TerminalArgExec=-x\nX-TerminalArgAppId=--app-id\nX-TerminalArgTitle=-T=\n"
          "X-TerminalArgDir=--cwd\nX-TerminalArgHold=-H\n"),
        e("term-noexecarg.desktop", TERM_KEYS + "ExecArg=\n"),
        e("term-default.desktop", TERM_KEYS),
        e("term-action.desktop", TERM_KEYS + "Actions=new;\n\n[Desktop Action new]\nName=New\nExec=term --new-window\n"),
        e("elsewhere/out.desktop", "Name=Out\nExec=okbin\n"),
        {"path": "elsewhere/noeq.desktop", "kind": "file", "content": "[Desktop Entry]\nType=Application\ngarbage\n"}]


def c(name, argv, env=None, **kw):
    return dict({"name": name, "argv": argv, "env": env or {}}, **kw)


DE_ENV = {"DESKTOP_ENTRY_ID": "foo.desktop", "DESKTOP_ENTRY_PATH": "rel/foo.desktop", "DESKTOP_ENTRY_NAME": "N",
          "DESKTOP_ENTRY_NAME_L": "NL", "DESKTOP_ENTRY_GENERICNAME": "G"}
BASIC = [
    c("plain", ["okbin", "a b"]), c("abs_path", ["$ROOT/bin/okbin"]), c("noexec_path", ["$ROOT/bin/noexec"]),
    c("not_found", ["nobin"]), c("slice_b", ["-s", "b", "okbin"]), c("slice_s", ["-s", "s", "okbin"]),
    c("slice_custom", ["-s", "my.slice", "okbin"]), c("slice_bad", ["-s", "x", "okbin"]),
    c("names", ["-a", "My App", "-d", "Desc", "okbin"]), c("unit_scope", ["-u", "my.scope", "okbin"]),
    c("unit_wrong_suffix", ["-u", "my.service", "okbin"]), c("unit_service", ["-t", "service", "-u", "my@x.service", "okbin"]),
    c("unit_255", ["-u", "a" * 249 + ".scope", "okbin"]), c("unit_256", ["-u", "a" * 250 + ".scope", "okbin"]),
    c("props", ["-p", "Restart=no", "-p", "A=b=c", "okbin"]), c("prop_bad", ["-p", "A=1", "-p", "B", "okbin"]),
    c("service_env", ["-t", "service", "okbin"], {"XDG_SEAT": "seat0", "XDG_VTNR": "1", "XDG_SESSION_ID": ""}),
    c("silent_out_inherit", ["-t", "service", "-S", "out", "okbin"]),
    c("silent_out_journal", ["-t", "service", "-S", "out", "okbin"], std_streams=["kmsg", "journal"]),
    c("silent_err", ["-t", "service", "-S", "err", "okbin"]), c("silent_both", ["-t", "service", "-S", "both", "okbin"]),
    c("scope_silent_both", ["-S", "both", "okbin"]), c("entry_env", ["okbin"], DE_ENV),
    c("entry_env_overridden", ["-a", "x", "-d", "y", "okbin"], DE_ENV), c("entry_env_empty_id", ["okbin"], {"DESKTOP_ENTRY_ID": ""}),
    c("xcd_multi", ["okbin"], {"XDG_CURRENT_DESKTOP": "sway:GNOME"}),
    c("xcd_leading_colon", ["okbin"], {"XDG_CURRENT_DESKTOP": ":sway"}),
    c("xcd_escape", ["okbin"], {"XDG_CURRENT_DESKTOP": "my-de.x"}), c("xcd_empty", ["okbin"], {"XDG_CURRENT_DESKTOP": ""}),
    c("trim_unicode", ["-a", "é" * 100, "okbin"], {"XDG_CURRENT_DESKTOP": "ü" * 80}),
    c("trim_service", ["-t", "service", "-a", "é" * 100, "okbin"], {"XDG_CURRENT_DESKTOP": "ü" * 80}),
    c("trim_desktop_plain", ["okbin"], {"XDG_CURRENT_DESKTOP": "a" * 120}),
    c("trim_desktop_escape", ["okbin"], {"XDG_CURRENT_DESKTOP": "a" * 104 + "é"}),
    c("trim_cmd", ["-a", "c" * 300, "okbin"]),
]
ENTRY = [
    c("entry_plain", ["plain.desktop", "/f1", "/f2"]), c("entry_same_generic", ["same.desktop"]),
    c("entry_action", ["action.desktop:new"]), c("entry_action_missing", ["action.desktop:nope"]),
    c("entry_nested", ["sub-nested.desktop"]), c("entry_by_path", ["$ROOT/" + APPS + "plain.desktop"]),
    c("entry_outside", ["$ROOT/elsewhere/out.desktop"]), c("entry_parse_fail", ["$ROOT/elsewhere/noeq.desktop"]),
    c("entry_missing", ["nope.desktop"]), c("entry_hidden", ["hidden.desktop"]), c("entry_workdir", ["path.desktop"]),
    c("entry_workdir_missing", ["badpath.desktop"]), c("entry_overrides", ["-a", "x", "-d", "y", "-u", "u.scope", "plain.desktop"]),
    c("multi_url", ["url.desktop", "http://h/p", "/b"]), c("multi_drop_unit", ["-u", "x.scope", "file.desktop", "/a", "/b"]),
    c("multi_service", ["-t", "service", "url.desktop", "/a", "/b"]),
    c("multi_entry_env", ["url.desktop", "/a", "/b"], {"DESKTOP_ENTRY_PATH": "/x/y.desktop"}),
]


def tl(content):
    return [{"path": "home/.config/xdg-terminals.list", "kind": "file", "content": content}]


OPTS = ["-T", "--app-id=foo", "--title=T", "--dir=/tmp", "--hold", "--print-x", "--", "okbin"]
TERMINAL = [
    c("term_only", ["-T"]), c("term_cmd", ["-T", "--", "okbin", "x"]), c("term_discard_e", ["-T", "--", "-e", "okbin"]),
    c("term_lone_e", ["-T", "--", "-e"]), c("term_double_dash", ["-T", "--", "--"]), c("term_names", ["-T", "-a", "n", "-d", "d"]),
    c("term_opts_plain", OPTS), c("term_opts_keys", OPTS, files=tl("term-keys.desktop\n")),
    c("term_opts_x", OPTS, files=tl("term-x.desktop\n")),
    c("term_execarg_empty", ["-T", "--", "okbin"], files=tl("term-noexecarg.desktop\n")),
    c("term_execarg_default", ["-T", "--", "--exec", "okbin"],
      files=tl("term-default.desktop\n/execarg_default:term-default.desktop:--exec\n")),
    c("term_action", ["-T"], files=tl("term-action.desktop:new\n")), c("term_entry_flag", ["term-app.desktop"]),
    c("term_service", ["-T", "-t", "service", "--", "okbin"]), c("term_instances", ["-T", "file.desktop", "/a", "/b"]),
    c("term_none", ["-T", "--", "okbin"], {"XDG_DATA_HOME": "$ROOT/empty", "XDG_DATA_DIRS": "$ROOT/empty"}),
]


class FakeDbus:
    def __init__(self, streams):
        self.streams = streams

    def get_systemd_properties(self, keys):
        return {"DefaultStandardOutput": self.streams[0], "DefaultStandardError": self.streams[1]}


def run_case(m, case, tree_override=None):
    with tempfile.TemporaryDirectory() as root:
        tree = tree_override or TREE
        build_tree(root, tree + case.get("files", []))
        env = {k: v.replace("$ROOT", root) for k, v in dict(BASE_ENV, **case["env"]).items()}
        set_env(env)
        os.chdir(os.path.join(root, "cwd"))
        for k in ("entry", "entry_id", "entry_action_id"):
            setattr(m.Terminal, k, None)
        m.Terminal.default_execargs = {}
        m.Terminal.neg_cache = {}
        orig = m.random_hex, m.DbusInteractions
        m.random_hex = lambda length=16: "deadbeef"[:length]
        m.DbusInteractions = lambda level: FakeDbus(case.get("std_streams", ["journal", "inherit"]))
        rel = lambda v: [rel(i) for i in v] if isinstance(v, list) else v.replace(root, "$ROOT")
        try:
            with capture(False) as (o, _):
                try:
                    argv = [a.replace("$ROOT", root) for a in case["argv"]]
                    p = m.Args(["app", *argv], exit_on_error=False).parsed
                    r = m.app(cmdline=p.cmdline, terminal=p.terminal, slice_name=p.slice_name,
                              app_unit_type=p.app_unit_type, app_name=p.app_name, unit_name=p.unit_name,
                              unit_description=p.unit_description, unit_properties=p.unit_properties,
                              return_cmdline=True, silent=p.silent)
                    result = {"instances": rel(r)} if r and isinstance(r[0], list) else {"args": rel(r)}
                except Exception as ex:
                    result = {"error": rel(str(ex))}
        finally:
            m.random_hex, m.DbusInteractions = orig
            os.chdir(REPO)
        return result, rel(o.getvalue())


def gen_group(m, group, cases):
    out = []
    for case in cases:
        result, stdout = run_case(m, case)
        row = dict(case, group=group, result=result, stdout=stdout)
        if case["name"] == "xcd_empty":
            row["raw_error"] = result.get("error")
            row["result"], row["stdout"] = run_case(m, dict(case, env={}))
            row["deviation"] = "D-039"
        if case["name"] == "multi_entry_env":
            row["result"], row["stdout"] = run_case(m, dict(case, env={}))
            row["deviation"] = "D-041"
        if case["name"] == "term_opts_keys":
            keys = [dict(t, content=t["content"].replace("\nTerminalArg", "\nX-TerminalArg"))
                    if t["path"].endswith("term-keys.desktop") else t for t in TREE]
            row["result"], row["stdout"] = run_case(m, case, tree_override=keys)
            row["deviation"] = "D-042"
        out.append(row)
    return out

DAEMON_REQS = [b"", b"\0ping", b"ping\0extra", b"\0bogus\0x", b"\0app\0okbin\0a b", b"\0app\0okbin\0it's\0$HOME\0\0*",
               b"\0app\0url.desktop\0/a\0/b", b"\0app\0nobin", b"\0app\0--bogus\0okbin", b"\0app\0-t\0bogus\0okbin",
               b"\0app\0-T\0--hold\0--title=x\0--\0okbin", b"\0app\0-t\0service\0-S\0out\0okbin",
               b"\0app\0okbin\0a\rb\r\nc", b"\0app\0okbin\0caf\xe9", b"\0stop"]


def reset_terminal(m):
    for k in ("entry", "entry_id", "entry_action_id"):
        setattr(m.Terminal, k, None)


def exec_reply(m, argv):
    """Reply the daemon sends for a parsed app request, built in this process."""
    import shlex

    reset_terminal(m)
    p = m.Args(["app", *argv], exit_on_error=False).parsed
    with capture(False):
        r = m.app(cmdline=p.cmdline, terminal=p.terminal, slice_name=p.slice_name, app_unit_type=p.app_unit_type,
                  app_name=p.app_name, unit_name=p.unit_name, unit_description=p.unit_description,
                  unit_properties=p.unit_properties, return_cmdline=True, silent=p.silent)
    return ("exec " + shlex.join(r) + "\n").encode("utf-8", "surrogateescape")


def gen_daemon(m):
    import threading
    import time

    with tempfile.TemporaryDirectory() as root:
        build_tree(root, TREE + tl("term-x.desktop\n") + [{"path": "run", "kind": "dir"}])
        os.chmod(os.path.join(root, "run"), 0o700)
        set_env({k: v.replace("$ROOT", root) for k, v in dict(BASE_ENV, XDG_RUNTIME_DIR="$ROOT/run").items()})
        os.chdir(os.path.join(root, "cwd"))
        reset_terminal(m)
        m.Terminal.default_execargs = {}
        m.Terminal.neg_cache = {}
        orig = m.random_hex, m.DbusInteractions
        m.random_hex = lambda length=16: "deadbeef"[:length]
        m.DbusInteractions = lambda level: FakeDbus(["journal", "inherit"])
        log = open(os.path.join(root, "daemon.log"), "wb")
        fin, fout = os.path.join(root, "run", "uwsm-app-daemon-in"), os.path.join(root, "run", "uwsm-app-daemon-out")

        def spawn():
            sys.stdout.flush()
            sys.stderr.flush()
            with warnings.catch_warnings():
                warnings.simplefilter("ignore", DeprecationWarning)
                pid = os.fork()
            if pid == 0:
                os.dup2(log.fileno(), 1)
                os.dup2(log.fileno(), 2)
                try:
                    m.app_daemon()
                except SystemExit as ex:
                    os._exit(ex.code or 0)
                except BaseException:
                    os._exit(1)
                os._exit(0)
            return pid

        rows = []
        try:
            pid = spawn()
            for req in DAEMON_REQS:
                while not (os.path.exists(fin) and os.path.exists(fout)):
                    time.sleep(0.01)
                with open(fin, "wb") as f:
                    f.write(req)
                box = {}

                def rd():
                    with open(fout, "rb") as f:
                        box["data"] = f.read()

                t = threading.Thread(target=rd)
                t.start()
                row = {"request": req.decode("latin-1")}
                deadline = None
                while t.is_alive():
                    t.join(0.05)
                    if deadline is None:
                        wpid, status = os.waitpid(pid, os.WNOHANG)
                        if wpid and os.waitstatus_to_exitcode(status) != 0:
                            row["restarted"] = True
                            pid = spawn()
                            deadline = time.monotonic() + 3
                    elif t.is_alive() and time.monotonic() > deadline:
                        os.close(os.open(fout, os.O_WRONLY | os.O_NONBLOCK))
                        t.join()
                        box["data"] = None
                data = box["data"]
                row["reply"] = None if data is None else data.decode("latin-1").replace(root, "$ROOT")
                if req == b"\0stop":
                    row["exit"] = os.waitstatus_to_exitcode(os.waitpid(pid, 0)[1])
                rows.append(row)
            deviations = {b"\0app\0--bogus\0okbin": ("D-044", b"error 'Invalid arguments: app --bogus okbin' 2\n"),
                          b"\0app\0-t\0service\0-S\0out\0okbin": ("D-045", ["-t", "service", "-S", "out", "okbin"]),
                          b"\0app\0okbin\0a\rb\r\nc": ("D-047", ["okbin", "a\rb\r\nc"]),
                          b"\0app\0okbin\0caf\xe9": ("D-040", ["okbin", os.fsdecode(b"caf\xe9")])}
            for row in rows:
                dev = deviations.get(row["request"].encode("latin-1"))
                if dev:
                    reply = dev[1] if isinstance(dev[1], bytes) else exec_reply(m, dev[1])
                    row["raw_reply"], row["deviation"] = row["reply"], dev[0]
                    row["reply"] = reply.decode("latin-1").replace(root, "$ROOT")
        finally:
            m.random_hex, m.DbusInteractions = orig
            os.chdir(REPO)
            log.close()
        return rows


def main():
    args = cli()
    with upstream_main(args.upstream) as m:
        cases = gen_group(m, "basic", BASIC) + gen_group(m, "entry", ENTRY) + gen_group(m, "terminal", TERMINAL)
        daemon = gen_daemon(m)
        set_env({})
    write_fixture("app", {"tree": TREE, "base_env": BASE_ENV, "cases": cases, "daemon": daemon})


if __name__ == "__main__":
    main()
