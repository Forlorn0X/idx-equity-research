use crate::config::{mask_key, LlmProvider, Settings};
use crate::db::Db;
use crate::models::*;
use crate::tickers::{liquid_idx, lookup};
use anyhow::Result;
use axum::{
    extract::{Multipart, Path as AxPath, Query, State},
    http::{header, HeaderMap, StatusCode},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
    Router,
};
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::Arc;

const CSS: &str = include_str!("../assets/style.css");
const FONT_SANS: &[u8] = include_bytes!("../assets/fonts/plex-sans-var.woff2");
const FONT_MONO_500: &[u8] = include_bytes!("../assets/fonts/plex-mono-500.woff2");
const FONT_MONO_600: &[u8] = include_bytes!("../assets/fonts/plex-mono-600.woff2");

pub struct AppState {
    pub db: Db,
    pub settings: std::sync::RwLock<Settings>,
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[derive(Debug, Deserialize, Default)]
pub struct Q {
    pub market: Option<String>,
    pub lang: Option<String>,
    pub tickers: Option<String>,
    pub range: Option<String>,
    pub saved: Option<String>,
    pub test: Option<String>,
    pub err: Option<String>,
}

fn lang_of(q: &Q) -> Lang {
    Lang::parse(q.lang.as_deref().unwrap_or("en"))
}
fn market_of(q: &Q, ticker: &str) -> Market {
    if let Some(m) = &q.market {
        return if m.trim().to_uppercase() == "US" {
            Market::Us
        } else {
            Market::Idx
        };
    }
    lookup(ticker, None)
        .map(|i| i.market)
        .unwrap_or(Market::Idx)
}

#[allow(clippy::redundant_locals)]
fn page(title: &str, lang: Lang, body: &str) -> String {
    let lang_attr = match lang {
        Lang::Id => "id",
        _ => "en",
    };
    let lang_s = lang.as_str();
    let act_home = if title == "Market" { " active" } else { "" };
    let act_comps = if title == "Comps" { " active" } else { "" };
    let act_settings = if title == "Settings" { " active" } else { "" };
    let title = esc(title);
    format!(
        r#"<!DOCTYPE html>
<html lang="{lang_attr}">
<head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><meta http-equiv="Cache-Control" content="no-cache, no-store, must-revalidate"><meta http-equiv="Pragma" content="no-cache"><meta http-equiv="Expires" content="0">
<title>IDX Equity Research — {title}</title>
<style>{CSS}</style></head>
<body>
<div class="shell">
<aside class="sidebar">
  <div class="brandrow">
    <span class="logo" aria-hidden="true"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round"><path d="M5 19v-6M12 19V6M19 19v-9"/></svg></span>
    <span class="brandname">IDX Research</span>
  </div>
  <nav class="sidenav" aria-label="Primary">
    <a class="navlink{act_home}" href="/?lang={lang_s}"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M4 11.5 12 4l8 7.5"/><path d="M6 10v9.5h12V10"/></svg><span>Home</span></a>
    <a class="navlink{act_comps}" href="/comps?market=IDX&tickers=BBCA,BBRI,BMRI,BBNI&lang={lang_s}"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" aria-hidden="true"><path d="M3 20h18"/><path d="M7 20v-5M12 20V6M17 20v-8"/></svg><span>Comps</span></a>
    <a class="navlink{act_settings}" href="/settings?lang={lang_s}"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" aria-hidden="true"><path d="M4 8h9M17 8h3M4 16h3M11 16h9"/><circle cx="15" cy="8" r="2.2"/><circle cx="9" cy="16" r="2.2"/></svg><span>Settings</span></a>
  </nav>
  <div class="sidefoot">
    <div class="sidecard">
      <div class="sidecard-title">Your keys stay here</div>
      <p class="sidecard-text">API keys and filings never leave this computer.<br>UI build v2.1 framed canvas</p>
      <a class="btn secondary sidebtn" href="/settings?lang={lang_s}">Open API settings</a>
    </div>
    <button class="themebtn" id="themeBtn" type="button"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M20 13.8A8.2 8.2 0 1 1 10.2 4a6.8 6.8 0 0 0 9.8 9.8Z"/></svg><span>Theme</span></button>
  </div>
</aside>
<div class="maincol">
<header class="topbar">
  <form class="searchbox" action="/stock/GO" method="get" onsubmit="event.preventDefault();location.href='/stock/'+document.getElementById('q').value.trim().toUpperCase()+'?lang='+document.getElementById('langsel').value">
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true"><circle cx="11" cy="11" r="6.5"/><path d="m20 20-4.2-4.2"/></svg>
    <input id="q" name="q" placeholder="Search a ticker, for example BBCA or AAPL" autocomplete="off" aria-label="Ticker symbol">
    <kbd>Ctrl K</kbd>
  </form>
  <div class="top-actions">
    <select id="langsel" class="langsel" name="langsel" aria-label="Language">
      <option value="en">English</option><option value="id">Bahasa</option><option value="bilingual">EN + ID</option>
    </select>
    <span class="profilechip"><span class="avatar" aria-hidden="true"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M5 19v-6M12 19V6M19 19v-9"/></svg></span><span class="profiletxt"><strong>Local workspace</strong><span>Data stays on this device</span></span></span>
  </div>
</header>
<main class="wrap">{body}
<footer class="footer">Research aid only — not investment advice. Data may be delayed; verify against primary filings (IDX / SEC EDGAR). Sources: Yahoo Finance, SEC EDGAR, IDX (idx.co.id), optional Midori `idx` tool; links to Teknical.id &amp; Google Finance.</footer>
</main>
</div>
</div>
<script>
(function(){{
  var t=localStorage.getItem('idx-theme'); document.documentElement.dataset.theme=(t==='light')?'light':'dark';
  document.getElementById('themeBtn').addEventListener('click',function(){{
    var n=document.documentElement.dataset.theme==='dark'?'light':'dark';
    document.documentElement.dataset.theme=n; localStorage.setItem('idx-theme',n);
  }});
  document.addEventListener('keydown',function(e){{ if((e.ctrlKey||e.metaKey)&&e.key.toLowerCase()==='k'){{e.preventDefault();document.getElementById('q').focus();}} }});
  var ls=document.getElementById('langsel'); if(ls)ls.value=new URLSearchParams(location.search).get('lang')||'en';
}})();
</script>
</body></html>"#,
    )
}

fn sparkline(closes: &[f64], w: f64, h: f64) -> String {
    sparkline_labeled(closes, w, h, None)
}

fn sparkline_labeled(closes: &[f64], w: f64, h: f64, price_label: Option<String>) -> String {
    if closes.len() < 2 {
        return String::new();
    }
    let tail: Vec<f64> = closes.iter().rev().take(120).rev().cloned().collect();
    let min = tail.iter().cloned().fold(f64::INFINITY, f64::min);
    let max = tail.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
    let range = if (max - min).abs() < 1e-9 {
        1.0
    } else {
        max - min
    };
    let pts: Vec<String> = tail
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let x = i as f64 / (tail.len() - 1) as f64 * w;
            let y = h - ((v - min) / range) * (h - 4.0) - 2.0;
            format!("{x:.1},{y:.1}")
        })
        .collect();
    let up = tail.last().unwrap_or(&0.0) >= tail.first().unwrap_or(&0.0);
    let color = if up { "var(--green)" } else { "var(--red)" };
    let last_val = tail.last().copied().unwrap_or(min);
    let last_y = h - ((last_val - min) / range) * (h - 4.0) - 2.0;
    let area_points = format!("{} {:.1},{:.1} 0,{:.1}", pts.join(" "), w, last_y, h);
    let end_x = (w - 3.0).max(0.0);
    let grid = if h >= 80.0 {
        let mut g = String::new();
        for i in 1..=3 {
            let gy = h * i as f64 / 4.0;
            g.push_str(&format!(
                r##"<line x1="0" y1="{gy:.1}" x2="{w}" y2="{gy:.1}" stroke="var(--line)" stroke-width="1" stroke-dasharray="3 4"/>"##
            ));
        }
        g.push_str(&format!(
            r##"<text x="2" y="11" fill="var(--faint)" font-size="9" style="font-family:var(--font-mono)">{max:.0}</text><text x="2" y="{:.1}" fill="var(--faint)" font-size="9" style="font-family:var(--font-mono)">{min:.0}</text>"##,
            h - 8.0
        ));
        g
    } else {
        String::new()
    };
    let tag = match &price_label {
        Some(label) if h >= 60.0 => {
            let tx = (w - 58.0).max(0.0);
            let ty = (last_y - 10.0).max(0.0);
            format!(
                r##"<rect x="{tx:.1}" y="{ty:.1}" width="58" height="20" rx="6" fill="var(--raised)" stroke="var(--line-strong)"/><text x="{:.1}" y="{:.1}" text-anchor="middle" fill="var(--ink)" font-size="10" style="font-family:var(--font-mono)">{}</text>"##,
                tx + 29.0,
                ty + 14.0,
                esc(label)
            )
        }
        _ => String::new(),
    };
    format!(
        r##"<svg class="spark" width="{w}" height="{h}" viewBox="0 0 {w} {h}" role="img" aria-label="Price trend" preserveAspectRatio="none">{grid}<polygon points="{area_points}" fill="{color}" fill-opacity="0.10"/><polyline points="{}" fill="none" stroke="{color}" stroke-width="1.8" stroke-linejoin="round" stroke-linecap="round"/><circle cx="{end_x:.1}" cy="{last_y:.1}" r="3" fill="{color}"/>{tag}</svg>"##,
        pts.join(" "),
    )
}

