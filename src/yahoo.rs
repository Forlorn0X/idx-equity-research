use crate::models::{Consensus, NewsItem, PriceQuote, Technicals};
use anyhow::{Context, Result};
use serde_json::Value;

fn shared_client() -> &'static reqwest::Client {
    static CL: OnceLock<reqwest::Client> = OnceLock::new();
    CL.get_or_init(|| {
        reqwest::Client::builder()
            .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0 Safari/537.36")
            .pool_max_idle_per_host(24)
            .connect_timeout(std::time::Duration::from_secs(4))
            .timeout(std::time::Duration::from_secs(10))
            .build()
            .expect("reqwest client")
    })
}

fn client() -> Result<reqwest::Client> {
    Ok(shared_client().clone())
}

#[derive(Debug, Clone, Default)]
pub struct CompanyProfile {
    pub name: String,
    pub sector: String,
    pub industry: String,
    pub website: String,
}

fn profile_cache() -> &'static Mutex<HashMap<String, (Instant, CompanyProfile)>> {
    static C: OnceLock<Mutex<HashMap<String, (Instant, CompanyProfile)>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn cached_profile(symbol_or_ticker: &str) -> Option<CompanyProfile> {
    let key = symbol_or_ticker.trim().to_uppercase();
    let map = profile_cache().lock().ok()?;
    map.get(&key)
        .or_else(|| map.get(&format!("{key}.JK")))
        .map(|(_, p)| p.clone())
}

pub fn cached_domain_from_profile(ticker: &str) -> Option<String> {
    let p = cached_profile(ticker)?;
    extract_domain(&p.website)
}

pub fn extract_domain(url: &str) -> Option<String> {
    let u = url.trim();
    if u.is_empty() {
        return None;
    }
    let no_scheme = u
        .strip_prefix("https://")
        .or_else(|| u.strip_prefix("http://"))
        .unwrap_or(u);
    let host = no_scheme.split('/').next().unwrap_or("").trim();
    let host = host.strip_prefix("www.").unwrap_or(host);
    if host.contains('.') && !host.contains(' ') {
        Some(host.to_lowercase())
    } else {
        None
    }
}

async fn get_json(url: &str) -> Result<Value> {
    let c = client()?;
    let resp = crate::http_retry::send(c.get(url).header("Accept", "application/json")).await?;
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        anyhow::bail!(
            "Yahoo GET {url} -> HTTP {status}: {}",
            &body[..body.len().min(200)]
        );
    }
    serde_json::from_str(&body).with_context(|| format!("parse Yahoo JSON {url}"))
}

#[allow(dead_code)]
pub async fn fetch_quote(symbol: &str) -> Result<PriceQuote> {
    fetch_quote_range(symbol, "1y").await
}

/// Build daily OHLC candles aligned index-by-index. A null in any of the four
/// price fields drops that day only, never the whole series: Yahoo returns a
/// null close for the in-progress session, which used to empty `ohlc`
/// completely and made the Candlesticks toggle fall back to the line chart.
fn build_daily_ohlc(
    opens: &[Option<f64>],
    highs: &[Option<f64>],
    lows: &[Option<f64>],
    closes: &[Option<f64>],
    vols: &[Option<f64>],
    stamps: &[i64],
) -> (Vec<[f64; 4]>, Vec<f64>, Vec<String>) {
    let mut o = Vec::new();
    let mut v = Vec::new();
    let mut d = Vec::new();
    for i in 0..opens.len() {
        if let (Some(op), Some(hi), Some(lo), Some(cl)) = (
            opens.get(i).copied().flatten(),
            highs.get(i).copied().flatten(),
            lows.get(i).copied().flatten(),
            closes.get(i).copied().flatten(),
        ) {
            o.push([op, hi, lo, cl]);
            v.push(vols.get(i).copied().flatten().unwrap_or(0.0));
            let ts = stamps.get(i).copied().unwrap_or(0);
            d.push(
                chrono::DateTime::from_timestamp(ts, 0)
                    .map(|dt| dt.format("%Y-%m-%d").to_string())
                    .unwrap_or_default(),
            );
        }
    }
    (o, v, d)
}

pub async fn fetch_quote_range(symbol: &str, range: &str) -> Result<PriceQuote> {
    let url = format!(
        "https://query1.finance.yahoo.com/v8/finance/chart/{}?range={}&interval=1d",
        symbol, range
    );
    let v = get_json(&url).await?;
    let result = v
        .get("chart")
        .and_then(|c| c.get("result"))
        .and_then(|r| r.as_array())
        .and_then(|a| a.first())
        .context("Yahoo chart: no result")?;
    let meta = result.get("meta").cloned().unwrap_or(Value::Null);
    let price = meta.get("regularMarketPrice").and_then(|x| x.as_f64());
    let prev = meta.get("chartPreviousClose").and_then(|x| x.as_f64());
    let change_pct = match (price, prev) {
        (Some(p), Some(pr)) if pr != 0.0 => Some(p / pr - 1.0),
        _ => {
            let pct = meta
                .get("regularMarketChangePercent")
                .and_then(|x| x.as_f64());
            pct.map(|x| x / 100.0)
        }
    };
    let (ohlc, volumes, dates): (Vec<[f64; 4]>, Vec<f64>, Vec<String>) = {
        let quote0 = result
            .get("indicators")
            .and_then(|i| i.get("quote"))
            .and_then(|q| q.as_array())
            .and_then(|a| a.first())
            .cloned()
            .unwrap_or(Value::Null);
        let arr = |k: &str| -> Vec<Option<f64>> {
            quote0
                .get(k)
                .and_then(|x| x.as_array())
                .map(|a| a.iter().map(|v| v.as_f64()).collect())
                .unwrap_or_default()
        };
        let opens = arr("open");
        let highs = arr("high");
        let lows = arr("low");
        let raw_closes = arr("close");
        let vols = arr("volume");
        let stamps: Vec<i64> = result
            .get("timestamp")
            .and_then(|x| x.as_array())
            .map(|a| a.iter().filter_map(|v| v.as_i64()).collect())
            .unwrap_or_default();
        build_daily_ohlc(&opens, &highs, &lows, &raw_closes, &vols, &stamps)
    };
    // `ohlc` is aligned with `closes` (documented in models.rs), so derive the
    // close series from the candles rather than filtering raw closes separately.
    let closes: Vec<f64> = ohlc.iter().map(|c| c[3]).collect();
    // Day change from the last two daily closes (chartPreviousClose on a 1Y
    // range is the year-ago close, not yesterday's).
    let prev_close_day = if closes.len() >= 2 {
        Some(closes[closes.len() - 2])
    } else {
        prev
    };
    let day_change_pct = match (closes.last(), prev_close_day) {
        (Some(last), Some(pr)) if pr != 0.0 => Some(last / pr - 1.0),
        _ => None,
    };
    let change_pct = day_change_pct.or(change_pct);
    Ok(PriceQuote {
        symbol: symbol.to_string(),
        name: meta
            .get("longName")
            .or_else(|| meta.get("shortName"))
            .and_then(|x| x.as_str())
            .unwrap_or(symbol)
            .to_string(),
        price,
        change_pct,
        previous_close: prev_close_day,
        market_cap: None,
        volume: meta.get("regularMarketVolume").and_then(|x| x.as_f64()),
        currency: meta
            .get("currency")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string(),
        fetched_at: chrono::Utc::now().format("%Y-%m-%d %H:%M UTC").to_string(),
        closes,
        ohlc,
        volumes,
        dates,
    })
}

