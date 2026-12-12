use crate::config::{mask_key, LlmProvider, Settings};
use crate::db::Db;
use crate::models::*;
use crate::tickers::{liquid_idx, lookup, TickerInfo};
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
const FONT_INTER: &[u8] = include_bytes!("../assets/fonts/inter-var.woff2");
const FONT_SANS: &[u8] = include_bytes!("../assets/fonts/plex-sans-var.woff2");
const FONT_MONO_400: &[u8] = include_bytes!("../assets/fonts/plex-mono-400.woff2");
const FONT_MONO_500: &[u8] = include_bytes!("../assets/fonts/plex-mono-500.woff2");
const FONT_MONO_600: &[u8] = include_bytes!("../assets/fonts/plex-mono-600.woff2");

pub struct AppState {
    pub db: Db,
    pub settings: std::sync::RwLock<Settings>,
    pub jobs: std::sync::Mutex<std::collections::HashMap<String, Job>>,
}

#[derive(Clone)]
pub struct Job {
    pub stage: String,
    pub pct: u8,
    pub done: bool,
    pub error: Option<String>,
    pub note: Option<String>,
    pub updated: std::time::Instant,
}

fn new_job(state: &AppState) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let id = format!("{}-{}", chrono::Utc::now().timestamp_millis(), n);
    if let Ok(mut map) = state.jobs.lock() {
        map.retain(|_, j| j.updated.elapsed() < std::time::Duration::from_secs(600));
        map.insert(
            id.clone(),
            Job {
                stage: "Starting…".to_string(),
                pct: 5,
                done: false,
                error: None,
                note: None,
                updated: std::time::Instant::now(),
            },
        );
    }
    id
}

fn job_set(state: &AppState, id: &str, stage: &str, pct: u8) {
    if let Ok(mut map) = state.jobs.lock() {
        if let Some(j) = map.get_mut(id) {
            j.stage = stage.to_string();
            j.pct = pct;
            j.updated = std::time::Instant::now();
        }
    }
}

fn job_set_note(state: &AppState, id: &str, note: &str) {
    if let Ok(mut map) = state.jobs.lock() {
        if let Some(j) = map.get_mut(id) {
            j.note = Some(note.to_string());
            j.updated = std::time::Instant::now();
        }
    }
}

fn job_finish(state: &AppState, id: &str, error: Option<String>) {
    if let Ok(mut map) = state.jobs.lock() {
        if let Some(j) = map.get_mut(id) {
            j.done = true;
            j.pct = 100;
            j.stage = if error.is_some() {
                "Failed".to_string()
            } else {
                "Done".to_string()
            };
            j.error = error;
            j.updated = std::time::Instant::now();
        }
    }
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
    pub years: Option<String>,
    pub tf: Option<String>,
    pub cmode: Option<String>,
    pub scale: Option<String>,
    pub sma: Option<String>,
    pub qa: Option<String>,
    pub job: Option<String>,
    pub saved: Option<String>,
    pub warn: Option<String>,
    pub test: Option<String>,
    pub err: Option<String>,
}

