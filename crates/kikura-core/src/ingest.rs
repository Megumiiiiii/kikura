//! Ingestors: VTT/SRT transcript parsing, YouTube (via yt-dlp), podcast RSS,
//! Apple Podcasts link resolution and local folders.

use crate::model::{Archive, Episode, Segment};
use anyhow::{anyhow, Context, Result};
use std::path::{Path, PathBuf};
use std::process::Command;

// ---------------------------------------------------------------------------
// Timestamp helpers
// ---------------------------------------------------------------------------

pub fn parse_timestamp(s: &str) -> Option<f64> {
    let s = s.trim();
    let (h, m, rest) = if s.matches(':').count() == 2 {
        let mut it = s.split(':');
        let h: f64 = it.next()?.parse().ok()?;
        let m: f64 = it.next()?.parse().ok()?;
        (h, m, it.next()?.to_string())
    } else if s.matches(':').count() == 1 {
        let mut it = s.split(':');
        let m: f64 = it.next()?.parse().ok()?;
        (0.0, m, it.next()?.to_string())
    } else {
        return None;
    };
    let sec: f64 = rest.replace(',', ".").parse().ok()?;
    Some(h * 3600.0 + m * 60.0 + sec)
}

fn decode_entities(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&nbsp;", " ")
        .replace("&#x2F;", "/")
}

/// Remove `<...>` markup (VTT karaoke timestamps, `<c>` spans, SRT `<i>` etc.).
fn strip_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut depth = 0usize;
    for ch in s.chars() {
        match ch {
            '<' => depth += 1,
            '>' => depth = depth.saturating_sub(1),
            _ if depth == 0 => out.push(ch),
            _ => {}
        }
    }
    decode_entities(&out)
}

fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

// ---------------------------------------------------------------------------
// VTT / SRT parsing
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct Cue {
    t: f64,
    lines: Vec<String>,
}

fn parse_cues(raw: &str) -> Vec<Cue> {
    let raw = raw.replace("\r\n", "\n").replace('\r', "\n");
    let mut cues = Vec::new();
    for block in raw.split("\n\n") {
        let block = block.trim();
        if block.is_empty() || block.starts_with("WEBVTT") {
            continue;
        }
        let mut lines = block.lines().peekable();
        let mut timing: Option<&str> = None;
        while let Some(l) = lines.peek() {
            let lt = l.trim();
            if lt.contains("-->") {
                timing = Some(lt);
                break;
            }
            if lt.starts_with("NOTE") || lt.starts_with("Kind:") || lt.starts_with("Language:") {
                break;
            }
            lines.next();
        }
        let Some(timing) = timing else { continue };
        let start = timing.split("-->").next().unwrap_or("");
        let Some(t) = parse_timestamp(start) else { continue };
        let payload: Vec<String> = lines
            .skip(1)
            .map(|l| collapse_ws(&strip_tags(l)))
            .filter(|l| !l.is_empty())
            .collect();
        if !payload.is_empty() {
            cues.push(Cue { t, lines: payload });
        }
    }
    cues
}

/// YouTube auto-captions roll: each cue repeats the previous line and then adds
/// a new one. Strip the repeated line, then group into readable segments.
fn cues_to_segments(cues: Vec<Cue>) -> Vec<Segment> {
    let mut prev_line = String::new();
    let mut segs: Vec<Segment> = Vec::new();
    let mut cur_text = String::new();
    let mut cur_t: Option<f64> = None;
    let mut cur_last_t: f64 = 0.0;

    for c in cues {
        let last_line = c.lines.last().cloned();
        let mut lines = c.lines;
        if !prev_line.is_empty() && lines.first().map(|l| *l == prev_line).unwrap_or(false) {
            lines.remove(0);
        }
        let new = lines.join(" ").trim().to_string();
        if let Some(l) = last_line {
            prev_line = l;
        }
        if new.is_empty() {
            continue;
        }
        let gap = if cur_text.is_empty() { 0.0 } else { c.t - cur_last_t };
        let too_long = cur_text.len() > 220;
        if cur_text.is_empty() || gap > 7.0 || too_long {
            if !cur_text.is_empty() {
                segs.push(Segment { t: cur_t.unwrap_or(0.0), text: cur_text.trim().to_string() });
            }
            cur_text = new;
            cur_t = Some(c.t);
        } else {
            cur_text.push(' ');
            cur_text.push_str(&new);
        }
        cur_last_t = c.t;
    }
    if !cur_text.trim().is_empty() {
        segs.push(Segment { t: cur_t.unwrap_or(0.0), text: cur_text.trim().to_string() });
    }
    segs
}

pub fn parse_vtt(raw: &str) -> Vec<Segment> {
    cues_to_segments(parse_cues(raw))
}

pub fn parse_srt(raw: &str) -> Vec<Segment> {
    cues_to_segments(parse_cues(raw))
}