// ---- TTL caches (warm navigation is the "100x faster" path) ----
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

fn quote_cache() -> &'static Mutex<HashMap<String, (Instant, PriceQuote)>> {
    static C: OnceLock<Mutex<HashMap<String, (Instant, PriceQuote)>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}
fn consensus_cache() -> &'static Mutex<HashMap<String, (Instant, Option<Consensus>)>> {
    static C: OnceLock<Mutex<HashMap<String, (Instant, Option<Consensus>)>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}
fn news_cache() -> &'static Mutex<HashMap<String, (Instant, Vec<NewsItem>)>> {
    static C: OnceLock<Mutex<HashMap<String, (Instant, Vec<NewsItem>)>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}
fn rec_peers_cache() -> &'static Mutex<HashMap<String, (Instant, Vec<String>)>> {
    static C: OnceLock<Mutex<HashMap<String, (Instant, Vec<String>)>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}
fn search_cache() -> &'static Mutex<HashMap<String, (Instant, Vec<crate::tickers::SearchHit>)>> {
    static C: OnceLock<Mutex<HashMap<String, (Instant, Vec<crate::tickers::SearchHit>)>>> =
        OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}

/// How long a background refresh holds its slot before another request may
/// retry it. A failed or panicked task leaves the timestamp behind, so a dead
/// symbol is retried at most once per cooldown instead of on every page view.
const REFRESH_COOLDOWN: Duration = Duration::from_secs(60);

fn refresh_inflight() -> &'static Mutex<HashMap<String, Instant>> {
    static R: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(HashMap::new()))
}

#[derive(Debug)]
enum QuoteLookup {
    Fresh(PriceQuote),
    Stale(PriceQuote),
    Miss,
}

fn lookup_quote(key: &str, ttl: Duration) -> QuoteLookup {
    let Ok(map) = quote_cache().lock() else {
        return QuoteLookup::Miss;
    };
    match map.get(key) {
        Some((at, q)) if at.elapsed() < ttl => QuoteLookup::Fresh(q.clone()),
        Some((_, q)) => QuoteLookup::Stale(q.clone()),
        None => QuoteLookup::Miss,
    }
}

/// Claim the refresh slot for `key`; true means this caller spawns the one
/// background refresh. Never holds the lock across an await.
fn claim_refresh(key: &str) -> bool {
    let Ok(mut map) = refresh_inflight().lock() else {
        return false;
    };
    match map.get(key) {
        Some(at) if at.elapsed() < REFRESH_COOLDOWN => false,
        _ => {
            map.insert(key.to_string(), Instant::now());
            true
        }
    }
}

fn release_refresh(key: &str) {
    if let Ok(mut map) = refresh_inflight().lock() {
        map.remove(key);
    }
}

async fn cached_quote(symbol: &str, range: &str, ttl: Duration) -> Result<PriceQuote> {
    let key = format!("{symbol}#{range}");
    match lookup_quote(&key, ttl) {
        QuoteLookup::Fresh(q) => return Ok(q),
        QuoteLookup::Stale(q) => {
            // Stale-while-revalidate: answer instantly, refresh in the background.
            // One refresh per key at a time, so parallel tabs cannot storm Yahoo.
            if claim_refresh(&key) {
                let (sym, rng, task_key) = (symbol.to_string(), range.to_string(), key.clone());
                match tokio::runtime::Handle::try_current() {
                    Ok(handle) => {
                        handle.spawn(async move {
                            if let Ok(fresh) = fetch_quote_range(&sym, &rng).await {
                                if let Ok(mut map) = quote_cache().lock() {
                                    map.insert(task_key.clone(), (Instant::now(), fresh));
                                }
                                release_refresh(&task_key);
                            }
                        });
                    }
                    Err(_) => release_refresh(&key),
                }
            }
            return Ok(q);
        }
        QuoteLookup::Miss => {}
    }
    let q = fetch_quote_range(symbol, range).await?;
    if let Ok(mut map) = quote_cache().lock() {
        map.insert(key, (Instant::now(), q.clone()));
    }
    Ok(q)
}

pub async fn fetch_quote_cached(symbol: &str) -> Result<PriceQuote> {
    cached_quote(symbol, "1y", Duration::from_secs(240)).await
}

