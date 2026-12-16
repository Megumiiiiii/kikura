# Kikura

**Live demo:** **https://kikura.megumii.xyz** · alias https://kikura.vercel.app
(static showcase, no API key needed — click any `▶ timestamp` to jump to the second in the original video)

**Whole-archive mind-change explorer for podcasts and video.** Drop in an entire
show — every episode, hours of transcript, millions of tokens — and get back the
things nobody can see episode-by-episode: opinions that quietly flipped, confident
predictions that were never revisited, and two people arguing opposite sides of
the same question without ever being in the same room. A separate **Summaries** tab
adds substantive per-video breakdowns (paragraph + key points + takeaway) for the
featured videos cited by those findings.

Every quote is checked verbatim against the raw transcript and links to the
exact second it was said.

Built with **SubQ Savant 1.4** (4M-token context window) — the whole forensic
analysis is **one request**, no chunking, no vector DB, no RAG.

---

## How Kikura uses SubQ Savant

| | |
|---|---|
| Model | `subq-savant-1.4` via `https://api.subq.ai/v1` (Chat Completions) |
| Context sent in one request | the entire archive, packed as one XML bundle (`<episode id title date dur url>` + `[HH:MM:SS] text`) |
| Forensic pass (findings) | *The Theo Archive* — **213 videos** (120.2 hours), packed to **2.128.135 tokens**, sent as **one request**: 2.092.819 prompt → 20.770 completion tokens (incl. reasoning), 379 s, `reasoning_effort: low`, SSE streamed. Returns 3 mind changes, 2 abandoned predictions, 2 phantom debates — **12 / 12 quotes verified verbatim** |
| Featured summaries (separate **Summaries** tab) | 1 separate request over the **12 episodes cited by those findings** (124.641 bundle tokens → 124.402 prompt → 6.203 completion, 204 s, `max_tokens: 24000`): a substantive 2–4 sentence summary, 3–5 concrete key points, and a 1-sentence takeaway for each of those videos. Kept out of the single-request forensic stats and not an archive-wide overview — the 213 videos cover too many different topics for one synthetic overview to be meaningful. |
| Combined usage (both tabs) | **2 requests**, 2.217.221 prompt tokens, 26.973 completion tokens, 9m 43s wall. Every request carries the full episode transcripts; no vector DB, no retrieval, no RAG. |
| Reasoning / limits | `reasoning_effort: low`, `max_tokens: 64000` (forensic) / `24000` (featured summaries), SSE streaming (`stream: true`) |
| Follow-ups | optional `prompt_cache_key` reuse for cheaper repeated passes |

The forensic system prompt + a `REMINDER:` after the archive asks for strict JSON
with `mind_changes`, `abandoned_predictions`, `phantom_debates` and demands
**only verbatim contiguous excerpts** with the episode id they came from. The
summaries pass asks for `episode_summaries` objects `{episode_id, summary,
key_points, takeaway}` for a selected subset of episodes (each summarized
individually, never conflated); the CLI parses them tolerantly (trailing commas,
stray `,"}`, a missing `}`/`]` now and then) and drops any id not in the archive.

The model is never trusted on quotes: `kikura verify` re-checks every quote
against the raw transcript deterministically (normalized exact substring, then
word-level Levenshtein window at ≥ 0.88 similarity) and recovers the timestamp
from the matched byte offset. Unverified quotes stay flagged as unverified.

### Why a small-context model + RAG can't do this

- **Abandoned predictions** are defined by what is *absent* from the recent
  archive. Retrieval only returns similar text; it cannot return "what never
  came back".
- **Cross-episode phantom debates** pair a claim from episode #12 with a
  contradicting claim from episode #187 that share no lexical overlap.
- **Mind changes** need both the before and after *and* the knowledge that no
  third statement reconciles them — a global property of the whole corpus.

Kikura measures this honestly: `kikura rag` runs a chunked BM25 retrieval
baseline on the same archive with the same findings turned into questions, and
records quote-token recall, quote hit-rate (≥ 60% of the quoted words
recovered) and right-episode hit-rate. `showcase.json` carries both sides.