fn lang_of(q: &Q) -> Lang {
    Lang::parse(q.lang.as_deref().unwrap_or("en"))
}
fn market_of(q: &Q, ticker: &str) -> Market {
    if let Some(m) = &q.market {
        let up = m.trim().to_uppercase();
        if up == "AUTO" {
            return lookup(ticker, None)
                .map(|i| i.market)
                .unwrap_or(Market::Idx);
        }
        return if up == "US" { Market::Us } else { Market::Idx };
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
    let is_stock = !matches!(title, "Market" | "Comps" | "Settings");
    let act_stock = if is_stock { " active" } else { "" };
    let act_market = if title == "Market" { " active" } else { "" };
    let act_comps = if title == "Comps" { " active" } else { "" };
    let act_settings = if title == "Settings" { " active" } else { "" };
    let layer1_href = if is_stock {
        "#financials".to_string()
    } else {
        format!("/stock/BBCA?market=IDX&lang={}#financials", lang_s)
    };
    let layer2_href = if is_stock {
        "#layer2".to_string()
    } else {
        format!("/stock/BBCA?market=IDX&lang={}#layer2", lang_s)
    };
    let layer3_href = if is_stock {
        "#layer3".to_string()
    } else {
        format!("/stock/BBCA?market=IDX&lang={}#layer3", lang_s)
    };
    let watch_href = if is_stock {
        "#watchlist".to_string()
    } else {
        "/#watchlist".to_string()
    };
    let ai_href = if is_stock {
        "#ai-assistant".to_string()
    } else {
        "/#ai-assistant".to_string()
    };
    let crumb = match title {
        "Market" => "Market / IDX".to_string(),
        "Comps" => "Research / Comps".to_string(),
        "Settings" => "System / Settings".to_string(),
        t => format!("Stock / {}", esc(t)),
    };
    let h1text = match title {
        "Market" => "Market overview".to_string(),
        "Comps" => "Comps dashboard".to_string(),
        "Settings" => "Settings and API keys".to_string(),
        t => format!("{} workspace", esc(t)),
    };
    let lang_en_cls = if lang == Lang::En { " active" } else { "" };
    let lang_id_cls = if lang == Lang::Id { " active" } else { "" };
    let lang_bi_cls = if lang == Lang::Bilingual {
        " active"
    } else {
        ""
    };
    let skip_text = match lang {
        Lang::Id => "Lewati ke konten utama",
        _ => "Skip to main content",
    };
    format!(
        r##"<!DOCTYPE html>
<html lang="{lang_attr}">
<head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><meta http-equiv="Cache-Control" content="no-cache, no-store, must-revalidate"><meta http-equiv="Pragma" content="no-cache"><meta http-equiv="Expires" content="0">
<title>IDX Equity Research — {h1text}</title>
<style>{CSS}</style></head>
<body>
<a class="skip-link" href="#main-content">{skip_text}</a>
<div id="sidebar-backdrop" class="sidebar-backdrop" aria-hidden="true"></div>
<div class="app-shell">
<aside id="sidebar" class="sidebar" aria-label="Workspace navigation">
  <div class="sidebar-head">
    <a href="/?lang={lang_s}" class="brand">
      <svg class="brand-icon" width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true"><path d="M12 2L22 12L12 22L2 12Z"/><path d="M12 7L17 12L12 17L7 12Z" fill="currentColor"/></svg>
      <span>IDX Research</span>
    </a>
    <button type="button" id="sidebarCloseBtn" class="btn btn-icon sidebar-close-btn" aria-label="Close navigation"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true"><path d="M18 6L6 18M6 6l12 12"/></svg></button>
  </div>
  <div class="sidebar-search">
    <form id="sidebarSearchForm" class="search-box" onsubmit="event.preventDefault();var v=document.getElementById('sq').value.trim().toUpperCase();if(v)location.href='/stock/'+v+'?lang={lang_s}'">
      <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true"><circle cx="11" cy="11" r="7"/><path d="M21 21l-4.35-4.35"/></svg>
      <input id="sq" type="search" placeholder="Search ticker..." autocomplete="off" aria-label="Search ticker">
      <span class="kbd-hint">Ctrl+K</span>
    </form>
  </div>
  <nav class="sidebar-nav" aria-label="Primary sections">
    <div class="nav-group">
      <div class="nav-group-title">Workspace</div>
      <a class="nav-item{act_stock}" href="/stock/BBCA?market=IDX&amp;lang={lang_s}" aria-current="{act_stock}"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true"><path d="M3 3v18h18"/><path d="M7 14l4-4 4 3 5-6"/></svg><span>Stock workspace</span></a>
      <a class="nav-item{act_market}" href="/?lang={lang_s}" aria-current="{act_market}"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true"><rect x="3" y="3" width="7" height="7"/><rect x="14" y="3" width="7" height="7"/><rect x="3" y="14" width="7" height="7"/><rect x="14" y="14" width="7" height="7"/></svg><span>Market overview</span></a>
      <a class="nav-item{act_comps}" href="/comps?market=IDX&amp;tickers=BBCA,BBRI,BMRI,BBNI&amp;lang={lang_s}" aria-current="{act_comps}"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true"><path d="M4 6h16M4 12h16M4 18h10"/></svg><span>Comps dashboard</span></a>
    </div>
    <div class="nav-group">
      <div class="nav-group-title">Research layers</div>
      <a class="nav-item" href="{layer1_href}"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true"><path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"/><path d="M14 2v6h6"/></svg><span>1. Financial baseline</span></a>
      <a class="nav-item" href="{layer2_href}"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true"><path d="M4 19.5A2.5 2.5 0 0 1 6.5 17H20"/><path d="M6.5 2H20v20H6.5A2.5 2.5 0 0 1 4 19.5v-15A2.5 2.5 0 0 1 6.5 2z"/></svg><span>2. Annual reports</span></a>
      <a class="nav-item" href="{layer3_href}"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true"><path d="M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10z"/></svg><span>3. ESG stress test</span></a>
    </div>
    <div class="nav-group">
      <div class="nav-group-title">Tools</div>
      <a class="nav-item" href="/comps?market=IDX&amp;tickers=BBCA,BBRI,BMRI,ICBP&amp;lang={lang_s}"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true"><path d="M21 12V7H5a2 2 0 0 1 0-4h14v4"/><path d="M3 5v14a2 2 0 0 0 2 2h16v-5"/><path d="M18 12a2 2 0 0 0 0 4h4v-4Z"/></svg><span>Portfolio</span></a>
      <a class="nav-item" href="{watch_href}"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true"><path d="M19 21l-7-5-7 5V5a2 2 0 0 1 2-2h10a2 2 0 0 1 2 2z"/></svg><span>Watchlist</span></a>
      <a class="nav-item" href="{ai_href}"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true"><path d="M12 3l1.9 5.1L19 10l-5.1 1.9L12 17l-1.9-5.1L5 10l5.1-1.9z"/><path d="M19 15l.8 2.2L22 18l-2.2.8L19 21l-.8-2.2L16 18l2.2-.8z"/></svg><span>AI assistant</span></a>
    </div>
    <div class="nav-group">
      <div class="nav-group-title">System</div>
      <a class="nav-item{act_settings}" href="/settings?lang={lang_s}" aria-current="{act_settings}"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true"><circle cx="12" cy="12" r="3"/><path d="M12 2v3M12 19v3M2 12h3M19 12h3M4.9 4.9l2.1 2.1M17 17l2.1 2.1M19.1 4.9L17 7M7 17l-2.1 2.1"/></svg><span>Settings and API keys</span></a>
    </div>
  </nav>
  <div class="sidebar-footer">
    <div class="sidecard">
      <div class="sidecard-title">Your keys stay here</div>
      <p class="sidecard-text">API keys and filings never leave this computer.<br>UI build v2.2 terminal</p>
      <a class="btn sidebtn" href="/settings?lang={lang_s}">Open API settings</a>
    </div>
  </div>
</aside>
<div class="main-col">
<header class="topbar">
  <div class="topbar-left">
    <button type="button" id="mobileMenuBtn" class="btn btn-icon mobile-menu-btn" aria-label="Open navigation"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true"><path d="M3 6h18M3 12h18M3 18h18"/></svg></button>
    <div class="title-block">
      <div class="breadcrumb">{crumb}</div>
      <h1>{h1text}</h1>
    </div>
  </div>
  <div class="topbar-right">
    <form id="topbarJumpForm" class="jump-form" onsubmit="event.preventDefault();var v=document.getElementById('q').value.trim().toUpperCase();if(v)location.href='/stock/'+v+'?lang={lang_s}'">
      <input id="q" type="search" placeholder="Ticker e.g. BBCA, AAPL" autocomplete="off" aria-label="Jump to ticker">
      <button type="submit" class="btn btn-primary">Open</button>
    </form>
    <div class="segmented" role="group" aria-label="Language selector">
      <button type="button" class="seg-btn lang-btn{lang_en_cls}" data-lang="en" aria-pressed="{lang_en_cls}">EN</button>
      <button type="button" class="seg-btn lang-btn{lang_id_cls}" data-lang="id" aria-pressed="{lang_id_cls}">ID</button>
      <button type="button" class="seg-btn lang-btn{lang_bi_cls}" data-lang="bilingual" aria-pressed="{lang_bi_cls}">EN + ID</button>
    </div>
    <div class="accentpicker" role="group" aria-label="Accent theme">
      <button type="button" class="accent-dot" data-accent="emerald" style="--dot:#1fbf8f" aria-label="Emerald accent" title="Emerald"></button>
      <button type="button" class="accent-dot" data-accent="violet" style="--dot:#a78bfa" aria-label="Violet accent" title="Violet"></button>
      <button type="button" class="accent-dot" data-accent="ocean" style="--dot:#38bdf8" aria-label="Ocean accent" title="Ocean"></button>
      <button type="button" class="accent-dot" data-accent="amber" style="--dot:#f5b83d" aria-label="Amber accent" title="Amber"></button>
      <button type="button" class="accent-dot" data-accent="rose" style="--dot:#fb7185" aria-label="Rose accent" title="Rose"></button>
      <button type="button" class="accent-dot" data-accent="mono" style="--dot:linear-gradient(90deg,#141414 50%,#f5f5f5 50%)" aria-label="Black and white accent" title="Black &amp; White"></button>
    </div>
    <button type="button" id="themeBtn" class="btn btn-icon" aria-label="Toggle theme"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="M12 3v18a9 9 0 0 0 0-18z" fill="currentColor"/></svg></button>
  </div>
</header>
<main id="main-content" class="content wrap">{body}</main>
<footer class="footer">
  <span>Research aid only, not investment advice. Data may be delayed; verify against primary filings.</span>
  <span>Sources: Yahoo Finance, SEC EDGAR, IDX (idx.co.id).</span>
</footer>
</div>
</div>
<script>
(function(){{
  var t=localStorage.getItem('idx-theme');
  document.documentElement.dataset.theme=(t==='light')?'light':'dark';
  var tb=document.getElementById('themeBtn');
  if(tb)tb.addEventListener('click',function(){{
    var n=document.documentElement.dataset.theme==='dark'?'light':'dark';
    document.documentElement.dataset.theme=n; localStorage.setItem('idx-theme',n);
  }});
  var ac=localStorage.getItem('idx-accent')||'emerald';
  document.documentElement.dataset.accent=ac;
  document.querySelectorAll('.accent-dot').forEach(function(b){{
    if(b.dataset.accent===ac)b.classList.add('active');
    b.addEventListener('click',function(){{
      document.documentElement.dataset.accent=b.dataset.accent;
      localStorage.setItem('idx-accent',b.dataset.accent);
      document.querySelectorAll('.accent-dot').forEach(function(x){{x.classList.toggle('active',x===b);}});
    }});
  }});
  document.querySelectorAll('.lang-btn').forEach(function(b){{
    b.addEventListener('click',function(){{
      var p=new URLSearchParams(location.search); p.set('lang',b.dataset.lang);
      location.search=p.toString();
    }});
  }});
  var sidebar=document.getElementById('sidebar'), backdrop=document.getElementById('sidebar-backdrop');
  function closeMenu(){{ if(sidebar)sidebar.classList.remove('is-open'); if(backdrop)backdrop.classList.remove('is-open'); }}
  var mb=document.getElementById('mobileMenuBtn');
  if(mb)mb.addEventListener('click',function(){{ if(sidebar)sidebar.classList.toggle('is-open'); if(backdrop)backdrop.classList.toggle('is-open'); }});
  var cb=document.getElementById('sidebarCloseBtn');
  if(cb)cb.addEventListener('click',closeMenu);
  if(backdrop)backdrop.addEventListener('click',closeMenu);
  document.addEventListener('keydown',function(e){{
    if(e.key==='Escape')closeMenu();
    if((e.ctrlKey||e.metaKey)&&e.key.toLowerCase()==='k'){{ e.preventDefault(); var s=document.getElementById('sq')||document.getElementById('q'); if(s)s.focus(); }}
  }});
}})();
</script>
</body></html>"##,
    )
}
fn sparkline(closes: &[f64], w: f64, h: f64) -> String {
    sparkline_labeled(closes, w, h, None, true)
}

fn sparkline_labeled(
    closes: &[f64],
    w: f64,
    h: f64,
    price_label: Option<String>,
    show_axis: bool,
) -> String {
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
    let color = if up { "var(--up)" } else { "var(--down)" };
    let last_val = tail.last().copied().unwrap_or(min);
    let last_y = h - ((last_val - min) / range) * (h - 4.0) - 2.0;
    let area_points = format!("{} {:.1},{:.1} 0,{:.1}", pts.join(" "), w, last_y, h);
    let end_x = (w - 3.0).max(0.0);
    let grid = if h >= 80.0 && show_axis {
        let mut g = String::new();
        for i in 1..=3 {
            let gy = h * i as f64 / 4.0;
            g.push_str(&format!(
                r##"<line x1="0" y1="{gy:.1}" x2="{w}" y2="{gy:.1}" stroke="var(--grid-line)" stroke-width="1" stroke-dasharray="3 4"/>"##
            ));
        }
        g.push_str(&format!(
            r##"<text x="2" y="11" fill="var(--ink-muted)" font-size="9" style="font-family:var(--font-mono)">{max:.0}</text><text x="2" y="{:.1}" fill="var(--ink-muted)" font-size="9" style="font-family:var(--font-mono)">{min:.0}</text>"##,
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
                r##"<rect x="{tx:.1}" y="{ty:.1}" width="58" height="20" rx="6" fill="var(--surface-elevated)" stroke="var(--border-strong)"/><text x="{:.1}" y="{:.1}" text-anchor="middle" fill="var(--ink)" font-size="10" style="font-family:var(--font-mono)">{}</text>"##,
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

pub(crate) fn delta_class(v: Option<f64>) -> &'static str {
    match v {
        Some(x) if x > 0.0005 => "delta-up",
        Some(x) if x < -0.0005 => "delta-down",
        _ => "delta-flat",
    }
}

fn tf_take(tf: &str) -> usize {
    match tf {
        "1d" => 5,
        "7d" => 7,
        "1m" => 21,
        _ => 250,
    }
}

/// Candlestick (or line) chart with gridlines, volume bars and optional SMA20,
/// mirroring the mockup terminal chart. tf: 1d|7d|1m|1y|all; scale log toggle.
fn candle_chart(qv: &PriceQuote, tf: &str, cmode: &str, log_scale: bool, sma_on: bool) -> String {
    let take = tf_take(tf);
    if cmode == "line" {
        let closes = &qv.closes;
        let start = closes.len().saturating_sub(take);
        let slice = &closes[start..];
        if log_scale {
            let logged: Vec<f64> = slice.iter().map(|v| v.max(1e-9).log10()).collect();
            return sparkline_labeled(&logged, 760.0, 240.0, None, false);
        }
        return sparkline_labeled(
            slice,
            760.0,
            240.0,
            qv.price.map(|p| format!("{p:.0}")),
            true,
        );
    }
    if qv.ohlc.is_empty() {
        return sparkline(&qv.closes, 760.0, 240.0);
    }
    // select last `take` candles, downsample to <=120 points
    let total = qv.ohlc.len();
    let start = total.saturating_sub(take);
    let mut idxs: Vec<usize> = (start..total).collect();
    if idxs.len() > 120 {
        let stride = (idxs.len() as f64 / 120.0).ceil() as usize;
        idxs = idxs.into_iter().step_by(stride.max(1)).collect();
        if let Some(&last) = qv.ohlc.len().checked_sub(1).map(|_| total - 1).as_ref() {
            if !idxs.contains(&last) {
                idxs.push(last);
            }
        }
    }
    let xf = |v: f64| if log_scale { v.max(1e-9).log10() } else { v };
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    for &i in &idxs {
        let c = &qv.ohlc[i];
        lo = lo.min(xf(c[2]));
        hi = hi.max(xf(c[1]));
    }
    if !lo.is_finite() || !hi.is_finite() || (hi - lo).abs() < 1e-12 {
        return sparkline(&qv.closes, 760.0, 240.0);
    }
    let (w, h) = (760.0f64, 240.0f64);
    let vol_h = 36.0;
    let top_pad = 12.0;
    let plot_h = h - vol_h - top_pad - 8.0;
    let range = hi - lo;
    let y = |v: f64| top_pad + (hi - xf(v)) / range * plot_h;
    let n = idxs.len().max(1) as f64;
    let step = w / n;
    let body_w = (step * 0.62).max(1.5);
    let max_vol = idxs
        .iter()
        .map(|&i| qv.volumes.get(i).copied().unwrap_or(0.0))
        .fold(0.0f64, f64::max)
        .max(1.0);
    let mut svg = String::new();
    // gridlines + min/max labels
    for i in 1..=3 {
        let gy = top_pad + plot_h * i as f64 / 4.0;
        svg.push_str(&format!(
            r##"<line x1="0" y1="{gy:.1}" x2="{w}" y2="{gy:.1}" stroke="var(--grid-line)" stroke-width="1" stroke-dasharray="3 4"/>"##
        ));
    }
    let fmt_axis = |v: f64| {
        if v.abs() >= 1000.0 {
            format!("{v:.0}")
        } else {
            format!("{v:.2}")
        }
    };
    let (raw_lo, raw_hi) = (
        idxs.iter()
            .map(|&i| qv.ohlc[i][2])
            .fold(f64::INFINITY, f64::min),
        idxs.iter()
            .map(|&i| qv.ohlc[i][1])
            .fold(f64::NEG_INFINITY, f64::max),
    );
    svg.push_str(&format!(
        r##"<text x="2" y="{:.1}" fill="var(--ink-muted)" font-size="10" style="font-family:var(--font-mono)">{}</text>"##,
        top_pad + 4.0,
        fmt_axis(raw_hi)
    ));
    svg.push_str(&format!(
        r##"<text x="2" y="{:.1}" fill="var(--ink-muted)" font-size="10" style="font-family:var(--font-mono)">{}</text>"##,
        top_pad + plot_h + 10.0,
        fmt_axis(raw_lo)
    ));
    // volume bars
    for (k, &i) in idxs.iter().enumerate() {
        let vol = qv.volumes.get(i).copied().unwrap_or(0.0);
        let vh = vol / max_vol * vol_h;
        let x = k as f64 * step;
        let c = qv.ohlc[i];
        let col = if c[3] >= c[0] {
            "var(--up)"
        } else {
            "var(--down)"
        };
        svg.push_str(&format!(
            r##"<rect x="{:.1}" y="{:.1}" width="{:.1}" height="{:.1}" fill="{col}" fill-opacity="0.45"/>"##,
            x,
            h - 4.0 - vh,
            body_w,
            vh.max(0.5)
        ));
    }
    // SMA20 line
    if sma_on && qv.closes.len() >= 20 {
        let mut pts = String::new();
        for (k, &i) in idxs.iter().enumerate() {
            if i >= 19 {
                let sma: f64 = qv.closes[i - 19..=i].iter().sum::<f64>() / 20.0;
                let x = k as f64 * step + step / 2.0;
                pts.push_str(&format!("{x:.1},{:.1} ", y(sma)));
            }
        }
        if !pts.is_empty() {
            svg.push_str(&format!(
                r##"<polyline points="{pts}" fill="none" stroke="var(--warn-ink)" stroke-width="1.4" stroke-dasharray="5 4"/>"##
            ));
        }
    }
    // candles with hover titles
    for (k, &i) in idxs.iter().enumerate() {
        let c = &qv.ohlc[i];
        let col = if c[3] >= c[0] {
            "var(--up)"
        } else {
            "var(--down)"
        };
        let cx = k as f64 * step + step / 2.0;
        let date = qv.dates.get(i).cloned().unwrap_or_default();
        let vol = qv.volumes.get(i).copied().unwrap_or(0.0);
        svg.push_str(&format!(
            r##"<g><title>{date} O {o:.2} H {hi_:.2} L {lo_:.2} C {cl:.2} Vol {vol:.0}</title><line x1="{cx:.1}" y1="{yh:.1}" x2="{cx:.1}" y2="{yl:.1}" stroke="{col}" stroke-width="1"/><rect x="{x:.1}" y="{yt:.1}" width="{bw:.1}" height="{bh:.1}" fill="{col}"/></g>"##,
            o = c[0],
            hi_ = c[1],
            lo_ = c[2],
            cl = c[3],
            vol = vol,
            yh = y(c[1]),
            yl = y(c[2]),
            x = cx - body_w / 2.0,
            yt = y(c[0].max(c[3])),
            bw = body_w,
            bh = (y(c[0].min(c[3])) - y(c[0].max(c[3]))).abs().max(1.0),
        ));
    }
    // last price tag
    if let (Some(last_c), Some(price)) = (idxs.last().map(|&i| qv.ohlc[i][3]), qv.price) {
        let ly = y(last_c);
        let col = if last_c >= qv.ohlc[*idxs.last().unwrap()][0] {
            "var(--up)"
        } else {
            "var(--down)"
        };
        let label = fmt_axis(price);
        let tw = (label.len() as f64 * 7.0 + 14.0).max(44.0);
        svg.push_str(&format!(
            r##"<rect x="{:.1}" y="{:.1}" width="{tw:.1}" height="19" rx="5" fill="{col}"/><text x="{:.1}" y="{:.1}" text-anchor="middle" fill="var(--bg)" font-size="10.5" font-weight="600" style="font-family:var(--font-mono)">{label}</text>"##,
            w - tw - 2.0,
            (ly - 9.0).max(0.0),
            w - tw / 2.0 - 2.0,
            (ly - 9.0).max(0.0) + 13.5,
        ));
    }
    format!(
        r##"<svg class="chart-svg" viewBox="0 0 {w} {h}" role="img" aria-label="Candlestick chart" preserveAspectRatio="none">{svg}</svg>"##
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
    let idx_fut = crate::yahoo::fetch_quote_cached("^JKSE");
    let sp_fut = crate::yahoo::fetch_quote_cached("^GSPC");
    let (ihsg, spx) = tokio::join!(idx_fut, sp_fut);
    let mut movers_html = String::new();
    let mut futs = Vec::new();
    for t in liquid_idx() {
        futs.push(async move {
            let info = lookup(&t, Some(Market::Idx)).unwrap();
            crate::yahoo::fetch_quote_cached(&info.yahoo_symbol).await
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
            sparkline(sliced, 1100.0, 150.0)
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
                let spark = sparkline(&qv.closes, 180.0, 30.0);
                let vol_s = format!("Vol {}", fmt_money(qv.volume, ""));
                s.push_str(&format!(
                    r##"<div class="tile"><div style="display:flex;justify-content:space-between;align-items:center;gap:8px"><a class="ticker" href="/stock/{t}?market=IDX&lang={}">{t}</a>{}</div><div class="tprice stat-nums">{}</div><div class="tmeta"><span class="muted small">{}</span></div>{}</div>"##,
                    lang.as_str(),
                    pct_html(qv.change_pct),
                    fmt_num(qv.price, 0),
                    vol_s,
                    spark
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
                    let q = crate::yahoo::fetch_quote_cached(&info.yahoo_symbol).await;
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
  <article class="panel span5" id="watchlist">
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
  <article class="panel span4" id="ai-assistant">
    <div class="panel-head"><h2 class="panel-title">{sum_title}</h2></div>
    <p class="small" style="color:var(--ink-muted);max-width:62ch">{sum_text}</p>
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

fn fmt_commas(v: f64, digits: usize) -> String {
    let s = format!("{:.*}", digits, v);
    let (int_part, frac_part) = match s.split_once('.') {
        Some((i, f)) => (i.to_string(), Some(f.to_string())),
        None => (s.clone(), None),
    };
    let neg = int_part.starts_with('-');
    let digits_only = int_part.trim_start_matches('-');
    let mut grouped = String::new();
    for (i, ch) in digits_only.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(ch);
    }
    let grouped: String = grouped.chars().rev().collect();
    let prefix = if neg { "-" } else { "" };
    match frac_part {
        Some(f) => format!("{}{}.{}", prefix, grouped, f),
        None => format!("{}{}", prefix, grouped),
    }
}

fn seg_link(href: &str, label: &str, active: bool) -> String {
    let cls = if active { " active" } else { "" };
    let pressed = if active { "true" } else { "false" };
    format!(r##"<a class="seg-btn{cls}" href="{href}" aria-pressed="{pressed}">{label}</a>"##)
}

fn deterministic_qa(
    info: &TickerInfo,
    quote: Option<&PriceQuote>,
    consensus: Option<&Consensus>,
    lr: &Ratios,
    peer_median: &PeerRow,
    question: &str,
) -> String {
    let q = question.to_lowercase();
    let ticker = &info.ticker;
    let price_s = quote
        .and_then(|x| x.price)
        .map(|p| format!("{p:.2}"))
        .unwrap_or_else(|| "n/a".into());
    let pe_s = consensus
        .and_then(|c| c.trailing_pe.or(c.forward_pe))
        .map(|x| format!("{x:.1}x"))
        .unwrap_or_else(|| "n/a".into());
    let peer_pe = peer_median
        .pe
        .map(|x| format!("{x:.1}x"))
        .unwrap_or_else(|| "n/a".into());
    if (q.contains("valu") || q.contains("p/e") || q.contains("murah") || q.contains("mahal"))
        && !q.contains("peer")
        && !q.contains("compar")
        && !q.contains("comps")
    {
        return format!(
            "{ticker} trades at P/E {pe_s} vs peer median {peer_pe}. PBV {}, dividend yield {}, EV/EBITDA {}. See the valuation panel for the full multiple set and the downloadable report for DCF/DCF-for-banks scenarios.",
            consensus.and_then(|c| c.pbv).map(|x| format!("{x:.2}x")).unwrap_or_else(|| "n/a".into()),
            fmt_pct(consensus.and_then(|c| c.dividend_yield)),
            consensus.and_then(|c| c.ev_ebitda).map(|x| format!("{x:.1}x")).unwrap_or_else(|| "n/a".into()),
        );
    }
    if q.contains("margin") || q.contains("roe") || q.contains("profit") || q.contains("laba") {
        return format!(
            "{ticker} latest margins: gross {}, operating {}, net {}. ROE {}, ROIC {}. Cash conversion (CFO/EBITDA) {}.",
            fmt_pct(lr.gross_margin),
            fmt_pct(lr.operating_margin),
            fmt_pct(lr.net_margin),
            fmt_pct(lr.roe),
            fmt_pct(lr.roic),
            fmt_num(lr.cash_conversion, 2)
        );
    }
    if q.contains("peer") || q.contains("compar") || q.contains("comps") {
        let peers: Vec<String> = info
            .peers
            .iter()
            .map(|p| {
                format!(
                    "{p} (P/E {})",
                    peer_median.pe.map(|_| "see table").unwrap_or("n/a")
                )
            })
            .collect();
        return format!(
            "Peer set for {ticker}: {}. Peer-median P/E {peer_pe}, PBV {}, EV/EBITDA {}. Full comparison is in the valuation panel and the comps dashboard.",
            peers.join(", "),
            fmt_num(peer_median.pbv, 2),
            fmt_num(peer_median.ev_ebitda, 1)
        );
    }
    if q.contains("news") || q.contains("berita") || q.contains("catalyst") {
        return format!(
            "Latest related headlines for {ticker} are in the Recent related news panel on the right. Official IDX/SEC filings are badged there; the downloadable report lists sources with timestamps."
        );
    }
    format!(
        "{ticker} snapshot: price {price_s}, P/E {pe_s} (peer median {peer_pe}), net margin {}, ROE {}, revenue growth {}. RSI signal is in the chart panel.",
        fmt_pct(lr.net_margin),
        fmt_pct(lr.roe),
        fmt_pct(lr.revenue_growth)
    )
}

fn short_source(src: &str) -> String {
    let head = src.split('(').next().unwrap_or(src).trim();
    for key in ["Yahoo Finance", "SEC EDGAR", "StockAnalysis", "PDF"] {
        if head.starts_with(key) {
            return key.to_string();
        }
    }
    head.split_whitespace()
        .take(2)
        .collect::<Vec<_>>()
        .join(" ")
}

async fn stock_page(
    State(state): State<Arc<AppState>>,
    AxPath(ticker): AxPath<String>,
    Query(q): Query<Q>,
) -> Html<String> {
    let lang = lang_of(&q);
    let lang_s = lang.as_str().to_string();
    let market = market_of(&q, &ticker);
    let mut info = lookup(&ticker, Some(market))
        .unwrap_or_else(|| crate::tickers::generic(&ticker.to_uppercase(), market));
    let years_n: usize = match q.years.as_deref() {
        Some("3") => 3,
        _ => 5,
    };
    let tf_owned = q.tf.clone().unwrap_or_else(|| "1m".to_string());
    let tf: &str = match tf_owned.as_str() {
        "1d" | "7d" | "1m" | "1y" | "all" => tf_owned.as_str(),
        _ => "1m",
    };
    let cmode = if q.cmode.as_deref() == Some("line") {
        "line"
    } else {
        "candles"
    };
    let log_scale = q.scale.as_deref() == Some("log");
    let sma_on = q.sma.as_deref() == Some("1");
    let qa_text = q.qa.clone().unwrap_or_default();
    let qa_text = qa_text.trim().to_string();

    let ticker_owned = info.ticker.clone();
    let stock_url = |tfv: &str, cmodev: &str, scalev: &str, smav: &str, yearsv: usize| -> String {
        format!(
            "/stock/{}?market={}&lang={}&tf={}&cmode={}&scale={}&sma={}&years={}",
            ticker_owned,
            market.as_str(),
            lang_s,
            tfv,
            cmodev,
            scalev,
            smav,
            yearsv
        )
    };
    let scale_v = if log_scale { "log" } else { "linear" };
    let sma_v = if sma_on { "1" } else { "0" };

    // parallel market fetches
    let (quote_r, cons_r, news_r, ihsg_r, spx_r) = tokio::join!(
        crate::yahoo::fetch_quote_cached(&info.yahoo_symbol),
        crate::yahoo::fetch_consensus_cached(&info.yahoo_symbol),
        crate::yahoo::fetch_news_cached(&info.yahoo_symbol),
        crate::yahoo::fetch_quote_cached("^JKSE"),
        crate::yahoo::fetch_quote_cached("^GSPC"),
    );
    let quote = quote_r.ok();
    let consensus = cons_r.ok();
    let mut news_items: Vec<NewsItem> = news_r.unwrap_or_default();
    {
        let gq1 = format!("{} {}", info.name, info.ticker);
        let gq2 = format!("{} saham", info.ticker);
        let (g1, g2) = tokio::join!(
            crate::yahoo::fetch_google_news_cached(&gq1),
            crate::yahoo::fetch_google_news_cached(&gq2),
        );
        if let Ok(v) = g1 {
            news_items.extend(v);
        }
        if let Ok(v) = g2 {
            news_items.extend(v);
        }
    }
    // title relevance filter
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
    if market == Market::Idx {
        if let Ok(anns) = crate::idx::announcements(&info.ticker, 8).await {
            let mut official: Vec<NewsItem> = anns
                .into_iter()
                .map(|(title, date)| NewsItem {
                    title: format!("IDX announcement: {title}"),
                    link: "https://www.idx.co.id/id/perusahaan-tercatat/ringkasan-perusahaan/"
                        .to_string(),
                    source: "IDX announcements".to_string(),
                    published: date,
                    summary: String::new(),
                    tags: vec!["Filing".to_string()],
                    official: true,
                })
                .collect();
            official.append(&mut news_items);
            news_items = official;
        }
    }
    if news_items.is_empty() {
        if let Ok(cached) = state.db.get_news(&info.ticker, 15) {
            news_items = cached;
        }
    }
    news_items.truncate(12);
    if !news_items.is_empty() {
        let _ = state.db.upsert_news(&info.ticker, &news_items);
    }

    let tech = match &quote {
        Some(qv) => crate::yahoo::technicals(&qv.closes),
        None => Technicals::default(),
    };

    // statements: DB cache, US SEC fallback
    let mut statements: Vec<FinancialStatement> = state
        .db
        .get_statements(&info.ticker, market)
        .unwrap_or_default();
    if statements.is_empty() && market == Market::Us {
        if info.cik.is_none() {
            if let Ok(map) = crate::sec::ticker_map().await {
                if let Some((cik, _)) = map.get(&info.ticker) {
                    info.cik = Some(cik.clone());
                }
            }
        }
        if let Some(cik) = &info.cik {
            if let Ok(stmts) = crate::sec::fetch_statements(&info.ticker, cik).await {
                for s in &stmts {
                    let _ = state.db.upsert_statement(s);
                }
                statements = stmts;
            }
        }
    }
    statements.sort_by(|a, b| a.period_end.cmp(&b.period_end));
    statements.dedup_by(|a, b| a.period_end == b.period_end);
    let ratios_all = crate::ratios::compute_all(&statements);
    let latest_r = ratios_all.last().cloned().unwrap_or_default();

    // Layer 2/3 sections: DB (IDX uploads / analysis persists), US SEC filing
    let sections = state
        .db
        .get_sections(&info.ticker, market)
        .unwrap_or_default();
    let mut mda_text = sections.get("mda").cloned().unwrap_or_default();
    let mut risk_text = sections.get("risk").cloned().unwrap_or_default();
    let sustainability_text = sections.get("sustainability").cloned().unwrap_or_default();
    if market == Market::Us && mda_text.is_empty() {
        if let Some(cik) = &info.cik {
            if let Ok((mda, risk)) = crate::sec::fetch_filing_sections(cik).await {
                let _ = state.db.upsert_section(&info.ticker, market, "mda", &mda);
                let _ = state.db.upsert_section(&info.ticker, market, "risk", &risk);
                mda_text = mda;
                risk_text = risk;
            }
        }
    }
    let claims = crate::esg::extract_claims(&mda_text, latest_r.revenue_growth);
    let esg_issues = crate::esg::scan_esg(
        &info.sector,
        &[
            sustainability_text.as_str(),
            mda_text.as_str(),
            risk_text.as_str(),
        ],
    );
    let l1_done = !statements.is_empty();
    let l2_done = !mda_text.is_empty();
    let l3_done = !sustainability_text.is_empty();

    // peers + median
    let peers = crate::analysis::fetch_peers(&info, &state.db).await;
    let peer_median = crate::analysis::median_row(&peers);

    // watchlist + pilots pills
    let mut watch_union: Vec<(String, Market)> = state.db.watchlist().unwrap_or_default();
    for t in crate::tickers::pilots() {
        if !watch_union.iter().any(|(x, _)| *x == t) {
            let m = lookup(&t, None).map(|i| i.market).unwrap_or(Market::Idx);
            watch_union.push((t, m));
        }
    }
    let watch_futs = watch_union.iter().map(|(t, m)| {
        let inf = lookup(t, Some(*m)).unwrap_or_else(|| crate::tickers::generic(t, *m));
        let sym = inf.yahoo_symbol.clone();
        async move { crate::yahoo::fetch_quote_light_cached(&sym).await }
    });
    let watch_quotes = futures_util::future::join_all(watch_futs).await;
    let mut watch_pills = String::new();
    for ((t, m), qr) in watch_union.iter().zip(watch_quotes.iter()) {
        let active = if *t == info.ticker { " is-active" } else { "" };
        let (pct_s, dcls) = match qr {
            Ok(qv) => (
                fmt_pct(qv.change_pct),
                if matches!(qv.change_pct, Some(x) if x >= 0.0) {
                    "watch-pill-delta-up"
                } else {
                    "watch-pill-delta-down"
                },
            ),
            Err(_) => ("n/a".to_string(), "watch-pill-delta-down"),
        };
        watch_pills.push_str(&format!(
            r##"<a class="watch-pill{active}" href="/stock/{t}?market={}&lang={}"><span>{t}</span><span class="{dcls}">{pct_s}</span></a>"##,
            m.as_str(),
            lang_s
        ));
    }

    // benchmark strip
    let bench_panel = |title: &str, meta: &str, r: &Result<PriceQuote, anyhow::Error>| -> String {
        match r {
            Ok(qv) => format!(
                r##"<section class="panel"><div class="panel-head"><h2>{title}</h2><span class="small muted">{meta}</span></div><div class="benchmark-row"><div><div class="big-num">{}</div></div><span class="delta {}">{}</span></div>{}</section>"##,
                qv.price
                    .map(|p| fmt_commas(p, 2))
                    .unwrap_or_else(|| "n/a".into()),
                delta_class(qv.change_pct),
                pct_html(qv.change_pct),
                sparkline(&qv.closes, 260.0, 44.0),
                title = title,
                meta = meta
            ),
            Err(_) => format!(
                r##"<section class="panel"><div class="panel-head"><h2>{title}</h2><span class="small muted">{meta}</span></div><div class="big-num">n/a</div></section>"##
            ),
        }
    };
    let filings_loaded = state.db.filing_ticker_count().unwrap_or(0);
    let bench_strip = format!(
        r##"<section class="benchmark-strip" aria-label="Market benchmarks">
          {} {}
          <section class="panel"><div class="panel-head"><h2>Workspace coverage</h2><span class="small muted">Local dataset</span></div>
          <div class="coverage-metrics"><div><div class="coverage-val">{}</div><div class="small muted">Tickers tracked</div></div><div><div class="coverage-val">{}</div><div class="small muted">Filings loaded</div></div></div>
          <div class="coverage-actions"><a class="btn btn-sm" href="/comps?market=IDX&amp;tickers=BBCA,BBRI,BMRI,BBNI&amp;lang={lang_s}">Open comps</a><a class="btn btn-sm" href="#upload-panel">Upload PDF</a></div></section>
        </section>"##,
        bench_panel("IHSG Composite (^JKSE)", "Yahoo Finance, delayed", &ihsg_r),
        bench_panel("S&P 500 (^GSPC)", "US equity benchmark", &spx_r),
        watch_union.len(),
        filings_loaded,
    );

    // chart + toolbar
    let tf_group = ["1d", "7d", "1m", "1y", "all"]
        .iter()
        .map(|k| {
            let label = if *k == "all" {
                "All".to_string()
            } else {
                k.to_uppercase()
            };
            seg_link(
                &stock_url(k, cmode, scale_v, sma_v, years_n),
                &label,
                *k == tf,
            )
        })
        .collect::<String>();
    let cmode_group = [
        seg_link(
            &stock_url(tf, "candles", scale_v, sma_v, years_n),
            "Candles",
            cmode == "candles",
        ),
        seg_link(
            &stock_url(tf, "line", scale_v, sma_v, years_n),
            "Line",
            cmode == "line",
        ),
    ]
    .join("");
    let scale_group = [
        seg_link(
            &stock_url(tf, cmode, "linear", sma_v, years_n),
            "Linear",
            !log_scale,
        ),
        seg_link(
            &stock_url(tf, cmode, "log", sma_v, years_n),
            "Log",
            log_scale,
        ),
    ]
    .join("");
    let sma_link = seg_link(
        &stock_url(tf, cmode, scale_v, if sma_on { "0" } else { "1" }, years_n),
        "SMA 20",
        sma_on,
    );
    let chart_html = match &quote {
        Some(qv) => candle_chart(qv, tf, cmode, log_scale, sma_on),
        None => format!(
            r##"<p class="muted small">{}</p>"##,
            pick(
                "Chart data unavailable (Yahoo).",
                "Data grafik tidak tersedia (Yahoo).",
                lang
            )
        ),
    };
    let ohlc_html = match &quote {
        Some(qv) if !qv.ohlc.is_empty() => {
            let i = qv.ohlc.len() - 1;
            let c = qv.ohlc[i];
            let date = qv.dates.get(i).cloned().unwrap_or_default();
            let vol = qv.volumes.get(i).copied().unwrap_or(0.0);
            format!(
                r##"<span>{}</span><span>O <strong>{:.2}</strong></span><span>H <strong>{:.2}</strong></span><span>L <strong>{:.2}</strong></span><span>C <strong>{:.2}</strong></span><span>Vol <strong>{}</strong></span>"##,
                esc(&date),
                c[0],
                c[1],
                c[2],
                c[3],
                fmt_money(Some(vol), "")
            )
        }
        _ => String::new(),
    };

    // financials table (last N years)
    let fin_html = if statements.is_empty() {
        format!(
            r##"<div class="notice warn"><strong>{}</strong><br>{}</div>"##,
            pick(
                &format!("No financial statements loaded for {}", info.ticker),
                &format!("Belum ada laporan keuangan untuk {}", info.ticker),
                lang
            ),
            pick(
                "Upload an audited financial-statement PDF in the Upload panel to unlock the FY tables and ratios, or use Auto-download.",
                "Unggah PDF laporan keuangan auditan di panel Unggah untuk membuka tabel FY dan rasio, atau gunakan Unduh otomatis.",
                lang
            )
        )
    } else {
        let start_idx = statements.len().saturating_sub(years_n);
        let slice = &statements[start_idx..];
        let r_slice = &ratios_all[start_idx..];
        let mut thead = String::from("<thead><tr><th>Item</th>");
        for s in slice {
            thead.push_str(&format!("<th class=\"num\">FY{}</th>", s.fiscal_year));
        }
        thead.push_str("</tr></thead>");
        let money_row = |label: &str, f: &dyn Fn(&FinancialStatement) -> Option<f64>| -> String {
            let mut r = format!("<tr><td>{}</td>", label);
            for s in slice {
                r.push_str(&format!(
                    "<td class=\"num\">{}</td>",
                    fmt_money(f(s), &s.currency)
                ));
            }
            r.push_str("</tr>");
            r
        };
        let pct_row = |label: &str, f: &dyn Fn(&Ratios) -> Option<f64>| -> String {
            let mut r = format!("<tr><td>{}</td>", label);
            for rr in r_slice {
                r.push_str(&format!("<td class=\"num\">{}</td>", fmt_pct(f(rr))));
            }
            r.push_str("</tr>");
            r
        };
        let fcf_of = |s: &FinancialStatement| match (s.cfo, s.capex) {
            (Some(c), Some(k)) => Some(c - k.abs()),
            (Some(c), None) => Some(c),
            _ => None,
        };
        format!(
            r##"<div class="table-wrap"><table>{}<tbody>{}{}{}{}{}{}{}{}</tbody></table></div>"##,
            thead,
            money_row("Revenue", &|s| s.revenue.or(s.interest_income)),
            money_row("Net income", &|s| s.net_income),
            money_row("Total assets", &|s| s.total_assets),
            money_row("Total debt", &|s| s.total_debt),
            money_row("FCF", &fcf_of),
            pct_row("ROE", &|r| r.roe),
            pct_row("Net margin", &|r| r.net_margin),
            pct_row("Gross margin", &|r| r.gross_margin),
        )
    };
    let fin_years_label = if statements.len() > years_n {
        let first = statements[statements.len() - years_n].fiscal_year;
        let last_fy = statements.last().map(|s| s.fiscal_year).unwrap_or(0);
        format!("FY{} - FY{}", first % 100, last_fy % 100)
    } else if let (Some(f), Some(l)) = (
        statements.first().map(|s| s.fiscal_year),
        statements.last().map(|s| s.fiscal_year),
    ) {
        if f == l {
            format!("FY{}", f % 100)
        } else {
            format!("FY{} - FY{}", f % 100, l % 100)
        }
    } else {
        format!("last {} years", years_n)
    };
    let years_group = [
        seg_link(&stock_url(tf, cmode, scale_v, sma_v, 3), "3Y", years_n == 3),
        seg_link(&stock_url(tf, cmode, scale_v, sma_v, 5), "5Y", years_n != 3),
    ]
    .join("");

    // valuation panel: strip + peer table
    let cons = consensus.as_ref();
    let val_strip = format!(
        r##"<div class="val-strip">
          <div class="val-cell"><span class="val-k">P/E</span><span class="val-v">{}</span></div>
          <div class="val-cell"><span class="val-k">PBV</span><span class="val-v">{}</span></div>
          <div class="val-cell"><span class="val-k">Div yield</span><span class="val-v">{}</span></div>
          <div class="val-cell"><span class="val-k">EV/EBITDA</span><span class="val-v">{}</span></div>
          <div class="val-cell"><span class="val-k">RSI(14)</span><span class="val-v">{}</span></div>
        </div>"##,
        fmt_num(cons.and_then(|c| c.trailing_pe.or(c.forward_pe)), 2),
        fmt_num(cons.and_then(|c| c.pbv), 2),
        fmt_pct(cons.and_then(|c| c.dividend_yield)),
        fmt_num(cons.and_then(|c| c.ev_ebitda), 2),
        fmt_num(tech.rsi14, 0),
    );
    let mut peer_rows = String::new();
    peer_rows.push_str(&format!(
        r##"<tr><td><a class="mono" href="/stock/{}?market={}&amp;lang={}">{}</a></td><td class="num">{}</td><td class="num">{}</td></tr>"##,
        info.ticker,
        market.as_str(),
        lang_s,
        info.ticker,
        fmt_num(quote.as_ref().and_then(|q| q.price), 2),
        pct_html(quote.as_ref().and_then(|q| q.change_pct))
    ));
    for p in &peers {
        peer_rows.push_str(&format!(
            r##"<tr class="row-clickable"><td><a class="mono" href="/stock/{}?market={}&amp;lang={}">{}</a></td><td class="num">{}</td><td class="num">{}</td></tr>"##,
            p.ticker,
            market.as_str(),
            lang_s,
            p.ticker,
            fmt_num(p.price, 2),
            pct_html(p.change_pct)
        ));
    }
    peer_rows.push_str(&format!(
        r##"<tr class="row-summary"><td>Peer median</td><td class="num">n/a</td><td class="num">{}</td></tr>"##,
        pct_html(peer_median.change_pct)
    ));

    // Layer 2 + 3 panels
    let layer2_html = if claims.is_empty() && mda_text.trim().is_empty() {
        format!(
            r##"<div class="notice">{}</div>"##,
            pick(
                "No annual-report MD&A text loaded yet. Upload the annual report (or use Auto-download) and quantified management claims will be checked against the statements here.",
                "Teks MD&A laporan tahunan belum dimuat. Unggah laporan tahunan (atau gunakan Unduh otomatis) dan klaim manajemen kuantitatif akan diperiksa terhadap laporan keuangan di sini.",
                lang
            )
        )
    } else if claims.is_empty() {
        format!(
            r##"<div class="notice">{}</div>"##,
            pick(
                "Annual report MD&A text is loaded, but no quantified management claims with figures were detected in the extracted excerpt. Download the full report (.md) for the complete Layer 2 analysis.",
                "Teks MD&A laporan tahunan termuat, tetapi tidak ada klaim manajemen kuantitatif terdeteksi dalam kutipan. Unduh laporan lengkap (.md) untuk analisis Lapis 2 penuh.",
                lang
            )
        )
    } else {
        let mut s = String::new();
        for c in claims.iter().take(8) {
            s.push_str(&format!(
                r##"<p class="small" style="margin-bottom:8px"><span class="badge">{}</span> {}</p>"##,
                esc(&c.status),
                esc(&c.claim)
            ));
        }
        s
    };
    let layer3_html = if esg_issues.is_empty() {
        format!(
            r##"<div class="notice">{}</div>"##,
            pick(
                "No sustainability disclosure loaded yet. Upload the sustainability report (or use Auto-download) to stress-test ESG exposures against the thesis.",
                "Pengungkapan keberlanjutan belum dimuat. Unggah laporan keberlanjutan (atau gunakan Unduh otomatis) untuk menguji eksposur ESG terhadap tesis.",
                lang
            )
        )
    } else {
        let mut s = String::new();
        for e in esg_issues.iter().take(8) {
            let badge_cls = match e.traffic.as_str() {
                "red" => "badge red",
                "amber" => "badge amber",
                "green" => "badge green",
                _ => "badge",
            };
            s.push_str(&format!(
                r##"<p class="small" style="margin-bottom:8px"><span class="{badge_cls}">{} {}</span> <strong>{}</strong> <span class="muted">{}</span></p>"##,
                esc(&e.dimension),
                esc(&e.traffic),
                esc(&e.issue),
                esc(&e.transmission)
            ));
        }
        s
    };

    // AI assistant (deterministic answer, LLM when a key is configured and a question was asked)
    let settings_now = state.settings.read().unwrap().clone();
    let qa_answer: String = if !qa_text.is_empty() && settings_now.has_key() {
        let data_block = format!(
            "{} ({}) price {}, day change {}, P/E {}, PBV {}, div yield {}, EV/EBITDA {}, ROE {}, net margin {}, gross margin {}, revenue growth {}, RSI {}.",
            info.ticker,
            info.name,
            quote.as_ref().and_then(|q| q.price).map(|p| format!("{p:.2}")).unwrap_or_else(|| "n/a".into()),
            fmt_pct(quote.as_ref().and_then(|q| q.change_pct)),
            fmt_num(cons.and_then(|c| c.trailing_pe.or(c.forward_pe)), 2),
            fmt_num(cons.and_then(|c| c.pbv), 2),
            fmt_pct(cons.and_then(|c| c.dividend_yield)),
            fmt_num(cons.and_then(|c| c.ev_ebitda), 2),
            fmt_pct(latest_r.roe),
            fmt_pct(latest_r.net_margin),
            fmt_pct(latest_r.gross_margin),
            fmt_pct(latest_r.revenue_growth),
            fmt_num(tech.rsi14, 0)
        );
        let prompt = format!(
            "Question about {t}: {qa}\nVerified figures (use only these numbers): {data}",
            t = info.ticker,
            qa = qa_text,
            data = data_block
        );
        match crate::llm::complete(
            &settings_now,
            "You are an equity research assistant. Answer concisely using only the supplied verified figures. Not investment advice.",
            &prompt,
            500,
        )
        .await
        {
            Ok(t) => t,
            Err(_) => deterministic_qa(&info, quote.as_ref(), cons, &latest_r, &peer_median, &qa_text),
        }
    } else {
        deterministic_qa(
            &info,
            quote.as_ref(),
            cons,
            &latest_r,
            &peer_median,
            &qa_text,
        )
    };
    let qa_feed = if qa_text.is_empty() {
        format!(
            r##"<div class="qa-msg qa-msg-bot">{}</div>"##,
            esc(&qa_answer)
        )
    } else {
        format!(
            r##"<div class="qa-msg qa-msg-user">{}</div><div class="qa-msg qa-msg-bot">{}</div>"##,
            esc(&qa_text),
            esc(&qa_answer)
        )
    };
    let qa_chips = ["Valuation summary", "Margin trend", "Peer check"]
        .iter()
        .map(|label| {
            let enc = percent_encoding::utf8_percent_encode(
                label,
                percent_encoding::NON_ALPHANUMERIC,
            )
            .to_string();
            format!(
                r##"<a class="chip-btn" href="/stock/{}?market={}&amp;lang={}&amp;qa={}">{label}</a>"##,
                info.ticker,
                market.as_str(),
                lang_s,
                enc,
            )
        })
        .collect::<String>();

    let news_scored: Vec<(NewsItem, u32, u32)> = news_items
        .iter()
        .map(|n| {
            let title_l = n.title.to_lowercase();
            let mut rel: i64 = 0;
            if title_l.contains(&info.ticker.to_lowercase()) {
                rel += 55;
            }
            for a in &info.aliases {
                if title_l.contains(&a.to_lowercase()) {
                    rel += 30;
                    break;
                }
            }
            if n.official {
                rel += 15;
            }
            let age_h = chrono::DateTime::parse_from_rfc2822(&n.published)
                .ok()
                .map(|dt| (chrono::Utc::now().timestamp() - dt.timestamp()) / 3600);
            rel += match age_h {
                Some(h) if h < 24 => 15,
                Some(h) if h < 72 => 10,
                Some(h) if h < 168 => 5,
                _ => 0,
            };
            let rel = rel.clamp(5, 99) as u32;
            let src_l = n.source.to_lowercase();
            let conf: u32 = if n.official {
                95
            } else if [
                "kontan",
                "cnbc",
                "bisnis",
                "investing",
                "bloomberg",
                "reuters",
                "marketwatch",
                "yahoo finance",
                "jakarta post",
                "detik",
                "kompas",
                "ajaib",
                "idx",
            ]
            .iter()
            .any(|s| src_l.contains(s))
            {
                85
            } else {
                65
            };
            (n.clone(), rel, conf)
        })
        .collect();
    let news_avg_rel: u32 = if news_scored.is_empty() {
        0
    } else {
        news_scored.iter().map(|x| x.1).sum::<u32>() / news_scored.len() as u32
    };
    let news_official_count = news_scored.iter().filter(|x| x.0.official).count();
    let news_latest_age: String = news_scored
        .iter()
        .filter_map(|(n, _, _)| chrono::DateTime::parse_from_rfc2822(&n.published).ok())
        .max()
        .map(|dt| {
            let h = (chrono::Utc::now().timestamp() - dt.timestamp()) / 3600;
            if h < 1 {
                "<1h".to_string()
            } else if h < 48 {
                format!("{h}h")
            } else {
                format!("{}d", h / 24)
            }
        })
        .unwrap_or_else(|| "n/a".to_string());
    let news_metrics_html = format!(
        r##"<div class="news-metrics"><span>Avg relevance <strong>{}%</strong></span><span>Official filings <strong>{}</strong></span><span>Latest <strong>{}</strong></span></div>"##,
        news_avg_rel,
        news_official_count,
        esc(&news_latest_age)
    );
    let news_html = if news_scored.is_empty() {
        format!(
            r##"<p class="muted small">{}</p>"##,
            pick(
                "No related news fetched right now (Yahoo RSS / IDX announcements unavailable).",
                "Berita terkait tidak tersedia saat ini (Yahoo RSS / pengumuman IDX tidak terjangkau).",
                lang
            )
        )
    } else {
        let mut s = String::new();
        for (n, rel, conf) in news_scored.iter().take(12) {
            let tags: String = n
                .tags
                .iter()
                .map(|t| format!(r##"<span class="badge">{}</span>"##, esc(t)))
                .collect();
            let official = if n.official {
                r##"<span class="badge badge-official">Official filing</span>"##
            } else {
                ""
            };
            s.push_str(&format!(
                r##"<article class="news-item"><a class="title" href="{}" target="_blank" rel="noopener">{}</a><div class="news-meta"><span>{}</span><span>{}</span>{}{}<span class="scorechip" title="Relevance score">{rel}% match</span><span class="scorechip ghost" title="Source confidence">{conf}% conf</span></div>{}</article>"##,
                esc(&n.link),
                esc(&n.title),
                esc(&n.source),
                esc(&n.published),
                official,
                tags,
                if n.summary.is_empty() {
                    String::new()
                } else {
                    format!(r##"<p class="summary">{}</p>"##, esc(&n.summary))
                }
            ));
        }
        s
    };

    let price_s = quote
        .as_ref()
        .and_then(|q| q.price)
        .map(|p| fmt_commas(p, 2))
        .unwrap_or_else(|| "n/a".into());
    let cur = quote
        .as_ref()
        .map(|x| x.currency.clone())
        .filter(|c| !c.is_empty())
        .unwrap_or_else(|| info.market.currency().to_string());
    let fetched_s = quote
        .as_ref()
        .map(|q| esc(&q.fetched_at))
        .unwrap_or_default();

    let step_state = |done: bool| -> String {
        if done {
            pick("Done", "Selesai", lang)
        } else {
            pick("Pending", "Menunggu", lang)
        }
    };
    let layer_note = if !l1_done {
        pick(
            "Layer 1 (Financial baseline): pending an audited financial-statement PDF. Upload it in the right rail or use Auto-download.",
            "Lapis 1 (Baseline keuangan): menunggu PDF laporan keuangan auditan. Unggah di panel kanan atau gunakan Unduh otomatis.",
            lang,
        )
    } else if !l2_done {
        pick(
            "Layer 1 loaded from audited statements. Layer 2 pending: upload the annual report so management's explanation can be checked against the numbers.",
            "Lapis 1 termuat dari laporan keuangan auditan. Lapis 2 menunggu: unggah laporan tahunan agar penjelasan manajemen dapat diperiksa terhadap angka.",
            lang,
        )
    } else if !l3_done {
        pick(
            "Layers 1-2 loaded. Layer 3 pending: upload the sustainability report to stress-test ESG exposures.",
            "Lapis 1-2 termuat. Lapis 3 menunggu: unggah laporan keberlanjutan untuk menguji eksposur ESG.",
            lang,
        )
    } else {
        pick(
            "All three layers loaded: baseline, management explanation, and ESG disclosure. Valuation below uses these as inputs.",
            "Ketiga lapis termuat: baseline, penjelasan manajemen, dan pengungkapan ESG. Valuasi di bawah memakai ketiganya sebagai input.",
            lang,
        )
    };

    let err_banner = match &q.err {
        Some(e) => format!(
            r##"<div class="notice warn"><strong>{}</strong> {}</div>"##,
            pick(
                "Could not complete that action.",
                "Tindakan itu tidak dapat diselesaikan.",
                lang
            ),
            esc(e)
        ),
        None => String::new(),
    };
    let uploaded_banner = if q.saved.is_some() {
        format!(
            r##"<div class="notice"><strong>✓</strong> {}</div><script>setTimeout(function(){{var el=document.getElementById('upload-panel');if(el)el.scrollIntoView({{block:'start'}});}},120);</script>"##,
            pick(
                "Filings loaded. Ratios and tables below now use your filing.",
                "Filing termuat. Rasio dan tabel di bawah kini memakai filing Anda.",
                lang
            )
        )
    } else {
        String::new()
    };

    let warn_banner = match &q.warn {
        Some(w) if !w.trim().is_empty() => format!(
            r##"<div class="notice warn"><strong>{}</strong> {}</div>"##,
            pick(
                "Completed with warnings:",
                "Selesai dengan peringatan:",
                lang
            ),
            esc(w)
        ),
        _ => String::new(),
    };

    let fin_conf: u32 = if statements.is_empty() {
        0
    } else {
        let mut sc: u32 = 35;
        sc += match statements.len() {
            n if n >= 5 => 30,
            n if n >= 3 => 22,
            _ => 12,
        };
        let last = statements.last().unwrap();
        if last.total_assets.is_some() && last.total_equity.is_some() {
            sc += 15;
        }
        if last.cfo.is_some() {
            sc += 10;
        }
        if last.source.contains("PDF") {
            sc += 5;
        } else {
            sc += 3;
        }
        sc.min(98)
    };
    let annual_conf: u32 = if mda_text.trim().is_empty() {
        0
    } else {
        let mut sc: u32 = 40;
        sc += match claims.len() {
            n if n >= 3 => 25,
            n if n >= 1 => 15,
            _ => 5,
        };
        let verified = claims.iter().filter(|c| c.status == "verified").count() as u32;
        if !claims.is_empty() {
            sc += verified * 20 / claims.len() as u32;
        }
        if !risk_text.trim().is_empty() {
            sc += 10;
        }
        sc.min(98)
    };
    let esg_conf: u32 = if sustainability_text.trim().is_empty() {
        0
    } else {
        let total = esg_issues.len().max(1) as u32;
        let disclosed = esg_issues.iter().filter(|e| e.traffic != "grey").count() as u32;
        let mut sc: u32 = 40 + disclosed * 35 / total;
        if esg_issues
            .iter()
            .any(|e| e.evidence.chars().any(|c| c.is_ascii_digit()))
        {
            sc += 10;
        }
        if esg_issues.len() >= 4 {
            sc += 10;
        } else {
            sc += 5;
        }
        sc.min(98)
    };
    let fin_summary: String = if statements.len() >= 2 {
        let first = &statements[0];
        let last = statements.last().unwrap();
        let span = (last.fiscal_year - first.fiscal_year).max(1) as f64;
        let cagr = match (
            first.revenue.or(first.interest_income),
            last.revenue.or(last.interest_income),
        ) {
            (Some(a), Some(b)) if a > 0.0 && b > 0.0 => (b / a).powf(1.0 / span) - 1.0,
            _ => 0.0,
        };
        let avg_roe = {
            let vals: Vec<f64> = ratios_all.iter().filter_map(|r| r.roe).collect();
            if vals.is_empty() {
                0.0
            } else {
                vals.iter().sum::<f64>() / vals.len() as f64
            }
        };
        let cum_fcf: f64 = statements
            .iter()
            .filter_map(|s| match (s.cfo, s.capex) {
                (Some(c), Some(k)) => Some(c - k.abs()),
                (Some(c), None) => Some(c),
                _ => None,
            })
            .sum();
        let nd = latest_r.net_debt_ebitda;
        let fy_span = format!("FY{}–FY{}", first.fiscal_year, last.fiscal_year);
        pick(
            &format!(
                "Revenue CAGR {:.1}% ({}) · Avg ROE {:.1}% · Cumulative FCF {} · Net debt/EBITDA {}",
                cagr * 100.0,
                fy_span,
                avg_roe * 100.0,
                fmt_money(Some(cum_fcf), &last.currency),
                fmt_num(nd, 2)
            ),
            &format!(
                "CAGR pendapatan {:.1}% ({}) · ROE rata-rata {:.1}% · Total FCF {} · Utang neto/EBITDA {}",
                cagr * 100.0,
                fy_span,
                avg_roe * 100.0,
                fmt_money(Some(cum_fcf), &last.currency),
                fmt_num(nd, 2)
            ),
            lang,
        )
    } else {
        String::new()
    };
    let layer2_summary: String = if claims.is_empty() {
        String::new()
    } else {
        let first = &claims[0].claim;
        let snippet: String = first.chars().take(170).collect();
        pick(
            &format!(
                "Top driver: '{}' · {} quantified claims checked",
                snippet,
                claims.len()
            ),
            &format!(
                "Pendorong utama: '{}' · {} klaim kuantitatif diperiksa",
                snippet,
                claims.len()
            ),
            lang,
        )
    };
    let layer3_summary: String = if esg_issues.is_empty() {
        String::new()
    } else {
        let red = esg_issues.iter().filter(|e| e.traffic == "red").count();
        let amber = esg_issues.iter().filter(|e| e.traffic == "amber").count();
        let grey = esg_issues.iter().filter(|e| e.traffic == "grey").count();
        pick(
            &format!(
                "{} red · {} amber · {} undisclosed material ESG issues",
                red, amber, grey
            ),
            &format!(
                "{} merah · {} kuning · {} isu ESG material belum diungkap",
                red, amber, grey
            ),
            lang,
        )
    };
    let upload_btn_label = if l1_done || l2_done || l3_done {
        pick("Analyze", "Analisis", lang)
    } else {
        pick("Upload and analyze", "Unggah dan analisis", lang)
    };

    let job_panel_html = match &q.job {
        Some(job_id) if !job_id.is_empty() => format!(
            r##"<section class="panel" id="jobPanel" data-job-id="{}">
      <div class="panel-head"><h2>Analyzing filings</h2><span class="small muted" id="jobStage">Starting…</span></div>
      <div class="progress-track"><div class="progress-bar" id="jobBar" style="width:5%"></div></div>
      <ul class="job-stages"><li data-min="20">Statements</li><li data-min="45">Balance data</li><li data-min="65">Annual report &amp; ESG</li><li data-min="85">Analyzing</li><li data-min="100">Done</li></ul>
      <p class="small muted" id="jobNote" style="margin-top:8px">Downloading and extracting documents — large annual reports can take a minute.</p>
      <script>(function(){{var panel=document.getElementById('jobPanel');if(!panel)return;var id=panel.dataset.jobId;var bar=document.getElementById('jobBar');var stage=document.getElementById('jobStage');var note=document.getElementById('jobNote');document.querySelectorAll('#uploadSubmitBtn,#autoDlBtn').forEach(function(b){{b.disabled=true;}});if(panel)panel.scrollIntoView({{block:'start'}});function poll(){{fetch('/job/'+id+'/status').then(function(r){{if(!r.ok)throw new Error('nf');return r.json();}}).then(function(s){{if(bar)bar.style.width=s.pct+'%';document.querySelectorAll('#jobPanel .job-stages li').forEach(function(li){{var min=+li.dataset.min;li.classList.toggle('is-done',!!s.done||s.pct>min);li.classList.toggle('is-active',!s.done&&s.pct>=min);}});if(stage)stage.textContent=s.stage||'';if(s.done){{if(s.error){{if(note)note.textContent='Failed: '+s.error;if(bar)bar.classList.add('error');}}else{{if(note)note.textContent='Done — refreshing…';var p=new URLSearchParams(location.search);p.delete('job');p.set('saved','1');if(s.note)p.set('warn',s.note);setTimeout(function(){{location.search=p.toString();}},350);}}}}else{{setTimeout(poll,800);}}}}).catch(function(){{if(note)note.textContent='Status unavailable — refresh the page in a moment to see loaded filings.';}});}}poll();}})();</script>
    </section>"##,
            esc(job_id)
        ),
        _ => String::new(),
    };
    let model_btn_html = if statements.is_empty() {
        format!(
            r##"<span class="btn disabled" aria-disabled="true" title="{}">{}</span>"##,
            esc(&pick(
                "Upload or auto-download financial statements first",
                "Unggah atau unduh otomatis laporan keuangan terlebih dahulu",
                lang
            )),
            pick("Download model (.xlsx)", "Unduh model (.xlsx)", lang)
        )
    } else {
        format!(
            r##"<a class="btn" href="/model/{}?market={}">{}</a>"##,
            esc(&info.ticker),
            market.as_str(),
            pick("Download model (.xlsx)", "Unduh model (.xlsx)", lang)
        )
    };

    let doc_status_html = {
        // Real local files (data/raw/<TICKER>/*.pdf) so the panel shows
        // exactly what auto-download/upload brought onto this device.
        let raw_dir = std::path::PathBuf::from(format!("data/raw/{}", info.ticker));
        let mut local_pdfs: Vec<(String, u64)> = Vec::new();
        if let Ok(rd) = std::fs::read_dir(&raw_dir) {
            for e in rd.flatten() {
                let p = e.path();
                let is_pdf = p.extension().map(|x| x == "pdf").unwrap_or(false);
                if is_pdf {
                    if let Some(name) = p.file_name() {
                        let kb = e.metadata().map(|m| m.len() / 1024).unwrap_or(0);
                        local_pdfs.push((name.to_string_lossy().to_string(), kb));
                    }
                }
            }
        }
        local_pdfs.sort();
        let size_s = |kb: u64| -> String {
            if kb >= 1024 {
                format!("{:.1} MB", kb as f64 / 1024.0)
            } else {
                format!("{kb} KB")
            }
        };
        let file_li = |name: &str, meta: &str| -> String {
            let meta_html = if meta.is_empty() {
                String::new()
            } else {
                format!(r##" <span class="muted">· {}</span>"##, esc(meta))
            };
            format!(
                r##"<li><span class="fname">{}</span>{}</li>"##,
                esc(name),
                meta_html
            )
        };
        let list_html = |items: &str| -> String {
            if items.is_empty() {
                String::new()
            } else {
                format!(r##"<ul class="file-list">{}</ul>"##, items)
            }
        };
        let row = |label: &str, done: bool, detail: &str, files: &str| -> String {
            format!(
                r##"<div class="bench-row"><span>{}</span><span class="badge {}">{}</span></div><p class="small muted" style="margin-bottom:4px">{}</p>{}"##,
                label,
                if done { "green" } else { "amber" },
                if done {
                    pick("Done", "Selesai", lang)
                } else {
                    pick("Pending", "Menunggu", lang)
                },
                detail,
                files
            )
        };
        let pending_detail = pick(
            "Not downloaded yet — use Auto-download or upload below",
            "Belum diunduh — gunakan Unduh otomatis atau unggah di bawah",
            lang,
        );
        // --- financial statements ---
        let (fin_detail, fin_files) = if statements.is_empty() {
            (
                pick(
                    "No statements yet — use Auto-download or upload a PDF",
                    "Belum ada laporan — gunakan Unduh otomatis atau unggah PDF",
                    lang,
                ),
                String::new(),
            )
        } else {
            let first = &statements[0];
            let last = statements.last().unwrap();
            let src_short = short_source(&last.source);
            let detail = pick(
                &format!(
                    "{} statements · FY{}–FY{} · {}",
                    statements.len(),
                    first.fiscal_year,
                    last.fiscal_year,
                    src_short
                ),
                &format!(
                    "{} laporan · FY{}–FY{} · {}",
                    statements.len(),
                    first.fiscal_year,
                    last.fiscal_year,
                    src_short
                ),
                lang,
            );
            let mut items = String::new();
            match local_pdfs.iter().find(|(n, _)| n.contains("_financial")) {
                Some((name, kb)) => items.push_str(&file_li(name, &size_s(*kb))),
                None => {
                    for s in statements.iter().rev().take(5) {
                        items.push_str(&file_li(
                            &format!("FY{} statement", s.fiscal_year),
                            &short_source(&s.source),
                        ));
                    }
                    if statements.len() > 5 {
                        items.push_str(&format!(
                            r##"<li class="muted">+{} more years</li>"##,
                            statements.len() - 5
                        ));
                    }
                }
            }
            (detail, list_html(&items))
        };
        // --- annual report (MD&A + risk) ---
        let (ann_detail, ann_files) = if l2_done {
            let mut parts: Vec<String> = vec![pick("1 file", "1 berkas", lang).to_string()];
            if !mda_text.is_empty() {
                parts.push("MD&A".to_string());
            }
            if !risk_text.is_empty() {
                parts.push(pick("Risk factors", "Faktor risiko", lang).to_string());
            }
            let detail = parts.join(" · ");
            let items = match local_pdfs.iter().find(|(n, _)| n.contains("_annual")) {
                Some((name, kb)) => file_li(name, &size_s(*kb)),
                None => file_li(
                    if market == Market::Us {
                        "SEC EDGAR 10-K"
                    } else {
                        "Annual report"
                    },
                    if market == Market::Us {
                        "online · EDGAR"
                    } else {
                        "stored in database"
                    },
                ),
            };
            (detail, list_html(&items))
        } else {
            (pending_detail.clone(), String::new())
        };
        // --- sustainability report ---
        let (esg_detail, esg_files) = if l3_done {
            let detail = pick(
                "1 file · Sustainability report",
                "1 berkas · Laporan keberlanjutan",
                lang,
            );
            let items = match local_pdfs.iter().find(|(n, _)| n.contains("_esg")) {
                Some((name, kb)) => file_li(name, &size_s(*kb)),
                None => file_li("Sustainability report", "stored in database"),
            };
            (detail.to_string(), list_html(&items))
        } else {
            (pending_detail.clone(), String::new())
        };
        format!(
            "{}{}{}",
            row("Financial statements", l1_done, &fin_detail, &fin_files),
            row("Annual report", l2_done, &ann_detail, &ann_files),
            row("Sustainability report", l3_done, &esg_detail, &esg_files)
        )
    };

    let fin_summary_html = if fin_summary.is_empty() {
        String::new()
    } else {
        format!(
            r##"<p class="small muted layer-summary">{}</p>"##,
            esc(&fin_summary)
        )
    };
    let layer2_summary_html = if layer2_summary.is_empty() {
        String::new()
    } else {
        format!(
            r##"<p class="small muted layer-summary">{}</p>"##,
            esc(&layer2_summary)
        )
    };
    let layer3_summary_html = if layer3_summary.is_empty() {
        String::new()
    } else {
        format!(
            r##"<p class="small muted layer-summary">{}</p>"##,
            esc(&layer3_summary)
        )
    };
    let body = format!(
        r##"{err_banner}{uploaded_banner}{warn_banner}{job_panel_html}
{bench_strip}
<div class="terminal-grid">
  <div class="col-stack">
    <section class="panel" id="overview">
      <div class="stock-top">
        <div class="stock-identity">
          <div class="stock-title-row"><span class="stock-ticker-lg">{ticker}</span><span class="stock-company">{name}</span></div>
          <div class="meta-strip"><span>{sector}</span><span>{cur}</span><a href="https://www.google.com/finance/quote/{google}" target="_blank" rel="noopener">Google Finance</a><a href="https://teknikal.id/stocks/{yf}" target="_blank" rel="noopener">Teknikal.id</a><a href="https://ihsg.midoriresearch.com/" target="_blank" rel="noopener">Midori IHSG</a></div>
        </div>
        <div class="stock-actions">
          <a class="btn btn-primary" href="/report/{ticker}?market={market}&amp;lang={l}">{dl_report}</a>
          {model_btn_html}
        </div>
      </div>
      <div class="price-strip">
        <div class="price-main"><span class="price-big">{price}</span><span class="secondary">{cur}</span><span class="delta {dcls}">{chg}</span></div>
        <span class="small muted">{fetched}</span>
      </div>
      <div class="stepper">
        <a class="step-btn{done1}" href="#financials"><span class="step-title">1. Financial baseline</span><span class="step-state">{state1}</span></a>
        <a class="step-btn{done2}" href="#layer2"><span class="step-title">2. Annual reports</span><span class="step-state">{state2}</span></a>
        <a class="step-btn{done3}" href="#layer3"><span class="step-title">3. ESG stress test</span><span class="step-state">{state3}</span></a>
      </div>
      <div class="chart-toolbar">
        <div class="chart-controls-left"><span class="segmented">{tf_group}</span></div>
        <div class="chart-controls-right"><span class="segmented">{cmode_group}</span><span class="segmented">{scale_group}</span><span class="segmented">{sma_link}</span></div>
      </div>
      <div class="ohlc-readout mono">{ohlc_html}</div>
      <div class="chart-stage">{chart_html}</div>
      <div class="layer-note" id="layer-note">{layer_note}</div>
    </section>
    <div class="analytics-row">
      <section class="panel" id="financials">
        <div class="panel-head"><h2>Financials and ratios ({fin_years})</h2><span class="head-right"><span class="confchip" title="Statement coverage confidence">{fin_conf}%</span><span class="segmented">{years_group}</span></span></div>
        {fin_summary_html}
        {fin_html}
        <p class="small muted" style="margin-top:8px">{fin_note}</p>
      </section>
      <section class="panel">
        <div class="panel-head"><h2>Valuation and peer snapshot</h2><a class="btn btn-sm" href="/comps?market={market}&amp;tickers={ticker},{peers_csv}&amp;lang={l}">Full comps</a></div>
        {val_strip}
        <div class="table-wrap"><table><thead><tr><th>Peer</th><th class="num">Price</th><th class="num">Day %</th></tr></thead><tbody>{peer_rows}</tbody></table></div>
      </section>
    </div>
    <section class="panel" id="layer2">
      <div class="panel-head"><h2>2. Annual reports</h2><span class="head-right"><span class="confchip" title="MD&A evidence confidence">{annual_conf}%</span><span class="small muted">MD&amp;A claims vs statements</span></span></div>
      {layer2_summary_html}
      {layer2_html}
    </section>
    <section class="panel" id="layer3">
      <div class="panel-head"><h2>3. ESG stress test</h2><span class="head-right"><span class="confchip" title="ESG disclosure confidence">{esg_conf}%</span><span class="small muted">Sustainability disclosure</span></span></div>
      {layer3_summary_html}
      {layer3_html}
    </section>
  </div>
  <div class="col-stack">
    <section class="panel" id="watchlist">
      <div class="panel-head"><h2>Watchlist and pilot tickers</h2></div>
      <div class="watchlist-grid">{watch_pills}</div>
    </section>
    <section class="panel" id="ai-assistant">
      <div class="panel-head"><h2>AI assistant</h2><span class="small muted">Decisions powered by data</span></div>
      <div class="qa-feed" id="qa-feed">{qa_feed}</div>
      <div class="qa-chips">{qa_chips}</div>
      <form class="qa-form" method="get" action="/stock/{ticker}">
        <input type="hidden" name="market" value="{market}">
        <input type="hidden" name="lang" value="{l}">
        <input type="hidden" name="tf" value="{tf}">
        <input type="hidden" name="cmode" value="{cmode}">
        <input type="hidden" name="scale" value="{scale_v}">
        <input type="hidden" name="years" value="{years_n}">
        <input name="qa" placeholder="Ask about {ticker}..." aria-label="Ask about this stock" autocomplete="off">
        <button type="submit" class="btn btn-primary btn-sm">Ask</button>
      </form>
      <p class="small muted" style="margin-top:8px">{ai_note}</p>
    </section>
    <section class="panel" id="upload-panel">
      <div class="panel-head"><h2>Upload and analyze filing</h2></div>
      <p class="small muted" style="margin:0 0 4px">{input_files_label}</p>
      <div style="margin-bottom:12px">{doc_status_html}</div>
      <form class="upload-form" method="post" action="/upload" enctype="multipart/form-data">
        <input type="hidden" name="ticker" value="{ticker}">
        <input type="hidden" name="market" value="{market}">
        <input type="hidden" name="lang" value="{l}">
        <div class="dropzone">
          <div class="field"><label>Financial statements PDF *</label><input type="file" name="financial" accept=".pdf" required></div>
          <div class="field"><label>Annual report PDF (optional)</label><input type="file" name="annual" accept=".pdf"></div>
          <div class="field"><label>Sustainability report PDF (optional)</label><input type="file" name="esg" accept=".pdf"></div>
        </div>
        <button type="submit" class="btn btn-primary" id="uploadSubmitBtn">{upload_btn_label}</button>
      </form>
      <form method="post" action="/auto-download" style="margin-top:10px">
        <input type="hidden" name="ticker" value="{ticker}">
        <input type="hidden" name="market" value="{market}">
        <input type="hidden" name="lang" value="{l}">
        <button type="submit" class="btn" id="autoDlBtn" style="width:100%">{auto_dl}</button>
        <p class="small muted" style="margin-top:6px">{auto_dl_note}</p>
      </form>
    </section>
    <section class="panel" id="news">
      <div class="panel-head"><h2>Recent related news</h2><span class="badge">{news_count}</span></div>
      {news_metrics}
      <div class="news-list">{news}</div>
    </section>
  </div>
</div>"##,
        err_banner = err_banner,
        uploaded_banner = uploaded_banner,
        warn_banner = warn_banner,
        bench_strip = bench_strip,
        ticker = esc(&info.ticker),
        name = esc(&info.name),
        sector = esc(&info.sector),
        cur = cur,
        google = esc(&info.google_symbol),
        yf = esc(&info.yahoo_symbol),
        market = market.as_str(),
        l = lang_s,
        dl_report = pick("Download report (.md)", "Unduh laporan (.md)", lang),
        price = price_s,
        dcls = delta_class(quote.as_ref().and_then(|x| x.change_pct)),
        chg = pct_html(quote.as_ref().and_then(|x| x.change_pct)),
        fetched = fetched_s,
        done1 = if l1_done { " is-done" } else { "" },
        done2 = if l2_done { " is-done" } else { "" },
        done3 = if l3_done { " is-done" } else { "" },
        state1 = step_state(l1_done),
        state2 = step_state(l2_done),
        state3 = step_state(l3_done),
        tf_group = tf_group,
        cmode_group = cmode_group,
        scale_group = scale_group,
        sma_link = sma_link,
        tf = tf,
        cmode = cmode,
        scale_v = scale_v,
        years_n = years_n,
        ohlc_html = ohlc_html,
        chart_html = chart_html,
        layer_note = layer_note,
        fin_years = fin_years_label,
        years_group = years_group,
        fin_html = fin_html,
        fin_note = pick(
            "Ratios computed from audited statements. Upload more years of filings for a longer history.",
            "Rasio dihitung dari laporan keuangan auditan. Unggah filing tahun lainnya untuk riwayat lebih panjang.",
            lang,
        ),
        val_strip = val_strip,
        peer_rows = peer_rows,
        peers_csv = info.peers.join(","),
        layer2_html = layer2_html,
        layer3_html = layer3_html,
        watch_pills = watch_pills,
        qa_feed = qa_feed,
        qa_chips = qa_chips,
        ai_note = if settings_now.has_key() {
            pick(
                "AI key configured: questions use your model with verified figures only.",
                "Kunci AI terkonfigurasi: pertanyaan memakai model Anda dengan angka terverifikasi saja.",
                lang,
            )
        } else {
            pick(
                "Add an API key in Settings for AI answers; deterministic summary works without one.",
                "Tambahkan kunci API di Pengaturan untuk jawaban AI; ringkasan deterministik berfungsi tanpa kunci.",
                lang,
            )
        },
        auto_dl = pick("Auto-download filings", "Unduh filing otomatis", lang),
        auto_dl_note = pick(
            "US tickers download from SEC EDGAR. IDX tickers load annual statements from Yahoo (IDX disclosures as fallback), then analyze.",
            "Ticker AS diunduh dari SEC EDGAR. Ticker IDX memuat laporan tahunan dari Yahoo (pengungkapan IDX sebagai cadangan), lalu dianalisis.",
            lang,
        ),
        news = news_html,
        news_metrics = news_metrics_html,
        fin_conf = fin_conf,
        annual_conf = annual_conf,
        esg_conf = esg_conf,
        fin_summary_html = fin_summary_html,
        layer2_summary_html = layer2_summary_html,
        layer3_summary_html = layer3_summary_html,
        news_count = news_items.len(),
        doc_status_html = doc_status_html,
        input_files_label = pick(
            "Input files on this device:",
            "Berkas input di perangkat ini:",
            lang
        ),
        upload_btn_label = upload_btn_label,
        job_panel_html = job_panel_html,
        model_btn_html = model_btn_html,
    );
    Html(page(&info.ticker, lang, &body))
}

fn fill_missing(dst: &mut FinancialStatement, src: &FinancialStatement) {
    macro_rules! fill {
        ($f:ident) => {
            if dst.$f.is_none() || (dst.$f == Some(0.0) && src.$f.is_some() && src.$f != Some(0.0))
            {
                dst.$f = src.$f;
            }
        };
    }
    fill!(revenue);
    fill!(cogs);
    fill!(gross_profit);
    fill!(operating_income);
    fill!(ebitda);
    fill!(depreciation);
    fill!(interest_expense);
    fill!(interest_income);
    fill!(tax_expense);
    fill!(pretax_income);
    fill!(net_income);
    fill!(other_income);
    fill!(total_assets);
    fill!(total_liabilities);
    fill!(total_equity);
    fill!(cash);
    fill!(receivables);
    fill!(inventory);
    fill!(payables);
    fill!(total_debt);
    fill!(current_assets);
    fill!(current_liabilities);
    fill!(capex);
    fill!(cfo);
    fill!(dividends_paid);
    fill!(shares_outstanding);
    fill!(net_ppe);
    fill!(loans);
    fill!(deposits);
    fill!(operating_expense);
    fill!(car);
    fill!(npl_gross);
    if src.is_bank {
        dst.is_bank = true;
    }
}

async fn auto_download(
    State(state): State<Arc<AppState>>,
    axum::Form(form): axum::Form<std::collections::HashMap<String, String>>,
) -> Redirect {
    let ticker = form
        .get("ticker")
        .cloned()
        .unwrap_or_else(|| "BBCA".to_string())
        .to_uppercase();
    let market_s = form
        .get("market")
        .cloned()
        .unwrap_or_else(|| "IDX".to_string());
    let lang_s = form
        .get("lang")
        .cloned()
        .unwrap_or_else(|| "en".to_string());
    let market = if market_s.trim().to_uppercase() == "US" {
        Market::Us
    } else {
        Market::Idx
    };
    let base = format!(
        "/stock/{}?market={}&lang={}",
        ticker,
        market.as_str(),
        lang_s
    );
    use anyhow::Context as _;
    let job_id = new_job(&state);
    let state2 = state.clone();
    let job_id2 = job_id.clone();
    let settings = state2.settings.read().unwrap().clone();
    tokio::spawn(async move {
        job_set(&state2, &job_id2, "Downloading financial statements…", 20);
        let result: Result<()> = async {
        if market == Market::Us {
            let mut info = lookup(&ticker, Some(Market::Us))
                .unwrap_or_else(|| crate::tickers::generic(&ticker, Market::Us));
            if info.cik.is_none() {
                let map = crate::sec::ticker_map().await?;
                if let Some((cik, _)) = map.get(&ticker) {
                    info.cik = Some(cik.clone());
                }
            }
            let cik = info
                .cik
                .context("No SEC CIK found for this US ticker".to_string())?;
            let stmts = crate::sec::fetch_statements(&ticker, &cik).await?;
            if stmts.is_empty() {
                anyhow::bail!("SEC returned no statements for {ticker}");
            }
            for s in &stmts {
                let _ = state2.db.upsert_statement(s);
            }
            if let Ok((mda, risk)) = crate::sec::fetch_filing_sections(&cik).await {
                let _ = state2.db.upsert_section(&ticker, Market::Us, "mda", &mda);
                let _ = state2.db.upsert_section(&ticker, Market::Us, "risk", &risk);
            }
            job_set(&state2, &job_id2, "SEC filing sections loaded", 70);
            Ok(())
        } else {
            let info = lookup(&ticker, Some(Market::Idx))
                .unwrap_or_else(|| crate::tickers::generic(&ticker, Market::Idx));
            // Primary path: Yahoo structured annual statements. idx.co.id
            // disclosure endpoints are Cloudflare-blocked (403) from many
            // networks, so they are only a fallback.
            let mut yahoo_stmts = crate::yahoo::fetch_financials(
                &info.yahoo_symbol,
                &ticker,
                Market::Idx,
                info.is_bank,
                &info.name,
            )
            .await
            .unwrap_or_default();
            if !yahoo_stmts.is_empty() {
                // Merge StockAnalysis balance sheet + cash flow (Yahoo has
                // neither for .JK tickers) by fiscal year.
                if let Ok(sa_map) = crate::stockanalysis::fetch_balance_cashflow(&ticker).await {
                    for s in yahoo_stmts.iter_mut() {
                        if let Some(sa) = sa_map.get(&s.fiscal_year) {
                            fill_missing(s, sa);
                        }
                    }
                    for (fy, sa) in &sa_map {
                        if !yahoo_stmts.iter().any(|s| s.fiscal_year == *fy) {
                            let mut sa = sa.clone();
                            sa.is_bank = info.is_bank;
                            sa.company_name = info.name.clone();
                            yahoo_stmts.push(sa);
                        }
                    }
                    yahoo_stmts.sort_by(|a, b| a.period_end.cmp(&b.period_end));
                }
                if let Ok(cons) = crate::yahoo::fetch_consensus_cached(&info.yahoo_symbol).await {
                    if let Some(sh) = cons.shares_outstanding {
                        for s in yahoo_stmts.iter_mut() {
                            if s.shares_outstanding.is_none() {
                                s.shares_outstanding = Some(sh);
                            }
                        }
                    }
                }
                for s in &yahoo_stmts {
                    let _ = state2.db.upsert_statement(s);
                }
                job_set(&state2, &job_id2, "Downloading annual report & sustainability…", 65);
                // Bundle: audited PDFs from IDX disclosures via the Python
                // worker (curl_cffi) — Layer 2/3 documents. Non-fatal.
                let outdir = std::path::PathBuf::from(format!("data/raw/{}", ticker));
                let bundle = crate::pdf_worker::fetch_idx_bundle(&ticker, &outdir)
                    .await
                    .unwrap_or_default();
                if bundle.financial.is_some() || bundle.annual.is_some() || bundle.esg.is_some() {
                    let req = crate::analysis::AnalysisRequest {
                        ticker: ticker.clone(),
                        market: Some(Market::Idx),
                        lang: Lang::parse(&lang_s),
                        pdf: bundle.financial.clone().map(std::path::PathBuf::from),
                        annual_pdf: bundle.annual.clone().map(std::path::PathBuf::from),
                        esg_pdf: bundle.esg.clone().map(std::path::PathBuf::from),
                        use_llm: false,
                        ..Default::default()
                    };
                    job_set(&state2, &job_id2, "Analyzing documents…", 85);
                    let _ = crate::analysis::analyze(&state2.db, &settings, &req).await;
                }
                // Surface partial downloads instead of silently finishing:
                // IDX often 403s the disclosure feed (Cloudflare).
                let secs = state2
                    .db
                    .get_sections(&ticker, Market::Idx)
                    .unwrap_or_default();
                let has_text = |k: &str| secs.get(k).map(|t| !t.trim().is_empty()).unwrap_or(false);
                let mut missing: Vec<&str> = Vec::new();
                if bundle.annual.is_none() && !has_text("mda") {
                    missing.push("annual report");
                }
                if bundle.esg.is_none() && !has_text("sustainability") {
                    missing.push("sustainability report");
                }
                if !missing.is_empty() {
                    let detail = bundle
                        .error
                        .as_deref()
                        .map(|e| format!(" ({e})"))
                        .unwrap_or_default();
                    job_set_note(
                        &state2,
                        &job_id2,
                        &format!(
                            "Statements saved, but the {} could not be downloaded from IDX{}. Upload the PDFs in the panel on the right instead.",
                            missing.join(" & "),
                            detail
                        ),
                    );
                }
                Ok(())
            } else {
                let links = crate::idx::find_pdf_links(&ticker).await.context(
                    "IDX disclosure search is unavailable right now (IDX bot protection often blocks automated requests). Upload the audited PDF in the panel above instead — it works for any ticker.",
                )?;
                let chosen = links
                    .iter()
                    .find(|u| {
                        let l = u.to_lowercase();
                        l.contains("keuangan") || l.contains("financial") || l.contains("laporan")
                    })
                    .or_else(|| links.first())
                    .with_context(|| {
                        format!(
                            "No statement PDF found in IDX disclosures for {ticker}. Upload the audited PDF instead."
                        )
                    })?;
                let dest_dir = std::path::PathBuf::from(format!("data/raw/{}", ticker));
                let dest = dest_dir.join("auto_financial.pdf");
                crate::idx::download_url(chosen, &dest).await?;
                let req = crate::analysis::AnalysisRequest {
                    ticker: ticker.clone(),
                    market: Some(Market::Idx),
                    lang: Lang::parse(&lang_s),
                    pdf: Some(dest),
                    use_llm: false,
                    ..Default::default()
                };
                job_set(&state2, &job_id2, "Analyzing documents…", 85);
                crate::analysis::analyze(&state2.db, &settings, &req).await?;
                Ok(())
            }
        }
    }
        .await;
        job_finish(&state2, &job_id2, result.err().map(|e| e.to_string()));
    });
    Redirect::to(&format!("{}&job={}", base, job_id))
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
            let (quote, cons) = tokio::join!(
                crate::yahoo::fetch_quote_light_cached(&info.yahoo_symbol),
                crate::yahoo::fetch_consensus_cached(&info.yahoo_symbol),
            );
            let quote = quote.ok();
            let cons = cons.ok();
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

    let m_idx = if market.as_str() == "IDX" {
        " selected"
    } else {
        ""
    };
    let m_us = if market.as_str() == "US" {
        " selected"
    } else {
        ""
    };
    let l_en = if lang.as_str() == "en" {
        " selected"
    } else {
        ""
    };
    let l_id = if lang.as_str() == "id" {
        " selected"
    } else {
        ""
    };
    let l_bi = if lang.as_str() == "bilingual" {
        " selected"
    } else {
        ""
    };
    let body = format!(
        r##"<h1>{}</h1>
<p class="sub">{}</p>
<form method="get" action="/comps" class="card" style="margin:16px 0">
  <div class="form-grid">
    <div class="field"><label>{}</label><input name="tickers" value="{}"></div>
    <div class="field"><label>{}</label><select name="market"><option value="IDX"{m_idx}>IDX (Indonesia)</option><option value="US"{m_us}>US</option></select></div>
    <div class="field"><label>{}</label><select name="lang"><option value="en"{l_en}>English</option><option value="id"{l_id}>Bahasa</option><option value="bilingual"{l_bi}>EN + ID</option></select></div>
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
        m_idx = m_idx,
        m_us = m_us,
        l_en = l_en,
        l_id = l_id,
        l_bi = l_bi,
    );
    Html(page("Comps", lang, &body))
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
    let sp_opts = [
        ("llm-native", "LLM-native / none"),
        ("tavily", "Tavily"),
        ("brave", "Brave Search"),
    ]
    .iter()
    .map(|(v, label)| {
        let sel = if s.search_provider == *v {
            " selected"
        } else {
            ""
        };
        format!(r##"<option value="{v}"{sel}>{label}</option>"##)
    })
    .collect::<String>();
    let key_url = s.provider.key_help_url();
    let key_help_label = pick("Get a key", "Dapatkan kunci", lang);
    let key_none_text = pick(
        "No key needed — local/custom endpoint",
        "Tidak perlu kunci — endpoint lokal/kustom",
        lang,
    );
    let key_help_html = format!(
        r##"<div class="hint" id="keyHelpHint">{}: <a id="keyHelpLink" href="{}" target="_blank" rel="noopener"{}>{}</a><span id="keyHelpNone"{}>{}</span></div>"##,
        key_help_label,
        key_url,
        if key_url.is_empty() {
            " style=\"display:none\""
        } else {
            ""
        },
        key_help_label,
        if key_url.is_empty() {
            ""
        } else {
            " style=\"display:none\""
        },
        key_none_text,
    );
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
  <div class="field"><label>{}</label><select name="provider" id="providerSelect">{opts}</select>
    {key_help_html}</div>
  <div class="field"><label>{}</label><input name="model" value="{}">
    <div class="hint">{}</div></div>
  <div class="field"><label>{}</label><input name="base_url" value="{}" placeholder="https://api.openai.com/v1">
    <div class="hint">{}</div></div>
  <div class="field"><label>{}</label><input name="api_key" type="password" autocomplete="off" placeholder="{}">
    <div class="hint">{}: {}</div></div>
  <div class="field"><label>{}</label><select name="search_provider">{sp_opts}</select>
    <div class="hint">{}</div></div>
  <div class="field"><label>{}</label><input name="search_key" type="password" autocomplete="off" placeholder="{}"></div>
 </div>
 <label class="small" style="display:block;margin-top:10px"><input type="checkbox" name="remember" value="1"> {}</label>
 <p style="margin-top:12px;display:flex;gap:10px;flex-wrap:wrap">
   <button type="submit">{}</button>
   <button class="secondary" type="submit" formaction="/settings/test">{}</button>
 </p>
</form>
<script>(function(){{var sel=document.getElementById('providerSelect');var a=document.getElementById('keyHelpLink');var n=document.getElementById('keyHelpNone');if(!sel||!a)return;var urls={{gemini:'https://aistudio.google.com/apikey',openai:'https://platform.openai.com/api-keys',anthropic:'https://console.anthropic.com/settings/keys',openrouter:'https://openrouter.ai/keys'}};function upd(){{var u=urls[sel.value];if(u){{a.href=u;a.style.display='';if(n)n.style.display='none';}}else{{a.style.display='none';if(n)n.style.display='';}}}}sel.addEventListener('change',upd);upd();}})();</script>
<div class="notice" style="margin-top:16px"><strong>{}</strong><br>{}</div>"##,
        pick("Settings — API keys (BYOK)", "Pengaturan — Kunci API (BYOK)", lang),
        pick("Bring your own key: paste a Gemini, OpenAI, Claude, OpenRouter or local-model key. It is used only to call that provider from this machine, shown masked, and never committed to git. You can also set env vars (GEMINI_API_KEY, OPENAI_API_KEY, ANTHROPIC_API_KEY…) or use `idxresearch config`.",
             "Bawa kunci Anda sendiri: tempel kunci Gemini, OpenAI, Claude, OpenRouter, atau model lokal. Kunci hanya dipakai untuk memanggil provider tersebut dari mesin ini, ditampilkan tersamarkan, dan tidak pernah masuk ke git. Anda juga dapat memakai variabel lingkungan atau perintah `idxresearch config`.", lang),
        lang.as_str(),
        pick("LLM provider", "Provider LLM", lang),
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
        sp_opts = sp_opts,
        key_help_html = key_help_html,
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
    let job_id = new_job(&state);
    let state2 = state.clone();
    let job_id2 = job_id.clone();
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
    tokio::spawn(async move {
        job_set(&state2, &job_id2, "Extracting filing PDFs…", 30);
        let settings = state2.settings.read().unwrap().clone();
        let res = crate::analysis::analyze(&state2.db, &settings, &req).await;
        job_set(&state2, &job_id2, "Analyzing statements…", 85);
        job_finish(&state2, &job_id2, res.err().map(|e| e.to_string()));
    });
    Redirect::to(&format!(
        "/stock/{}?market={}&lang={}&job={}",
        ticker.to_uppercase(),
        market.as_str(),
        lang_s,
        job_id
    ))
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
                &a.peers,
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

async fn job_status(State(state): State<Arc<AppState>>, AxPath(id): AxPath<String>) -> Response {
    let jobs = state.jobs.lock().unwrap();
    match jobs.get(&id) {
        Some(j) => axum::Json(serde_json::json!({
            "stage": j.stage,
            "pct": j.pct,
            "done": j.done,
            "error": j.error,
            "note": j.note,
        }))
        .into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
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
        "inter-var.woff2" => FONT_INTER,
        "plex-sans-var.woff2" => FONT_SANS,
        "plex-mono-400.woff2" => FONT_MONO_400,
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
        jobs: std::sync::Mutex::new(std::collections::HashMap::new()),
    });
    let app = Router::new()
        .route("/", get(home))
        .route("/stock/{ticker}", get(stock_page))
        .route("/comps", get(comps_page))
        .route("/settings", get(settings_page))
        .route("/settings/save", post(settings_save))
        .route("/settings/test", post(settings_test))
        .route("/upload", post(upload))
        .route("/auto-download", post(auto_download))
        .route("/report/{ticker}", get(report_dl))
        .route("/model/{ticker}", get(model_dl))
        .route("/job/{id}/status", get(job_status))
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