/// Run a quote fetch with a UI budget. If a cold fetch exceeds the budget the
/// task keeps running in the background (warming the cache) and the page
/// renders without it, instead of waiting on Yahoo retries for 30s or more.
pub async fn within_budget<F>(budget: Duration, fetch: F) -> Result<PriceQuote>
where
    F: std::future::Future<Output = Result<PriceQuote>> + Send + 'static,
{
    match tokio::time::timeout(budget, tokio::spawn(fetch)).await {
        Ok(Ok(r)) => r,
        Ok(Err(e)) => Err(anyhow::anyhow!("quote task failed: {e}")),
        Err(_) => anyhow::bail!("quote budget elapsed"),
    }
}

/// Lightweight quote (5d chart): price + day change + volume, no 1Y history.
/// Used for peers/watchlist/comps where sparklines are not rendered.
pub async fn fetch_quote_light_cached(symbol: &str) -> Result<PriceQuote> {
    cached_quote(symbol, "5d", Duration::from_secs(180)).await
}

/// Instant 0ms in-memory peek of any cached quote (1y or 5d) with zero network I/O.
pub fn peek_quote_cached(symbol: &str) -> Option<PriceQuote> {
    let map = quote_cache().lock().ok()?;
    map.get(&format!("{symbol}#1y"))
        .or_else(|| map.get(&format!("{symbol}#5d")))
        .map(|(_, q)| q.clone())
}

/// Instant 0ms in-memory peek of any cached consensus with zero network I/O.
pub fn peek_consensus_cached(symbol: &str) -> Option<Consensus> {
    let map = consensus_cache().lock().ok()?;
    map.get(symbol).and_then(|(_, opt)| opt.clone())
}

pub async fn fetch_consensus_cached(symbol: &str) -> Result<Consensus> {
    if let Ok(map) = consensus_cache().lock() {
        if let Some((at, opt)) = map.get(symbol) {
            let ttl = if opt.is_some() { 900 } else { 60 };
            if at.elapsed() < Duration::from_secs(ttl) {
                return match opt {
                    Some(c) => Ok(c.clone()),
                    None => anyhow::bail!("cached consensus miss for {symbol}"),
                };
            }
        }
    }
    match fetch_consensus(symbol).await {
        Ok(c) => {
            if let Ok(mut map) = consensus_cache().lock() {
                map.insert(symbol.to_string(), (Instant::now(), Some(c.clone())));
            }
            Ok(c)
        }
        Err(e) => {
            if let Ok(mut map) = consensus_cache().lock() {
                map.insert(symbol.to_string(), (Instant::now(), None));
            }
            Err(e)
        }
    }
}

pub async fn fetch_news_cached(symbol: &str) -> Result<Vec<NewsItem>> {
    if let Ok(map) = news_cache().lock() {
        if let Some((at, n)) = map.get(symbol) {
            let ttl = if n.is_empty() { 90 } else { 900 };
            if at.elapsed() < Duration::from_secs(ttl) {
                return Ok(n.clone());
            }
        }
    }
    match tokio::time::timeout(Duration::from_secs(4), fetch_news(symbol)).await {
        Ok(Ok(n)) => {
            if let Ok(mut map) = news_cache().lock() {
                map.insert(symbol.to_string(), (Instant::now(), n.clone()));
            }
            Ok(n)
        }
        _ => {
            if let Ok(mut map) = news_cache().lock() {
                map.insert(symbol.to_string(), (Instant::now(), Vec::new()));
            }
            Ok(Vec::new())
        }
    }
}

/// Live industry peer recommendations from Yahoo Finance (fast, cached 30m).
pub async fn fetch_recommended_peers_cached(symbol: &str) -> Vec<String> {
    let key = symbol.to_uppercase();
    if let Ok(map) = rec_peers_cache().lock() {
        if let Some((at, v)) = map.get(&key) {
            if at.elapsed() < Duration::from_secs(1800) {
                return v.clone();
            }
        }
    }
    let url = format!(
        "https://query2.finance.yahoo.com/v6/finance/recommendationsbysymbol/{}",
        symbol
    );
    let peers: Vec<String> =
        match tokio::time::timeout(Duration::from_secs(3), get_json(&url)).await {
            Ok(Ok(v)) => v
                .get("finance")
                .and_then(|f| f.get("result"))
                .and_then(|r| r.as_array())
                .and_then(|a| a.first())
                .and_then(|x| x.get("recommendedSymbols"))
                .and_then(|s| s.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|it| it.get("symbol").and_then(|s| s.as_str()))
                        .map(|s| s.trim_end_matches(".JK").to_uppercase())
                        .filter(|s| !s.contains('^') && !s.contains('='))
                        .take(5)
                        .collect()
                })
                .unwrap_or_default(),
            _ => Vec::new(),
        };
    if let Ok(mut map) = rec_peers_cache().lock() {
        map.insert(key, (Instant::now(), peers.clone()));
    }
    peers
}