**Measured on the showcase (Theo Archive, December 2026 run):**

| | Savant whole-archive (2.092.819 tokens, 1 request) | Chunked RAG (top-8 × 1.2k chars, BM25) |
|---|---|---|
| Questions answered | 7 findings in 1 request | 7 separate questions |
| Quotes recovered verbatim | **12 / 12 (100%)** | avg quote token recall **55%** |
| Quote hit-rate (≥ 60% of the quote recovered) | 100% | **43%** (3 / 7) |
| Named the right episode | 100% | **29%** (2 / 7) |

The RAG baseline model is a strong open-weights model
(`nvidia/nemotron-3-ultra-550b-a55b:free` via OpenRouter) — the gap is the
retrieval, not a weak model.

## Screenshots

| | |
|---|---|
| ![mind changes](docs/screenshots/mind-changes.png) | ![abandoned](docs/screenshots/abandoned.png) |
| ![phantom](docs/screenshots/phantom-debates.png) | ![rag](docs/screenshots/rag-ablation.png) |
| ![summary](docs/screenshots/summary.png) | |

---

## Architecture

```
crates/kikura-core     library: ingest, pack, provider, analyze, verify, rag, showcase
crates/kikura-cli      `kikura` binary — CLI + tiny static server
app/                   React + Vite UI (mobile-first, single column)
desktop/               Tauri v2 shell (desktop + Android) — optional packaging
tools/                 bulk showcase-data prep scripts (dev only, not needed to use Kikura)
```

The Rust core is shared by the CLI, the desktop shell and the Android build.
Provider access is OpenAI-compatible and pluggable:

- `subq` (default) — SubQ Savant 1.4, 4M context
- `vercel` — SubQ Savant 1.4 via Vercel AI Gateway (`subquadratic/subq-savant-1.4`)
- `opencode` / `opencode-go` — OpenCode API key / subscription gateway
- `commandcode` — CommandCode API key / subscription gateway
- `openrouter` — OpenRouter
- `custom` — any OpenAI-compatible endpoint (`KIKURA_BASE_URL`, `KIKURA_API_KEY`, `KIKURA_MODEL`)

Keys are read from the environment (or a `.env` file) and never logged.

---

## Quickstart

```bash
cargo build --release
kikura --help
```

Ingest a source:

```bash
# YouTube channel / playlist (needs yt-dlp on PATH; works on residential IPs)
kikura ingest-youtube --channel https://www.youtube.com/@theo/videos \
  --dir data/theo/vtt --show "Theo - t3.gg" --limit 240 --archive data/theo/archive.json

# Podcast RSS (episodes that publish <podcast:transcript>)
kikura ingest-rss --url https://example.com/feed.xml --out data/show/archive.json

# Apple Podcasts show link -> resolve iTunes feed -> RSS
kikura ingest-apple --url https://podcasts.apple.com/us/podcast/.../id1818991486 --out data/show/archive.json

# Loose local .vtt/.srt/.txt files
kikura ingest-dir --dir ./transcripts --show "My Show" --out data/local/archive.json
```

Analyze the whole archive in one request, verify, benchmark, build the UI data:

```bash
export SUBQ_API_KEY=...            # or put it in .env

kikura pack     --archive data/theo/archive.json --out data/theo/bundle.xml --budget-tokens 3400000
kikura analyze  --archive data/theo/archive.json --out data/theo/report.json \
                --provider subq --reasoning low --max-tokens 64000 --budget-tokens 3600000
kikura verify   --archive data/theo/archive.json --report data/theo/report.json

# optional: substantive per-video summaries for the episodes cited by findings
# (featured_12.json = the 12 episode ids referenced in the forensic report)
KIKURA_STREAM=1 kikura analyze --mode summary --archive data/theo/parts/featured_12.json \
  --out data/theo/summary_featured_12.json --provider subq --reasoning low \
  --max-tokens 24000 --budget-tokens 900000

kikura rag      --archive data/theo/archive.json --report data/theo/report.json \
                --provider openrouter --model nvidia/nemotron-3-ultra-550b-a55b:free \
                --top-k 8 --chunk-chars 1200 --max-tokens 900 --out data/theo/rag.json
kikura showcase --archive data/theo/archive.json --report data/theo/report.json \
                --summary-report data/theo/summary_featured_12.json \
                --rag data/theo/rag.json --out app/public/showcase.json
kikura serve    --dir app/dist --port 8787
```

