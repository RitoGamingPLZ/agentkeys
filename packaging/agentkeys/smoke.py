"""Smoke test of the real app: python smoke.py <app> [args...]

Starts the app, checks its local server, starts it a second time and checks
that the second copy ends, then stops everything. Needs a desktop session and
an unlocked credential store (see smoke-linux.sh and smoke-macos.sh).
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
    """End the app and everything it started (web view, AppImage runtime)."""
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


def check(ok, what):
    if not ok:
        raise SystemExit(f"FAIL: {what}")
    print(f"ok: {what}", flush=True)


def main():
    command = sys.argv[1:]
    if not command:
        raise SystemExit("usage: smoke.py <app> [args...]")
    check(not port_open(), f"port {PORT} is free before the start")
    log = tempfile.TemporaryFile()
    first = second = None
    try:
        first = start(command, log)
        deadline = time.monotonic() + 120
        answer = None
        while time.monotonic() < deadline and first.poll() is None:
            answer = status()
            if answer is not None:
                break
            time.sleep(1)
        check(answer == 401, f"a request without a token is refused with 401 (got {answer})")
        answer = status({"Origin": "https://example.com"})
        check(answer == 403, f"a request with an Origin header is refused with 403 (got {answer})")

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
    for _ in range(20):
        if not port_open():
            break
        time.sleep(1)
    check(not port_open(), "nothing listens after the app is stopped")


if __name__ == "__main__":
    main()