/// Live Yahoo Finance symbol search (covers ALL US NYSE/NASDAQ + IDX .JK equities).
pub async fn search_yahoo_cached(query: &str) -> Vec<crate::tickers::SearchHit> {
    let q_norm = query.trim().to_lowercase();
    if q_norm.len() < 2 {
        return Vec::new();
    }
    if let Ok(map) = search_cache().lock() {
        if let Some((at, v)) = map.get(&q_norm) {
            if at.elapsed() < Duration::from_secs(600) {
                return v.clone();
            }
        }
    }
    let enc =
        percent_encoding::utf8_percent_encode(query.trim(), percent_encoding::NON_ALPHANUMERIC);
    let url = format!(
        "https://query1.finance.yahoo.com/v1/finance/search?q={enc}&quotesCount=10&newsCount=0&listsCount=0"
    );
    let hits: Vec<crate::tickers::SearchHit> =
        match tokio::time::timeout(Duration::from_secs(3), get_json(&url)).await {
            Ok(Ok(v)) => v
                .get("quotes")
                .and_then(|x| x.as_array())
                .map(|arr| {
                    let mut out = Vec::new();
                    for it in arr {
                        let qtype = it.get("quoteType").and_then(|x| x.as_str()).unwrap_or("");
                        if qtype != "EQUITY" && qtype != "ETF" {
                            continue;
                        }
                        let sym = it.get("symbol").and_then(|x| x.as_str()).unwrap_or("");
                        if sym.is_empty() {
                            continue;
                        }
                        let exch = it
                            .get("exchDisp")
                            .or_else(|| it.get("exchange"))
                            .and_then(|x| x.as_str())
                            .unwrap_or("");
                        let is_idx = sym.ends_with(".JK")
                            || exch.eq_ignore_ascii_case("Jakarta")
                            || exch.eq_ignore_ascii_case("JKT");
                        let is_us = matches!(
                            exch.to_uppercase().as_str(),
                            "NYSE"
                                | "NASDAQ"
                                | "NMS"
                                | "NYQ"
                                | "ASE"
                                | "AMEX"
                                | "NGM"
                                | "NCM"
                                | "PCX"
                                | "BTS"
                                | "NYSEARCA"
                                | "NYSEAMERICAN"
                        ) || (!sym.contains('.') && !is_idx);
                        if !is_idx && !is_us {
                            continue;
                        }
                        let ticker = sym.trim_end_matches(".JK").to_uppercase();
                        let name = it
                            .get("longname")
                            .or_else(|| it.get("shortname"))
                            .and_then(|x| x.as_str())
                            .unwrap_or(&ticker)
                            .to_string();
                        let sector = it
                            .get("industryDisp")
                            .or_else(|| it.get("sectorDisp"))
                            .or_else(|| it.get("sector"))
                            .and_then(|x| x.as_str())
                            .unwrap_or(if is_idx { "IDX" } else { "US Equity" })
                            .to_string();
                        out.push(crate::tickers::SearchHit {
                            ticker: ticker.clone(),
                            name,
                            market: if is_idx {
                                "IDX".to_string()
                            } else {
                                "US".to_string()
                            },
                            exchange: if is_idx {
                                "IDX".to_string()
                            } else {
                                exch.to_string()
                            },
                            sector,
                            is_private: false,
                            logo: format!("/api/logo/{ticker}"),
                        });
                    }
                    out
                })
                .unwrap_or_default(),
            _ => Vec::new(),
        };
    if let Ok(mut map) = search_cache().lock() {
        map.insert(q_norm, (Instant::now(), hits.clone()));
    }
    hits
}

fn raw(v: &Value) -> Option<f64> {
    v.get("raw").and_then(|x| x.as_f64()).or_else(|| v.as_f64())
}

fn crumb_http_client() -> &'static reqwest::Client {
    static CL: OnceLock<reqwest::Client> = OnceLock::new();
    CL.get_or_init(|| {
        reqwest::Client::builder()
            .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0 Safari/537.36")
            .cookie_store(true)
            .pool_max_idle_per_host(24)
            .connect_timeout(std::time::Duration::from_secs(4))
            .timeout(std::time::Duration::from_secs(10))
            .build()
            .expect("yahoo crumb client")
    })
}

fn crumb_store() -> &'static tokio::sync::RwLock<Option<(Instant, String)>> {
    static CS: OnceLock<tokio::sync::RwLock<Option<(Instant, String)>>> = OnceLock::new();
    CS.get_or_init(|| tokio::sync::RwLock::new(None))
}

async fn yahoo_crumb_client() -> Option<(reqwest::Client, String)> {
    let c = crumb_http_client().clone();
    {
        let rd = crumb_store().read().await;
        if let Some((at, ref cr)) = *rd {
            if at.elapsed() < Duration::from_secs(1500) {
                return Some((c, cr.clone()));
            }
        }
    }
    // Fetch the crumb without holding the write lock: keeping it across up to
    // 8s of network made every quote request serialize behind a refresh.
    let _ =
        tokio::time::timeout(Duration::from_secs(4), c.get("https://fc.yahoo.com").send()).await;
    let resp = match tokio::time::timeout(
        Duration::from_secs(4),
        c.get("https://query2.finance.yahoo.com/v1/test/getcrumb")
            .send(),
    )
    .await
    {
        Ok(Ok(r)) => r,
        Ok(Err(e)) => {
            eprintln!("Yahoo crumb request: {e}");
            return None;
        }
        Err(_) => {
            eprintln!("Yahoo crumb request timed out");
            return None;
        }
    };
    let text = match resp.text().await {
        Ok(t) => t,
        Err(e) => {
            eprintln!("Yahoo crumb body: {e}");
            return None;
        }
    };
    let crumb = text.trim().to_string();
    if crumb.len() >= 5 && crumb.len() <= 64 && !crumb.contains('<') {
        let mut wr = crumb_store().write().await;
        *wr = Some((Instant::now(), crumb.clone()));
        Some((c, crumb))
    } else {
        None
    }
}

async fn yahoo_authed_json(url: &str) -> Result<Value> {
    match yahoo_crumb_client().await {
        Some((c, crumb)) => {
            let full = format!("{}&crumb={}", url, crumb);
            match crate::http_retry::send(c.get(&full).header("Accept", "application/json")).await {
                Ok(resp) if resp.status().is_success() => {
                    Ok(resp.json().await.unwrap_or(Value::Null))
                }
                _ => get_json(url).await,
            }
        }
        None => get_json(url).await,
    }
}

fn rawf(v: &Value, keys: &[&str]) -> Option<f64> {
    for k in keys {
        if let Some(x) = v.get(*k).and_then(raw) {
            return Some(x);
        }
    }
    None
}

