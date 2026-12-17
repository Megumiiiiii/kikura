//! Provider layer: OpenAI-compatible Chat Completions over HTTP(S).
//!
//! Supported presets:
//!   subq        -> https://api.subq.ai/v1                      (subq-savant-1.4, 4M ctx)
//!   opencode    -> OpenCode Zen API key                         (OPENCODE_BASE_URL override)
//!   opencode-go -> OpenCode Go subscription gateway            (OPENCODE_GO_BASE_URL override)
//!   commandcode -> https://api.commandcode.ai/provider/v1
//!   openrouter  -> https://openrouter.ai/api/v1
//!   custom      -> any OpenAI-compatible URL (KIKURA_BASE_URL / KIKURA_API_KEY)
//!
//! Keys are read from environment variables (or a loaded `.env` file) and are
//! never logged or persisted by Kikura.

use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use std::time::Duration;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
}

impl ChatMessage {
    pub fn system(c: impl Into<String>) -> Self {
        Self { role: "system".into(), content: c.into() }
    }
    pub fn user(c: impl Into<String>) -> Self {
        Self { role: "user".into(), content: c.into() }
    }
}

#[derive(Clone, Debug)]
pub struct Provider {
    pub name: String,
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    pub reasoning_effort: Option<String>,
}

#[derive(Deserialize, Debug)]
struct UsageDetails {
    #[serde(default)]
    reasoning_tokens: u64,
}

#[derive(Deserialize, Debug)]
struct Usage {
    #[serde(default)]
    prompt_tokens: u64,
    #[serde(default)]
    completion_tokens: u64,
    #[serde(default)]
    completion_tokens_details: Option<UsageDetails>,
}

#[derive(Deserialize, Debug)]
struct ChoiceMessage {
    #[serde(default)]
    content: serde_json::Value,
}

#[derive(Deserialize, Debug)]
struct Choice {
    message: ChoiceMessage,
    #[serde(default)]
    finish_reason: Option<String>,
}

#[derive(Deserialize, Debug)]
struct ChatResp {
    #[serde(default)]
    choices: Vec<Choice>,
    #[serde(default)]
    usage: Option<Usage>,
    #[serde(default)]
    error: Option<serde_json::Value>,
}

#[derive(Debug, Clone)]
pub struct ChatOutcome {
    pub content: String,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
}

fn env_first(names: &[&str]) -> Option<String> {
    for n in names {
        if let Ok(v) = std::env::var(n) {
            if !v.trim().is_empty() {
                return Some(v.trim().to_string());
            }
        }
    }
    None
}

/// Load simple KEY=VALUE lines from a dotenv-style file (without overriding
/// variables already present in the environment).
pub fn load_env_file(path: &std::path::Path) -> usize {
    let Ok(txt) = std::fs::read_to_string(path) else { return 0 };
    let mut n = 0;
    for line in txt.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else { continue };
        let k = k.trim();
        if k.is_empty() || std::env::var(k).is_ok() {
            continue;
        }
        let v = v.trim().trim_matches('"').trim_matches('\'');
        std::env::set_var(k, v);
        n += 1;
    }
    n
}

