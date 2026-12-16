#!/usr/bin/env python3
"""Bulk-fetch YouTube auto-captions (VTT) for a channel through a rotating proxy pool.

Used only to PREPARE the showcase archive for Kikura (the VPS datacenter IP is
bot-flagged by YouTube; home IPs / the Rust app's normal users are fine).
"""
import concurrent.futures as cf
import json
import os
import random
import re
import subprocess
import sys
import threading
import time
import urllib.request

ROOT = "/home/ubuntu/subq-contest/data/theo"
VTT_DIR = os.path.join(ROOT, "vtt")
META_PATH = os.path.join(ROOT, "videos.jsonl")
PROXY_FILE = os.path.join(ROOT, "proxies.txt")
YTDLP = "/home/ubuntu/.hermes/cache/scratch/venv-yt/bin/yt-dlp"
NODE_BIN = "/home/ubuntu/.hermes/tools/node-26.12.1-linux-x64/bin"
CHANNEL = "https://www.youtube.com/@theo/videos"
WORKERS = 6

os.makedirs(VTT_DIR, exist_ok=True)
lock = threading.Lock()
_proxies = []
_proxy_ts = 0.0


def log(*a):
    with lock:
        print(time.strftime("%H:%M:%S"), *a, flush=True)


def fetch_text(url, timeout=15):
    req = urllib.request.Request(url, headers={"User-Agent": "Mozilla/5.0"})
    with urllib.request.urlopen(req, timeout=timeout) as r:
        return r.read().decode("utf-8", "ignore")


def load_proxies(force=False):
    global _proxies, _proxy_ts
    with lock:
        if not force and _proxies and time.time() - _proxy_ts < 300:
            return list(_proxies)
    cands = set()
    if os.path.exists(PROXY_FILE):
        for l in open(PROXY_FILE):
            l = re.sub(r"^https?://", "", l.strip())
            if l:
                cands.add(l)
    sources = [
        "https://api.proxyscrape.com/v4/free-proxy-list/get?request=display_proxies&protocol=http&proxy_format=protocolipport&format=text&anonymity=elite",
        "https://raw.githubusercontent.com/TheSpeedX/PROXY-List/master/http.txt",
        "https://raw.githubusercontent.com/monosans/proxy-list/main/proxies/http.txt",
    ]
    for s in sources:
        try:
            for l in fetch_text(s).splitlines():
                l = re.sub(r"^https?://", "", l.strip())
                if ":" in l and len(l) < 40:
                    cands.add(l)
        except Exception:
            pass
    log("proxy candidates:", len(cands))

    def check(p):
        try:
            op = urllib.request.build_opener(urllib.request.ProxyHandler({"http": "http://" + p, "https": "http://" + p}))
            r = op.open("https://www.youtube.com/", timeout=8)
            return p if r.status == 200 else None
        except Exception:
            return None

    alive = []
    with cf.ThreadPoolExecutor(60) as ex:
        for r in ex.map(check, list(cands)[:400]):
            if r:
                alive.append(r)
    # keep previous alive ones too
    alive = list(dict.fromkeys(alive + _proxies))
    with lock:
        _proxies = alive
        _proxy_ts = time.time()
        with open(PROXY_FILE, "w") as f:
            f.write("\n".join(alive) + "\n")
    log("alive proxies:", len(alive))
    return alive


def pick_proxy():
    p = load_proxies()
    return random.choice(p) if p else None


def load_video_list():
    if os.path.exists(META_PATH):
        rows = [json.loads(l) for l in open(META_PATH) if l.strip()]
        if rows:
            return rows
    out = subprocess.run(
        [YTDLP, "--js-runtimes", "node", "--flat-playlist", "--print",
         "%(id)s\t%(title)s\t%(duration)s\t%(view_count)s", CHANNEL],
        capture_output=True, text=True, timeout=600,
        env={**os.environ, "PATH": NODE_BIN + ":" + os.environ["PATH"]},
    )
    rows = []
    for line in out.stdout.splitlines():
        parts = line.split("\t")
        if len(parts) < 3:
            continue
        rows.append({
            "id": parts[0],
            "title": parts[1],
            "duration": float(parts[2] or 0),
            "views": int(parts[3]) if parts[3].isdigit() else 0,
            "url": "https://www.youtube.com/watch?v=" + parts[0],
        })
    with open(META_PATH, "w") as f:
        for r in rows:
            f.write(json.dumps(r, ensure_ascii=False) + "\n")
    log("channel videos:", len(rows))
    return rows


def fetch_one(v):
    vid = v["id"]
    out_path = os.path.join(VTT_DIR, vid + ".en.vtt")
    if os.path.exists(out_path) and os.path.getsize(out_path) > 500:
        return vid, "cached"
    env = {**os.environ, "PATH": NODE_BIN + ":" + os.environ["PATH"]}
    for attempt in range(6):
        proxy = pick_proxy()
        if not proxy:
            time.sleep(5)
            continue
        cmd = [YTDLP, "--js-runtimes", "node", "--proxy", "http://" + proxy,
               "--skip-download", "--write-auto-subs", "--write-subs",
               "--sub-langs", "en.*", "--sub-format", "vtt",
               "--no-playlist", "-o", os.path.join(VTT_DIR, vid + ".%(ext)s"),
               v["url"]]
        try:
            subprocess.run(cmd, capture_output=True, text=True, timeout=75, env=env)
        except Exception:
            pass
        if os.path.exists(out_path) and os.path.getsize(out_path) > 500:
            return vid, "ok"
        if attempt in (2, 4):
            load_proxies(force=True)
        time.sleep(1)
    return vid, "fail"


def main():
    rows = load_video_list()
    # newest first (channel order) and cap by env
    cap = int(os.environ.get("CAP", "900"))
    rows = rows[:cap]
    already = sum(1 for v in rows if os.path.exists(os.path.join(VTT_DIR, v["id"] + ".en.vtt")))
    log(f"target {len(rows)} videos, {already} already cached")
    load_proxies(force=True)
    done = fail = 0
    with cf.ThreadPoolExecutor(WORKERS) as ex:
        futs = {ex.submit(fetch_one, v): v for v in rows}
        for fut in cf.as_completed(futs):
            vid, st = fut.result()
            done += 1
            if st == "fail":
                fail += 1
            if done % 25 == 0:
                log(f"progress {done}/{len(rows)} ok={done - fail} fail={fail}")
    log(f"DONE total={len(rows)} fail={fail}")


if __name__ == "__main__":
    main()
