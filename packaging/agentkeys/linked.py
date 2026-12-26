"""python linked.py <folder of the built programs>

Fails if one of the three programs would load a web view or GTK: the screens
are drawn by the programs themselves, and nothing of that may come back.
"""
import os
import subprocess
import sys

PROGRAMS = ("agentkeys", "agentkeys-window", "agentkeys-ask")


def web_view(path):
    """What shows that `path` uses a web view or its toolkit."""
    if sys.platform.startswith("linux"):
        out = subprocess.run(["readelf", "-d", path], capture_output=True, text=True, check=True)
        needed = [line.split("[")[1].rstrip("]") for line in out.stdout.splitlines() if "(NEEDED)" in line]
        return [n for n in needed
                if any(bad in n for bad in ("webkit", "gtk", "gdk", "soup", "javascriptcore"))]
    if sys.platform == "darwin":
        out = subprocess.run(["otool", "-L", path], capture_output=True, text=True, check=True)
        return [line.split()[0] for line in out.stdout.splitlines()[1:] if "WebKit" in line]
    with open(path, "rb") as f:
        data = f.read()
    # The loader is a DLL with MinGW and linked into the program with MSVC.
    marks = {"WebView2Loader.dll": b"WebView2Loader.dll", "EBWebView": "EBWebView".encode("utf-16-le")}
    return [name for name, mark in marks.items() if mark in data]


def main():
    folder = sys.argv[1]
    exe = ".exe" if os.name == "nt" else ""
    for name in PROGRAMS:
        bad = web_view(os.path.join(folder, name + exe))
        if bad:
            raise SystemExit(f"FAIL: {name} uses {', '.join(bad)}")
    print("ok: no program loads a web view or GTK")


if __name__ == "__main__":
    main()
