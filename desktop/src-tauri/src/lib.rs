// Kikura desktop / mobile app — real workspace backed by kikura-core.
// Ingests local transcripts / RSS / Apple / YouTube, runs SubQ Savant (or any
// OpenAI-compatible provider) analysis locally, verifies citations, and saves
// the workspace under the app data directory.
use kikura_core::analyze::{analyze, analyze_summary};
use kikura_core::ingest::{
    archive_from_vtt_dir, local_dir_ingest, resolve_apple_feed, rss_ingest, save_archive,
    youtube_ingest, YoutubeOpts,
};
use kikura_core::model::{AnalyzeReport, Archive, Episode};
use kikura_core::provider::Provider;
use kikura_core::rag::{run_baseline, RagReport};
use kikura_core::showcase::build_showcase;
use kikura_core::token::estimate_tokens;
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Manager};

// ---------------------------------------------------------------------------
// Workspace files
// ---------------------------------------------------------------------------

fn workspace_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let base = app.path().app_data_dir().map_err(|e| e.to_string())?;
    let dir = base.join("workspace");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}

fn read_json_opt<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

fn write_json<T: serde::Serialize>(path: &Path, value: &T) -> Result<(), String> {
    let text = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
    std::fs::write(path, text).map_err(|e| e.to_string())
}

fn clear_derived(dir: &Path) {
    for name in ["report.json", "summary.json", "rag.json"] {
        let _ = std::fs::remove_file(dir.join(name));
    }
}

fn archive_meta(archive: &Archive) -> Value {
    let total_secs: f64 = archive.episodes.iter().filter_map(|e| e.duration_s).sum();
    let tokens: usize = archive.episodes.iter().map(|e| estimate_tokens(&e.text())).sum();
    let mut dates: Vec<&str> = archive.episodes.iter().filter_map(|e| e.published.as_deref()).collect();
    dates.sort();
    json!({
        "show": archive.show,
        "episodes": archive.episodes.len(),
        "tokens": tokens,
        "hours": (total_secs / 3600.0 * 10.0).round() / 10.0,
        "date_from": dates.first().copied().unwrap_or(""),
        "date_to": dates.last().copied().unwrap_or(""),
    })
}

fn workspace_state(app: &AppHandle) -> Result<Value, String> {
    let dir = workspace_dir(app)?;
    let archive: Option<Archive> = read_json_opt(&dir.join("archive.json"));
    let report: Option<AnalyzeReport> = read_json_opt(&dir.join("report.json"));
    let summary: Option<AnalyzeReport> = read_json_opt(&dir.join("summary.json"));
    let rag: Option<RagReport> = read_json_opt(&dir.join("rag.json"));

    let archive_value = archive.as_ref().map(archive_meta);
    let view = match (&archive, &report) {
        (Some(a), Some(r)) => Some(build_showcase(a, r, summary.as_ref(), rag.as_ref())),
        _ => None,
    };
    Ok(json!({
        "dir": dir.to_string_lossy(),
        "archive": archive_value,
        "view": view,
    }))
}

fn with_notice(mut state: Value, notice: impl Into<String>) -> Value {
    if let Some(obj) = state.as_object_mut() {
        obj.insert("notice".into(), json!(notice.into()));
    }
    state
}

// ---------------------------------------------------------------------------
// Requests
// ---------------------------------------------------------------------------

#[derive(Deserialize, Clone)]
struct ProviderReq {
    #[serde(default)]
    provider: String,
    #[serde(default)]
    base_url: String,
    #[serde(default)]
    api_key: String,
    #[serde(default)]
    model: String,
    #[serde(default)]
    reasoning: Option<String>,
    #[serde(default)]
    stream: Option<bool>,
}

impl ProviderReq {
    fn stream_enabled(&self) -> bool {
        self.stream.unwrap_or(true)
    }

    fn build(&self) -> Result<Provider, String> {
        let name = if self.provider.trim().is_empty() {
            "custom".to_string()
        } else {
            self.provider.trim().to_lowercase()
        };
        let base_url = self.base_url.trim().trim_end_matches('/').to_string();
        if base_url.is_empty() {
            return Err("Base URL wajib diisi".into());
        }
        let model = self.model.trim().to_string();
        if model.is_empty() {
            return Err("Nama model wajib diisi".into());
        }
        let reasoning_effort = self
            .reasoning
            .as_deref()
            .map(str::trim)
            .filter(|r| !r.is_empty() && *r != "none" && *r != "off")
            .map(str::to_string);
        Ok(Provider {
            name,
            base_url,
            api_key: self.api_key.trim().to_string(),
            model,
            reasoning_effort,
        })
    }
}