// ---------------------------------------------------------------------------
// Archive assembly from a folder of VTTs + videos.jsonl metadata
// ---------------------------------------------------------------------------

#[derive(serde::Deserialize, Debug, Clone)]
struct VideoMeta {
    id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    duration: Option<f64>,
    #[serde(default)]
    views: Option<u64>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    published: Option<String>,
}

/// Build an archive from a directory containing `*.vtt` (or `.srt`) files.
/// If `videos.jsonl` exists it enriches titles/durations/urls.
pub fn archive_from_vtt_dir(dir: &Path, show: &str, source: &str) -> Result<Archive> {
    let mut meta: std::collections::HashMap<String, VideoMeta> = Default::default();
    let mut rank: std::collections::HashMap<String, usize> = Default::default();
    let mut meta_path = dir.join("videos.jsonl");
    if !meta_path.exists() {
        if let Some(parent) = dir.parent() {
            let p = parent.join("videos.jsonl");
            if p.exists() {
                meta_path = p;
            }
        }
    }
    if meta_path.exists() {
        for (idx, line) in std::fs::read_to_string(&meta_path)?.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            if let Ok(m) = serde_json::from_str::<VideoMeta>(line) {
                rank.insert(m.id.clone(), idx);
                meta.insert(m.id.clone(), m);
            }
        }
    }
    let mut episodes = Vec::new();
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            let s = p.to_string_lossy();
            s.ends_with(".vtt") || s.ends_with(".srt")
        })
        .collect();
    entries.sort();
    let mut seen: std::collections::HashSet<String> = Default::default();
    for path in entries {
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        // "abc123.en.vtt" or "abc123.en-orig.vtt" -> base id
        let base = name.split('.').next().unwrap_or(&name).to_string();
        if !seen.insert(base.clone()) {
            continue;
        }
        let raw = std::fs::read_to_string(&path)?;
        let segs = if name.ends_with(".srt") {
            parse_srt(&raw)
        } else {
            parse_vtt(&raw)
        };
        if segs.is_empty() {
            continue;
        }
        let m = meta.get(&base);
        let ep = Episode {
            id: format!("yt:{base}"),
            source: source.to_string(),
            show: show.to_string(),
            title: m.map(|x| x.title.clone()).unwrap_or_else(|| base.clone()),
            published: m.and_then(|x| x.published.clone()),
            duration_s: m.and_then(|x| x.duration),
            url: m
                .and_then(|x| x.url.clone())
                .unwrap_or_else(|| format!("https://www.youtube.com/watch?v={base}")),
            segments: segs,
            raw: Some(path.to_string_lossy().to_string()),
        };
        episodes.push(ep);
    }
    // newest first, following the channel order recorded in videos.jsonl
    episodes.sort_by_key(|e| {
        let id = e.id.strip_prefix("yt:").unwrap_or(&e.id);
        rank.get(id).copied().unwrap_or(usize::MAX)
    });
    Ok(Archive { show: show.to_string(), episodes })
}

pub fn load_archive(path: &Path) -> Result<Archive> {
    let data = std::fs::read_to_string(path)?;
    Ok(serde_json::from_str(&data)?)
}

