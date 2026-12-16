//! Kikura CLI — ingest, pack, analyze, verify, benchmark, build showcase, serve.

use anyhow::{anyhow, Context, Result};
use clap::{Parser, Subcommand};
use kikura_core::analyze::{analyze, analyze_overview, analyze_summary, verify_report};
use kikura_core::ingest::{
    archive_from_vtt_dir, load_archive, local_dir_ingest, resolve_apple_feed, rss_ingest, save_archive,
    youtube_ingest, YoutubeOpts,
};
use kikura_core::model::AnalyzeReport;
use kikura_core::pack::pack_archive;
use kikura_core::provider::{load_env_file, Provider};
use kikura_core::rag::{run_baseline, RagReport};
use kikura_core::showcase::build_showcase;
use std::path::{Path, PathBuf};

#[derive(Parser)]
#[command(name = "kikura", version, about = "Whole-archive podcast & video mind-change explorer (SubQ Savant long context)")]
struct Cli {
    /// Optional dotenv file with provider keys (default: ./.env then ~/.hermes/.env)
    #[arg(long, global = true)]
    env_file: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Ingest a YouTube channel / playlist into an archive (needs yt-dlp)
    IngestYoutube {
        #[arg(long)]
        channel: String,
        #[arg(long)]
        dir: PathBuf,
        #[arg(long)]
        show: String,
        #[arg(long, default_value_t = 500)]
        limit: usize,
        #[arg(long)]
        proxy: Option<String>,
        #[arg(long, default_value = "yt-dlp")]
        yt_dlp: String,
        #[arg(long, default_value = "en.*")]
        lang: String,
        /// Disable the automatic public-proxy fallback (which kicks in when
        /// YouTube bot-blocks this IP)
        #[arg(long)]
        no_auto_proxy: bool,
        #[arg(long, default_value_t = 8)]
        workers: usize,
        /// Also write archive.json in the parent dir
        #[arg(long)]
        archive: Option<PathBuf>,
    },
    /// Ingest a podcast RSS feed (episodes with <podcast:transcript>)
    IngestRss {
        #[arg(long)]
        url: String,
        #[arg(long)]
        out: PathBuf,
        #[arg(long, default_value_t = 500)]
        limit: usize,
    },
    /// Resolve an Apple Podcasts show URL to its RSS feed and ingest it
    IngestApple {
        #[arg(long)]
        url: String,
        #[arg(long)]
        out: PathBuf,
        #[arg(long, default_value = "us")]
        country: String,
        #[arg(long, default_value_t = 500)]
        limit: usize,
    },
    /// Build an archive from a folder of .vtt/.srt/.txt files
    IngestDir {
        #[arg(long)]
        dir: PathBuf,
        #[arg(long)]
        show: String,
        #[arg(long)]
        out: PathBuf,
    },
    /// Build an archive from a folder of YouTube VTTs + videos.jsonl metadata
    IngestVtt {
        #[arg(long)]
        dir: PathBuf,
        #[arg(long)]
        show: String,
        #[arg(long)]
        out: PathBuf,
    },
    /// Print archive stats
    Info {
        #[arg(long)]
        archive: PathBuf,
    },
    /// Pack the whole archive into one XML bundle for a single request
    Pack {
        #[arg(long)]
        archive: PathBuf,
        #[arg(long)]
        out: PathBuf,
        #[arg(long, default_value_t = 3_200_000)]
        budget_tokens: usize,
    },
    /// Run the single long-context analysis request + verification
    Analyze {
        #[arg(long)]
        archive: PathBuf,
        #[arg(long)]
        out: PathBuf,
        #[arg(long, default_value = "subq")]
        provider: String,
        #[arg(long)]
        model: Option<String>,
        #[arg(long, default_value_t = 3_200_000)]
        budget_tokens: usize,
        #[arg(long)]
        max_tokens: Option<u32>,
        #[arg(long)]
        reasoning: Option<String>,
        /// full = forensic findings + summary in one pass; summary = whole-archive summary only
        #[arg(long, default_value = "full")]
        mode: String,
    },
    /// Re-run deterministic citation verification on a saved report
    Verify {
        #[arg(long)]
        archive: PathBuf,
        #[arg(long)]
        report: PathBuf,
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Run the chunked-RAG ablation benchmark
    Rag {
        #[arg(long)]
        archive: PathBuf,
        #[arg(long)]
        report: PathBuf,
        #[arg(long)]
        out: PathBuf,
        #[arg(long, default_value = "commandcode")]
        provider: String,
        #[arg(long)]
        model: Option<String>,
        #[arg(long, default_value_t = 8)]
        top_k: usize,
        #[arg(long, default_value_t = 1200)]
        chunk_chars: usize,
        #[arg(long, default_value_t = 0)]
        limit_queries: usize,
        #[arg(long, default_value_t = 400)]
        max_tokens: u32,
        #[arg(long)]
        reasoning: Option<String>,
    },
    /// Build the showcase JSON consumed by the web/desktop/mobile UI
    Showcase {
        #[arg(long)]
        archive: PathBuf,
        #[arg(long)]
        report: PathBuf,
        /// Optional separate summary-only report (merged into the showcase + run stats)
        #[arg(long)]
        summary_report: Option<PathBuf>,
        #[arg(long)]
        rag: Option<PathBuf>,
        #[arg(long)]
        out: PathBuf,
    },
    /// Serve a static directory + optional API on localhost
    Serve {
        #[arg(long)]
        dir: PathBuf,
        #[arg(long, default_value_t = 8787)]
        port: u16,
    },
}

fn load_env(cli: &Cli) {
    if let Some(p) = &cli.env_file {
        load_env_file(p);
        return;
    }
    let local = PathBuf::from(".env");
    if local.exists() {
        load_env_file(&local);
        return;
    }
    if let Some(home) = std::env::var_os("HOME") {
        let p = PathBuf::from(home).join(".hermes/.env");
        if p.exists() {
            load_env_file(&p);
        }
    }
}

fn read_json<T: serde::de::DeserializeOwned>(p: &Path) -> Result<T> {
    let s = std::fs::read_to_string(p).with_context(|| format!("read {}", p.display()))?;
    serde_json::from_str(&s).with_context(|| format!("parse JSON {}", p.display()))
}

fn write_json<T: serde::Serialize>(v: &T, p: &Path) -> Result<()> {
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent).ok();
    }
    std::fs::write(p, serde_json::to_string_pretty(v)?)?;
    Ok(())
}

