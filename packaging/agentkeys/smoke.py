"""Smoke test of the real app: python smoke.py <app> [args...]

Starts the app hidden and prints what it costs while idle, failing only on a
large regression. Then starts it, checks its local server, starts it a second
time and checks that the second copy ends, then stops everything. Needs a
desktop session and an unlocked credential store (see smoke-linux.sh and
smoke-macos.sh).
"""
import json
import os
import signal
import socket
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import measure  # noqa: E402

# How long the hidden app is left alone before and while it is measured.
IDLE_SECONDS = 20
# The idle core holds at most this much of its own: the goal (12, 15 and
# 20 MB) and 60 % more.
MOST_PRIVATE_MB = {"win32": 25, "darwin": 32}.get(sys.platform, 20)
MOST_CPU_SECONDS = 4

PORT = 47321
URL = f"http://127.0.0.1:{PORT}/mcp"
# No proxy from the environment: this must reach the app itself.
OPENER = urllib.request.build_opener(urllib.request.ProxyHandler({}))


def status(headers=None):
    """HTTP status of a request without a token, or None if nothing answers."""
    body = json.dumps({"jsonrpc": "2.0", "id": 1, "method": "ping"}).encode()
    request = urllib.request.Request(
        URL, data=body, headers={"Content-Type": "application/json", **(headers or {})}
    )
    try:
        with OPENER.open(request, timeout=5) as response:
            return response.status
    except urllib.error.HTTPError as error:
        return error.code
    except OSError:
        return None


def port_open():
    with socket.socket() as s:
        s.settimeout(1)
        return s.connect_ex(("127.0.0.1", PORT)) == 0


def start(command, log):
    return subprocess.Popen(
        command, stdout=log, stderr=subprocess.STDOUT, start_new_session=os.name != "nt"
    )


def stop(process):
    """End the app and everything it started (windows, AppImage runtime)."""
    if os.name == "nt":
        subprocess.run(["taskkill", "/T", "/F", "/PID", str(process.pid)], capture_output=True)
    else:
        try:
            os.killpg(process.pid, signal.SIGKILL)
        except (ProcessLookupError, PermissionError):
            pass
    try:
        process.wait(timeout=20)
    except subprocess.TimeoutExpired:
        pass


def windows_of(app):
    """The window programs the app started."""
    # Linux cuts a process name to 15 characters.
    return [pid for pid, name, _ in measure.processes(app.pid) if name.startswith("agentkeys-win")]


def wait_for(found, seconds=20):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        if found():
            return True
        time.sleep(0.2)
    return False


def check(ok, what):
    if not ok:
        raise SystemExit(f"FAIL: {what}")
    print(f"ok: {what}", flush=True)


def wait_for_answer(process):
    deadline = time.monotonic() + 120
    while time.monotonic() < deadline and process.poll() is None:
        answer = status()
        if answer is not None:
            return answer
        time.sleep(1)
    return None


def wait_until_port_is_free():
    for _ in range(20):
        if not port_open():
            return
        time.sleep(1)


def measure_idle(command):
    """Start in the tray only, leave it alone, and print what it costs."""
    log = tempfile.TemporaryFile()
    app = start(command + ["--hidden"], log)
    try:
        check(wait_for_answer(app) == 401, "the hidden app serves")
        time.sleep(IDLE_SECONDS)
        try:
            before = {pid: use["cpu"] for pid, _, use in measure.processes(app.pid)}
            time.sleep(IDLE_SECONDS)
            found = measure.processes(app.pid)
        except Exception as error:  # a measurement is not worth a release
            print(f"warning: could not measure: {error!r}", flush=True)
            return
        cpu = 0.0
        print(f"idle for {IDLE_SECONDS} s, hidden (private / {measure.SHARED}):")
        for pid, name, use in found:
            cpu += use["cpu"] - before.get(pid, 0.0)
            print(f"  {name} ({pid}): {use['private'] / 2**20:.1f} MB / "
                  f"{use['shared'] / 2**20:.1f} MB")
        print(f"  CPU time of all of them in {IDLE_SECONDS} s: {cpu:.2f} s", flush=True)
        # Ignore AppImage launchers (named "agentkeys-linux" on Linux) when the
        # core binary itself is present.
        own = [use["private"] for _, name, use in found if name in ("agentkeys", "agentkeys.exe")]
        if not own:
            own = [use["private"] for _, name, use in found if name.startswith("agentkeys")]
        if not own:
            print("warning: the app's process was not found", flush=True)
            return
        check(not windows_of(app), "hidden, no window program runs")
        check(max(own) < MOST_PRIVATE_MB * 2**20,
              f"the app holds less than {MOST_PRIVATE_MB} MB of its own")
        check(cpu < MOST_CPU_SECONDS, f"idle, it uses less than {MOST_CPU_SECONDS} s of CPU")
    finally:
        stop(app)
        wait_until_port_is_free()


def check_detached_windows(command):
    """Start detached on Windows (no console, NULL std handles) and check the window spawns."""
    if os.name != "nt":
        return
    app = subprocess.Popen(
        command, creationflags=subprocess.DETACHED_PROCESS, close_fds=True
    )
    try:
        check(wait_for_answer(app) == 401, "detached on Windows, the app serves")
        check(
            wait_for(lambda: windows_of(app), 60),
            "detached on Windows, the app starts its window program",
        )
    except BaseException:
        log_path = os.path.join(
            os.environ.get("APPDATA", ""), "agentkeys", "agentkeys.log"
        )
        if os.path.isfile(log_path):
            print("--- agentkeys.log ---")
            with open(log_path, encoding="utf-8", errors="replace") as f:
                print(f.read()[-4000:])
        raise
    finally:
        stop(app)
        wait_until_port_is_free()


def main():
    command = sys.argv[1:]
    if not command:
        raise SystemExit("usage: smoke.py <app> [args...]")
    check(not port_open(), f"port {PORT} is free before the start")
    measure_idle(command)
    check_detached_windows(command)
    log = tempfile.TemporaryFile()
    first = second = None
    try:
        first = start(command, log)
        answer = wait_for_answer(first)
        check(answer == 401, f"a request without a token is refused with 401 (got {answer})")
        answer = status({"Origin": "https://example.com"})
        check(answer == 403, f"a request with an Origin header is refused with 403 (got {answer})")
        check(wait_for(lambda: windows_of(first), 60), "the app starts its window program")

        second = start(command, log)
        try:
            second.wait(timeout=60)
            ended = True
        except subprocess.TimeoutExpired:
            ended = False
        check(ended, "a second start ends by itself")
        time.sleep(3)
        check(first.poll() is None, "the first app is still running")
        check(status() == 401, "the first app still serves")
        check(len(windows_of(first)) == 1, "there is still one window program")
        # Only the core: on an AppImage `first` is the launcher, not the core.
        if os.name == "nt":
            first.kill()
        else:
            cores = [pid for pid, name, _ in measure.processes(first.pid)
                     if name == "agentkeys"]
            if cores:
                for pid in cores:
                    os.kill(pid, signal.SIGKILL)
            else:
                first.kill()
        check(wait_for(lambda: not windows_of(first)), "the window program ends with the core")
    except BaseException:
        log.seek(0)
        print("--- app output ---")
        print(log.read().decode(errors="replace")[-4000:])
        print(f"first app exit code: {first.poll() if first else 'not started'}")
        raise
    finally:
        for process in (second, first):
            if process:
                stop(process)
    wait_until_port_is_free()
    check(not port_open(), "nothing listens after the app is stopped")


if __name__ == "__main__":
    main()