pub fn save_archive(a: &Archive, path: &Path) -> Result<()> {
    std::fs::write(path, serde_json::to_string(a)?)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// YouTube via yt-dlp
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct YoutubeOpts {
    /// Explicit proxy for yt-dlp (e.g. `http://host:port`).
    pub proxy: Option<String>,
    /// When the machine's IP is bot-blocked (datacenter / VPS), build a public
    /// HTTP proxy pool, probe it, download through it and rotate on failure.
    pub auto_proxy: bool,
    pub limit: usize,
    pub lang: String,
    pub yt_dlp: String,
    pub workers: usize,
    pub verbose: bool,
}

impl Default for YoutubeOpts {
    fn default() -> Self {
        Self {
            proxy: None,
            auto_proxy: true,
            limit: 500,
            lang: "en.*".into(),
            yt_dlp: "yt-dlp".into(),
            workers: 8,
            verbose: true,
        }
    }
}

#[derive(Clone, Debug)]
struct YtMeta {
    id: String,
    title: String,
    duration: Option<f64>,
    views: Option<u64>,
    url: String,
}

const PROXY_SOURCES: [&str; 3] = [
    "https://api.proxyscrape.com/v4/free-proxy-list/get?request=display_proxies&protocol=http&proxy_format=protocolipport&format=text&anonymity=elite",
    "https://raw.githubusercontent.com/TheSpeedX/PROXY-List/master/http.txt",
    "https://raw.githubusercontent.com/monosans/proxy-list/main/proxies/http.txt",
];

fn first_line(s: &str) -> String {
    let line = s
        .lines()
        .find(|l| l.contains("ERROR"))
        .or_else(|| s.lines().find(|l| !l.trim().is_empty()))
        .unwrap_or("");
    line.chars().take(220).collect()
}

fn ytdlp_command(bin: &str) -> Command {
    let mut cmd = Command::new(bin);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

fn ytdlp_help_text(bin: &str) -> &'static str {
    static HELP: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    HELP.get_or_init(|| {
        ytdlp_command(bin)
            .arg("--help")
            .output()
            .map(|o| {
                let mut s = String::from_utf8_lossy(&o.stdout).into_owned();
                s.push_str(&String::from_utf8_lossy(&o.stderr));
                s
            })
            .unwrap_or_default()
    })
    .as_str()
}

/// Newer yt-dlp builds use the Node JS runtime + EJS components to solve
/// YouTube challenges. Older builds reject these flags, so probe `--help` once
/// and only pass the flags this binary understands.
fn add_ytdlp_js_args(cmd: &mut Command, bin: &str) {
    if !has_node_runtime() {
        return;
    }
    let help = ytdlp_help_text(bin);
    if help.contains("--js-runtimes") {
        cmd.args(["--js-runtimes", "node"]);
    }
    if help.contains("--remote-components") {
        cmd.args(["--remote-components", "ejs:github"]);
    }
}

fn yt_list(channel_url: &str, opts: &YoutubeOpts) -> Result<Vec<YtMeta>> {
    let mut list_cmd = ytdlp_command(&opts.yt_dlp);
    add_ytdlp_js_args(&mut list_cmd, &opts.yt_dlp);
    list_cmd.args([
        "--flat-playlist",
        "--print",
        "%(id)s\t%(title)s\t%(duration)s\t%(view_count)s",
    ]);
    if let Some(p) = &opts.proxy {
        list_cmd.args(["--proxy", p]);
    }
    list_cmd.arg(channel_url);
    let out = list_cmd
        .output()
        .context("spawn yt-dlp (install it first: pip install yt-dlp / brew install yt-dlp)")?;
    if !out.status.success() {
        return Err(anyhow!("yt-dlp list failed: {}", String::from_utf8_lossy(&out.stderr)));
    }
    let mut metas = Vec::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() < 3 || parts[0].is_empty() {
            continue;
        }
        metas.push(YtMeta {
            id: parts[0].to_string(),
            title: parts.get(1).unwrap_or(&"").to_string(),
            duration: parts.get(2).and_then(|x| x.parse::<f64>().ok()),
            views: parts.get(3).and_then(|x| x.parse::<u64>().ok()),
            url: format!("https://www.youtube.com/watch?v={}", parts[0]),
        });
        if metas.len() >= opts.limit {
            break;
        }
    }
    Ok(metas)
}

fn write_videos_jsonl(out_dir: &Path, metas: &[YtMeta]) -> Result<()> {
    let mut s = String::new();
    for m in metas {
        s.push_str(
            &serde_json::json!({
                "id": m.id, "title": m.title, "duration": m.duration,
                "views": m.views, "url": m.url
            })
            .to_string(),
        );
        s.push('\n');
    }
    std::fs::write(out_dir.join("videos.jsonl"), s)?;
    Ok(())
}

fn target_path(out_dir: &Path, id: &str) -> std::path::PathBuf {
    out_dir.join(format!("{id}.en.vtt"))
}

fn cached(out_dir: &Path, id: &str) -> bool {
    let p = target_path(out_dir, id);
    if p.exists() && std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0) > 500 {
        return true;
    }
    let prefix = format!("{id}.");
    if let Ok(entries) = std::fs::read_dir(out_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let s = name.to_string_lossy();
            if s.starts_with(&prefix) && s.ends_with(".vtt") {
                if entry.metadata().map(|m| m.len()).unwrap_or(0) > 500 {
                    return true;
                }
            }
        }
    }
    false
}

fn has_node_runtime() -> bool {
    static HAS_NODE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *HAS_NODE.get_or_init(|| {
        ytdlp_command("node")
            .arg("--version")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    })
}

