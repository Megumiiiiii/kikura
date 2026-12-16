//! Core data model for Kikura: archives, episodes with timestamped segments,
//! analysis findings and verification results.

use serde::{Deserialize, Serialize};

/// One timestamped utterance segment (start time in seconds + verbatim text).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Segment {
    pub t: f64,
    pub text: String,
}

/// A single episode / video / document in an archive.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Episode {
    /// Stable id, e.g. `yt:fpjDwg-1ATA`
    pub id: String,
    /// `youtube` | `rss` | `apple` | `spotify` | `local`
    pub source: String,
    #[serde(default)]
    pub show: String,
    pub title: String,
    #[serde(default)]
    pub published: Option<String>,
    #[serde(default)]
    pub duration_s: Option<f64>,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub segments: Vec<Segment>,
    /// Relative path to the raw transcript file, when kept.
    #[serde(default)]
    pub raw: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Archive {
    #[serde(default)]
    pub show: String,
    #[serde(default)]
    pub episodes: Vec<Episode>,
}

impl Episode {
    /// Plain text of the episode (segments joined with spaces).
    pub fn text(&self) -> String {
        self.segments
            .iter()
            .map(|s| s.text.as_str())
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Short display reference for prompts.
    pub fn display_time_range(&self) -> String {
        match self.duration_s {
            Some(d) if d > 0.0 => format_duration(d),
            _ => String::new(),
        }
    }
}

impl Archive {
    pub fn total_chars(&self) -> usize {
        self.episodes.iter().map(|e| e.text().chars().count()).sum()
    }
}

pub fn format_duration(seconds: f64) -> String {
    let s = seconds.max(0.0).round() as u64;
    let h = s / 3600;
    let m = (s % 3600) / 60;
    let sec = s % 60;
    if h > 0 {
        format!("{h}:{m:02}:{sec:02}")
    } else {
        format!("{m}:{sec:02}")
    }
}

/// A single citation returned by the model, before/after verification.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Citation {
    pub episode_id: String,
    /// Verbatim quote as returned by the model.
    pub quote: String,
    /// Seconds into the episode, filled in by the deterministic verifier.
    #[serde(default)]
    pub t: Option<f64>,
    #[serde(default)]
    pub verified: bool,
    #[serde(default)]
    pub match_ratio: f32,
    #[serde(default)]
    pub time_url: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct MindChange {
    pub person: String,
    pub topic: String,
    pub before: Citation,
    pub after: Citation,
    pub summary: String,
    #[serde(default)]
    pub confidence: Option<f32>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct PhantomDebate {
    pub topic: String,
    pub a: Citation,
    pub b: Citation,
    pub summary: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct AbandonedPrediction {
    pub prediction: String,
    pub made_in: Citation,
    pub summary: String,
}

/// A substantive per-episode summary (overview, concrete key points, takeaway).
/// Deserializes from `{episode_id, summary, key_points?, takeaway?}` or legacy
/// `["yt:id", "summary"]` tuples.
#[derive(Serialize, Clone, Debug)]
pub struct EpisodeSummary {
    pub episode_id: String,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub key_points: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub takeaway: String,
}

impl<'de> Deserialize<'de> for EpisodeSummary {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let v = serde_json::Value::deserialize(d)?;
        if let Some(arr) = v.as_array() {
            if arr.len() >= 2 {
                let id = arr[0].as_str().ok_or_else(|| D::Error::custom("episode id must be a string"))?;
                let sum = arr[1].as_str().ok_or_else(|| D::Error::custom("summary must be a string"))?;
                return Ok(EpisodeSummary {
                    episode_id: id.to_string(),
                    summary: sum.to_string(),
                    key_points: Vec::new(),
                    takeaway: String::new(),
                });
            }
            return Err(D::Error::custom("episode summary array needs 2 items"));
        }
        if let Some(obj) = v.as_object() {
            let id = obj
                .get("episode_id")
                .and_then(|x| x.as_str())
                .ok_or_else(|| D::Error::custom("missing episode_id"))?;
            let sum = obj
                .get("summary")
                .and_then(|x| x.as_str())
                .ok_or_else(|| D::Error::custom("missing summary"))?;
            let key_points = obj
                .get("key_points")
                .and_then(|x| x.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(|s| s.trim().to_string()))
                        .filter(|s| !s.is_empty())
                        .collect()
                })
                .unwrap_or_default();
            let takeaway = obj
                .get("takeaway")
                .and_then(|x| x.as_str())
                .map(|s| s.trim().to_string())
                .unwrap_or_default();
            return Ok(EpisodeSummary {
                episode_id: id.to_string(),
                summary: sum.trim().to_string(),
                key_points,
                takeaway,
            });
        }
        Err(D::Error::custom("episode summary must be {episode_id, summary, ...} or [id, summary]"))
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Findings {
    #[serde(default)]
    pub archive_summary: String,
    #[serde(default)]
    pub episode_summaries: Vec<EpisodeSummary>,
    #[serde(default)]
    pub mind_changes: Vec<MindChange>,
    #[serde(default)]
    pub abandoned_predictions: Vec<AbandonedPrediction>,
    #[serde(default)]
    pub phantom_debates: Vec<PhantomDebate>,
}

/// The raw model response + usage stats stored next to the findings.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct AnalyzeReport {
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub prompt_tokens: u64,
    #[serde(default)]
    pub completion_tokens: u64,
    #[serde(default)]
    pub elapsed_ms: u64,
    #[serde(default)]
    pub bundle_tokens: usize,
    #[serde(default)]
    pub episodes: usize,
    /// How many whole-archive Savant requests produced this report (1 for the
    /// forensic pass; 2 when a separate summary pass is merged in showcase).
    #[serde(default = "default_one")]
    pub requests: u32,
    #[serde(default)]
    pub findings: Findings,
    #[serde(default)]
    pub verification: VerificationSummary,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct VerificationSummary {
    pub citations_total: usize,
    pub citations_verified: usize,
    pub citations_rejected: usize,
}

fn default_one() -> u32 {
    1
}
