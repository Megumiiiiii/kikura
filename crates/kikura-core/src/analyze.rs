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
            // Tolerant repair: strip trailing commas before } or ]
            let repaired = fix_trailing_commas(candidate);
            serde_json::from_str::<Findings>(&repaired)
                .map_err(|e| anyhow!("JSON parse failed ({first_err} / {e})"))
        }
    }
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
    let findings = parse_findings(&outcome.content)?;
    let mut report = AnalyzeReport {
        provider: provider.name.clone(),
        model: provider.model.clone(),
        prompt_tokens: outcome.prompt_tokens,
        completion_tokens: outcome.completion_tokens,
        elapsed_ms,
        bundle_tokens: packed.tokens,
        episodes: packed.included_episodes,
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
    report.verification = summary;
}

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
}