fn yt_fetch_one(m: &YtMeta, out_dir: &Path, opts: &YoutubeOpts, proxy: Option<&str>) -> Result<bool, String> {
    let mut cmd = ytdlp_command(&opts.yt_dlp);
    add_ytdlp_js_args(&mut cmd, &opts.yt_dlp);
    cmd.args([
        "--skip-download",
        "--write-auto-subs",
        "--write-subs",
        "--sub-langs",
        &opts.lang,
        "--sub-format",
        "vtt",
        "--no-playlist",
        "--socket-timeout",
        "10",
        "--retries",
        "0",
        "--extractor-retries",
        "0",
        "-o",
    ])
    .arg(out_dir.join("%(id)s.%(ext)s").to_string_lossy().as_ref())
    .arg(&m.url);
    if let Some(p) = proxy {
        cmd.args(["--proxy", p]);
    }
    let out = cmd.output().map_err(|e| e.to_string())?;
    if cached(out_dir, &m.id) {
        return Ok(true);
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    if stdout.contains("There are no subtitles for the requested languages")
        || stdout.contains("has no subtitles")
    {
        return Err(format!("no subtitles available for language '{}'", opts.lang));
    }
    if stderr.trim().is_empty() && !stdout.trim().is_empty() {
        return Err(stdout.into_owned());
    }
    Err(stderr.into_owned())
}

fn is_bot_block(stderr: &str) -> bool {
    let s = stderr.to_lowercase();
    s.contains("not a bot")
        || s.contains("sign in to confirm")
        || s.contains("confirm you")
        || s.contains("cookies-from-browser")
}

fn is_ipv4_port(s: &str) -> bool {
    let mut it = s.splitn(2, ':');
    let (Some(ip), Some(port)) = (it.next(), it.next()) else { return false };
    if port.is_empty() || !port.chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    let segs: Vec<&str> = ip.split('.').collect();
    segs.len() == 4
        && segs
            .iter()
            .all(|x| !x.is_empty() && x.len() <= 3 && x.chars().all(|c| c.is_ascii_digit()))
}

fn fetch_proxy_candidates() -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for url in PROXY_SOURCES {
        let Ok(txt) = http_get(url) else { continue };
        for line in txt.lines() {
            let line = line.trim().trim_start_matches("http://").trim_start_matches("https://");
            if is_ipv4_port(line) && seen.insert(line.to_string()) {
                out.push(format!("http://{line}"));
            }
        }
    }
    out
}

/// Cheap, hard-timed probe: open TCP, ask the proxy to CONNECT to YouTube:443
/// and accept only an HTTP/1.x 200 reply. (ureq's proxy CONNECT could hang.)
fn probe_proxy(px: &str) -> bool {
    use std::io::{Read, Write};
    use std::net::{SocketAddr, TcpStream};
    let hp = px.trim_start_matches("http://").trim_start_matches("https://");
    let Ok(addr) = hp.parse::<SocketAddr>() else { return false };
    let Ok(mut s) = TcpStream::connect_timeout(&addr, std::time::Duration::from_secs(4)) else {
        return false;
    };
    let _ = s.set_read_timeout(Some(std::time::Duration::from_secs(5)));
    let _ = s.set_write_timeout(Some(std::time::Duration::from_secs(5)));
    let req = "CONNECT www.youtube.com:443 HTTP/1.1\r\nHost: www.youtube.com:443\r\nProxy-Connection: keep-alive\r\n\r\n";
    if s.write_all(req.as_bytes()).is_err() {
        return false;
    }
    let mut buf = [0u8; 64];
    match s.read(&mut buf) {
        Ok(n) if n > 0 => {
            let head = String::from_utf8_lossy(&buf[..n]);
            head.starts_with("HTTP/1.1 200") || head.starts_with("HTTP/1.0 200")
        }
        _ => false,
    }
}

fn build_proxy_pool(dead: &std::collections::HashSet<String>) -> Vec<String> {
    let mut cands: Vec<String> = fetch_proxy_candidates()
        .into_iter()
        .filter(|c| !dead.contains(c))
        .collect();
    if cands.len() > 900 {
        // sample evenly so probing stays ~1 minute instead of many
        let step = cands.len() / 900 + 1;
        cands = cands.into_iter().step_by(step).collect();
    }
    if cands.is_empty() {
        return Vec::new();
    }
    let n_threads = 64usize.min(cands.len());
    let mut out = Vec::new();
    std::thread::scope(|s| {
        let (tx, rx) = std::sync::mpsc::channel();
        for t in 0..n_threads {
            let tx = tx.clone();
            let cands_ref = &cands;
            s.spawn(move || {
                let mut i = t;
                while i < cands_ref.len() {
                    if probe_proxy(&cands_ref[i]) {
                        let _ = tx.send(cands_ref[i].clone());
                    }
                    i += n_threads;
                }
            });
        }
        drop(tx);
        while let Ok(p) = rx.recv() {
            out.push(p);
        }
    });
    out
}

/// Download auto-captions (VTT) for a channel/playlist URL into `out_dir` and
/// write `videos.jsonl` metadata.
///
/// Fast path: direct yt-dlp (works on residential IPs). If `auto_proxy` is set
/// and YouTube bot-blocks the IP (typical on VPS / datacenter networks), it
/// builds a public HTTP proxy pool, probes it, and downloads in parallel
/// through rotating proxies — dropping any proxy that gets bot-blocked.
pub fn youtube_ingest(channel_url: &str, out_dir: &Path, opts: &YoutubeOpts) -> Result<usize> {
    youtube_ingest_with_progress(channel_url, out_dir, opts, |_, _, _| {})
}

