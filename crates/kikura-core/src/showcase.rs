//! Build the single JSON document the web UI / desktop app renders.

use crate::model::*;
use crate::rag::RagReport;
use crate::token::estimate_tokens;
use serde_json::{json, Value};

fn cite_json(
    c: &Citation,
    titles: &std::collections::HashMap<String, String>,
    dates: &std::collections::HashMap<String, String>,
) -> Value {
    json!({
        "episode_id": c.episode_id,
        "episode_title": titles.get(&c.episode_id).cloned().unwrap_or_default(),
        "episode_date": dates.get(&c.episode_id).cloned().unwrap_or_default(),
        "quote": c.quote,
        "t": c.t,
        "verified": c.verified,
        "match_ratio": c.match_ratio,
        "time_url": c.time_url,
    })
}

pub fn build_showcase(archive: &Archive, report: &AnalyzeReport, rag: Option<&RagReport>) -> Value {
    let titles: std::collections::HashMap<String, String> =
        archive.episodes.iter().map(|e| (e.id.clone(), e.title.clone())).collect();
    let ep_dates: std::collections::HashMap<String, String> = archive
        .episodes
        .iter()
        .filter_map(|e| e.published.clone().map(|d| (e.id.clone(), d)))
        .collect();

    let total_secs: f64 = archive.episodes.iter().filter_map(|e| e.duration_s).sum();
    let tokens: usize = archive.episodes.iter().map(|e| estimate_tokens(&e.text())).sum();
    let mut dates: Vec<&str> = archive
        .episodes
        .iter()
        .filter_map(|e| e.published.as_deref())
        .collect();
    dates.sort();
    let date_from = dates.first().cloned().unwrap_or("").to_string();
    let date_to = dates.last().cloned().unwrap_or("").to_string();

    let mind_changes: Vec<Value> = report
        .findings
        .mind_changes
        .iter()
        .map(|m| {
            json!({
                "person": m.person,
                "topic": m.topic,
                "summary": m.summary,
                "before": cite_json(&m.before, &titles, &ep_dates),
                "after": cite_json(&m.after, &titles, &ep_dates),
            })
        })
        .collect();
    let abandoned: Vec<Value> = report
        .findings
        .abandoned_predictions
        .iter()
        .map(|a| {
            json!({
                "prediction": a.prediction,
                "summary": a.summary,
                "made_in": cite_json(&a.made_in, &titles, &ep_dates),
            })
        })
        .collect();
    let debates: Vec<Value> = report
        .findings
        .phantom_debates
        .iter()
        .map(|d| {
            json!({
                "topic": d.topic,
                "summary": d.summary,
                "a": cite_json(&d.a, &titles, &ep_dates),
                "b": cite_json(&d.b, &titles, &ep_dates),
            })
        })
        .collect();

    // Summary: archive overview + per-episode gists joined with episode metadata.
    let summary_by_id: std::collections::HashMap<String, String> = report
        .findings
        .episode_summaries
        .iter()
        .map(|s| (s.episode_id.clone(), s.summary.clone()))
        .collect();
    let summary_episodes: Vec<Value> = archive
        .episodes
        .iter()
        .filter_map(|e| {
            let gist = summary_by_id.get(&e.id)?;
            Some(json!({
                "episode_id": e.id,
                "title": e.title,
                "date": e.published,
                "url": e.url,
                "duration_s": e.duration_s,
                "summary": gist,
            }))
        })
        .collect();

    let episodes: Vec<Value> = archive
        .episodes
        .iter()
        .map(|e| {
            json!({
                "id": e.id,
                "title": e.title,
                "source": e.source,
                "date": e.published,
                "duration_s": e.duration_s,
                "url": e.url,
                "tokens": estimate_tokens(&e.text()),
            })
        })
        .collect();

    json!({
        "generated_at": chrono_like_now(),
        "show": archive.show,
        "archive": {
            "episodes": archive.episodes.len(),
            "tokens": tokens,
            "hours": (total_secs / 3600.0 * 10.0).round() / 10.0,
            "date_from": date_from,
            "date_to": date_to,
        },
        "run": {
            "provider": report.provider,
            "model": report.model,
            "requests": report.requests.max(1),
            "bundle_tokens": report.bundle_tokens,
            "prompt_tokens": report.prompt_tokens,
            "completion_tokens": report.completion_tokens,
            "elapsed_ms": report.elapsed_ms,
            "episodes_in_context": report.episodes,
        },
        "verification": {
            "total": report.verification.citations_total,
            "verified": report.verification.citations_verified,
            "rejected": report.verification.citations_rejected,
        },
        "summary": {
            "overview": report.findings.archive_summary,
            "episodes": summary_episodes,
        },
        "rag": rag,
        "mind_changes": mind_changes,
        "abandoned_predictions": abandoned,
        "phantom_debates": debates,
        "episodes_list": episodes,
    })
}

fn chrono_like_now() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    format!("{secs}")
}
