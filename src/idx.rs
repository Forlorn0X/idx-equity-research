use anyhow::{Context, Result};
use serde_json::Value;

/// IDX public website JSON endpoints (idx.co.id/primary/...). These are the
/// undocumented endpoints the IDX website itself uses — no login/token.
/// They sit behind Cloudflare and may 403 from datacenter IPs; callers must
/// treat failures as non-fatal and fall back to Yahoo Finance.
fn idx_client() -> Result<reqwest::Client> {
    use std::sync::OnceLock;
    static CL: OnceLock<reqwest::Client> = OnceLock::new();
    Ok(CL
        .get_or_init(|| {
            reqwest::Client::builder()
                .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0 Safari/537.36")
                .pool_max_idle_per_host(8)
                .connect_timeout(std::time::Duration::from_secs(3))
                .timeout(std::time::Duration::from_secs(4))
                .build()
                .expect("idx client")
        })
        .clone())
}

async fn idx_get(endpoint: &str, params: &[(&str, String)]) -> Result<Value> {
    let url = format!("https://www.idx.co.id/primary/{}", endpoint);
    let c = idx_client()?;
    let resp = crate::http_retry::send(
        c.get(&url)
            .header("Accept", "application/json, text/plain, */*")
            .header("Accept-Language", "en-US,en;q=0.9,id;q=0.8")
            .header(
                "Referer",
                "https://www.idx.co.id/id/data-pasar/ringkasan-perdagangan/",
            )
            .query(params),
    )
    .await
    .with_context(|| format!("GET {url}"))?;
    if !resp.status().is_success() {
        anyhow::bail!("IDX {endpoint} -> HTTP {}", resp.status());
    }
    Ok(resp.json().await?)
}

#[derive(Debug, Clone, Default)]
#[allow(dead_code)]
pub struct IdxSnapshot {
    pub pe: Option<f64>,
    pub pbv: Option<f64>,
    pub roe: Option<f64>,
    pub roa: Option<f64>,
    pub der: Option<f64>,
    pub eps: Option<f64>,
    pub source: String,
}

/// Financial ratios published by IDX (DigitalStatistic). Best-effort cross-check.
pub async fn financial_ratios(ticker: &str, year: i64) -> Result<Option<IdxSnapshot>> {
    let params = vec![
        ("urlName", "LINK_FINANCIAL_DATA_RATIO".to_string()),
        ("periodQuarter", "4".to_string()),
        ("periodYear", year.to_string()),
        ("type", "yearly".to_string()),
        ("isPrint", "false".to_string()),
        ("cumulative", "false".to_string()),
        ("pageSize", "10".to_string()),
        ("pageNumber", "1".to_string()),
        ("search", ticker.to_string()),
        ("orderBy", "".to_string()),
    ];
    let v = idx_get("DigitalStatistic/GetApiDataPaginated", &params).await?;
    let data = v
        .get("data")
        .and_then(|d| d.as_array())
        .and_then(|a| a.first())
        .cloned()
        .unwrap_or(Value::Null);
    if data.is_null() {
        return Ok(None);
    }
    let g = |k: &str| data.get(k).and_then(|x| x.as_f64());
    Ok(Some(IdxSnapshot {
        pe: g("PER"),
        pbv: g("PBV"),
        roe: g("ROE").map(|x| if x.abs() > 1.0 { x / 100.0 } else { x }),
        roa: g("ROA").map(|x| if x.abs() > 1.0 { x / 100.0 } else { x }),
        der: g("DER"),
        eps: g("EPS"),
        source: "IDX DigitalStatistic (idx.co.id)".to_string(),
    }))
}

#[derive(Debug, Clone, Default)]
#[allow(dead_code)]
pub struct IdxIndex {
    pub code: String,
    pub current: Option<f64>,
    pub change_pct: Option<f64>,
}

#[allow(dead_code)]
pub async fn index_list() -> Result<Vec<IdxIndex>> {
    let v = idx_get("home/GetIndexList", &[]).await?;
    let arr = v.as_array().cloned().unwrap_or_default();
    let mut out = Vec::new();
    for item in &arr {
        let parse_f = |k: &str| -> Option<f64> {
            item.get(k).and_then(|x| {
                x.as_f64()
                    .or_else(|| x.as_str().and_then(|s| s.replace(',', ".").parse().ok()))
            })
        };
        out.push(IdxIndex {
            code: item
                .get("IndexCode")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string(),
            current: parse_f("Current"),
            change_pct: parse_f("Percent").map(|x| x / 100.0),
        });
    }
    Ok(out)
}