/// Same as [`youtube_ingest`], but invokes `on_progress(current, total, message)`
/// as videos are listed and fetched so UIs can render a progress bar and live log.
pub fn youtube_ingest_with_progress<F>(
    channel_url: &str,
    out_dir: &Path,
    opts: &YoutubeOpts,
    on_progress: F,
) -> Result<usize>
where
    F: Fn(Option<usize>, Option<usize>, &str) + Sync,
{
    std::fs::create_dir_all(out_dir)?;
    on_progress(None, None, &format!("Listing videos from {channel_url} via {}...", opts.yt_dlp));
    let metas = yt_list(channel_url, opts)?;
    write_videos_jsonl(out_dir, &metas)?;
    let total_all = metas.len();
    let already = metas.iter().filter(|m| cached(out_dir, &m.id)).count();
    on_progress(
        Some(already),
        Some(total_all),
        &format!("Listed {total_all} videos ({already} already cached)"),
    );
    if opts.verbose {
        eprintln!(
            "[kikura] {} videos listed, {} already cached",
            metas.len(),
            already
        );
    }
    let pending: Vec<YtMeta> = metas.into_iter().filter(|m| !cached(out_dir, &m.id)).collect();
    if pending.is_empty() {
        return Ok(already);
    }

    // Explicit proxy, or auto_proxy disabled: plain sequential yt-dlp.
    if opts.proxy.is_some() || !opts.auto_proxy {
        let mut fetched = already;
        let mut done = already;
        for m in &pending {
            on_progress(
                Some(done),
                Some(total_all),
                &format!("Fetching subtitles [{}/{}]: {}", done + 1, total_all, m.title),
            );
            match yt_fetch_one(m, out_dir, opts, opts.proxy.as_deref()) {
                Ok(_) => {
                    fetched += 1;
                    done += 1;
                    on_progress(
                        Some(done),
                        Some(total_all),
                        &format!("Downloaded [{done}/{total_all}]: {}", m.title),
                    );
                }
                Err(e) => {
                    done += 1;
                    let msg = first_line(&e);
                    on_progress(
                        Some(done),
                        Some(total_all),
                        &format!("Skipped {} [{done}/{total_all}]: {msg}", m.id),
                    );
                    if opts.verbose {
                        eprintln!("[kikura] {} failed: {}", m.id, msg);
                    }
                }
            }
        }
        if opts.verbose && opts.auto_proxy {
            eprintln!("[kikura] tip: rerun with --proxy <url>, or drop --no-auto-proxy to use the public proxy pool");
        }
        return Ok(fetched);
    }

    // auto_proxy: try direct access first, and only fall back to the public
    // proxy pool if YouTube actually returns a bot-block error.
    let mut fetched = already;
    let mut done = already;
    let mut remaining_for_proxy: Option<Vec<YtMeta>> = None;

    for (idx, m) in pending.iter().enumerate() {
        on_progress(
            Some(done),
            Some(total_all),
            &format!("Fetching subtitles [{}/{}]: {}", done + 1, total_all, m.title),
        );
        match yt_fetch_one(m, out_dir, opts, None) {
            Ok(_) => {
                fetched += 1;
                done += 1;
                on_progress(
                    Some(done),
                    Some(total_all),
                    &format!("Downloaded [{done}/{total_all}]: {}", m.title),
                );
            }
            Err(e) if is_bot_block(&e) => {
                on_progress(
                    Some(done),
                    Some(total_all),
                    "IP bot-blocked by YouTube — falling back to public proxy pool...",
                );
                if opts.verbose {
                    eprintln!("[kikura] this IP is bot-blocked by YouTube — falling back to a public proxy pool (automatic; disable with --no-auto-proxy)");
                }
                remaining_for_proxy = Some(pending[idx..].to_vec());
                break;
            }
            Err(e) => {
                done += 1;
                let msg = first_line(&e);
                on_progress(
                    Some(done),
                    Some(total_all),
                    &format!("Skipped {} [{done}/{total_all}]: {msg}", m.id),
                );
                if opts.verbose {
                    eprintln!("[kikura] {} skipped: {}", m.id, msg);
                }
            }
        }
    }

    let Some(proxy_pending) = remaining_for_proxy else {
        return Ok(fetched);
    };

    use std::collections::{HashSet, VecDeque};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    let dead: Arc<Mutex<HashSet<String>>> = Arc::new(Mutex::new(HashSet::new()));
    let exhausted = Arc::new(AtomicBool::new(false));
    let initial = {
        let d = dead.lock().unwrap().clone();
        build_proxy_pool(&d)
    };
    on_progress(
        Some(done),
        Some(total_all),
        &format!("Proxy pool ready: {} reachable proxies", initial.len()),
    );
    if opts.verbose {
        eprintln!("[kikura] proxy pool: {} reachable proxies", initial.len());
    }
    let pool: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(initial));
    let queue: Arc<Mutex<VecDeque<YtMeta>>> = Arc::new(Mutex::new(proxy_pending.into_iter().collect()));
    let ok_count = Arc::new(AtomicUsize::new(fetched));
    let fail_count = Arc::new(AtomicUsize::new(0));
    let done_count = Arc::new(AtomicUsize::new(0));
    let refresh_lock = Arc::new(Mutex::new(()));
    let total = queue.lock().unwrap().len();
    let workers = opts.workers.clamp(1, 16);
    let on_progress_ref = &on_progress;
    let base_done = done;

    std::thread::scope(|s| {
        for _ in 0..workers {
            let queue = Arc::clone(&queue);
            let pool = Arc::clone(&pool);
            let dead = Arc::clone(&dead);
            let ok_count = Arc::clone(&ok_count);
            let fail_count = Arc::clone(&fail_count);
            let done_count = Arc::clone(&done_count);
            let refresh_lock = Arc::clone(&refresh_lock);
            let exhausted = Arc::clone(&exhausted);
            s.spawn(move || loop {
                if exhausted.load(Ordering::SeqCst) {
                    let Some(meta) = ({ queue.lock().unwrap().pop_front() }) else { break };
                    fail_count.fetch_add(1, Ordering::SeqCst);
                    let d = done_count.fetch_add(1, Ordering::SeqCst) + 1;
                    let cur = base_done + d;
                    on_progress_ref(
                        Some(cur),
                        Some(total_all),
                        &format!("Skipped [{cur}/{total_all}]: {} (no working proxy available)", meta.id),
                    );
                    continue;
                }
                let meta = { queue.lock().unwrap().pop_front() };
                let Some(meta) = meta else { break };
                let mut success = false;
                for attempt in 0..14 {
                    let px = {
                        let g = pool.lock().unwrap();
                        if g.is_empty() {
                            None
                        } else {
                            Some(g[attempt % g.len()].clone())
                        }
                    };
                    let Some(px) = px else {
                        let _guard = refresh_lock.lock().unwrap();
                        if exhausted.load(Ordering::SeqCst) {
                            break;
                        }
                        if pool.lock().unwrap().is_empty() {
                            on_progress_ref(
                                Some(base_done + done_count.load(Ordering::SeqCst)),
                                Some(total_all),
                                "Refreshing proxy pool...",
                            );
                            let deadset = dead.lock().unwrap().clone();
                            let fresh = build_proxy_pool(&deadset);
                            let n = fresh.len();
                            pool.lock().unwrap().extend(fresh);
                            on_progress_ref(
                                Some(base_done + done_count.load(Ordering::SeqCst)),
                                Some(total_all),
                                &format!("Refreshed proxy pool: {n} reachable proxies"),
                            );
                            if opts.verbose {
                                eprintln!("[kikura] refreshed proxy pool: {} reachable", n);
                            }
                            if n == 0 {
                                exhausted.store(true, Ordering::SeqCst);
                                break;
                            }
                        }
                        continue;
                    };
                    match yt_fetch_one(&meta, out_dir, opts, Some(&px)) {
                        Ok(_) => {
                            success = true;
                            break;
                        }
                        Err(e) => {
                            if is_bot_block(&e) {
                                dead.lock().unwrap().insert(px.clone());
                                pool.lock().unwrap().retain(|x| x != &px);
                            }
                        }
                    }
                }
                if success {
                    ok_count.fetch_add(1, Ordering::SeqCst);
                } else {
                    fail_count.fetch_add(1, Ordering::SeqCst);
                }
                let d = done_count.fetch_add(1, Ordering::SeqCst) + 1;
                let cur = base_done + d;
                if success {
                    on_progress_ref(
                        Some(cur),
                        Some(total_all),
                        &format!("Downloaded [{cur}/{total_all}]: {}", meta.title),
                    );
                } else {
                    on_progress_ref(
                        Some(cur),
                        Some(total_all),
                        &format!("Failed [{cur}/{total_all}]: {}", meta.id),
                    );
                }
                if opts.verbose && d % 20 == 0 {
                    eprintln!(
                        "[kikura] fetched {}/{} (failed {})",
                        d,
                        total,
                        fail_count.load(Ordering::SeqCst)
                    );
                }
            });
        }
    });
    let ok = ok_count.load(Ordering::SeqCst);
    let fail = fail_count.load(Ordering::SeqCst);
    if opts.verbose {
        eprintln!("[kikura] done: {ok} ok, {fail} failed");
    }
    Ok(ok)
}