fn apply_stream(_provider: &ProviderReq, enabled: bool) {
    // Provider::chat checks KIKURA_STREAM at call time.
    std::env::set_var("KIKURA_STREAM", if enabled { "1" } else { "0" });
}

#[derive(Deserialize)]
struct LocalReq {
    dir: String,
    #[serde(default)]
    show: String,
}

#[derive(Deserialize)]
struct RssReq {
    url: String,
    #[serde(default = "default_rss_limit")]
    limit: usize,
}
fn default_rss_limit() -> usize {
    50
}

#[derive(Deserialize)]
struct AppleReq {
    url: String,
    #[serde(default = "default_country")]
    country: String,
    #[serde(default = "default_rss_limit")]
    limit: usize,
}
fn default_country() -> String {
    "us".into()
}

#[derive(Deserialize)]
struct YoutubeReq {
    channel: String,
    #[serde(default)]
    show: String,
    #[serde(default = "default_yt_limit")]
    limit: usize,
    #[serde(default = "default_lang")]
    lang: String,
    #[serde(default = "default_workers")]
    workers: usize,
    #[serde(default)]
    proxy: String,
    #[serde(default = "default_true")]
    auto_proxy: bool,
    #[serde(default)]
    yt_dlp: String,
}
fn default_yt_limit() -> usize {
    120
}
fn default_lang() -> String {
    "en.*".into()
}
fn default_workers() -> usize {
    6
}
fn default_true() -> bool {
    true
}

#[derive(Deserialize)]
struct AnalyzeReq {
    provider: ProviderReq,
    #[serde(default = "default_budget")]
    budget_tokens: usize,
    #[serde(default = "default_analyze_max")]
    max_tokens: u32,
}
fn default_budget() -> usize {
    3_600_000
}
fn default_analyze_max() -> u32 {
    64_000
}

#[derive(Deserialize)]
struct SummaryReq {
    provider: ProviderReq,
    #[serde(default = "default_summary_budget")]
    budget_tokens: usize,
    #[serde(default = "default_summary_max")]
    max_tokens: u32,
}
fn default_summary_budget() -> usize {
    900_000
}
fn default_summary_max() -> u32 {
    24_000
}

#[derive(Deserialize)]
struct RagReq {
    provider: ProviderReq,
    #[serde(default = "default_top_k")]
    top_k: usize,
    #[serde(default = "default_chunk_chars")]
    chunk_chars: usize,
    #[serde(default = "default_rag_max")]
    max_tokens: u32,
    #[serde(default)]
    limit_queries: usize,
}
fn default_top_k() -> usize {
    8
}
fn default_chunk_chars() -> usize {
    1200
}
fn default_rag_max() -> u32 {
    900
}

async fn run_blocking<F>(f: F) -> Result<Value, String>
where
    F: FnOnce() -> Result<Value, String> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| format!("worker error: {e}"))?
}

// ---------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------

#[tauri::command]
fn workspace_state_cmd(app: AppHandle) -> Result<Value, String> {
    workspace_state(&app)
}

#[tauri::command]
async fn reset_workspace(app: AppHandle) -> Result<Value, String> {
    let app2 = app.clone();
    run_blocking(move || {
        let dir = workspace_dir(&app2)?;
        for name in ["archive.json", "report.json", "summary.json", "rag.json"] {
            let _ = std::fs::remove_file(dir.join(name));
        }
        let _ = std::fs::remove_dir_all(dir.join("vtt"));
        let state = workspace_state(&app2)?;
        Ok(with_notice(state, "Workspace dikosongkan."))
    })
    .await
}

#[tauri::command]
async fn ingest_local(app: AppHandle, req: LocalReq) -> Result<Value, String> {
    let app2 = app.clone();
    run_blocking(move || {
        let dir = workspace_dir(&app2)?;
        clear_derived(&dir);
        let out = dir.join("archive.json");
        let show = if req.show.trim().is_empty() { "Local archive" } else { req.show.trim() };
        let src = Path::new(req.dir.trim());
        if !src.is_dir() {
            return Err(format!("Folder tidak ditemukan: {}", src.display()));
        }
        let n = local_dir_ingest(src, show, &out).map_err(|e| format!("{e:#}"))?;
        if n == 0 {
            let _ = std::fs::remove_file(&out);
            return Err("Tidak ada file .vtt / .srt / .txt yang valid di folder itu.".into());
        }
        let state = workspace_state(&app2)?;
        Ok(with_notice(state, format!("{n} episode di-ingest dari folder lokal.")))
    })
    .await
}

