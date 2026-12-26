#!/usr/bin/env python3
"""The question window on Wayland, against real compositors that need no
screen. Never shipped.

    wayland.py PROGRAM [SHOTDIR]

PROGRAM is a built `agentkeys-ask`. SHOTDIR gets a picture of what was checked.
Needs sway, foot, grim, wtype, wl-clipboard, weston, fonts-dejavu-core; for the
portal part also dbus-run-session, python3-dbus and python3-gi.
"""

import json
import os
import socket
import struct
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from fakecore import DENY, ONCE, PASSWORD, WINDOW, Core, question  # noqa: E402

# The window, and its close button.
WIDTH, HEIGHT = 460, 560
CLOSE = (427, 23)
FIELD = (230, 230)
# Below the unlock form, where there is nothing.
BLANK = (230, 450)
# The colour of the other window, to see what is in front.
GREEN = (0, 128, 0)

failed = []


def expect(what, got, want):
    ok = got == want
    print(("ok    " if ok else "FAIL  ") + what + ("" if ok else f": got {got!r}, want {want!r}"), flush=True)
    if not ok:
        failed.append(what)


class Pointer:
    """A virtual mouse and keyboard that stay, spoken to the compositor by
    hand. A real seat always has a keyboard with a keymap; `wtype` alone
    leaves it without one when it ends."""

    def __init__(self, path):
        self.sock = socket.socket(socket.AF_UNIX)
        self.sock.connect(path)
        self.send(1, 1, struct.pack("I", 2))  # wl_display.get_registry
        self.send(1, 0, struct.pack("I", 3))  # wl_display.sync
        found = {}
        data = b""
        while True:
            data += self.sock.recv(4096)
            done = False
            while len(data) >= 8:
                obj, word = struct.unpack("II", data[:8])
                size, op = word >> 16, word & 0xFFFF
                if len(data) < size:
                    break
                body, data = data[8:size], data[size:]
                if obj == 2 and op == 0:
                    name, length = struct.unpack("II", body[:8])
                    found[body[8 : 8 + length - 1].decode()] = name
                done |= obj == 3
            if done:
                break
        self.bind(found, "zwlr_virtual_pointer_manager_v1", 4)
        self.send(4, 0, struct.pack("II", 0, 5))  # create_virtual_pointer
        self.bind(found, "wl_seat", 6)
        self.bind(found, "zwp_virtual_keyboard_manager_v1", 7)
        self.send(7, 0, struct.pack("II", 6, 8))  # create_virtual_keyboard
        keymap = (b"xkb_keymap { xkb_keycodes { include \"evdev+aliases(qwerty)\" }; "
                  b"xkb_types { include \"complete\" }; xkb_compat { include \"complete\" }; "
                  b"xkb_symbols { include \"pc+us+inet(evdev)\" }; };\0")
        fd = os.memfd_create("keymap")
        os.write(fd, keymap)
        socket.send_fds(self.sock, [struct.pack("IIII", 8, 16 << 16, 1, len(keymap))], [fd])
        os.close(fd)
        self.width, self.height = 1280, 800
        self.tap()

    def bind(self, found, interface, new):
        text = interface.encode() + b"\0"
        padded = text + b"\0" * (-len(text) % 4)
        self.send(2, 0, struct.pack("II", found[interface], len(text)) + padded + struct.pack("II", 1, new))

    def tap(self):
        """A key that means nothing, so that this keyboard is the seat\x27s."""
        for state in (1, 0):
            self.send(8, 1, struct.pack("III", self.now(), 240, state))
        time.sleep(0.05)

    def send(self, obj, op, body):
        self.sock.sendall(struct.pack("II", obj, (8 + len(body)) << 16 | op) + body)

    def now(self):
        return int(time.monotonic() * 1000) & 0xFFFFFFFF

    def move(self, x, y):
        self.send(5, 1, struct.pack("IIIII", self.now(), int(x), int(y), self.width, self.height))
        self.send(5, 4, b"")
        time.sleep(0.1)

    def click(self, x, y):
        self.move(x, y)
        for state in (1, 0):
            self.send(5, 2, struct.pack("III", self.now(), 0x110, state))
            self.send(5, 4, b"")
            time.sleep(0.05)

    def wheel(self, notches):
        for _ in range(abs(notches)):
            way = 1 if notches > 0 else -1
            self.send(5, 5, struct.pack("I", 0))  # a wheel
            self.send(5, 7, struct.pack("IIii", self.now(), 0, way * 15 * 256, way))
            self.send(5, 4, b"")
            time.sleep(0.05)

    def touchpad(self, pixels):
        for _ in range(20):
            self.send(5, 5, struct.pack("I", 1))  # a finger
            self.send(5, 3, struct.pack("IIi", self.now(), 0, int(pixels / 20 * 256)))
            self.send(5, 4, b"")
            time.sleep(0.02)