impl Provider {
    /// Build a provider from a preset name. `model` overrides the default.
    pub fn preset(name: &str, model: Option<&str>) -> Result<Self> {
        let lower = name.to_lowercase();
        let (base, key, default_model) = match lower.as_str() {
            "subq" | "subq-savant" => (
                env_first(&["SUBQ_BASE_URL"]).unwrap_or_else(|| "https://api.subq.ai/v1".into()),
                env_first(&["SUBQ_API_KEY", "HERMES_CUSTOM_API_SUBQ_AI_4F2C7B9C_API_KEY"])
                    .ok_or_else(|| anyhow!("missing SUBQ_API_KEY"))?,
                "subq-savant-1.4".to_string(),
            ),
            "opencode" => (
                env_first(&["OPENCODE_BASE_URL"]).unwrap_or_else(|| "https://opencode.ai/zen/v1".into()),
                env_first(&["OPENCODE_API_KEY", "OPENCODE_ZEN_API_KEY"])
                    .ok_or_else(|| anyhow!("missing OPENCODE_API_KEY"))?,
                "qwen3-coder".to_string(),
            ),
            "opencode-go" => (
                env_first(&["OPENCODE_GO_BASE_URL"]).unwrap_or_else(|| "https://opencode.ai/zen/go/v1".into()),
                env_first(&["OPENCODE_GO_API_KEY", "OPENCODE_API_KEY"])
                    .ok_or_else(|| anyhow!("missing OPENCODE_GO_API_KEY"))?,
                "subq-savant-1.4".to_string(),
            ),
            "commandcode" => (
                env_first(&["COMMANDCODE_BASE_URL"])
                    .unwrap_or_else(|| "https://api.commandcode.ai/provider/v1".into()),
                env_first(&["COMMANDCODE_API_KEY", "HERMES_CUSTOM_API_COMMANDCODE_AI_API_KEY"])
                    .ok_or_else(|| anyhow!("missing COMMANDCODE_API_KEY"))?,
                "deepseek-v4.1-flash".to_string(),
            ),
            "openrouter" => (
                env_first(&["OPENROUTER_BASE_URL"]).unwrap_or_else(|| "https://openrouter.ai/api/v1".into()),
                env_first(&["OPENROUTER_API_KEY"]).ok_or_else(|| anyhow!("missing OPENROUTER_API_KEY"))?,
                "google/gemini-2.5-flash".to_string(),
            ),
            "gemini-app" => (
                env_first(&["KIKURA_GEMINI_BASE_URL"]).unwrap_or_else(|| "http://127.0.0.1:18989/v1".into()),
                env_first(&["MCP_GEMINI_APP_API_KEY"])
                    .ok_or_else(|| anyhow!("missing MCP_GEMINI_APP_API_KEY"))?,
                "gemini-neon".to_string(),
            ),
            "custom" => (
                env_first(&["KIKURA_BASE_URL"]).ok_or_else(|| anyhow!("missing KIKURA_BASE_URL"))?,
                env_first(&["KIKURA_API_KEY"]).ok_or_else(|| anyhow!("missing KIKURA_API_KEY"))?,
                env_first(&["KIKURA_MODEL"]).ok_or_else(|| anyhow!("missing KIKURA_MODEL"))?,
            ),
            other => return Err(anyhow!("unknown provider preset: {other}")),
        };
        Ok(Self {
            name: lower,
            base_url: base.trim_end_matches('/').to_string(),
            api_key: key,
            model: model.map(|s| s.to_string()).unwrap_or(default_model),
            reasoning_effort: None,
        })
    }

    pub fn with_reasoning(mut self, effort: &str) -> Self {
        self.reasoning_effort = Some(effort.to_string());
        self
    }

