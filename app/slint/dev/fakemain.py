#!/usr/bin/env python3
"""A made-up core for `agentkeys-window`, to see its screens without the app.
Never shipped. Needs an X display with a window manager, xdotool and
ImageMagick:

    fakemain.py shots PROGRAM OUTDIR [NAME...]    pictures of the screens
"""

import json
import os
import sys
import time

from fakecore import LONG, PASSWORD, Core, question, when, x

SIZE = (980, 680)
BEARER = {"type": "bearer"}


def secrets():
    return [
        {"name": "github", "description": "Issues and pull requests", "base_url": "https://api.github.com", "send": BEARER},
        {"name": "cloudflare", "description": "DNS records of the shop", "project": "shop", "base_url": "https://api.cloudflare.com/client/v4", "paths": ["/zones/.*"], "always_ask": True, "send": BEARER},
        {"name": "linear", "has_value": False, "base_url": "https://api.linear.app", "send": {"type": "header", "name": "Authorization"}},
    ]


def roles():
    return [
        {"id": "shop/builder", "project": "shop", "name": "builder", "terminal": True, "grants": {"github": {"read": "allow", "write": "ask"}, "cloudflare": {"read": "ask", "write": "ask"}}},
        {"id": "shop/deployer", "project": "shop", "name": "deployer", "terminal": True, "grants": {"cloudflare": {"read": "allow", "write": "ask"}}},
        {"id": "shop/reader", "project": "shop", "name": "reader", "terminal": False, "also": ["builder"], "grants": {"github": {"read": "allow", "write": "off"}}},
        {"id": "blog/writer", "project": "blog", "name": "writer", "terminal": True, "grants": {}},
    ]


def session(sid, role, client, extra=()):
    return {"id": sid, "role": role, "client": client, "extra": list(extra), "opened_at": when(-3600), "used_at": when(-130)}


def sessions():
    return [
        session(7, "shop/reader", "claude-code 3.1.0", ["shop/deployer"]),
        session(8, "shop/reader", "codex 0.140.0"),
        session(9, "shop/builder", "claude-code 3.1.0", ["shop/deployer"]),
    ]


def events():
    def event(minutes, session, preset, summary, decision, answered_in=None):
        return {"created_at": when(-minutes * 60), "session": session, "client": "claude-code 3.1.0", "preset": preset,
                "summary": summary, "decision": decision, "answered_in": answered_in}

    api = "https://api.github.com/repos/me/shop"
    return [
        event(2, "shop/builder", "github", f"POST {api}/issues", "approved", "terminal"),
        event(5, "shop/builder", "github", f"POST {api}/pulls", "approved", "app"),
        event(7, "shop/builder", "github", f"DELETE {api}", "denied", "terminal"),
        event(9, "shop/builder", "cloudflare", "GET https://api.cloudflare.com/client/v4/zones", "windowed"),
        event(31, "shop/reader", "github", f"GET {api}/pulls", "auto"),
        event(64, "blog/writer", "github", "DELETE https://api.github.com/repos/me/blog", "refused"),
        event(120, "shop/builder", "github", f"PATCH {api}/issues/4", "timeout"),
        event(130, "shop/builder", "github", "GET https://example.com/search?q=中文 العربية עברית", "auto"),
    ]


