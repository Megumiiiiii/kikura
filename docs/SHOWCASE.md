# Showcase run — The Theo Archive

**Source:** `Theo - t3.gg` (YouTube), latest 213 videos — 120.2 hours.
**One request to `subq-savant-1.4`** via `https://api.subq.ai/v1`:

| | |
|---|---|
| Episodes in context | 213 |
| Archive tokens packed | 2,128,135 |
| Prompt tokens (reported) | 2,092,819 |
| Completion tokens (incl. reasoning) | 20,770 |
| Wall time | 378.8 s (streamed, `reasoning_effort: low`, `max_tokens: 64000`) |
| **Requests** | **1** |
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

## RAG ablation (honest baseline)

Questions derived from the verified findings, chunked archive (1,200 chars/chunk),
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

kikura rag --archive data/theo/archive.json --report data/theo/report.json --out data/theo/rag.json \
  --provider openrouter --model nvidia/nemotron-3-ultra-550b-a55b:free \
  --reasoning low --top-k 8 --chunk-chars 1200 --max-tokens 900

kikura showcase --archive data/theo/archive.json --report data/theo/report.json \
  --rag data/theo/rag.json --out app/public/showcase.json
```

The precomputed `app/public/showcase.json` in the repo is exactly this run.