#[tauri::command]
async fn ingest_rss(app: AppHandle, req: RssReq) -> Result<Value, String> {
    let app2 = app.clone();
    run_blocking(move || {
        let dir = workspace_dir(&app2)?;
        clear_derived(&dir);
        let out = dir.join("archive.json");
        let url = req.url.trim();
        if url.is_empty() {
            return Err("URL RSS wajib diisi.".into());
        }
        let (n, skipped) = rss_ingest(url, &out, req.limit.max(1)).map_err(|e| format!("{e:#}"))?;
        if n == 0 {
            let _ = std::fs::remove_file(&out);
            return Err(format!("Tidak ada episode bertranskrip (skipped {skipped})."));
        }
        let state = workspace_state(&app2)?;
        Ok(with_notice(state, format!("{n} episode dari RSS · {skipped} dilewati tanpa transkrip.")))
    })
    .await
}

#[tauri::command]
async fn ingest_apple(app: AppHandle, req: AppleReq) -> Result<Value, String> {
    let app2 = app.clone();
    run_blocking(move || {
        let dir = workspace_dir(&app2)?;
        clear_derived(&dir);
        let out = dir.join("archive.json");
        let url = req.url.trim();
        if url.is_empty() {
            return Err("URL Apple Podcasts wajib diisi.".into());
        }
        let feed = resolve_apple_feed(url, req.country.trim()).map_err(|e| format!("{e:#}"))?;
        let (n, skipped) = rss_ingest(&feed, &out, req.limit.max(1)).map_err(|e| format!("{e:#}"))?;
        if n == 0 {
            let _ = std::fs::remove_file(&out);
            return Err(format!("Feed {feed}: tidak ada episode bertranskrip (skipped {skipped})."));
        }
        let state = workspace_state(&app2)?;
        Ok(with_notice(state, format!("{n} episode dari Apple Podcasts · {skipped} dilewati.")))
    })
    .await
}

#[tauri::command]
async fn ingest_youtube(app: AppHandle, req: YoutubeReq) -> Result<Value, String> {
    let app2 = app.clone();
    run_blocking(move || {
        let dir = workspace_dir(&app2)?;
        clear_derived(&dir);
        let channel = req.channel.trim();
        if channel.is_empty() {
            return Err("URL channel YouTube wajib diisi.".into());
        }
        let vtt_dir = dir.join("vtt");
        let _ = std::fs::remove_dir_all(&vtt_dir);
        std::fs::create_dir_all(&vtt_dir).map_err(|e| e.to_string())?;
        let proxy = req.proxy.trim();
        let opts = YoutubeOpts {
            proxy: if proxy.is_empty() { None } else { Some(proxy.to_string()) },
            auto_proxy: req.auto_proxy,
            limit: req.limit.max(1),
            lang: if req.lang.trim().is_empty() { "en.*".into() } else { req.lang.trim().to_string() },
            yt_dlp: if req.yt_dlp.trim().is_empty() { "yt-dlp".into() } else { req.yt_dlp.trim().to_string() },
            workers: req.workers.max(1),
            verbose: false,
        };
        let fetched = youtube_ingest(channel, &vtt_dir, &opts).map_err(|e| format!("{e:#}"))?;
        if fetched == 0 {
            return Err("yt-dlp tidak menghasilkan transkrip. Cek URL channel / koneksi / yt-dlp.".into());
        }
        let show = if req.show.trim().is_empty() { "YouTube archive" } else { req.show.trim() };
        let archive = archive_from_vtt_dir(&vtt_dir, show, "youtube").map_err(|e| format!("{e:#}"))?;
        if archive.episodes.is_empty() {
            return Err("File VTT terunduh tapi tidak ada episode valid.".into());
        }
        save_archive(&archive, &dir.join("archive.json")).map_err(|e| format!("{e:#}"))?;
        let state = workspace_state(&app2)?;
        Ok(with_notice(state, format!("{fetched} transkrip YouTube diunduh → {} episode.", archive.episodes.len())))
    })
    .await
}

