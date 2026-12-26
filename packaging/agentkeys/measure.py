"""What processes cost right now, for smoke.py. Standard library only.

`processes(root)` lists the root process and everything it started:
`(pid, name, {"private": bytes, "shared": bytes, "cpu": seconds})`. `private`
is what the process alone holds (Windows: private bytes; macOS: footprint;
Linux: private pages). `shared` is the second figure of each system (Windows:
working set; macOS: resident size; Linux: PSS).
"""
import ctypes
import os
import sys


def _linux(root):
    found = []
    tick = os.sysconf("SC_CLK_TCK")
    for pid in filter(str.isdigit, os.listdir("/proc")):
        try:
            with open(f"/proc/{pid}/stat") as f:
                text = f.read()
            name = text[text.index("(") + 1 : text.rindex(")")]
            fields = text[text.rindex(")") + 2 :].split()
            # fields[0] is the state, the third field of the file.
            if int(fields[2]) != root or fields[0] == "Z":
                continue
            kib = {}
            with open(f"/proc/{pid}/smaps_rollup") as f:
                for line in f:
                    key, _, rest = line.partition(":")
                    if rest.endswith("kB\n"):
                        kib[key] = int(rest.split()[0])
            found.append((int(pid), name, {
                "private": (kib["Private_Clean"] + kib["Private_Dirty"]) * 1024,
                "shared": kib["Pss"] * 1024,
                "cpu": (int(fields[11]) + int(fields[12])) / tick,
            }))
        except (OSError, ValueError, KeyError):
            continue  # ended meanwhile, or not ours to read
    return found


class _RUsage(ctypes.Structure):
    _fields_ = [("uuid", ctypes.c_uint8 * 16)] + [
        (name, ctypes.c_uint64)
        for name in (
            "user_time", "system_time", "idle_wakeups", "interrupt_wakeups", "pageins",
            "wired_size", "resident_size", "phys_footprint", "start", "exit",
        )
    ]


class _Timebase(ctypes.Structure):
    _fields_ = [("numer", ctypes.c_uint32), ("denom", ctypes.c_uint32)]


def _macos(root):
    import subprocess

    libc = ctypes.CDLL(None)
    base = _Timebase()
    libc.mach_timebase_info(ctypes.byref(base))
    seconds = base.numer / base.denom / 1e9
    listing = subprocess.run(
        ["ps", "-A", "-o", "pid=,pgid=,comm="], capture_output=True, text=True, check=True
    ).stdout
    found = []
    for line in listing.splitlines():
        pid, group, path = line.split(None, 2)
        if int(group) != root:
            continue
        usage = _RUsage()
        if libc.proc_pid_rusage(int(pid), 0, ctypes.byref(usage)) != 0:
            continue
        found.append((int(pid), os.path.basename(path), {
            "private": usage.phys_footprint,
            "shared": usage.resident_size,
            "cpu": (usage.user_time + usage.system_time) * seconds,
        }))
    return found


def _windows(root):
    from ctypes import wintypes

    class Entry(ctypes.Structure):
        _fields_ = [
            ("size", wintypes.DWORD), ("usage", wintypes.DWORD), ("pid", wintypes.DWORD),
            ("heap", ctypes.c_size_t), ("module", wintypes.DWORD), ("threads", wintypes.DWORD),
            ("parent", wintypes.DWORD), ("priority", wintypes.LONG), ("flags", wintypes.DWORD),
            ("name", wintypes.WCHAR * 260),
        ]

    class Memory(ctypes.Structure):
        _fields_ = [("size", wintypes.DWORD), ("faults", wintypes.DWORD)] + [
            (name, ctypes.c_size_t)
            for name in (
                "peak_working_set", "working_set", "peak_paged", "paged", "peak_nonpaged",
                "nonpaged", "pagefile", "peak_pagefile", "private",
            )
        ]

    kernel = ctypes.WinDLL("kernel32", use_last_error=True)
    kernel.CreateToolhelp32Snapshot.restype = wintypes.HANDLE
    kernel.OpenProcess.restype = wintypes.HANDLE
    kernel.CloseHandle.argtypes = [wintypes.HANDLE]
    for step in (kernel.Process32FirstW, kernel.Process32NextW):
        step.argtypes = [wintypes.HANDLE, ctypes.POINTER(Entry)]
    kernel.K32GetProcessMemoryInfo.argtypes = [
        wintypes.HANDLE, ctypes.POINTER(Memory), wintypes.DWORD,
    ]
    kernel.GetProcessTimes.argtypes = [wintypes.HANDLE] + [ctypes.POINTER(wintypes.FILETIME)] * 4

    snapshot = kernel.CreateToolhelp32Snapshot(2, 0)  # processes
    entry = Entry(size=ctypes.sizeof(Entry))
    all_processes = []
    more = kernel.Process32FirstW(snapshot, ctypes.byref(entry))
    while more:
        all_processes.append((entry.pid, entry.parent, entry.name))
        more = kernel.Process32NextW(snapshot, ctypes.byref(entry))
    kernel.CloseHandle(snapshot)

    tree = {root}
    while True:
        new = {pid for pid, parent, _ in all_processes if parent in tree} - tree
        if not new:
            break
        tree |= new

    found = []
    for pid, _, name in all_processes:
        if pid not in tree:
            continue
        handle = kernel.OpenProcess(0x1000, False, pid)  # query limited information
        if not handle:
            continue
        memory = Memory(size=ctypes.sizeof(Memory))
        times = [wintypes.FILETIME() for _ in range(4)]
        if kernel.K32GetProcessMemoryInfo(handle, ctypes.byref(memory), memory.size) and \
                kernel.GetProcessTimes(handle, *map(ctypes.byref, times)):
            # Kernel and user time, in units of 100 ns.
            cpu = sum((t.dwHighDateTime << 32) + t.dwLowDateTime for t in times[2:]) / 1e7
            found.append((pid, name, {
                "private": memory.private, "shared": memory.working_set, "cpu": cpu,
            }))
        kernel.CloseHandle(handle)
    return found


if os.name == "nt":
    processes, SHARED = _windows, "working set"
elif sys.platform == "darwin":
    processes, SHARED = _macos, "resident"
else:
    processes, SHARED = _linux, "PSS"
