//! The single long-context analysis request (SubQ Savant, 4M-token window)
//! and deterministic verification of every citation it returns.

use crate::model::*;
use crate::pack::pack_archive;
use crate::provider::{ChatMessage, Provider};
use crate::verify::{verify_citation, NormEpisode};
use anyhow::{anyhow, Result};
use std::collections::HashMap;
use std::time::Instant;

pub const SYSTEM_PROMPT: &str = r#"You are Kikura, a forensic long-context archive analyst.
You receive an ENTIRE archive of timestamped transcripts in one request. Read ALL of it
(do not skim, do not assume the beginning is representative) and report only findings
that genuinely require seeing the whole archive at once:

1. mind_changes — a person's position on a topic shifts over time. Both the before and
   the after quote must be verbatim from the archive, from different dates.
2. abandoned_predictions — a confident prediction or promise made early that the archive
   later quietly drops, contradicts or never revisits.
3. phantom_debates — two different episodes/people argue opposite sides of the same
   question without ever addressing each other.

Hard rules:
- Every quote MUST be copied character-for-character from the transcript text between
  the timestamps. Do not add, drop, reorder, or inflect even one word (no inserted
  "definitely"/"really", no tense changes). If unsure a phrase is exact, choose a
  shorter phrase you are sure about. Never paraphrase inside "quote". No ellipses,
  brackets or corrections.
- Each quote is one contiguous excerpt of 8 to 40 words from a single episode.
- Episodes appear newest first (the first <episode> is the most recent). Use the
  date="..." attribute when present; an empty date means unknown, then rely on order.
- "episode_id" MUST be copied exactly from the <episode id="..."> attribute.
- 'before' must be earlier in time than 'after' (compare episode dates).
- Never invent episodes, people, quotes or timestamps.
- Return 6 to 10 items per category when the archive supports it; return [] when not.
- Output valid JSON only, no markdown fences, no commentary.

JSON schema:
{
  "mind_changes": [
    {"person": "string", "topic": "string",
     "before": {"episode_id": "string", "quote": "string"},
     "after":  {"episode_id": "string", "quote": "string"},
     "summary": "one or two sentences explaining the shift"}
  ],
  "abandoned_predictions": [
    {"prediction": "string",
     "made_in": {"episode_id": "string", "quote": "string"},
     "summary": "what happened later (or what never happened)"}
  ],
  "phantom_debates": [
    {"topic": "string",
     "a": {"episode_id": "string", "quote": "string"},
     "b": {"episode_id": "string", "quote": "string"},
     "summary": "why these two quotes clash"}
  ]
}"#;

fn reminder(bundle_tokens: usize, included: usize) -> String {
    format!(
        "\n\nREMINDER (critical): The archive above ({included} episodes, ~{bundle_tokens} tokens) is the ONLY evidence. \
Return valid JSON only, with the exact schema from the system message. Every \"quote\" must be a verbatim contiguous \
excerpt from a single episode transcript, and every \"episode_id\" must exist in the archive. Output JSON now.\n"
    )
}

pub fn build_messages(bundle_xml: &str, bundle_tokens: usize, included: usize) -> Vec<ChatMessage> {
    vec![
        ChatMessage::system(SYSTEM_PROMPT),
        ChatMessage::user(format!(
            "Analyze this complete archive in one pass. Quoting must be verbatim.\n\n{bundle_xml}{}",
            reminder(bundle_tokens, included)
        )),
    ]
}