fn pct_html(v: Option<f64>) -> String {
    match v {
        Some(x) if x.is_finite() => {
            let cls = if x > 0.0005 {
                "up"
            } else if x < -0.0005 {
                "down"
            } else {
                "flat"
            };
            let sign = if x > 0.0 { "+" } else { "" };
            format!(
                r#"<span class="{cls} stat-nums">{sign}{:.2}%</span>"#,
                x * 100.0
            )
        }
        _ => "n/a".to_string(),
    }
}

async fn home(State(state): State<Arc<AppState>>, Query(q): Query<Q>) -> Html<String> {
    let lang = lang_of(&q);
    let idx_fut = crate::yahoo::fetch_quote("^JKSE");
    let sp_fut = crate::yahoo::fetch_quote("^GSPC");
    let (ihsg, spx) = tokio::join!(idx_fut, sp_fut);
    let mut movers_html = String::new();
    let mut futs = Vec::new();
    for t in liquid_idx() {
        futs.push(async move {
            let info = lookup(&t, Some(Market::Idx)).unwrap();
            crate::yahoo::fetch_quote(&info.yahoo_symbol).await
        });
    }
    let quotes = futures_util::future::join_all(futs).await;
    for (t, r) in liquid_idx().iter().zip(quotes.iter()) {
        if let Ok(qv) = r {
            movers_html.push_str(&format!(
                r##"<tr><td><a class="ticker" href="/stock/{t}?market=IDX&lang={}">{t}</a></td>
                <td class="num stat-nums">{}</td><td class="num">{}</td><td>{}</td></tr>"##,
                lang.as_str(),
                fmt_num(qv.price, 0),
                pct_html(qv.change_pct),
                sparkline(&qv.closes, 110.0, 28.0)
            ));
        }
    }
    let idx_value = match &ihsg {
        Ok(v) => format!(
            r##"<span>{}</span> {}"##,
            fmt_num(v.price, 2),
            pct_html(v.change_pct)
        ),
        Err(_) => "n/a".to_string(),
    };
    let range_key = q.range.as_deref().unwrap_or("1y");
    let take_n = match range_key {
        "1w" => 5usize,
        "1m" => 21usize,
        "3m" => 63usize,
        _ => usize::MAX,
    };
    let idx_spark = match &ihsg {
        Ok(v) => {
            let closes = &v.closes;
            let sliced = if closes.len() > take_n {
                &closes[closes.len() - take_n..]
            } else {
                closes
            };
            sparkline(sliced, 720.0, 150.0)
        }
        Err(_) => String::new(),
    };
    let chart_caption = match range_key {
        "1w" => "JKSE index, one-week daily closes",
        "1m" => "JKSE index, one-month daily closes",
        "3m" => "JKSE index, three-month daily closes",
        _ => "JKSE index, one-year daily closes",
    };
    let range_pills = ["1w", "1m", "3m", "1y"]
        .iter()
        .map(|k| {
            let label = k.to_uppercase();
            let cls = if *k == range_key {
                " class=\"active\""
            } else {
                ""
            };
            format!(
                r##"<a href="/?range={k}&lang={}"{cls}>{label}</a>"##,
                lang.as_str()
            )
        })
        .collect::<String>();
    let tiles_html = {
        let mut idxs: Vec<usize> = (0..quotes.len()).filter(|&i| quotes[i].is_ok()).collect();
        idxs.sort_by_key(|&i| {
            std::cmp::Reverse(
                quotes[i]
                    .as_ref()
                    .ok()
                    .and_then(|q| q.volume)
                    .unwrap_or(0.0) as i64,
            )
        });
        let mut s = String::new();
        for &i in idxs.iter().take(4) {
            let t = &liquid_idx()[i];
            if let Ok(qv) = &quotes[i] {
                s.push_str(&format!(
                    r##"<div class="tile"><div style="display:flex;justify-content:space-between;align-items:center;gap:8px"><a class="ticker" href="/stock/{t}?market=IDX&lang={}">{t}</a>{}</div><div class="tprice stat-nums">{}</div><div class="tmeta"><span class="muted small">{}</span></div>{}</div>"##,
                    lang.as_str(),
                    pct_html(qv.change_pct),
                    fmt_num(qv.price, 0),
                    format!("Vol {}", fmt_money(qv.volume, "")),
                    sparkline(&qv.closes, 180.0, 30.0)
                ));
            }
        }
        s
    };
    let sp_value = match &spx {
        Ok(v) => format!(
            r##"<span>{}</span> {}"##,
            fmt_num(v.price, 2),
            pct_html(v.change_pct)
        ),
        Err(_) => "n/a".to_string(),
    };
    let watch_rows = match state.db.watchlist() {
        Ok(w) => {
            let mut futs = Vec::new();
            for (t, m) in w {
                futs.push(async move {
                    let info =
                        lookup(&t, Some(m)).unwrap_or_else(|| crate::tickers::generic(&t, m));
                    let q = crate::yahoo::fetch_quote(&info.yahoo_symbol).await;
                    (t, m, info.name, q)
                });
            }
            let results = futures_util::future::join_all(futs).await;
            let mut s = String::new();
            for (t, m, name, q) in &results {
                let (price, chg, cur) = match q {
                    Ok(qv) => (
                        fmt_num(qv.price, 2),
                        pct_html(qv.change_pct),
                        qv.currency.clone(),
                    ),
                    Err(_) => ("n/a".to_string(), "n/a".to_string(), String::new()),
                };
                s.push_str(&format!(
                    r##"<div class="watchrow"><a class="ticker" href="/stock/{t}?market={}&lang={}">{t}</a><span class="wr-main"><span class="wr-name">{}</span></span><span class="wr-vals"><span class="stat-nums">{}</span> <span class="muted small">{}</span><br>{}</span></div>"##,
                    m.as_str(),
                    lang.as_str(),
                    esc(name),
                    price,
                    esc(&cur),
                    chg
                ));
            }
            s
        }
        Err(_) => String::new(),
    };
    let heading = pick(
        "Indonesian market at a glance",
        "Pasar Indonesia sekilas",
        lang,
    );
    let sub = pick(
        "Prices and multiples for the most liquid IDX stocks. Click any ticker for ratios, DCF, related news, and the full three-layer thesis.",
        "Harga dan multiple saham IDX paling likuid. Klik ticker untuk rasio, DCF, berita terkait, dan tesis tiga lapis lengkap.",
        lang,
    );
    let lang_s = lang.as_str();
    let watch_title = pick("Watchlist", "Watchlist", lang);
    let bench_title = pick("Benchmarks and sources", "Benchmark dan sumber", lang);
    let sum_title = pick("Fast equity summarizer", "Perangkum ekuitas cepat", lang);
    let sum_text = pick(
        "Snapshot comps, filing & news synthesis verified against primary filings, consensus vs actuals, and bull/bear drivers — in one stock workspace.",
        "Perbandingan snapshot, sintesis filing & berita yang terverifikasi ke filing primer, konsensus vs aktual, dan pendorong bull/bear — dalam satu workspace saham.",
        lang,
    );
    let open_comps = pick("Open comps dashboard", "Buka dashboard comps", lang);
    let settings_link = pick("Open API settings", "Buka pengaturan API", lang);
    let movers_title = pick(
        "Most active / liquid IDX stocks",
        "Saham IDX paling likuid",
        lang,
    );
    let try_text = pick(
        "Start with a pilot ticker:",
        "Mulai dari ticker pilot:",
        lang,
    );
    let tiles_title = pick("Most active", "Paling aktif", lang);
    let see_all = pick("See all", "Lihat semua", lang);
    let body = format!(
        r##"<div class="pagehead"><h1>{heading}</h1><p class="sub">{sub}</p></div>
<section class="home-grid" aria-label="Market overview">
  <article class="panel span7">
    <div class="panel-head"><h2 class="panel-title">IHSG Composite</h2><span class="rangepills">{range_pills}</span></div>
    <div class="idx-value big">{idx_value}</div>
    {idx_spark}
    <p class="muted small" style="margin-top:8px">{chart_caption}</p>
  </article>
  <article class="panel span5">
    <div class="panel-head"><h2 class="panel-title">{watch_title}</h2><a href="/comps?market=IDX&tickers=BBCA,BBRI,BMRI,BBNI&lang={lang_s}">{open_comps}</a></div>
    {watch_rows}
  </article>
  <article class="panel span4">
    <div class="panel-head"><h2 class="panel-title">{bench_title}</h2></div>
    <div class="bench-row"><span>S&amp;P 500 (^GSPC)</span><strong class="stat-nums">{sp_value}</strong></div>
    <a class="linkrow" href="https://ihsg.midoriresearch.com/" target="_blank" rel="noopener"><span>Midori IHSG terminal</span><span class="muted">IDX market snapshot</span></a>
    <a class="linkrow" href="https://teknikal.id/stocks" target="_blank" rel="noopener"><span>Teknikal.id stocks</span><span class="muted">Technicals and screeners</span></a>
    <a class="linkrow" href="https://www.google.com/finance/quote/BBCA:IDX" target="_blank" rel="noopener"><span>Google Finance</span><span class="muted">Quotes and earnings</span></a>
  </article>
  <article class="panel span4">
    <div class="panel-head"><h2 class="panel-title">{tiles_title}</h2><a href="#movers">{see_all}</a></div>
    <div class="tiles">{tiles_html}</div>
  </article>
  <article class="panel span4">
    <div class="panel-head"><h2 class="panel-title">{sum_title}</h2></div>
    <p class="small" style="color:var(--muted);max-width:62ch">{sum_text}</p>
    <p class="actions"><a class="btn" href="/comps?market=IDX&tickers=BBCA,BBRI,BMRI,BBNI&lang={lang_s}">{open_comps}</a><a class="btn secondary" href="/settings?lang={lang_s}">{settings_link}</a></p>
  </article>
</section>
<section class="panel flush table-panel" id="movers" style="margin-top:16px" aria-label="Liquid IDX stocks">
  <div class="panel-head pad"><h2 class="panel-title">{movers_title}</h2></div>
  <table><thead><tr><th>Ticker</th><th class="num">Price (IDR)</th><th class="num">Day %</th><th>Trend (1Y)</th></tr></thead><tbody>{movers_html}</tbody></table>
</section>
<p class="tryrow"><span>{try_text}</span><a class="ticker" href="/stock/BBCA?market=IDX&lang={lang_s}">BBCA</a><a class="ticker" href="/stock/ICBP?market=IDX&lang={lang_s}">ICBP</a><a class="ticker" href="/stock/AAPL?market=US&lang={lang_s}">AAPL</a><a class="ticker" href="/stock/JPM?market=US&lang={lang_s}">JPM</a></p>"##,
    );
    Html(page("Market", lang, &body))
}

