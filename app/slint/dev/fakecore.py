#!/usr/bin/env python3
"""A made-up core for `agentkeys-ask`, to see and check its window without the
app. Never shipped. Needs an X display with a window manager, xdotool and
ImageMagick (and xprop for `check`):

    fakecore.py shots PROGRAM OUTDIR     pictures of every state
    fakecore.py check PROGRAM            what a click or key may and may not do
"""

import datetime
import json
import os
import queue
import subprocess
import sys
import threading
import time

TITLE = "^agentkeys: an agent asks$"
PASSWORD = 'correct $horse "battery" wörd'
LONG = "a-very-long-name-that-goes-on-and-on-without-any-space-" * 3
DATA = json.dumps(
    {"title": "Checkout fails for guests", "body": "Steps:\n1. Add an item\n2. Pay as guest\n\n<img src=x onerror=alert(1)>", "labels": ["bug"]},
    indent=2,
)


def when(seconds):
    return (datetime.datetime.now(datetime.timezone.utc) + datetime.timedelta(seconds=seconds)).isoformat()


def question(kind="call", qid=1, **changes):
    base = {"id": qid, "role": "shop/builder", "client": "claude-code 3.1.0", "session": 1, "asked_at": when(0)}
    call = dict(
        base, kind="call", secret="github", summary="POST https://api.github.com/repos/me/shop/issues",
        data=DATA, data_cut=False, window_seconds=900, window_scope="change", expires_at=when(120), in_terminal=False,
    )
    rows = '{"rows":[' + '{"id":1,"note":"text"},' * 200
    kinds = {
        "call": {},
        "terminal": {"in_terminal": True},
        "read": {"summary": call["summary"] + "?state=open", "window_scope": "read", "data": "\n".join(f"label-{i}" for i in range(14))},
        "tiny": {"data": None},
        "cut": {"data": rows, "data_cut": True, "window_seconds": None, "window_scope": None},
        "long": {
            "role": f"{LONG}/{LONG}", "client": LONG, "secret": LONG, "data": LONG * 4, "data_cut": True,
            "in_terminal": True, "summary": f"DELETE https://{LONG}.example.com/{LONG}?q={LONG}",
        },
        "hostile": {
            "secret": "git**hub**<u>x</u>\nAllowed", "client": "[a](http://x) \u202eevil",
            "data": "user \u202egnp.exe\u200b\nאבג مرحبا 你好\n**bold** <b>x</b> &amp;\ncr\ronly\tTab\x1b[31m\U000e0041\nsame line" + " " * 300 + "AFTER-SPACES\n" + "z\u0301" * 40 + "\nEND",
        },
        # The most the core sends.
        "big": {"data": "\n".join('{"id":%04d,"note":"some text in a long body of data"},' % i for i in range(1180)) + "\nEND-OF-DATA"},
        "lines": {"data": "first\n" + "\n" * 65000 + "END-OF-DATA"},
        "oneline": {"data": "x" * 65000 + "END-OF-DATA"},
    }
    if kind == "unlock":
        return dict(base, kind="unlock", expires_at=when(120), **changes)
    if kind.startswith("role"):
        role = dict(
            base, kind="role", role="shop/reader", wanted="shop/deployer", expires_at=when(120),
            reason="The fix is merged. I need to deploy it and check the result.",
            grants={"github": {"read": "allow", "write": "off"}, "vercel": {"read": "allow", "write": "ask"}},
        )
        more = {
            "role": {},
            "role-none": {"grants": {}},
            "role-long": {
                "role": f"{LONG}/{LONG}", "wanted": f"{LONG}/{LONG}", "client": LONG, "reason": LONG * 4,
                "grants": {f"{LONG}{i}": {"read": "allow", "write": "ask"} for i in range(6)},
            },
            "role-hostile": {"client": "[a](http://x) \u202eevil", "reason": "**bold** <b>x</b>\u200b\nAllowed by you\x1b[31m"},
        }
        return {**role, **more[kind], **changes}
    if kind.startswith("access"):
        access = dict(
            base, kind="access", service="Vercel", reason="I need to read the build logs of the last deploy.",
            url="https://api.vercel.example.net", name=None, needs="read", auth=None, auth_name=None,
        )
        more = {
            # Another address than the one agentkeys knows.
            "access": {},
            "access-known": {"service": "Stripe (test mode)", "url": "https://api.stripe.com", "needs": "change",
                             "reason": "I need to create a test charge."},
            "access-unknown": {"service": "Acme Billing", "url": "https://api.acme.example/v1", "name": "acme-billing",
                               "needs": "change", "auth": "header", "auth_name": "x-acme-key",
                               "reason": "I need to list the open invoices."},
        }
        return {**access, **more[kind], **changes}
    return {**call, **kinds[kind], **changes}