#[tauri::command]
async fn analyze_archive(app: AppHandle, req: AnalyzeReq) -> Result<Value, String> {
    let app2 = app.clone();
    run_blocking(move || {
        let dir = workspace_dir(&app2)?;
        let archive: Archive = read_json_opt(&dir.join("archive.json"))
            .ok_or_else(|| "Belum ada arsip yang di-ingest.".to_string())?;
        if archive.episodes.is_empty() {
            return Err("Arsip kosong.".into());
        }
        let provider = req.provider.build()?;
        apply_stream(&req.provider, req.provider.stream_enabled());
        let report = analyze(&provider, &archive, req.budget_tokens, Some(req.max_tokens))
            .map_err(|e| format!("{e:#}"))?;
        write_json(&dir.join("report.json"), &report)?;
        let _ = std::fs::remove_file(dir.join("summary.json"));
        let _ = std::fs::remove_file(dir.join("rag.json"));
        let state = workspace_state(&app2)?;
        Ok(with_notice(
            state,
            format!(
                "Analisis selesai: {} mind change{}, {} abandoned, {} phantom debate{} · {}/{} kutipan terverifikasi.",
                report.findings.mind_changes.len(),
                if report.findings.mind_changes.len() == 1 { "" } else { "s" },
                report.findings.abandoned_predictions.len(),
                report.findings.phantom_debates.len(),
                if report.findings.phantom_debates.len() == 1 { "" } else { "s" },
                report.verification.citations_verified,
                report.verification.citations_total,
            ),
        ))
    })
    .await
}

#[tauri::command]
async fn summarize_episodes(app: AppHandle, req: SummaryReq) -> Result<Value, String> {
    let app2 = app.clone();
    run_blocking(move || {
        let dir = workspace_dir(&app2)?;
        let archive: Archive = read_json_opt(&dir.join("archive.json"))
            .ok_or_else(|| "Belum ada arsip yang di-ingest.".to_string())?;
        let report: AnalyzeReport = read_json_opt(&dir.join("report.json"))
            .ok_or_else(|| "Jalankan analisis forensik dulu.".to_string())?;

        let mut cited: Vec<String> = Vec::new();
        let mut push = |id: &str| {
            if !cited.iter().any(|x| x == id) {
                cited.push(id.to_string());
            }
        };
        for m in &report.findings.mind_changes {
            push(&m.before.episode_id);
            push(&m.after.episode_id);
        }
        for a in &report.findings.abandoned_predictions {
            push(&a.made_in.episode_id);
        }
        for d in &report.findings.phantom_debates {
            push(&d.a.episode_id);
            push(&d.b.episode_id);
        }
        let episodes: Vec<Episode> = archive
            .episodes
            .iter()
            .filter(|e| cited.iter().any(|id| id == &e.id))
            .cloned()
            .collect();
        if episodes.is_empty() {
            return Err("Temuan tidak mengutip episode apa pun untuk diringkas.".into());
        }
        let subset = Archive { show: archive.show.clone(), episodes };
        let provider = req.provider.build()?;
        apply_stream(&req.provider, req.provider.stream_enabled());
        let summary = analyze_summary(&provider, &subset, req.budget_tokens, Some(req.max_tokens))
            .map_err(|e| format!("{e:#}"))?;
        write_json(&dir.join("summary.json"), &summary)?;
        let state = workspace_state(&app2)?;
        Ok(with_notice(
            state,
            format!(
                "Ringkasan {} episode selesai ({} prompt → {} completion token).",
                summary.findings.episode_summaries.len(),
                summary.prompt_tokens,
                summary.completion_tokens
            ),
        ))
    })
    .await
}

#[tauri::command]
async fn run_rag(app: AppHandle, req: RagReq) -> Result<Value, String> {
    let app2 = app.clone();
    run_blocking(move || {
        let dir = workspace_dir(&app2)?;
        let archive: Archive = read_json_opt(&dir.join("archive.json"))
            .ok_or_else(|| "Belum ada arsip yang di-ingest.".to_string())?;
        let report: AnalyzeReport = read_json_opt(&dir.join("report.json"))
            .ok_or_else(|| "Jalankan analisis forensik dulu.".to_string())?;
        let provider = req.provider.build()?;
        apply_stream(&req.provider, false);
        let rag = run_baseline(
            &provider,
            &archive,
            &report.findings,
            req.chunk_chars.max(200),
            req.top_k.max(1),
            Some(req.max_tokens),
            req.limit_queries,
        )
        .map_err(|e| format!("{e:#}"))?;
        write_json(&dir.join("rag.json"), &rag)?;
        let state = workspace_state(&app2)?;
        Ok(with_notice(
            state,
            format!(
                "RAG ablation selesai: {} pertanyaan · recall {:.0}% · quote hit {:.0}%.",
                rag.queries.len(),
                rag.avg_quote_recall * 100.0,
                rag.quote_hit_rate * 100.0
            ),
        ))
    })
    .await
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .invoke_handler(tauri::generate_handler![
            workspace_state_cmd,
            reset_workspace,
            ingest_local,
            ingest_rss,
            ingest_apple,
            ingest_youtube,
            analyze_archive,
            summarize_episodes,
            run_rag,
        ])
        .setup(|app| {
            let _ = app.get_webview_window("main");
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running Kikura");
}