/// Annual financial statements from Yahoo quoteSummary (income / balance /
/// cash-flow histories). This is the no-403 path for IDX auto-download:
/// idx.co.id disclosure endpoints are Cloudflare-blocked from many IPs,
/// while Yahoo serves .JK statements with the same crumb auth as multiples.
pub async fn fetch_financials(
    symbol: &str,
    ticker: &str,
    market: crate::models::Market,
    is_bank: bool,
    company_name: &str,
) -> Result<Vec<crate::models::FinancialStatement>> {
    use crate::models::FinancialStatement;
    use std::collections::BTreeMap;
    let url = format!(
        "https://query2.finance.yahoo.com/v10/finance/quoteSummary/{}?modules=incomeStatementHistory,balanceSheetHistory,cashFlowStatementHistory,financialData",
        symbol
    );
    let v = yahoo_authed_json(&url).await?;
    let root = v
        .get("quoteSummary")
        .and_then(|q| q.get("result"))
        .and_then(|r| r.as_array())
        .and_then(|a| a.first())
        .cloned()
        .unwrap_or(Value::Null);
    // Capture company profile (name, sector, industry, website) for logos & industry peer discovery
    {
        let prof_obj = root.get("assetProfile");
        let price_obj = root.get("price");
        let pname = price_obj
            .and_then(|p| p.get("longName").or_else(|| p.get("shortName")))
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        let sector = prof_obj
            .and_then(|p| p.get("sector"))
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        let industry = prof_obj
            .and_then(|p| p.get("industry"))
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        let website = prof_obj
            .and_then(|p| p.get("website"))
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        if !pname.is_empty() || !sector.is_empty() || !website.is_empty() {
            let cp = CompanyProfile {
                name: pname,
                sector,
                industry,
                website,
            };
            if let Ok(mut map) = profile_cache().lock() {
                let sym_u = symbol.to_uppercase();
                let bare = sym_u.trim_end_matches(".JK").to_string();
                map.insert(sym_u, (Instant::now(), cp.clone()));
                map.insert(bare, (Instant::now(), cp));
            }
        }
    }
    let hist = |module: &str, inner: &str| -> Vec<Value> {
        root.get(module)
            .and_then(|m| m.get(inner))
            .and_then(|x| x.as_array())
            .cloned()
            .unwrap_or_default()
    };
    let reported_currency = root
        .get("financialData")
        .and_then(|fd| fd.get("financialCurrency"))
        .and_then(|x| x.as_str())
        .map(|s| s.trim().to_uppercase())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| market.currency().to_string());
    let mut by_end: BTreeMap<i64, FinancialStatement> = BTreeMap::new();
    macro_rules! entry {
        ($k:expr) => {{
            let end_raw_val: i64 = $k;
            by_end.entry(end_raw_val).or_insert_with(|| {
                let (period_end, fy) = chrono::DateTime::from_timestamp(end_raw_val, 0)
                    .map(|dt| {
                        (
                            dt.format("%Y-%m-%d").to_string(),
                            dt.format("%Y").to_string().parse::<i64>().unwrap_or(0),
                        )
                    })
                    .unwrap_or_default();
                FinancialStatement {
                    ticker: ticker.to_uppercase(),
                    company_name: company_name.to_string(),
                    market,
                    period_end,
                    fiscal_year: fy,
                    currency: reported_currency.clone(),
                    is_bank,
                    source: format!("Yahoo Finance quoteSummary ({})", symbol),
                    ..Default::default()
                }
            })
        }};
    }
    for item in hist("incomeStatementHistory", "incomeStatementHistory") {
        let end_raw = item
            .get("endDate")
            .and_then(|e| e.get("raw"))
            .and_then(|x| x.as_i64())
            .unwrap_or(0);
        if end_raw == 0 {
            continue;
        }
        let st = entry!(end_raw);
        st.revenue = rawf(&item, &["totalRevenue", "revenue"]);
        st.cogs = rawf(&item, &["costOfRevenue"]);
        st.gross_profit = rawf(&item, &["grossProfit"]);
        st.operating_income = rawf(&item, &["operatingIncome", "ebit"]);
        st.interest_expense = rawf(&item, &["interestExpense"]);
        st.interest_income = rawf(&item, &["interestIncome", "totalInterestIncome"]);
        st.pretax_income = rawf(&item, &["incomeBeforeTax"]);
        st.tax_expense = rawf(&item, &["incomeTaxExpense"]);
        st.net_income = rawf(&item, &["netIncome", "netIncomeFromContinuingOperation"]);
        st.other_income = rawf(
            &item,
            &["otherOperatingIncomeExpense", "otherIncomeExpenseNet"],
        );
    }
    for item in hist("balanceSheetHistory", "balanceSheetStatements") {
        let end_raw = item
            .get("endDate")
            .and_then(|e| e.get("raw"))
            .and_then(|x| x.as_i64())
            .unwrap_or(0);
        if end_raw == 0 {
            continue;
        }
        let st = entry!(end_raw);
        st.total_assets = rawf(&item, &["totalAssets"]);
        st.total_liabilities = rawf(&item, &["totalLiab"]);
        st.total_equity = rawf(
            &item,
            &["totalStockholderEquity", "totalEquityGrossMinorityInterest"],
        );
        st.cash = rawf(&item, &["cash", "cashAndCashEquivalents"]);
        st.receivables = rawf(&item, &["netReceivables"]);
        st.inventory = rawf(&item, &["inventory"]);
        st.payables = rawf(&item, &["accountsPayable"]);
        st.current_assets = rawf(&item, &["totalCurrentAssets"]);
        st.current_liabilities = rawf(&item, &["totalCurrentLiabilities"]);
        st.total_debt = rawf(
            &item,
            &["longTermDebtPlusShortTermDebt", "totalDebt", "longTermDebt"],
        )
        .map(|lt| {
            lt + rawf(&item, &["shortLongTermDebt", "shortTermDebt"])
                .unwrap_or(0.0)
                .max(0.0)
                * if rawf(&item, &["longTermDebtPlusShortTermDebt"]).is_some() {
                    0.0
                } else {
                    1.0
                }
        });
        st.loans = rawf(&item, &["loans", "netLoans"]);
        st.net_ppe = rawf(
            &item,
            &["propertyPlantEquipment", "netPropertyPlantEquipment"],
        );
        st.deposits = rawf(&item, &["deposits"]);
    }
    for item in hist("cashFlowStatementHistory", "cashFlowStatements") {
        let end_raw = item
            .get("endDate")
            .and_then(|e| e.get("raw"))
            .and_then(|x| x.as_i64())
            .unwrap_or(0);
        if end_raw == 0 {
            continue;
        }
        let st = entry!(end_raw);
        st.cfo = rawf(
            &item,
            &[
                "totalCashFromOperatingActivities",
                "netIncomeFromContinuingOps",
            ],
        );
        // cashflow field for CFO is totalCashFromOperatingActivities; guard above fallback wrong field:
        if st.cfo.is_none() {
            st.cfo = rawf(&item, &["cashFlowFromContinuingOperatingActivities"]);
        }
        st.capex = rawf(&item, &["capitalExpenditures"]);
        st.depreciation = rawf(&item, &["depreciation"]);
        st.dividends_paid = rawf(&item, &["dividendsPaid"]);
    }
    let mut out: Vec<FinancialStatement> = by_end.into_values().collect();
    out.sort_by(|a, b| a.period_end.cmp(&b.period_end));
    // ebitda fallback: operating income + depreciation
    for s in out.iter_mut() {
        if s.ebitda.is_none() {
            s.ebitda = match (s.operating_income, s.depreciation) {
                (Some(o), Some(d)) => Some(o + d.abs()),
                (Some(o), None) => Some(o),
                _ => None,
            };
        }
        if s.gross_profit.is_none() {
            if let (Some(r), Some(c)) = (s.revenue, s.cogs) {
                s.gross_profit = Some(r - c.abs());
            }
        }
    }
    Ok(out)
}

