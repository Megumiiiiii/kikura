# Kikura desktop & mobile app (Tauri v2)

A real local workspace — **not** the web showcase. The showcase stays at
https://kikura.megumii.xyz (Vercel); this app is the tool you actually use.

The React UI lives in `desktop/ui` (`app/` is only the hosted showcase). The
Tauri shell links `kikura-core` and exposes native commands backed by the same
Rust engine as the CLI.

## What the app does

1. **Ingest** a local folder of transcripts (`.vtt` / `.srt` / `.txt`), an RSS
   feed with transcripts, an Apple Podcasts show, or a YouTube channel (via
   `yt-dlp`).
2. Pick an **OpenAI-compatible provider** — presets for OpenCode Go, SubQ
   Savant, OpenCode Zen, CommandCode, OpenRouter, or a custom/local endpoint —
   and enter the model, base URL and API key (kept in memory only; not written
   to disk).
3. Run the **whole-archive forensic analysis** (mind changes, abandoned
   predictions, phantom debates) in one request, with deterministic citation
   verification and timestamps that open the original video.
4. Optionally **generate substantive episode summaries** for the videos cited
   by the findings, and run the **chunked-RAG ablation** for comparison.
5. Everything is saved under the app data directory
   (`…/ai.kikura.app/workspace/`: `archive.json`, `report.json`,
   `summary.json`, `rag.json`) and restored on next launch.

## Build locally

Prerequisites: Rust stable, Node 20+, Tauri v2 system deps.

```bash
npm --prefix desktop ci
npm --prefix desktop/ui ci
npm --prefix desktop run tauri -- dev
npm --prefix desktop run tauri -- build --bundles nsis   # or dmg / deb,appimage
```

Tauri's `beforeBuildCommand` builds `desktop/ui` into `desktop/ui/dist` and
bundles it into the native app. Android:

```bash
npm --prefix desktop run tauri -- android init --ci
npm --prefix desktop run tauri -- android build --apk --target aarch64 --ci
```

## Why the UI is local-first

Media platforms bot-block datacenter IPs. Running the app on the user's own
device means YouTube / podcast ingest uses a residential IP, while the hosted
web showcase is a real SubQ Savant run baked into `showcase.json`.
