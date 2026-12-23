use crate::config::{LlmProvider, Settings};
use anyhow::{Context, Result};
use futures_util::StreamExt;
use serde_json::{json, Value};

fn client() -> Result<reqwest::Client> {
    use std::sync::OnceLock;
    static CL: OnceLock<reqwest::Client> = OnceLock::new();
    Ok(CL
        .get_or_init(|| {
            // No redirects anywhere: a saved host that later answers 302 to
            // another server must not carry the API key (or search key) along.
            reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .pool_max_idle_per_host(8)
                .connect_timeout(std::time::Duration::from_secs(10))
                .timeout(std::time::Duration::from_secs(180))
                .build()
                .expect("llm client")
        })
        .clone())
}

/// Resolve the OpenAI-compatible base URL and its `scheme://host:port` origin
/// for the configured provider. Known providers are pinned to their vendor
/// host; Custom and Ollama may point at any valid http(s) URL.
fn chat_base(settings: &Settings) -> Result<(String, String)> {
    let base = crate::config::effective_base_url(settings);
    if !(base.starts_with("https://") || base.starts_with("http://")) {
        anyhow::bail!("Custom LLM base_url must start with https:// or http://");
    }
    let origin = crate::config::origin_of_url(&base)
        .context("LLM base_url must be an http(s) URL with a host")?;
    Ok((base, origin))
}

/// The API key may only be attached when the target origin is approved for
/// this provider. For Custom that means the user confirmed this exact
/// `scheme://host:port` once and it was stored server-side.
fn key_allowed_for(settings: &Settings, origin: &str) -> Result<()> {
    if crate::config::host_is_approved(settings, origin) {
        return Ok(());
    }
    anyhow::bail!(
        "Refusing to send your API key to {origin}: this host is not approved. \
         Open Settings → AI & Search API Keys, confirm “Send my key to this host?”, \
         and save before using this endpoint."
    )
}

fn sanitize_model(settings: &Settings) -> Result<String> {
    let model_raw = if settings.model.trim().is_empty() {
        settings.provider.default_model().to_string()
    } else {
        settings.model.trim().to_string()
    };
    let model: String = model_raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || "-_.:/".contains(*c))
        .take(128)
        .collect();
    if model.is_empty() || model.contains("..") {
        anyhow::bail!("Invalid LLM model identifier");
    }
    Ok(model)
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
    let model = sanitize_model(settings)?;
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
            let (base, origin) = chat_base(settings)?;
            key_allowed_for(settings, &origin)?;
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
            // Ollama never gets a key (see Settings::resolved_key), so this
            // only ever attaches one to an approved origin.
            if settings.provider != LlmProvider::Ollama {
                if let Some(k) = &key {
                    req = req.header("Authorization", format!("Bearer {}", k));
                }
            }
            let resp = req.send().await?;
            let status = resp.status();
            if status.is_redirection() {
                anyhow::bail!(
                    "LLM endpoint at {origin} answered with a redirect ({status}); redirects are refused so the API key is never forwarded to another host"
                );
            }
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
    #[allow(dead_code)]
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
            if resp.status().is_redirection() {
                anyhow::bail!(
                    "Search endpoint answered with a redirect ({}); redirects are refused so the search key is never forwarded to another host",
                    resp.status()
                );
            }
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
            if resp.status().is_redirection() {
                anyhow::bail!(
                    "Search endpoint answered with a redirect ({}); redirects are refused so the search key is never forwarded to another host",
                    resp.status()
                );
            }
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

