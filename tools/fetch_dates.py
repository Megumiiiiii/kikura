#!/usr/bin/env python3
"""Add upload dates to videos.jsonl by reading the watch page through proxies."""
import concurrent.futures as cf
import json
import os
import random
import re
import threading
import time
import requests

ROOT = "/home/ubuntu/subq-contest/data/theo"
META = os.path.join(ROOT, "videos.jsonl")
PROXY_FILE = os.path.join(ROOT, "proxies.txt")
WORKERS = 8

lock = threading.Lock()
proxies = []


def load_proxies():
    global proxies
    ipre = re.compile(r"^\d{1,3}(\.\d{1,3}){3}:\d+$")
    out = []
    if os.path.exists(PROXY_FILE):
        for l in open(PROXY_FILE):
            l = re.sub(r"^https?://", "", l.strip())
            if ipre.match(l):
                out.append(l)
    proxies = out
    return out


PAT = re.compile(r'"datePublished":"([0-9\-T:+]+)"')
PAT2 = re.compile(r'itemprop="datePublished"\s+content="([^"]+)"')


def fetch_date(vid):
    for _ in range(4):
        with lock:
            pool = list(proxies)
        if not pool:
            return None
        px = random.choice(pool)
        try:
            r = requests.get(
                f"https://www.youtube.com/watch?v={vid}",
                proxies={"http": f"http://{px}", "https": f"http://{px}"},
                timeout=8,
                headers={"User-Agent": "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/131 Safari/537.36", "Accept-Language": "en-US,en;q=0.9"},
            )
            if r.status_code != 200:
                continue
            m = PAT.search(r.text) or PAT2.search(r.text)
            if m:
                return m.group(1)[:10]
        except Exception:
            continue
    return None


def main():
    load_proxies()
    rows = [json.loads(l) for l in open(META) if l.strip()]
    vtt_dir = os.path.join(ROOT, "vtt")
    todo = [
        i
        for i, r in enumerate(rows)
        if not r.get("published") and os.path.exists(os.path.join(vtt_dir, r["id"] + ".en.vtt"))
    ]
    print("need dates:", len(todo), "of", len(rows), "proxies:", len(proxies), flush=True)
    with cf.ThreadPoolExecutor(WORKERS) as ex:
        futs = {ex.submit(fetch_date, rows[i]["id"]): i for i in todo}
        done = 0
        for f in cf.as_completed(futs):
            i = futs[f]
            d = f.result()
            if d:
                rows[i]["published"] = d
            done += 1
            if done % 25 == 0:
                found = sum(1 for r in rows if r.get("published"))
                print(f"progress {done}/{len(todo)} with_date={found}", flush=True)
    with open(META, "w") as fh:
        for r in rows:
            fh.write(json.dumps(r, ensure_ascii=False) + "\n")
    print("with date:", sum(1 for r in rows if r.get("published")), "/", len(rows), flush=True)


if __name__ == "__main__":
    main()
