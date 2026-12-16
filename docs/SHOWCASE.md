# Showcase run — The Theo Archive

**Source:** `Theo - t3.gg` (YouTube), latest 213 videos — 120.2 hours.
**One request to `subq-savant-1.4`** via `https://api.subq.ai/v1`:

| | |
|---|---|
| Episodes in context | 213 |
| Archive tokens packed | 2.128.135 |
| Forensic pass (findings) | 1 request: 2.092.819 prompt → 20.770 completion tokens (incl. reasoning), 378.8 s — 3 mind changes, 2 abandoned predictions, 2 phantom debates |
| Featured summaries (separate tab) | 1 separate request over the 12 episodes cited by the findings: 124.641 bundle tokens → 124.402 prompt → 6.203 completion tokens, 203.9 s — substantive per-video summary + 3–5 key points + takeaway |
| Totals | **2 requests**, 2.217.221 prompt tokens, 26.973 completion tokens, 9m 43s wall across both tabs (forensic stats shown alone in the hero: 1 request) |
| Citations | 12 / 12 verified verbatim (deterministic verifier) |

## Findings

### Mind changes (3)

1. **Google DeepMind's coding models.** A week after saying *"I cannot respect the
   engineering opinions of anyone who thinks this model is usable for real-world
   engineering work"*, he called the next Gemini release *"a really good release
   and has fundamentally changed my tone around DeepMind and Google."*
2. **The viability of open weight models.** From *"I love the open weight models"*
   (start of 2026) to *"I have fully stopped betting on good open weight models
   because I do not think we will get them to the level that we need today."*
3. **Whether Claude Code is usable.** *"Claude Code is no longer usable"* →
   two months later a video about *"the good parts of Claude Code."*

### Abandoned predictions (2)

1. *"we'll have our first top 20 indie game on Steam that was built entirely with AI"* — never revisited.
2. Agent loops becoming *"pretty cheap"* within a year — later coverage is the opposite (compute scarcity, rising cost).

### Phantom debates (2)

1. **Local AI:** PewDiePie's case for running your own local AI vs Theo's *"I think the local model thing is really overrated and dumb."*
2. **Disposable AI-written code:** the Codeberg critique of unmaintained LLM code vs Theo's *"code is so goddamn cheap"* argument.

## Summaries tab (separate pass, 12 featured videos)

A separate single request summarizes the **12 episodes cited by the findings**
(the before/after episodes of the 3 mind changes, the 2 abandoned predictions,
and both sides of the 2 phantom debates). Each video gets a substantive 2–4
sentence summary, 3–5 concrete key points, and a 1-sentence takeaway — enough
to understand the video without watching it. The 213-episode archive covers too
many different topics for one synthetic overview to be meaningful, so there is
**no archive-wide overview**; summaries are strictly per video and never
conflate episodes.

The separate pass is kept out of the hero's single-request forensic stats
(124.402 prompt → 6.203 completion tokens, 203.9 s, `max_tokens: 24000`).

## RAG ablation (honest baseline)

Questions derived from the verified findings, chunked archive (1.200 chars/chunk),
BM25 top-8 retrieved chunks, answered by `nvidia/nemotron-3-ultra-550b-a55b:free`:

- avg quote token recall: **55%**
- quote hit-rate (≥ 60% of the quote recovered): **43%** (3 / 7)
- right-episode hit-rate: **29%** (2 / 7)

Savant, seeing the whole archive in one request: **12 / 12 quotes verbatim (100%)**.

## Reproduce

```bash
# 213 videos, newest 213 from the channel (needs yt-dlp + residential IP)
kikura ingest-youtube --channel https://www.youtube.com/@theo/videos \
  --dir data/theo/vtt --show "Theo - t3.gg" --limit 240 --archive data/theo/archive.json

kikura pack --archive data/theo/archive.json --out data/theo/bundle.xml --budget-tokens 3600000

KIKURA_STREAM=1 kikura analyze --archive data/theo/archive.json --out data/theo/report.json \
  --provider subq --reasoning low --max-tokens 64000 --budget-tokens 3600000

# featured summaries: substantive per-video breakdowns for the 12 cited episodes
KIKURA_STREAM=1 kikura analyze --mode summary --archive data/theo/parts/featured_12.json \
  --out data/theo/summary_featured_12.json --provider subq --reasoning low \
  --max-tokens 24000 --budget-tokens 900000

kikura rag --archive data/theo/archive.json --report data/theo/report.json --out data/theo/rag.json \
  --provider openrouter --model nvidia/nemotron-3-ultra-550b-a55b:free \
  --reasoning low --top-k 8 --chunk-chars 1200 --max-tokens 900

kikura showcase --archive data/theo/archive.json --report data/theo/report.json \
  --summary-report data/theo/summary_featured_12.json \
  --rag data/theo/rag.json --out app/public/showcase.json
```

The precomputed `app/public/showcase.json` in the repo is exactly this run.
