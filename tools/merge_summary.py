#!/usr/bin/env python3
"""Merge Kikura summary-mode reports (overview + episode-gist batches) into one
AnalyzeReport-shaped JSON that `kikura showcase --summary-report` understands.

Usage:
  merge_summary.py --overview overview.json --out summary_report.json \
      --parts summary_part1.json summary_part2.json ... [--missing summary_missing.json]
"""
import argparse
import json


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--overview", required=True)
    ap.add_argument("--parts", nargs="+", required=True)
    ap.add_argument("--missing", nargs="*", default=[])
    ap.add_argument("--out", required=True)
    a = ap.parse_args()

    ov = json.load(open(a.overview, encoding="utf-8"))
    batches = [json.load(open(p, encoding="utf-8")) for p in a.parts + a.missing]
    allr = [ov] + batches
    summaries = []
    for r in batches:
        summaries.extend(r["findings"]["episode_summaries"])

    out = {
        "provider": ov.get("provider", "subq"),
        "model": ov.get("model", "subq-savant-1.4"),
        "prompt_tokens": sum(r.get("prompt_tokens", 0) for r in allr),
        "completion_tokens": sum(r.get("completion_tokens", 0) for r in allr),
        "elapsed_ms": sum(r.get("elapsed_ms", 0) for r in allr),
        "bundle_tokens": max((r.get("bundle_tokens", 0) for r in allr), default=0),
        "episodes": max((r.get("episodes", 0) for r in allr), default=0),
        "requests": len(allr),
        "findings": {
            "archive_summary": ov["findings"].get("archive_summary", ""),
            "episode_summaries": summaries,
            "mind_changes": [],
            "abandoned_predictions": [],
            "phantom_debates": [],
        },
        "verification": {"citations_total": 0, "citations_verified": 0, "citations_rejected": 0},
    }
    json.dump(out, open(a.out, "w", encoding="utf-8"), ensure_ascii=False)
    print(
        f"merged {len(summaries)} episode summaries + {len(out['findings']['archive_summary'])}-char overview "
        f"from {len(allr)} requests -> {a.out}"
    )


if __name__ == "__main__":
    main()
