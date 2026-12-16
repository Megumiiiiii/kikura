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

pub struct YoutubeOpts {
    pub proxy: Option<String>,
    pub limit: usize,
    pub lang: String,
    pub yt_dlp: String,
}

impl Default for YoutubeOpts {
    fn default() -> Self {
        Self { proxy: None, limit: 500, lang: "en.*".into(), yt_dlp: "yt-dlp".into() }
    }
}

/// Download auto-captions (VTT) for a channel/playlist URL into `out_dir`
/// and write `videos.jsonl` metadata. Works on residential IPs (normal users).
pub fn youtube_ingest(channel_url: &str, out_dir: &Path, opts: &YoutubeOpts) -> Result<usize> {
    std::fs::create_dir_all(out_dir)?;
    let mut list_cmd = Command::new(&opts.yt_dlp);
    list_cmd.args([
        "--flat-playlist",
        "--print",
        "%(id)s\t%(title)s\t%(duration)s\t%(view_count)s",
    ]);
    if let Some(p) = &opts.proxy {
        list_cmd.args(["--proxy", p]);
    }
    list_cmd.arg(channel_url);
    let out = list_cmd.output().context("spawn yt-dlp (install yt-dlp first)")?;
    if !out.status.success() {
        return Err(anyhow!("yt-dlp list failed: {}", String::from_utf8_lossy(&out.stderr)));
    }
    let mut metas = Vec::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() < 3 || parts[0].is_empty() {
            continue;
        }
        metas.push(serde_json::json!({
            "id": parts[0],
            "title": parts.get(1).unwrap_or(&""),
            "duration": parts.get(2).and_then(|x| x.parse::<f64>().ok()),
            "views": parts.get(3).and_then(|x| x.parse::<u64>().ok()),
            "url": format!("https://www.youtube.com/watch?v={}", parts[0]),
        }));
        if metas.len() >= opts.limit {
            break;
        }
    }
    let meta_path = out_dir.join("videos.jsonl");
    let mut meta_file = String::new();
    for m in &metas {
        meta_file.push_str(&m.to_string());
        meta_file.push('\n');
    }
    std::fs::write(&meta_path, meta_file)?;

    let mut fetched = 0usize;
    for m in &metas {
        let id = m["id"].as_str().unwrap_or("");
        let target = out_dir.join(format!("{id}.en.vtt"));
        if target.exists() && std::fs::metadata(&target).map(|x| x.len()).unwrap_or(0) > 500 {
            fetched += 1;
            continue;
        }
        let url = m["url"].as_str().unwrap_or("");
        let mut cmd = Command::new(&opts.yt_dlp);
        cmd.args([
            "--skip-download",
            "--write-auto-subs",
            "--write-subs",
            "--sub-langs",
            &opts.lang,
            "--sub-format",
            "vtt",
            "--no-playlist",
            "-o",
        ])
        .arg(out_dir.join("%(id)s.%(ext)s").to_string_lossy().as_ref())
        .arg(url);
        if let Some(p) = &opts.proxy {
            cmd.args(["--proxy", p]);
        }
        let _ = cmd.output();
        if target.exists() {
            fetched += 1;
        }
    }
    Ok(fetched)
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