    /// Blocking chat completion with long timeout (long-context requests can
    /// take several minutes on a 3M-token prompt).
    pub fn chat(&self, messages: &[ChatMessage], max_tokens: Option<u32>) -> Result<ChatOutcome> {
        let mut body = serde_json::json!({
            "model": self.model,
            "messages": messages,
        });
        if let Some(m) = max_tokens {
            body["max_tokens"] = serde_json::json!(m);
        }
        if let Some(r) = &self.reasoning_effort {
            body["reasoning_effort"] = serde_json::json!(r);
            if self.name == "openrouter" {
                body["reasoning"] = serde_json::json!({ "effort": r });
            }
        }
        if std::env::var("KIKURA_STREAM").ok().as_deref() == Some("1") {
            return self.chat_stream(body);
        }
        let url = format!("{}/chat/completions", self.base_url);
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(30))
            .timeout_read(Duration::from_secs(7200))
            .timeout_write(Duration::from_secs(120))
            .build();
        let mut req = agent.post(&url);
        if !self.api_key.is_empty() {
            req = req.set("Authorization", &format!("Bearer {}", self.api_key));
        }
        req = self.apply_provider_headers(req);
        let resp = match req.send_json(&body) {
            Ok(r) => r,
            Err(ureq::Error::Status(code, r)) => {
                let text = r.into_string().unwrap_or_default();
                return Err(anyhow!("provider {url} returned HTTP {code}: {}", truncate(&text, 800)));
            }
            Err(e) => return Err(anyhow!("provider {url} transport error: {e}")),
        };
        let text = resp.into_string().context("read provider response")?;
        let parsed: ChatResp = serde_json::from_str(&text)
            .with_context(|| format!("bad provider JSON: {}", truncate(&text, 600)))?;
        if let Some(err) = parsed.error {
            return Err(anyhow!("provider error: {err}"));
        }
        let mut finish_reason = String::new();
        let content = parsed
            .choices
            .into_iter()
            .next()
            .map(|c| {
                finish_reason = c.finish_reason.unwrap_or_default();
                match c.message.content {
                    serde_json::Value::String(s) => s,
                    serde_json::Value::Array(parts) => parts
                        .iter()
                        .filter_map(|p| p.get("text").and_then(|t| t.as_str()))
                        .collect::<Vec<_>>()
                        .join(""),
                    other => other.to_string(),
                }
            })
            .unwrap_or_default();
        let (pt, ct, rt) = parsed
            .usage
            .as_ref()
            .map(|u| (u.prompt_tokens, u.completion_tokens, u.completion_tokens_details.as_ref().map(|d| d.reasoning_tokens).unwrap_or(0)))
            .unwrap_or((0, 0, 0));
        if content.trim().is_empty() || content.trim() == "null" {
            return Err(anyhow!(
                "empty content (finish_reason={finish_reason}, completion_tokens={ct}, reasoning_tokens={rt}); raise max_tokens — reasoning tokens count toward completion_tokens"
            ));
        }
        Ok(ChatOutcome { content, prompt_tokens: pt, completion_tokens: ct })
    }

    fn apply_provider_headers(&self, mut req: ureq::Request) -> ureq::Request {
        if self.name == "openrouter" {
            req = req
                .set("HTTP-Referer", "https://github.com/Megumiiiiii/kikura")
                .set("X-Title", "Kikura");
        }
        if self.name == "opencode-go"
            || self.name == "opencode"
            || self.base_url.contains("opencode.ai")
        {
            req = req.set("x-opencode-session", opencode_session_id());
        }
        req
    }

    /// SSE streaming variant (`stream: true`), keeps the connection alive while
    /// a multi-million-token request is thinking.
    fn chat_stream(&self, mut body: serde_json::Value) -> Result<ChatOutcome> {
        use std::io::BufRead;
        body["stream"] = serde_json::json!(true);
        body["stream_options"] = serde_json::json!({ "include_usage": true });
        let url = format!("{}/chat/completions", self.base_url);
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(30))
            .timeout_read(Duration::from_secs(7200))
            .timeout_write(Duration::from_secs(120))
            .build();
        let mut req = agent.post(&url);
        if !self.api_key.is_empty() {
            req = req.set("Authorization", &format!("Bearer {}", self.api_key));
        }
        req = self.apply_provider_headers(req);
        let resp = match req.send_json(&body) {
            Ok(r) => r,
            Err(ureq::Error::Status(code, r)) => {
                let text = r.into_string().unwrap_or_default();
                return Err(anyhow!("provider {url} returned HTTP {code}: {}", truncate(&text, 800)));
            }
            Err(e) => return Err(anyhow!("provider {url} transport error: {e}")),
        };
        let reader = std::io::BufReader::new(resp.into_reader());
        let mut content = String::new();
        let mut prompt_tokens = 0u64;
        let mut completion_tokens = 0u64;
        for line in reader.lines() {
            let line = line.context("stream read failed")?;
            let Some(data) = line.strip_prefix("data:") else { continue };
            let data = data.trim();
            if data.is_empty() {
                continue;
            }
            if data == "[DONE]" {
                break;
            }
            let v: serde_json::Value = match serde_json::from_str(data) {
                Ok(v) => v,
                Err(_) => continue,
            };
            if let Some(err) = v.get("error") {
                return Err(anyhow!("stream error: {err}"));
            }
            if let Some(ch) = v["choices"].get(0) {
                if let Some(s) = ch["delta"]["content"].as_str() {
                    content.push_str(s);
                }
            }
            if let Some(u) = v.get("usage") {
                if let Some(p) = u["prompt_tokens"].as_u64() {
                    prompt_tokens = p;
                }
                if let Some(c) = u["completion_tokens"].as_u64() {
                    completion_tokens = c;
                }
            }
        }
        if content.trim().is_empty() || content.trim() == "null" {
            return Err(anyhow!(
                "empty streamed content (completion_tokens={completion_tokens}); raise max_tokens"
            ));
        }
        Ok(ChatOutcome { content, prompt_tokens, completion_tokens })
    }
}

fn opencode_session_id() -> &'static str {
    static SESSION_ID: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    SESSION_ID.get_or_init(|| {
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        format!("ses_kikura_{ts}_{}", std::process::id())
    })
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        let t: String = s.chars().take(n).collect();
        format!("{t}…")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_file_loading_does_not_override() {
        let p = std::env::temp_dir().join("kikura_test.env");
        std::fs::write(&p, "KIKURA_TEST_X=hello\n# comment\n").unwrap();
        std::env::remove_var("KIKURA_TEST_X");
        load_env_file(&p);
        assert_eq!(std::env::var("KIKURA_TEST_X").unwrap(), "hello");
    }
}