class Sway:
    """A compositor of its own, with a mouse, a keyboard and another window."""

    def __init__(self, folder):
        self.folder = folder
        self.typed = os.path.join(folder, "typed")
        config = os.path.join(folder, "sway.conf")
        with open(config, "w") as f:
            f.write("output HEADLESS-1 resolution 1280x800 position 0 0\n"
                    "default_border none\nfocus_follows_mouse no\nxwayland disable\n")
        env = dict(os.environ, XDG_RUNTIME_DIR=folder, WLR_BACKENDS="headless",
                   WLR_LIBINPUT_NO_DEVICES="1", WLR_RENDERER="pixman")
        env.pop("WAYLAND_DISPLAY", None)
        env.pop("DISPLAY", None)
        self.log = open(os.path.join(folder, "sway.log"), "w")
        self.proc = subprocess.Popen(["sway", "-c", config], env=env, stdout=self.log, stderr=self.log)
        display = wait(lambda: next((n for n in os.listdir(folder)
                                     if n.startswith("wayland-") and not n.endswith(".lock")), None))
        ipc = wait(lambda: next((n for n in os.listdir(folder) if n.startswith("sway-ipc.")), None))
        self.env = dict(os.environ, XDG_RUNTIME_DIR=folder, WAYLAND_DISPLAY=display,
                        SWAYSOCK=os.path.join(folder, ipc))
        self.env.pop("DISPLAY", None)
        self.pointer = Pointer(os.path.join(folder, display))
        # Not `-o`: foot 1.11 (Ubuntu 22.04) leaves the colour out.
        look = os.path.join(folder, "foot.ini")
        with open(look, "w") as f:
            f.write("[colors]\nbackground=008000\n")
        self.other = subprocess.Popen(
            ["foot", "-c", look, "-F", "sh", "-c",
             f"stty raw -echo; exec cat >> {self.typed}"],
            env=self.env, stdout=self.log, stderr=self.log)
        wait(lambda: os.path.exists(self.typed))
        time.sleep(0.5)

    def msg(self, *args):
        subprocess.run(["swaymsg", *args], env=self.env, check=True, capture_output=True)
        time.sleep(0.4)

    def type(self, *args):
        subprocess.run(["wtype", *args], env=self.env, check=True)
        self.pointer.tap()
        time.sleep(0.3)

    def heard(self):
        """What the other window got since the last call."""
        time.sleep(0.2)
        with open(self.typed, "r+b") as f:
            text = f.read()
            f.seek(0)
            f.truncate()
        return text.decode(errors="replace")

    def shot(self, path, output="HEADLESS-1"):
        """A picture; `(width, height, pixel(x, y))` of it in real pixels."""
        ppm = subprocess.run(["grim", "-t", "ppm", "-o", output, "-"], env=self.env,
                             check=True, capture_output=True).stdout
        if path:
            subprocess.run(["grim", "-o", output, path], env=self.env, check=True)
        _, size, _, pixels = ppm.split(b"\n", 3)
        width, height = map(int, size.split())
        return width, height, lambda x, y: tuple(pixels[(y * width + x) * 3 :][:3])

    def end(self):
        for p in (self.other, self.proc):
            p.terminate()
            try:
                p.wait(timeout=5)
            except subprocess.TimeoutExpired:
                p.kill()


