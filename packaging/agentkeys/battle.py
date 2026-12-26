"""Battle test of the real app: python battle.py <app> [args...]

Attacks the app's local server the way a hostile program on this computer
could without a role token: broken requests, foreign Host and Origin headers,
guessed tokens, floods and connections that never finish. Then kills the app
without warning, again and again. After every attack the app must still answer
properly, and at the end it must not have grown much. Takes about a minute.
Needs what smoke.py needs. For a throwaway machine only.
"""
import http.client
import json
import os
import random
import socket
import sys
import tempfile
import threading
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import measure  # noqa: E402
import smoke  # noqa: E402
from smoke import PORT, check  # noqa: E402

HOST = f"127.0.0.1:{PORT}"
GOOD = f"Host: {HOST}\r\nContent-Type: application/json\r\n"
PING = b'{"jsonrpc":"2.0","id":1,"method":"ping"}'
MOST_GROWTH_MB = 30


def raw(data, wait=3.0):
    """Send bytes as they are; the status code, or None if just closed."""
    with socket.create_connection(("127.0.0.1", PORT), timeout=wait) as s:
        try:
            s.sendall(data)
            answer = s.recv(200)
        except OSError:  # reset or silent: both are fine for garbage
            return None
    if not answer.startswith(b"HTTP/1."):
        return None
    return int(answer.split()[1])


def ask(headers, path="/mcp", method="POST", body=PING):
    c = http.client.HTTPConnection("127.0.0.1", PORT, timeout=10)
    try:
        c.putrequest(method, path, skip_host=True, skip_accept_encoding=True)
        for name, value in headers.items():
            c.putheader(name, value)
        c.putheader("Content-Length", str(len(body)))
        c.endheaders(body)
        return c.getresponse().status
    finally:
        c.close()


def alive(what):
    started = time.monotonic()
    answer = smoke.status()
    took = time.monotonic() - started
    check(answer == 401 and took < 2, f"still answers after {what} ({took * 1000:.0f} ms)")


def refused(answer):
    return answer is None or 400 <= answer < 500


def broken_requests():
    rng = random.Random(1)
    cases = {
        "random bytes": rng.randbytes(4096),
        "an HTTP/2 preface": b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n",
        "a TLS hello": b"\x16\x03\x01\x02\x00\x01\x00\x01\xfc\x03\x03" + rng.randbytes(500),
        "a negative length": f"POST /mcp HTTP/1.1\r\n{GOOD}Content-Length: -1\r\n\r\n".encode(),
        "two lengths": f"POST /mcp HTTP/1.1\r\n{GOOD}Content-Length: 1\r\n"
                       f"Content-Length: 40\r\n\r\n".encode() + PING,
        "a length and chunks": f"POST /mcp HTTP/1.1\r\n{GOOD}Content-Length: 5\r\n"
                               f"Transfer-Encoding: chunked\r\n\r\n0\r\n\r\n".encode(),
        "a broken chunk": f"POST /mcp HTTP/1.1\r\n{GOOD}Transfer-Encoding: chunked\r\n\r\nzz\r\n".encode(),
        "1 MB of headers": f"POST /mcp HTTP/1.1\r\n{GOOD}".encode() + b"X-A: " + b"a" * 2**20 + b"\r\n\r\n",
        "5000 headers": f"POST /mcp HTTP/1.1\r\n{GOOD}".encode() + b"X-A: a\r\n" * 5000 + b"\r\n",
        "no Host": b"POST /mcp HTTP/1.1\r\nContent-Length: 0\r\n\r\n",
        "two Hosts": f"POST /mcp HTTP/1.1\r\nHost: evil.example\r\n{GOOD}Content-Length: 0\r\n\r\n".encode(),
    }
    for name, data in cases.items():
        answer = raw(data)
        check(refused(answer), f"{name}: refused ({answer or 'closed'})")
    alive("broken requests")


def wrong_callers():
    good = {"Host": HOST, "Content-Type": "application/json"}
    for host in ("evil.example", f"evil.example:{PORT}", "127.0.0.1", f"127.0.0.1:{PORT}.evil.example",
                 f"0.0.0.0:{PORT}", f"[::1]:{PORT}", ""):
        check(ask({**good, "Host": host}) in (400, 421), f"Host {host!r} is refused")
    for origin in ("https://example.com", "null", f"http://{HOST}", ""):
        check(ask({**good, "Origin": origin}) == 403, f"Origin {origin!r} is refused")
    for value in ("Bearer", "Bearer ", "Basic YTpi", "Bearer ak_", "Bearer ak_" + "A" * 43,
                  "Bearer " + "A" * 60000, "Bearer ../../etc", "Bearer \u00e9\u00e9"):
        answer = ask({**good, "Authorization": value.encode("latin-1")})
        check(answer in (400, 401, 431), f"token {value[:24]!r} is refused ({answer})")
    for method in ("GET", "PUT", "DELETE", "OPTIONS", "TRACE", "CONNECT"):
        check(refused(ask(good, method=method)), f"{method} without a token is refused")
    for path in ("/", "/mcp/", "/mcp/../x", "/%6dcp", "//mcp", "/show/../mcp"):
        check(refused(ask(good, path=path)), f"path {path!r} without a token is refused")
    try:
        answer = ask(good, body=b"x" * 5_000_000)
    except OSError:  # refused and closed before all of it was sent
        answer = None
    check(refused(answer), f"5 MB without a token is refused ({answer or 'closed'})")
    alive("wrong callers")