/// Extract the first JSON object from a model response and parse it.
pub fn parse_findings(raw: &str) -> Result<Findings> {
    let text = raw.trim();
    let text = text
        .strip_prefix("```json")
        .or_else(|| text.strip_prefix("```"))
        .unwrap_or(text);
    let text = text.trim_end_matches("```").trim();
    let start = text
        .find('{')
        .ok_or_else(|| anyhow!("no JSON object in model response: {}", &text[..text.len().min(200)]))?;
    let end = text.rfind('}').ok_or_else(|| anyhow!("unterminated JSON object"))?;
    let candidate = &text[start..=end];
    match serde_json::from_str::<Findings>(candidate) {
        Ok(f) => Ok(f),
        Err(first_err) => {
            // Tolerant repair 1: strip trailing commas before } or ]
            let repaired = fix_trailing_commas(candidate);
            if let Ok(f) = serde_json::from_str::<Findings>(&repaired) {
                return Ok(f);
            }
            // Tolerant repair 2: stray `,"}` the model sometimes emits (`..."quote.",\"}`)
            let base = candidate.replace(",\"}", "}");
            let repaired2 = fix_trailing_commas(&base);
            if let Ok(f) = serde_json::from_str::<Findings>(&repaired2) {
                return Ok(f);
            }
            // Tolerant repair 3: missing `}` before the comma separating array elements
            let repaired3 = fix_trailing_commas(&repair_missing_braces(&base));
            if let Ok(f) = serde_json::from_str::<Findings>(&repaired3) {
                return Ok(f);
            }
            // Tolerant repair 4: missing `]` after a pair element (`["id", "gist.",`)
            let repaired4 = fix_trailing_commas(&repair_missing_tuple_brackets(&repaired3));
            serde_json::from_str::<Findings>(&repaired4)
                .map_err(|e| anyhow!("JSON parse failed ({first_err} / {e})"))
        }
    }
}

/// Insert a closing `}` when an object element is followed by `,` and the next
/// `{"episode_id"...` object without closing (model slip: `... "gist.",\n {"episode_id"`).
fn repair_missing_braces(s: &str) -> String {
    let needle = "{\"episode_id\"";
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len() + 16);
    let mut idx = 0usize;
    loop {
        let Some(rel) = s[idx..].find(needle) else {
            out.push_str(&s[idx..]);
            break;
        };
        let j = idx + rel;
        let mut k = j;
        while k > 0 && bytes[k - 1].is_ascii_whitespace() {
            k -= 1;
        }
        let mut inserted = false;
        if k > 0 && bytes[k - 1] == b',' {
            let mut m = k - 1;
            while m > 0 && bytes[m - 1].is_ascii_whitespace() {
                m -= 1;
            }
            if m > 0 && bytes[m - 1] == b'"' {
                out.push_str(&s[idx..k - 1]);
                out.push('}');
                out.push_str(&s[k - 1..j + needle.len()]);
                idx = j + needle.len();
                inserted = true;
            }
        }
        if !inserted {
            out.push_str(&s[idx..j + needle.len()]);
            idx = j + needle.len();
        }
    }
    out
}

/// Insert the missing `]` when a `["id", "gist.",` line forgot to close its pair.
fn repair_missing_tuple_brackets(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 32);
    for seg in s.split_inclusive('\n') {
        let (line, nl) = match seg.strip_suffix('\n') {
            Some(x) => (x, "\n"),
            None => (seg, ""),
        };
        let t = line.trim();
        if t.starts_with("[\"") && t.ends_with("\",") && !t.ends_with("\"],") {
            if let Some(pos) = line.rfind(',') {
                out.push_str(&line[..pos]);
                out.push(']');
                out.push_str(&line[pos..]);
                out.push_str(nl);
                continue;
            }
        }
        out.push_str(line);
        out.push_str(nl);
    }
    out
}

fn fix_trailing_commas(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == ',' {
            let mut j = i + 1;
            while j < chars.len() && chars[j].is_whitespace() {
                j += 1;
            }
            if j < chars.len() && (chars[j] == '}' || chars[j] == ']') {
                i += 1;
                continue;
            }
        }
        out.push(c);
        i += 1;
    }
    out
}