// ---------------------------------------------------------------------------
// Podcast RSS (with Podcasting 2.0 <podcast:transcript>) + Apple resolution
// ---------------------------------------------------------------------------

fn http_get(url: &str) -> Result<String> {
    let resp = ureq::get(url)
        .timeout(std::time::Duration::from_secs(30))
        .set("User-Agent", "Kikura/0.1 (+https://github.com/Megumiiiiii/kikura)")
        .call()
        .map_err(|e| anyhow!("GET {url}: {e}"))?;
    Ok(resp.into_string()?)
}

/// Resolve an Apple Podcasts show URL (…/id1818991486) to its RSS feed URL
/// via the public iTunes lookup API.
pub fn resolve_apple_feed(apple_url: &str, country: &str) -> Result<String> {
    let id = apple_url
        .rsplit('/')
        .next()
        .and_then(|seg| seg.split('?').next())
        .and_then(|seg| seg.strip_prefix("id"))
        .ok_or_else(|| anyhow!("no podcast id in URL"))?;
    let body = http_get(&format!("https://itunes.apple.com/lookup?id={id}&country={country}"))?;
    let v: serde_json::Value = serde_json::from_str(&body)?;
    v["results"][0]["feedUrl"]
        .as_str()
        .map(|s| s.to_string())
        .ok_or_else(|| anyhow!("no feedUrl in iTunes response"))
}

