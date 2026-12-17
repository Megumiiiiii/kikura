//! Chunked-RAG baseline for the ablation: fixed-size chunks + BM25 retrieval +
//! the same questions asked to a short-context model. Kikura records honest
//! numbers so the long-context advantage is measurable, not asserted.

use crate::model::*;
use crate::provider::{ChatMessage, Provider};
use crate::verify::normalize;
use anyhow::Result;
use std::collections::{HashMap, HashSet};

pub struct Chunk {
    pub episode_id: String,
    pub t: f64,
    pub text: String,
}

/// Split the archive into ~`target_chars` chunks (no overlap, chunking by words).
pub fn chunk_archive(a: &Archive, target_chars: usize) -> Vec<Chunk> {
    let mut out = Vec::new();
    for ep in &a.episodes {
        let mut buf = String::new();
        let mut start_t = ep.segments.first().map(|s| s.t).unwrap_or(0.0);
        for seg in &ep.segments {
            if buf.is_empty() {
                start_t = seg.t;
            }
            if buf.len() + seg.text.len() + 1 > target_chars && !buf.is_empty() {
                out.push(Chunk { episode_id: ep.id.clone(), t: start_t, text: std::mem::take(&mut buf) });
                start_t = seg.t;
            }
            if !buf.is_empty() {
                buf.push(' ');
            }
            buf.push_str(&seg.text);
        }
        if !buf.is_empty() {
            out.push(Chunk { episode_id: ep.id.clone(), t: start_t, text: buf });
        }
    }
    out
}

fn tokenize(s: &str) -> Vec<String> {
    normalize(s)
        .split(' ')
        .filter(|w| w.len() > 1)
        .map(|w| w.to_string())
        .collect()
}

pub struct Bm25 {
    pub chunks: Vec<Chunk>,
    docs: Vec<Vec<String>>,
    df: HashMap<String, usize>,
    avgdl: f64,
}

impl Bm25 {
    pub fn new(chunks: Vec<Chunk>) -> Self {
        let docs: Vec<Vec<String>> = chunks.iter().map(|c| tokenize(&c.text)).collect();
        let mut df: HashMap<String, usize> = HashMap::new();
        let mut total = 0usize;
        for d in &docs {
            total += d.len();
            let uniq: HashSet<&String> = d.iter().collect();
            for t in uniq {
                *df.entry(t.clone()).or_insert(0) += 1;
            }
        }
        let avgdl = if docs.is_empty() { 0.0 } else { total as f64 / docs.len() as f64 };
        Self { chunks, docs, df, avgdl }
    }

    pub fn search(&self, query: &str, k: usize) -> Vec<usize> {
        let q = tokenize(query);
        let n = self.docs.len() as f64;
        let k1 = 1.5f64;
        let b = 0.75f64;
        let mut scored: Vec<(usize, f64)> = Vec::new();
        for (i, d) in self.docs.iter().enumerate() {
            let mut score = 0.0;
            let dl = d.len() as f64;
            for term in &q {
                let Some(&df) = self.df.get(term) else { continue };
                let tf = d.iter().filter(|t| *t == term).count() as f64;
                if tf == 0.0 {
                    continue;
                }
                let idf = ((n - df as f64 + 0.5) / (df as f64 + 0.5) + 1.0).ln();
                score += idf * (tf * (k1 + 1.0)) / (tf + k1 * (1.0 - b + b * dl / self.avgdl.max(1.0)));
            }
            if score > 0.0 {
                scored.push((i, score));
            }
        }
        scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        scored.into_iter().take(k).map(|(i, _)| i).collect()
    }
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug)]
pub struct RagQueryResult {
    pub kind: String,
    pub question: String,
    pub target_episode: String,
    pub target_quote: String,
    pub quote_recall: f32,
    pub right_episode: bool,
    pub retrieved_same_episode: bool,
    pub answer: String,
    pub prompt_tokens: u64,
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Default)]
pub struct RagReport {
    pub provider: String,
    pub model: String,
    pub chunk_chars: usize,
    pub top_k: usize,
    pub corpus_tokens_retrieved_per_query: usize,
    pub queries: Vec<RagQueryResult>,
    pub avg_quote_recall: f32,
    pub quote_hit_rate: f32,
    pub episode_hit_rate: f32,
}

fn quote_recall(quote: &str, answer: &str) -> f32 {
    let q: HashMap<String, usize> = tokenize(quote).into_iter().fold(HashMap::new(), |mut m, t| {
        *m.entry(t).or_insert(0) += 1;
        m
    });
    if q.is_empty() {
        return 0.0;
    }
    let a: HashSet<String> = tokenize(answer).into_iter().collect();
    let total: usize = q.values().sum();
    let hit: usize = q.iter().filter(|(t, _)| a.contains(*t)).map(|(_, c)| *c).sum();
    hit as f32 / total as f32
}

/// Questions derived from Savant's verified findings, used to probe the RAG baseline.
pub fn queries_from_findings(f: &Findings) -> Vec<(String, String, String, String)> {
    let mut qs = Vec::new();
    for mc in &f.mind_changes {
        qs.push((
            "mind_change".to_string(),
            mc.after.episode_id.clone(),
            mc.after.quote.clone(),
            format!(
                "Has {} changed their position on \"{}\"? Quote their before and after statements and name the episodes.",
                mc.person, mc.topic
            ),
        ));
    }
    for ap in &f.abandoned_predictions {
        qs.push((
            "abandoned_prediction".to_string(),
            ap.made_in.episode_id.clone(),
            ap.made_in.quote.clone(),
            format!("What did they predict about \"{}\", and was it ever revisited?", ap.prediction),
        ));
    }
    for pd in &f.phantom_debates {
        qs.push((
            "phantom_debate".to_string(),
            pd.a.episode_id.clone(),
            pd.a.quote.clone(),
            format!("Which episodes argue opposite sides of \"{}\"? Quote both.", pd.topic),
        ));
    }
    qs
}