def wait(ready, seconds=10.0):
    end = time.time() + seconds
    while time.time() < end:
        found = ready()
        if found:
            return found
        time.sleep(0.05)
    raise TimeoutError("the compositor did not come up")


class Popup:
    """The program with its questions, on `sway`."""

    def __init__(self, sway, program, questions, args=(), env=None):
        self.sway = sway
        self.log = os.path.join(sway.folder, "popup.log")
        self.core = Core(program, args, dict(sway.env, WAYLAND_DEBUG="1", **(env or {})),
                         open_window=False, stderr=open(self.log, "w"))
        self.core.pending = questions
        self.core.open()
        wait(lambda: self.said_to_compositor("wl_surface@", ".commit()") and self.drawn())
        time.sleep(0.3)

    def debug(self):
        with open(self.log, errors="replace") as f:
            # Newer libwayland writes `wl_surface#3`.
            return f.read().replace("#", "@")

    def said_to_compositor(self, *parts):
        return any(all(p in line for p in parts) for line in self.debug().splitlines())

    def drawn(self):
        return self.said_to_compositor("wl_surface", ".attach(wl_buffer")

    def layer(self):
        return ".get_layer_surface(" in self.debug()

    def at(self, spot, output=(1280, 800), offset=0, height=HEIGHT):
        """Where a spot of the window is on screen."""
        return ((output[0] - WIDTH) // 2 + spot[0] + offset, (output[1] - height) // 2 + spot[1])

    def click(self, spot, **where):
        self.sway.pointer.click(*self.at(spot, **where))
        time.sleep(0.2)

    def end(self):
        return self.core.end()


def once(i):
    return ("answer", {"id": i, "answer": "once"})


def in_front(sway, shot=None, output="HEADLESS-1"):
    """Whether something covers the middle of the other window."""
    width, height, pixel = sway.shot(shot, output)
    return pixel(width // 2, height // 2) != GREEN and pixel(5, height - 5) == GREEN


def checks(program, shots):
    def shot(name):
        return os.path.join(shots, f"wayland-{name}.png") if shots else None

    folder = tempfile.mkdtemp()
    os.chmod(folder, 0o700)
    sway = Sway(folder)
    pointer = sway.pointer

    sway.type("before")
    expect("the other window has the keyboard", sway.heard(), "before")

    # A question: on top, without the keyboard.
    popup = Popup(sway, program, [question("call", 1)])
    expect("a layer surface", popup.layer(), True)
    expect("above a fullscreen window", in_front(sway, shot("call")), True)
    popup.click(ONCE)
    expect("a click at once", popup.core.said(), None)
    time.sleep(1.0)
    sway.type("typed elsewhere")
    sway.type("-k", "Return", "-k", "space", "-k", "Escape", "-k", "Tab", "-k", "Return")
    expect("keys go to the other window", sway.heard().startswith("typed elsewhere"), True)
    expect("and answer nothing", popup.core.said(), None)
    popup.click((200, 200))
    sway.type("after a click")
    expect("a click into a question takes no keyboard", sway.heard(), "after a click")
    popup.click(ONCE)
    expect("Allow once after a moment", popup.core.said(), once(1))
    time.sleep(0.5)
    expect("no question left: hidden", in_front(sway), False)

    popup.core.pending = [question("call", 2)]
    popup.core.open()
    time.sleep(1.5)
    popup.click(WINDOW)
    expect("Allow for 15 min, on a second surface", popup.core.said(), ("answer", {"id": 2, "answer": "window"}))
    popup.core.pending = [question("call", 3), question("call", 4)]
    popup.core.open()
    time.sleep(1.5)
    popup.click(ONCE)
    expect("first of two", popup.core.said(), once(3))
    popup.click(ONCE)
    expect("the next one is inert for a moment", popup.core.said(), None)
    time.sleep(0.8)
    popup.click(DENY)
    expect("Deny", popup.core.said(), ("answer", {"id": 4, "answer": "deny"}))
    expect("EOF ends it", popup.end(), 0)

    # Long data: wheel, then touchpad.
    for way, scroll in (("wheel", lambda: pointer.wheel(80)), ("touchpad", lambda: pointer.touchpad(20000))):
        popup = Popup(sway, program, [question("cut", 1, window_seconds=900, window_scope="change")])
        time.sleep(1.3)
        popup.click(ONCE)
        expect(f"long data, not scrolled ({way})", popup.core.said(), None)
        pointer.move(*popup.at((200, 250)))
        pointer.wheel(1) if way == "wheel" else pointer.touchpad(60)
        popup.click(ONCE)
        expect(f"long data, scrolled a little ({way})", popup.core.said(), None)
        pointer.move(*popup.at((200, 250)))
        scroll()
        time.sleep(1.0)
        popup.click(ONCE)
        expect(f"scrolled to the end ({way})", popup.core.said(), once(1))
        popup.end()

    # Unlock: the keyboard only after a click.
    sway.heard()
    popup = Popup(sway, program, [question("unlock", 3)])
    time.sleep(0.3)
    sway.shot(shot("unlock"))
    sway.type("not the password")
    sway.type("-k", "Return")
    expect("before a click, typing goes elsewhere", sway.heard(), "not the password\r")
    expect("and nothing is sent", popup.core.said(), None)
    popup.click(BLANK)
    time.sleep(0.3)
    sway.type("wrong")
    sway.type("-k", "Return")
    expect("after a click the password is typed", popup.core.said(), ("unlock", {"password": "wrong"}))
    time.sleep(1.0)
    sway.shot(shot("unlock-wrong"))
    expect("and nothing of it elsewhere", sway.heard(), "")
    # Esc: the keyboard goes back.
    sway.type("-k", "Escape")
    sway.type("back")
    expect("Esc gives the keyboard back", sway.heard(), "back")
    popup.click(FIELD)
    time.sleep(0.3)
    sway.type(PASSWORD)
    sway.type("-k", "Return")
    expect("and a click returns it", popup.core.said(), ("unlock", {"password": PASSWORD}))
    time.sleep(0.8)
    sway.type("question now")
    expect("the next question gives the keyboard back", sway.heard(), "question now")
    time.sleep(0.5)
    popup.click(ONCE)
    expect("and can be allowed", popup.core.said(), once(9))
    popup.end()

    # A password from the clipboard.
    copy = subprocess.Popen(["wl-copy", "-f", PASSWORD], env=sway.env)
    time.sleep(0.5)
    popup = Popup(sway, program, [question("unlock", 3)])
    popup.click(FIELD)
    time.sleep(0.5)
    sway.type("-M", "ctrl", "v", "-m", "ctrl")
    sway.type("-k", "Return")
    expect("paste", popup.core.said(3), ("unlock", {"password": PASSWORD}))
    popup.end()
    copy.kill()

    popup = Popup(sway, program, [question("call", 1)])
    popup.click(CLOSE)
    try:
        code = popup.core.proc.wait(timeout=3)
    except subprocess.TimeoutExpired:
        code = "still running"
    expect("the close button ends it and answers nothing", (code, popup.core.sent), (0, []))
    popup.end()

    # Scales.
    for scale, mode in (("1", "1280x800"), ("1.5", "1920x1200"), ("2", "2560x1600")):
        sway.msg("output", "HEADLESS-1", "resolution", mode, "scale", scale)
        popup = Popup(sway, program, [question("call", 1)])
        time.sleep(1.3)
        width, _, _ = sway.shot(shot(f"scale-{scale}"))
        expect(f"scale {scale}: the screen", width, int(mode.split("x")[0]))
        expect(f"scale {scale}: on top", in_front(sway), True)
        size = f"wl_shm_pool@"
        # Without fractional scales the next whole one is drawn and shrunk.
        drawn = float(scale) if popup.said_to_compositor("get_fractional_scale") else -(-float(scale) // 1)
        real = f", {int(WIDTH * drawn)}, {int(HEIGHT * drawn)}, "
        expect(f"scale {scale}: drawn in real pixels", popup.said_to_compositor(size, "create_buffer", real), True)
        popup.click(ONCE)
        expect(f"scale {scale}: clicked where it is drawn", popup.core.said(), once(1))
        popup.end()
    sway.msg("output", "HEADLESS-1", "resolution", "1280x800", "scale", "1")

    # A low screen: a lower window.
    sway.msg("output", "HEADLESS-1", "resolution", "1280x600")
    popup = Popup(sway, program, [question("call", 1)])
    time.sleep(1.3)
    sway.shot(shot("low"))
    pointer.height = 600
    popup.click((ONCE[0], ONCE[1] - 60), output=(1280, 600), height=500)
    said = popup.core.said()
    if said is None:
        pointer.move(*popup.at((200, 250), output=(1280, 600), height=500))
        pointer.wheel(30)
        time.sleep(0.5)
        popup.click((ONCE[0], ONCE[1] - 60), output=(1280, 600), height=500)
        said = popup.core.said()
    expect("a screen 600 high: the buttons are on it", said, once(1))
    popup.end()
    pointer.height = 800
    sway.msg("output", "HEADLESS-1", "resolution", "1280x800")

    # The second screen, when it has the focus.
    sway.msg("create_output")
    sway.msg("output", "HEADLESS-2", "resolution", "1280x800", "position", "1280", "0")
    sway.msg("focus", "output", "HEADLESS-2")
    pointer.width = 2560
    pointer.move(1280 + 100, 100)
    popup = Popup(sway, program, [question("call", 1)])
    time.sleep(1.3)
    width, height, pixel = sway.shot(shot("output-2"), "HEADLESS-2")
    on_second = pixel(width // 2, height // 2)
    width, height, pixel = sway.shot(None, "HEADLESS-1")
    expect("on the focused screen only", (on_second != (0, 0, 0), pixel(width // 2, height // 2)), (True, GREEN))
    popup.click(ONCE, offset=1280)
    expect("clicked on the second screen", popup.core.said(), once(1))
    popup.core.pending = [question("call", 2)]
    popup.core.open()
    time.sleep(1.0)
    subprocess.run(["swaymsg", "output", "HEADLESS-2", "disable"], env=sway.env, capture_output=True)
    time.sleep(1.5)
    listed = subprocess.run(["swaymsg", "-t", "get_outputs", "-r"], env=sway.env, check=True,
                            capture_output=True, text=True).stdout
    if any(o["name"] == "HEADLESS-2" and o.get("active") for o in json.loads(listed)):
        print("skip  this sway cannot take a headless screen away", flush=True)
        popup.end()
        # A new compositor: the second screen stays otherwise.
        sway.end()
        folder = tempfile.mkdtemp()
        sway = Sway(folder)
        pointer = sway.pointer
    else:
        pointer.width = 1280
        expect("its screen goes: it moves to the other", in_front(sway), True)
        popup.click(ONCE)
        expect("and works there", popup.core.said(), once(2))
        popup.end()

    # Light and dark.
    colours = {}
    for theme in ("light", "dark"):
        popup = Popup(sway, program, [question("call", 1)], [f"--theme={theme}"])
        time.sleep(0.5)
        _, _, pixel = sway.shot(shot(theme))
        colours[theme] = sum(pixel(*popup.at((440, 300))))
        popup.end()
    expect("light and dark differ", colours["light"] > 600 and colours["dark"] < 200, True)

    # An ordinary window, when asked for.
    popup = Popup(sway, program, [question("call", 1)], env={"AGENTKEYS_POPUP": "window"})
    expect("AGENTKEYS_POPUP=window", (popup.layer(), ".get_toplevel(" in popup.debug()), (False, True))
    popup.end()

    # The compositor goes away.
    popup = Popup(sway, program, [question("call", 1)])
    sway.proc.terminate()
    try:
        code = popup.core.proc.wait(timeout=5)
    except subprocess.TimeoutExpired:
        code = "still running"
    expect("without the compositor it ends, as an error", code, 1)
    popup.end()
    sway.end()


def portal(program, shots):
    """Run by `dbus-run-session`: a made-up portal says dark."""
    import threading

    import dbus
    import dbus.service
    from dbus.mainloop.glib import DBusGMainLoop
    from gi.repository import GLib

    DBusGMainLoop(set_as_default=True)
    bus = dbus.SessionBus()
    name = dbus.service.BusName("org.freedesktop.portal.Desktop", bus)

    class Settings(dbus.service.Object):
        value = 1

        @dbus.service.method("org.freedesktop.portal.Settings", in_signature="ss", out_signature="v")
        def ReadOne(self, space, key):
            return dbus.UInt32(self.value)

        @dbus.service.signal("org.freedesktop.portal.Settings", signature="ssv")
        def SettingChanged(self, space, key, value):
            pass

    settings = Settings(name, "/org/freedesktop/portal/desktop")
    loop = GLib.MainLoop()
    threading.Thread(target=loop.run, daemon=True).start()

    folder = tempfile.mkdtemp()
    sway = Sway(folder)
    popup = Popup(sway, program, [question("call", 1)])

    def bright():
        time.sleep(0.8)
        path = os.path.join(shots, "wayland-portal.png") if shots else None
        _, _, pixel = sway.shot(path)
        return sum(pixel(*popup.at((440, 300)))) > 600

    expect("the portal asks for dark", bright(), False)
    settings.value = 2
    GLib.idle_add(lambda: settings.SettingChanged("org.freedesktop.appearance", "color-scheme", dbus.UInt32(2)))
    expect("and changes to light", bright(), True)
    popup.end()
    sway.end()


def without_layer_shell(program):
    """Weston has none: an ordinary window, as before."""
    folder = tempfile.mkdtemp()
    os.chmod(folder, 0o700)
    env = dict(os.environ, XDG_RUNTIME_DIR=folder)
    env.pop("DISPLAY", None)
    log = open(os.path.join(folder, "weston.log"), "w")
    weston = subprocess.Popen(["weston", "--backend=headless-backend.so", "--socket=wayland-9"],
                              env=env, stdout=log, stderr=log)
    wait(lambda: os.path.exists(os.path.join(folder, "wayland-9")))
    path = os.path.join(folder, "popup.log")
    core = Core(program, (), dict(env, WAYLAND_DISPLAY="wayland-9", WAYLAND_DEBUG="1"),
                open_window=False, stderr=open(path, "w"))
    core.pending = [question("call", 1)]
    core.open()

    def debug():
        with open(path, errors="replace") as f:
            return f.read()

    wait(lambda: ".get_toplevel(" in debug() and ".attach(wl_buffer" in debug())
    expect("no layer shell: an ordinary window",
           (".get_layer_surface(" in debug(), core.proc.poll()), (False, None))
    expect("and EOF ends it", core.end(), 0)
    weston.terminate()
    weston.wait(timeout=5)


def main():
    program = os.path.abspath(sys.argv[1])
    shots = sys.argv[2] if len(sys.argv) > 2 else None
    if shots == "--portal":
        portal(program, sys.argv[3] or None)
    else:
        checks(program, shots)
        without_layer_shell(program)
        done = subprocess.run(["dbus-run-session", "--", sys.executable, __file__, program, "--portal", shots or ""])
        if done.returncode:
            failed.append("portal")
    print(f"{len(failed)} failed")
    return 1 if failed else 0


if __name__ == "__main__":
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    sys.exit(main())