pub async fn fetch_consensus(symbol: &str) -> Result<Consensus> {
    let modules =
        "price,defaultKeyStatistics,financialData,summaryDetail,earningsTrend,assetProfile";
    let v: Value = match yahoo_crumb_client().await {
        Some((c, crumb)) => {
            let url = format!(
                "https://query2.finance.yahoo.com/v10/finance/quoteSummary/{}?modules={}&crumb={}",
                symbol, modules, crumb
            );
            match crate::http_retry::send(c.get(&url).header("Accept", "application/json")).await {
                Ok(resp) if resp.status().is_success() => resp.json().await.unwrap_or(Value::Null),
                _ => {
                    let fallback = format!(
                        "https://query2.finance.yahoo.com/v10/finance/quoteSummary/{}?modules={}",
                        symbol, modules
                    );
                    get_json(&fallback).await?
                }
            }
        }
        None => {
            let fallback = format!(
                "https://query2.finance.yahoo.com/v10/finance/quoteSummary/{}?modules={}",
                symbol, modules
            );
            get_json(&fallback).await?
        }
    };
    let root = v
        .get("quoteSummary")
        .and_then(|q| q.get("result"))
        .and_then(|r| r.as_array())
        .and_then(|a| a.first())
        .cloned()
        .unwrap_or(Value::Null);
    // Capture company profile (name, sector, industry, website) for logos & industry peer discovery
    {
        let prof_obj = root.get("assetProfile");
        let price_obj = root.get("price");
        let pname = price_obj
            .and_then(|p| p.get("longName").or_else(|| p.get("shortName")))
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        let sector = prof_obj
            .and_then(|p| p.get("sector"))
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        let industry = prof_obj
            .and_then(|p| p.get("industry"))
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        let website = prof_obj
            .and_then(|p| p.get("website"))
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        if !pname.is_empty() || !sector.is_empty() || !website.is_empty() {
            let cp = CompanyProfile {
                name: pname,
                sector,
                industry,
                website,
            };
            if let Ok(mut map) = profile_cache().lock() {
                let sym_u = symbol.to_uppercase();
                let bare = sym_u.trim_end_matches(".JK").to_string();
                map.insert(sym_u, (Instant::now(), cp.clone()));
                map.insert(bare, (Instant::now(), cp));
            }
        }
    }
    let get = |path: &str| -> Option<f64> {
        let mut cur = &root;
        for part in path.split('.') {
            cur = cur.get(part)?;
        }
        raw(cur)
    };
    let mut c = Consensus {
        source: "Yahoo Finance quoteSummary".to_string(),
        ..Default::default()
    };
    c.trailing_pe = get("summaryDetail.trailingPE");
    c.forward_pe = get("summaryDetail.forwardPE");
    c.pbv = get("defaultKeyStatistics.priceToBook");
    c.dividend_yield = get("summaryDetail.dividendYield")
        .or_else(|| get("summaryDetail.trailingAnnualDividendYield"));
    c.beta = get("summaryDetail.beta").or_else(|| get("defaultKeyStatistics.beta"));
    c.shares_outstanding = get("defaultKeyStatistics.sharesOutstanding");
    c.target_mean = get("financialData.targetMeanPrice");
    c.target_median = get("financialData.targetMedianPrice");
    c.num_analysts = get("financialData.numberOfAnalystOpinions");
    c.ev_ebitda = get("defaultKeyStatistics.enterpriseToEbitda");
    c.roe = get("financialData.returnOnEquity");
    c.profit_margin = get("financialData.profitMargins");
    c.revenue_growth = get("financialData.revenueGrowth");
    // earnings trend: trend[0] = current quarter, [1] = next year-ish
    if let Some(trend) = root
        .get("earningsTrend")
        .and_then(|e| e.get("trend"))
        .and_then(|t| t.as_array())
    {
        for (i, entry) in trend.iter().enumerate() {
            let est = entry
                .get("earningsEstimate")
                .and_then(|e| e.get("avg"))
                .and_then(raw);
            let period = entry.get("period").and_then(|p| p.as_str()).unwrap_or("");
            if i == 0 {
                c.eps_est_next_quarter = est;
            }
            if (period.contains("+1y")
                || entry.get("endDate").is_some() && i == trend.len().saturating_sub(1))
                && c.eps_est_next_year.is_none()
            {
                c.eps_est_next_year = est;
            }
        }
        if c.eps_est_next_year.is_none() {
            if let Some(last) = trend.last() {
                c.eps_est_next_year = last
                    .get("earningsEstimate")
                    .and_then(|e| e.get("avg"))
                    .and_then(raw);
            }
        }
    }
    // revenue estimate next year from earningsTrend revenueEstimate if present
    if let Some(trend) = root
        .get("earningsTrend")
        .and_then(|e| e.get("trend"))
        .and_then(|t| t.as_array())
    {
        for entry in trend.iter() {
            let period = entry.get("period").and_then(|p| p.as_str()).unwrap_or("");
            if period.contains("+1y") {
                c.revenue_est_next_year = entry
                    .get("revenueEstimate")
                    .and_then(|e| e.get("avg"))
                    .and_then(raw);
            }
        }
    }
    Ok(c)
}