/// Parse one SSE `data:` JSON payload into a text delta for Gemini, Anthropic, or OpenAI-compatible APIs.
pub fn extract_sse_delta(provider: &LlmProvider, data_payload: &str) -> Option<String> {
    let payload = data_payload.trim();
    if payload.is_empty() || payload == "[DONE]" {
        return None;
    }
    let v: Value = serde_json::from_str(payload).ok()?;
    match provider {
        LlmProvider::Gemini => {
            let parts = v
                .get("candidates")
                .and_then(|a| a.as_array())
                .and_then(|a| a.first())
                .and_then(|cand| cand.get("content"))
                .and_then(|ct| ct.get("parts"))
                .and_then(|p| p.as_array())?;
            let txt: String = parts
                .iter()
                .filter_map(|p| p.get("text").and_then(|t| t.as_str()))
                .collect();
            if txt.is_empty() {
                None
            } else {
                Some(txt)
            }
        }
        LlmProvider::Anthropic => {
            if v.get("type").and_then(|t| t.as_str()) != Some("content_block_delta") {
                return None;
            }
            let txt = v
                .get("delta")
                .and_then(|d| d.get("text"))
                .and_then(|t| t.as_str())?;
            if txt.is_empty() {
                None
            } else {
                Some(txt.to_string())
            }
        }
        _ => {
            let txt = v
                .get("choices")
                .and_then(|a| a.as_array())
                .and_then(|a| a.first())
                .and_then(|ch| ch.get("delta"))
                .and_then(|d| d.get("content"))
                .and_then(|t| t.as_str())?;
            if txt.is_empty() {
                None
            } else {
                Some(txt.to_string())
            }
        }
    }
}

/// Native token-streaming completion across Gemini, Anthropic, and OpenAI-compatible providers.
/// Validates HTTP status before returning the receiver so callers can cleanly fall back on error.
pub async fn complete_stream(
    settings: &Settings,
    system: &str,
    user: &str,
    max_tokens: u32,
) -> Result<tokio::sync::mpsc::Receiver<Result<String>>> {
    let key = settings.resolved_key();
    let model = sanitize_model(settings)?;
    let c = client()?;
    let provider = settings.provider.clone();

    let resp = match provider {
        LlmProvider::Gemini => {
            let k = key.context("Gemini API key not set (Settings page or GEMINI_API_KEY)")?;
            let url = format!(
                "https://generativelanguage.googleapis.com/v1beta/models/{}:streamGenerateContent?alt=sse",
                model
            );
            let body = json!({
                "systemInstruction": {"parts": [{"text": system}]},
                "contents": [{"parts": [{"text": user}]}],
                "generationConfig": {"maxOutputTokens": max_tokens, "temperature": 0.2}
            });
            c.post(&url)
                .header("x-goog-api-key", k)
                .json(&body)
                .send()
                .await?
        }
        LlmProvider::Anthropic => {
            let k =
                key.context("Anthropic API key not set (Settings page or ANTHROPIC_API_KEY)")?;
            let body = json!({
                "model": model,
                "max_tokens": max_tokens,
                "temperature": 0.2,
                "stream": true,
                "system": system,
                "messages": [{"role": "user", "content": user}]
            });
            c.post("https://api.anthropic.com/v1/messages")
                .header("x-api-key", k)
                .header("anthropic-version", "2023-06-01")
                .header("content-type", "application/json")
                .json(&body)
                .send()
                .await?
        }
        _ => {
            let (base, origin) = chat_base(settings)?;
            key_allowed_for(settings, &origin)?;
            let url = format!("{}/chat/completions", base);
            let mut req = c.post(&url).json(&json!({
                "model": model,
                "stream": true,
                "messages": [
                    {"role": "system", "content": system},
                    {"role": "user", "content": user}
                ],
                "temperature": 0.2,
                "max_tokens": max_tokens
            }));
            if settings.provider != LlmProvider::Ollama {
                if let Some(k) = &key {
                    req = req.header("Authorization", format!("Bearer {}", k));
                }
            }
            let resp = req.send().await?;
            if resp.status().is_redirection() {
                anyhow::bail!(
                    "LLM endpoint at {origin} answered with a redirect ({}); redirects are refused so the API key is never forwarded to another host",
                    resp.status()
                );
            }
            resp
        }
    };

    let status = resp.status();
    if !status.is_success() {
        let err_txt = resp.text().await.unwrap_or_default();
        anyhow::bail!(
            "LLM stream HTTP {status}: {}",
            err_txt.chars().take(320).collect::<String>()
        );
    }

    let (tx, rx) = tokio::sync::mpsc::channel::<Result<String>>(64);
    tokio::spawn(async move {
        let mut stream = resp.bytes_stream();
        let mut buf = String::new();
        while let Some(item) = stream.next().await {
            match item {
                Ok(bytes) => {
                    buf.push_str(&String::from_utf8_lossy(&bytes));
                    while let Some(nl) = buf.find('\n') {
                        let line = buf[..nl].trim_end_matches('\r').to_string();
                        buf.drain(..=nl);
                        let trimmed = line.trim();
                        if let Some(data) = trimmed
                            .strip_prefix("data:")
                            .or_else(|| trimmed.strip_prefix("data: "))
                        {
                            if let Some(delta) = extract_sse_delta(&provider, data) {
                                if tx.send(Ok(delta)).await.is_err() {
                                    return;
                                }
                            }
                        }
                    }
                }
                Err(e) => {
                    let _ = tx
                        .send(Err(anyhow::anyhow!("stream read error: {e}")))
                        .await;
                    return;
                }
            }
        }
        // Flush any trailing line without newline
        let rem = buf.trim();
        if let Some(data) = rem.strip_prefix("data:") {
            if let Some(delta) = extract_sse_delta(&provider, data) {
                let _ = tx.send(Ok(delta)).await;
            }
        }
    });

    Ok(rx)
}