`analyze` is slow on purpose: a multi-million-token request runs for minutes to
tens of minutes. Run it in the background and watch `report.json` appear.

---

## Verification & honesty rules

- **No LLM-asserted quotes.** A citation is shown as `✓ verbatim 100%` only if
  the deterministic verifier found it in the episode transcript. Otherwise it is
  shown as unverified and counted in `verification.rejected`.
- **No fabricated benchmarks.** `rag.json` is produced by real calls to a cheap
  model against BM25-retrieved chunks of the same archive.
- **Small-context models are allowed** for other jobs; the long-context work —
  the one that needs the whole archive in view — is done by SubQ Savant.

---

## Local-first by design

Media platforms bot-block datacenter IPs. Kikura therefore runs its ingest on
your own machine (CLI, desktop app, Android app) and keeps the hosted demo
static: the showcase you click through is a real SubQ Savant run baked to JSON.
For your own archive, run the CLI locally with your own API key.

### Running on a VPS / datacenter IP (YouTube bot wall)

YouTube bot-blocks datacenter IPs (`Sign in to confirm you're not a bot`).
**Kikura handles this automatically**: if the direct yt-dlp attempt is
bot-blocked, `ingest-youtube` pulls a public HTTP proxy list, probes it
(CONNECT :443 timed), downloads the subtitles through rotating proxies in
parallel and drops any proxy that gets blocked — the same path that produced
the Theo Archive from a datacenter VPS. On a residential IP the direct path is
used and nothing changes.

```bash
# default: tries direct, falls back to the public proxy pool automatically
kikura ingest-youtube --channel https://www.youtube.com/@theo/videos \
  --dir data/theo/vtt --show "Theo - t3.gg" --limit 240 --archive data/theo/archive.json

# bring your own proxy, or disable the fallback
kikura ingest-youtube ... --proxy http://host:port
kikura ingest-youtube ... --no-auto-proxy
```

Notes: public proxies are best-effort (they expire and get rate-limited), so
for a full channel expect the fallback to take a few minutes and occasionally
need a second run to top up missed videos (cached transcripts are skipped).
For anything serious, pass your own `--proxy` or run on a residential machine.

---

## Desktop & Android app (Tauri workspace)

`desktop/` is a **real local workspace app** — separate from the web showcase:
ingest local transcript folders / RSS / Apple Podcasts / YouTube, pick any
OpenAI-compatible provider (OpenCode Go, SubQ Savant, OpenRouter, custom…),
run the whole-archive forensic pass + verification locally, generate
substantive summaries for cited episodes, and run the RAG ablation. API keys
stay in memory; archives/reports are saved under the app data directory. See
[`desktop/README.md`](desktop/README.md).

## Builds & releases (GitHub Actions)

- **`beta` branch** — push triggers two preview workflows and uploads short-lived artifacts:
  - `desktop-preview.yml` → Windows NSIS installer artifact (real workspace app)
  - `android-preview.yml` → Android APK artifact (aarch64)
- **`main` branch** — the release lane: push a `vX.Y.Z` tag from `main` (or run
  `release.yml` manually with an existing tag) to build Windows/macOS/Linux desktop
  bundles + Android APK and publish a GitHub Release. `tools/check-version.mjs`
  requires `app/package.json`, `desktop/src-tauri/tauri.conf.json` and
  `desktop/src-tauri/Cargo.toml` to share the tag's version.
- The web showcase keeps deploying to Vercel from `main`.

---

## License

AGPL-3.0-or-later. See [LICENSE](./LICENSE).
