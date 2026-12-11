use crate::config::{LlmProvider, Settings};
use anyhow::{Context, Result};
use serde_json::{json, Value};

fn client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(180))
        .build()?)
}

/// One completion call. system+user -> assistant text.
/// All numeric content in prompts must come from deterministic calculations.
pub async fn complete(
    settings: &Settings,
    system: &str,
    user: &str,
    max_tokens: u32,
) -> Result<String> {
    let key = settings.resolved_key();
    let model = if settings.model.trim().is_empty() {
        settings.provider.default_model().to_string()
    } else {
        settings.model.clone()
    };
    let c = client()?;
    match settings.provider {
        LlmProvider::Gemini => {
            let k = key.context("Gemini API key not set (Settings page or GEMINI_API_KEY)")?;
            let url = format!(
                "https://generativelanguage.googleapis.com/v1beta/models/{}:generateContent",
                model
            );
            let body = json!({
                "systemInstruction": {"parts": [{"text": system}]},
                "contents": [{"parts": [{"text": user}]}],
                "generationConfig": {"maxOutputTokens": max_tokens, "temperature": 0.2}
            });
            let resp = c
                .post(&url)
                .header("x-goog-api-key", k)
                .json(&body)
                .send()
                .await?;
            let status = resp.status();
            let v: Value = resp.json().await.unwrap_or(Value::Null);
            if !status.is_success() {
                anyhow::bail!("Gemini HTTP {status}: {}", snippet(&v));
            }
            let text = v
                .get("candidates")
                .and_then(|a| a.as_array())
                .and_then(|a| a.first())
                .and_then(|cand| cand.get("content"))
                .and_then(|ct| ct.get("parts"))
                .and_then(|p| p.as_array())
                .map(|parts| {
                    parts
                        .iter()
                        .filter_map(|p| p.get("text").and_then(|t| t.as_str()))
                        .collect::<Vec<_>>()
                        .join("")
                })
                .unwrap_or_default();
            Ok(text)
        }
        LlmProvider::Anthropic => {
            let k =
                key.context("Anthropic API key not set (Settings page or ANTHROPIC_API_KEY)")?;
            let body = json!({
                "model": model,
                "max_tokens": max_tokens,
                "temperature": 0.2,
                "system": system,
                "messages": [{"role": "user", "content": user}]
            });
            let resp = c
                .post("https://api.anthropic.com/v1/messages")
                .header("x-api-key", k)
                .header("anthropic-version", "2023-06-01")
                .header("content-type", "application/json")
                .json(&body)
                .send()
                .await?;
            let status = resp.status();
            let v: Value = resp.json().await.unwrap_or(Value::Null);
            if !status.is_success() {
                anyhow::bail!("Anthropic HTTP {status}: {}", snippet(&v));
            }
            let text = v
                .get("content")
                .and_then(|a| a.as_array())
                .map(|blocks| {
                    blocks
                        .iter()
                        .filter_map(|b| b.get("text").and_then(|t| t.as_str()))
                        .collect::<Vec<_>>()
                        .join("")
                })
                .unwrap_or_default();
            Ok(text)
        }
        _ => {
            // OpenAI-compatible: OpenAI, OpenRouter, Ollama, Custom
            let base = if settings.base_url.trim().is_empty() {
                settings.provider.default_base_url().to_string()
            } else {
                settings.base_url.trim_end_matches('/').to_string()
            };
            let url = format!("{}/chat/completions", base);
            let mut req = c.post(&url).json(&json!({
                "model": model,
                "messages": [
                    {"role": "system", "content": system},
                    {"role": "user", "content": user}
                ],
                "temperature": 0.2,
                "max_tokens": max_tokens
            }));
            if let Some(k) = &key {
                req = req.header("Authorization", format!("Bearer {}", k));
            }
            let resp = req.send().await?;
            let status = resp.status();
            let v: Value = resp.json().await.unwrap_or(Value::Null);
            if !status.is_success() {
                anyhow::bail!("LLM HTTP {status}: {}", snippet(&v));
            }
            let text = v
                .get("choices")
                .and_then(|a| a.as_array())
                .and_then(|a| a.first())
                .and_then(|ch| ch.get("message"))
                .and_then(|m| m.get("content"))
                .and_then(|t| t.as_str())
                .unwrap_or("")
                .to_string();
            Ok(text)
        }
    }
}

