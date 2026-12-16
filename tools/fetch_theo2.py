#!/usr/bin/env python3
"""Fast showcase-archive fetcher: YouTube auto-captions via youtube-transcript-api
through a rotating proxy pool (VPS IP is bot-blocked by YouTube; home IPs work).

Writes WebVTT files into data/theo/vtt/<id>.en.vtt so the Rust ingestor can read them.
"""
import concurrent.futures as cf
import json
import os
import random
import re
import sys
import threading
import time
import urllib.request

# default socket timeout for requests
import requests
_orig_request = requests.Session.request
def _patched_request(self, method, url, **kw):
    kw.setdefault("timeout", 6)
    return _orig_request(self, method, url, **kw)
requests.Session.request = _patched_request

from youtube_transcript_api import YouTubeTranscriptApi
from youtube_transcript_api.proxies import GenericProxyConfig

ROOT = "/home/ubuntu/subq-contest/data/theo"
VTT_DIR = os.path.join(ROOT, "vtt")
PROXY_FILE = os.path.join(ROOT, "proxies.txt")
META = os.path.join(ROOT, "videos.jsonl")
CAP = int(os.environ.get("CAP", "240"))
WORKERS = int(os.environ.get("WORKERS", "10"))

os.makedirs(VTT_DIR, exist_ok=True)
lock = threading.Lock()
good_proxies = []
probe_video = "UJMrCTgJi0I"


def log(*a):
    with lock:
        print(time.strftime("%H:%M:%S"), *a, flush=True)


def fetch_text(url, timeout=15):
    req = urllib.request.Request(url, headers={"User-Agent": "Mozilla/5.0"})
    with urllib.request.urlopen(req, timeout=timeout) as r:
        return r.read().decode("utf-8", "ignore")


def candidates():
    c = set()
    ipre = re.compile(r"^\d{1,3}(\.\d{1,3}){3}:\d+$")
    if os.path.exists(PROXY_FILE):
        for l in open(PROXY_FILE):
            l = re.sub(r"^https?://", "", l.strip())
            if ipre.match(l):
                c.add("http://" + l)
    sources = [
        "https://api.proxyscrape.com/v4/free-proxy-list/get?request=display_proxies&protocol=http&proxy_format=protocolipport&format=text&anonymity=elite",
        "https://raw.githubusercontent.com/TheSpeedX/PROXY-List/master/http.txt",
        "https://raw.githubusercontent.com/monosans/proxy-list/main/proxies/http.txt",
    ]
    for s in sources:
        try:
            for l in fetch_text(s).splitlines():
                l = re.sub(r"^https?://", "", l.strip())
                if ipre.match(l):
                    c.add("http://" + l)
        except Exception:
            pass
    return list(c)


def probe(px):
    try:
        api = YouTubeTranscriptApi(proxy_config=GenericProxyConfig(http_url=px, https_url=px))
        tr = api.fetch(probe_video, languages=["en"])
        if len(tr.snippets) > 50:
            return px
    except Exception:
        return None
    return None


def refresh_pool(verbose=True):
    global good_proxies
    cands = candidates()
    if len(cands) > 1200:
        cands = random.sample(cands, 1200)
    if verbose:
        log("probing", len(cands), "proxy candidates")
    alive = []
    with cf.ThreadPoolExecutor(100) as ex:
        for r in ex.map(probe, cands):
            if r:
                alive.append(r)
    with lock:
        good_proxies = list(dict.fromkeys(alive + good_proxies))
        with open(PROXY_FILE, "w") as f:
            f.write("\n".join(good_proxies) + "\n")
    log("good proxies:", len(good_proxies))
    return good_proxies


def esc(s):
    return s.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")


def fmt_ts(t):
    t = max(0.0, float(t))
    h = int(t // 3600)
    m = int((t % 3600) // 60)
    s = t % 60
    return f"{h:02d}:{m:02d}:{s:06.3f}"


def snippets_to_vtt(snips):
    out = ["WEBVTT", ""]
    for sn in snips:
        start = sn["start"]
        end = start + max(0.2, sn.get("duration", 1.0))
        text = re.sub(r"\s+", " ", esc(sn["text"] or "")).strip()
        if not text:
            continue
        out.append(f"{fmt_ts(start)} --> {fmt_ts(end)}")
        out.append(text)
        out.append("")
    return "\n".join(out)


def fetch_one(video_id):
    path = os.path.join(VTT_DIR, video_id + ".en.vtt")
    if os.path.exists(path) and os.path.getsize(path) > 500:
        return video_id, "cached"
    for attempt in range(4):
        with lock:
            pool = list(good_proxies)
        if not pool:
            time.sleep(2)
            refresh_pool(False)
            continue
        px = random.choice(pool)
        try:
            api = YouTubeTranscriptApi(proxy_config=GenericProxyConfig(http_url=px, https_url=px))
            tr = api.fetch(video_id, languages=["en"])
            snips = [{"start": s.start, "duration": s.duration, "text": s.text} for s in tr.snippets]
            if not snips:
                return video_id, "empty"
            vtt = snippets_to_vtt(snips)
            tmp = path + ".tmp"
            with open(tmp, "w") as f:
                f.write(vtt)
            os.replace(tmp, path)
            return video_id, "ok"
        except Exception as e:
            name = type(e).__name__
            if name in ("IpBlocked", "RequestBlocked"):
                with lock:
                    if px in good_proxies:
                        good_proxies.remove(px)
                continue
            time.sleep(0.5)
    return video_id, "fail"


def main():
    rows = [json.loads(l) for l in open(META) if l.strip()][:CAP]
    log(f"target {len(rows)} videos, cap={CAP}")
    refresh_pool(True)
    done = fails = 0
    with cf.ThreadPoolExecutor(WORKERS) as ex:
        futs = {ex.submit(fetch_one, v["id"]): v for v in rows}
        for fut in cf.as_completed(futs):
            vid, st = fut.result()
            done += 1
            if st == "fail":
                fails += 1
            if done % 20 == 0:
                log(f"progress {done}/{len(rows)} fail={fails} pool={len(good_proxies)}")
    # retry failures once
    log(f"pass done: fail={fails}; refreshing pool and retrying failures")
    refresh_pool(True)
    done2 = fails2 = 0
    with cf.ThreadPoolExecutor(WORKERS) as ex:
        futs = {ex.submit(fetch_one, v["id"]): v for v in rows}
        for fut in cf.as_completed(futs):
            vid, st = fut.result()
            done2 += 1
            if st == "fail":
                fails2 += 1
    log(f"DONE ok={sum(1 for v in rows if os.path.exists(os.path.join(VTT_DIR, v['id']+'.en.vtt')))}/{len(rows)} fail={fails2}")


if __name__ == "__main__":
    main()