def flood(seconds=10, threads=32, most=5000):
    """At most `most`: macOS and Windows have 16000 ports for connections."""
    stop_at = time.monotonic() + seconds
    times, wrong = [], []

    def work(seed):
        rng = random.Random(seed)
        while time.monotonic() < stop_at and len(times) + len(wrong) < most:
            token = "ak_" + "".join(rng.choices("abcdefABCDEF0123456789", k=43))
            started = time.monotonic()
            try:
                answer = ask({"Host": HOST, "Authorization": f"Bearer {token}"})
            except OSError as error:
                answer = type(error).__name__
                time.sleep(0.05)
            else:
                times.append(time.monotonic() - started)
            if answer != 401:
                wrong.append(answer)

    workers = [threading.Thread(target=work, args=(i,)) for i in range(threads)]
    for w in workers:
        w.start()
    for w in workers:
        w.join()
    took = time.monotonic() - stop_at + seconds
    times.sort()
    p99 = times[int(len(times) * 0.99)] * 1000
    print(f"  {len(times)} guessed tokens in {took:.1f} s, 99% within {p99:.0f} ms, "
          f"not answered: {len(wrong)} {sorted(set(map(str, wrong)))}")
    check(not any(isinstance(a, int) for a in wrong), "every guessed token gets a 401")
    check(len(wrong) <= len(times) // 100, "at most 1% of a flood is not answered")
    alive("a flood")


def unfinished(count=400):
    """Connections that send half a request and wait."""
    if os.name != "nt":  # this test needs that many files itself; macOS allows 256
        import resource
        _, most = resource.getrlimit(resource.RLIMIT_NOFILE)
        resource.setrlimit(resource.RLIMIT_NOFILE, (4096 if most < 0 else min(4096, most), most))
    held = []
    try:
        for i in range(count):
            s = socket.create_connection(("127.0.0.1", PORT), timeout=5)
            held.append(s)
            s.sendall(b"POST /mcp HTTP/1.1\r\nHost: " if i % 2 else
                      f"POST /mcp HTTP/1.1\r\n{GOOD}Content-Length: 1000\r\n\r\n{{".encode())
        alive(f"{count} unfinished requests, still open")
    finally:
        for s in held:
            s.close()
    alive(f"{count} dropped connections")


def show(headers=None, method="POST", body=b""):
    """`/show`, which a second start of the app uses to open its window."""
    return ask({"Host": HOST, **(headers or {})}, path="/show", method=method, body=body)


def window_opening(app, seconds=5):
    """Attacks on `/show`, which takes no token: refused ones open nothing,
    and a flood opens one window and does not slow the server."""
    check(show({"Host": "evil.example"}) == 421, "/show with a foreign Host is refused")
    check(show({"Origin": "https://example.com"}) == 403, "/show with an Origin is refused")
    check(show(method="GET") == 405, "/show takes POST only")
    check(show(body=b"x") == 400, "/show takes no body")
    check(not smoke.windows_of(app), "none of them opened a window")
    answers = []
    end = time.monotonic() + seconds
    while time.monotonic() < end and len(answers) < 500:
        answers.append(show())
    opened = answers.count(204)
    check(set(answers) <= {204, 429} and 1 <= opened <= seconds + 1,
          f"a flood of {len(answers)} is obeyed once a second ({opened} times)")
    alive("a flood of /show")
    check(smoke.wait_for(lambda: smoke.windows_of(app)), "/show opens the window")
    time.sleep(3)
    check(len(smoke.windows_of(app)) == 1, "one window program, not many")


def private_mb(app):
    own = [use["private"] for _, name, use in measure.processes(app.pid)
           if name in ("agentkeys", "agentkeys.exe")]
    if not own:
        own = [use["private"] for _, name, use in measure.processes(app.pid)
               if name.startswith("agentkeys")]
    return max(own) / 2**20


def killed(command, log, times=5):
    """Ended without warning, also in the middle of starting."""
    for i in range(times):
        app = smoke.start(command, log)
        time.sleep(0.3 * i)
        smoke.stop(app)
    smoke.wait_until_port_is_free()
    app = smoke.start(command, log)
    try:
        check(smoke.wait_for_answer(app) == 401, f"starts and serves after {times} kills")
    finally:
        smoke.stop(app)
        smoke.wait_until_port_is_free()


def main():
    command = sys.argv[1:]
    if not command:
        raise SystemExit("usage: battle.py <app> [args...]")
    command.append("--hidden")
    check(not smoke.port_open(), f"port {PORT} is free before the start")
    log = tempfile.TemporaryFile()
    app = smoke.start(command, log)
    try:
        check(smoke.wait_for_answer(app) == 401, "the app serves")
        time.sleep(5)
        before = private_mb(app)
        broken_requests()
        wrong_callers()
        flood()
        unfinished()
        time.sleep(5)
        after = private_mb(app)
        check(after - before < MOST_GROWTH_MB,
              f"grew less than {MOST_GROWTH_MB} MB ({before:.1f} to {after:.1f} MB)")
        check(app.poll() is None, "never ended or restarted")
        window_opening(app)
        smoke.stop(app)
        smoke.wait_until_port_is_free()
        killed(command, log)
    except BaseException:
        log.seek(0)
        print("--- app output ---\n" + log.read().decode(errors="replace")[-4000:])
        raise
    finally:
        smoke.stop(app)
    print(json.dumps({"battle": "passed"}))


if __name__ == "__main__":
    main()