class MainCore(Core):
    """`scene`: new, locked, empty, filled, long or problem."""

    def __init__(self, program, scene, args, outside=False, port=False, asks=(), form=False):
        self.scene, self.outside, self.port = scene, outside, port
        self.vault = scene if scene in ("new", "locked") else "unlocked"
        empty = scene in ("new", "empty")
        self.secrets, self.roles, self.events = ([], [], []) if empty else (secrets(), roles(), events())
        self.sessions = [] if empty else sessions()
        if scene == "long":
            self.secrets.append({"name": LONG, "description": LONG, "project": LONG, "base_url": f"https://{LONG}.example.com/{LONG}", "always_ask": True, "send": BEARER})
            self.roles.append({"id": f"{LONG}/{LONG}", "project": LONG, "name": LONG, "terminal": True,
                               "grants": {LONG: {"read": "allow", "write": "allow"}, "github": {"read": "ask", "write": "ask"}}})
            self.roles.append({"id": f"{LONG}/a{LONG}", "project": LONG, "name": f"a{LONG}", "terminal": True, "grants": {}})
            self.sessions = [session(i, f"{LONG}/a{LONG}", LONG, [f"{LONG}/{LONG}"]) for i in range(1, 4)]
            self.sessions += [session(20 + i, f"{LONG}/{LONG}", f"agent {i}") for i in range(20)]
            self.events.insert(0, {"created_at": when(0), "session": f"{LONG}/{LONG}", "client": LONG, "preset": LONG,
                                   "summary": f"GET https://{LONG}.example.com/{LONG}", "decision": "denied"})
        super().__init__(program, args, open_window=False)
        self.pending = [question(k, i + 1) for i, k in enumerate(asks)]
        # `form`: opened for the first question, as from the popup.
        self.send({"event": "open", "window": "main", "focus": True, **({"question": 1} if form else {})})

    def overview(self):
        unlocked = self.vault == "unlocked"
        return {
            "ready": self.scene != "problem",
            "problem": "The credential store did not answer." if self.scene == "problem" else None,
            "paused": False, "changed_outside": self.outside, "autostart": True,
            "url": "http://127.0.0.1:47321/mcp", "folder": "/home/you/.local/share/agentkeys", "version": "0.2.0",
            "vault": self.vault, "unlocked_until": when(86400) if unlocked else None, "unlock_minutes": 1440,
            "secrets": self.secrets if unlocked else [], "roles": self.roles if unlocked else [],
            "pending": [q for q in self.pending if unlocked or q["kind"] != "call"], "port_warning": self.port,
            "sessions": self.sessions if unlocked else [],
        }

    def read(self):
        for line in self.proc.stdout:
            message = json.loads(line)
            cmd, args, rid = message["cmd"], message.get("args") or {}, message["id"]
            ok, err = None, None
            if cmd == "overview":
                ok = self.overview()
            elif cmd == "activity":
                ok = self.events
            elif cmd == "unlock" and args["password"] != PASSWORD:
                err = "Wrong password"
            elif cmd == "create_vault":
                err = "This password is too easy to guess. Choose another one."
            elif cmd == "new_role_token":
                ok = "ak_51ded32b23fa7605c70c1ec76b022db285d6b62df85112bc"
            elif cmd == "accept_outside_change":
                self.outside = False
                ok = [r["id"] for r in self.roles]
            self.send({"id": rid, **({"err": err} if err else {"ok": ok})})


def window(wait=8.0):
    end = time.time() + wait
    while time.time() < end:
        found = x("search", "--onlyvisible", "--name", "^agentkeys$").split()
        if found:
            return found[-1]
        time.sleep(0.05)
    sys.exit("no window appeared")


# Where things are in a window of 980 x 680.
NAV = {"secrets": (90, 66), "roles": (90, 104), "activity": (90, 142), "settings": (90, 180)}


def click(w, at):
    x("mousemove", "--window", w, *at)
    x("click", "1")
    time.sleep(0.5)


def keys(*names):
    for name in names:
        x("key", name)
        time.sleep(0.15)