fn pick(en: &str, id: &str, lang: Lang) -> String {
    match lang {
        Lang::Id => id.to_string(),
        _ => en.to_string(),
    }
}

async fn stock_page(
    State(state): State<Arc<AppState>>,
    AxPath(ticker): AxPath<String>,
    Query(q): Query<Q>,
) -> Html<String> {
    let lang = lang_of(&q);
    let market = market_of(&q, &ticker);
    let info = lookup(&ticker, Some(market))
        .unwrap_or_else(|| crate::tickers::generic(&ticker.to_uppercase(), market));
    let uploaded = q.saved.is_some();

    let quote_f = crate::yahoo::fetch_quote(&info.yahoo_symbol);
    let cons_f = crate::yahoo::fetch_consensus(&info.yahoo_symbol);
    let news_f = crate::yahoo::fetch_news(&info.yahoo_symbol);
    let (quote, consensus, news) = tokio::join!(quote_f, cons_f, news_f);
    let quote = quote.ok();
    let consensus = consensus.ok();
    let mut news_items: Vec<NewsItem> = news.unwrap_or_default();
    // Title relevance filter (Yahoo's ticker RSS includes general market stories)
    {
        let mut keywords: Vec<String> = vec![info.ticker.to_lowercase()];
        for a in &info.aliases {
            keywords.push(a.to_lowercase());
        }
        for w in info.name.to_lowercase().split_whitespace() {
            let w = w.trim_matches(|c: char| !c.is_alphanumeric());
            if w.len() > 3 && !["inc", "corp", "tbk", "pt", "the", "dan"].contains(&w) {
                keywords.push(w.to_string());
            }
        }
        keywords.sort();
        keywords.dedup();
        news_items.retain(|n| {
            let title = n.title.to_lowercase();
            keywords.iter().any(|k| title.contains(k.as_str()))
        });
    }
    if news_items.is_empty() {
        if let Ok(cached) = state.db.get_news(&info.ticker, 15) {
            news_items = cached;
        }
    }
    let tech = match &quote {
        Some(qv) => crate::yahoo::technicals(&qv.closes),
        None => Technicals::default(),
    };

    // statements (US via SEC is heavy; do it but tolerate failure)
    let mut statements: Vec<FinancialStatement> = state
        .db
        .get_statements(&info.ticker, market)
        .unwrap_or_default();
    if statements.is_empty() && market == Market::Us {
        if let Some(cik) = &info.cik {
            if let Ok(stmts) = crate::sec::fetch_statements(&info.ticker, cik).await {
                for s in &stmts {
                    let _ = state.db.upsert_statement(s);
                }
                statements = stmts;
            }
        }
    }
    let ratios_all = crate::ratios::compute_all(&statements);
    let latest_r = ratios_all.last().cloned().unwrap_or_default();

    let price_s = quote
        .as_ref()
        .and_then(|x| x.price)
        .map(|p| format!("{p:.2}"))
        .unwrap_or_else(|| "n/a".into());
    let cur = quote
        .as_ref()
        .map(|x| x.currency.clone())
        .filter(|c| !c.is_empty())
        .unwrap_or_else(|| info.market.currency().to_string());

    let cons_html = match &consensus {
        Some(c) => format!(
            r##"<div class="kv">
  <div><div class="k">P/E</div><div class="v">{}</div></div>
  <div><div class="k">PBV</div><div class="v">{}</div></div>
  <div><div class="k">Div yield</div><div class="v">{}</div></div>
  <div><div class="k">EV/EBITDA</div><div class="v">{}</div></div>
  <div><div class="k">Beta</div><div class="v">{}</div></div>
  <div><div class="k">Consensus target</div><div class="v">{}</div></div>
</div><p class="muted">Source: {}, fetched {}</p>"##,
            fmt_num(c.trailing_pe.or(c.forward_pe), 2),
            fmt_num(c.pbv, 2),
            fmt_pct(c.dividend_yield),
            fmt_num(c.ev_ebitda, 2),
            fmt_num(c.beta, 2),
            fmt_num(c.target_mean, 2),
            esc(&c.source),
            quote.as_ref().map(|x| x.fetched_at.as_str()).unwrap_or("")
        ),
        None => format!(
            r##"<p class="muted">{}</p>"##,
            pick(
                "Yahoo consensus/multiples unavailable right now.",
                "Multiple/konsensus Yahoo tidak tersedia saat ini.",
                lang
            )
        ),
    };

    let fin_html = if statements.is_empty() {
        format!(
            r##"<div class="notice warn"><strong>{}</strong><br>{}
            <form method="post" action="/upload" enctype="multipart/form-data" style="margin-top:12px">
              <input type="hidden" name="ticker" value="{}">
              <input type="hidden" name="market" value="{}">
              <input type="hidden" name="lang" value="{}">
              <div class="form-grid">
                <div class="field"><label>{} *</label><input type="file" name="financial" accept=".pdf" required></div>
                <div class="field"><label>{}</label><input type="file" name="annual" accept=".pdf"></div>
                <div class="field"><label>{}</label><input type="file" name="esg" accept=".pdf"></div>
              </div>
              <p style="margin-top:10px"><button type="submit">{}</button></p>
            </form></div>"##,
            pick("No financial statements yet for this ticker", "Belum ada laporan keuangan untuk ticker ini", lang),
            pick("Upload the audited financial-statement PDF (IDX: Laporan Keuangan Tahunan; US: available automatically via SEC for known tickers, or upload a 10-K PDF) to unlock ratios, DCF, thesis and monitoring. The annual report and sustainability report are optional layers 2–3.",
                 "Unggah PDF laporan keuangan auditan (IDX: Laporan Keuangan Tahunan; US: tersedia otomatis via SEC untuk ticker yang dikenal, atau unggah PDF 10-K) untuk membuka rasio, DCF, tesis, dan pemantauan. Laporan tahunan dan keberlanjutan adalah lapis 2–3 opsional.", lang),
            esc(&info.ticker),
            market.as_str(),
            lang.as_str(),
            pick("Financial statements PDF", "PDF laporan keuangan", lang),
            pick("Annual report PDF (optional)", "PDF laporan tahunan (opsional)", lang),
            pick("Sustainability report PDF (optional)", "PDF laporan keberlanjutan (opsional)", lang),
            pick("Upload & analyse", "Unggah & analisis", lang),
        )
    } else {
        let mut rows = String::new();
        let labels: Vec<(&str, fn(&FinancialStatement) -> Option<f64>)> = vec![
            ("Revenue", |s| s.revenue),
            ("Net income", |s| s.net_income),
            ("Total assets", |s| s.total_assets),
            ("Total debt", |s| s.total_debt),
            ("FCF", |s| match (s.cfo, s.capex) {
                (Some(c), Some(k)) => Some(c - k.abs()),
                (Some(c), None) => Some(c),
                _ => None,
            }),
        ];
        for (label, f) in labels {
            rows.push_str(&format!("<tr><td>{}</td>", label));
            for s in &statements {
                rows.push_str(&format!(
                    "<td class=\"num\">{}</td>",
                    fmt_money(f(s), &s.currency)
                ));
            }
            rows.push_str("</tr>");
        }
        let yrs: String = statements
            .iter()
            .map(|s| format!("<th class=\"num\">FY{}</th>", s.fiscal_year))
            .collect();
        format!(
            r##"<table><thead><tr><th>Item</th>{}</tr></thead><tbody>{}</tbody></table>
<p class="muted">{}: ROE {} · {} {} · {} {}</p>"##,
            yrs,
            rows,
            pick("Latest ratios", "Rasio terbaru", lang),
            fmt_pct(latest_r.roe),
            fmt_pct(latest_r.net_margin),
            pick("Net margin", "Margin neto", lang),
            fmt_pct(latest_r.gross_margin),
            pick("Gross margin", "Margin kotor", lang),
        )
    };

    let news_html = if news_items.is_empty() {
        format!(r##"<p class="muted">{}</p>"##, pick("No related news fetched right now. Yahoo news feed or IDX announcements may be temporarily unavailable — figures above still work.", "Berita terkait tidak tersedia saat ini. Feed berita Yahoo atau pengumuman IDX mungkin sementara tidak terjangkau — angka di atas tetap berfungsi.", lang))
    } else {
        let mut s = String::new();
        for n in news_items.iter().take(12) {
            let tags: String = n
                .tags
                .iter()
                .map(|t| format!(r##"<span class="badge">{}</span> "##, esc(t)))
                .collect();
            let official = if n.official {
                r##"<span class="badge green">Official filing</span> "##
            } else {
                ""
            };
            s.push_str(&format!(
                r##"<div class="news-item"><a class="title" href="{}" target="_blank" rel="noopener">{}</a>
                <div class="news-meta"><span>{}</span><span>{}</span>{}{}</div>
                <div class="small">{}</div></div>"##,
                esc(&n.link),
                esc(&n.title),
                esc(&n.source),
                esc(&n.published),
                official,
                tags,
                esc(&n.summary)
            ));
        }
        s
    };

    let peers_links: String = info
        .peers
        .iter()
        .map(|p| {
            format!(
                r##"<a class="ticker" href="/stock/{p}?market={}&lang={}">{p}</a> "##,
                market.as_str(),
                lang.as_str()
            )
        })
        .collect();

    let uploaded_banner = if uploaded {
        format!(
            r##"<div class="notice" style="margin-bottom:16px">✓ {}</div>"##,
            pick(
                "PDF uploaded and extracted. Ratios below now use your filing.",
                "PDF terunggah dan terekstrak. Rasio di bawah kini memakai filing Anda.",
                lang
            )
        )
    } else {
        String::new()
    };

    let body = format!(
        r##"{uploaded_banner}
<p class="muted"><a href="/?lang={l}">{home}</a> / {market}</p>
<h1>{ticker} <span class="muted" style="font-size:16px">{name}</span></h1>
<p class="submeta"><span>{sector}</span><span>{cur}</span><a href="https://www.google.com/finance/quote/{google}" target="_blank" rel="noopener">Google Finance</a><a href="https://teknikal.id/stocks/{yf}" target="_blank" rel="noopener">Teknikal.id</a><a href="https://ihsg.midoriresearch.com/" target="_blank" rel="noopener">Midori IHSG</a></p>
<div class="stepper">
  <span class="step {s1}">{st1}</span><span class="step {s2}">{st2}</span><span class="step {s3}">{st3}</span>
</div>
<nav class="seg" aria-label="Stock sections">
  <a href="#overview">{snapshot}</a><a href="#financials">{fin_title}</a><a href="#news">{news_title}</a>
</nav>
<div class="grid stock">
  <div>
    <div class="card" id="overview"><h3>{snapshot}</h3>
      <div class="big stat-nums">{price} <span class="muted" style="font-size:14px">{cur}</span> {chg} <span class="muted small">{fetched}</span></div>
      {spark}
      {cons}
      <div class="kv" style="margin-top:12px">
        <div><div class="k">RSI(14)</div><div class="v">{rsi}</div></div>
        <div><div class="k">Signal</div><div class="v" style="font-size:14px">{signal}</div></div>
      </div>
      <p class="actions">
        <a class="btn" href="/report/{ticker}?market={market}&lang={l}">{dl_report}</a>
        <a class="btn secondary" href="/model/{ticker}?market={market}">{dl_model}</a>
        <a class="btn secondary" href="/comps?market={market}&tickers={ticker},{peers_csv}&lang={l}">{open_comps}</a>
      </p>
      <p class="muted">{peers_label} {peers_links}</p>
    </div>
    <h2 id="financials">{fin_title}</h2>
    {fin}
  </div>
  <aside id="news">
    <div class="card"><h3>{news_title} <span class="badge">{news_count}</span></h3>{news}</div>
  </aside>
</div>"##,
        uploaded_banner = uploaded_banner,
        l = lang.as_str(),
        home = pick("Home", "Beranda", lang),
        market = market.as_str(),
        ticker = esc(&info.ticker),
        name = esc(&info.name),
        sector = esc(&info.sector),
        cur = cur,
        google = esc(&info.google_symbol),
        yf = esc(&info.yahoo_symbol),
        s1 = if statements.is_empty() {
            "todo"
        } else {
            "done"
        },
        st1 = pick("1 Financial baseline", "1 Baseline keuangan", lang),
        s2 = "todo",
        st2 = pick(
            "2 Annual report — why it moved",
            "2 Laporan tahunan — penyebab perubahan",
            lang
        ),
        s3 = "todo",
        st3 = pick("3 ESG stress test", "3 Uji stres ESG", lang),
        snapshot = pick(
            "Snapshot & valuation multiples",
            "Ringkasan & multiple valuasi",
            lang
        ),
        price = price_s,
        chg = pct_html(quote.as_ref().and_then(|q| q.change_pct)),
        fetched = quote
            .as_ref()
            .map(|q| esc(&q.fetched_at))
            .unwrap_or_default(),
        spark = match &quote {
            Some(qv) => sparkline_labeled(
                &qv.closes,
                560.0,
                110.0,
                qv.price.map(|p| format!("{p:.0}")),
            ),
            None => String::new(),
        },
        cons = cons_html,
        rsi = fmt_num(tech.rsi14, 0),
        signal = esc(if tech.signal.is_empty() {
            "n/a"
        } else {
            &tech.signal
        }),
        dl_report = pick("Download report (.md)", "Unduh laporan (.md)", lang),
        dl_model = pick(
            "Download Excel model (.xlsx)",
            "Unduh model Excel (.xlsx)",
            lang
        ),
        open_comps = pick("Compare with peers", "Bandingkan dengan peer", lang),
        peers_csv = info.peers.join(","),
        peers_label = pick("Peers:", "Peer:", lang),
        peers_links = peers_links,
        fin_title = pick("Financials & ratios", "Keuangan & rasio", lang),
        fin = fin_html,
        news_title = pick("Related news", "Berita terkait", lang),
        news = news_html,
        news_count = news_items.len(),
    );
    Html(page(&info.ticker, lang, &body))
}

async fn comps_page(State(state): State<Arc<AppState>>, Query(q): Query<Q>) -> Html<String> {
    let lang = lang_of(&q);
    let tickers_raw = q
        .tickers
        .clone()
        .unwrap_or_else(|| "BBCA,BBRI,BMRI,BBNI".to_string());
    let market = q
        .market
        .as_ref()
        .map(|m| {
            if m.trim().to_uppercase() == "US" {
                Market::Us
            } else {
                Market::Idx
            }
        })
        .unwrap_or(Market::Idx);
    let list: Vec<String> = tickers_raw
        .split(',')
        .map(|s| s.trim().to_uppercase())
        .filter(|s| !s.is_empty())
        .take(12)
        .collect();

    let mut futs = Vec::new();
    for t in list.clone() {
        let state_db = state.clone();
        futs.push(async move {
            let info =
                lookup(&t, Some(market)).unwrap_or_else(|| crate::tickers::generic(&t, market));
            let quote = crate::yahoo::fetch_quote(&info.yahoo_symbol).await.ok();
            let cons = crate::yahoo::fetch_consensus(&info.yahoo_symbol).await.ok();
            let mut roe = None;
            let mut margin = None;
            let mut growth = None;
            if let Ok(stmts) = state_db.db.get_statements(&info.ticker, market) {
                if let Some(last) = stmts.last() {
                    let prev = stmts.get(stmts.len().saturating_sub(2));
                    let r = crate::ratios::compute(last, prev);
                    roe = r.roe;
                    margin = r.net_margin;
                    growth = r.revenue_growth;
                }
            }
            if market == Market::Us && roe.is_none() {
                let cik = info.cik.clone();
                if let Some(cik) = cik {
                    if let Ok(stmts) = crate::sec::fetch_statements(&info.ticker, &cik).await {
                        if let Some(last) = stmts.last() {
                            let prev = stmts.get(stmts.len().saturating_sub(2));
                            let r = crate::ratios::compute(last, prev);
                            roe = r.roe;
                            margin = r.net_margin;
                            growth = r.revenue_growth;
                        }
                    }
                }
            }
            (info, quote, cons, roe, margin, growth)
        });
    }
    let results = futures_util::future::join_all(futs).await;
    let mut rows_html = String::new();
    let mut peers: Vec<PeerRow> = Vec::new();
    for (info, quote, cons, roe, margin, growth) in &results {
        let pr = PeerRow {
            ticker: info.ticker.clone(),
            name: info.name.clone(),
            price: quote.as_ref().and_then(|x| x.price),
            pe: cons.as_ref().and_then(|c| c.trailing_pe.or(c.forward_pe)),
            pbv: cons.as_ref().and_then(|c| c.pbv),
            ev_ebitda: cons.as_ref().and_then(|c| c.ev_ebitda),
            dividend_yield: cons.as_ref().and_then(|c| c.dividend_yield),
            roe: *roe,
            net_margin: *margin,
            revenue_growth: *growth,
            ..Default::default()
        };
        peers.push(pr.clone());
        rows_html.push_str(&format!(
            r##"<tr><td><a class="ticker" href="/stock/{}?market={}&lang={}">{}</a> <span class="muted">{}</span></td>
            <td class="num">{}</td><td class="num">{}</td><td class="num">{}</td><td class="num">{}</td><td class="num">{}</td><td class="num">{}</td><td class="num">{}</td><td class="num">{}</td></tr>"##,
            info.ticker,
            market.as_str(),
            lang.as_str(),
            info.ticker,
            esc(&info.name),
            fmt_num(pr.price, 2),
            fmt_num(pr.pe, 2),
            fmt_num(pr.pbv, 2),
            fmt_num(pr.ev_ebitda, 2),
            fmt_pct(pr.dividend_yield),
            fmt_pct(pr.roe),
            fmt_pct(pr.net_margin),
            fmt_pct(pr.revenue_growth),
        ));
    }
    let med = |get: &dyn Fn(&PeerRow) -> Option<f64>| -> Option<f64> {
        let mut v: Vec<f64> = peers
            .iter()
            .filter_map(get)
            .filter(|x| x.is_finite())
            .collect();
        if v.is_empty() {
            return None;
        }
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        Some(v[v.len() / 2])
    };
    rows_html.push_str(&format!(
        r##"<tr style="font-weight:800"><td>{}</td><td class="num">—</td><td class="num">{}</td><td class="num">{}</td><td class="num">{}</td><td class="num">{}</td><td class="num">{}</td><td class="num">{}</td><td class="num">{}</td></tr>"##,
        pick("Peer median", "Median peer", lang),
        fmt_num(med(&|p| p.pe), 2),
        fmt_num(med(&|p| p.pbv), 2),
        fmt_num(med(&|p| p.ev_ebitda), 2),
        fmt_pct(med(&|p| p.dividend_yield)),
        fmt_pct(med(&|p| p.roe)),
        fmt_pct(med(&|p| p.net_margin)),
        fmt_pct(med(&|p| p.revenue_growth)),
    ));

    let body = format!(
        r##"<h1>{}</h1>
<p class="sub">{}</p>
<form method="get" action="/comps" class="card" style="margin:16px 0">
  <div class="form-grid">
    <div class="field"><label>{}</label><input name="tickers" value="{}"></div>
    <div class="field"><label>{}</label><select name="market"><option value="IDX">IDX (Indonesia)</option><option value="US">US</option></selectcredit></div>
    <div class="field"><label>{}</label><select name="lang"><option value="en">English</option><option value="id">Bahasa</option><option value="bilingual">EN + ID</option></select></div>
  </div>
  <p style="margin-top:10px"><button type="submit">{}</button></p>
</form>
<table><thead><tr><th>{}</th><th class="num">Price</th><th class="num">P/E</th><th class="num">PBV</th><th class="num">EV/EBITDA</th><th class="num">Div%</th><th class="num">ROE</th><th class="num">Net margin</th><th class="num">Rev growth</th></tr></thead>
<tbody>{}</tbody></table>
<p class="muted">{}</p>"##,
        pick("Snapshot comps — multi-asset dashboard", "Snapshot comps — dashboard multi-aset", lang),
        pick("Valuation multiples, growth and margins for several stocks in one view. Click a ticker for its full workspace and related news. Multiples: Yahoo; ROE/margins: filing-derived when available.", "Multiple valuasi, pertumbuhan, dan margin beberapa saham dalam satu tampilan. Klik ticker untuk workspace lengkap dan berita terkait. Multiple: Yahoo; ROE/margin: dari filing bila tersedia.", lang),
        pick("Tickers (comma-separated, max 12)", "Ticker (pisahkan koma, maks 12)", lang),
        esc(&tickers_raw),
        pick("Market", "Pasar", lang),
        pick("Language", "Bahasa", lang),
        pick("Compare", "Bandingkan", lang),
        pick("Ticker", "Ticker", lang),
        rows_html,
        pick("Grouped by market/currency — no cross-currency averaging. Median row is the peer benchmark.", "Dikelompokkan per pasar/mata uang — tanpa rata-rata lintas mata uang. Baris median adalah benchmark peer.", lang),
    );
    // fix select typo guard (defensive string replace not needed; template is literal)
    Html(page(
        "Comps",
        lang,
        &body.replace("</selectcredit>", "</select>"),
    ))
}

async fn settings_page(State(state): State<Arc<AppState>>, Query(q): Query<Q>) -> Html<String> {
    let lang = lang_of(&q);
    let s = state.settings.read().unwrap().clone();
    let key_status = s
        .resolved_key()
        .map(|k| mask_key(&k))
        .unwrap_or_else(|| "(not set)".to_string());
    let banner = if q.saved.is_some() {
        format!(
            r##"<div class="notice">{}</div>"##,
            pick(
                "Settings saved for this session (and .env if you ticked remember).",
                "Pengaturan tersimpan untuk sesi ini (dan .env bila Anda centang ingat).",
                lang
            )
        )
    } else if let Some(t) = &q.test {
        format!(r##"<div class="notice">{}</div>"##, esc(t))
    } else if let Some(e) = &q.err {
        format!(r##"<div class="notice warn">{}</div>"##, esc(e))
    } else {
        String::new()
    };
    let opts = [
        "gemini",
        "openai",
        "anthropic",
        "openrouter",
        "ollama",
        "custom",
    ]
    .iter()
    .map(|p| {
        let sel = if s.provider.as_str() == *p {
            " selected"
        } else {
            ""
        };
        format!(r##"<option value="{p}"{sel}>{p}</option>"##)
    })
    .collect::<String>();
    let body = format!(
        r##"<h1>{}</h1>{banner}
<p class="sub">{}</p>
<form method="post" action="/settings/save" class="card">
 <input type="hidden" name="lang" value="{}">
 <div class="form-grid">
  <div class="field"><label>{}</label><select name="provider">{opts}</select>
    <div class="hint">{}: <a href="{}" target="_blank" rel="noopener">{}</a></div></div>
  <div class="field"><label>{}</label><input name="model" value="{}">
    <div class="hint">{}</div></div>
  <div class="field"><label>{}</label><input name="base_url" value="{}" placeholder="https://api.openai.com/v1">
    <div class="hint">{}</div></div>
  <div class="field"><label>{}</label><input name="api_key" type="password" autocomplete="off" placeholder="{}">
    <div class="hint">{}: {}</div></div>
  <div class="field"><label>{}</label><select name="search_provider">
      <option value="llm-native">LLM-native / none</option><option value="tavily">Tavily</option><option value="brave">Brave Search</option></select>
    <div class="hint">{}</div></div>
  <div class="field"><label>{}</label><input name="search_key" type="password" autocomplete="off" placeholder="{}"></div>
 </div>
 <label class="small" style="display:block;margin-top:10px"><input type="checkbox" name="remember" value="1"> {}</label>
 <p style="margin-top:12px;display:flex;gap:10px;flex-wrap:wrap">
   <button type="submit">{}</button>
   <button class="secondary" type="submit" formaction="/settings/test">{}</button>
 </p>
</form>
<div class="notice" style="margin-top:16px"><strong>{}</strong><br>{}</div>"##,
        pick("Settings — API keys (BYOK)", "Pengaturan — Kunci API (BYOK)", lang),
        pick("Bring your own key: paste a Gemini, OpenAI, Claude, OpenRouter or local-model key. It is used only to call that provider from this machine, shown masked, and never committed to git. You can also set env vars (GEMINI_API_KEY, OPENAI_API_KEY, ANTHROPIC_API_KEY…) or use `idxresearch config`.",
             "Bawa kunci Anda sendiri: tempel kunci Gemini, OpenAI, Claude, OpenRouter, atau model lokal. Kunci hanya dipakai untuk memanggil provider tersebut dari mesin ini, ditampilkan tersamarkan, dan tidak pernah masuk ke git. Anda juga dapat memakai variabel lingkungan atau perintah `idxresearch config`.", lang),
        lang.as_str(),
        pick("LLM provider", "Provider LLM", lang),
        pick("Get a key", "Dapatkan kunci", lang),
        s.provider.key_help_url(),
        s.provider.key_help_url(),
        pick("Model", "Model", lang),
        esc(&s.model),
        pick("Fast defaults are pre-filled; edit for larger/quality models.", "Default cepat sudah terisi; ubah untuk model yang lebih besar/berkualitas.", lang),
        pick("Base URL (advanced / local)", "Base URL (lanjutan / lokal)", lang),
        esc(&s.base_url),
        pick("Only for OpenRouter/Ollama/custom endpoints. Leave blank for defaults.", "Hanya untuk endpoint OpenRouter/Ollama/kustom. Kosongkan untuk default.", lang),
        pick("API key", "Kunci API", lang),
        pick("Leave blank to keep env/.env key", "Kosongkan untuk memakai kunci env/.env", lang),
        pick("Current", "Saat ini", lang),
        key_status,
        pick("Live search provider (optional)", "Provider pencarian langsung (opsional)", lang),
        pick("Powers recent news/catalyst search. Yahoo + IDX announcements work without it.", "Menghidupkan pencarian berita/katalis terbaru. Yahoo + pengumuman IDX tetap berfungsi tanpa ini.", lang),
        pick("Search API key", "Kunci API pencarian", lang),
        pick("Paste Tavily/Brave key (optional)", "Tempel kunci Tavily/Brave (opsional)", lang),
        pick("Remember on this device (writes .env, gitignored)", "Ingat di perangkat ini (menulis .env, diabaikan git)", lang),
        pick("Save settings", "Simpan pengaturan", lang),
        pick("Test connection", "Uji koneksi", lang),
        pick("How keys are resolved:", "Urutan resolusi kunci:", lang),
        pick("Settings page (this session) → environment variable → .env file. Test with a tiny prompt; cost is negligible.", "Halaman pengaturan (sesi ini) → variabel lingkungan → berkas .env. Uji memakai prompt kecil; biayanya sangat kecil.", lang),
    );
    Html(page("Settings", lang, &body))
}

fn settings_from_form(form: &HashMap<String, String>, base: &Settings) -> Settings {
    let mut s = base.clone();
    if let Some(p) = form.get("provider") {
        s.provider = LlmProvider::parse(p);
        if form
            .get("model")
            .map(|m| m.trim().is_empty())
            .unwrap_or(true)
        {
            s.model = s.provider.default_model().to_string();
        }
    }
    if let Some(m) = form.get("model") {
        if !m.trim().is_empty() {
            s.model = m.trim().to_string();
        }
    }
    if let Some(b) = form.get("base_url") {
        s.base_url = b.trim().to_string();
    }
    if let Some(k) = form.get("api_key") {
        if !k.trim().is_empty() {
            s.api_key = Some(k.trim().to_string());
        }
    }
    if let Some(sp) = form.get("search_provider") {
        s.search_provider = sp.clone();
    }
    if let Some(k) = form.get("search_key") {
        if !k.trim().is_empty() {
            s.search_api_key = Some(k.trim().to_string());
        }
    }
    s
}

async fn settings_save(
    State(state): State<Arc<AppState>>,
    axum::Form(form): axum::Form<HashMap<String, String>>,
) -> Redirect {
    let lang = form.get("lang").cloned().unwrap_or_else(|| "en".into());
    let mut s = state.settings.write().unwrap();
    let new = settings_from_form(&form, &s);
    *s = new.clone();
    if form.contains_key("remember") {
        let key_name = new
            .provider
            .key_env_names()
            .first()
            .copied()
            .unwrap_or("IDXRESEARCH_API_KEY");
        if let Some(k) = &new.api_key {
            let _ = crate::config::write_dotenv_key(key_name, k);
        }
        let _ = crate::config::write_dotenv_key("IDXRESEARCH_LLM_PROVIDER", new.provider.as_str());
        let _ = crate::config::write_dotenv_key("IDXRESEARCH_LLM_MODEL", &new.model);
    }
    Redirect::to(&format!("/settings?lang={}&saved=1", lang))
}

async fn settings_test(
    State(state): State<Arc<AppState>>,
    axum::Form(form): axum::Form<HashMap<String, String>>,
) -> Redirect {
    let lang = form.get("lang").cloned().unwrap_or_else(|| "en".into());
    let base = state.settings.read().unwrap().clone();
    let s = settings_from_form(&form, &base);
    match crate::llm::test_connection(&s).await {
        Ok(msg) => Redirect::to(&format!(
            "/settings?lang={}&test={}",
            lang,
            percent_encoding::utf8_percent_encode(&msg, percent_encoding::NON_ALPHANUMERIC)
        )),
        Err(e) => Redirect::to(&format!(
            "/settings?lang={}&err={}",
            lang,
            percent_encoding::utf8_percent_encode(
                &format!("Connection failed: {e}"),
                percent_encoding::NON_ALPHANUMERIC
            )
        )),
    }
}

fn sanitize_filename(name: &str, fallback: &str) -> String {
    let base = std::path::Path::new(name)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(fallback);
    let cleaned: String = base
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || "._-".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        fallback.to_string()
    } else {
        cleaned
    }
}

async fn upload(State(state): State<Arc<AppState>>, mut multipart: Multipart) -> Redirect {
    let mut ticker = "BBCA".to_string();
    let mut market_s = "IDX".to_string();
    let mut lang_s = "en".to_string();
    let mut saved_files: HashMap<String, std::path::PathBuf> = HashMap::new();
    while let Ok(Some(field)) = multipart.next_field().await {
        let name = field.name().unwrap_or("").to_string();
        if name == "financial" || name == "annual" || name == "esg" {
            if let Some(fname) = field.file_name().map(|s| s.to_string()) {
                if !fname.is_empty() {
                    let bytes = field.bytes().await.unwrap_or_default();
                    if !bytes.is_empty() {
                        let dir = std::path::PathBuf::from(format!(
                            "data/uploads/{}",
                            ticker.to_uppercase()
                        ));
                        let _ = std::fs::create_dir_all(&dir);
                        let path = dir.join(sanitize_filename(&fname, &format!("{}.pdf", name)));
                        if std::fs::write(&path, &bytes).is_ok() {
                            saved_files.insert(name.clone(), path);
                        }
                    }
                }
            }
        } else {
            if let Ok(text) = field.text().await {
                match name.as_str() {
                    "ticker" => ticker = text,
                    "market" => market_s = text,
                    "lang" => lang_s = text,
                    _ => {}
                }
            }
        }
    }
    let market = if market_s.trim().to_uppercase() == "US" {
        Market::Us
    } else {
        Market::Idx
    };
    let settings = state.settings.read().unwrap().clone();
    let req = crate::analysis::AnalysisRequest {
        ticker: ticker.clone(),
        market: Some(market),
        lang: Lang::parse(&lang_s),
        pdf: saved_files.get("financial").cloned(),
        annual_pdf: saved_files.get("annual").cloned(),
        esg_pdf: saved_files.get("esg").cloned(),
        use_llm: false,
        ..Default::default()
    };
    match crate::analysis::analyze(&state.db, &settings, &req).await {
        Ok(_) => Redirect::to(&format!(
            "/stock/{}?market={}&lang={}&saved=1",
            ticker.to_uppercase(),
            market.as_str(),
            lang_s
        )),
        Err(e) => Redirect::to(&format!(
            "/stock/{}?market={}&lang={}&err={}",
            ticker.to_uppercase(),
            market.as_str(),
            lang_s,
            percent_encoding::utf8_percent_encode(
                &e.to_string(),
                percent_encoding::NON_ALPHANUMERIC
            )
        )),
    }
}

async fn report_dl(
    State(state): State<Arc<AppState>>,
    AxPath(ticker): AxPath<String>,
    Query(q): Query<Q>,
) -> Response {
    let lang = lang_of(&q);
    let market = market_of(&q, &ticker);
    let settings = state.settings.read().unwrap().clone();
    let req = crate::analysis::AnalysisRequest {
        ticker: ticker.clone(),
        market: Some(market),
        lang,
        use_llm: settings.has_key(),
        ..Default::default()
    };
    match crate::analysis::analyze(&state.db, &settings, &req).await {
        Ok(a) => {
            let md = crate::analysis::render_markdown(&a, lang);
            let mut headers = HeaderMap::new();
            headers.insert(
                header::CONTENT_DISPOSITION,
                format!(
                    "attachment; filename=\"report_{}_{}.md\"",
                    a.info.ticker, a.latest.fiscal_year
                )
                .parse()
                .unwrap(),
            );
            (StatusCode::OK, headers, md).into_response()
        }
        Err(e) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            format!("Analysis failed: {e}"),
        )
            .into_response(),
    }
}

async fn model_dl(
    State(state): State<Arc<AppState>>,
    AxPath(ticker): AxPath<String>,
    Query(q): Query<Q>,
) -> Response {
    let market = market_of(&q, &ticker);
    let settings = state.settings.read().unwrap().clone();
    let req = crate::analysis::AnalysisRequest {
        ticker: ticker.clone(),
        market: Some(market),
        lang: Lang::En,
        use_llm: false,
        ..Default::default()
    };
    match crate::analysis::analyze(&state.db, &settings, &req).await {
        Ok(a) => {
            let _ = std::fs::create_dir_all("outputs");
            let path = format!(
                "outputs/model_{}_{}.xlsx",
                a.info.ticker, a.latest.fiscal_year
            );
            match crate::excel::write_model(
                &path,
                &a.info.ticker,
                &a.statements,
                &a.ratios,
                Some(&a.valuation),
                Some(&a.assumptions),
            ) {
                Ok(_) => match std::fs::read(&path) {
                    Ok(bytes) => {
                        let mut headers = HeaderMap::new();
                        headers.insert(
                            header::CONTENT_TYPE,
                            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
                                .parse()
                                .unwrap(),
                        );
                        headers.insert(
                            header::CONTENT_DISPOSITION,
                            format!(
                                "attachment; filename=\"model_{}_{}.xlsx\"",
                                a.info.ticker, a.latest.fiscal_year
                            )
                            .parse()
                            .unwrap(),
                        );
                        (StatusCode::OK, headers, bytes).into_response()
                    }
                    Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
                },
                Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
            }
        }
        Err(e) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            format!("Analysis failed: {e}"),
        )
            .into_response(),
    }
}

async fn health() -> impl IntoResponse {
    axum::Json(serde_json::json!({"ok": true, "service": "idxresearch"}))
}

async fn style_route() -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "text/css")], CSS)
}