/// Run the single long-context Savant request on the whole archive.
pub fn analyze(
    provider: &Provider,
    archive: &Archive,
    budget_tokens: usize,
    max_tokens: Option<u32>,
) -> Result<AnalyzeReport> {
    let packed = pack_archive(archive, budget_tokens);
    let messages = build_messages(&packed.xml, packed.tokens, packed.included_episodes);
    let started = Instant::now();
    let outcome = provider.chat(&messages, max_tokens)?;
    let elapsed_ms = started.elapsed().as_millis() as u64;
    // Keep the raw model text for debugging/repair if parsing fails later.
    let raw_path = std::env::var("KIKURA_RAW_PATH").unwrap_or_else(|_| "/tmp/kikura_last_raw.txt".to_string());
    let _ = std::fs::write(&raw_path, &outcome.content);
    let findings = parse_findings(&outcome.content)
        .map_err(|e| anyhow!("{e} (completion_tokens={})", outcome.completion_tokens))?;
    let mut report = AnalyzeReport {
        provider: provider.name.clone(),
        model: provider.model.clone(),
        prompt_tokens: outcome.prompt_tokens,
        completion_tokens: outcome.completion_tokens,
        elapsed_ms,
        bundle_tokens: packed.tokens,
        episodes: packed.included_episodes,
        requests: 1,
        findings,
        verification: VerificationSummary::default(),
    };
    verify_report(&mut report, archive);
    Ok(report)
}

struct Indexed<'a> {
    ep: &'a Episode,
    norm: NormEpisode,
}

fn indexed_map(archive: &Archive) -> HashMap<String, Indexed<'_>> {
    let mut m = HashMap::new();
    for ep in &archive.episodes {
        m.insert(ep.id.clone(), Indexed { ep, norm: NormEpisode::build(ep) });
    }
    m
}

fn verify_one(cit: &mut Citation, map: &HashMap<String, Indexed<'_>>, summary: &mut VerificationSummary) {
    summary.citations_total += 1;
    let Some(ix) = map.get(&cit.episode_id) else {
        cit.verified = false;
        cit.match_ratio = 0.0;
        summary.citations_rejected += 1;
        return;
    };
    let out = verify_citation(cit, ix.ep, &ix.norm);
    cit.verified = out.verified;
    cit.match_ratio = out.ratio;
    cit.t = out.t;
    cit.time_url = out.time_url;
    if out.verified {
        summary.citations_verified += 1;
    } else {
        summary.citations_rejected += 1;
    }
}

/// Deterministic verification pass over every citation in a report.
pub fn verify_report(report: &mut AnalyzeReport, archive: &Archive) {
    let map = indexed_map(archive);
    let mut summary = VerificationSummary::default();
    for mc in &mut report.findings.mind_changes {
        verify_one(&mut mc.before, &map, &mut summary);
        verify_one(&mut mc.after, &map, &mut summary);
    }
    for ap in &mut report.findings.abandoned_predictions {
        verify_one(&mut ap.made_in, &map, &mut summary);
    }
    for pd in &mut report.findings.phantom_debates {
        verify_one(&mut pd.a, &map, &mut summary);
        verify_one(&mut pd.b, &map, &mut summary);
    }
    // Summaries have no quotes to verify; just keep the ones that point to real episodes.
    report.findings.episode_summaries.retain(|e| map.contains_key(&e.episode_id));
    report.verification = summary;
}

impl Findings {
    /// Normalize stray model slips inside `episode_summaries` before giving up.
    fn sanitize_summaries(&mut self, archive: &Archive) {
        // keep only summaries that point to real episodes, dedupe by id (first wins)
        let valid: std::collections::HashSet<&str> = archive.episodes.iter().map(|e| e.id.as_str()).collect();
        let mut seen = std::collections::HashSet::new();
        self.episode_summaries.retain(|s| valid.contains(s.episode_id.as_str()) && seen.insert(s.episode_id.clone()));
        self.episode_summaries
            .retain(|s| !s.summary.trim().is_empty());
    }
}