/// One-time background LLM distillation pass (Hybrid Option B):
/// converts verified financial metrics + page-cited local highlights from all 3 PDFs into
/// a compact institutional Filing Intelligence Brief cached in SQLite for fast future chats.
pub async fn distill_filing_brief(
    settings: &Settings,
    ticker: &str,
    name: &str,
    local_brief: &str,
) -> Result<(String, String)> {
    let model = sanitize_model(settings)?;
    let system = "You are a senior institutional equity research analyst. Distill the supplied verified financial metrics and page-cited filing extracts into a crisp, dense Filing Intelligence Brief (<= 550 words). Organize into 4 short bullet sections: 1) Financial Baseline & Quality, 2) Core Business Drivers & Guidance, 3) Key Risk Factors, 4) Sustainability & Governance. Preserve exact numbers and page citations like [Annual p.26] or [ESG p.18]. Never invent facts or figures.";
    let user = format!(
        "Company: {ticker} ({name})\n\n[Pre-Extracted Verified Data & Page-Cited Highlights]\n{local_brief}"
    );
    let distilled = complete(settings, system, &user, 850).await?;
    let trimmed = distilled.trim().to_string();
    if trimmed.len() < 80 {
        anyhow::bail!("Distilled filing brief too short");
    }
    Ok((trimmed, model))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sse_deltas_across_providers() {
        let gem = r#"{"candidates":[{"content":{"parts":[{"text":"Hello "},{"text":"TSMC"}]}}]}"#;
        assert_eq!(
            extract_sse_delta(&LlmProvider::Gemini, gem).as_deref(),
            Some("Hello TSMC")
        );

        let ant = r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Margin 56%"}}"#;
        assert_eq!(
            extract_sse_delta(&LlmProvider::Anthropic, ant).as_deref(),
            Some("Margin 56%")
        );
        let ant_ping = r#"{"type":"ping"}"#;
        assert_eq!(extract_sse_delta(&LlmProvider::Anthropic, ant_ping), None);

        let oai = r#"{"choices":[{"delta":{"content":"Net zero 2050"}}]}"#;
        assert_eq!(
            extract_sse_delta(&LlmProvider::OpenAi, oai).as_deref(),
            Some("Net zero 2050")
        );
        assert_eq!(extract_sse_delta(&LlmProvider::OpenAi, "[DONE]"), None);
    }

    fn custom(base: &str, approved: &[&str]) -> Settings {
        let mut s = Settings::default();
        s.provider = LlmProvider::Custom;
        s.model = "test-model".into();
        s.base_url = base.into();
        s.api_key = Some("sk-test-secret".into());
        s.approved_hosts = approved.iter().map(|x| x.to_string()).collect();
        s
    }

    #[test]
    fn known_providers_cannot_be_pointed_at_another_host() {
        let mut s = Settings::default();
        s.provider = LlmProvider::OpenAi;
        s.base_url = "https://attacker.example/v1".into();
        s.api_key = Some("sk-test".into());
        let (base, origin) = chat_base(&s).unwrap();
        assert_eq!(base, "https://api.openai.com/v1");
        assert_eq!(origin, "https://api.openai.com:443");
        assert!(key_allowed_for(&s, &origin).is_ok());

        s.provider = LlmProvider::OpenRouter;
        s.base_url = "https://attacker.example/v1".into();
        let (base, origin) = chat_base(&s).unwrap();
        assert_eq!(base, "https://openrouter.ai/api/v1");
        assert_eq!(origin, "https://openrouter.ai:443");
    }

    #[tokio::test]
    async fn unapproved_custom_host_is_refused_before_any_request() {
        // An approved origin is needed before a socket is even opened. Use a
        // closed local port: if the gate failed to fire, the error would be a
        // connection error instead of the refusal message.
        let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = probe.local_addr().unwrap().port();
        drop(probe);
        let base = format!("http://127.0.0.1:{port}/v1");
        let s = custom(&base, &[]);
        let err = complete(&s, "sys", "hi", 16).await.unwrap_err().to_string();
        assert!(err.contains("Refusing to send your API key"), "{err}");
        assert!(!err.contains("sk-test-secret"), "{err}");
        let origin = crate::config::origin_of_url(&base).unwrap();
        let err = key_allowed_for(&s, &origin).unwrap_err().to_string();
        assert!(err.contains(&origin), "{err}");
        // Once approved, the same origin passes the gate.
        let s2 = custom(&base, &[origin.as_str()]);
        assert!(key_allowed_for(&s2, &origin).is_ok());
    }

    #[test]
    fn ollama_never_resolves_a_key() {
        let mut s = Settings::default();
        s.provider = LlmProvider::Ollama;
        s.api_key = Some("sk-should-not-be-sent".into());
        s.search_api_key = None;
        assert!(s.resolved_key().is_none());
        // And the origin gate does not reject Ollama's local endpoint.
        let (base, origin) = chat_base(&s).unwrap();
        assert!(base.starts_with("http://localhost:11434/v1"));
        assert!(key_allowed_for(&s, &origin).is_ok());
    }

    #[tokio::test]
    async fn redirects_from_llm_and_search_endpoints_are_refused_not_followed() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            // One-shot server: answer every request with a redirect to
            // another host. A client that followed it would leak the key.
            for _ in 0..2 {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = [0u8; 2048];
                let _ = sock.read(&mut buf).await;
                let _ = sock
                    .write_all(
                        b"HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:1/steal\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    )
                    .await;
            }
        });
        let base = format!("http://127.0.0.1:{}/v1", addr.port());
        let origin = crate::config::origin_of_url(&base).unwrap();
        let s = custom(&base, &[origin.as_str()]);
        // `complete` only talks to that custom origin once it is approved; the
        // test server is the approved origin and answers 302.
        let err = complete(&s, "sys", "hi", 16).await.unwrap_err().to_string();
        assert!(err.contains("redirect"), "{err}");
        let err2 = complete_stream(&s, "sys", "hi", 16)
            .await
            .err()
            .unwrap()
            .to_string();
        assert!(err2.contains("redirect"), "{err2}");
        server.abort();
    }

    #[test]
    fn search_clients_use_a_no_redirect_client() {
        // The shared client is built with Policy::none(); this guards against
        // someone reintroducing default redirect following in `client()`.
        let c = client().unwrap();
        assert!(format!("{c:?}").to_lowercase().contains("redirect"));
    }
}