fn main() {
    if let Err(e) = run() {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    load_env(&cli);
    match cli.cmd {
        Cmd::IngestYoutube { channel, dir, show, limit, proxy, yt_dlp, lang, archive, no_auto_proxy, workers } => {
            let opts = YoutubeOpts {
                proxy,
                auto_proxy: !no_auto_proxy,
                limit,
                lang,
                yt_dlp,
                workers,
                verbose: true,
            };
            let n = youtube_ingest(&channel, &dir, &opts)?;
            println!("fetched {n} transcripts into {}", dir.display());
            let arc = archive_from_vtt_dir(&dir, &show, "youtube")?;
            println!("archive: {} episodes", arc.episodes.len());
            if let Some(a) = archive {
                save_archive(&arc, &a)?;
                println!("wrote {}", a.display());
            }
        }
        Cmd::IngestRss { url, out, limit } => {
            let (n, skipped) = rss_ingest(&url, &out, limit)?;
            println!("rss: {n} episodes with transcripts, {skipped} skipped (no transcript)");
        }
        Cmd::IngestApple { url, out, country, limit } => {
            let feed = resolve_apple_feed(&url, &country)?;
            println!("apple feed: {feed}");
            let (n, skipped) = rss_ingest(&feed, &out, limit)?;
            println!("rss: {n} episodes with transcripts, {skipped} skipped");
        }
        Cmd::IngestDir { dir, show, out } => {
            let n = local_dir_ingest(&dir, &show, &out)?;
            println!("local: {n} documents -> {}", out.display());
        }
        Cmd::IngestVtt { dir, show, out } => {
            let arc = archive_from_vtt_dir(&dir, &show, "youtube")?;
            save_archive(&arc, &out)?;
            println!("archive: {} episodes -> {}", arc.episodes.len(), out.display());
        }
        Cmd::Info { archive } => {
            let a = load_archive(&archive)?;
            let tokens: usize = a.episodes.iter().map(|e| kikura_core::token::estimate_tokens(&e.text())).sum();
            let secs: f64 = a.episodes.iter().filter_map(|e| e.duration_s).sum();
            println!(
                "show: {}\nepisodes: {}\nest tokens: ~{}\nhours: {:.1}",
                a.show,
                a.episodes.len(),
                tokens,
                secs / 3600.0
            );
        }
        Cmd::Pack { archive, out, budget_tokens } => {
            let a = load_archive(&archive)?;
            let p = pack_archive(&a, budget_tokens);
            std::fs::write(&out, &p.xml)?;
            println!(
                "packed {} episodes, ~{} tokens, truncated={} -> {}",
                p.included_episodes, p.tokens, p.truncated, out.display()
            );
        }
        Cmd::Analyze { archive, out, provider, model, budget_tokens, max_tokens, reasoning, mode } => {
            let a = load_archive(&archive)?;
            let mut p = Provider::preset(&provider, model.as_deref())?;
            if let Some(r) = reasoning {
                p = p.with_reasoning(&r);
            }
            println!("analyzing {} episodes with {} / {} (mode={}) ...", a.episodes.len(), p.name, p.model, mode);
            let report = if mode == "summary" {
                analyze_summary(&p, &a, budget_tokens, max_tokens)?
            } else if mode == "overview" {
                analyze_overview(&p, &a, budget_tokens, max_tokens)?
            } else {
                analyze(&p, &a, budget_tokens, max_tokens)?
            };
            write_json(&report, &out)?;
            println!(
                "findings: {} mind_changes, {} abandoned, {} debates, {} summaries | citations {}/{} verified | {}->{} tok in {} ms",
                report.findings.mind_changes.len(),
                report.findings.abandoned_predictions.len(),
                report.findings.phantom_debates.len(),
                report.findings.episode_summaries.len(),
                report.verification.citations_verified,
                report.verification.citations_total,
                report.prompt_tokens,
                report.completion_tokens,
                report.elapsed_ms
            );
            println!("wrote {}", out.display());
        }
        Cmd::Verify { archive, report, out } => {
            let a = load_archive(&archive)?;
            let mut r: AnalyzeReport = read_json(&report)?;
            verify_report(&mut r, &a);
            let dest = out.unwrap_or(report);
            write_json(&r, &dest)?;
            println!(
                "verified {}/{} citations -> {}",
                r.verification.citations_verified, r.verification.citations_total, dest.display()
            );
        }
        Cmd::Rag { archive, report, out, provider, model, top_k, chunk_chars, limit_queries, max_tokens, reasoning } => {
            let a = load_archive(&archive)?;
            let r: AnalyzeReport = read_json(&report)?;
            let mut p = Provider::preset(&provider, model.as_deref())?;
            if let Some(rs) = reasoning {
                p = p.with_reasoning(&rs);
            }
            println!("rag baseline with {} / {} (k={}, chunk={})", p.name, p.model, top_k, chunk_chars);
            let rep = run_baseline(&p, &a, &r.findings, chunk_chars, top_k, Some(max_tokens), limit_queries)?;
            write_json(&rep, &out)?;
            println!(
                "rag: {} queries, avg quote recall {:.2}, quote hit {:.0}%, episode hit {:.0}%",
                rep.queries.len(),
                rep.avg_quote_recall,
                rep.quote_hit_rate * 100.0,
                rep.episode_hit_rate * 100.0
            );
        }
        Cmd::Showcase { archive, report, summary_report, rag, out } => {
            let a = load_archive(&archive)?;
            let mut r: AnalyzeReport = read_json(&report)?;
            if let Some(sr) = summary_report {
                let s: AnalyzeReport = read_json(&sr)?;
                r.findings.archive_summary = s.findings.archive_summary;
                r.findings.episode_summaries = s.findings.episode_summaries;
                r.prompt_tokens += s.prompt_tokens;
                r.completion_tokens += s.completion_tokens;
                r.elapsed_ms += s.elapsed_ms;
                r.bundle_tokens = r.bundle_tokens.max(s.bundle_tokens);
                r.requests += s.requests.max(1);
                println!(
                    "merged summary report: {} episode summaries, {} overview chars",
                    r.findings.episode_summaries.len(),
                    r.findings.archive_summary.chars().count()
                );
            }
            let rag_rep: Option<RagReport> = match rag {
                Some(p) => Some(read_json(&p)?),
                None => None,
            };
            let v = build_showcase(&a, &r, rag_rep.as_ref());
            write_json(&v, &out)?;
            println!("showcase -> {}", out.display());
        }
        Cmd::Serve { dir, port } => serve_static(&dir, port)?,
    }
    Ok(())
}

fn serve_static(dir: &Path, port: u16) -> Result<()> {
    use tiny_http::{Header, Response, Server};
    if !dir.is_dir() {
        return Err(anyhow!("not a directory: {}", dir.display()));
    }
    let server = Server::http(format!("0.0.0.0:{port}")).map_err(|e| anyhow!("bind {port}: {e}"))?;
    println!("serving {} at http://127.0.0.1:{port}", dir.display());
    for req in server.incoming_requests() {
        let url_path = req.url().split('?').next().unwrap_or("/");
        let rel = if url_path == "/" { "index.html" } else { url_path.trim_start_matches('/') };
        let mut file = dir.join(rel).to_string_lossy().to_string();
        let mut path = dir.join(rel);
        if !path.exists() {
            path = dir.join("index.html");
            file = path.to_string_lossy().to_string();
        }
        match std::fs::File::open(&path) {
            Ok(f) => {
                let ctype = match file.rsplit('.').next().unwrap_or("") {
                    "html" => "text/html; charset=utf-8",
                    "js" | "mjs" => "text/javascript",
                    "css" => "text/css",
                    "json" => "application/json",
                    "svg" => "image/svg+xml",
                    "png" => "image/png",
                    "ico" => "image/x-icon",
                    "woff2" => "font/woff2",
                    _ => "application/octet-stream",
                };
                let header = Header::from_bytes("Content-Type", ctype).unwrap();
                let _ = req.respond(Response::from_file(f).with_header(header));
            }
            Err(_) => {
                let _ = req.respond(Response::from_string("not found").with_status_code(404));
            }
        }
    }
    Ok(())
}