pub fn classify_tags(text: &str) -> Vec<String> {
    let lower = text.to_lowercase();
    let mut tags = Vec::new();
    let push_if = |tags: &mut Vec<String>, kw: &[&str], label: &str| {
        if kw.iter().any(|k| lower.contains(k)) && !tags.iter().any(|t| t == label) {
            tags.push(label.to_string());
        }
    };
    push_if(
        &mut tags,
        &["earnings", "laba", "profit", "kinerja keuangan", "hasil"],
        "Earnings",
    );
    push_if(&mut tags, &["dividend", "dividen"], "Dividend");
    push_if(
        &mut tags,
        &["rups", "rups", "agm", "pemegang saham"],
        "Meeting",
    );
    push_if(
        &mut tags,
        &["regul", "ojk", "bi rate", "suku bunga"],
        "Regulation",
    );
    push_if(
        &mut tags,
        &["analyst", "target price", "upgrade", "downgrade", "rating"],
        "Analyst",
    );
    push_if(
        &mut tags,
        &[
            "acquisition",
            "akuisisi",
            "merger",
            "rights issue",
            "stock split",
            "pemecahan saham",
        ],
        "Corporate action",
    );
    push_if(
        &mut tags,
        &[
            "esg",
            "sustainability",
            "keberlanjutan",
            "emissions",
            "emisi",
            "climate",
            "iklim",
        ],
        "ESG",
    );
    tags
}

pub async fn fetch_news(symbol: &str) -> Result<Vec<NewsItem>> {
    let url = format!(
        "https://feeds.finance.yahoo.com/rss/2.0/headline?s={}&region=US&lang=en-US",
        symbol
    );
    let c = client()?;
    let resp = crate::http_retry::send(c.get(&url)).await?;
    if !resp.status().is_success() {
        anyhow::bail!("Yahoo news RSS HTTP {}", resp.status());
    }
    let body = resp.text().await?;
    let items = parse_rss(&body, "Yahoo Finance News");
    Ok(items)
}

#[allow(dead_code)]
pub async fn fetch_google_news(query: &str) -> Result<Vec<NewsItem>> {
    fetch_google_news_lang(query, true).await
}

pub async fn fetch_google_news_lang(query: &str, id_locale: bool) -> Result<Vec<NewsItem>> {
    let q = percent_encoding::utf8_percent_encode(query, percent_encoding::NON_ALPHANUMERIC);
    let url = if id_locale {
        format!("https://news.google.com/rss/search?q={q}+when:7d&hl=id&gl=ID&ceid=ID:id")
    } else {
        format!("https://news.google.com/rss/search?q={q}+when:7d&hl=en-US&gl=US&ceid=US:en")
    };
    let c = client()?;
    let resp = crate::http_retry::send(c.get(&url).header("Accept", "application/rss+xml")).await?;
    if !resp.status().is_success() {
        anyhow::bail!("Google News RSS HTTP {}", resp.status());
    }
    let body = resp.text().await?;
    Ok(parse_rss(&body, "Google News"))
}

pub async fn fetch_google_news_cached(query: &str) -> Result<Vec<NewsItem>> {
    fetch_google_news_lang_cached(query, true).await
}

pub async fn fetch_google_news_lang_cached(query: &str, id_locale: bool) -> Result<Vec<NewsItem>> {
    let key = format!("gnews:{}:{query}", if id_locale { "id" } else { "en" });
    if let Ok(map) = news_cache().lock() {
        if let Some((at, n)) = map.get(&key) {
            let ttl = if n.is_empty() { 90 } else { 900 };
            if at.elapsed() < std::time::Duration::from_secs(ttl) {
                return Ok(n.clone());
            }
        }
    }
    match tokio::time::timeout(
        std::time::Duration::from_secs(3),
        fetch_google_news_lang(query, id_locale),
    )
    .await
    {
        Ok(Ok(n)) => {
            if let Ok(mut map) = news_cache().lock() {
                map.insert(key, (std::time::Instant::now(), n.clone()));
            }
            Ok(n)
        }
        _ => {
            if let Ok(mut map) = news_cache().lock() {
                map.insert(key, (std::time::Instant::now(), Vec::new()));
            }
            Ok(Vec::new())
        }
    }
}

fn strip_tags(s: &str) -> String {
    // Decode XML entities FIRST (Google RSS descriptions are HTML-escaped),
    // then strip real tags, then decode &amp; last.
    let decoded = s
        .replace("&amp;", "&")
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'");
    let mut out = String::new();
    let mut in_tag = false;
    for ch in decoded.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ => {
                if !in_tag {
                    out.push(ch);
                }
            }
        }
    }
    out.replace("&amp;", "&").trim().to_string()
}

fn extract_between<'a>(s: &'a str, open: &str, close: &str) -> Option<&'a str> {
    let start = s.find(open)? + open.len();
    let rest = &s[start..];
    let end = rest.find(close)?;
    Some(&rest[..end])
}

