use crate::models::{Consensus, NewsItem, PriceQuote, Technicals};
use anyhow::{Context, Result};
use serde_json::Value;

fn client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0 Safari/537.36")
        .timeout(std::time::Duration::from_secs(30))
        .build()?)
}

async fn get_json(url: &str) -> Result<Value> {
    let c = client()?;
    let resp = c
        .get(url)
        .header("Accept", "application/json")
        .send()
        .await?;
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

pub async fn fetch_quote(symbol: &str) -> Result<PriceQuote> {
    fetch_quote_range(symbol, "1y").await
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
    let closes: Vec<f64> = result
        .get("indicators")
        .and_then(|i| i.get("quote"))
        .and_then(|q| q.as_array())
        .and_then(|a| a.first())
        .and_then(|q| q.get("close"))
        .and_then(|c| c.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_f64()).collect::<Vec<_>>())
        .unwrap_or_default();
    // Day change from the last two daily closes (chartPreviousClose on a 1Y
    // range is the year-ago close, not yesterday's).
    let prev_close_day = if closes.len() >= 2 {
        Some(closes[closes.len() - 2])
    } else {
        prev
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
        let vols = arr("volume");
        let stamps: Vec<i64> = result
            .get("timestamp")
            .and_then(|x| x.as_array())
            .map(|a| a.iter().filter_map(|v| v.as_i64()).collect())
            .unwrap_or_default();
        let mut o = Vec::new();
        let mut v = Vec::new();
        let mut d = Vec::new();
        for i in 0..opens.len() {
            if let (Some(op), Some(hi), Some(lo), Some(cl)) = (
                opens.get(i).copied().flatten(),
                highs.get(i).copied().flatten(),
                lows.get(i).copied().flatten(),
                closes.get(i).copied(),
            ) {
                // closes vec already filtered nulls; only align when counts match
                if closes.len() == opens.len() {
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
        }
        (o, v, d)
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
fn consensus_cache() -> &'static Mutex<HashMap<String, (Instant, Consensus)>> {
    static C: OnceLock<Mutex<HashMap<String, (Instant, Consensus)>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}
fn news_cache() -> &'static Mutex<HashMap<String, (Instant, Vec<NewsItem>)>> {
    static C: OnceLock<Mutex<HashMap<String, (Instant, Vec<NewsItem>)>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}

async fn cached_quote(symbol: &str, range: &str, ttl: Duration) -> Result<PriceQuote> {
    let key = format!("{symbol}#{range}");
    if let Ok(map) = quote_cache().lock() {
        if let Some((at, q)) = map.get(&key) {
            if at.elapsed() < ttl {
                return Ok(q.clone());
            }
        }
    }
    let q = fetch_quote_range(symbol, range).await?;
    if let Ok(mut map) = quote_cache().lock() {
        map.insert(key, (Instant::now(), q.clone()));
    }
    Ok(q)
}

pub async fn fetch_quote_cached(symbol: &str) -> Result<PriceQuote> {
    cached_quote(symbol, "1y", Duration::from_secs(120)).await
}

/// Lightweight quote (5d chart): price + day change + volume, no 1Y history.
/// Used for peers/watchlist/comps where sparklines are not rendered.
pub async fn fetch_quote_light_cached(symbol: &str) -> Result<PriceQuote> {
    cached_quote(symbol, "5d", Duration::from_secs(60)).await
}

pub async fn fetch_consensus_cached(symbol: &str) -> Result<Consensus> {
    if let Ok(map) = consensus_cache().lock() {
        if let Some((at, c)) = map.get(symbol) {
            if at.elapsed() < Duration::from_secs(600) {
                return Ok(c.clone());
            }
        }
    }
    let c = fetch_consensus(symbol).await?;
    if let Ok(mut map) = consensus_cache().lock() {
        map.insert(symbol.to_string(), (Instant::now(), c.clone()));
    }
    Ok(c)
}

pub async fn fetch_news_cached(symbol: &str) -> Result<Vec<NewsItem>> {
    if let Ok(map) = news_cache().lock() {
        if let Some((at, n)) = map.get(symbol) {
            if at.elapsed() < Duration::from_secs(900) {
                return Ok(n.clone());
            }
        }
    }
    let n = fetch_news(symbol).await?;
    if let Ok(mut map) = news_cache().lock() {
        map.insert(symbol.to_string(), (Instant::now(), n.clone()));
    }
    Ok(n)
}

fn raw(v: &Value) -> Option<f64> {
    v.get("raw").and_then(|x| x.as_f64()).or_else(|| v.as_f64())
}

async fn yahoo_crumb_client() -> Option<(reqwest::Client, String)> {
    let c = reqwest::Client::builder()
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0 Safari/537.36")
        .cookie_store(true)
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .ok()?;
    let _ = c.get("https://fc.yahoo.com").send().await;
    let resp = c
        .get("https://query2.finance.yahoo.com/v1/test/getcrumb")
        .send()
        .await
        .ok()?;
    let text = resp.text().await.ok()?;
    let crumb = text.trim().to_string();
    if crumb.len() >= 5 && crumb.len() <= 64 && !crumb.contains('<') {
        Some((c, crumb))
    } else {
        None
    }
}

async fn yahoo_authed_json(url: &str) -> Result<Value> {
    match yahoo_crumb_client().await {
        Some((c, crumb)) => {
            let full = format!("{}&crumb={}", url, crumb);
            match c
                .get(&full)
                .header("Accept", "application/json")
                .send()
                .await
            {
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
        "https://query2.finance.yahoo.com/v10/finance/quoteSummary/{}?modules=incomeStatementHistory,balanceSheetHistory,cashFlowStatementHistory",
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
    let hist = |module: &str, inner: &str| -> Vec<Value> {
        root.get(module)
            .and_then(|m| m.get(inner))
            .and_then(|x| x.as_array())
            .cloned()
            .unwrap_or_default()
    };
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
                    currency: market.currency().to_string(),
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
            match c
                .get(&url)
                .header("Accept", "application/json")
                .send()
                .await
            {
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
    let resp = c.get(&url).send().await?;
    if !resp.status().is_success() {
        anyhow::bail!("Yahoo news RSS HTTP {}", resp.status());
    }
    let body = resp.text().await?;
    let items = parse_rss(&body, "Yahoo Finance News");
    Ok(items)
}

pub async fn fetch_google_news(query: &str) -> Result<Vec<NewsItem>> {
    let q = percent_encoding::utf8_percent_encode(query, percent_encoding::NON_ALPHANUMERIC);
    let url = format!(
        "https://news.google.com/rss/search?q={}+when:7d&hl=id&gl=ID&ceid=ID:id",
        q
    );
    let c = client()?;
    let resp = c
        .get(&url)
        .header("Accept", "application/rss+xml")
        .send()
        .await?;
    if !resp.status().is_success() {
        anyhow::bail!("Google News RSS HTTP {}", resp.status());
    }
    let body = resp.text().await?;
    Ok(parse_rss(&body, "Google News"))
}

pub async fn fetch_google_news_cached(query: &str) -> Result<Vec<NewsItem>> {
    let key = format!("gnews:{query}");
    if let Ok(map) = news_cache().lock() {
        if let Some((at, n)) = map.get(&key) {
            if at.elapsed() < std::time::Duration::from_secs(900) {
                return Ok(n.clone());
            }
        }
    }
    let n = fetch_google_news(query).await?;
    if let Ok(mut map) = news_cache().lock() {
        map.insert(key, (std::time::Instant::now(), n.clone()));
    }
    Ok(n)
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
