#!/usr/bin/env python3
"""Times the same read queries on Sonarr (API v3) and sonarr-rs (API v5).

Usage: bench.py <name> <base-url> <api-key> <v3|v5> <series-path>

Each case is requested once to warm up, then RUNS times; prints one JSON
line per case with the median in milliseconds and the response size.
"""
import json
import statistics
import sys
import time
import urllib.request
from datetime import date, timedelta

RUNS = 7

name, base, key, version, series_path = sys.argv[1:6]
api = f"{base}/api/{version}"


def get(path):
    request = urllib.request.Request(f"{api}{path}", headers={"X-Api-Key": key})
    start = time.perf_counter()
    with urllib.request.urlopen(request, timeout=120) as response:
        body = response.read()
    return time.perf_counter() - start, body


_, body = get("/series")
series = next(s for s in json.loads(body) if s["path"] == series_path)
sid = series["id"]
_, body = get(f"/episode?seriesId={sid}")
eid = min(e["id"] for e in json.loads(body))
today = date.today()
week = today + timedelta(days=7)

cases = [
    ("Whole library", "/series"),
    ("One series", f"/series/{sid}"),
    ("All its episodes", f"/episode?seriesId={sid}"),
    ("One season", f"/episode?seriesId={sid}&seasonNumber=1"),
    ("One episode", f"/episode/{eid}"),
    ("Missing, page 1", "/wanted/missing?page=1&pageSize=20&monitored=true"),
    ("Missing, unmonitored", "/wanted/missing?page=1&pageSize=20&monitored=false"),
    ("Cutoff unmet, page 1", "/wanted/cutoff?page=1&pageSize=20&monitored=true"),
    ("Calendar week", f"/calendar?start={today}&end={week}"),
    ("History, page 1", "/history?page=1&pageSize=20"),
    ("History, page 500", "/history?page=500&pageSize=20"),
    ("History, grabs only", "/history?page=1&pageSize=20&eventType=1"),
    ("History, oldest first", "/history?page=1&pageSize=20&sortDirection=ascending"),
    ("One series' history", f"/history/series?seriesId={sid}"),
    ("Blocklist", "/blocklist?page=1&pageSize=20"),
    ("Queue", "/queue?page=1&pageSize=20"),
    ("Queue counts", "/queue/status"),
    ("Commands", "/command"),
    ("Scheduled tasks", "/system/task"),
]

for label, path in cases:
    try:
        get(path)
        times = []
        size = 0
        for _ in range(RUNS):
            elapsed, body = get(path)
            times.append(elapsed)
            size = len(body)
        result = {"median_ms": round(statistics.median(times) * 1000, 1), "bytes": size}
    except Exception as error:  # a route one side doesn't have
        result = {"error": str(error)[:80]}
    print(json.dumps({"server": name, "case": label, "path": path, **result}), flush=True)