class Core:
    def __init__(self, program, args=(), env=None, open_window=True, stderr=None):
        self.pending = []
        self.got = queue.Queue()
        self.sent = []
        self.proc = subprocess.Popen(
            [program, *args], stdin=subprocess.PIPE, stdout=subprocess.PIPE, env={**os.environ, **(env or {})},
            stderr=stderr,
        )
        self.lock = threading.Lock()
        self.send({"event": "hello"})
        threading.Thread(target=self.read, daemon=True).start()
        if open_window:
            self.open()

    def send(self, message):
        with self.lock:
            try:
                self.proc.stdin.write((json.dumps(message) + "\n").encode())
                self.proc.stdin.flush()
            except (BrokenPipeError, ValueError):
                pass

    def open(self):
        self.send({"event": "open", "window": "ask", "focus": False})

    def changed(self):
        self.send({"event": "changed"})

    def read(self):
        for line in self.proc.stdout:
            message = json.loads(line)
            cmd, args, rid = message["cmd"], message.get("args") or {}, message["id"]
            if cmd == "pending":
                self.send({"id": rid, "ok": self.pending})
                continue
            self.sent.append((cmd, args))
            self.got.put((cmd, args))
            if cmd == "answer":
                open_ = any(q["id"] == args["id"] for q in self.pending)
                self.pending = [q for q in self.pending if q["id"] != args["id"]]
                self.send({"id": rid, "ok": open_})
                self.changed()
            elif cmd == "unlock":
                time.sleep(0.4)
                if args["password"] == PASSWORD:
                    self.pending = [q for q in self.pending if q["kind"] != "unlock"] + [question("call", 9)]
                    self.send({"id": rid, "ok": None})
                    self.changed()
                else:
                    self.send({"id": rid, "err": "Wrong password"})
            else:
                self.send({"id": rid, "ok": None})

    def said(self, timeout=0.6):
        try:
            return self.got.get(timeout=timeout)
        except queue.Empty:
            return None

    def end(self):
        try:
            self.proc.stdin.close()
        except BrokenPipeError:
            pass
        try:
            return self.proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            return "still running"


def x(*args):
    return subprocess.run(["xdotool", *map(str, args)], capture_output=True, text=True).stdout.strip()


def window(wait=8.0):
    end = time.time() + wait
    while time.time() < end:
        found = x("search", "--onlyvisible", "--name", TITLE).split()
        if found:
            return found[-1]
        time.sleep(0.05)
    return None


def show(program, questions, args=(), env=None):
    core = Core(program, args, env, open_window=False)
    core.pending = questions
    core.open()
    w = window()
    assert w, "no window appeared"
    return core, w


def picture(w, path):
    subprocess.run(["import", "-window", w, path], check=True)


def forward(w):
    x("windowactivate", "--sync", w)