/// Announcements mentioning a ticker/keyword (official IDX disclosures).
/// Returns (title, date) pairs; attachment PDFs are linked from IDX pages.
pub async fn announcements(keyword: &str, page_size: usize) -> Result<Vec<(String, String)>> {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};
    static CACHE: OnceLock<Mutex<HashMap<String, (Instant, Vec<(String, String)>)>>> =
        OnceLock::new();
    let cache_key = keyword.to_uppercase();
    if let Ok(map) = CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock() {
        if let Some((at, v)) = map.get(&cache_key) {
            // Negative-cache failures briefly so warm page switches stay fast
            // even while IDX bot-protection is rejecting us (403).
            let ttl = if v.is_empty() { 60 } else { 600 };
            if at.elapsed() < Duration::from_secs(ttl) {
                return Ok(v.clone());
            }
        }
    }
    let today = chrono::Utc::now().format("%Y%m%d").to_string();
    let params = vec![
        ("pageSize", page_size.to_string()),
        ("indexFrom", "0".to_string()),
        ("language", "id-id".to_string()),
        ("kodeEmiten", keyword.to_string()),
        ("emitenType", "*".to_string()),
        ("dateFrom", "20200101".to_string()),
        ("dateTo", today),
    ];
    let v = match idx_get("ListedCompany/GetAnnouncement", &params).await {
        Ok(v) => v,
        Err(e) => {
            if let Ok(mut map) = CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock() {
                map.insert(cache_key, (Instant::now(), Vec::new()));
            }
            return Err(e);
        }
    };
    let mut out = Vec::new();
    fn walk(v: &Value, out: &mut Vec<(String, String)>) {
        match v {
            Value::Object(map) => {
                let title = map
                    .get("Judul")
                    .or_else(|| map.get("Title"))
                    .or_else(|| map.get("judul"))
                    .and_then(|x| x.as_str());
                let date = map
                    .get("Tanggal")
                    .or_else(|| map.get("Date"))
                    .or_else(|| map.get("tanggal"))
                    .and_then(|x| x.as_str());
                if let (Some(t), Some(d)) = (title, date) {
                    out.push((t.to_string(), d.to_string()));
                }
                for val in map.values() {
                    walk(val, out);
                }
            }
            Value::Array(arr) => {
                for item in arr {
                    walk(item, out);
                }
            }
            _ => {}
        }
    }
    walk(&v, &mut out);
    out.dedup();
    if let Ok(mut map) = CACHE
        .get_or_init(|| Mutex::new(std::collections::HashMap::new()))
        .lock()
    {
        map.insert(cache_key, (std::time::Instant::now(), out.clone()));
    }
    Ok(out)
}

/// Find PDF attachment URLs in IDX announcements for a ticker (best-effort
/// auto-download discovery; endpoints are undocumented and may 403).
pub async fn find_pdf_links(keyword: &str) -> Result<Vec<String>> {
    let today = chrono::Utc::now().format("%Y%m%d").to_string();
    let params = vec![
        ("pageSize", "20".to_string()),
        ("indexFrom", "0".to_string()),
        ("language", "id-id".to_string()),
        ("kodeEmiten", keyword.to_string()),
        ("emitenType", "*".to_string()),
        ("dateFrom", "20200101".to_string()),
        ("dateTo", today),
    ];
    let v = idx_get("ListedCompany/GetAnnouncement", &params).await?;
    let mut out: Vec<String> = Vec::new();
    fn walk(v: &Value, out: &mut Vec<String>) {
        match v {
            Value::String(s) => {
                let low = s.to_lowercase();
                if low.contains(".pdf") && (low.starts_with("http") || low.starts_with('/')) {
                    let url = if low.starts_with("http") {
                        s.clone()
                    } else {
                        format!("https://www.idx.co.id{}", s)
                    };
                    if !out.contains(&url) {
                        out.push(url);
                    }
                }
            }
            Value::Object(map) => {
                for val in map.values() {
                    walk(val, out);
                }
            }
            Value::Array(arr) => {
                for item in arr {
                    walk(item, out);
                }
            }
            _ => {}
        }
    }
    walk(&v, &mut out);
    Ok(out)
}

pub async fn download_url(url: &str, dest: &std::path::Path) -> Result<()> {
    let c = idx_client()?;
    let resp = crate::http_retry::send(c.get(url)).await?;
    if !resp.status().is_success() {
        anyhow::bail!("download {url} -> HTTP {}", resp.status());
    }
    let bytes = resp.bytes().await?;
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(dest, &bytes)?;
    Ok(())
}

/// Optional adapter for the open-source `idx` CLI by Midori Research
/// (ihsg.midoriresearch.com, MIT). Runs only if the user installed it:
///   idx -o json stocks quote BBCA
/// Returns raw JSON value or an error explaining how to install.
#[allow(dead_code)]
pub async fn midori_quote(ticker: &str) -> Result<Value> {
    let exe = std::env::var("IDX_MIDORI_CLI").unwrap_or_else(|_| "idx".to_string());
    let output = tokio::process::Command::new(&exe)
        .args(["-o", "json", "stocks", "quote", ticker])
        .output()
        .await
        .context(
            "Midori `idx` CLI not found — install from https://ihsg.midoriresearch.com/ (optional)",
        )?;
    if !output.status.success() {
        anyhow::bail!(
            "Midori idx CLI failed: {}",
            &String::from_utf8_lossy(&output.stderr)[..200.min(output.stderr.len())]
        );
    }
    Ok(serde_json::from_slice(&output.stdout)?)
}