/// Separate per-episode summary pass: rich structured summary for each episode
/// in the provided archive (overview paragraph + key points + takeaway).
pub fn analyze_summary(
    provider: &Provider,
    archive: &Archive,
    budget_tokens: usize,
    max_tokens: Option<u32>,
) -> Result<AnalyzeReport> {
    let packed = pack_archive(archive, budget_tokens);
    let reminder = format!(
        "\n\nREMINDER (critical): The bundle above has {n} episodes. Output valid JSON only with \"episode_summaries\" \
containing EXACTLY {n} objects — one per episode, no duplicates, no skips. Each episode needs a real, substantive \
\"summary\" (2-4 sentences), 3-5 concrete \"key_points\", and a 1-sentence \"takeaway\". Ground every claim in that \
episode's transcript. Output JSON now.\n",
        n = packed.included_episodes
    );
    let messages = vec![
        ChatMessage::system(SYSTEM_PROMPT_SUMMARY),
        ChatMessage::user(format!(
            "Write a substantive, standalone summary for each episode below so a reader understands the video without watching it.\n\n{}{}",
            packed.xml, reminder
        )),
    ];
    let started = Instant::now();
    let outcome = provider.chat(&messages, max_tokens)?;
    let elapsed_ms = started.elapsed().as_millis() as u64;
    let raw_path = std::env::var("KIKURA_RAW_PATH").unwrap_or_else(|_| "/tmp/kikura_last_raw.txt".to_string());
    let _ = std::fs::write(&raw_path, &outcome.content);
    let findings = parse_findings(&outcome.content)
        .map_err(|e| anyhow!("{e} (completion_tokens={})", outcome.completion_tokens))?;
    let mut report = AnalyzeReport {
        provider: provider.name.clone(),
        model: provider.model.clone(),
        prompt_tokens: outcome.prompt_tokens,
        completion_tokens: outcome.completion_tokens,
        elapsed_ms,
        bundle_tokens: packed.tokens,
        episodes: packed.included_episodes,
        requests: 1,
        findings,
        verification: VerificationSummary::default(),
    };
    report.findings.sanitize_summaries(archive);
    Ok(report)
}

pub const SYSTEM_PROMPT_OVERVIEW: &str = r#"You are Kikura, a whole-archive synthesizer.
You receive an ENTIRE archive of timestamped transcripts in ONE request. Read ALL of it
(do not skim; every episode matters) and produce ONLY this JSON:

{
  "archive_summary": "3 to 5 sentences on what this body of work is about, its recurring themes, and how the speaker's thinking evolves across the date range; grounded in the whole archive, not just the newest episodes"
}

Hard rules:
- Output valid JSON only, no markdown fences, no commentary, no episode list.
- No invented facts; this is an editorial synthesis of the entire archive."#;

/// Whole-archive overview-only pass (tiny output, full 4M context).
pub fn analyze_overview(
    provider: &Provider,
    archive: &Archive,
    budget_tokens: usize,
    max_tokens: Option<u32>,
) -> Result<AnalyzeReport> {
    let packed = pack_archive(archive, budget_tokens);
    let messages = vec![
        ChatMessage::system(SYSTEM_PROMPT_OVERVIEW),
        ChatMessage::user(format!(
            "Write the archive summary for this complete archive ({} episodes). JSON only.\n\n{}",
            packed.included_episodes, packed.xml
        )),
    ];
    let started = Instant::now();
    let outcome = provider.chat(&messages, max_tokens)?;
    let elapsed_ms = started.elapsed().as_millis() as u64;
    let raw_path = std::env::var("KIKURA_RAW_PATH").unwrap_or_else(|_| "/tmp/kikura_last_raw.txt".to_string());
    let _ = std::fs::write(&raw_path, &outcome.content);
    let findings = parse_findings(&outcome.content)
        .map_err(|e| anyhow!("{e} (completion_tokens={})", outcome.completion_tokens))?;
    Ok(AnalyzeReport {
        provider: provider.name.clone(),
        model: provider.model.clone(),
        prompt_tokens: outcome.prompt_tokens,
        completion_tokens: outcome.completion_tokens,
        elapsed_ms,
        bundle_tokens: packed.tokens,
        episodes: packed.included_episodes,
        requests: 1,
        findings,
        verification: VerificationSummary::default(),
    })
}