SHOTS = {
    "01-first-start": ("new", {}, []),
    "02-locked": ("locked", {"asks": ["unlock"]}, []),
    "03-wrong-password": ("locked", {}, [("type", "not the password"), ("key", "Return")]),
    "03b-weak-password": ("new", {}, [("type", "passwordpassword"), ("key", "Tab"), ("type", "passwordpassword"), ("key", "Return")]),
    "04-reset-1": ("locked", {}, [("key", "Tab"), ("key", "Tab"), ("key", "Return")]),
    "05-reset-2": ("locked", {}, [("key", "Tab"), ("key", "Tab"), ("key", "Return"), ("key", "Tab"), ("key", "Return")]),
    "06-secrets-empty": ("empty", {}, []),
    "06b-roles-empty": ("empty", {}, [("click", NAV["roles"])]),
    "07-secrets": ("filled", {}, []),
    "08-secret-panel": ("filled", {}, [("click", (600, 213))]),
    "09-add-secret": ("filled", {}, [("click", (260, 109))]),
    "09b-advanced": ("filled", {}, [("click", (260, 109)), ("click", (556, 563))]),
    "10-roles": ("filled", {}, [("click", NAV["roles"])]),
    "11-role-panel": ("filled", {}, [("click", NAV["roles"]), ("click", (248, 236))]),
    "11b-reader-panel": ("filled", {}, [("click", NAV["roles"]), ("click", (248, 344))]),
    "11c-reader-panel-end": ("filled", {}, [("click", NAV["roles"]), ("click", (248, 344)), ("wheel", (700, 400))]),
    "12-connect": ("filled", {}, [("click", NAV["roles"]), ("click", (248, 219)), ("key", "Return"), ("click", (584, 76)), ("click", (572, 649))]),
    "13-activity": ("filled", {}, [("click", NAV["activity"])]),
    "14-settings": ("filled", {}, [("click", NAV["settings"])]),
    "15-notices": ("filled", {"outside": True, "asks": ["call", "access"]}, []),
    "15b-reconnect": ("filled", {"outside": True}, [("click", (330, 250))]),
    "15c-port": ("filled", {"port": True}, []),
    "15d-question": ("filled", {"asks": ["cut"]}, []),
    "16-long-secrets": ("long", {}, []),
    "17-long-panel": ("long", {}, [("click", (600, 213))]),
    "18-long-roles": ("long", {}, [("click", NAV["roles"])]),
    "19-long-activity": ("long", {}, [("click", NAV["activity"])]),
    "20-problem": ("problem", {}, []),
    "21-hostile": ("filled", {"asks": ["hostile"]}, []),
    "22-role-question": ("filled", {"asks": ["role"]}, []),
    "23-long-role-question": ("long", {"asks": ["role-long"]}, []),
    "25-wanted-known": ("filled", {"asks": ["access-known"], "form": True}, []),
    "25b-wanted-known-end": ("filled", {"asks": ["access-known"], "form": True}, [("wheel", (700, 400))]),
    "26-wanted-unknown": ("filled", {"asks": ["access-unknown"], "form": True}, []),
    "26b-wanted-unknown-end": ("filled", {"asks": ["access-unknown"], "form": True}, [("wheel", (700, 400))]),
    "27-wanted-foreign": ("filled", {"asks": ["access"], "form": True}, []),
    "27b-wanted-foreign-end": ("filled", {"asks": ["access"], "form": True}, [("wheel", (700, 400))]),
    "28-wanted-locked": ("locked", {"asks": ["access-known"], "form": True}, []),
    "24-long-role-panel-end": ("long", {}, [("click", NAV["roles"]), ("click", (248, 236)), ("wheel", (700, 400))]),
}


def shots(program, out, names):
    os.makedirs(out, exist_ok=True)
    for name in names or SHOTS:
        scene, options, steps = SHOTS[name]
        for theme in ("light", "dark"):
            core = MainCore(program, scene, [f"--theme={theme}"], **options)
            w = window()
            x("windowactivate", "--sync", w)
            time.sleep(1.0)
            for kind, what in steps:
                if kind == "click":
                    click(w, what)
                elif kind == "key":
                    keys(what)
                elif kind == "wheel":
                    # To the end of the panel.
                    x("mousemove", "--window", w, *what)
                    x("click", "--repeat", "80", "--delay", "10", "5")
                    time.sleep(0.5)
                else:
                    x("type", what)
                    time.sleep(0.2)
            x("mousemove", "1270", "800")
            time.sleep(1.2)
            os.system(f"import -window {w} '{out}/{name}-{theme}.png'")
            core.end()


if __name__ == "__main__":
    if len(sys.argv) >= 4 and sys.argv[1] == "shots":
        shots(sys.argv[2], sys.argv[3], sys.argv[4:])
    else:
        sys.exit(__doc__)