def shots(program, out):
    os.makedirs(out, exist_ok=True)
    states = {
        "call": ["call"], "terminal": ["terminal"], "read": ["read"], "tiny": ["tiny"], "cut": ["cut"],
        "long": ["long"], "hostile": ["hostile"], "more": ["call", "call", "call"], "access": ["access"],
        "unlock": ["unlock"], "role": ["role"], "role-none": ["role-none"], "role-long": ["role-long"],
        "role-hostile": ["role-hostile"],
    }
    for theme in ("light", "dark"):
        args = [f"--theme={theme}"]
        for name, kinds in states.items():
            core, w = show(program, [question(k, i + 1) for i, k in enumerate(kinds)], args)
            time.sleep(1.4)
            picture(w, f"{out}/{name}-{theme}.png")
            core.end()
        core, w = show(program, [question("unlock")], args)
        forward(w)
        time.sleep(0.5)
        x("type", "wrong one")
        x("key", "Return")
        time.sleep(1.2)
        picture(w, f"{out}/wrong-{theme}.png")
        core.end()
        for name in ("big", "lines", "oneline", "long", "hostile", "role-long"):
            core, w = show(program, [question(name)], args)
            forward(w)
            time.sleep(1.5)
            x("key", "End")
            time.sleep(1.5)
            picture(w, f"{out}/{name}-end-{theme}.png")
            core.end()
    for scale in ("1.5", "2"):
        for name in ("call", "big", "unlock"):
            core, w = show(program, [question(name)], ["--theme=light"], {"WINIT_X11_SCALE_FACTOR": scale})
            time.sleep(2)
            picture(w, f"{out}/scale{scale}-{name}.png")
            if name == "big":
                forward(w)
                x("key", "End")
                time.sleep(1.5)
                picture(w, f"{out}/scale{scale}-big-end.png")
            core.end()


# Where the buttons are in a call with a scope line of one line.
DENY, WINDOW, ONCE = (58, 506), (268, 506), (389, 506)
# The main button of an access request.
ADD = (399, 530)


def click(w, at):
    x("mousemove", "--window", w, *at)
    x("click", "1")