#[derive(Debug, Default, Clone)]
struct RssItem {
    title: String,
    guid: String,
    pub_date: Option<String>,
    link: Option<String>,
    transcript: Option<String>,
    transcript_type: Option<String>,
    duration: Option<f64>,
}

fn attr(e: &quick_xml::events::BytesStart, name: &str) -> Option<String> {
    e.attributes().flatten().find(|a| a.key.as_ref() == name.as_bytes()).map(|a| {
        String::from_utf8_lossy(&a.value).to_string()
    })
}

/// Minimal, tolerant RSS parser for feed title + items + podcast:transcript.
pub fn parse_rss(xml: &str) -> Result<(String, Vec<RssItem>)> {
    use quick_xml::events::Event;
    use quick_xml::Reader;
    let mut r = Reader::from_str(xml);
    r.config_mut().trim_text(true);
    let mut buf = Vec::new();
    let mut show = String::new();
    let mut items: Vec<RssItem> = Vec::new();
    let mut cur: Option<RssItem> = None;
    let mut in_channel_title = false;
    let mut in_item_title = false;
    let mut text_buf = String::new();
    let mut capture: Option<&'static str> = None;

    loop {
        match r.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let name = String::from_utf8_lossy(e.local_name().as_ref()).to_string();
                text_buf.clear();
                match name.as_str() {
                    "channel" => {}
                    "item" => cur = Some(RssItem::default()),
                    "title" => {
                        if cur.is_some() { in_item_title = true } else { in_channel_title = true }
                    }
                    "guid" => capture = Some("guid"),
                    "pubDate" => capture = Some("pubDate"),
                    "link" => capture = Some("link"),
                    "itunes:duration" | "duration" => capture = Some("duration"),
                    "transcript" => {
                        if let Some(c) = cur.as_mut() {
                            c.transcript = attr(&e, "url");
                            c.transcript_type = attr(&e, "type");
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Empty(e)) => {
                let name = String::from_utf8_lossy(e.local_name().as_ref()).to_string();
                if name == "transcript" {
                    if let Some(c) = cur.as_mut() {
                        c.transcript = attr(&e, "url");
                        c.transcript_type = attr(&e, "type");
                    }
                }
            }
            Ok(Event::Text(t)) => {
                text_buf.push_str(&String::from_utf8_lossy(&t));
            }
            Ok(Event::End(e)) => {
                let name = String::from_utf8_lossy(e.local_name().as_ref()).to_string();
                let txt = text_buf.trim().to_string();
                match name.as_str() {
                    "title" => {
                        if in_item_title {
                            if let Some(c) = cur.as_mut() {
                                c.title = txt.clone();
                            }
                            in_item_title = false;
                        } else if in_channel_title && show.is_empty() {
                            show = txt.clone();
                            in_channel_title = false;
                        }
                    }
                    "guid" => {
                        if let Some(c) = cur.as_mut() {
                            if c.guid.is_empty() {
                                c.guid = txt.clone();
                            }
                        }
                        capture = None;
                    }
                    "pubDate" => {
                        if let Some(c) = cur.as_mut() {
                            c.pub_date = Some(txt.clone());
                        }
                        capture = None;
                    }
                    "link" => {
                        if let Some(c) = cur.as_mut() {
                            if c.link.is_none() {
                                c.link = Some(txt.clone());
                            }
                        }
                        capture = None;
                    }
                    "itunes:duration" | "duration" => {
                        if let Some(c) = cur.as_mut() {
                            c.duration = parse_timestamp(&txt).or_else(|| txt.parse().ok());
                        }
                        capture = None;
                    }
                    "item" => {
                        if let Some(c) = cur.take() {
                            items.push(c);
                        }
                    }
                    _ => {}
                }
                text_buf.clear();
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(anyhow!("rss parse: {e}")),
            _ => {}
        }
    }
    Ok((show, items))
}

/// Parse a Podcasting 2.0 JSON transcript (segments with startTime/endTime/text).
pub fn parse_json_transcript(raw: &str) -> Vec<Segment> {
    let v: serde_json::Value = match serde_json::from_str(raw) {
        Ok(v) => v,
        Err(_) => return Vec::new(),
    };
    let mut out = Vec::new();
    if let Some(segs) = v.get("segments").and_then(|s| s.as_array()) {
        for s in segs {
            let t = s.get("startTime").and_then(|x| x.as_f64()).unwrap_or(0.0);
            let text = s.get("text").or_else(|| s.get("body")).and_then(|x| x.as_str()).unwrap_or("");
            if !text.trim().is_empty() {
                out.push(Segment { t, text: collapse_ws(text) });
            }
        }
    }
    out
}

/// Ingest a podcast RSS feed. Episodes with a `<podcast:transcript>` get their
/// full verbatim transcript; episodes without one are counted as skipped.
pub fn rss_ingest(feed_url: &str, out_archive: &Path, limit: usize) -> Result<(usize, usize)> {
    let xml = http_get(feed_url)?;
    let (show, items) = parse_rss(&xml)?;
    let mut episodes = Vec::new();
    let mut skipped = 0usize;
    for (i, it) in items.iter().enumerate() {
        if episodes.len() >= limit {
            break;
        }
        let Some(turl) = &it.transcript else {
            skipped += 1;
            continue;
        };
        let raw = match http_get(turl) {
            Ok(r) => r,
            Err(_) => {
                skipped += 1;
                continue;
            }
        };
        let segs = if turl.ends_with(".json") || it.transcript_type.as_deref() == Some("application/json") {
            parse_json_transcript(&raw)
        } else if turl.ends_with(".srt") {
            parse_srt(&raw)
        } else {
            parse_vtt(&raw)
        };
        if segs.is_empty() {
            skipped += 1;
            continue;
        }
        let id = if it.guid.is_empty() {
            format!("rss:{i}")
        } else {
            format!("rss:{}", &it.guid[..it.guid.len().min(32)])
        };
        episodes.push(Episode {
            id,
            source: "rss".into(),
            show: show.clone(),
            title: it.title.clone(),
            published: it.pub_date.clone(),
            duration_s: it.duration,
            url: it.link.clone().unwrap_or_default(),
            segments: segs,
            raw: Some(turl.clone()),
        });
    }
    if let Some(parent) = out_archive.parent() {
        std::fs::create_dir_all(parent)?;
    }
    save_archive(&Archive { show, episodes: episodes.clone() }, out_archive)?;
    Ok((episodes.len(), skipped))
}

/// Ingest loose `.vtt`/`.srt`/`.txt` files from a local folder.
pub fn local_dir_ingest(dir: &Path, show: &str, out_archive: &Path) -> Result<usize> {
    let mut episodes = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let p = entry?.path();
        let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("");
        let raw = std::fs::read_to_string(&p)?;
        let segs = match ext {
            "vtt" => parse_vtt(&raw),
            "srt" => parse_srt(&raw),
            "txt" | "md" => vec![Segment { t: 0.0, text: collapse_ws(&raw) }],
            _ => continue,
        };
        if segs.is_empty() {
            continue;
        }
        let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("episode").to_string();
        episodes.push(Episode {
            id: format!("local:{stem}"),
            source: "local".into(),
            show: show.to_string(),
            title: stem.clone(),
            published: None,
            duration_s: None,
            url: String::new(),
            segments: segs,
            raw: Some(p.to_string_lossy().to_string()),
        });
    }
    if let Some(parent) = out_archive.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let n = episodes.len();
    save_archive(&Archive { show: show.to_string(), episodes }, out_archive)?;
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rolling_youtube_vtt_without_duplicates() {
        let vtt = "WEBVTT\nKind: captions\nLanguage: en\n\n\
00:00:00.000 --> 00:00:01.790 align:start position:0%\n \nAs<00:00:00.100><c> many</c><00:00:00.400><c> of</c><00:00:00.500><c> you</c> may have noticed\n\n\
00:00:01.790 --> 00:00:01.800 align:start position:0%\nAs many of you may have noticed\n \n\n\
00:00:01.800 --> 00:00:04.390 align:start position:0%\nAs many of you may have noticed\nI just published a video\n\n\
00:00:04.390 --> 00:00:04.400 align:start position:0%\nI just published a video\n \n";
        let segs = parse_vtt(vtt);
        let text = segs.iter().map(|s| s.text.as_str()).collect::<Vec<_>>().join(" | ");
        assert!(!text.contains("As many of you may have noticed As"), "duplicate rolling line survived: {text}");
        assert!(text.contains("I just published a video"));
        assert_eq!(segs[0].t, 0.0);
    }

    #[test]
    fn parses_single_line_api_vtt() {
        let vtt = "WEBVTT\n\n00:00:00.000 --> 00:00:03.600\nHello world.\n\n00:00:03.600 --> 00:00:06.000\nSecond line.\n";
        let segs = parse_vtt(vtt);
        assert_eq!(segs.len(), 1);
        assert_eq!(segs[0].text, "Hello world. Second line.");
        assert_eq!(segs[0].t, 0.0);
    }
}