fn snippet(v: &Value) -> String {
    let s = v.to_string();
    s.chars().take(400).collect()
}

pub async fn test_connection(settings: &Settings) -> Result<String> {
    let out = complete(
        settings,
        "You are a connectivity check.",
        "Reply with exactly: OK",
        16,
    )
    .await?;
    if out.trim().is_empty() {
        anyhow::bail!("Provider returned an empty response");
    }
    Ok(format!("Connected — model `{}` responded.", settings.model))
}

#[derive(Debug, Clone, Default)]
pub struct SearchHit {
    pub title: String,
    pub url: String,
    pub snippet: String,
    pub source: String,
}

/// Live web search for recent filings/news/catalysts.
/// Modes: llm-native (handled by caller via complete with search-enabled models is
/// provider-specific; here we implement key-based search APIs), tavily, brave.
pub async fn web_search(
    settings: &Settings,
    query: &str,
    max_results: usize,
) -> Result<Vec<SearchHit>> {
    let c = client()?;
    match settings.search_provider.as_str() {
        "tavily" => {
            let k = settings
                .resolved_search_key()
                .context("Tavily API key not set (Settings or TAVILY_API_KEY)")?;
            let body = json!({
                "api_key": k,
                "query": query,
                "max_results": max_results,
                "search_depth": "basic",
                "topic": "news"
            });
            let resp = c
                .post("https://api.tavily.com/search")
                .json(&body)
                .send()
                .await?;
            let v: Value = resp.json().await.unwrap_or(Value::Null);
            let mut out = Vec::new();
            if let Some(results) = v.get("results").and_then(|r| r.as_array()) {
                for r in results {
                    out.push(SearchHit {
                        title: r
                            .get("title")
                            .and_then(|x| x.as_str())
                            .unwrap_or("")
                            .to_string(),
                        url: r
                            .get("url")
                            .and_then(|x| x.as_str())
                            .unwrap_or("")
                            .to_string(),
                        snippet: r
                            .get("content")
                            .and_then(|x| x.as_str())
                            .unwrap_or("")
                            .to_string(),
                        source: "Tavily".to_string(),
                    });
                }
            }
            Ok(out)
        }
        "brave" => {
            let k = settings
                .resolved_search_key()
                .context("Brave Search API key not set (Settings or BRAVE_SEARCH_API_KEY)")?;
            let url = format!(
                "https://api.search.brave.com/res/v1/news/search?q={}&count={}",
                percent_encoding::utf8_percent_encode(query, percent_encoding::NON_ALPHANUMERIC),
                max_results
            );
            let resp = c
                .get(&url)
                .header("X-Subscription-Token", k)
                .header("Accept", "application/json")
                .send()
                .await?;
            let v: Value = resp.json().await.unwrap_or(Value::Null);
            let mut out = Vec::new();
            if let Some(results) = v.get("results").and_then(|r| r.as_array()) {
                for r in results {
                    out.push(SearchHit {
                        title: r
                            .get("title")
                            .and_then(|x| x.as_str())
                            .unwrap_or("")
                            .to_string(),
                        url: r
                            .get("url")
                            .and_then(|x| x.as_str())
                            .unwrap_or("")
                            .to_string(),
                        snippet: r
                            .get("description")
                            .and_then(|x| x.as_str())
                            .unwrap_or("")
                            .to_string(),
                        source: "Brave Search".to_string(),
                    });
                }
            }
            Ok(out)
        }
        _ => {
            // llm-native: ask the configured model with its search grounding if any.
            // We cannot guarantee search support per model; return a clear error so
            // the UI can explain, instead of fabricating results.
            anyhow::bail!(
                "Live search needs a search provider: set Tavily/Brave key in Settings, \
                 or use a search-capable model (e.g. Gemini with grounding). \
                 News from Yahoo/IDX announcements is always available without a search key."
            )
        }
    }
}
