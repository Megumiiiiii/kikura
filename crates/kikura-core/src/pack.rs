//! Prompt packing: turn an Archive into one deterministic XML bundle that fits
//! inside SubQ Savant's 4M-token context window.

use crate::model::{format_duration, Archive};
use crate::token::estimate_tokens;

fn fmt_ts(t: f64) -> String {
    let s = t.max(0.0).round() as u64;
    format!("{:02}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
}

pub struct Packed {
    pub xml: String,
    pub included_episodes: usize,
    pub tokens: usize,
    pub truncated: bool,
}

/// Pack the whole archive into a single request-sized XML bundle.
/// Episode header carries `id`, `title`, `date`, `dur`, `url`; every segment is
/// prefixed with its start timestamp so any quote can be mapped back to a second.
pub fn pack_archive(archive: &Archive, budget_tokens: usize) -> Packed {
    let mut out = String::new();
    out.push_str(&format!(
        "<archive show=\"{}\" episodes=\"{}\">\n",
        escape_xml(&archive.show),
        archive.episodes.len()
    ));
    let mut tokens = estimate_tokens(&out);
    let mut included = 0usize;
    let mut truncated = false;

    for ep in &archive.episodes {
        let mut block = String::new();
        block.push_str(&format!(
            "<episode id=\"{}\" title=\"{}\" date=\"{}\" dur=\"{}\" url=\"{}\">\n",
            escape_xml(&ep.id),
            escape_xml(&ep.title),
            escape_xml(ep.published.as_deref().unwrap_or("")),
            ep.duration_s.map(format_duration).unwrap_or_default(),
            escape_xml(&ep.url),
        ));
        for seg in &ep.segments {
            block.push('[');
            block.push_str(&fmt_ts(seg.t));
            block.push_str("] ");
            block.push_str(&seg.text);
            block.push('\n');
        }
        block.push_str("</episode>\n");
        let t = estimate_tokens(&block);
        if tokens + t > budget_tokens {
            truncated = true;
            break;
        }
        tokens += t;
        out.push_str(&block);
        included += 1;
    }
    out.push_str("</archive>\n");
    Packed { xml: out, included_episodes: included, tokens, truncated }
}

pub fn escape_xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Episode, Segment};

    #[test]
    fn packs_and_respects_budget() {
        let a = Archive {
            show: "Test".into(),
            episodes: vec![Episode {
                id: "yt:1".into(),
                source: "youtube".into(),
                show: "Test".into(),
                title: "Ep 1".into(),
                published: None,
                duration_s: Some(120.0),
                url: "https://youtu.be/1".into(),
                segments: vec![Segment { t: 12.0, text: "hello world".into() }],
                raw: None,
            }],
        };
        let p = pack_archive(&a, 10_000);
        assert_eq!(p.included_episodes, 1);
        assert!(p.xml.contains("[00:00:12] hello world"));
        assert!(p.xml.contains("id=\"yt:1\""));
        let small = pack_archive(&a, 10);
        assert!(small.truncated);
    }
}
