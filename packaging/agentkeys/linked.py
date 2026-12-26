"""python linked.py <folder of the built programs>

Fails if `agentkeys`, the program that always runs, would load a web view. It
also fails if this cannot be seen in `agentkeys-window`, so that the check does
not go blind.
"""
import os
import subprocess
import sys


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
    for name in ("agentkeys", "agentkeys-ask"):
        bad = web_view(os.path.join(folder, name + exe))
        if bad:
            raise SystemExit(f"FAIL: {name} uses {', '.join(bad)}")
    if not web_view(os.path.join(folder, "agentkeys-window" + exe)):
        raise SystemExit("FAIL: the check sees no web view in the window program")
    print("ok: the core and popup load no web view")


if __name__ == "__main__":
    main()