pub fn parse_rss(xml: &str, default_source: &str) -> Vec<NewsItem> {
    let mut out = Vec::new();
    for chunk in xml.split("<item>").skip(1) {
        let title = extract_between(chunk, "<title>", "</title>")
            .map(strip_tags)
            .unwrap_or_default();
        let link = extract_between(chunk, "<link>", "</link>")
            .map(strip_tags)
            .unwrap_or_default();
        let desc = extract_between(chunk, "<description>", "</description>")
            .map(strip_tags)
            .unwrap_or_default();
        let pubdate = extract_between(chunk, "<pubDate>", "</pubDate>")
            .unwrap_or("")
            .to_string();
        if title.is_empty() {
            continue;
        }
        let summary: String = desc.chars().take(300).collect();
        let tags = classify_tags(&format!("{} {}", title, summary));
        let summary = if summary.trim() == title.trim() || summary.starts_with(title.trim()) {
            String::new()
        } else {
            summary
        };
        let source = extract_between(chunk, "<source", "</source>")
            .and_then(|frag| frag.split('>').nth(1))
            .map(strip_tags)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| default_source.to_string());
        out.push(NewsItem {
            title,
            link,
            source,
            published: pubdate,
            summary,
            tags,
            official: false,
        });
    }
    out
}

pub fn technicals(closes: &[f64]) -> Technicals {
    let mut t = Technicals::default();
    if closes.len() < 20 {
        return t;
    }
    let sma = |n: usize| -> Option<f64> {
        if closes.len() >= n {
            let slice = &closes[closes.len() - n..];
            Some(slice.iter().sum::<f64>() / n as f64)
        } else {
            None
        }
    };
    t.sma20 = sma(20);
    t.sma50 = sma(50);
    t.sma200 = sma(200);
    // RSI14
    if closes.len() > 14 {
        let mut gains = 0.0;
        let mut losses = 0.0;
        for i in closes.len() - 14..closes.len() {
            let d = closes[i] - closes[i - 1];
            if d > 0.0 {
                gains += d;
            } else {
                losses -= d;
            }
        }
        let avg_gain = gains / 14.0;
        let avg_loss = losses / 14.0;
        t.rsi14 = Some(if avg_loss == 0.0 {
            100.0
        } else {
            100.0 - 100.0 / (1.0 + avg_gain / avg_loss)
        });
    }
    let last = *closes.last().unwrap();
    let mut parts: Vec<&str> = Vec::new();
    if let Some(r) = t.rsi14 {
        if r < 30.0 {
            parts.push("RSI oversold (<30)");
        } else if r > 70.0 {
            parts.push("RSI overbought (>70)");
        }
    }
    if let (Some(s20), Some(s50)) = (t.sma20, t.sma50) {
        if s20 > s50 {
            parts.push("Golden-cross setup (MA20>MA50)");
        } else {
            parts.push("MA20<MA50");
        }
    }
    if let Some(s200) = t.sma200 {
        if last > s200 {
            parts.push("Above MA200");
        } else {
            parts.push("Below MA200");
        }
    }
    t.signal = if parts.is_empty() {
        "n/a".to_string()
    } else {
        parts.join(", ")
    };
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unique_key(tag: &str) -> String {
        let n = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        format!("TEST-{tag}-{n}#1y")
    }

    #[test]
    fn lookup_quote_distinguishes_fresh_stale_and_miss() {
        let key = unique_key("lookup");
        assert!(matches!(
            lookup_quote(&key, Duration::from_secs(60)),
            QuoteLookup::Miss
        ));
        quote_cache()
            .lock()
            .unwrap()
            .insert(key.clone(), (Instant::now(), PriceQuote::default()));
        assert!(matches!(
            lookup_quote(&key, Duration::from_secs(60)),
            QuoteLookup::Fresh(_)
        ));
        assert!(matches!(
            lookup_quote(&key, Duration::ZERO),
            QuoteLookup::Stale(_)
        ));
    }

    #[tokio::test]
    async fn within_budget_returns_fast_values_and_times_out_slow_ones() {
        let quick = within_budget(Duration::from_secs(2), async { Ok(PriceQuote::default()) });
        assert!(quick.await.is_ok());

        let slow = within_budget(Duration::from_millis(20), async {
            tokio::time::sleep(Duration::from_millis(200)).await;
            Ok(PriceQuote::default())
        });
        assert!(slow.await.is_err());
    }

    #[test]
    fn daily_ohlc_skips_null_rows_instead_of_emptying_series() {
        // Yahoo returns a null close for the in-progress session; the old
        // parser compared filtered closes to raw opens and produced zero
        // candles, which made the Candlesticks toggle show a line chart.
        let opens = vec![Some(1.0), Some(2.0), Some(3.0)];
        let highs = vec![Some(1.5), Some(2.5), Some(3.5)];
        let lows = vec![Some(0.5), Some(1.5), Some(2.5)];
        let closes = vec![Some(1.2), None, Some(3.2)];
        let vols = vec![Some(10.0), Some(20.0), Some(30.0)];
        let stamps = vec![0i64, 86_400, 172_800];
        let (ohlc, volumes, dates) =
            build_daily_ohlc(&opens, &highs, &lows, &closes, &vols, &stamps);
        assert_eq!(ohlc.len(), 2);
        assert_eq!(ohlc[1], [3.0, 3.5, 2.5, 3.2]);
        assert_eq!(volumes, vec![10.0, 30.0]);
        assert_eq!(dates[1], "1970-01-03");
    }

    #[test]
    fn claim_refresh_dedupes_and_recovers_after_cooldown() {
        let key = unique_key("claim");
        assert!(claim_refresh(&key));
        // A second tab must not spawn a duplicate refresh.
        assert!(!claim_refresh(&key));
        release_refresh(&key);
        assert!(claim_refresh(&key));
        // A failed task keeps its timestamp; only the cooldown lets it retry.
        refresh_inflight().lock().unwrap().insert(
            key.clone(),
            Instant::now() - REFRESH_COOLDOWN - Duration::from_secs(1),
        );
        assert!(claim_refresh(&key));
    }
}
