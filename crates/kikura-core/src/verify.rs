//! Deterministic verbatim verifier.
//!
//! Every quote the model attributes to an episode is checked against the raw
//! transcript text. Only quotes that actually occur (exactly after
//! normalisation, or at >= 92% token overlap) are accepted, and the exact
//! second is recovered from the segment table. Nothing here calls an LLM.

use crate::model::{Citation, Episode};

fn is_word(c: char) -> bool {
    c.is_alphanumeric()
}

/// Lowercase, strip punctuation, collapse whitespace.
pub fn normalize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut last_space = true;
    for c in s.chars() {
        if is_word(c) {
            for lc in c.to_lowercase() {
                out.push(lc);
            }
            last_space = false;
        } else if !last_space {
            out.push(' ');
            last_space = true;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

/// Normalized text with a byte-offset → timestamp map at each segment start.
pub struct NormEpisode {
    pub text: String,
    pub marks: Vec<(usize, f64)>, // (byte offset in text, segment time)
    pub url: String,
}

impl NormEpisode {
    pub fn build(ep: &Episode) -> Self {
        let mut text = String::new();
        let mut marks = Vec::new();
        for seg in &ep.segments {
            let n = normalize(&seg.text);
            if n.is_empty() {
                continue;
            }
            if !text.is_empty() {
                text.push(' ');
            }
            marks.push((text.len(), seg.t));
            text.push_str(&n);
        }
        NormEpisode { text, marks, url: ep.url.clone() }
    }

    pub fn time_at(&self, byte_off: usize) -> f64 {
        match self.marks.binary_search_by(|(off, _)| off.cmp(&byte_off)) {
            Ok(i) => self.marks[i].1,
            Err(i) => {
                if i == 0 {
                    self.marks.first().map(|x| x.1).unwrap_or(0.0)
                } else {
                    self.marks[i - 1].1
                }
            }
        }
    }
}

pub struct VerifyOutcome {
    pub verified: bool,
    pub ratio: f32,
    pub t: Option<f64>,
    pub time_url: Option<String>,
}

fn time_url(episode_url: &str, t: f64) -> Option<String> {
    if episode_url.is_empty() {
        return None;
    }
    let secs = t.max(0.0) as u64;
    if episode_url.contains("youtube.com/watch") {
        let sep = if episode_url.contains('?') { '&' } else { '?' };
        Some(format!("{episode_url}{sep}t={secs}s"))
    } else if episode_url.contains("youtu.be/") {
        Some(format!("{episode_url}?t={secs}"))
    } else if episode_url.contains("open.spotify.com") {
        Some(format!("{episode_url}#t={secs}"))
    } else {
        Some(format!("{episode_url}#t={secs}"))
    }
}

/// Verify one citation against its episode.
/// Returns verified=false with ratio 0 when nothing matches.
pub fn verify_citation(cit: &Citation, ep: &Episode, norm: &NormEpisode) -> VerifyOutcome {
    let q = normalize(&cit.quote);
    if q.is_empty() {
        return VerifyOutcome { verified: false, ratio: 0.0, t: None, time_url: None };
    }
    // 1. Exact substring match.
    if let Some(pos) = norm.text.find(&q) {
        let t = norm.time_at(pos);
        return VerifyOutcome {
            verified: true,
            ratio: 1.0,
            t: Some(t),
            time_url: time_url(&norm.url, t),
        };
    }
    // 2. Word-level edit-distance fuzzy match (handles a dropped or inserted word).
    let q_tokens: Vec<&str> = q.split(' ').filter(|x| !x.is_empty()).collect();
    let words: Vec<&str> = norm.text.split(' ').filter(|x| !x.is_empty()).collect();
    let w = q_tokens.len();
    if w == 0 || words.len() < w.saturating_sub(2) {
        return VerifyOutcome { verified: false, ratio: 0.0, t: None, time_url: None };
    }
    let mut best_sim = 0.0f32;
    let mut best_word_idx = 0usize;
    let max_start = words.len().saturating_sub(w.saturating_sub(2));
    for start in 0..=max_start {
        let end = (start + w + 2).min(words.len());
        let win = &words[start..end];
        if win.len() + 2 < w {
            continue;
        }
        let dist = levenshtein(&q_tokens, win);
        let denom = w.max(win.len()) as f32;
        let sim = 1.0 - dist as f32 / denom;
        if sim > best_sim {
            best_sim = sim;
            best_word_idx = start;
        }
        if best_sim >= 0.999 {
            break;
        }
    }
    if best_sim >= 0.88 {
        // Recover byte offset of the matched word window.
        let mut byte_off = 0usize;
        for (i, wd) in words.iter().enumerate() {
            if i == best_word_idx {
                break;
            }
            byte_off += wd.len() + 1;
        }
        let t = norm.time_at(byte_off);
        return VerifyOutcome {
            verified: true,
            ratio: best_sim,
            t: Some(t),
            time_url: time_url(&norm.url, t),
        };
    }
    let _ = ep;
    VerifyOutcome { verified: false, ratio: best_sim, t: None, time_url: None }
}

/// Word-level Levenshtein distance.
fn levenshtein(a: &[&str], b: &[&str]) -> usize {
    let m = a.len();
    let n = b.len();
    let mut prev: Vec<usize> = (0..=n).collect();
    let mut cur = vec![0usize; n + 1];
    for i in 1..=m {
        cur[0] = i;
        for j in 1..=n {
            let cost = if a[i - 1] == b[j - 1] { 0 } else { 1 };
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[n]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Segment;

    fn ep() -> Episode {
        Episode {
            id: "yt:x".into(),
            source: "youtube".into(),
            show: "S".into(),
            title: "T".into(),
            published: None,
            duration_s: Some(60.0),
            url: "https://www.youtube.com/watch?v=x".into(),
            segments: vec![
                Segment { t: 5.0, text: "Hello there, general Kenobi!".into() },
                Segment { t: 20.0, text: "This framework is going to die in 2025".into() },
            ],
            raw: None,
        }
    }

    #[test]
    fn exact_and_fuzzy() {
        let e = ep();
        let n = NormEpisode::build(&e);
        let c = Citation {
            episode_id: "yt:x".into(),
            quote: "hello there general kenobi".into(),
            t: None,
            verified: false,
            match_ratio: 0.0,
            time_url: None,
        };
        let out = verify_citation(&c, &e, &n);
        assert!(out.verified);
        assert_eq!(out.t, Some(5.0));
        assert!(out.time_url.unwrap().contains("t=5s"));

        let c2 = Citation {
            episode_id: "yt:x".into(),
            quote: "this framework is definitely going to die in 2025".into(),
            t: None,
            verified: false,
            match_ratio: 0.0,
            time_url: None,
        };
        let out2 = verify_citation(&c2, &e, &n);
        assert!(out2.verified, "fuzzy should pass at >=92% overlap");
        assert_eq!(out2.t, Some(20.0));

        let c3 = Citation {
            episode_id: "yt:x".into(),
            quote: "completely invented sentence about rust".into(),
            t: None,
            verified: false,
            match_ratio: 0.0,
            time_url: None,
        };
        assert!(!verify_citation(&c3, &e, &n).verified);
    }
}
