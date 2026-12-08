#!/usr/bin/env python3
"""Memory of a server through four phases, sampled every 100 ms.

Usage: mem.py <name> <base-url> <api-key> <v3|v5> <series-path> <app-pattern> [<db-pattern>]

<app-pattern> and <db-pattern> are matched against /proc/*/cmdline to find
the server's processes and (optionally) its separate database processes.
Prints one JSON line per phase: peak and mean PSS (proportional set size,
shared pages split between the processes sharing them) in MiB, for the app
alone and for the app plus its database.
"""
import json
import os
import subprocess
import sys
import threading
import time
import urllib.request

name, base, key, version, series_path, app_pattern = sys.argv[1:7]
db_pattern = sys.argv[7] if len(sys.argv) > 7 else None
here = os.path.dirname(os.path.abspath(__file__))


def pids(pattern):
    found = []
    for pid in os.listdir("/proc"):
        if not pid.isdigit() or int(pid) == os.getpid():
            continue
        try:
            with open(f"/proc/{pid}/cmdline", "rb") as f:
                cmdline = f.read().replace(b"\0", b" ").decode(errors="replace")
        except OSError:
            continue
        if pattern in cmdline and "mem.py" not in cmdline:
            found.append(pid)
    return found


def pss_mib(pid_list):
    total = 0
    for pid in pid_list:
        try:
            with open(f"/proc/{pid}/smaps_rollup") as f:
                for line in f:
                    if line.startswith("Pss:"):
                        total += int(line.split()[1])
        except OSError:
            pass
    return total / 1024


samples = []
phase = ["idle"]
stop = threading.Event()


def sampler():
    found_at = 0.0
    app_pids, db_pids = [], []
    while not stop.is_set():
        if time.monotonic() - found_at > 1:
            app_pids = pids(app_pattern)
            db_pids = pids(db_pattern) if db_pattern else []
            found_at = time.monotonic()
        app = pss_mib(app_pids)
        db = pss_mib(db_pids)
        samples.append((phase[0], app, app + db))
        time.sleep(0.1)


def get(path):
    request = urllib.request.Request(f"{base}/api/{version}{path}", headers={"X-Api-Key": key})
    with urllib.request.urlopen(request, timeout=120) as response:
        response.read()


thread = threading.Thread(target=sampler, daemon=True)
thread.start()
time.sleep(10)

phase[0] = "bench"
for _ in range(3):
    subprocess.run(
        [sys.executable, os.path.join(here, "bench.py"), name, base, key, version, series_path],
        stdout=subprocess.DEVNULL,
        check=True,
    )

phase[0] = "concurrent"
workers = [threading.Thread(target=lambda: [get("/series") for _ in range(5)]) for _ in range(16)]
for worker in workers:
    worker.start()
for worker in workers:
    worker.join()

phase[0] = "settled"
time.sleep(float(os.environ.get("MEM_SETTLE", "10")))
stop.set()
thread.join()

for label in ["idle", "bench", "concurrent", "settled"]:
    rows = [s for s in samples if s[0] == label]
    if not rows:
        continue
    last = rows[-1]
    print(json.dumps({
        "server": name,
        "phase": label,
        "app_peak": round(max(r[1] for r in rows), 1),
        "app_mean": round(sum(r[1] for r in rows) / len(rows), 1),
        "total_peak": round(max(r[2] for r in rows), 1),
        "total_mean": round(sum(r[2] for r in rows) / len(rows), 1),
        "app_end": round(last[1], 1),
        "total_end": round(last[2], 1),
        "samples": len(rows),
    }), flush=True)