async fn font_route(AxPath(file): AxPath<String>) -> Response {
    let bytes: &[u8] = match file.as_str() {
        "plex-sans-var.woff2" => FONT_SANS,
        "plex-mono-500.woff2" => FONT_MONO_500,
        "plex-mono-600.woff2" => FONT_MONO_600,
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    ([(header::CONTENT_TYPE, "font/woff2")], bytes).into_response()
}

pub async fn serve(
    db: Db,
    settings: Settings,
    host: String,
    port: u16,
    open_browser: bool,
) -> Result<()> {
    let state = Arc::new(AppState {
        db,
        settings: std::sync::RwLock::new(settings),
    });
    let app = Router::new()
        .route("/", get(home))
        .route("/stock/{ticker}", get(stock_page))
        .route("/comps", get(comps_page))
        .route("/settings", get(settings_page))
        .route("/settings/save", post(settings_save))
        .route("/settings/test", post(settings_test))
        .route("/upload", post(upload))
        .route("/report/{ticker}", get(report_dl))
        .route("/model/{ticker}", get(model_dl))
        .route("/health", get(health))
        .route("/style.css", get(style_route))
        .route("/fonts/{file}", get(font_route))
        .with_state(state);

    let addr = format!("{}:{}", host, port);
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    let url = format!("http://{}/", addr);
    println!("IDX Equity Research dashboard: {}", url);
    println!("Local only by default (127.0.0.1). Press Ctrl+C to stop.");
    if open_browser {
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(400)).await;
            open_url(&url);
        });
    }
    axum::serve(listener, app)
        .await
        .map_err(|e| anyhow::anyhow!("server error: {e}"))?;
    Ok(())
}

fn open_url(url: &str) {
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("cmd")
            .args(["/C", "start", "", url])
            .spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(url).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    }
}