pub fn run_baseline(
    provider: &Provider,
    archive: &Archive,
    findings: &Findings,
    chunk_chars: usize,
    top_k: usize,
    max_tokens: Option<u32>,
    limit_queries: usize,
) -> Result<RagReport> {
    run_baseline_with_progress(
        provider,
        archive,
        findings,
        chunk_chars,
        top_k,
        max_tokens,
        limit_queries,
        |_, _, _| {},
    )
}

pub fn run_baseline_with_progress<F>(
    provider: &Provider,
    archive: &Archive,
    findings: &Findings,
    chunk_chars: usize,
    top_k: usize,
    max_tokens: Option<u32>,
    limit_queries: usize,
    mut on_progress: F,
) -> Result<RagReport>
where
    F: FnMut(usize, usize, &str),
{
    let chunks = chunk_archive(archive, chunk_chars);
    let corpus_tokens = chunks.iter().map(|c| c.text.len() / 4).sum::<usize>() / chunks.len().max(1);
    let index = Bm25::new(chunks);
    let mut queries = queries_from_findings(findings);
    if limit_queries > 0 && queries.len() > limit_queries {
        queries.truncate(limit_queries);
    }
    let total_queries = queries.len();
    let mut results = Vec::new();
    for (idx, (kind, target_ep, target_quote, question)) in queries.into_iter().enumerate() {
        on_progress(
            idx,
            total_queries,
            &format!("RAG query [{}/{}]: {}", idx + 1, total_queries, question),
        );
        let hits = index.search(&question, top_k);
        let mut ctx = String::new();
        let mut retrieved_same_episode = false;
        for h in &hits {
            let c = &index.chunks[*h];
            if c.episode_id == target_ep {
                retrieved_same_episode = true;
            }
            ctx.push_str(&format!("[episode_id={}]\n{}\n\n", c.episode_id, c.text));
        }
        let messages = vec![
            ChatMessage::system(
                "You answer questions using ONLY the retrieved transcript chunks. Cite the episode_id you used.",
            ),
            ChatMessage::user(format!("Question: {question}\n\nRetrieved chunks:\n{ctx}")),
        ];
        let mut out_res = None;
        let mut last_err = None;
        for attempt in 0..4u64 {
            match provider.chat(&messages, max_tokens.or(Some(400))) {
                Ok(o) => {
                    out_res = Some(o);
                    break;
                }
                Err(e) => {
                    last_err = Some(e);
                    std::thread::sleep(std::time::Duration::from_secs(4 + attempt * 5));
                }
            }
        }
        let out = match out_res {
            Some(o) => o,
            None => return Err(last_err.unwrap_or_else(|| anyhow::anyhow!("baseline call failed"))),
        };
        let recall = quote_recall(&target_quote, &out.content);
        let right_ep = out.content.contains(&target_ep)
            || archive
                .episodes
                .iter()
                .find(|e| e.id == target_ep)
                .map(|e| normalize(&out.content).contains(&normalize(&e.title)))
                .unwrap_or(false);
        results.push(RagQueryResult {
            kind,
            question,
            target_episode: target_ep,
            target_quote,
            quote_recall: recall,
            right_episode: right_ep,
            retrieved_same_episode,
            answer: out.content,
            prompt_tokens: out.prompt_tokens,
        });
        on_progress(
            idx + 1,
            total_queries,
            &format!("Completed RAG query [{}/{}] (quote recall {:.0}%)", idx + 1, total_queries, recall * 100.0),
        );
    }
    let n = results.len().max(1) as f32;
    let report = RagReport {
        provider: provider.name.clone(),
        model: provider.model.clone(),
        chunk_chars,
        top_k,
        corpus_tokens_retrieved_per_query: corpus_tokens,
        avg_quote_recall: results.iter().map(|r| r.quote_recall).sum::<f32>() / n,
        quote_hit_rate: results.iter().filter(|r| r.quote_recall >= 0.6).count() as f32 / n,
        episode_hit_rate: results.iter().filter(|r| r.right_episode).count() as f32 / n,
        queries: results,
    };
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Segment;

    #[test]
    fn bm25_finds_matching_chunk() {
        let a = Archive {
            show: "S".into(),
            episodes: vec![
                Episode {
                    id: "yt:a".into(),
                    source: "youtube".into(),
                    show: "S".into(),
                    title: "A".into(),
                    published: None,
                    duration_s: None,
                    url: String::new(),
                    segments: vec![Segment { t: 0.0, text: "rust borrow checker lifetimes".into() }],
                    raw: None,
                },
                Episode {
                    id: "yt:b".into(),
                    source: "youtube".into(),
                    show: "S".into(),
                    title: "B".into(),
                    published: None,
                    duration_s: None,
                    url: String::new(),
                    segments: vec![Segment { t: 0.0, text: "cooking pasta with basil".into() }],
                    raw: None,
                },
            ],
        };
        let idx = Bm25::new(chunk_archive(&a, 500));
        let hits = idx.search("borrow checker", 1);
        assert_eq!(idx.chunks[hits[0]].episode_id, "yt:a");
    }
}