def check(program):
    failed = []

    def expect(what, got, want):
        ok = got == want
        print(("ok    " if ok else "FAIL  ") + what + ("" if ok else f": got {got!r}, want {want!r}"))
        if not ok:
            failed.append(what)

    once = lambda i: ("answer", {"id": i, "answer": "once"})
    other = subprocess.Popen(["display", "-title", "other", "-geometry", "300x300+850+50", "xc:gray"],
                             stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    time.sleep(1)
    front = x("search", "--name", "^other").split()[-1]

    def focus_kept(what, w):
        time.sleep(0.5)
        expect(f"{what}: the keyboard stays where it was", x("getactivewindow"), front)

    x("windowactivate", "--sync", front)
    core, w = show(program, [question("call", 1)])
    focus_kept("first window", w)
    props = subprocess.run(["xprop", "-id", w, "_NET_WM_STATE", "_NET_WM_DESKTOP"], capture_output=True, text=True).stdout
    expect("always on top", "_NET_WM_STATE_ABOVE" in props, True)
    time.sleep(1)
    forward(w)
    click(w, ONCE)
    expect("a click at once after the window came forward", core.said(), None)
    time.sleep(1.0)
    for key in ("Return", "space", "Escape"):
        x("key", key)
    expect("Enter, Space and Escape with nothing chosen", core.said(), None)
    click(w, ONCE)
    expect("Allow once after a moment", core.said(), once(1))
    time.sleep(0.5)
    expect("no question left: hidden at once", window(0.2), None)

    x("windowactivate", "--sync", front)
    core.pending = [question("call", 2)]
    core.changed()
    expect("a change alone opens nothing", window(1.0), None)
    core.open()
    w = window()
    focus_kept("second window", w)
    core.send({"event": "close", "window": "ask"})
    time.sleep(0.5)
    expect("close hides", window(0.2), None)
    x("windowactivate", "--sync", front)
    core.open()
    w = window()
    focus_kept("third window", w)
    expect("EOF ends it at once", core.end(), 0)

    core, w = show(program, [question("cut", 1, window_seconds=900, window_scope="change")])
    forward(w)
    time.sleep(1.3)
    click(w, ONCE)
    expect("long data, not scrolled", core.said(), None)
    x("mousemove", "--window", w, 200, 250)
    x("click", "--repeat", "3", "5")
    time.sleep(0.3)
    click(w, ONCE)
    expect("long data, scrolled a little", core.said(), None)
    x("key", "End")
    time.sleep(0.5)
    x("key", "Home")
    time.sleep(0.5)
    click(w, ONCE)
    expect("after the end was seen", core.said(), once(1))
    core.end()

    core, w = show(program, [question("big", 1)])
    forward(w)
    time.sleep(1.5)
    x("key", "Page_Down")
    click(w, ONCE)
    expect("64 KB, one page down", core.said(), None)
    x("key", "End")
    time.sleep(1.0)
    click(w, ONCE)
    expect("64 KB, at the end", core.said(), once(1))
    core.end()

    core, w = show(program, [question("call", 1)])
    forward(w)
    time.sleep(1.3)
    click(w, WINDOW)
    expect("Allow for 15 min", core.said(), ("answer", {"id": 1, "answer": "window"}))
    core.end()

    for answer, at in (("once", (370, 505)), ("always", (203, 505))):
        core, w = show(program, [question("role", 1)])
        forward(w)
        click(w, at)
        expect(f"a role, {answer}: at once", core.said(), None)
        time.sleep(1.0)
        click(w, at)
        expect(f"a role, {answer}: after a moment", core.said(), ("answer", {"id": 1, "answer": answer}))
        core.end()

    core, w = show(program, [question("call", 1), question("call", 2)])
    forward(w)
    time.sleep(1.3)
    click(w, ONCE)
    expect("first of two", core.said(), once(1))
    time.sleep(0.2)
    click(w, ONCE)
    expect("the next question is inert for a moment", core.said(), None)
    x("key", "Return")
    expect("and no button is chosen", core.said(), None)
    time.sleep(0.8)
    click(w, DENY)
    expect("Deny", core.said(), ("answer", {"id": 2, "answer": "deny"}))
    core.end()

    # Tab reaches each button.
    reached = []
    for n in range(1, 9):
        core, w = show(program, [question("tiny", 1)])
        forward(w)
        time.sleep(1.3)
        for _ in range(n):
            x("key", "Tab")
        x("key", "Return")
        said = core.said(0.3)
        if said and said[1]["answer"] not in reached:
            reached.append(said[1]["answer"])
        core.end()
    expect("Tab and Enter", reached, ["deny", "window", "once"])

    core, w = show(program, [question("access", 5)])
    forward(w)
    time.sleep(0.5)
    click(w, ADD)
    expect("Add secret asks for the main window with the request", core.said(), ("show_main", {"question": 5}))
    core.end()

    core, w = show(program, [question("unlock", 3)])
    focus_kept("unlock", w)
    forward(w)
    time.sleep(0.5)
    x("key", "Return")
    expect("an empty password is not sent", core.said(), None)
    x("type", "wrong")
    x("key", "Return")
    expect("a wrong password is sent once", core.said(), ("unlock", {"password": "wrong"}))
    time.sleep(1.0)
    x("type", PASSWORD)
    x("key", "Return")
    expect("the field is empty again and has the keyboard", core.said(), ("unlock", {"password": PASSWORD}))
    time.sleep(0.6)
    click(w, ONCE)
    expect("the call after unlocking is inert for a moment", core.said(0.2), None)
    time.sleep(1.0)
    click(w, ONCE)
    expect("then it can be allowed", core.said(), once(9))
    core.end()

    core, w = show(program, [question("call", 1)])
    forward(w)
    x("key", "alt+F4")
    try:
        code = core.proc.wait(timeout=3)
    except subprocess.TimeoutExpired:
        code = "still running"
    expect("closing the window ends it and answers nothing", (code, core.sent), (0, []))
    core.end()

    done = subprocess.run([program], stdin=subprocess.DEVNULL, capture_output=True, timeout=10)
    expect("not started by the core", done.returncode, 1)
    other.kill()
    print(f"{len(failed)} failed")
    return 1 if failed else 0


if __name__ == "__main__":
    if len(sys.argv) == 4 and sys.argv[1] == "shots":
        shots(sys.argv[2], sys.argv[3])
    elif len(sys.argv) == 3 and sys.argv[1] == "check":
        sys.exit(check(sys.argv[2]))
    else:
        sys.exit(__doc__)