pub const SYSTEM_PROMPT_SUMMARY: &str = r#"You are Kikura, a deep video and podcast summarizer.
You receive a set of full timestamped episode transcripts in one request. For EVERY episode
in the bundle, write a substantive standalone summary so a reader genuinely understands what
the video covers, argues, and concludes without watching it.

For each episode, return:
- episode_id: copied verbatim from the <episode id="..."> attribute.
- summary: 2 to 4 crisp, specific sentences explaining the core topic, why it came up, the
  speaker's main argument or experience, and any concrete nuance or caveats. Never write a
  vague one-line teaser.
- key_points: 3 to 5 concrete bullet points capturing the specific claims, tools/models/demos
  discussed, comparisons, or numbers mentioned in the transcript.
- takeaway: 1 clear sentence stating the speaker's bottom-line verdict or conclusion.

Hard rules:
- Cover EVERY episode in the bundle (no skips, no duplicates), preserving bundle order.
- Ground every statement strictly in that episode's transcript; never invent facts or conflate
  episodes.
- Do not write a cross-archive overview — summarize each video individually.
- Output valid JSON only, no markdown fences, no commentary.

JSON schema:
{
  "episode_summaries": [
    {
      "episode_id": "yt:...",
      "summary": "2 to 4 specific sentences...",
      "key_points": [
        "Concrete point 1",
        "Concrete point 2",
        "Concrete point 3"
      ],
      "takeaway": "One clear bottom-line sentence."
    }
  ]
}"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_fenced_json_with_trailing_comma() {
        let raw = r#"```json
        {"mind_changes":[{"person":"Theo","topic":"React","before":{"episode_id":"yt:1","quote":"a b c"},"after":{"episode_id":"yt:2","quote":"d e f"},"summary":"s",},],"abandoned_predictions":[],"phantom_debates":[]}
        ```"#;
        let f = parse_findings(raw).unwrap();
        assert_eq!(f.mind_changes.len(), 1);
        assert_eq!(f.mind_changes[0].before.episode_id, "yt:1");
    }

    #[test]
    fn repairs_stray_comma_quote_brace_in_summary() {
        let raw = r#"{"archive_summary":"x","episode_summaries":[{"episode_id":"yt:1","summary":"y.","}],"mind_changes":[],"abandoned_predictions":[],"phantom_debates":[]}"#;
        let f = parse_findings(raw).unwrap();
        assert_eq!(f.episode_summaries.len(), 1);
        assert_eq!(f.episode_summaries[0].summary, "y.");
    }

    #[test]
    fn repairs_missing_brace_and_accepts_tuple_summaries() {
        let raw = "{\"archive_summary\":\"x\",\"episode_summaries\":[{\"episode_id\":\"yt:1\",\"summary\":\"y.\",\n    {\"episode_id\":\"yt:2\",\"summary\":\"z.\"},\n    [\"yt:3\",\"w.\"],],\"mind_changes\":[],\"abandoned_predictions\":[],\"phantom_debates\":[]}";
        let f = parse_findings(raw).unwrap();
        assert_eq!(f.episode_summaries.len(), 3);
        assert_eq!(f.episode_summaries[2].episode_id, "yt:3");
    }

    #[test]
    fn parses_structured_episode_summary_with_key_points_and_takeaway() {
        let raw = r#"{"episode_summaries":[{"episode_id":"yt:1","summary":"Detailed paragraph.","key_points":["Point A","Point B"],"takeaway":"Bottom line."}]}"#;
        let f = parse_findings(raw).unwrap();
        assert_eq!(f.episode_summaries.len(), 1);
        assert_eq!(f.episode_summaries[0].key_points, vec!["Point A", "Point B"]);
        assert_eq!(f.episode_summaries[0].takeaway, "Bottom line.");
    }
}
