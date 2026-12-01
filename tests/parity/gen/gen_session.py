#!/usr/bin/env python3
"""Generate tests/parity/fixtures/session.json by driving python uwsm's session code.

Usage: python3 -I tests/parity/gen/gen_session.py --upstream ../uwsm
"""

import io
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import gen_units  # noqa: E402
from upstream import capture, cli, upstream_main, write_fixture  # noqa: E402


class Bus(gen_units.FakeBus):
    "gen_units.FakeBus plus the fields plan 5 needs."

    def __init__(self, script=None, calls=None):
        script = script or {}
        super().__init__(script, calls)
        self.vars_seq = [dict(v) for v in script.get("vars_seq", [])]
        self.unit_props = {(u, p): v for u, p, v in script.get("unit_props", [])}
        self.jobs = [[tuple(j) for j in js] for js in script.get("jobs", [[]])]
        self.sessions = [tuple(s) for s in script.get("sessions", [])]
        self.session_props = {(i, p): v for i, p, v in script.get("session_props", [])}

    def list_systemd_jobs(self):
        self.calls.append(["list_systemd_jobs"])
        out = []
        for j in self._pop(self.jobs):
            unit, jtype = j[0], j[1]
            path = j[2] if len(j) > 2 else ""
            out.append((0, unit, jtype, "", path, ""))
        return out

    def get_systemd_vars(self):
        self.calls.append(["get_systemd_vars"])
        if self.vars_seq:
            return dict(self._pop(self.vars_seq))
        return dict(self.systemd_vars)

    def get_unit_property(self, unit_id, unit_property, skip_generic=False):
        self.calls.append(["get_unit_property", unit_id, unit_property, skip_generic])
        if unit_id == "dbus.service" and unit_property == "Id":
            return self.dbus_unit_id
        if (unit_id, unit_property) in self.unit_props:
            return self.unit_props[(unit_id, unit_property)]
        raise RuntimeError("no such property")

    def list_login_sessions_ex(self):
        return [(i, uid, user, seat, leader, cls, tty, False, 0, "/") for i, uid, user, seat, leader, cls, tty in
                self.sessions]

    def get_session_property(self, session_id, prop):
        if (session_id, prop) in self.session_props:
            return self.session_props[(session_id, prop)]
        raise RuntimeError("no such property")


FG_VT = ["tty1\n", "tty12", " tty3 ", "ttyS0", "pts/1", "", "tty", {"error": "ENOENT"}]
S = lambda i, uid, user, cls: [i, uid, user, "seat0", 1, cls, "tty1"]
SESSION_BY_VT = [
    {"login": "u", "sessions": [S("c1", 1000, "u", "user"), S("c2", 1000, "u", "user")],
     "props": [["c1", "VTNr", 1], ["c2", "VTNr", 2]], "vtnr": 2},
    {"login": "u", "sessions": [S("g1", 1000, "u", "greeter"), S("c2", 1000, "u", "user")],
     "props": [["g1", "VTNr", 1], ["c2", "VTNr", 1]], "vtnr": 1},
    {"login": "u", "sessions": [S("o1", 1001, "other", "user"), S("c2", 1000, "u", "user")],
     "props": [["o1", "VTNr", 1], ["c2", "VTNr", 1]], "vtnr": 1},
    {"login": "u", "sessions": [S("c1", 1000, "u", "user")], "props": [["c1", "VTNr", 1]], "vtnr": 3},
    {"login": None, "sessions": [S("c1", 1000, "u", "user")], "props": [["c1", "VTNr", 1]], "vtnr": 1},
]


def gen_fg_vt(m):
    out = []
    for content in FG_VT:
        def fake_open(*a, **k):
            if isinstance(content, dict):
                raise FileNotFoundError(2, "No such file or directory", a[0])
            return io.StringIO(content)

        m.open = fake_open
        try:
            with capture(False) as (_, err):
                r = m.get_fg_vt()
        finally:
            del m.open
        out.append([content, r, err.getvalue()])
    return out


def gen_session_by_vt(m):
    out = []
    orig = m.os.getlogin
    for case in SESSION_BY_VT:
        bus = Bus({"sessions": case["sessions"], "session_props": case["props"]})

        def getlogin(login=case["login"]):
            if login is None:
                raise OSError(6, "No such device or address")
            return login

        m.os.getlogin = getlogin
        try:
            with capture(False) as (_, err):
                r = m.get_session_by_vt(case["vtnr"], bus_system=bus)
        finally:
            m.os.getlogin = orig
        out.append(dict(case, result=list(r) if r else None, stderr=err.getvalue()))
    return out


def main():
    args = cli()
    with upstream_main(args.upstream) as m:
        data = {"fg_vt": gen_fg_vt(m), "session_by_vt": gen_session_by_vt(m)}
    write_fixture("session", data)


if __name__ == "__main__":
    main()
