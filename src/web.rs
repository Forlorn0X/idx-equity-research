use crate::config::{mask_key, LlmProvider, Settings};
use crate::db::Db;
use crate::models::*;
use crate::tickers::{liquid_idx, lookup, TickerInfo};
use anyhow::Result;
use axum::{
    extract::{DefaultBodyLimit, Multipart, Path as AxPath, Query, Request, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{
        sse::{Event, KeepAlive, Sse},
        Html, IntoResponse, Redirect, Response,
    },
    routing::{get, post},
    Router,
};
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::{Arc, PoisonError};

const FAVICON_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><rect width="64" height="64" rx="14" fill="#0a0b0d"/><rect x="1" y="1" width="62" height="62" rx="13" fill="none" stroke="#25282e" stroke-width="1.5"/><g fill="#eceef0"><circle cx="15.5" cy="15.5" r="1.8"/><circle cx="26.5" cy="15.5" r="1.8"/><circle cx="37.5" cy="15.5" r="2.8"/><circle cx="48.5" cy="15.5" r="5.3"/><circle cx="15.5" cy="26.5" r="1.8"/><circle cx="26.5" cy="26.5" r="2.3"/><circle cx="37.5" cy="26.5" r="4.1"/><circle cx="48.5" cy="26.5" r="5.0"/><circle cx="15.5" cy="37.5" r="3.3"/><circle cx="26.5" cy="37.5" r="4.1"/><circle cx="37.5" cy="37.5" r="4.9"/><circle cx="48.5" cy="37.5" r="2.4"/><circle cx="15.5" cy="48.5" r="5.1"/><circle cx="26.5" cy="48.5" r="5.1"/><circle cx="37.5" cy="48.5" r="2.2"/><circle cx="48.5" cy="48.5" r="2.2"/></g></svg>"##;

const CSS: &str = include_str!("../assets/style.css");
const NAV_JS: &str = include_str!("../assets/nav.js");
const HALFTONE_JS: &str = include_str!("../assets/halftone.js");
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

/// Create a persistent job row (SQLite is the source of truth) and mirror it
/// into the in-memory map so in-process polling stays fast.
fn new_job_with(state: &AppState, kind: &str, ticker: &str, href: &str) -> String {
    let id = crate::jobs::create(&state.db, kind, ticker, href);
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
    crate::jobs::set(&state.db, id, stage, pct);
    if let Ok(mut map) = state.jobs.lock() {
        if let Some(j) = map.get_mut(id) {
            j.stage = stage.to_string();
            j.pct = pct;
            j.updated = std::time::Instant::now();
        }
    }
}

/// Log the full error server-side and return only a generic message to the browser.
fn internal_error(context: &str, err: impl std::fmt::Display) -> Response {
    eprintln!("[web] {context}: {err}");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        "Something went wrong while preparing the file. Please try again.",
    )
        .into_response()
}

/// Like [`internal_error`], but for analysis failures the user can retry or fix.
fn analysis_error(context: &str, err: impl std::fmt::Display) -> Response {
    eprintln!("[web] {context}: {err}");
    (
        StatusCode::UNPROCESSABLE_ENTITY,
        "Analysis failed. Check the ticker and try again.",
    )
        .into_response()
}

fn job_set_note(state: &AppState, id: &str, note: &str) {
    crate::jobs::set_note(&state.db, id, note);
    if let Ok(mut map) = state.jobs.lock() {
        if let Some(j) = map.get_mut(id) {
            j.note = Some(note.to_string());
            j.updated = std::time::Instant::now();
        }
    }
}

fn job_finish(state: &AppState, id: &str, error: Option<String>) {
    crate::jobs::finish(&state.db, id, error.clone());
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
        .replace('\'', "&#39;")
}

/// Strictly sanitize any ticker parameter before using it in file paths, subprocess args, or URLs.
fn sanitize_ticker(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .to_uppercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_' || *c == '.')
        .take(16)
        .collect();
    let trimmed = cleaned.trim_start_matches(['-', '.']);
    if trimmed.contains("..") {
        trimmed.replace("..", "")
    } else {
        trimmed.to_string()
    }
}

/// Only allow http:// or https:// external links (blocks javascript:, data:, vbscript:).
fn safe_http_url(url: &str) -> &str {
    let t = url.trim();
    if t.starts_with("https://") || t.starts_with("http://") {
        t
    } else {
        "#"
    }
}

async fn security_headers(req: Request, next: Next) -> Response {
    let mut resp = next.run(req).await;
    let h = resp.headers_mut();
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::X_FRAME_OPTIONS,
        HeaderValue::from_static("SAMEORIGIN"),
    );
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    h.insert(
        header::HeaderName::from_static("permissions-policy"),
        HeaderValue::from_static("camera=(), microphone=(), geolocation=()"),
    );
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'self'; img-src 'self' data: blob:; style-src 'self' 'unsafe-inline'; script-src 'self' 'unsafe-inline'; frame-src 'self' blob:; object-src 'self' blob:; connect-src 'self'; base-uri 'self'; form-action 'self'",
        ),
    );
    resp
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
    pub cmp: Option<String>,
    pub qa: Option<String>,
    pub job: Option<String>,
    pub saved: Option<String>,
    pub warn: Option<String>,
    pub test: Option<String>,
    pub err: Option<String>,
    pub idx: Option<String>,
    pub q: Option<String>,
    pub growth: Option<f64>,
    pub wacc: Option<f64>,
    pub terminal: Option<f64>,
}

// Task-local flag set by [`partial_nav`] for the duration of a request that
// asked for just the `#main-content` fragment (see `assets/nav.js`).
tokio::task_local! {
    static PARTIAL: bool;
}

fn is_partial_nav() -> bool {
    PARTIAL.try_with(|p| *p).unwrap_or(false)
}

async fn partial_nav(req: Request, next: Next) -> Response {
    let wants_fragment = req.headers().get("x-partial").is_some_and(|v| v == "1");
    if wants_fragment {
        PARTIAL.scope(true, next.run(req)).await
    } else {
        next.run(req).await
    }
}

/// True when a `Host` value names this machine (a loopback name, with or
/// without a port) or is a bare IP address. A public domain name is not.
fn host_is_local(host: &str) -> bool {
    let name = host.trim();
    let name = match name.rsplit_once(':') {
        Some((h, port)) if port.parse::<u16>().is_ok() => h,
        _ => name,
    };
    let name = name.trim_start_matches('[').trim_end_matches(']');
    if name.eq_ignore_ascii_case("localhost")
        || name.ends_with(".localhost")
        || name == "127.0.0.1"
        || name == "::1"
    {
        return true;
    }
    // A bare IP address is a direct connection, not a name that can be
    // re-pointed by DNS. It is accepted, and `serve` warns when it is not loopback.
    name.parse::<std::net::IpAddr>().is_ok()
}

/// Reject cross-site requests. The dashboard has no login, so this is the
/// gate that stops a web page open in the same browser from posting to
/// `/settings/save` (and pointing the key at another server), `/upload` or
/// the job routes. Browsers always send `Host`, and `Origin` on cross-site
/// writes, so a foreign origin or a foreign host name is refused here.
async fn same_origin_guard(req: Request, next: Next) -> Response {
    let host = req
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let origin = req
        .headers()
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let referer = req
        .headers()
        .get(header::REFERER)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    // Browsers always send Host; a test client may not. An absent Host is
    // allowed, a foreign one (DNS rebinding) is not.
    let host_ok = host.is_empty() || host_is_local(&host);
    let source_ok = match origin.as_deref().or(referer.as_deref()) {
        None => true,
        Some(url) => match url.split_once("://") {
            Some((_, rest)) => {
                let authority = rest.split('/').next().unwrap_or("");
                authority.eq_ignore_ascii_case(&host)
            }
            None => false,
        },
    };
    if host_ok && source_ok {
        return next.run(req).await;
    }
    (
        StatusCode::FORBIDDEN,
        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        "Forbidden: this request did not come from the local dashboard.",
    )
        .into_response()
}

fn lang_of(q: &Q) -> Lang {
    Lang::parse(q.lang.as_deref().unwrap_or("en"))
}
fn market_of(q: &Q, ticker: &str) -> Market {
    if let Some(m) = &q.market {
        let up = m.trim().to_uppercase();
        if up != "AUTO" && !up.is_empty() {
            return if up == "US" { Market::Us } else { Market::Idx };
        }
    }
    if ticker.trim().to_uppercase().ends_with(".JK") {
        return Market::Idx;
    }
    lookup(ticker, None)
        .map(|i| i.market)
        .unwrap_or(Market::Idx)
}

async fn resolve_ticker_and_market(q: &Q, ticker_raw: &str) -> (TickerInfo, Market) {
    let explicit_market = q.market.as_deref().and_then(|m| {
        let up = m.trim().to_uppercase();
        if up == "US" {
            Some(Market::Us)
        } else if up == "IDX" {
            Some(Market::Idx)
        } else {
            None
        }
    });
    if let Some(info) = lookup(ticker_raw, explicit_market) {
        if info.name != info.ticker || info.is_private || !info.peers.is_empty() {
            return (info.clone(), info.market);
        }
    }
    let clean = ticker_raw
        .trim()
        .to_uppercase()
        .trim_end_matches(".JK")
        .trim_end_matches(":IDX")
        .to_string();
    if let Some(m) = explicit_market {
        let mut info =
            lookup(&clean, Some(m)).unwrap_or_else(|| crate::tickers::generic(&clean, m));
        if m == Market::Us && info.cik.is_none() {
            if let Ok(map) = crate::sec::ticker_map().await {
                if let Some((cik, name)) = map.get(&clean) {
                    info.cik = Some(cik.clone());
                    if info.name == info.ticker {
                        info.name = name.clone();
                    }
                }
            }
        }
        return (info, m);
    }
    if ticker_raw.trim().to_uppercase().ends_with(".JK") {
        let info = lookup(&clean, Some(Market::Idx))
            .unwrap_or_else(|| crate::tickers::generic(&clean, Market::Idx));
        return (info, Market::Idx);
    }
    // Check SEC EDGAR ~10k US ticker map (cached in memory — sub-millisecond!)
    if let Ok(map) = crate::sec::ticker_map().await {
        if let Some((cik, name)) = map.get(&clean) {
            let mut info = crate::tickers::generic(&clean, Market::Us);
            info.cik = Some(cik.clone());
            info.name = name.clone();
            return (info, Market::Us);
        }
    }
    // Live Yahoo search fallback (handles company names like "NVIDIA" or unlisted IDX/US tickers)
    let yhits = crate::yahoo::search_yahoo_cached(ticker_raw).await;
    if let Some(top) = yhits.first() {
        let m = if top.market == "IDX" {
            Market::Idx
        } else {
            Market::Us
        };
        let mut info =
            lookup(&top.ticker, Some(m)).unwrap_or_else(|| crate::tickers::generic(&top.ticker, m));
        if info.name == info.ticker && !top.name.is_empty() {
            info.name = top.name.clone();
        }
        if info.sector == "general" && !top.sector.is_empty() {
            info.sector = top.sector.clone();
        }
        return (info, m);
    }
    let fallback_m = if clean.len() == 4 && clean.chars().all(|c| c.is_ascii_alphabetic()) {
        Market::Idx
    } else {
        Market::Us
    };
    let info = crate::tickers::generic(&clean, fallback_m);
    (info, fallback_m)
}

fn logo_img(ticker: &str, size_cls: &str) -> String {
    let t = esc(&ticker.to_uppercase());
    let cls = if size_cls.is_empty() {
        "co-logo".to_string()
    } else {
        format!("co-logo {size_cls}")
    };
    format!(r##"<img class="{cls}" src="/api/logo/{t}" alt="{t}" decoding="async">"##)
}

/// Safe Markdown renderer for AI Assistant chat messages:
/// HTML-escapes first (XSS safe), then renders **bold**, *italic*, `code`,
/// bullet lists, and paragraphs cleanly.
fn render_chat_md(input: &str) -> String {
    fn inline_md(line: &str) -> String {
        let escaped = esc(line);
        // **bold**
        let mut out = String::new();
        let bytes = escaped.as_bytes();
        let mut i = 0;
        let len = bytes.len();
        while i < len {
            if i + 1 < len && bytes[i] == b'*' && bytes[i + 1] == b'*' {
                if let Some(rel_end) = escaped[i + 2..].find("**") {
                    if rel_end > 0 {
                        let inner_b = &escaped[i + 2..i + 2 + rel_end];
                        let il = inner_b.to_lowercase();
                        let is_pure_cite = inner_b.starts_with('[')
                            && inner_b.ends_with(']')
                            && inner_b.len() <= 34
                            && (il.starts_with("[annual")
                                || il.starts_with("[esg")
                                || il.starts_with("[financial")
                                || il.starts_with("[statements")
                                || il.starts_with("[md&amp;a")
                                || il.starts_with("[risk")
                                || il.starts_with("[p."));
                        if is_pure_cite {
                            out.push_str(r##"<span class="qa-cite">"##);
                            out.push_str(inner_b);
                            out.push_str("</span>");
                        } else {
                            out.push_str("<strong>");
                            out.push_str(inner_b);
                            out.push_str("</strong>");
                        }
                        i = i + 2 + rel_end + 2;
                        continue;
                    }
                }
            }
            if i + 1 < len && bytes[i] == b'_' && bytes[i + 1] == b'_' {
                if let Some(rel_end) = escaped[i + 2..].find("__") {
                    if rel_end > 0 {
                        out.push_str("<strong>");
                        out.push_str(&escaped[i + 2..i + 2 + rel_end]);
                        out.push_str("</strong>");
                        i = i + 2 + rel_end + 2;
                        continue;
                    }
                }
            }
            if bytes[i] == b'`' {
                if let Some(rel_end) = escaped[i + 1..].find('`') {
                    if rel_end > 0 {
                        out.push_str("<code>");
                        out.push_str(&escaped[i + 1..i + 1 + rel_end]);
                        out.push_str("</code>");
                        i = i + 1 + rel_end + 1;
                        continue;
                    }
                }
            }
            if bytes[i] == b'[' {
                if let Some(rel_end) = escaped[i + 1..].find(']') {
                    if rel_end > 2 && rel_end <= 32 {
                        let inner = &escaped[i + 1..i + 1 + rel_end];
                        let il = inner.to_lowercase();
                        let is_cite = il.starts_with("annual")
                            || il.starts_with("esg")
                            || il.starts_with("financial")
                            || il.starts_with("statements")
                            || il.starts_with("md&amp;a")
                            || il.starts_with("risk")
                            || il.starts_with("p.");
                        if is_cite {
                            out.push_str(r##"<span class="qa-cite">["##);
                            out.push_str(inner);
                            out.push_str("]</span>");
                            i = i + 1 + rel_end + 1;
                            continue;
                        }
                    }
                }
            }
            if bytes[i] == b'*' {
                if let Some(rel_end) = escaped[i + 1..].find('*') {
                    if rel_end > 0 && !escaped[i + 1..i + 1 + rel_end].starts_with(' ') {
                        out.push_str("<em>");
                        out.push_str(&escaped[i + 1..i + 1 + rel_end]);
                        out.push_str("</em>");
                        i = i + 1 + rel_end + 1;
                        continue;
                    }
                }
            }
            let Some(ch) = escaped[i..].chars().next() else {
                break;
            };
            out.push(ch);
            i += ch.len_utf8();
        }
        out
    }

    let mut html = String::new();
    let mut in_list = false;
    let mut para_buf: Vec<String> = Vec::new();
    let flush_para = |buf: &mut Vec<String>, out: &mut String| {
        if !buf.is_empty() {
            out.push_str("<p>");
            out.push_str(&buf.join("<br>"));
            out.push_str("</p>");
            buf.clear();
        }
    };
    for raw_line in input.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            flush_para(&mut para_buf, &mut html);
            if in_list {
                html.push_str("</ul>");
                in_list = false;
            }
            continue;
        }
        if let Some(item) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
            .or_else(|| trimmed.strip_prefix("• "))
        {
            flush_para(&mut para_buf, &mut html);
            if !in_list {
                html.push_str("<ul>");
                in_list = true;
            }
            html.push_str("<li>");
            html.push_str(&inline_md(item));
            html.push_str("</li>");
        } else {
            if in_list {
                html.push_str("</ul>");
                in_list = false;
            }
            para_buf.push(inline_md(trimmed));
        }
    }
    flush_para(&mut para_buf, &mut html);
    if in_list {
        html.push_str("</ul>");
    }
    html
}

#[allow(clippy::redundant_locals)]
#[allow(dead_code)]
fn page(title: &str, lang: Lang, body: &str) -> String {
    page_with_settings(title, lang, None, body)
}

#[allow(clippy::redundant_locals)]
fn page_with_settings(title: &str, lang: Lang, settings: Option<&Settings>, body: &str) -> String {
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
    let aria_stock = if is_stock { "page" } else { "false" };
    let aria_market = if title == "Market" { "page" } else { "false" };
    let aria_comps = if title == "Comps" { "page" } else { "false" };
    let aria_settings = if title == "Settings" { "page" } else { "false" };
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
    let (status_title, status_sub, status_mono) = match settings {
        Some(s) if s.has_key() => {
            let masked = s
                .resolved_key()
                .map(|k| mask_key(&k))
                .unwrap_or_else(|| "configured".to_string());
            (
                format!("BYOK · {}", s.provider.as_str()),
                masked,
                "AI".to_string(),
            )
        }
        _ => (
            "Local BYOK".to_string(),
            "Offline · Ready".to_string(),
            "ID".to_string(),
        ),
    };
    let skip_text = match lang {
        Lang::Id => "Lewati ke konten utama",
        _ => "Skip to main content",
    };
    // A partial-navigation request only needs the #main-content fragment; the
    // shell (topbar, scripts, canvas) is already in the document.
    if is_partial_nav() {
        return format!("<meta name=\"idx-nav-title\" content=\"{h1text}\">\n{body}");
    }
    format!(
        r##"<!DOCTYPE html>
<html lang="{lang_attr}">
<head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><meta http-equiv="Cache-Control" content="no-cache, no-store, must-revalidate"><meta http-equiv="Pragma" content="no-cache"><meta http-equiv="Expires" content="0">
<title>IDX Research | {h1text}</title>
<link rel="icon" type="image/svg+xml" href="/favicon.svg">
<style>{CSS}</style>
<style>
.job-indicator{{display:inline-flex;align-items:center;gap:7px;height:28px;padding:0 10px;border:1px solid var(--border);border-radius:var(--radius-ctrl);background:var(--surface);color:var(--ink);font:500 11px/1 var(--font-mono,monospace);cursor:default;max-width:260px;overflow:hidden;white-space:nowrap}}
.job-indicator[hidden]{{display:none}}
.job-indicator[data-href]{{cursor:pointer}}
.job-indicator[data-href]:hover{{border-color:var(--border-strong);background:var(--surface-elevated)}}
.job-indicator-dot{{width:7px;height:7px;border-radius:50%;background:var(--ice);flex:none}}
.job-indicator[data-state="running"] .job-indicator-dot{{animation:job-pulse 1.1s ease-in-out infinite}}
.job-indicator[data-state="done"] .job-indicator-dot{{background:var(--up)}}
.job-indicator[data-state="error"] .job-indicator-dot{{background:var(--down)}}
.job-indicator-label{{overflow:hidden;text-overflow:ellipsis;color:var(--ink-muted)}}
.job-indicator-pct{{color:var(--ink);font-variant-numeric:tabular-nums;flex:none}}
@keyframes job-pulse{{0%,100%{{opacity:1;transform:scale(1)}}50%{{opacity:.35;transform:scale(.75)}}}}
@media (max-width:720px){{.job-indicator{{max-width:120px}}}}
</style>
<script>(function(){{var d=document.documentElement;d.dataset.theme=(localStorage.getItem('idx-theme')==='light')?'light':'dark';d.dataset.fx=(localStorage.getItem('idx-fx')==='off')?'off':'on';var f=localStorage.getItem('idx-font');if(f==='lg'||f==='xl')d.dataset.font=f;var force=location.search.indexOf('intro=1')!==-1;var nav=performance.getEntriesByType&&performance.getEntriesByType('navigation')[0];var isReload=nav&&nav.type==='reload';var seen=false;try{{seen=sessionStorage.getItem('idx-intro-seen')==='1';}}catch(e){{}}if(force||isReload||!seen){{d.classList.add('intro-active');}}}})();</script></head>
<body>
<div id="idxIntroOverlay" class="intro-overlay" role="presentation" aria-hidden="true">
  <canvas id="idxIntroCanvas" class="intro-canvas"></canvas>
  <div id="idxIntroWordmark" class="intro-wordmark">
    <div class="intro-title">IDX Research</div>
    <div class="intro-sub">EQUITY RESEARCH TERMINAL</div>
  </div>
  <button type="button" id="introSoundBtn" class="intro-sound-btn" aria-label="Toggle intro sound" title="Toggle cinematic intro sound">
    <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true"><path d="M11 5L6 9H2v6h4l5 4V5z"/><path class="snd-waves" d="M15.54 8.46a5 5 0 0 1 0 7.07M19.07 4.93a10 10 0 0 1 0 14.14"/></svg>
    <span id="introSoundLabel">Sound On</span>
  </button>
  <div class="intro-skip-hint">Click or Esc to skip</div>
</div>
<canvas id="halftoneBg" class="halftone-bg" aria-hidden="true"></canvas>
<a class="skip-link" href="#main-content">{skip_text}</a>
<div class="app-frame">
<header class="topbar">
  <div class="topbar-inner">
    <div class="topbar-left">
      <button type="button" id="mobileMenuBtn" class="icon-btn mobile-menu-btn" aria-label="Toggle navigation" aria-expanded="false">
        <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true"><path d="M3 7h18M3 12h18M3 17h18"/></svg>
      </button>
      <a href="/?lang={lang_s}" class="brand" aria-label="IDX Research Home">
        <svg class="brand-mark" width="22" height="22" viewBox="0 0 32 32" fill="currentColor" aria-hidden="true">
          <circle cx="5.2" cy="5.2" r="1.05" opacity="0.62"/><circle cx="12.4" cy="5.2" r="1.05" opacity="0.62"/><circle cx="19.6" cy="5.2" r="1.65" opacity="0.82"/><circle class="bm-peak" cx="26.8" cy="5.2" r="3.25"/>
          <circle cx="5.2" cy="12.4" r="1.05" opacity="0.62"/><circle cx="12.4" cy="12.4" r="1.35" opacity="0.72"/><circle cx="19.6" cy="12.4" r="2.45"/><circle cx="26.8" cy="12.4" r="3.00"/>
          <circle cx="5.2" cy="19.6" r="1.95" opacity="0.88"/><circle cx="12.4" cy="19.6" r="2.45"/><circle cx="19.6" cy="19.6" r="2.95"/><circle cx="26.8" cy="19.6" r="1.45" opacity="0.74"/>
          <circle cx="5.2" cy="26.8" r="3.05"/><circle cx="12.4" cy="26.8" r="3.05"/><circle cx="19.6" cy="26.8" r="1.30" opacity="0.68"/><circle cx="26.8" cy="26.8" r="1.30" opacity="0.68"/>
        </svg>
        <span>IDX Research</span>
      </a>
      <form id="topbarSearchForm" class="search-box ac-wrap topbar-search-desktop" onsubmit="event.preventDefault();var inp=document.getElementById('sq');var v=inp.value.trim();if(v)location.href='/stock/'+encodeURIComponent(v.toUpperCase())+'?lang={lang_s}'">
        <svg class="search-ico" width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true"><circle cx="11" cy="11" r="7"/><path d="M21 21l-4.35-4.35"/></svg>
        <input id="sq" type="search" placeholder="Search company or ticker..." autocomplete="off" aria-label="Search company or ticker" aria-autocomplete="list" aria-controls="topbarAcMenu">
        <span class="kbd-hint">/</span>
        <div id="topbarAcMenu" class="ac-menu" role="listbox" aria-label="Search results"></div>
      </form>
      <nav class="topnav" aria-label="Primary navigation">
        <a class="topnav-link{act_stock}" href="/workspace?lang={lang_s}" aria-current="{aria_stock}" data-nav-active data-nav="partial">Workspace</a>
        <a class="topnav-link{act_market}" href="/?lang={lang_s}" aria-current="{aria_market}" data-nav-active data-nav="partial">Market</a>
        <a class="topnav-link{act_comps}" href="/comps?market=IDX&amp;tickers=BBCA,BBRI,BMRI,BBNI&amp;lang={lang_s}" aria-current="{aria_comps}" data-nav-active data-nav="partial">Comps</a>
        <a class="topnav-link{act_settings}" href="/settings?lang={lang_s}" aria-current="{aria_settings}" data-nav-active data-nav="partial">Settings</a>
      </nav>
    </div>
    <div class="topbar-right">
      <div id="jobIndicator" class="job-indicator" data-state="idle" role="status" aria-live="polite" hidden>
        <span class="job-indicator-dot" aria-hidden="true"></span>
        <span class="job-indicator-label" id="jobIndicatorLabel">Working…</span>
        <span class="job-indicator-pct" id="jobIndicatorPct"></span>
      </div>
      <div class="slash-group" role="group" aria-label="Language selector">
        <button type="button" class="slash-item lang-btn{lang_en_cls}" data-lang="en">EN</button>
        <span class="slash-sep">/</span>
        <button type="button" class="slash-item lang-btn{lang_id_cls}" data-lang="id">ID</button>
        <span class="slash-sep">/</span>
        <button type="button" class="slash-item lang-btn{lang_bi_cls}" data-lang="bilingual">BI</button>
      </div>
      <button type="button" id="fxBtn" class="icon-btn is-active" aria-label="Toggle halftone dot-wave background" title="Toggle interactive halftone background">
        <svg width="15" height="15" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><circle cx="5" cy="5" r="1.7"/><circle cx="12" cy="5" r="1.7"/><circle cx="19" cy="5" r="1.7"/><circle cx="5" cy="12" r="1.7"/><circle cx="12" cy="12" r="2.2"/><circle cx="19" cy="12" r="1.7"/><circle cx="5" cy="19" r="1.7"/><circle cx="12" cy="19" r="1.7"/><circle cx="19" cy="19" r="1.7"/></svg>
      </button>
      <button type="button" id="themeBtn" class="icon-btn" aria-label="Toggle color theme" title="Toggle dark / light mode">
        <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" aria-hidden="true"><circle cx="12" cy="12" r="8"/><path d="M12 4v16a8 8 0 0 0 0-16z" fill="currentColor"/></svg>
      </button>
      <a href="/settings?lang={lang_s}" class="status-chip" title="Open local API &amp; BYOK settings">
        <span class="status-avatar" aria-hidden="true">{status_mono}</span>
        <span class="status-meta">
          <span class="status-name">{status_title}</span>
          <span class="status-sub">{status_sub}</span>
        </span>
        <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" style="color:var(--ink-muted)" aria-hidden="true"><path d="M6 9l6 6 6-6"/></svg>
      </a>
    </div>
  </div>
  <div id="mobileDrawer" class="mobile-drawer">
    <form class="search-box ac-wrap" style="width:100%" onsubmit="event.preventDefault();var v=document.getElementById('sqm').value.trim();if(v)location.href='/stock/'+encodeURIComponent(v.toUpperCase())+'?lang={lang_s}'">
      <svg class="search-ico" width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true"><circle cx="11" cy="11" r="7"/><path d="M21 21l-4.35-4.35"/></svg>
      <input id="sqm" type="search" placeholder="Search company or ticker..." autocomplete="off" aria-label="Search company or ticker">
      <div id="mobileAcMenu" class="ac-menu" role="listbox"></div>
    </form>
    <nav class="mobile-drawer-nav" aria-label="Mobile navigation">
      <a class="btn btn-sm" href="/workspace?lang={lang_s}" data-nav="partial">Workspace</a>
      <a class="btn btn-sm" href="/?lang={lang_s}" data-nav="partial">Market</a>
      <a class="btn btn-sm" href="/comps?market=IDX&amp;tickers=BBCA,BBRI,BMRI,BBNI&amp;lang={lang_s}" data-nav="partial">Comps</a>
      <a class="btn btn-sm" href="/settings?lang={lang_s}" data-nav="partial">Settings</a>
    </nav>
  </div>
</header>
<main id="main-content" class="content">{body}</main>
<script src="/nav.js" defer></script>
<script src="/halftone.js" defer></script>
<footer class="footer">
  <span>Research aid only, not investment advice. Data may be delayed; verify against primary filings.</span>
  <span>Sources: Yahoo Finance · SEC EDGAR · IDX (idx.co.id) · Local BYOK</span>
</footer>
</div>
<div id="pdfModal" class="pdf-modal" role="dialog" aria-modal="true" aria-labelledby="pdfModalTitle">
  <div class="pdf-modal-dialog">
    <div class="pdf-modal-head">
      <div class="pdf-modal-title">
        <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true"><path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"/><path d="M14 2v6h6M9 13h6M9 17h4"/></svg>
        <span id="pdfModalTitle">Document Preview</span>
      </div>
      <div class="pdf-modal-actions">
        <a id="pdfModalOpen" class="btn btn-sm" href="#" target="_blank" rel="noopener">Open in new tab ↗</a>
        <a id="pdfModalDl" class="btn btn-sm" href="#" download>Download</a>
        <button type="button" id="pdfModalClose" class="btn btn-sm btn-primary" aria-label="Close PDF viewer">Close ×</button>
      </div>
    </div>
    <div class="pdf-modal-body">
      <iframe id="pdfModalFrame" class="pdf-modal-frame" title="PDF document viewer"></iframe>
    </div>
  </div>
</div>
<div id="undoToast" class="undo-toast" role="status" aria-live="polite"></div>
<script>
(function(){{
  var t=localStorage.getItem('idx-theme');
  document.documentElement.dataset.theme=(t==='light')?'light':'dark';
  var tb=document.getElementById('themeBtn');
  if(tb)tb.addEventListener('click',function(){{
    var n=document.documentElement.dataset.theme==='dark'?'light':'dark';
    document.documentElement.dataset.theme=n; localStorage.setItem('idx-theme',n);
  }});
  document.querySelectorAll('.lang-btn').forEach(function(b){{
    b.addEventListener('click',function(){{
      var p=new URLSearchParams(location.search); p.set('lang',b.dataset.lang);
      location.search=p.toString();
    }});
  }});
  var mb=document.getElementById('mobileMenuBtn'), md=document.getElementById('mobileDrawer');
  if(mb&&md)mb.addEventListener('click',function(){{
    var open=md.classList.toggle('is-open');
    mb.setAttribute('aria-expanded',open?'true':'false');
  }});
  document.addEventListener('keydown',function(e){{
    var tag=(document.activeElement&&document.activeElement.tagName)||'';
    var typing=(tag==='INPUT'||tag==='TEXTAREA'||tag==='SELECT');
    if(e.key==='Escape'&&md){{ md.classList.remove('is-open'); }}
    if(((e.ctrlKey||e.metaKey)&&e.key.toLowerCase()==='k')||(!typing&&e.key==='/')){{
      e.preventDefault();
      var s=document.getElementById('sq')||document.getElementById('sqm');
      if(s){{ s.focus(); s.select(); }}
    }}
  }});

  // ---------- Reusable Live Search Autocomplete Widget ----------
  window.bindStockAutocomplete=function(input,menu,opts){{
    if(!input||!menu)return;
    opts=opts||{{}};
    var timer=null, items=[], active=-1, lastQ='';
    function escH(s){{ return String(s||'').replace(/&/g,'&amp;').replace(/</g,'&lt;').replace(/>/g,'&gt;').replace(/"/g,'&quot;'); }}
    function currentToken(){{
      var v=input.value||'';
      if(opts.multi){{ var parts=v.split(','); return parts[parts.length-1].trim(); }}
      return v.trim();
    }}
    function close(){{ menu.classList.remove('is-open'); active=-1; }}
    function setActive(idx){{
      var els=menu.querySelectorAll('.ac-item');
      els.forEach(function(el,i){{ el.classList.toggle('is-active',i===idx); }});
      active=idx;
    }}
    function pick(it){{
      close();
      if(opts.onSelect){{ opts.onSelect(it); return; }}
      var mkt=it.market||'US';
      location.href='/stock/'+encodeURIComponent(it.ticker)+'?market='+encodeURIComponent(mkt)+'&lang={lang_s}';
    }}
    function render(list){{
      items=list||[];
      active=-1;
      if(!items.length){{
        menu.innerHTML='<div class="ac-empty">No matching stocks found. Try ticker or company name.</div>';
        menu.classList.add('is-open');
        return;
      }}
      menu.innerHTML=items.map(function(it,idx){{
        var tagCls=it.is_private?'ac-tag ac-tag-priv':'ac-tag';
        var exch=it.is_private?'PRIVATE':(it.exchange||it.market||'');
        return '<button type="button" class="ac-item" data-idx="'+idx+'" role="option">'
          +'<img class="co-logo co-logo-sm" src="'+escH(it.logo)+'" alt="'+escH(it.ticker)+'">'
          +'<span class="ac-main">'
            +'<span class="ac-row1"><span class="ac-ticker">'+escH(it.ticker)+'</span></span>'
            +'<span class="ac-name">'+escH(it.name)+'</span>'
          +'</span>'
          +'<span class="ac-tags"><span class="'+tagCls+'">'+escH(exch)+'</span></span>'
        +'</button>';
      }}).join('');
      menu.querySelectorAll('.ac-item').forEach(function(btn){{
        btn.addEventListener('mousedown',function(e){{ e.preventDefault(); pick(items[+btn.dataset.idx]); }});
      }});
      menu.classList.add('is-open');
    }}
    function query(){{
      var q=currentToken();
      if(!q){{ close(); return; }}
      lastQ=q;
      var url='/api/search?q='+encodeURIComponent(q);
      if(opts.marketFilter&&opts.marketFilter()){{ url+='&market='+encodeURIComponent(opts.marketFilter()); }}
      fetch(url).then(function(r){{ return r.json(); }}).then(function(d){{
        if(currentToken()===lastQ) render(d);
      }}).catch(function(){{}});
    }}
    input.addEventListener('input',function(){{ clearTimeout(timer); timer=setTimeout(query,110); }});
    input.addEventListener('focus',function(){{ if(currentToken()) query(); }});
    input.addEventListener('blur',function(){{ setTimeout(close,160); }});
    input.addEventListener('keydown',function(e){{
      if(!menu.classList.contains('is-open'))return;
      if(e.key==='ArrowDown'){{ e.preventDefault(); setActive((active+1)%Math.max(items.length,1)); }}
      else if(e.key==='ArrowUp'){{ e.preventDefault(); setActive((active-1+items.length)%Math.max(items.length,1)); }}
      else if(e.key==='Escape'){{ close(); }}
      else if(e.key==='Enter'&&items.length){{
        var idx=active>=0?active:0;
        if(opts.multi||active>=0||items.length>0){{ e.preventDefault(); pick(items[idx]); }}
      }}
    }});
  }};
  bindStockAutocomplete(document.getElementById('sq'),document.getElementById('topbarAcMenu'));
  bindStockAutocomplete(document.getElementById('sqm'),document.getElementById('mobileAcMenu'));

  // ---------- Persistent Global Job Indicator (polls /jobs/active) ----------
  (function(){{
    var box=document.getElementById('jobIndicator');
    if(!box)return;
    var label=document.getElementById('jobIndicatorLabel');
    var pctEl=document.getElementById('jobIndicatorPct');
    var timer=null, lastCount=0, flashUntil=0;
    function render(jobs){{
      var running=jobs.filter(function(j){{ return j.status==='running'; }});
      var list=running.length?running:jobs;
      if(!list.length){{ box.hidden=true; box.dataset.state='idle'; lastCount=0; return; }}
      var j=list[0];
      box.hidden=false;
      box.dataset.state=j.status==='running'?'running':(j.status==='failed'||j.status==='interrupted'?'error':'done');
      box.title=(j.kind||'Job')+(j.ticker?' · '+j.ticker:'')+'\n'+(j.stage||'')+(j.error?'\n'+j.error:'');
      if(label)label.textContent=(list.length>1?(list.length+' jobs · '):'')+(j.ticker?j.ticker+' · ':'')+(j.stage||j.status);
      if(pctEl)pctEl.textContent=j.status==='running'?(j.pct+'%'):(j.status==='done'?'✓':'!');
      if(j.href)box.dataset.href=j.href; else delete box.dataset.href;
      lastCount=list.length;
    }}
    function poll(){{
      fetch('/jobs/active',{{headers:{{'Accept':'application/json'}}}}).then(function(r){{ return r.ok?r.json():null; }}).then(function(d){{
        if(d&&Array.isArray(d.jobs))render(d.jobs);
        var any=(d&&Array.isArray(d.jobs))?d.jobs.some(function(j){{ return j.status==='running'; }}):false;
        clearTimeout(timer);
        timer=setTimeout(poll, any?1200:4000);
      }}).catch(function(){{ clearTimeout(timer); timer=setTimeout(poll,6000); }});
    }}
    box.addEventListener('click',function(){{
      if(box.dataset.href) location.href=box.dataset.href;
    }});
    document.addEventListener('visibilitychange',function(){{
      if(!document.hidden){{ clearTimeout(timer); poll(); }}
    }});
    poll();
  }})();

  // ---------- Interactive Chart Hover Crosshair (Date + Price HUD) ----------
  function bindChartHover(){{
  document.querySelectorAll('.chart-stage[data-chart]').forEach(function(stage){{
    var data;
    try{{ data=JSON.parse(stage.dataset.chart); }}catch(e){{ return; }}
    if(!data||!data.pts||!data.pts.length)return;
    stage.classList.add('has-xhair');
    var ov=stage.querySelector('.xhair-overlay');
    if(!ov)return;
    var xv=ov.querySelector('.xhair-v'), xh=ov.querySelector('.xhair-h'),
        dot=ov.querySelector('.xhair-dot'), tip=ov.querySelector('.xhair-tip'),
        ypill=ov.querySelector('.xhair-ypill'), xpill=ov.querySelector('.xhair-xpill');
    var ohlcEl=stage.closest('.panel')&&stage.closest('.panel').querySelector('.ohlc-strip');
    var origOhlc=ohlcEl?ohlcEl.innerHTML:'';
    function fmtP(v){{
      if(!isFinite(v))return 'n/a';
      if(Math.abs(v)>=1000)return v.toLocaleString('en-US',{{maximumFractionDigits:0}});
      return v.toLocaleString('en-US',{{minimumFractionDigits:2,maximumFractionDigits:2}});
    }}
    function fmtV(v){{
      if(!v||!isFinite(v))return '0';
      if(v>=1e9)return (v/1e9).toFixed(2)+'B';
      if(v>=1e6)return (v/1e6).toFixed(2)+'M';
      if(v>=1e3)return (v/1e3).toFixed(1)+'K';
      return v.toFixed(0);
    }}
    function updateAt(clientX){{
      var rect=ov.getBoundingClientRect();
      if(rect.width<=10)return;
      var rx=clientX-rect.left;
      var sx=rx/rect.width*data.w;
      var best=data.pts[0], bestD=1e9;
      for(var i=0;i<data.pts.length;i++){{
        var d=Math.abs(data.pts[i].x-sx);
        if(d<bestD){{ bestD=d; best=data.pts[i]; }}
      }}
      var px=(best.x/data.w)*100;
      var py=(best.y/data.h)*100;
      xv.style.left=px+'%';
      xh.style.top=py+'%';
      dot.style.left=px+'%';
      dot.style.top=py+'%';
      ypill.style.top=py+'%';
      xpill.style.left=Math.max(8,Math.min(86,px))+'%';
      xpill.textContent=best.ds||best.d;
      if(data.cmp){{
        var sv=Number(best.c||0), bv=Number(best.b||0), alpha=sv-bv;
        var sSign=sv>0?'+':'', bSign=bv>0?'+':'', aSign=alpha>0?'+':'';
        var sCls=sv>0.01?'up':(sv<-0.01?'down':'flat');
        var aCls=alpha>0.01?'up':(alpha<-0.01?'down':'flat');
        ypill.textContent=sSign+sv.toFixed(1)+'%';
        tip.innerHTML='<div class="xhair-tip-date">'+best.d+'</div>'
          +'<div class="xhair-tip-price">'+(data.sym||'Stock')+' <span class="'+sCls+'">'+sSign+sv.toFixed(2)+'%</span></div>'
          +'<div class="xhair-tip-sub">'+(data.bench||'Bench')+' '+bSign+bv.toFixed(2)+'% · Alpha <strong class="'+aCls+'">'+aSign+alpha.toFixed(2)+'%</strong></div>';
      }} else {{
        ypill.textContent=fmtP(best.c);
        var chg=best.o?(best.c-best.o)/best.o*100:0;
        var chgCls=chg>0.01?'up':(chg<-0.01?'down':'flat');
        var chgSign=chg>0?'+':'';
        tip.innerHTML='<div class="xhair-tip-date">'+best.d+'</div>'
          +'<div class="xhair-tip-price">'+fmtP(best.c)+' <span class="'+chgCls+'" style="font-size:11px">'+chgSign+chg.toFixed(2)+'%</span></div>'
          +(best.o?'<div class="xhair-tip-sub">O '+fmtP(best.o)+' · H '+fmtP(best.h)+' · L '+fmtP(best.l)+' · Vol '+fmtV(best.v)+'</div>':'');
      }}
      if(px>55){{ tip.style.left='12px'; tip.style.right='auto'; }}
      else{{ tip.style.left='auto'; tip.style.right='78px'; }}
      ov.classList.add('is-visible');
      if(ohlcEl&&!data.cmp&&best.o){{
        ohlcEl.innerHTML='<span>'+best.d+'</span><span>O <strong>'+fmtP(best.o)+'</strong></span><span>H <strong>'+fmtP(best.h)+'</strong></span><span>L <strong>'+fmtP(best.l)+'</strong></span><span>C <strong>'+fmtP(best.c)+'</strong></span><span>Vol <strong>'+fmtV(best.v)+'</strong></span>';
      }}
    }}
    stage.addEventListener('mousemove',function(e){{ updateAt(e.clientX); }});
    stage.addEventListener('touchmove',function(e){{ if(e.touches[0])updateAt(e.touches[0].clientX); }},{{passive:true}});
    stage.addEventListener('mouseleave',function(){{
      ov.classList.remove('is-visible');
      if(ohlcEl&&origOhlc)ohlcEl.innerHTML=origOhlc;
    }});
  }});
  }}

  // ---------- Custom Filing Upload Slots Status + Instant Local Preview ----------
  function bindFileSlots(){{
  var eyeSvg='<svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" aria-hidden="true"><path d="M1 12s4-7 11-7 11 7 11 7-4 7-11 7-11-7-11-7z"/><circle cx="12" cy="12" r="3"/></svg>';
  document.querySelectorAll('.file-slot-native').forEach(function(inp){{
    inp.addEventListener('change',function(){{
      var slot=inp.closest('.file-slot');
      if(!slot)return;
      var nameEl=slot.querySelector('.file-slot-name');
      var badgeEl=slot.querySelector('.file-slot-badge');
      var box=slot.querySelector('.file-slot-box');
      if(inp.files&&inp.files.length){{
        var f=inp.files[0];
        var kb=Math.max(1,Math.round(f.size/1024));
        var sz=kb>=1024?(kb/1024).toFixed(1)+' MB':kb+' KB';
        if(nameEl)nameEl.textContent=f.name+' · '+sz;
        if(badgeEl){{ badgeEl.textContent='Selected'; badgeEl.className='badge green file-slot-badge'; }}
        slot.classList.add('is-loaded');
        if(box&&window.URL&&URL.createObjectURL){{
          var blobUrl=URL.createObjectURL(f);
          var btn=box.querySelector('.pdf-view-btn-slot');
          if(!btn){{
            btn=document.createElement('a');
            btn.className='pdf-view-btn pdf-view-btn-slot';
            btn.target='_blank';
            btn.rel='noopener';
            btn.innerHTML=eyeSvg+'<span>View</span>';
            box.appendChild(btn);
          }}
          btn.href=blobUrl;
          btn.dataset.pdfUrl=blobUrl;
          btn.dataset.pdfTitle=f.name;
          btn.title='View '+f.name;
        }}
      }}
    }});
  }});
  }}

  // ---------- In-App Monochrome PDF Viewer Modal ----------
  var pdfModal=document.getElementById('pdfModal');
  var pdfFrame=document.getElementById('pdfModalFrame');
  var pdfTitle=document.getElementById('pdfModalTitle');
  var pdfOpen=document.getElementById('pdfModalOpen');
  var pdfDl=document.getElementById('pdfModalDl');
  var pdfClose=document.getElementById('pdfModalClose');
  function openPdfModal(url,title){{
    if(!pdfModal||!pdfFrame)return false;
    if(pdfTitle)pdfTitle.textContent=title||'Document Preview';
    if(pdfOpen)pdfOpen.href=url;
    if(pdfDl){{ pdfDl.href=url; pdfDl.setAttribute('download',title||'filing.pdf'); }}
    pdfFrame.src=url;
    pdfModal.classList.add('is-open');
    document.body.style.overflow='hidden';
    return true;
  }}
  function closePdfModal(){{
    if(!pdfModal)return;
    pdfModal.classList.remove('is-open');
    document.body.style.overflow='';
    if(pdfFrame)pdfFrame.src='about:blank';
  }}
  document.addEventListener('click',function(e){{
    var a=e.target&&e.target.closest?e.target.closest('a[data-pdf-url]'):null;
    if(!a)return;
    if(e.ctrlKey||e.metaKey||e.shiftKey||e.altKey||e.button!==0)return;
    e.preventDefault();
    openPdfModal(a.dataset.pdfUrl||a.href,a.dataset.pdfTitle||a.textContent);
  }});
  if(pdfClose)pdfClose.addEventListener('click',closePdfModal);
  if(pdfModal)pdfModal.addEventListener('click',function(e){{ if(e.target===pdfModal)closePdfModal(); }});
  document.addEventListener('keydown',function(e){{
    if(e.key==='Escape'&&pdfModal&&pdfModal.classList.contains('is-open'))closePdfModal();
  }});

  // ---------- Cinema-Grade Glowing-Dots Intro (Converge -> Logo #05 -> 360° Scatter Through App + Web Audio) ----------
  (function(){{
    var overlay=document.getElementById('idxIntroOverlay');
    var canvas=document.getElementById('idxIntroCanvas');
    var wordmark=document.getElementById('idxIntroWordmark');
    var soundBtn=document.getElementById('introSoundBtn');
    var soundLbl=document.getElementById('introSoundLabel');
    if(!overlay||!canvas||!canvas.getContext)return;
    var ctx=canvas.getContext('2d',{{alpha:true}});
    if(!ctx)return;

    // Exact 4x4 Archipelago Matrix (Logo #05) — [col, row, relativeRadius]
    var LOGO_DOTS=[
      [0,0,0.32],[1,0,0.32],[2,0,0.51],[3,0,1.00],
      [0,1,0.32],[1,1,0.42],[2,1,0.75],[3,1,0.92],
      [0,2,0.60],[1,2,0.75],[2,2,0.91],[3,2,0.45],
      [0,3,0.94],[1,3,0.94],[2,3,0.40],[3,3,0.40]
    ];

    // ---- Tasteful Minimalist Web Audio Soundscape (Zero external assets, studio reverb, never overkill) ----
    var ACtx=window.AudioContext||window.webkitAudioContext;
    var audioCtx=null, masterGain=null, dryBus=null, wetBus=null, audioScheduled=false, scatterSoundPlayed=false;
    var soundPrefOn=localStorage.getItem('idx-sound')!=='off';

    function updateSoundUi(stateHint){{
      if(!soundBtn||!soundLbl)return;
      if(!soundPrefOn){{
        soundBtn.classList.add('is-muted');
        soundLbl.textContent='Muted';
      }} else if(stateHint==='suspended'){{
        soundBtn.classList.remove('is-muted');
        soundLbl.textContent='Tap for sound';
      }} else {{
        soundBtn.classList.remove('is-muted');
        soundLbl.textContent='Sound On';
      }}
    }}

    function makeReverbIR(ac,dur,decay){{
      var sr=ac.sampleRate;
      var len=Math.floor(sr*dur);
      var buf=ac.createBuffer(2,len,sr);
      for(var ch=0;ch<2;ch++){{
        var data=buf.getChannelData(ch);
        var prev=0;
        for(var i=0;i<len;i++){{
          var env=Math.pow(1-i/len,decay);
          // Warm low-passed silky stereo room tail
          var n=(Math.random()*2-1)*env;
          prev=prev*0.72+n*0.28;
          data[i]=prev;
        }}
      }}
      return buf;
    }}

    function makeAirBuffer(ac,dur){{
      var sr=ac.sampleRate;
      var len=Math.floor(sr*dur);
      var buf=ac.createBuffer(1,len,sr);
      var data=buf.getChannelData(0);
      var b0=0,b1=0,b2=0;
      for(var i=0;i<len;i++){{
        var w=Math.random()*2-1;
        b0=0.997*b0+w*0.029;
        b1=0.985*b1+w*0.032;
        b2=0.950*b2+w*0.048;
        data[i]=(b0+b1+b2+w*0.015)*0.6;
      }}
      return buf;
    }}

    function teardownAudio(){{
      if(!audioCtx)return;
      try{{
        var ac=audioCtx;
        var mg=masterGain;
        audioCtx=null; masterGain=null; dryBus=null; wetBus=null; audioScheduled=false;
        if(mg&&ac.state==='running'){{
          var now=ac.currentTime;
          mg.gain.cancelScheduledValues(now);
          mg.gain.setValueAtTime(Math.max(0.0001,mg.gain.value),now);
          mg.gain.exponentialRampToValueAtTime(0.0001,now+0.18);
          setTimeout(function(){{ try{{ ac.close(); }}catch(e){{}} }},240);
        }} else {{
          try{{ ac.close(); }}catch(e){{}}
        }}
      }}catch(e){{}}
    }}

    function scheduleTone(ac,freq,tOff,dur,peakGain,type){{
      if(!dryBus||!wetBus)return;
      var t0=ac.currentTime+Math.max(0,tOff);
      var osc=ac.createOscillator();
      var g=ac.createGain();
      osc.type=type||'sine';
      osc.frequency.setValueAtTime(freq,t0);
      g.gain.setValueAtTime(0.0001,t0);
      g.gain.linearRampToValueAtTime(peakGain,t0+0.024);
      g.gain.exponentialRampToValueAtTime(0.0001,t0+dur);
      osc.connect(g);
      g.connect(dryBus);
      g.connect(wetBus);
      osc.start(t0);
      osc.stop(t0+dur+0.05);
    }}

    function scheduleAirSweep(ac,tOff,dur,fStart,fMid,fEnd,peakGain){{
      if(!dryBus||!wetBus)return;
      var t0=ac.currentTime+Math.max(0,tOff);
      var src=ac.createBufferSource();
      src.buffer=makeAirBuffer(ac,dur+0.1);
      var flt=ac.createBiquadFilter();
      flt.type='bandpass';
      flt.Q.setValueAtTime(1.35,t0);
      flt.frequency.setValueAtTime(fStart,t0);
      flt.frequency.exponentialRampToValueAtTime(fMid,t0+dur*0.58);
      flt.frequency.exponentialRampToValueAtTime(fEnd,t0+dur);
      var g=ac.createGain();
      g.gain.setValueAtTime(0.0001,t0);
      g.gain.linearRampToValueAtTime(peakGain,t0+dur*0.48);
      g.gain.exponentialRampToValueAtTime(0.0001,t0+dur);
      src.connect(flt);
      flt.connect(g);
      g.connect(dryBus);
      g.connect(wetBus);
      src.start(t0);
      src.stop(t0+dur+0.06);
    }}

    function scheduleMainCue(elapsedSec){{
      if(!audioCtx||audioScheduled||audioCtx.state!=='running')return;
      audioScheduled=true;
      var ac=audioCtx;
      var e=Math.max(0,elapsedSec||0);
      try{{
        // 1) Gentle gathering breath & warm sub-pad (0.0s -> 1.38s)
        if(e<1.1){{
          var rem=Math.max(0.3,1.36-e);
          scheduleAirSweep(ac,0,rem,150,580,240,0.046);
          var t0=ac.currentTime;
          var sub=ac.createOscillator();
          var subG=ac.createGain();
          sub.type='sine';
          sub.frequency.setValueAtTime(73.42,t0); // Warm D2 foundation
          subG.gain.setValueAtTime(0.0001,t0);
          subG.gain.linearRampToValueAtTime(0.055,t0+rem*0.85);
          subG.gain.exponentialRampToValueAtTime(0.0001,t0+rem+0.45);
          sub.connect(subG);
          subG.connect(dryBus);
          sub.start(t0);
          sub.stop(t0+rem+0.5);
        }}

        // 2) Delicate crystalline droplets along ascending diagonal curve (Dmaj9 harmonic voicing)
        var chimes=[
          [0.52, 293.66, 0.015], // D4
          [0.68, 440.00, 0.017], // A4
          [0.84, 587.33, 0.019], // D5
          [0.98, 659.25, 0.020], // E5
          [1.12, 739.99, 0.021], // F#5
          [1.26, 880.00, 0.022]  // A5
        ];
        for(var ci=0;ci<chimes.length;ci++){{
          var off=chimes[ci][0]-e;
          if(off>=-0.04){{
            scheduleTone(ac,chimes[ci][1],Math.max(0,off),0.68,chimes[ci][2],'sine');
          }}
        }}

        // 3) Understated warm Logo #05 lock-in resonance chord & sheen (1.36s)
        var lockOff=1.36-e;
        if(lockOff>=-0.12){{
          var lo=Math.max(0,lockOff);
          scheduleTone(ac,73.42,lo,1.25,0.060,'sine');      // D2 warm bass
          scheduleTone(ac,146.83,lo,1.15,0.036,'triangle'); // D3 warm body
          scheduleTone(ac,220.00,lo+0.02,1.05,0.026,'sine');// A3 fifth
          scheduleTone(ac,369.99,lo+0.04,0.95,0.018,'sine');// F#4 sheen
          scheduleTone(ac,1174.66,lo+0.06,0.75,0.011,'sine');// D6 crystalline top glint
        }}
      }}catch(err){{}}
    }}

    function playScatterCue(){{
      if(!soundPrefOn||scatterSoundPlayed||!audioCtx||audioCtx.state!=='running')return;
      scatterSoundPlayed=true;
      var ac=audioCtx;
      try{{
        // Airy outward dispersion breath + 3 feather-light descending shimmer droplets
        scheduleAirSweep(ac,0,0.62,680,320,120,0.044);
        scheduleTone(ac,880.00,0.02,0.52,0.014,'sine'); // A5
        scheduleTone(ac,659.25,0.09,0.50,0.013,'sine'); // E5
        scheduleTone(ac,587.33,0.16,0.55,0.012,'sine'); // D5
      }}catch(err){{}}
    }}

    function initIntroAudio(elapsedSec){{
      teardownAudio();
      scatterSoundPlayed=false;
      if(!soundPrefOn||!ACtx){{ updateSoundUi(); return; }}
      try{{
        var ac=new ACtx();
        audioCtx=ac;
        var comp=ac.createDynamicsCompressor();
        comp.threshold.value=-18;
        comp.ratio.value=4;
        var lp=ac.createBiquadFilter();
        lp.type='lowpass';
        lp.frequency.value=2600; // Silky warm institutional top-end roll-off
        masterGain=ac.createGain();
        masterGain.gain.setValueAtTime(0.92,ac.currentTime);
        dryBus=ac.createGain();
        dryBus.gain.setValueAtTime(0.72,ac.currentTime);
        wetBus=ac.createGain();
        wetBus.gain.setValueAtTime(0.36,ac.currentTime);
        var conv=ac.createConvolver();
        conv.buffer=makeReverbIR(ac,1.45,2.7);
        dryBus.connect(lp);
        wetBus.connect(conv);
        conv.connect(lp);
        lp.connect(comp);
        comp.connect(masterGain);
        masterGain.connect(ac.destination);

        if(ac.state==='running'){{
          updateSoundUi('running');
          scheduleMainCue(elapsedSec);
        }} else {{
          updateSoundUi('suspended');
          ac.resume().then(function(){{
            if(audioCtx===ac&&ac.state==='running'&&running){{
              updateSoundUi('running');
              var curT=startMs?((performance.now()-startMs)/1000):0;
              scheduleMainCue(curT);
            }}
          }}).catch(function(){{ updateSoundUi('suspended'); }});
        }}
      }}catch(e){{ updateSoundUi(); }}
    }}

    if(soundBtn){{
      soundBtn.addEventListener('click',function(e){{
        e.preventDefault();
        e.stopPropagation();
        if(soundPrefOn&&audioCtx&&audioCtx.state==='suspended'){{
          audioCtx.resume().then(function(){{
            updateSoundUi('running');
            var curT=startMs?((performance.now()-startMs)/1000):0;
            scheduleMainCue(curT);
          }}).catch(function(){{}});
          return;
        }}
        soundPrefOn=!soundPrefOn;
        try{{ localStorage.setItem('idx-sound',soundPrefOn?'on':'off'); }}catch(err){{}}
        if(soundPrefOn){{
          var curT2=startMs?((performance.now()-startMs)/1000):0;
          initIntroAudio(curT2);
        }} else {{
          teardownAudio();
          updateSoundUi();
        }}
        window.dispatchEvent(new CustomEvent('idx-sound-changed',{{detail:soundPrefOn?'on':'off'}}));
      }});
    }}

    // ---- Particle & Scatter Engine ----
    var rafId=0, running=false, scattering=false, startMs=0, scatterStartMs=0, scatterDur=0.98;
    var W=0, H=0, DPR=1, CX=0, CY=0, LOGO_SIZE=120, MAX_R=15;
    var heroPts=[], sparks=[], ambient=[], pulses=[], scatterShards=[];
    var sprCore=null, sprHalo=null, sprTheme='';

    function makeDiscSprite(size,rgb,kind){{
      var c=document.createElement('canvas');
      c.width=size; c.height=size;
      var g=c.getContext('2d');
      var h=size*0.5;
      var gr=g.createRadialGradient(h,h,0,h,h,h);
      if(kind==='halo'){{
        gr.addColorStop(0,'rgba('+rgb+',0.78)');
        gr.addColorStop(0.28,'rgba('+rgb+',0.32)');
        gr.addColorStop(0.62,'rgba('+rgb+',0.09)');
        gr.addColorStop(1,'rgba('+rgb+',0)');
      }} else {{
        gr.addColorStop(0,'rgba('+rgb+',1)');
        gr.addColorStop(0.78,'rgba('+rgb+',0.98)');
        gr.addColorStop(0.92,'rgba('+rgb+',0.65)');
        gr.addColorStop(1,'rgba('+rgb+',0)');
      }}
      g.fillStyle=gr;
      g.fillRect(0,0,size,size);
      return c;
    }}

    function ensureSprites(isLight){{
      var key=isLight?'L':'D';
      if(sprTheme===key&&sprCore&&sprHalo)return;
      sprTheme=key;
      var rgb=isLight?'18,20,24':'244,247,250';
      var haloRgb=isLight?'36,42,52':'255,255,255';
      sprCore=makeDiscSprite(64,rgb,'core');
      sprHalo=makeDiscSprite(96,haloRgb,'halo');
    }}

    function easeOutQuint(t){{ return 1-Math.pow(1-t,5); }}
    function easeOutCubic(t){{ return 1-Math.pow(1-t,3); }}
    function easeInOutCubic(t){{ return t<0.5?4*t*t*t:1-Math.pow(-2*t+2,3)/2; }}

    function randSeed(i){{
      var x=Math.sin(i*12.9898+78.233)*43758.5453;
      return x-Math.floor(x);
    }}

    function layoutIntro(){{
      DPR=Math.min(window.devicePixelRatio||1,2);
      W=window.innerWidth;
      H=window.innerHeight;
      canvas.width=Math.max(1,Math.floor(W*DPR));
      canvas.height=Math.max(1,Math.floor(H*DPR));
      ctx.setTransform(DPR,0,0,DPR,0,0);
      CX=W*0.5;
      CY=H*0.43;
      LOGO_SIZE=Math.min(136,Math.max(92,Math.min(W,H)*0.165));
      var step=LOGO_SIZE/3;
      MAX_R=step*0.415;
      if(wordmark){{
        wordmark.style.top=Math.round(CY+LOGO_SIZE*0.5+30)+'px';
      }}
    }}

    function buildParticles(){{
      layoutIntro();
      var step=LOGO_SIZE/3;
      var diag=Math.hypot(W,H);
      heroPts=[];
      sparks=[];
      ambient=[];
      pulses=[];
      scatterShards=[];

      for(var i=0;i<LOGO_DOTS.length;i++){{
        var d=LOGO_DOTS[i];
        var col=d[0], row=d[1], wgt=d[2];
        var tx=CX+(col-1.5)*step;
        var ty=CY+(row-1.5)*step;
        var tr=Math.max(2.2,wgt*MAX_R);
        var diagNorm=(col+(3-row))/6;
        var baseAng=(i/LOGO_DOTS.length)*Math.PI*2+0.38+randSeed(i*7+1)*0.34;
        var dist=diag*(0.40+randSeed(i*13+3)*0.26);
        var sx=CX+Math.cos(baseAng)*dist;
        var sy=CY+Math.sin(baseAng)*dist;
        var swirl=(i%2===0?1:-1)*(0.18+randSeed(i*19+5)*0.16);
        var mx=(sx+tx)*0.5-(ty-sy)*swirl;
        var my=(sy+ty)*0.5+(tx-sx)*swirl;
        heroPts.push({{
          col:col, row:row, wgt:wgt, diag:diagNorm,
          sx:sx, sy:sy, mx:mx, my:my, tx:tx, ty:ty, tr:tr,
          curX:sx, curY:sy, curR:1.6,
          tStart:0.04+diagNorm*0.16,
          tEnd:1.06+diagNorm*0.30,
          locked:false, flash:0, trail:[],
          // Outward scatter trajectory fields populated at scatter onset
          scStartX:tx, scStartY:ty, scEndX:tx, scEndY:ty, scCtrlX:tx, scCtrlY:ty, scDelay:0
        }});

        // 7 glowing satellite fusion dots per target dot coming from everywhere
        for(var k=0;k<7;k++){{
          var sid=i*17+k*31+9;
          var ang=randSeed(sid)*Math.PI*2;
          var sdist=diag*(0.34+randSeed(sid+2)*0.42);
          var ssx=CX+Math.cos(ang)*sdist;
          var ssy=CY+Math.sin(ang)*sdist;
          var sw2=(k%2===0?1:-1)*(0.14+randSeed(sid+4)*0.24);
          var smx=(ssx+tx)*0.5-(ty-ssy)*sw2;
          var smy=(ssy+ty)*0.5+(tx-ssx)*sw2;
          sparks.push({{
            targetIdx:i,
            sx:ssx, sy:ssy, mx:smx, my:smy, tx:tx, ty:ty,
            r:1.05+randSeed(sid+6)*1.85,
            tStart:randSeed(sid+8)*0.28,
            tEnd:0.86+diagNorm*0.28+randSeed(sid+10)*0.24,
            fused:false, trail:[]
          }});
        }}
      }}

      // 220 glowing ambient field dots scattered across the entire screen
      for(var a=0;a<220;a++){{
        var aid=a*23+101;
        var ax=randSeed(aid)*W;
        var ay=randSeed(aid+1)*H;
        var angA=Math.atan2(CY-ay,CX-ax);
        var spd=16+randSeed(aid+2)*48;
        ambient.push({{
          x0:ax, y0:ay,
          vx:Math.cos(angA)*spd,
          vy:Math.sin(angA)*spd,
          outAng:Math.atan2(ay-CY,ax-CX)+(randSeed(aid+7)-0.5)*0.45,
          outDist:85+randSeed(aid+8)*260,
          r:0.75+randSeed(aid+3)*1.65,
          phase:randSeed(aid+4)*Math.PI*2,
          freq:2.0+randSeed(aid+5)*3.4,
          glow:randSeed(aid+6)>0.72?1:0.35
        }});
      }}
    }}

    function qBez(t,p0,p1,p2){{
      var u=1-t;
      return u*u*p0+2*u*t*p1+t*t*p2;
    }}

    function cleanupIntro(){{
      running=false;
      scattering=false;
      if(rafId){{ cancelAnimationFrame(rafId); rafId=0; }}
      ctx.clearRect(0,0,W,H);
      document.documentElement.classList.remove('intro-active');
      overlay.classList.remove('is-canvas-ready','is-wordmark-on','is-scattering','is-passthrough');
      teardownAudio();
    }}

    function enterScatter(fast){{
      if(!running||scattering)return;
      scattering=true;
      scatterStartMs=performance.now();
      scatterDur=fast?0.52:1.02;
      try{{ sessionStorage.setItem('idx-intro-seen','1'); }}catch(e){{}}
      overlay.classList.add('is-scattering');
      playScatterCue();

      // Build graceful 360-degree outward scatter trajectories from EVERY dot's current live position
      var diag=Math.hypot(W,H);
      scatterShards=[];
      for(var i=0;i<heroPts.length;i++){{
        var hp=heroPts[i];
        hp.scStartX=hp.curX||hp.tx;
        hp.scStartY=hp.curY||hp.ty;
        hp.trail=[];
        var radAng=Math.atan2(hp.scStartY-CY,hp.scStartX-CX);
        if(!isFinite(radAng))radAng=i*0.39;
        var outAng=radAng+(randSeed(i*41+7)-0.5)*0.48;
        var outDist=diag*(0.30+randSeed(i*53+11)*0.34);
        hp.scEndX=hp.scStartX+Math.cos(outAng)*outDist;
        hp.scEndY=hp.scStartY+Math.sin(outAng)*outDist;
        var curl=(i%2===0?1:-1)*(0.12+randSeed(i*61+3)*0.16);
        hp.scCtrlX=(hp.scStartX+hp.scEndX)*0.5-(hp.scEndY-hp.scStartY)*curl;
        hp.scCtrlY=(hp.scStartY+hp.scEndY)*0.5+(hp.scEndX-hp.scStartX)*curl;
        hp.scDelay=randSeed(i*29+5)*(fast?0.04:0.12);

        // Emit a crisp pulse wave from the hero curve dots on release
        if(hp.wgt>=0.70&&!fast){{
          pulses.push({{x:hp.scStartX,y:hp.scStartY,r0:hp.tr,age:0}});
        }}

        // 6 luminous micro-dots bursting out of each Logo #05 dot across the entire screen
        var shardCount=hp.wgt>=0.65?7:5;
        for(var k=0;k<shardCount;k++){{
          var sid=i*71+k*37+19;
          var sAng=outAng+(randSeed(sid)-0.5)*1.65;
          var sDist=diag*(0.18+randSeed(sid+2)*0.46);
          var ex=hp.scStartX+Math.cos(sAng)*sDist;
          var ey=hp.scStartY+Math.sin(sAng)*sDist;
          var sCurl=(k%2===0?1:-1)*(0.10+randSeed(sid+4)*0.22);
          scatterShards.push({{
            sx:hp.scStartX, sy:hp.scStartY,
            cx:(hp.scStartX+ex)*0.5-(ey-hp.scStartY)*sCurl,
            cy:(hp.scStartY+ey)*0.5+(ex-hp.scStartX)*sCurl,
            ex:ex, ey:ey,
            r:1.0+randSeed(sid+6)*(1.2+hp.wgt*2.0),
            delay:randSeed(sid+8)*(fast?0.04:0.14),
            trail:[]
          }});
        }}
      }}
    }}

    function renderIntro(ts){{
      if(!running)return;
      if(!startMs)startMs=ts;
      var t=(ts-startMs)/1000;
      var isLight=document.documentElement.dataset.theme==='light';
      ensureSprites(isLight);
      var rgb=isLight?'22,25,30':'242,245,250';

      // Clear alpha canvas every frame so background can dissolve seamlessly through the live app
      ctx.clearRect(0,0,W,H);

      var scatterP=0;
      var bgAlpha=1.0;
      if(scattering){{
        scatterP=Math.min(1,Math.max(0,(ts-scatterStartMs)/(scatterDur*1000)));
        // Backdrop dissolves smoothly from 1.0 -> 0.0 while glowing dots are actively scattering across the live app!
        var bgT=Math.min(1,Math.max(0,(scatterP-0.06)/0.64));
        bgAlpha=1.0-easeInOutCubic(bgT);
        if(scatterP>=0.36&&!overlay.classList.contains('is-passthrough')){{
          overlay.classList.add('is-passthrough');
          document.documentElement.classList.remove('intro-active');
          overlay.style.display='flex';
        }}
        if(scatterP>=1.0){{
          overlay.style.display='';
          cleanupIntro();
          return;
        }}
      }}

      // Paint controllable obsidian/light backdrop (dissolves cleanly through the app during scatter!)
      if(bgAlpha>0.004){{
        ctx.globalAlpha=bgAlpha;
        ctx.fillStyle=isLight?'#e9ecef':'#030405';
        ctx.fillRect(0,0,W,H);
        // Subtle atmospheric center glow
        var centerGlow=Math.min(1,Math.max(0,(t-0.35)/0.95))*bgAlpha;
        if(centerGlow>0.01){{
          var cg=ctx.createRadialGradient(CX,CY,0,CX,CY,LOGO_SIZE*2.5);
          cg.addColorStop(0,'rgba('+rgb+','+(isLight?0.065*centerGlow:0.105*centerGlow).toFixed(3)+')');
          cg.addColorStop(0.45,'rgba('+rgb+','+(isLight?0.02*centerGlow:0.035*centerGlow).toFixed(3)+')');
          cg.addColorStop(1,'rgba(0,0,0,0)');
          ctx.fillStyle=cg;
          ctx.beginPath();
          ctx.arc(CX,CY,LOGO_SIZE*2.5,0,Math.PI*2);
          ctx.fill();
        }}
      }}
      if(!overlay.classList.contains('is-canvas-ready')){{
        overlay.classList.add('is-canvas-ready');
      }}

      // 1) Ambient glowing field dots (gently expand outward & blend into live halftone wave on scatter)
      var pullPhase=t<1.45?easeInOutCubic(Math.min(1,t/1.45)):(1.0-(t-1.45)*0.22);
      var ambScatterEase=scattering?easeOutCubic(scatterP):0;
      var ambFade=scattering?Math.max(0,1-Math.pow(scatterP,1.35)):1;
      if(ambFade>0.01){{
        for(var ai=0;ai<ambient.length;ai++){{
          var am=ambient[ai];
          var ax=am.x0+am.vx*pullPhase*0.65+Math.cos(am.outAng)*am.outDist*ambScatterEase;
          var ay=am.y0+am.vy*pullPhase*0.65+Math.sin(am.outAng)*am.outDist*ambScatterEase;
          var tw=0.5+0.5*Math.sin(t*am.freq+am.phase);
          var fadeIn=Math.min(1,t/0.35);
          var aAlpha=(0.14+tw*0.56)*fadeIn*ambFade;
          var ar=am.r*(0.85+tw*0.38)*(1-ambScatterEase*0.25);
          if(am.glow>0.5&&tw>0.55){{
            var agr=ar*4.0;
            ctx.globalAlpha=aAlpha*0.40;
            ctx.drawImage(sprHalo,ax-agr,ay-agr,agr*2,agr*2);
          }}
          ctx.globalAlpha=aAlpha;
          ctx.drawImage(sprCore,ax-ar,ay-ar,ar*2,ar*2);
        }}
      }}

      // 2) Converging satellite fusion sparks (pre-scatter only)
      if(!scattering){{
        for(var si=0;si<sparks.length;si++){{
          var sp=sparks[si];
          if(t<sp.tStart)continue;
          var u=(t-sp.tStart)/Math.max(0.05,sp.tEnd-sp.tStart);
          if(u>=1){{
            if(!sp.fused){{
              sp.fused=true;
              if(heroPts[sp.targetIdx])heroPts[sp.targetIdx].flash=Math.min(1.2,heroPts[sp.targetIdx].flash+0.26);
            }}
            continue;
          }}
          var e=easeOutQuint(u);
          var sx=qBez(e,sp.sx,sp.mx,sp.tx);
          var sy=qBez(e,sp.sy,sp.my,sp.ty);
          sp.trail.push([sx,sy]);
          if(sp.trail.length>7)sp.trail.shift();

          var fadeEdge=Math.min(1,u*5)*Math.min(1,(1-u)*4.2);
          for(var ti=0;ti<sp.trail.length-1;ti++){{
            var tp=sp.trail[ti];
            var frac=(ti+1)/sp.trail.length;
            var tr2=sp.r*frac*0.82;
            ctx.globalAlpha=fadeEdge*frac*0.32;
            ctx.drawImage(sprCore,tp[0]-tr2,tp[1]-tr2,tr2*2,tr2*2);
          }}
          var hr=sp.r*3.8;
          ctx.globalAlpha=fadeEdge*0.58;
          ctx.drawImage(sprHalo,sx-hr,sy-hr,hr*2,hr*2);
          ctx.globalAlpha=fadeEdge*0.95;
          ctx.drawImage(sprCore,sx-sp.r,sy-sp.r,sp.r*2,sp.r*2);
        }}

        // 3) Subtle geometric telemetry filaments briefly linking arriving dots
        if(t>0.55&&t<1.65){{
          var netFade=Math.min(1,(t-0.55)/0.35)*Math.min(1,(1.65-t)/0.40);
          ctx.globalAlpha=1;
          ctx.lineWidth=0.75;
          for(var f1=0;f1<heroPts.length;f1++){{
            var pA=heroPts[f1];
            if(pA.trail.length===0)continue;
            var lastA=pA.trail[pA.trail.length-1];
            for(var f2=f1+1;f2<heroPts.length;f2++){{
              var pB=heroPts[f2];
              if(Math.abs(pA.col-pB.col)+Math.abs(pA.row-pB.row)!==1)continue;
              if(pB.trail.length===0)continue;
              var lastB=pB.trail[pB.trail.length-1];
              var dAB=Math.hypot(lastA[0]-lastB[0],lastA[1]-lastB[1]);
              if(dAB<LOGO_SIZE*0.72){{
                var la=(1-dAB/(LOGO_SIZE*0.72))*0.15*netFade;
                ctx.strokeStyle='rgba('+rgb+','+la.toFixed(3)+')';
                ctx.beginPath();
                ctx.moveTo(lastA[0],lastA[1]);
                ctx.lineTo(lastB[0],lastB[1]);
                ctx.stroke();
              }}
            }}
          }}
        }}
      }}

      // 4) Expanding lock-in & release light rings
      for(var pi=pulses.length-1;pi>=0;pi--){{
        var pl=pulses[pi];
        pl.age+=0.038;
        if(pl.age>=1){{ pulses.splice(pi,1); continue; }}
        var pr=pl.r0+easeOutQuint(pl.age)*pl.r0*2.8;
        ctx.globalAlpha=(1-pl.age)*(isLight?0.30:0.44);
        ctx.strokeStyle='rgba('+rgb+',1)';
        ctx.lineWidth=1.15*(1-pl.age*0.5);
        ctx.beginPath();
        ctx.arc(pl.x,pl.y,pr,0,Math.PI*2);
        ctx.stroke();
      }}

      // 5) Scatter Shards erupting outward from Logo #05 directly across the emerging live app!
      if(scattering){{
        for(var qi=0;qi<scatterShards.length;qi++){{
          var sh=scatterShards[qi];
          var su=Math.min(1,Math.max(0,(scatterP-sh.delay)/Math.max(0.15,1-sh.delay)));
          if(su<=0||su>=1)continue;
          var se=easeOutCubic(su);
          var qx=qBez(se,sh.sx,sh.cx,sh.ex);
          var qy=qBez(se,sh.sy,sh.cy,sh.ey);
          sh.trail.push([qx,qy]);
          if(sh.trail.length>6)sh.trail.shift();
          var sAlpha=Math.min(1,su*7)*Math.pow(1-su,1.45);
          var sr=sh.r*(1-su*0.42);
          for(var st=0;st<sh.trail.length-1;st++){{
            var stp=sh.trail[st];
            var sf=(st+1)/sh.trail.length;
            var str=sr*sf*0.75;
            ctx.globalAlpha=sAlpha*sf*0.30;
            ctx.drawImage(sprCore,stp[0]-str,stp[1]-str,str*2,str*2);
          }}
          var shr=sr*3.8;
          ctx.globalAlpha=sAlpha*(isLight?0.42:0.65);
          ctx.drawImage(sprHalo,qx-shr,qy-shr,shr*2,shr*2);
          ctx.globalAlpha=sAlpha*0.95;
          ctx.drawImage(sprCore,qx-sr,qy-sr,sr*2,sr*2);
        }}
      }}

      // 6) The 16 Hero Archipelago Matrix Dots (Converging -> Locked Logo #05 -> 360° Scatter Outward!)
      var sheenPos=(t-1.38)/0.68;
      for(var hi=0;hi<heroPts.length;hi++){{
        var hp=heroPts[hi];
        if(!scattering){{
          if(t<hp.tStart)continue;
          var u2=Math.min(1,(t-hp.tStart)/Math.max(0.05,hp.tEnd-hp.tStart));
          var e2=easeOutQuint(u2);
          var hx=qBez(e2,hp.sx,hp.mx,hp.tx);
          var hy=qBez(e2,hp.sy,hp.my,hp.ty);
          hp.curX=hx; hp.curY=hy;
          hp.trail.push([hx,hy]);
          if(hp.trail.length>8)hp.trail.shift();

          if(u2>=0.985&&!hp.locked){{
            hp.locked=true;
            hp.flash=Math.max(hp.flash,0.95);
            if(hp.wgt>=0.55){{
              pulses.push({{x:hp.tx,y:hp.ty,r0:hp.tr,age:0}});
            }}
          }}
          hp.flash*=0.90;

          if(u2<0.97){{
            var trailFade=Math.min(1,(1-u2)*6);
            for(var k2=0;k2<hp.trail.length-1;k2++){{
              var pt=hp.trail[k2];
              var fr=(k2+1)/hp.trail.length;
              var rTrail=(1.4+hp.tr*0.42)*fr;
              ctx.globalAlpha=trailFade*fr*0.34;
              ctx.drawImage(sprCore,pt[0]-rTrail,pt[1]-rTrail,rTrail*2,rTrail*2);
            }}
          }}

          var curR=1.6+(hp.tr-1.6)*Math.pow(e2,1.6);
          var sheenBoost=0;
          if(sheenPos>-0.25&&sheenPos<1.35){{
            var sd=Math.abs(hp.diag-sheenPos);
            if(sd<0.28){{ sheenBoost=Math.pow(1-sd/0.28,2); }}
          }}
          curR*=(1+hp.flash*0.14+sheenBoost*0.14);
          hp.curR=curR;

          var haloStrength=(u2<0.98?0.78:0.24+hp.wgt*0.20)+hp.flash*0.62+sheenBoost*0.68;
          var haloR=curR*(2.4+hp.flash*1.6+sheenBoost*1.4);
          ctx.globalAlpha=Math.min(0.85,haloStrength*(isLight?0.45:0.78));
          ctx.drawImage(sprHalo,hx-haloR,hy-haloR,haloR*2,haloR*2);

          var baseOp=u2<0.98?Math.min(1,u2*4+0.3):(0.58+hp.wgt*0.42);
          ctx.globalAlpha=Math.min(1,baseOp+sheenBoost*0.35+hp.flash*0.25);
          ctx.drawImage(sprCore,hx-curR,hy-curR,curR*2,curR*2);
        }} else {{
          // Scatter outward across the emerging live workspace!
          var hu=Math.min(1,Math.max(0,(scatterP-hp.scDelay)/Math.max(0.18,1-hp.scDelay)));
          var he=easeOutCubic(hu);
          var ox=qBez(he,hp.scStartX,hp.scCtrlX,hp.scEndX);
          var oy=qBez(he,hp.scStartY,hp.scCtrlY,hp.scEndY);
          hp.trail.push([ox,oy]);
          if(hp.trail.length>7)hp.trail.shift();

          // Smoothly shrink Logo #05 dot into a fine luminous halftone spark as it scatters into the app
          var outR=Math.max(1.2,hp.tr*(1-he*0.72));
          var outAlpha=Math.pow(Math.max(0,1-hu),1.35);
          if(outAlpha<=0.01)continue;

          for(var kt=0;kt<hp.trail.length-1;kt++){{
            var otp=hp.trail[kt];
            var ofr=(kt+1)/hp.trail.length;
            var otr=outR*ofr*0.8;
            ctx.globalAlpha=outAlpha*ofr*0.34;
            ctx.drawImage(sprCore,otp[0]-otr,otp[1]-otr,otr*2,otr*2);
          }}
          var ohr=outR*(3.2+he*1.4);
          ctx.globalAlpha=outAlpha*(isLight?0.44:0.72);
          ctx.drawImage(sprHalo,ox-ohr,oy-ohr,ohr*2,ohr*2);
          ctx.globalAlpha=outAlpha;
          ctx.drawImage(sprCore,ox-outR,oy-outR,outR*2,outR*2);
        }}
      }}

      // Reveal crisp "IDX Research" wordmark once dots converge
      if(!scattering&&t>=1.28&&!overlay.classList.contains('is-wordmark-on')){{
        overlay.classList.add('is-wordmark-on');
      }}

      // Trigger seamless 360° scatter-through-the-app transition (NO flat fade-out!)
      if(!scattering&&t>=2.28){{
        enterScatter(false);
      }}

      if(running){{
        rafId=requestAnimationFrame(renderIntro);
      }}
    }}

    function startIntro(){{
      var reduced=window.matchMedia&&window.matchMedia('(prefers-reduced-motion: reduce)').matches;
      soundPrefOn=localStorage.getItem('idx-sound')!=='off';
      overlay.style.display='';
      document.documentElement.classList.add('intro-active');
      overlay.classList.remove('is-canvas-ready','is-wordmark-on','is-scattering','is-passthrough');
      if(rafId){{ cancelAnimationFrame(rafId); rafId=0; }}
      running=true;
      scattering=false;
      startMs=0;
      buildParticles();
      initIntroAudio(0);
      if(reduced){{
        heroPts.forEach(function(hp){{ hp.tStart=0; hp.tEnd=0.01; hp.locked=true; hp.curX=hp.tx; hp.curY=hp.ty; }});
        sparks=[];
        overlay.classList.add('is-wordmark-on');
        renderIntro(performance.now()+1800);
        setTimeout(function(){{ cleanupIntro(); }},480);
        return;
      }}
      rafId=requestAnimationFrame(renderIntro);
    }}

    window.IDXReplayIntro=startIntro;
    overlay.addEventListener('click',function(){{ enterScatter(true); }});
    document.addEventListener('keydown',function(e){{
      if(e.key==='Escape'&&running)enterScatter(true);
    }});
    window.addEventListener('resize',function(){{ if(running)layoutIntro(); }},{{passive:true}});

    if(document.documentElement.classList.contains('intro-active')){{
      startIntro();
    }}
  }})();


  // ---------- Customizable Watchlist (Search to Add + Hover to Remove) ----------
  function bindWatchlist(){{
  (function(){{
    var wlInp=document.getElementById('wlSearchInput');
    var wlMenu=document.getElementById('wlAcMenu');
    var langParam='{lang_s}';
    function escH(s){{ return String(s||'').replace(/&/g,'&amp;').replace(/</g,'&lt;').replace(/>/g,'&gt;').replace(/"/g,'&quot;'); }}
    function fmtPct(v){{
      if(v===null||v===undefined||!isFinite(v))return 'n/a';
      return (v*100).toFixed(1)+'%';
    }}
    function fmtPrice(v){{
      if(v===null||v===undefined||!isFinite(v))return 'n/a';
      return Number(v).toLocaleString('en-US',{{minimumFractionDigits:2,maximumFractionDigits:2}});
    }}
    function syncEmptyState(container){{
      if(!container)return;
      var items=container.querySelectorAll('[data-watch-ticker]');
      var emp=container.querySelector('.wl-empty');
      if(items.length===0&&!emp){{
        var d=document.createElement('div');
        d.className='wl-empty';
        d.textContent='Watchlist is empty. Use the search box above to add stocks.';
        container.appendChild(d);
      }} else if(items.length>0&&emp){{
        emp.remove();
      }}
    }}
    if(wlInp&&wlMenu&&window.bindStockAutocomplete){{
      window.bindStockAutocomplete(wlInp,wlMenu,{{
        onSelect:function(it){{
          wlInp.value='';
          var ticker=(it.ticker||'').toUpperCase();
          var market=(it.market==='IDX')?'IDX':'US';
          if(!ticker)return;
          fetch('/api/watchlist/add',{{
            method:'POST',
            headers:{{'Content-Type':'application/json'}},
            body:JSON.stringify({{ticker:ticker,market:market}})
          }}).then(function(r){{ return r.json(); }}).then(function(d){{
            if(!d||!d.ok)return;
            var mode=wlInp.dataset.wlMode||'pills';
            var listEl=document.getElementById('watchlistItems');
            if(!listEl)return;
            var existing=listEl.querySelector('[data-watch-ticker="'+d.ticker+'"]');
            if(existing){{
              existing.style.outline='1px solid var(--ice)';
              setTimeout(function(){{ existing.style.outline=''; }},700);
              return;
            }}
            var emp=listEl.querySelector('.wl-empty');
            if(emp)emp.remove();
            var pct=d.change_pct;
            var up=pct!==null&&pct!==undefined&&pct>=0;
            if(mode==='pills'){{
              var wrap=document.createElement('div');
              wrap.className='watch-pill-item';
              wrap.dataset.watchTicker=d.ticker;
              wrap.innerHTML='<a class="watch-pill" href="/stock/'+encodeURIComponent(d.ticker)+'?market='+encodeURIComponent(d.market)+'&lang='+encodeURIComponent(langParam)+'">'
                +'<span class="watch-pill-left"><img class="co-logo co-logo-xs" src="/api/logo/'+encodeURIComponent(d.ticker)+'" alt="'+escH(d.ticker)+'"><span>'+escH(d.ticker)+'</span></span>'
                +'<span class="'+(up?'watch-pill-delta-up':'watch-pill-delta-down')+'">'+fmtPct(pct)+'</span></a>'
                +'<button type="button" class="watch-rm-btn" data-watch-rm="'+escH(d.ticker)+'" aria-label="Remove '+escH(d.ticker)+'" title="Remove '+escH(d.ticker)+' from watchlist">&times;</button>';
              listEl.appendChild(wrap);
            }} else {{
              var row=document.createElement('div');
              row.className='watchrow';
              row.dataset.watchTicker=d.ticker;
              var chgHtml=(pct===null||pct===undefined)?'n/a':'<span class="'+(up?'up':'down')+' stat-nums">'+(pct>0?'+':'')+(pct*100).toFixed(2)+'%</span>';
              row.innerHTML='<a class="co-cell" href="/stock/'+encodeURIComponent(d.ticker)+'?market='+encodeURIComponent(d.market)+'&lang='+encodeURIComponent(langParam)+'">'
                +'<img class="co-logo co-logo-xs" src="/api/logo/'+encodeURIComponent(d.ticker)+'" alt="'+escH(d.ticker)+'">'
                +'<span class="ticker">'+escH(d.ticker)+'</span></a>'
                +'<span class="wr-main"><span class="wr-name">'+escH(d.name||d.ticker)+'</span></span>'
                +'<span class="wr-vals"><span class="stat-nums">'+fmtPrice(d.price)+'</span> <span class="muted xs">'+escH(d.currency||'')+'</span><br>'+chgHtml+'</span>'
                +'<button type="button" class="watch-rm-btn" data-watch-rm="'+escH(d.ticker)+'" aria-label="Remove '+escH(d.ticker)+'" title="Remove '+escH(d.ticker)+' from watchlist">&times;</button>';
              listEl.appendChild(row);
            }}
          }}).catch(function(){{}});
        }}
      }});
    }}
    document.addEventListener('click',function(e){{
      var rm=e.target&&e.target.closest?e.target.closest('.watch-rm-btn'):null;
      if(!rm)return;
      e.preventDefault();
      e.stopPropagation();
      var ticker=rm.dataset.watchRm;
      if(!ticker)return;
      var item=rm.closest('[data-watch-ticker]');
      var listEl=item&&item.parentElement;
      if(item)item.remove();
      syncEmptyState(listEl);
      fetch('/api/watchlist/remove',{{
        method:'POST',
        headers:{{'Content-Type':'application/json'}},
        body:JSON.stringify({{ticker:ticker}})
      }}).catch(function(){{}});
    }});
  }})();
  }}

  // ---------- Customizable Workspace Boxes Engine (Drag, Swap, Presets, Add/Hide · SQLite + localStorage) ----------
  function bindWorkspace(){{
  (function(){{
    var KEY='idx-hidden-widgets';
    var LAYOUT_KEY='idx-workspace-layout';
    var PRESET_KEY='idx-workspace-preset';
    var DEFAULT_LAYOUT={{
      left:[['overview'],['heatmap','capital'],['fin_flow','rsi'],['financials'],['peers'],['dcf_sandbox'],['layer2','layer3'],['exec_summary']],
      right:[['watchlist'],['thesis_notes'],['layers_donut'],['ai_assistant'],['upload'],['news']]
    }};
    var ALL_WIDGET_IDS=['overview','heatmap','capital','fin_flow','rsi','financials','peers','dcf_sandbox','layer2','layer3','exec_summary','watchlist','thesis_notes','layers_donut','ai_assistant','upload','news'];
    var RIGHT_DEFAULT_SET={{watchlist:1,thesis_notes:1,layers_donut:1,ai_assistant:1,upload:1,news:1}};
    var PRESETS={{
      full:{{
        name:'Full Terminal',
        desc:'All 17 charts, statements, DCF, filings, AI & news.',
        hidden:[],
        layout:DEFAULT_LAYOUT
      }},
      stock_reader:{{
        name:'Stock Reader (Price & News)',
        desc:'Clean price action, RSI, activity heatmap, watchlist, notes & news.',
        hidden:['capital','fin_flow','financials','peers','dcf_sandbox','layer2','layer3','exec_summary','layers_donut','ai_assistant','upload'],
        layout:{{
          left:[['overview'],['rsi','heatmap'],['peers'],['financials'],['capital','fin_flow'],['dcf_sandbox'],['layer2','layer3'],['exec_summary']],
          right:[['watchlist'],['news'],['thesis_notes'],['ai_assistant'],['layers_donut'],['upload']]
        }}
      }},
      tech_numbers:{{
        name:'Technical & Numbers Analyst',
        desc:'Charts, RSI, heatmap, financials, multiples & live DCF valuation.',
        hidden:['layer2','layer3','exec_summary','layers_donut','ai_assistant','upload','news','thesis_notes'],
        layout:{{
          left:[['overview'],['rsi','heatmap'],['fin_flow','capital'],['financials'],['peers'],['dcf_sandbox'],['layer2','layer3'],['exec_summary']],
          right:[['watchlist'],['thesis_notes'],['layers_donut'],['ai_assistant'],['upload'],['news']]
        }}
      }},
      fundamental:{{
        name:'Fundamental Deep-Dive',
        desc:'Financials, DCF sandbox, peers, MD&A, ESG, executive summary & filing AI.',
        hidden:['heatmap','rsi','news'],
        layout:{{
          left:[['overview'],['financials'],['dcf_sandbox'],['peers'],['layer2','layer3'],['exec_summary'],['fin_flow','capital'],['heatmap','rsi']],
          right:[['watchlist'],['thesis_notes'],['ai_assistant'],['layers_donut'],['upload'],['news']]
        }}
      }},
      exec_minimal:{{
        name:'Executive Brief (Minimal)',
        desc:'Focused 1-screen decision view: chart, summary, peers, AI & notes.',
        hidden:['heatmap','capital','fin_flow','rsi','financials','dcf_sandbox','layer2','layer3','layers_donut','upload','news'],
        layout:{{
          left:[['overview'],['exec_summary'],['peers'],['financials'],['dcf_sandbox'],['heatmap','capital'],['fin_flow','rsi'],['layer2','layer3']],
          right:[['watchlist'],['thesis_notes'],['ai_assistant'],['layers_donut'],['upload'],['news']]
        }}
      }}
    }};
    var PRESET_ORDER=['full','stock_reader','tech_numbers','fundamental','exec_minimal'];
    var toastTimer=null;
    var draggingId=null;

    function cloneLayout(l){{
      return JSON.parse(JSON.stringify(l||DEFAULT_LAYOUT));
    }}
    function normalizeLayout(raw){{
      if(!raw||typeof raw!=='object'||!Array.isArray(raw.left)||!Array.isArray(raw.right))return cloneLayout(DEFAULT_LAYOUT);
      var seen=new Set();
      function cleanCol(col){{
        var out=[];
        col.forEach(function(slot){{
          var arr=Array.isArray(slot)?slot:[slot];
          var row=[];
          arr.forEach(function(id){{
            if(typeof id==='string'&&ALL_WIDGET_IDS.indexOf(id)!==-1&&!seen.has(id)){{
              seen.add(id);
              row.push(id);
            }}
          }});
          if(row.length)out.push(row.slice(0,2));
        }});
        return out;
      }}
      var res={{left:cleanCol(raw.left),right:cleanCol(raw.right)}};
      ALL_WIDGET_IDS.forEach(function(id){{
        if(!seen.has(id)){{
          (RIGHT_DEFAULT_SET[id]?res.right:res.left).push([id]);
          seen.add(id);
        }}
      }});
      return res;
    }}
    function readLocalHidden(){{
      try{{
        var v=JSON.parse(localStorage.getItem(KEY)||'[]');
        return Array.isArray(v)?v:[];
      }}catch(e){{ return []; }}
    }}
    function readLocalLayout(){{
      try{{
        var raw=localStorage.getItem(LAYOUT_KEY);
        return raw?normalizeLayout(JSON.parse(raw)):cloneLayout(DEFAULT_LAYOUT);
      }}catch(e){{ return cloneLayout(DEFAULT_LAYOUT); }}
    }}
    var hidden=new Set(readLocalHidden());
    var layout=readLocalLayout();
    var activePreset=localStorage.getItem(PRESET_KEY)||'';

    function persist(includeLayout){{
      var arr=Array.from(hidden);
      try{{ localStorage.setItem(KEY,JSON.stringify(arr)); }}catch(e){{}}
      try{{ localStorage.setItem(PRESET_KEY,activePreset||''); }}catch(e){{}}
      var payload={{hidden:arr}};
      if(includeLayout){{
        try{{ localStorage.setItem(LAYOUT_KEY,JSON.stringify(layout)); }}catch(e){{}}
        payload.layout=layout;
      }}
      return fetch('/api/prefs/widgets',{{
        method:'POST',
        headers:{{'Content-Type':'application/json'}},
        body:JSON.stringify(payload)
      }}).catch(function(){{}});
    }}

    function ensurePanelControls(panel){{
      if(panel.dataset.wsBound==='1')return;
      panel.dataset.wsBound='1';
      var id=panel.dataset.widget;
      var head=panel.querySelector('.panel-head')||panel.querySelector('.chart-topbar');
      if(head){{
        var grip=document.createElement('span');
        grip.className='widget-drag-handle';
        grip.title='Drag to move or swap with another box';
        grip.setAttribute('aria-label','Drag to reorder');
        grip.innerHTML='<svg width="12" height="14" viewBox="0 0 12 14" fill="currentColor" aria-hidden="true"><circle cx="3.5" cy="3" r="1.25"/><circle cx="8.5" cy="3" r="1.25"/><circle cx="3.5" cy="7" r="1.25"/><circle cx="8.5" cy="7" r="1.25"/><circle cx="3.5" cy="11" r="1.25"/><circle cx="8.5" cy="11" r="1.25"/></svg>';
        grip.addEventListener('mousedown',function(){{ panel.dataset.gripDown='1'; }});
        var titleAnchor=head.querySelector('.panel-head-left')||head.querySelector('.panel-title')||head.querySelector('.asset-badge');
        if(titleAnchor){{
          titleAnchor.insertBefore(grip,titleAnchor.firstChild);
        }} else {{
          head.insertBefore(grip,head.firstChild);
        }}

        var hideBtn=head.querySelector('.widget-hide-btn');
        if(hideBtn&&hideBtn.parentElement){{
          var swapBtn=document.createElement('button');
          swapBtn.type='button';
          swapBtn.className='widget-swap-btn';
          swapBtn.title='Swap Left ↔ Right in this row';
          swapBtn.setAttribute('aria-label','Swap position');
          swapBtn.innerHTML='&#8644;';
          swapBtn.addEventListener('click',function(ev){{
            ev.preventDefault();
            ev.stopPropagation();
            swapWithPairSibling(id);
          }});
          hideBtn.parentElement.insertBefore(swapBtn,hideBtn);
        }}
      }}
      panel.setAttribute('draggable','true');
      panel.addEventListener('dragstart',function(e){{
        var allow=panel.dataset.gripDown==='1'||document.body.classList.contains('is-editing-layout');
        if(!allow){{
          var t=e.target;
          if(t&&t.closest&&t.closest('a,button,input,textarea,select,svg,table')){{ e.preventDefault(); return; }}
          if(!(t&&t.closest&&t.closest('.panel-head,.chart-topbar'))){{ e.preventDefault(); return; }}
        }}
        panel.dataset.gripDown='0';
        draggingId=id;
        panel.classList.add('is-dragging');
        document.body.classList.add('is-dragging-any');
        if(e.dataTransfer){{
          e.dataTransfer.effectAllowed='move';
          e.dataTransfer.setData('text/plain',id);
        }}
      }});
      panel.addEventListener('dragend',function(){{
        panel.dataset.gripDown='0';
        draggingId=null;
        panel.classList.remove('is-dragging');
        document.body.classList.remove('is-dragging-any');
        document.querySelectorAll('.is-drop-target').forEach(function(x){{ x.classList.remove('is-drop-target'); }});
      }});
      panel.addEventListener('dragover',function(e){{
        if(!draggingId||draggingId===id)return;
        e.preventDefault();
        if(e.dataTransfer)e.dataTransfer.dropEffect='move';
        panel.classList.add('is-drop-target');
      }});
      panel.addEventListener('dragleave',function(e){{
        if(!panel.contains(e.relatedTarget))panel.classList.remove('is-drop-target');
      }});
      panel.addEventListener('drop',function(e){{
        e.preventDefault();
        panel.classList.remove('is-drop-target');
        var src=draggingId||(e.dataTransfer&&e.dataTransfer.getData('text/plain'));
        if(!src||src===id)return;
        swapWidgets(src,id);
      }});
    }}

    function flashWidget(id){{
      var el=document.querySelector('[data-widget="'+id+'"]');
      if(!el)return;
      el.classList.remove('is-just-swapped');
      void el.offsetWidth;
      el.classList.add('is-just-swapped');
    }}

    function swapWidgets(idA,idB){{
      var posA=null,posB=null;
      ['left','right'].forEach(function(col){{
        layout[col].forEach(function(row,ri){{
          row.forEach(function(w,ci){{
            if(w===idA)posA={{col:col,ri:ri,ci:ci}};
            if(w===idB)posB={{col:col,ri:ri,ci:ci}};
          }});
        }});
      }});
      if(!posA||!posB)return;
      layout[posA.col][posA.ri][posA.ci]=idB;
      layout[posB.col][posB.ri][posB.ci]=idA;
      activePreset='';
      applyDomOrder();
      applyVisibility();
      persist(true);
      flashWidget(idA);
      flashWidget(idB);
    }}

    function swapWithPairSibling(id){{
      var sibling=null;
      ['left','right'].forEach(function(col){{
        layout[col].forEach(function(row){{
          if(row.length===2){{
            if(row[0]===id)sibling=row[1];
            else if(row[1]===id)sibling=row[0];
          }}
        }});
      }});
      if(sibling)swapWidgets(id,sibling);
    }}

    function moveWidgetToCol(id,targetCol){{
      ['left','right'].forEach(function(col){{
        layout[col]=layout[col].map(function(row){{
          return row.filter(function(w){{ return w!==id; }});
        }}).filter(function(row){{ return row.length>0; }});
      }});
      layout[targetCol].push([id]);
      activePreset='';
      applyDomOrder();
      applyVisibility();
      persist(true);
      flashWidget(id);
    }}

    function applyDomOrder(){{
      var grid=document.getElementById('wsGrid');
      if(!grid)return;
      var leftCol=grid.querySelector('[data-ws-col="left"]');
      var rightCol=grid.querySelector('[data-ws-col="right"]');
      if(!leftCol||!rightCol)return;
      var byId={{}};
      grid.querySelectorAll('[data-widget]').forEach(function(el){{
        ensurePanelControls(el);
        byId[el.dataset.widget]=el;
      }});
      function rebuildCol(colEl,rows,colKey){{
        var dz=colEl.querySelector('.ws-col-dropzone');
        while(colEl.firstChild)colEl.removeChild(colEl.firstChild);
        rows.forEach(function(row){{
          var els=row.map(function(id){{ return byId[id]; }}).filter(Boolean);
          if(!els.length)return;
          if(els.length===2){{
            var split=document.createElement('div');
            split.className='bento-split';
            els.forEach(function(el){{
              var sb=el.querySelector('.widget-swap-btn');
              if(sb)sb.style.display='';
              split.appendChild(el);
            }});
            colEl.appendChild(split);
          }} else {{
            var sb=els[0].querySelector('.widget-swap-btn');
            if(sb)sb.style.display='none';
            colEl.appendChild(els[0]);
          }}
        }});
        if(!dz){{
          dz=document.createElement('div');
          dz.className='ws-col-dropzone';
          dz.dataset.dropCol=colKey;
          dz.textContent='Drop any box here to move to '+(colKey==='left'?'Left':'Right')+' column';
          dz.addEventListener('dragover',function(e){{
            if(!draggingId)return;
            e.preventDefault();
            dz.classList.add('is-drop-target');
          }});
          dz.addEventListener('dragleave',function(){{ dz.classList.remove('is-drop-target'); }});
          dz.addEventListener('drop',function(e){{
            e.preventDefault();
            dz.classList.remove('is-drop-target');
            var src=draggingId||(e.dataTransfer&&e.dataTransfer.getData('text/plain'));
            if(src)moveWidgetToCol(src,colKey);
          }});
        }}
        colEl.appendChild(dz);
      }}
      rebuildCol(leftCol,layout.left,'left');
      rebuildCol(rightCol,layout.right,'right');
    }}

    function showToastMsg(html){{
      var toast=document.getElementById('undoToast');
      if(!toast)return;
      toast.innerHTML=html;
      toast.classList.add('is-open');
      clearTimeout(toastTimer);
      toastTimer=setTimeout(function(){{ toast.classList.remove('is-open'); }},4200);
    }}

    function syncWorkspaceToolbar(){{
      var countEl=document.getElementById('wsHiddenCount');
      if(countEl){{
        var n=hidden.size;
        countEl.textContent=n>0?(n+' hidden'):'All visible';
        countEl.style.display=n>0?'':'none';
      }}
      var pList=document.getElementById('wsPresetList');
      if(pList){{
        var ph='';
        PRESET_ORDER.forEach(function(k){{
          var p=PRESETS[k];
          if(!p)return;
          var visCnt=ALL_WIDGET_IDS.length-p.hidden.length;
          var isAct=activePreset===k?' is-active':'';
          ph+='<button type="button" class="ws-preset-item'+isAct+'" data-apply-preset="'+k+'">'
            +'<span class="ws-preset-top"><strong>'+p.name+'</strong><span class="badge">'+visCnt+' boxes</span></span>'
            +'<span class="ws-preset-desc">'+p.desc+'</span>'
            +'</button>';
        }});
        pList.innerHTML=ph;
        pList.querySelectorAll('[data-apply-preset]').forEach(function(b){{
          b.addEventListener('click',function(){{
            var pk=b.dataset.applyPreset;
            window.IDXWidgets.applyPreset(pk);
            var pm=document.getElementById('wsPresetMenu');
            if(pm)pm.classList.remove('is-open');
          }});
        }});
      }}
      var menu=document.getElementById('wsAddMenu');
      if(menu){{
        var list=menu.querySelector('#wsAddList');
        if(list){{
          var grid=document.getElementById('wsGrid');
          if(!grid)return;
          var html='';
          ALL_WIDGET_IDS.forEach(function(id){{
            var el=grid.querySelector('[data-widget="'+id+'"]');
            if(!el)return;
            var lbl=el.dataset.widgetLabel||id;
            var on=!hidden.has(id);
            html+='<label class="ws-add-item"><span>'+String(lbl).replace(/</g,'&lt;')+'</span><input type="checkbox" data-ws-toggle="'+id+'"'+(on?' checked':'')+'></label>';
          }});
          list.innerHTML=html;
          list.querySelectorAll('[data-ws-toggle]').forEach(function(cb){{
            cb.addEventListener('change',function(){{
              if(cb.checked)window.IDXWidgets.show(cb.dataset.wsToggle);
              else window.IDXWidgets.hide(cb.dataset.wsToggle);
            }});
          }});
        }}
      }}
    }}

    function applyVisibility(){{
      document.querySelectorAll('[data-widget]').forEach(function(el){{
        el.classList.toggle('is-widget-hidden',hidden.has(el.dataset.widget));
      }});
      document.querySelectorAll('.bento-split').forEach(function(sp){{
        var kids=Array.prototype.slice.call(sp.children).filter(function(c){{ return c.hasAttribute('data-widget'); }});
        if(!kids.length)return;
        var vis=kids.filter(function(c){{ return !c.classList.contains('is-widget-hidden'); }}).length;
        sp.classList.toggle('is-widget-hidden',vis===0);
        sp.classList.toggle('is-single',vis===1);
        kids.forEach(function(k){{
          var sb=k.querySelector('.widget-swap-btn');
          if(sb)sb.style.display=(vis===2)?'':'none';
        }});
      }});
      document.querySelectorAll('.bento-grid').forEach(function(grid){{
        var cols=Array.prototype.slice.call(grid.children).filter(function(c){{ return c.classList.contains('col-stack'); }});
        if(cols.length!==2)return;
        var visibleCols=0;
        cols.forEach(function(col){{
          var panels=Array.prototype.slice.call(col.querySelectorAll('[data-widget]'));
          if(!panels.length){{ visibleCols++; return; }}
          var hasVis=panels.some(function(p){{ return !p.classList.contains('is-widget-hidden'); }});
          col.classList.toggle('is-widget-hidden',!hasVis&&!document.body.classList.contains('is-editing-layout'));
          if(hasVis||document.body.classList.contains('is-editing-layout'))visibleCols++;
        }});
        grid.classList.toggle('is-single-col',visibleCols<=1);
      }});
      syncWorkspaceToolbar();
    }}

    function showUndoToast(id,label){{
      showToastMsg('<span>Hid <strong>'+String(label||id).replace(/</g,'&lt;')+'</strong></span>'
        +'<button type="button" class="btn btn-sm btn-primary" id="toastUndoBtn">Undo</button>'
        +'<a class="btn btn-sm" href="/settings?lang={lang_s}#customize-workspace">Settings</a>');
      var ub=document.getElementById('toastUndoBtn');
      if(ub)ub.addEventListener('click',function(){{
        window.IDXWidgets.show(id);
        var toast=document.getElementById('undoToast');
        if(toast)toast.classList.remove('is-open');
      }});
    }}

    window.IDXWidgets={{
      getHidden:function(){{ return Array.from(hidden); }},
      isHidden:function(id){{ return hidden.has(id); }},
      getLayout:function(){{ return cloneLayout(layout); }},
      getPresets:function(){{ return PRESETS; }},
      getAllIds:function(){{ return ALL_WIDGET_IDS.slice(); }},
      swap:swapWidgets,
      applyPreset:function(key){{
        var p=PRESETS[key];
        if(!p)return;
        hidden=new Set(p.hidden||[]);
        layout=normalizeLayout(cloneLayout(p.layout||DEFAULT_LAYOUT));
        activePreset=key;
        applyDomOrder();
        applyVisibility();
        var pr=persist(true);
        showToastMsg('<span>Applied preset <strong>'+p.name+'</strong></span><button type="button" class="btn btn-sm" id="toastPresetReset">Reset</button>');
        var rb=document.getElementById('toastPresetReset');
        if(rb)rb.addEventListener('click',function(){{ window.IDXWidgets.resetAll(); }});
        window.dispatchEvent(new CustomEvent('idx-widgets-synced',{{detail:Array.from(hidden)}}));
        return pr;
      }},
      hide:function(id,label){{
        hidden.add(id);
        activePreset='';
        applyVisibility();
        persist(false);
        if(label)showUndoToast(id,label);
      }},
      show:function(id){{
        hidden.delete(id);
        activePreset='';
        applyVisibility();
        persist(false);
      }},
      setHidden:function(list){{
        hidden=new Set(Array.isArray(list)?list:[]);
        activePreset='';
        applyVisibility();
        return persist(false);
      }},
      resetAll:function(){{
        hidden=new Set();
        layout=cloneLayout(DEFAULT_LAYOUT);
        activePreset='full';
        applyDomOrder();
        applyVisibility();
        return persist(true);
      }},
      apply:function(){{ applyDomOrder(); applyVisibility(); }}
    }};

    document.addEventListener('click',function(e){{
      var btn=e.target&&e.target.closest?e.target.closest('.widget-hide-btn'):null;
      if(btn){{
        var panel=btn.closest('[data-widget]');
        if(panel)window.IDXWidgets.hide(panel.dataset.widget,panel.dataset.widgetLabel||panel.dataset.widget);
        return;
      }}
      var editBtn=e.target&&e.target.closest?e.target.closest('#wsEditToggleBtn'):null;
      if(editBtn){{
        var on=document.body.classList.toggle('is-editing-layout');
        editBtn.textContent=on?'Done':'Customize Layout';
        editBtn.classList.toggle('btn-primary',on);
        applyVisibility();
        return;
      }}
      var presetBtn=e.target&&e.target.closest?e.target.closest('#wsPresetBtn'):null;
      if(presetBtn){{
        var pm=document.getElementById('wsPresetMenu');
        var am=document.getElementById('wsAddMenu');
        if(am)am.classList.remove('is-open');
        if(pm){{ syncWorkspaceToolbar(); pm.classList.toggle('is-open'); }}
        return;
      }}
      var addBtn=e.target&&e.target.closest?e.target.closest('#wsAddBoxBtn'):null;
      if(addBtn){{
        var menu=document.getElementById('wsAddMenu');
        var pm2=document.getElementById('wsPresetMenu');
        if(pm2)pm2.classList.remove('is-open');
        if(menu){{
          syncWorkspaceToolbar();
          menu.classList.toggle('is-open');
        }}
        return;
      }}
      var resetBtn=e.target&&e.target.closest?e.target.closest('#wsResetLayoutBtn'):null;
      if(resetBtn){{
        window.IDXWidgets.resetAll();
        return;
      }}
      var addWrap=e.target&&e.target.closest?e.target.closest('.ws-add-wrap'):null;
      if(!addWrap){{
        var m1=document.getElementById('wsAddMenu');
        var m2=document.getElementById('wsPresetMenu');
        if(m1)m1.classList.remove('is-open');
        if(m2)m2.classList.remove('is-open');
      }}
    }});

    applyDomOrder();
    applyVisibility();
    fetch('/api/prefs/widgets').then(function(r){{ return r.json(); }}).then(function(d){{
      if(!d)return;
      if(Array.isArray(d.hidden)){{
        hidden=new Set(d.hidden);
        try{{ localStorage.setItem(KEY,JSON.stringify(d.hidden)); }}catch(e){{}}
      }}
      if(d.layout&&typeof d.layout==='object'){{
        layout=normalizeLayout(d.layout);
        try{{ localStorage.setItem(LAYOUT_KEY,JSON.stringify(layout)); }}catch(e){{}}
      }}
      applyDomOrder();
      applyVisibility();
      window.dispatchEvent(new CustomEvent('idx-widgets-synced',{{detail:Array.from(hidden)}}));
    }}).catch(function(){{}});
  }})();
  }}

  // ---------- Live Streaming SSE Filing Q&A (Pre-Analyzed Brief + FTS5) ----------
  function bindQa(){{
  (function(){{
    var panel=document.getElementById('ai-assistant');
    var form=document.getElementById('qaAjaxForm');
    var inp=document.getElementById('qaInput');
    var feed=document.getElementById('qa-feed');
    var sendBtn=document.getElementById('qaSendBtn');
    var stopBtn=document.getElementById('qaStopBtn');
    var briefPill=document.getElementById('qaBriefPill');
    if(!panel||!form||!inp||!feed)return;
    var ticker=panel.dataset.qaTicker||'';
    var market=panel.dataset.qaMarket||'IDX';
    var busy=false;
    var activeCtrl=null;

    function escH(s){{ return String(s||'').replace(/&/g,'&amp;').replace(/</g,'&lt;').replace(/>/g,'&gt;').replace(/"/g,'&quot;'); }}
    function inlineMd(line){{
      var s=escH(line);
      s=s.replace(/\*\*([^*]+)\*\*/g,'<strong>$1</strong>');
      s=s.replace(/__([^_]+)__/g,'<strong>$1</strong>');
      s=s.replace(/`([^`]+)`/g,'<code>$1</code>');
      s=s.replace(/\*([^\s*][^*]*)\*/g,'<em>$1</em>');
      s=s.replace(/\[((?:Annual|ESG|Financials?|Statements|MD&amp;A|Risk Factors|p\.\d+)[^\]]{{0,24}})\]/gi,'<span class="qa-cite">[$1]</span>');
      return s;
    }}
    function renderMdLive(raw, streaming){{
      var lines=String(raw||'').split(/\r?\n/);
      var html='', inList=false;
      for(var i=0;i<lines.length;i++){{
        var ln=lines[i].trim();
        if(!ln){{ if(inList){{ html+='</ul>'; inList=false; }} continue; }}
        var m=ln.match(/^[-*•]\s+(.*)$/);
        if(m){{
          if(!inList){{ html+='<ul>'; inList=true; }}
          html+='<li>'+inlineMd(m[1])+'</li>';
        }}else{{
          if(inList){{ html+='</ul>'; inList=false; }}
          html+='<p>'+inlineMd(ln)+'</p>';
        }}
      }}
      if(inList) html+='</ul>';
      if(streaming){{
        if(!html) html='<p><span class="qa-stream-cursor"></span></p>';
        else if(html.endsWith('</p>')) html=html.slice(0,-4)+'<span class="qa-stream-cursor"></span></p>';
        else if(html.endsWith('</li></ul>')) html=html.slice(0,-10)+'<span class="qa-stream-cursor"></span></li></ul>';
        else html+='<span class="qa-stream-cursor"></span>';
      }}
      return html;
    }}
    function setStreamingUi(on){{
      busy=on;
      if(stopBtn) stopBtn.classList.toggle('is-active', on);
      if(sendBtn) sendBtn.style.display=on?'none':'';
    }}
    if(stopBtn){{
      stopBtn.addEventListener('click',function(){{
        if(activeCtrl){{ try{{ activeCtrl.abort(); }}catch(e){{}} }}
      }});
    }}
    function scrollNearBottom(){{
      if(feed.scrollHeight - feed.scrollTop - feed.clientHeight < 140){{
        feed.scrollTop=feed.scrollHeight;
      }}
    }}
    function askAjax(q){{
      q=String(q||'').trim();
      if(!q||busy)return;
      setStreamingUi(true);
      var uDiv=document.createElement('div');
      uDiv.className='qa-msg qa-msg-user';
      uDiv.innerHTML=escH(q)+'<span class="qa-meta">You</span>';
      feed.appendChild(uDiv);
      var bDiv=document.createElement('div');
      bDiv.className='qa-msg qa-msg-bot is-streaming';
      var bodyEl=document.createElement('div');
      bodyEl.className='qa-body';
      bodyEl.innerHTML='<p>Searching pre-analyzed brief &amp; filings<span class="qa-stream-cursor"></span></p>';
      var metaEl=document.createElement('span');
      metaEl.className='qa-meta';
      metaEl.textContent='Streaming…';
      bDiv.appendChild(bodyEl);
      bDiv.appendChild(metaEl);
      feed.appendChild(bDiv);
      feed.scrollTop=feed.scrollHeight;
      inp.value='';

      var acc='';
      var finalMode='Grounded';
      var gotDone=false;
      var ctrl=(typeof AbortController!=='undefined')?new AbortController():null;
      activeCtrl=ctrl;

      fetch('/api/qa/stream',{{
        method:'POST',
        headers:{{'Content-Type':'application/json','Accept':'text/event-stream'}},
        body:JSON.stringify({{ticker:ticker,market:market,question:q}}),
        signal:ctrl?ctrl.signal:undefined
      }}).then(function(resp){{
        if(!resp.ok||!resp.body||!resp.body.getReader){{
          throw new Error('stream_unavailable');
        }}
        var reader=resp.body.getReader();
        var dec=new TextDecoder('utf-8');
        var buf='';
        var curEvent='message';
        function pump(){{
          return reader.read().then(function(res){{
            if(res.done){{
              if(!gotDone){{
                bDiv.classList.remove('is-streaming');
                bodyEl.innerHTML=renderMdLive(acc||'No response.', false);
                metaEl.textContent=finalMode;
              }}
              return;
            }}
            buf+=dec.decode(res.value,{{stream:true}});
            var parts=buf.split('\n');
            buf=parts.pop();
            for(var i=0;i<parts.length;i++){{
              var ln=parts[i].replace(/\r$/,'');
              if(ln===''){{ curEvent='message'; continue; }}
              if(ln.indexOf('event:')===0){{ curEvent=ln.slice(6).trim(); continue; }}
              if(ln.indexOf('data:')===0){{
                var rawD=ln.slice(5).trim();
                if(!rawD)continue;
                var obj=null;
                try{{ obj=JSON.parse(rawD); }}catch(e){{ continue; }}
                if(curEvent==='meta'){{
                  finalMode=obj.mode||finalMode;
                  metaEl.textContent=finalMode+' · streaming…';
                  if(briefPill&&obj.brief_label) briefPill.textContent=obj.brief_label;
                }}else if(curEvent==='delta'){{
                  acc+=(obj.text||'');
                  bodyEl.innerHTML=renderMdLive(acc, true);
                  scrollNearBottom();
                }}else if(curEvent==='done'){{
                  gotDone=true;
                  bDiv.classList.remove('is-streaming');
                  bodyEl.innerHTML=obj.answer_html||renderMdLive(acc, false);
                  metaEl.textContent=obj.mode||finalMode;
                  scrollNearBottom();
                }}else if(curEvent==='error'){{
                  gotDone=true;
                  bDiv.classList.remove('is-streaming');
                  bodyEl.innerHTML='<p>'+escH(obj.message||'Error generating response.')+'</p>';
                  metaEl.textContent='Error';
                }}
              }}
            }}
            return pump();
          }});
        }}
        return pump();
      }}).catch(function(err){{
        bDiv.classList.remove('is-streaming');
        if(err&&err.name==='AbortError'){{
          bodyEl.innerHTML=renderMdLive(acc||'_Stopped._', false);
          metaEl.textContent=finalMode+' · stopped';
          return;
        }}
        // Fallback to non-streaming /api/qa if streaming was blocked
        return fetch('/api/qa',{{
          method:'POST',
          headers:{{'Content-Type':'application/json'}},
          body:JSON.stringify({{ticker:ticker,market:market,question:q}})
        }}).then(function(r){{ return r.json(); }}).then(function(d){{
          if(d&&d.ok){{
            bodyEl.innerHTML=d.answer_html||'<p>No response.</p>';
            metaEl.textContent=d.mode||'Grounded';
          }}else{{
            bodyEl.innerHTML='<p>Could not answer right now. Try again.</p>';
            metaEl.textContent='Error';
          }}
          feed.scrollTop=feed.scrollHeight;
        }}).catch(function(){{
          bodyEl.innerHTML='<p>Connection interrupted. Please retry.</p>';
          metaEl.textContent='Offline';
        }});
      }}).finally(function(){{
        activeCtrl=null;
        setStreamingUi(false);
        inp.focus();
      }});
    }}
    form.addEventListener('submit',function(e){{
      e.preventDefault();
      askAjax(inp.value);
    }});
    panel.querySelectorAll('.qa-chip-ajax').forEach(function(chip){{
      chip.addEventListener('click',function(e){{
        if(e.ctrlKey||e.metaKey||e.shiftKey)return;
        e.preventDefault();
        askAjax(chip.dataset.qaQ||chip.textContent);
      }});
    }});
  }})();
  }}

  // ---------- Live Interactive Valuation / DCF Sandbox ----------
  function bindDcf(){{
  (function(){{
    var box=document.getElementById('dcfSandbox');
    if(!box||!box.dataset.dcf)return;
    var cfg;
    try{{ cfg=JSON.parse(box.dataset.dcf); }}catch(e){{ return; }}
    var s1=document.getElementById('dcfS1'), s2=document.getElementById('dcfS2'),
        s3=document.getElementById('dcfS3'), s4=document.getElementById('dcfS4');
    var v1=document.getElementById('dcfV1'), v2=document.getElementById('dcfV2'),
        v3=document.getElementById('dcfV3'), v4=document.getElementById('dcfV4');
    var fvEl=document.getElementById('dcfFv'), upEl=document.getElementById('dcfUp'),
        mosEl=document.getElementById('dcfMos'), verdEl=document.getElementById('dcfVerd'),
        subEl=document.getElementById('dcfSub'), xlBtn=document.getElementById('dcfExportBtn');
    if(!s1||!s2||!s3||!s4)return;
    var isIdr=(cfg.currency||'').toUpperCase()==='IDR';
    function fmtP(x){{
      if(!isFinite(x))return 'n/a';
      return x.toLocaleString('en-US',{{minimumFractionDigits:isIdr?0:2,maximumFractionDigits:isIdr?0:2}});
    }}
    function fmtBig(x){{
      if(!isFinite(x))return 'n/a';
      var a=Math.abs(x), sign=x<0?'-':'';
      if(a>=1e12)return sign+(a/1e12).toFixed(2)+'T';
      if(a>=1e9)return sign+(a/1e9).toFixed(2)+'B';
      if(a>=1e6)return sign+(a/1e6).toFixed(1)+'M';
      return sign+a.toFixed(0);
    }}
    function recalc(){{
      var p1=parseFloat(s1.value), p2=parseFloat(s2.value), p3=parseFloat(s3.value), p4=parseFloat(s4.value);
      if(v1)v1.textContent=p1.toFixed(1)+'%';
      if(v2)v2.textContent=p2.toFixed(1)+'%';
      if(v3)v3.textContent=p3.toFixed(1)+'%';
      if(v4)v4.textContent=(cfg.is_bank?(p4>=0?'+':'')+p4.toFixed(0)+'%':p4.toFixed(1)+'%');

      var fv=NaN, subTxt='';
      if(cfg.is_bank){{
        var roe=p1/100, coe=p2/100, g=Math.min(p3/100, coe-0.01);
        var bvps=cfg.bvps*(1+p4/100);
        var jpbv=Math.max(0.2,Math.min(6.0,(roe-g)/Math.max(0.01,coe-g)));
        fv=bvps*jpbv;
        subTxt='Justified P/B: <strong>'+jpbv.toFixed(2)+'x</strong> · Adj. BVPS: <strong>'+cfg.currency+' '+fmtP(bvps)+'</strong>';
      }} else {{
        var gr=p1/100, em=p2/100, wacc=p3/100, tg=Math.min(p4/100, wacc-0.01);
        var rev=cfg.rev, wcPrev=(cfg.wc_days/365)*rev, pvSum=0, lastFcff=0;
        for(var i=1;i<=5;i++){{
          rev*=(1+gr);
          var ebitda=rev*em;
          var da=rev*cfg.da_pct;
          var nopat=(ebitda-da)*(1-cfg.tax);
          var capex=rev*cfg.capex_pct;
          var wcNow=(cfg.wc_days/365)*rev;
          var fcff=nopat+da-capex-(wcNow-wcPrev);
          wcPrev=wcNow;
          pvSum+=fcff/Math.pow(1+wacc,i);
          lastFcff=fcff;
        }}
        var term=(wacc>tg)?(lastFcff*(1+tg)/(wacc-tg)):(lastFcff*10);
        var ev=pvSum+term/Math.pow(1+wacc,5);
        var eq=ev-cfg.net_debt;
        fv=cfg.shares>0?(eq/cfg.shares):NaN;
        subTxt='Implied EV: <strong>'+cfg.currency+' '+fmtBig(ev)+'</strong> · Equity Value: <strong>'+cfg.currency+' '+fmtBig(eq)+'</strong>';
      }}
      var cp=cfg.price;
      var mos=fv*(cfg.is_bank?0.80:0.75);
      if(fvEl)fvEl.textContent=isFinite(fv)?(cfg.currency+' '+fmtP(fv)):'n/a';
      if(mosEl)mosEl.textContent=isFinite(mos)?(cfg.currency+' '+fmtP(mos)):'n/a';
      if(subEl)subEl.innerHTML=subTxt;
      if(cp>0&&isFinite(fv)){{
        var up=(fv/cp-1)*100;
        if(upEl){{
          upEl.textContent=(up>=0?'+':'')+up.toFixed(1)+'%';
          upEl.className='dcf-kpi-v '+(up>=5?'up':(up<=-5?'down':'flat'));
        }}
        var vTxt='HOLD', vCls='badge';
        if(up>=20){{ vTxt='BUY · Undervalued'; vCls='badge green'; }}
        else if(up<=-15){{ vTxt='SELL · Overvalued'; vCls='badge red'; }}
        else {{ vTxt='HOLD · Fairly Valued'; vCls='badge amber'; }}
        if(verdEl){{ verdEl.textContent=vTxt; verdEl.className=vCls; }}
      }}
      if(xlBtn){{
        var qs='?market='+encodeURIComponent(cfg.market);
        if(!cfg.is_bank){{
          qs+='&growth='+(p1/100).toFixed(4)+'&wacc='+(p3/100).toFixed(4)+'&terminal='+(p4/100).toFixed(4);
        }} else {{
          qs+='&terminal='+(p3/100).toFixed(4);
        }}
        xlBtn.href='/model/'+encodeURIComponent(cfg.ticker)+qs;
      }}
    }}
    [s1,s2,s3,s4].forEach(function(sl){{ sl.addEventListener('input',recalc); }});
    box.querySelectorAll('[data-dcf-case]').forEach(function(btn){{
      btn.addEventListener('click',function(){{
        var c=btn.dataset.dcfCase;
        box.querySelectorAll('[data-dcf-case]').forEach(function(b){{ b.classList.toggle('active',b===btn); }});
        if(cfg.is_bank){{
          if(c==='bear'){{ s1.value=Math.max(5,cfg.s1-3).toFixed(1); s2.value=Math.min(18,cfg.s2+1.2).toFixed(1); s3.value=Math.max(1,cfg.s3-0.5).toFixed(1); s4.value='-5'; }}
          else if(c==='bull'){{ s1.value=Math.min(30,cfg.s1+2).toFixed(1); s2.value=Math.max(7,cfg.s2-0.8).toFixed(1); s3.value=Math.min(6,cfg.s3+0.5).toFixed(1); s4.value='5'; }}
          else {{ s1.value=cfg.s1.toFixed(1); s2.value=cfg.s2.toFixed(1); s3.value=cfg.s3.toFixed(1); s4.value='0'; }}
        }} else {{
          if(c==='bear'){{ s1.value=Math.max(-5,cfg.s1-4).toFixed(1); s2.value=Math.max(5,cfg.s2-1.5).toFixed(1); s3.value=Math.min(18,cfg.s3+1).toFixed(1); s4.value=Math.max(1,cfg.s4-0.5).toFixed(1); }}
          else if(c==='bull'){{ s1.value=Math.min(35,cfg.s1+3).toFixed(1); s2.value=Math.min(75,cfg.s2+1.5).toFixed(1); s3.value=Math.max(5,cfg.s3-1).toFixed(1); s4.value=Math.min(6,cfg.s4+0.5).toFixed(1); }}
          else {{ s1.value=cfg.s1.toFixed(1); s2.value=cfg.s2.toFixed(1); s3.value=cfg.s3.toFixed(1); s4.value=cfg.s4.toFixed(1); }}
        }}
        recalc();
      }});
    }});
    recalc();
  }})();
  }}

  // ---------- Personal Thesis Notes & Target Buy Price (SQLite-Persisted) ----------
  function bindThesisNotes(){{
  (function(){{
    var form=document.getElementById('thesisNotesForm');
    if(!form)return;
    var ticker=form.dataset.ticker||'', market=form.dataset.market||'IDX';
    var price=parseFloat(form.dataset.price||'0')||0;
    var tgtInp=document.getElementById('noteTargetInput');
    var txtInp=document.getElementById('noteThesisInput');
    var distEl=document.getElementById('noteTargetDist');
    var stEl=document.getElementById('noteSaveStatus');
    function updateDist(){{
      if(!distEl||!tgtInp)return;
      var t=parseFloat(tgtInp.value);
      if(!isFinite(t)||t<=0||price<=0){{ distEl.textContent='No target set'; distEl.className='badge'; return; }}
      var diff=(t/price-1)*100;
      if(price<=t){{ distEl.textContent='In buy zone ('+(diff>=0?'+':'')+diff.toFixed(1)+'%)'; distEl.className='badge green'; }}
      else {{ distEl.textContent=diff.toFixed(1)+'% to target'; distEl.className='badge amber'; }}
    }}
    if(tgtInp)tgtInp.addEventListener('input',updateDist);
    updateDist();
    form.addEventListener('submit',function(e){{
      e.preventDefault();
      var tVal=parseFloat(tgtInp&&tgtInp.value);
      var payload={{ market:market, target_buy:(isFinite(tVal)&&tVal>0)?tVal:null, thesis:txtInp?txtInp.value:'' }};
      if(stEl)stEl.textContent='Saving…';
      fetch('/api/notes/'+encodeURIComponent(ticker),{{
        method:'POST',
        headers:{{'Content-Type':'application/json'}},
        body:JSON.stringify(payload)
      }}).then(function(r){{ return r.json(); }}).then(function(d){{
        if(d&&d.ok&&stEl){{ stEl.textContent='Saved locally · '+(d.updated_at||'just now'); }}
        updateDist();
      }}).catch(function(){{ if(stEl)stEl.textContent='Save failed'; }});
    }});
  }})();
  }}

  // Re-run content binders after a partial navigation swaps #main-content.
  function bindContent(){{
    try {{ bindChartHover(); }} catch(e) {{}}
    try {{ bindFileSlots(); }} catch(e) {{}}
    try {{ bindWatchlist(); }} catch(e) {{}}
    try {{ bindWorkspace(); }} catch(e) {{}}
    try {{ bindQa(); }} catch(e) {{}}
    try {{ bindDcf(); }} catch(e) {{}}
    try {{ bindThesisNotes(); }} catch(e) {{}}
  }}
  bindContent();
  document.addEventListener('idx:navigated',bindContent);
}})();
</script>
</body></html>"##,
        status_title = esc(&status_title),
        status_sub = esc(&status_sub),
        status_mono = esc(&status_mono),
    )
}

fn short_date(d: &str) -> String {
    let parts: Vec<&str> = d.split('-').collect();
    if parts.len() == 3 {
        let mon = match parts[1] {
            "01" => "Jan",
            "02" => "Feb",
            "03" => "Mar",
            "04" => "Apr",
            "05" => "May",
            "06" => "Jun",
            "07" => "Jul",
            "08" => "Aug",
            "09" => "Sep",
            "10" => "Oct",
            "11" => "Nov",
            "12" => "Dec",
            _ => parts[1],
        };
        let day = parts[2].trim_start_matches('0');
        let day = if day.is_empty() { "0" } else { day };
        return format!("{day} {mon}");
    }
    d.to_string()
}

fn month_abbr(d: &str) -> &'static str {
    let parts: Vec<&str> = d.split('-').collect();
    if parts.len() >= 2 {
        return match parts[1] {
            "01" => "Jan",
            "02" => "Feb",
            "03" => "Mar",
            "04" => "Apr",
            "05" => "May",
            "06" => "Jun",
            "07" => "Jul",
            "08" => "Aug",
            "09" => "Sep",
            "10" => "Oct",
            "11" => "Nov",
            "12" => "Dec",
            _ => "",
        };
    }
    ""
}

fn fmt_axis_num(v: f64) -> String {
    if !v.is_finite() {
        return "n/a".to_string();
    }
    if v.abs() >= 1000.0 {
        fmt_commas(v, 0)
    } else if v.abs() >= 10.0 {
        fmt_commas(v, 2)
    } else {
        format!("{v:.4}")
    }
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
    let right_pad = if h >= 80.0 && show_axis { 58.0 } else { 4.0 };
    let plot_w = (w - right_pad).max(20.0);
    let top_pad = if h >= 80.0 { 16.0 } else { 3.0 };
    let bot_pad = if h >= 80.0 { 16.0 } else { 3.0 };
    let plot_h = (h - top_pad - bot_pad).max(10.0);
    let pts: Vec<String> = tail
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let x = i as f64 / (tail.len() - 1) as f64 * plot_w;
            let y = top_pad + (max - v) / range * plot_h;
            format!("{x:.1},{y:.1}")
        })
        .collect();
    let last_val = tail.last().copied().unwrap_or(min);
    let last_y = top_pad + (max - last_val) / range * plot_h;
    let area_points = format!(
        "{} {:.1},{:.1} 0,{:.1}",
        pts.join(" "),
        plot_w,
        top_pad + plot_h,
        top_pad + plot_h
    );
    let mut grid = String::new();
    if h >= 80.0 && show_axis {
        for i in 0..=3 {
            let frac = i as f64 / 3.0;
            let gy = top_pad + plot_h * frac;
            let val = max - range * frac;
            grid.push_str(&format!(
                r##"<line x1="0" y1="{gy:.1}" x2="{plot_w:.1}" y2="{gy:.1}" stroke="var(--chart-grid)" stroke-width="1"/><text x="{:.1}" y="{:.1}" text-anchor="end" fill="var(--ink-muted)" font-size="9.5" style="font-family:var(--font-mono)">{}</text>"##,
                w - 2.0,
                gy + 3.0,
                fmt_axis_num(val)
            ));
        }
        grid.push_str(&format!(
            r##"<line x1="0" y1="{last_y:.1}" x2="{plot_w:.1}" y2="{last_y:.1}" stroke="var(--chart-mid)" stroke-width="0.9" stroke-dasharray="2 3" opacity="0.7"/>"##
        ));
    }
    let tag = match &price_label {
        Some(label) if h >= 60.0 => {
            let tw = (label.len() as f64 * 6.4 + 10.0)
                .max(46.0)
                .min(right_pad - 2.0);
            let tx = w - tw;
            let ty = (last_y - 9.0).clamp(1.0, (h - 19.0).max(1.0));
            format!(
                r##"<rect x="{tx:.1}" y="{ty:.1}" width="{tw:.1}" height="18" rx="2" fill="var(--chart-bright)"/><text x="{:.1}" y="{:.1}" text-anchor="middle" fill="var(--on-ice)" font-size="9.5" font-weight="600" style="font-family:var(--font-mono)">{}</text>"##,
                tx + tw / 2.0,
                ty + 12.5,
                esc(label)
            )
        }
        _ => String::new(),
    };
    let grad_id = format!("sg-{}-{}", w as i64, h as i64);
    format!(
        r##"<svg class="spark" width="{w}" height="{h}" viewBox="0 0 {w} {h}" role="img" aria-label="Price trend"><defs><linearGradient id="{grad_id}" x1="0" y1="0" x2="0" y2="1"><stop offset="0%" stop-color="var(--chart-bright)" stop-opacity="0.18"/><stop offset="100%" stop-color="var(--chart-bright)" stop-opacity="0.01"/></linearGradient></defs>{grid}<polygon points="{area_points}" fill="url(#{grad_id})"/><polyline points="{}" fill="none" stroke="var(--chart-bright)" stroke-width="1.5" stroke-linejoin="round" stroke-linecap="round"/><circle cx="{plot_w:.1}" cy="{last_y:.1}" r="2.4" fill="var(--chart-bright)"/>{tag}</svg>"##,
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
        "1d" => 10,
        "7d" => 18,
        "1m" => 42,
        "1y" => 120,
        _ => 250,
    }
}

fn xhair_overlay_html() -> &'static str {
    r##"<div class="xhair-overlay" aria-hidden="true"><div class="xhair-v"></div><div class="xhair-h"></div><div class="xhair-dot"></div><div class="xhair-ypill"></div><div class="xhair-xpill"></div><div class="xhair-tip"></div></div>"##
}

/// Interactive Numora monochrome chart stage (Candles, Line, or Relative % Overlay) with hover crosshair payload.
fn candle_chart(qv: &PriceQuote, tf: &str, cmode: &str, log_scale: bool, sma_on: bool) -> String {
    candle_chart_ext(qv, tf, cmode, log_scale, sma_on, None, &[])
}

fn candle_chart_ext(
    qv: &PriceQuote,
    tf: &str,
    cmode: &str,
    log_scale: bool,
    sma_on: bool,
    bench: Option<(&str, &str, &PriceQuote)>,
    ref_lines: &[(&str, f64)],
) -> String {
    let take = tf_take(tf);
    let (w, h) = (860.0f64, 292.0f64);
    let left_pad = 6.0;
    let right_pad = 68.0;
    let top_pad = 16.0;
    let bot_pad = 24.0;
    let vol_h = 26.0;
    let plot_w = w - left_pad - right_pad;

    // Relative-performance normalized % return overlay (Stock vs IHSG / S&P 500)
    if let Some((sym_lbl, bench_lbl, bq)) = bench {
        let mut b_map: HashMap<&str, f64> = HashMap::new();
        for (d, c) in bq.dates.iter().zip(bq.closes.iter()) {
            if c.is_finite() && *c > 0.0 {
                b_map.insert(d.as_str(), *c);
            }
        }
        let total = qv.closes.len().min(qv.dates.len());
        let start = total.saturating_sub(take);
        let mut aligned: Vec<(String, f64, f64)> = Vec::new();
        for i in start..total {
            let d = &qv.dates[i];
            let sc = qv.closes[i];
            if sc.is_finite() && sc > 0.0 {
                if let Some(&bc) = b_map.get(d.as_str()) {
                    aligned.push((d.clone(), sc, bc));
                }
            }
        }
        if aligned.len() >= 2 {
            let s0 = aligned[0].1;
            let b0 = aligned[0].2;
            let series: Vec<(String, f64, f64)> = aligned
                .into_iter()
                .map(|(d, sc, bc)| (d, (sc / s0 - 1.0) * 100.0, (bc / b0 - 1.0) * 100.0))
                .collect();
            let lo = series
                .iter()
                .flat_map(|(_, a, b)| [*a, *b, 0.0])
                .fold(f64::INFINITY, f64::min);
            let hi = series
                .iter()
                .flat_map(|(_, a, b)| [*a, *b, 0.0])
                .fold(f64::NEG_INFINITY, f64::max);
            let span = (hi - lo).max(2.0);
            let hi_p = hi + span * 0.12;
            let lo_p = lo - span * 0.10;
            let range = (hi_p - lo_p).max(1e-6);
            let plot_h = h - top_pad - bot_pad;
            let y_of = |v: f64| top_pad + (hi_p - v) / range * plot_h;
            let denom = (series.len() - 1).max(1) as f64;

            let mut svg = String::from(
                r##"<defs><linearGradient id="grad-cmp-hero" x1="0" y1="0" x2="0" y2="1"><stop offset="0%" stop-color="var(--chart-bright)" stop-opacity="0.16"/><stop offset="100%" stop-color="var(--chart-bright)" stop-opacity="0.01"/></linearGradient></defs>"##,
            );
            for lv in 0..=4 {
                let frac = lv as f64 / 4.0;
                let gy = top_pad + plot_h * frac;
                let val = hi_p - range * frac;
                let lbl = format!("{:+.1}%", val);
                svg.push_str(&format!(
                    r##"<line x1="{left_pad:.1}" y1="{gy:.1}" x2="{:.1}" y2="{gy:.1}" stroke="var(--chart-grid)" stroke-width="1"/><text x="{:.1}" y="{:.1}" text-anchor="end" fill="var(--ink-muted)" font-size="10" style="font-family:var(--font-mono)">{lbl}</text>"##,
                    left_pad + plot_w,
                    w - 2.0,
                    gy + 3.5,
                ));
            }
            let y0 = y_of(0.0);
            svg.push_str(&format!(
                r##"<line x1="{left_pad:.1}" y1="{y0:.1}" x2="{:.1}" y2="{y0:.1}" stroke="var(--border-strong)" stroke-width="1" stroke-dasharray="3 3"/>"##,
                left_pad + plot_w
            ));
            let mut s_poly = String::new();
            let mut b_poly = String::new();
            let mut xhair_pts: Vec<serde_json::Value> = Vec::with_capacity(series.len());
            for (k, (dt, sv, bv)) in series.iter().enumerate() {
                let cx = left_pad + (k as f64 / denom) * plot_w;
                let sy = y_of(*sv);
                let by = y_of(*bv);
                s_poly.push_str(&format!("{cx:.1},{sy:.1} "));
                b_poly.push_str(&format!("{cx:.1},{by:.1} "));
                xhair_pts.push(serde_json::json!({
                    "d": dt,
                    "ds": short_date(dt),
                    "c": (sv * 100.0).round() / 100.0,
                    "b": (bv * 100.0).round() / 100.0,
                    "x": (cx * 10.0).round() / 10.0,
                    "y": (sy * 10.0).round() / 10.0,
                }));
            }
            let tick_count = 6usize.min(series.len());
            if tick_count >= 2 {
                for t in 0..tick_count {
                    let k = t * (series.len() - 1) / (tick_count - 1);
                    let cx = left_pad + (k as f64 / denom) * plot_w;
                    let lbl = short_date(&series[k].0);
                    if !lbl.is_empty() {
                        svg.push_str(&format!(
                            r##"<text x="{cx:.1}" y="{:.1}" text-anchor="middle" fill="var(--ink-muted)" font-size="10" style="font-family:var(--font-mono)">{}</text>"##,
                            h - 5.0,
                            esc(&lbl)
                        ));
                    }
                }
            }
            let area_pts = format!(
                "{s_poly} {:.1},{y0:.1} {left_pad:.1},{y0:.1}",
                left_pad + plot_w
            );
            svg.push_str(&format!(
                r##"<polygon points="{area_pts}" fill="url(#grad-cmp-hero)"/><polyline points="{b_poly}" fill="none" stroke="var(--chart-mid)" stroke-width="1.45" stroke-dasharray="5 3" stroke-linejoin="round"/><polyline points="{s_poly}" fill="none" stroke="var(--chart-bright)" stroke-width="1.9" stroke-linejoin="round"/>"##
            ));
            let (_, last_s, last_b) = series.last().unwrap();
            let alpha = last_s - last_b;
            let sy_end = y_of(*last_s);
            let s_tag = format!("{:+.1}%", last_s);
            let tw = (s_tag.len() as f64 * 6.5 + 12.0).clamp(48.0, right_pad - 2.0);
            let tx = w - tw;
            let ty = (sy_end - 9.5).clamp(2.0, plot_h + top_pad - 12.0);
            svg.push_str(&format!(
                r##"<rect x="{tx:.1}" y="{ty:.1}" width="{tw:.1}" height="19" rx="2" fill="var(--chart-bright)"/><text x="{:.1}" y="{:.1}" text-anchor="middle" fill="var(--on-ice)" font-size="10" font-weight="600" style="font-family:var(--font-mono)">{s_tag}</text>"##,
                tx + tw / 2.0,
                ty + 13.0
            ));
            let legend = format!(
                r##"<div class="cmp-legend"><span><i class="cmp-sw cmp-sw-s"></i><strong>{}</strong> {:+.1}%</span><span><i class="cmp-sw cmp-sw-b"></i>{} {:+.1}%</span><span>Alpha <strong class="{}">{:+.1}%</strong></span></div>"##,
                esc(sym_lbl),
                last_s,
                esc(bench_lbl),
                last_b,
                if alpha >= 0.0 { "up" } else { "down" },
                alpha,
            );
            let payload = serde_json::json!({
                "w": w,
                "h": h,
                "cmp": true,
                "sym": sym_lbl,
                "bench": bench_lbl,
                "pts": xhair_pts
            })
            .to_string();
            return format!(
                r##"<div class="chart-stage" data-chart="{}">{legend}<svg class="chart-svg" viewBox="0 0 {w} {h}" role="img" aria-label="Relative performance comparison chart">{svg}</svg>{}</div>"##,
                esc(&payload),
                xhair_overlay_html()
            );
        }
    }

    if cmode == "line" || qv.ohlc.is_empty() {
        let total = qv.closes.len();
        if total < 2 {
            return r##"<div class="chart-stage"><p class="muted small">Not enough price points.</p></div>"##
                .to_string();
        }
        let start = total.saturating_sub(take);
        let mut idxs: Vec<usize> = (start..total).collect();
        if idxs.len() > 110 {
            let stride = (idxs.len() as f64 / 110.0).ceil() as usize;
            idxs = idxs.into_iter().step_by(stride.max(1)).collect();
            let last = total - 1;
            if !idxs.contains(&last) {
                idxs.push(last);
            }
        }
        let xf = |v: f64| if log_scale { v.max(1e-9).log10() } else { v };
        let lo = idxs
            .iter()
            .map(|&i| xf(qv.closes[i]))
            .fold(f64::INFINITY, f64::min);
        let hi = idxs
            .iter()
            .map(|&i| xf(qv.closes[i]))
            .fold(f64::NEG_INFINITY, f64::max);
        let pad_span = ((hi - lo).max(1e-9)) * 0.08;
        let hi_p = hi + pad_span;
        let lo_p = lo - pad_span * 0.5;
        let range = (hi_p - lo_p).max(1e-9);
        let plot_h = h - top_pad - bot_pad;
        let y_of = |v: f64| top_pad + (hi_p - xf(v)) / range * plot_h;
        let denom = (idxs.len().saturating_sub(1)).max(1) as f64;

        let mut svg = String::from(
            r##"<defs><linearGradient id="grad-line-hero" x1="0" y1="0" x2="0" y2="1"><stop offset="0%" stop-color="var(--chart-bright)" stop-opacity="0.22"/><stop offset="100%" stop-color="var(--chart-bright)" stop-opacity="0.01"/></linearGradient></defs>"##,
        );
        for lv in 0..=4 {
            let frac = lv as f64 / 4.0;
            let gy = top_pad + plot_h * frac;
            let val = if log_scale {
                10.0f64.powf(hi_p - range * frac)
            } else {
                hi_p - range * frac
            };
            svg.push_str(&format!(
                r##"<line x1="{left_pad:.1}" y1="{gy:.1}" x2="{:.1}" y2="{gy:.1}" stroke="var(--chart-grid)" stroke-width="1"/><text x="{:.1}" y="{:.1}" text-anchor="end" fill="var(--ink-muted)" font-size="10" style="font-family:var(--font-mono)">{}</text>"##,
                left_pad + plot_w,
                w - 2.0,
                gy + 3.5,
                fmt_axis_num(val)
            ));
        }
        let mut poly = String::new();
        let mut xhair_pts: Vec<serde_json::Value> = Vec::with_capacity(idxs.len());
        for (k, &i) in idxs.iter().enumerate() {
            let cx = left_pad + (k as f64 / denom) * plot_w;
            let cl = qv.closes[i];
            let cy = y_of(cl);
            poly.push_str(&format!("{cx:.1},{cy:.1} "));
            let dt = qv.dates.get(i).cloned().unwrap_or_default();
            let ohlc_opt = qv.ohlc.get(i).copied();
            let vol = qv.volumes.get(i).copied().unwrap_or(0.0);
            xhair_pts.push(serde_json::json!({
                "d": dt,
                "ds": short_date(&dt),
                "o": ohlc_opt.map(|c| c[0]).unwrap_or(cl),
                "h": ohlc_opt.map(|c| c[1]).unwrap_or(cl),
                "l": ohlc_opt.map(|c| c[2]).unwrap_or(cl),
                "c": cl,
                "v": vol,
                "x": (cx * 10.0).round() / 10.0,
                "y": (cy * 10.0).round() / 10.0,
            }));
        }
        let tick_count = 6usize.min(idxs.len());
        if tick_count >= 2 {
            for t in 0..tick_count {
                let k = t * (idxs.len() - 1) / (tick_count - 1);
                let cx = left_pad + (k as f64 / denom) * plot_w;
                let lbl = qv
                    .dates
                    .get(idxs[k])
                    .map(|d| short_date(d))
                    .unwrap_or_default();
                if !lbl.is_empty() {
                    svg.push_str(&format!(
                        r##"<text x="{cx:.1}" y="{:.1}" text-anchor="middle" fill="var(--ink-muted)" font-size="10" style="font-family:var(--font-mono)">{}</text>"##,
                        h - 5.0,
                        esc(&lbl)
                    ));
                }
            }
        }
        let area_pts = format!(
            "{poly} {:.1},{:.1} {left_pad:.1},{:.1}",
            left_pad + plot_w,
            top_pad + plot_h,
            top_pad + plot_h
        );
        svg.push_str(&format!(
            r##"<polygon points="{area_pts}" fill="url(#grad-line-hero)"/><polyline points="{poly}" fill="none" stroke="var(--chart-bright)" stroke-width="1.65" stroke-linejoin="round" stroke-linecap="round"/>"##
        ));
        if let Some(&last_i) = idxs.last() {
            let last_c = qv.closes[last_i];
            let ly = y_of(last_c);
            let label = fmt_axis_num(qv.price.unwrap_or(last_c));
            let tw = (label.len() as f64 * 6.5 + 12.0).clamp(48.0, right_pad - 2.0);
            let tx = w - tw;
            let ty = (ly - 9.5).clamp(2.0, plot_h + top_pad - 12.0);
            svg.push_str(&format!(
                r##"<line x1="{left_pad:.1}" y1="{ly:.1}" x2="{:.1}" y2="{ly:.1}" stroke="var(--chart-mid)" stroke-width="0.9" stroke-dasharray="2 3" opacity="0.75"/><rect x="{tx:.1}" y="{ty:.1}" width="{tw:.1}" height="19" rx="2" fill="var(--chart-bright)"/><text x="{:.1}" y="{:.1}" text-anchor="middle" fill="var(--on-ice)" font-size="10" font-weight="600" style="font-family:var(--font-mono)">{label}</text>"##,
                left_pad + plot_w,
                tx + tw / 2.0,
                ty + 13.0
            ));
        }
        let payload = serde_json::json!({"w": w, "h": h, "pts": xhair_pts}).to_string();
        return format!(
            r##"<div class="chart-stage" data-chart="{}"><svg class="chart-svg" viewBox="0 0 {w} {h}" role="img" aria-label="Price line chart">{svg}</svg>{}</div>"##,
            esc(&payload),
            xhair_overlay_html()
        );
    }

    let total = qv.ohlc.len();
    let start = total.saturating_sub(take);
    let mut idxs: Vec<usize> = (start..total).collect();
    if idxs.len() > 84 {
        let stride = (idxs.len() as f64 / 84.0).ceil() as usize;
        idxs = idxs.into_iter().step_by(stride.max(1)).collect();
        let last = total - 1;
        if !idxs.contains(&last) {
            idxs.push(last);
        }
    }
    let xf = |v: f64| if log_scale { v.max(1e-9).log10() } else { v };
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    let mut raw_lo = f64::INFINITY;
    let mut raw_hi = f64::NEG_INFINITY;
    let mut peak_k: usize = 0;
    for (k, &i) in idxs.iter().enumerate() {
        let c = &qv.ohlc[i];
        lo = lo.min(xf(c[2]));
        hi = hi.max(xf(c[1]));
        if c[2] < raw_lo {
            raw_lo = c[2];
        }
        if c[1] > raw_hi {
            raw_hi = c[1];
            peak_k = k;
        }
    }
    if !lo.is_finite() || !hi.is_finite() || (hi - lo).abs() < 1e-12 {
        return format!(
            r##"<div class="chart-stage">{}</div>"##,
            sparkline_labeled(&qv.closes, 860.0, 290.0, qv.price.map(fmt_axis_num), true)
        );
    }
    let pad_span = (hi - lo) * 0.08;
    let hi_p = hi + pad_span;
    let lo_p = lo - pad_span * 0.5;
    let range = (hi_p - lo_p).max(1e-9);

    let plot_h = h - top_pad - bot_pad - vol_h - 6.0;
    let y = |v: f64| top_pad + (hi_p - xf(v)) / range * plot_h;
    let n = idxs.len().max(1) as f64;
    let step = plot_w / n;
    let body_w = (step * 0.54).clamp(2.2, 11.0);
    let max_vol = idxs
        .iter()
        .map(|&i| qv.volumes.get(i).copied().unwrap_or(0.0))
        .fold(0.0f64, f64::max)
        .max(1.0);

    let mut svg = String::new();
    let levels = 4usize;
    for lv in 0..=levels {
        let frac = lv as f64 / levels as f64;
        let gy = top_pad + plot_h * frac;
        let val = if log_scale {
            10.0f64.powf(hi_p - range * frac)
        } else {
            hi_p - range * frac
        };
        svg.push_str(&format!(
            r##"<line x1="{left_pad:.1}" y1="{gy:.1}" x2="{:.1}" y2="{gy:.1}" stroke="var(--chart-grid)" stroke-width="1"/><text x="{:.1}" y="{:.1}" text-anchor="end" fill="var(--ink-muted)" font-size="10" style="font-family:var(--font-mono)">{}</text>"##,
            left_pad + plot_w,
            w - 2.0,
            gy + 3.5,
            fmt_axis_num(val)
        ));
    }

    let tick_count = 6usize.min(idxs.len());
    if tick_count >= 2 {
        for t in 0..tick_count {
            let k = t * (idxs.len() - 1) / (tick_count - 1);
            let idx = idxs[k];
            let cx = left_pad + k as f64 * step + step / 2.0;
            let lbl = qv.dates.get(idx).map(|d| short_date(d)).unwrap_or_default();
            if !lbl.is_empty() {
                svg.push_str(&format!(
                    r##"<text x="{cx:.1}" y="{:.1}" text-anchor="middle" fill="var(--ink-muted)" font-size="10" style="font-family:var(--font-mono)">{}</text>"##,
                    h - 5.0,
                    esc(&lbl)
                ));
            }
        }
    }

    let vol_base = h - bot_pad;
    for (k, &i) in idxs.iter().enumerate() {
        let vol = qv.volumes.get(i).copied().unwrap_or(0.0);
        let vh = (vol / max_vol * vol_h).max(0.8);
        let cx = left_pad + k as f64 * step + step / 2.0;
        let c = qv.ohlc[i];
        let (vfill, vop) = if c[3] >= c[0] {
            ("var(--chart-mid)", "0.24")
        } else {
            ("var(--chart-low)", "0.20")
        };
        svg.push_str(&format!(
            r##"<rect x="{:.1}" y="{:.1}" width="{:.1}" height="{:.1}" fill="{vfill}" fill-opacity="{vop}"/>"##,
            cx - body_w / 2.0,
            vol_base - vh,
            body_w,
            vh
        ));
    }

    if sma_on && qv.closes.len() >= 20 {
        let mut pts = String::new();
        for (k, &i) in idxs.iter().enumerate() {
            if i >= 19 {
                let sma: f64 = qv.closes[i - 19..=i].iter().sum::<f64>() / 20.0;
                let cx = left_pad + k as f64 * step + step / 2.0;
                pts.push_str(&format!("{cx:.1},{:.1} ", y(sma)));
            }
        }
        if !pts.is_empty() {
            svg.push_str(&format!(
                r##"<polyline points="{pts}" fill="none" stroke="var(--ink-secondary)" stroke-width="1.25" stroke-dasharray="4 3"/>"##
            ));
        }
    }

    let last_c_opt = idxs.last().map(|&i| qv.ohlc[i][3]);
    if let Some(last_c) = last_c_opt {
        let ly = y(last_c);
        svg.push_str(&format!(
            r##"<line x1="{left_pad:.1}" y1="{ly:.1}" x2="{:.1}" y2="{ly:.1}" stroke="var(--chart-mid)" stroke-width="0.95" stroke-dasharray="2 3" opacity="0.8"/>"##,
            left_pad + plot_w
        ));
    }

    let mut xhair_pts: Vec<serde_json::Value> = Vec::with_capacity(idxs.len());
    for (k, &i) in idxs.iter().enumerate() {
        let c = &qv.ohlc[i];
        let bull = c[3] >= c[0];
        let cx = left_pad + k as f64 * step + step / 2.0;
        let date = qv.dates.get(i).cloned().unwrap_or_default();
        let vol = qv.volumes.get(i).copied().unwrap_or(0.0);
        let yh = y(c[1]);
        let yl = y(c[2]);
        let yt = y(c[0].max(c[3]));
        let bh = (y(c[0].min(c[3])) - yt).abs().max(1.4);
        let x = cx - body_w / 2.0;
        let yc = y(c[3]);
        xhair_pts.push(serde_json::json!({
            "d": date,
            "ds": short_date(&date),
            "o": c[0],
            "h": c[1],
            "l": c[2],
            "c": c[3],
            "v": vol,
            "x": (cx * 10.0).round() / 10.0,
            "y": (yc * 10.0).round() / 10.0,
        }));
        if bull {
            svg.push_str(&format!(
                r##"<g><line x1="{cx:.1}" y1="{yh:.1}" x2="{cx:.1}" y2="{yl:.1}" stroke="var(--chart-bright)" stroke-width="1"/><rect x="{x:.1}" y="{yt:.1}" width="{body_w:.1}" height="{bh:.1}" rx="0.6" fill="var(--chart-bright)"/></g>"##,
            ));
        } else {
            svg.push_str(&format!(
                r##"<g><line x1="{cx:.1}" y1="{yh:.1}" x2="{cx:.1}" y2="{yl:.1}" stroke="var(--chart-mid)" stroke-width="1"/><rect x="{x:.1}" y="{yt:.1}" width="{body_w:.1}" height="{bh:.1}" rx="0.6" fill="var(--chart-hollow)" stroke="var(--chart-mid)" stroke-width="1"/></g>"##,
            ));
        }
    }

    if raw_hi.is_finite() {
        let px = left_pad + peak_k as f64 * step + step / 2.0;
        let py = y(raw_hi);
        let plbl = fmt_axis_num(raw_hi);
        let go_left = px > left_pad + 95.0;
        let lx = if go_left { px - 22.0 } else { px + 22.0 };
        let tx = if go_left { lx - 4.0 } else { lx + 4.0 };
        let anchor = if go_left { "end" } else { "start" };
        svg.push_str(&format!(
            r##"<line x1="{px:.1}" y1="{py:.1}" x2="{lx:.1}" y2="{py:.1}" stroke="var(--chart-mid)" stroke-width="0.9"/><text x="{tx:.1}" y="{:.1}" text-anchor="{anchor}" fill="var(--ink)" font-size="10" style="font-family:var(--font-mono)">{plbl}</text>"##,
            py + 3.2
        ));
    }

    if let (Some(last_c), Some(price)) = (last_c_opt, qv.price) {
        let ly = y(last_c);
        let label = fmt_axis_num(price);
        let tw = (label.len() as f64 * 6.5 + 12.0).clamp(48.0, right_pad - 2.0);
        let tx = w - tw;
        let ty = (ly - 9.5).clamp(2.0, plot_h + top_pad - 12.0);
        svg.push_str(&format!(
            r##"<rect x="{tx:.1}" y="{ty:.1}" width="{tw:.1}" height="19" rx="2" fill="var(--chart-bright)"/><text x="{:.1}" y="{:.1}" text-anchor="middle" fill="var(--on-ice)" font-size="10" font-weight="600" style="font-family:var(--font-mono)">{label}</text>"##,
            tx + tw / 2.0,
            ty + 13.0
        ));
    }

    // Subtle Fair Value / Personal Target reference lines when inside visible price range
    for &(rlbl, rval) in ref_lines {
        if rval.is_finite() && rval >= raw_lo * 0.94 && rval <= raw_hi * 1.06 {
            let ry = y(rval).clamp(top_pad + 6.0, top_pad + plot_h - 6.0);
            let stroke = if rlbl.starts_with("Target") {
                "var(--up)"
            } else {
                "var(--warn)"
            };
            let tag_txt = format!("{rlbl} {}", fmt_axis_num(rval));
            svg.push_str(&format!(
                r##"<line x1="{left_pad:.1}" y1="{ry:.1}" x2="{:.1}" y2="{ry:.1}" stroke="{stroke}" stroke-width="1" stroke-dasharray="4 3" opacity="0.82"/><text x="{:.1}" y="{:.1}" text-anchor="start" fill="{stroke}" font-size="9.5" font-weight="600" style="font-family:var(--font-mono)">{}</text>"##,
                left_pad + plot_w,
                left_pad + 4.0,
                ry - 3.5,
                esc(&tag_txt)
            ));
        }
    }

    let payload = serde_json::json!({"w": w, "h": h, "pts": xhair_pts}).to_string();
    format!(
        r##"<div class="chart-stage" data-chart="{}"><svg class="chart-svg" viewBox="0 0 {w} {h}" role="img" aria-label="Monochrome candlestick chart">{svg}</svg>{}</div>"##,
        esc(&payload),
        xhair_overlay_html()
    )
}

/// Numora Transactions Heatmap twin — real daily volume & volatility intensity matrix.
fn activity_heatmap_svg(qv: Option<&PriceQuote>) -> String {
    let cols = 16usize;
    let rows = 6usize;
    let total_cells = cols * rows;
    let cell = 17.0f64;
    let gap = 5.0f64;
    let pad_x = 4.0f64;
    let pad_y = 4.0f64;
    let w = pad_x * 2.0 + cols as f64 * cell + (cols - 1) as f64 * gap;
    let h = pad_y + rows as f64 * cell + (rows - 1) as f64 * gap + 22.0;

    let mut scores: Vec<(f64, String)> = Vec::new();
    if let Some(q) = qv {
        let n = q.ohlc.len().min(q.volumes.len());
        if n > 0 {
            let start = n.saturating_sub(total_cells);
            let vols = &q.volumes[start..n];
            let max_v = vols.iter().cloned().fold(0.0f64, f64::max).max(1.0);
            for i in start..n {
                let c = q.ohlc[i];
                let v = q.volumes[i];
                let chg = if c[0].abs() > 1e-9 {
                    (c[3] - c[0]) / c[0]
                } else {
                    0.0
                };
                let intensity =
                    ((v / max_v) * 0.72 + (chg.abs() * 14.0).min(1.0) * 0.28).clamp(0.0, 1.0);
                let dt = q.dates.get(i).cloned().unwrap_or_default();
                let tip = format!(
                    "{dt} · Close {:.2} ({:+.2}%) · Vol {}",
                    c[3],
                    chg * 100.0,
                    fmt_money(Some(v), "")
                );
                scores.push((intensity, tip));
            }
        }
    }

    // Quantile-rank normalization so single outlier volume spikes don't flatten the mosaic
    let mut ranked: Vec<f64> = scores.iter().map(|(s, _)| *s).collect();
    ranked.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let n_sc = ranked.len().max(1) as f64;
    let rank_pct = |val: f64| -> f64 {
        let pos = ranked.partition_point(|x| *x < val);
        pos as f64 / n_sc
    };

    let mut svg = String::new();
    let pad_missing = total_cells.saturating_sub(scores.len());
    for col in 0..cols {
        for row in 0..rows {
            let idx = col * rows + row;
            let x = pad_x + col as f64 * (cell + gap);
            let y = pad_y + row as f64 * (cell + gap);
            let (fill, tip) = if idx < pad_missing {
                ("var(--chart-dim)", String::new())
            } else {
                let (sc, ref t) = scores[idx - pad_missing];
                let pct = rank_pct(sc);
                let f = if pct >= 0.87 {
                    "var(--chart-bright)"
                } else if pct >= 0.70 {
                    "var(--chart-mid)"
                } else if pct >= 0.48 {
                    "var(--chart-low)"
                } else if pct >= 0.25 {
                    "var(--chart-step1)"
                } else {
                    "var(--chart-dim)"
                };
                (f, t.clone())
            };
            if tip.is_empty() {
                svg.push_str(&format!(
                    r##"<rect x="{x:.1}" y="{y:.1}" width="{cell:.1}" height="{cell:.1}" rx="2" fill="{fill}"/>"##
                ));
            } else {
                svg.push_str(&format!(
                    r##"<rect x="{x:.1}" y="{y:.1}" width="{cell:.1}" height="{cell:.1}" rx="2" fill="{fill}"><title>{}</title></rect>"##,
                    esc(&tip)
                ));
            }
        }
    }

    // Bottom month labels aligned under columns
    if let Some(q) = qv {
        let n = q.dates.len();
        if n > 0 {
            let start = n.saturating_sub(total_cells);
            let label_cols = [1usize, 4, 7, 10, 13, 15];
            let mut last_m = "";
            for &c_idx in &label_cols {
                let cell_idx = c_idx * rows;
                if cell_idx >= pad_missing {
                    let di = start + (cell_idx - pad_missing);
                    if let Some(ds) = q.dates.get(di) {
                        let m = month_abbr(ds);
                        if !m.is_empty() && m != last_m {
                            last_m = m;
                            let cx = pad_x + c_idx as f64 * (cell + gap) + cell / 2.0;
                            svg.push_str(&format!(
                                r##"<text x="{cx:.1}" y="{:.1}" text-anchor="middle" fill="var(--ink-muted)" font-size="10" style="font-family:var(--font-mono)">{m}</text>"##,
                                h - 4.0
                            ));
                        }
                    }
                }
            }
        }
    }

    format!(
        r##"<svg class="viz-svg" viewBox="0 0 {w:.1} {h:.1}" role="img" aria-label="Trading activity intensity heatmap">{svg}</svg>"##
    )
}

/// Numora Holders vertical barcode equalizer twin — real Balance Sheet Capital Mix
/// (Equity / Deposits or Debt / Other Liabilities) or real OHLC Session Mix fallback.
fn capital_barcode_widget(
    statements: &[FinancialStatement],
    qv: Option<&PriceQuote>,
    latest_r: &Ratios,
) -> (String, String, String, String) {
    let mut mode_label = "Balance Sheet";
    let (mut l1, mut p1, mut l2, mut p2, mut l3, mut p3) =
        ("Equity", 25.0f64, "Funding", 65.0f64, "Other", 10.0f64);
    let mut foot_left = String::from("No balance sheet loaded yet");

    if let Some(last) = statements.last() {
        if let Some(assets) = last.total_assets.filter(|a| *a > 0.0) {
            let eq = last.total_equity.unwrap_or(0.0).max(0.0);
            let liab = last
                .total_liabilities
                .unwrap_or((assets - eq).max(0.0))
                .max(0.0);
            if last.is_bank && last.deposits.unwrap_or(0.0) > 0.0 {
                let dep = last.deposits.unwrap_or(0.0).min(liab);
                let oth = (assets - eq - dep).max(0.0);
                l1 = "Equity";
                p1 = (eq / assets * 100.0).clamp(0.0, 100.0);
                l2 = "Deposits";
                p2 = (dep / assets * 100.0).clamp(0.0, 100.0);
                l3 = "Other";
                p3 = (oth / assets * 100.0).clamp(0.0, 100.0);
            } else {
                let debt = last.total_debt.unwrap_or(0.0).min(liab).max(0.0);
                let oth = (assets - eq - debt).max(0.0);
                l1 = "Debt";
                p1 = (debt / assets * 100.0).clamp(0.0, 100.0);
                l2 = "Equity";
                p2 = (eq / assets * 100.0).clamp(0.0, 100.0);
                l3 = "Other";
                p3 = (oth / assets * 100.0).clamp(0.0, 100.0);
            }
            let sum = (p1 + p2 + p3).max(1.0);
            p1 = p1 / sum * 100.0;
            p2 = p2 / sum * 100.0;
            p3 = (100.0 - p1 - p2).max(0.0);
            foot_left = format!(
                "Assets <strong>{}</strong> · ROE <strong>{}</strong>",
                esc(&fmt_money(Some(assets), &last.currency)),
                esc(&fmt_pct(latest_r.roe))
            );
        }
    } else if let Some(q) = qv {
        if !q.ohlc.is_empty() {
            mode_label = "Session Mix";
            let slice = &q.ohlc[q.ohlc.len().saturating_sub(60)..];
            let mut up_n = 0usize;
            let mut dn_n = 0usize;
            let mut fl_n = 0usize;
            for c in slice {
                let d = if c[0].abs() > 1e-9 {
                    (c[3] - c[0]) / c[0]
                } else {
                    0.0
                };
                if d > 0.0015 {
                    up_n += 1;
                } else if d < -0.0015 {
                    dn_n += 1;
                } else {
                    fl_n += 1;
                }
            }
            let tot = slice.len().max(1) as f64;
            l1 = "Bearish";
            p1 = dn_n as f64 / tot * 100.0;
            l2 = "Bullish";
            p2 = up_n as f64 / tot * 100.0;
            l3 = "Flat";
            p3 = fl_n as f64 / tot * 100.0;
            foot_left = format!(
                "Last <strong>{}</strong> sessions · Bull <strong>{:.0}%</strong>",
                slice.len(),
                p2
            );
        }
    }

    let c1_fr = (p1 / 100.0).clamp(0.22, 0.45);
    let c3_fr = (p3 / 100.0).clamp(0.18, 0.35);
    let c2_fr = (1.0 - c1_fr - c3_fr).max(0.30);

    let cols_html = format!(
        r##"<div class="barcode-cols" style="grid-template-columns:minmax(68px,{c1_fr:.2}fr) minmax(88px,{c2_fr:.2}fr) minmax(62px,{c3_fr:.2}fr)">
          <div class="barcode-col"><span class="barcode-col-label">{l1}</span><span class="barcode-col-pct">{p1:.0}%</span></div>
          <div class="barcode-col is-primary"><span class="barcode-col-label">{l2}</span><span class="barcode-col-pct">{p2:.0}%</span></div>
          <div class="barcode-col is-dim"><span class="barcode-col-label">{l3}</span><span class="barcode-col-pct">{p3:.0}%</span></div>
        </div>"##
    );

    // 54 crisp vertical bars divided cleanly across the 3 proportions
    let total_bars = 54usize;
    let b1 = ((c1_fr * total_bars as f64).round() as usize).clamp(4, total_bars - 10);
    let b3 = ((c3_fr * total_bars as f64).round() as usize).clamp(4, total_bars - b1 - 6);
    let b2 = total_bars - b1 - b3;

    let w = 324.0f64;
    let h = 68.0f64;
    let bar_w = 2.4f64;
    let step = (w - 8.0) / total_bars as f64;
    let mut svg = String::new();
    // Divider lines aligned with column boundaries
    let div1_x = 4.0 + b1 as f64 * step - step * 0.25;
    let div2_x = 4.0 + (b1 + b2) as f64 * step - step * 0.25;
    svg.push_str(&format!(
        r##"<line x1="{div1_x:.1}" y1="0" x2="{div1_x:.1}" y2="{h:.1}" stroke="var(--border-strong)" stroke-width="1"/><line x1="{div2_x:.1}" y1="0" x2="{div2_x:.1}" y2="{h:.1}" stroke="var(--border-strong)" stroke-width="1"/>"##
    ));
    for i in 0..total_bars {
        let x = 4.0 + i as f64 * step;
        let fill = if i < b1 {
            "var(--chart-mid)"
        } else if i < b1 + b2 {
            "var(--chart-bright)"
        } else {
            "var(--chart-low)"
        };
        svg.push_str(&format!(
            r##"<rect x="{x:.1}" y="6" width="{bar_w:.1}" height="{:.1}" rx="1" fill="{fill}"/>"##,
            h - 10.0
        ));
    }
    let bar_svg = format!(
        r##"<svg class="viz-svg" viewBox="0 0 {w:.1} {h:.1}" role="img" aria-label="Capital structure distribution">{svg}</svg>"##
    );
    (mode_label.to_string(), cols_html, bar_svg, foot_left)
}

/// Numora Buys/Sells Volume twin — Hatched 45° + Solid Ice-White paired bar chart.
/// Plots real multi-year Revenue (hatched) vs Net Income (solid), or Up/Down Volume buckets fallback.
fn financial_bars_widget(
    statements: &[FinancialStatement],
    ratios_all: &[Ratios],
    qv: Option<&PriceQuote>,
    years_n: usize,
) -> (String, String, String) {
    let mut kpi_html = String::new();
    let mut pairs: Vec<(String, f64, f64, String)> = Vec::new();
    let mut subtitle = "Revenue (hatched) · Net Income (solid)";

    if !statements.is_empty() {
        let start = statements.len().saturating_sub(years_n.max(3));
        let slice = &statements[start..];
        let last = slice.last().unwrap();
        let last_r = ratios_all.last().cloned().unwrap_or_default();
        let last_rev = last.revenue.or(last.interest_income);
        let last_fcf = match (last.cfo, last.capex) {
            (Some(c), Some(k)) => Some(c - k.abs()),
            (Some(c), None) => Some(c),
            _ => None,
        };
        let growth_s = match last_r.revenue_growth {
            Some(g) if g.is_finite() => {
                let cls = if g >= 0.0 { "up" } else { "down" };
                let sign = if g >= 0.0 { "+" } else { "" };
                format!(r##"<span class="{cls}">{sign}{:.1}%</span>"##, g * 100.0)
            }
            _ => "n/a".to_string(),
        };
        kpi_html = format!(
            r##"<div class="bar-kpi-row">
              <div><span class="bar-kpi-k">Revenue</span><span class="bar-kpi-v">{}</span></div>
              <div><span class="bar-kpi-k">Net Inc</span><span class="bar-kpi-v">{}</span></div>
              <div><span class="bar-kpi-k">FCF</span><span class="bar-kpi-v">{}</span></div>
              <div><span class="bar-kpi-k">YoY Rev</span><span class="bar-kpi-v">{growth_s}</span></div>
            </div>"##,
            esc(&fmt_money(last_rev, "")),
            esc(&fmt_money(last.net_income, "")),
            esc(&fmt_money(last_fcf, "")),
        );
        for s in slice {
            let rev = s.revenue.or(s.interest_income).unwrap_or(0.0).max(0.0);
            let ni = s.net_income.unwrap_or(0.0).max(0.0);
            let tip = format!(
                "FY{} · Revenue {} · Net Income {}",
                s.fiscal_year,
                fmt_money(Some(rev), &s.currency),
                fmt_money(Some(ni), &s.currency)
            );
            pairs.push((format!("FY{}", s.fiscal_year % 100), rev, ni, tip));
        }
    } else if let Some(q) = qv {
        subtitle = "Up Vol (hatched) · Down Vol (solid)";
        let n = q.ohlc.len().min(q.volumes.len());
        let start = n.saturating_sub(60);
        let slice_len = n - start;
        let buckets = 5usize;
        let chunk = (slice_len / buckets).max(1);
        let mut tot_up = 0.0;
        let mut tot_dn = 0.0;
        for b in 0..buckets {
            let b0 = start + b * chunk;
            if b0 >= n {
                break;
            }
            let b1 = if b == buckets - 1 {
                n
            } else {
                (b0 + chunk).min(n)
            };
            let mut up_v = 0.0;
            let mut dn_v = 0.0;
            for i in b0..b1 {
                let v = q.volumes[i];
                if q.ohlc[i][3] >= q.ohlc[i][0] {
                    up_v += v;
                } else {
                    dn_v += v;
                }
            }
            tot_up += up_v;
            tot_dn += dn_v;
            let lbl = q
                .dates
                .get(b0)
                .map(|d| short_date(d))
                .unwrap_or_else(|| format!("P{}", b + 1));
            let tip = format!(
                "{lbl} · Up Vol {} · Down Vol {}",
                fmt_money(Some(up_v), ""),
                fmt_money(Some(dn_v), "")
            );
            pairs.push((lbl, up_v, dn_v, tip));
        }
        let net = tot_up - tot_dn;
        let net_cls = if net >= 0.0 { "up" } else { "down" };
        let sign = if net >= 0.0 { "+" } else { "" };
        kpi_html = format!(
            r##"<div class="bar-kpi-row">
              <div><span class="bar-kpi-k">Sessions</span><span class="bar-kpi-v">{slice_len}</span></div>
              <div><span class="bar-kpi-k">Up Vol</span><span class="bar-kpi-v">{}</span></div>
              <div><span class="bar-kpi-k">Down Vol</span><span class="bar-kpi-v">{}</span></div>
              <div><span class="bar-kpi-k">Net Flow</span><span class="bar-kpi-v"><span class="{net_cls}">{sign}{}</span></span></div>
            </div>"##,
            esc(&fmt_money(Some(tot_up), "")),
            esc(&fmt_money(Some(tot_dn), "")),
            esc(&fmt_money(Some(net), "")),
        );
    }

    let (w, h) = (360.0f64, 152.0f64);
    let left_pad = 44.0;
    let top_pad = 8.0;
    let bot_pad = 22.0;
    let plot_w = w - left_pad - 8.0;
    let plot_h = h - top_pad - bot_pad;
    let max_val = pairs
        .iter()
        .flat_map(|(_, a, b, _)| [*a, *b])
        .fold(0.0f64, f64::max)
        .max(1.0);

    let mut svg = String::from(
        r##"<defs><pattern id="hatch-fin-bars" width="5" height="5" patternUnits="userSpaceOnUse" patternTransform="rotate(-45)"><line x1="0" y1="0" x2="0" y2="5" stroke="var(--chart-bright)" stroke-width="1.8"/></pattern></defs>"##,
    );
    // Horizontal Y-axis scale ticks
    for lv in 0..=3 {
        let frac = lv as f64 / 3.0;
        let gy = top_pad + plot_h * frac;
        let val = max_val * (1.0 - frac);
        svg.push_str(&format!(
            r##"<line x1="{left_pad:.1}" y1="{gy:.1}" x2="{:.1}" y2="{gy:.1}" stroke="var(--chart-grid)" stroke-width="1"/><text x="{:.1}" y="{:.1}" text-anchor="end" fill="var(--ink-muted)" font-size="9.5" style="font-family:var(--font-mono)">{}</text>"##,
            w - 6.0,
            left_pad - 6.0,
            gy + 3.0,
            esc(&fmt_money(Some(val), ""))
        ));
    }

    let n = pairs.len().max(1);
    let group_w = plot_w / n as f64;
    let bar_w = (group_w * 0.30).clamp(10.0, 22.0);
    let inner_gap = 4.0;
    for (idx, (lbl, a, b, tip)) in pairs.iter().enumerate() {
        let gx = left_pad + idx as f64 * group_w + group_w / 2.0;
        let h_a = (a / max_val * plot_h).max(3.0);
        let h_b = (b / max_val * plot_h).max(3.0);
        let x_a = gx - bar_w - inner_gap / 2.0;
        let x_b = gx + inner_gap / 2.0;
        let y_a = top_pad + plot_h - h_a;
        let y_b = top_pad + plot_h - h_b;
        svg.push_str(&format!(
            r##"<g><title>{}</title><rect x="{x_a:.1}" y="{y_a:.1}" width="{bar_w:.1}" height="{h_a:.1}" rx="1.5" fill="url(#hatch-fin-bars)" stroke="var(--border-strong)" stroke-width="0.6"/><rect x="{x_b:.1}" y="{y_b:.1}" width="{bar_w:.1}" height="{h_b:.1}" rx="1.5" fill="var(--chart-ice)"/><text x="{gx:.1}" y="{:.1}" text-anchor="middle" fill="var(--ink-muted)" font-size="10" style="font-family:var(--font-mono)">{}</text></g>"##,
            esc(tip),
            h - 5.0,
            esc(lbl)
        ));
    }
    let chart_svg = format!(
        r##"<svg class="viz-svg" viewBox="0 0 {w:.1} {h:.1}" role="img" aria-label="Financial comparison bar chart">{svg}</svg>"##
    );
    (subtitle.to_string(), kpi_html, chart_svg)
}

/// Real rolling 14-day RSI curve for the Numora Long/Short Ratio spline chart twin.
fn rsi_spline_svg(qv: Option<&PriceQuote>, tech: &Technicals, tf: &str) -> String {
    let (w, h) = (380.0f64, 196.0f64);
    let left_pad = 34.0;
    let right_pad = 34.0;
    let top_pad = 12.0;
    let bot_pad = 24.0;
    let plot_w = w - left_pad - right_pad;
    let plot_h = h - top_pad - bot_pad;

    let mut pts: Vec<(String, f64)> = Vec::new();
    if let Some(q) = qv {
        if q.closes.len() >= 16 {
            let period = 14usize;
            let mut gains = 0.0f64;
            let mut losses = 0.0f64;
            for i in 1..=period {
                let diff = q.closes[i] - q.closes[i - 1];
                if diff > 0.0 {
                    gains += diff;
                } else {
                    losses += -diff;
                }
            }
            let mut avg_g = gains / period as f64;
            let mut avg_l = losses / period as f64;
            let mut all_rsi: Vec<(String, f64)> = Vec::new();
            let r0 = if avg_l < 1e-12 {
                100.0
            } else {
                100.0 - 100.0 / (1.0 + avg_g / avg_l)
            };
            all_rsi.push((q.dates.get(period).cloned().unwrap_or_default(), r0));
            for i in (period + 1)..q.closes.len() {
                let diff = q.closes[i] - q.closes[i - 1];
                let g = if diff > 0.0 { diff } else { 0.0 };
                let l = if diff < 0.0 { -diff } else { 0.0 };
                avg_g = (avg_g * (period as f64 - 1.0) + g) / period as f64;
                avg_l = (avg_l * (period as f64 - 1.0) + l) / period as f64;
                let rsi = if avg_l < 1e-12 {
                    100.0
                } else {
                    100.0 - 100.0 / (1.0 + avg_g / avg_l)
                };
                all_rsi.push((q.dates.get(i).cloned().unwrap_or_default(), rsi));
            }
            let take = match tf {
                "1d" => 12,
                "7d" => 18,
                "1m" => 28,
                _ => 48,
            };
            let start = all_rsi.len().saturating_sub(take);
            pts = all_rsi[start..].to_vec();
        }
    }

    if pts.len() < 2 {
        return format!(
            r##"<svg class="viz-svg" viewBox="0 0 {w:.1} {h:.1}" role="img" aria-label="RSI momentum chart"><text x="{:.1}" y="{:.1}" text-anchor="middle" fill="var(--ink-muted)" font-size="11" style="font-family:var(--font-mono)">Not enough price history for RSI(14)</text></svg>"##,
            w / 2.0,
            h / 2.0
        );
    }

    let y_of = |v: f64| top_pad + (100.0 - v.clamp(0.0, 100.0)) / 100.0 * plot_h;
    let x_of = |i: usize| left_pad + i as f64 / (pts.len() - 1) as f64 * plot_w;
    let mid_y = y_of(50.0);

    // Build smooth cubic spline path
    let coords: Vec<(f64, f64)> = pts
        .iter()
        .enumerate()
        .map(|(i, (_, v))| (x_of(i), y_of(*v)))
        .collect();
    let mut line_d = format!("M {:.1},{:.1}", coords[0].0, coords[0].1);
    for i in 0..coords.len() - 1 {
        let p0 = coords[i];
        let p1 = coords[i + 1];
        let mx = (p0.0 + p1.0) / 2.0;
        line_d.push_str(&format!(
            " C {:.1},{:.1} {:.1},{:.1} {:.1},{:.1}",
            mx, p0.1, mx, p1.1, p1.0, p1.1
        ));
    }
    let area_d = format!(
        "{line_d} L {:.1},{mid_y:.1} L {:.1},{mid_y:.1} Z",
        coords.last().unwrap().0,
        coords[0].0
    );

    // Highlight point at ~78% along curve (or peak/latest) so dark floating tooltip sits gracefully
    let hi_idx = (pts.len() * 3 / 4).min(pts.len() - 1);
    let (hx, hy) = coords[hi_idx];
    let (ref hdate, hval) = pts[hi_idx];
    let latest_rsi = tech.rsi14.unwrap_or(pts.last().unwrap().1);
    let sig_lbl = if latest_rsi >= 70.0 {
        "Overbought"
    } else if latest_rsi <= 30.0 {
        "Oversold"
    } else if latest_rsi >= 52.0 {
        "Bullish"
    } else if latest_rsi <= 48.0 {
        "Soft"
    } else {
        "Neutral"
    };

    let mut svg = String::from(
        r##"<defs><linearGradient id="grad-rsi" x1="0" y1="0" x2="0" y2="1"><stop offset="0%" stop-color="var(--chart-bright)" stop-opacity="0.30"/><stop offset="100%" stop-color="var(--chart-bright)" stop-opacity="0.04"/></linearGradient></defs>"##,
    );

    // Left & right axes + dashed mid-line
    for (pct, right_txt) in [
        (100.0, "100"),
        (70.0, "70"),
        (50.0, "50"),
        (30.0, "30"),
        (0.0, "0"),
    ] {
        let gy = y_of(pct);
        let dash = if (pct - 50.0).abs() < 1.0 {
            r##" stroke="var(--border-strong)" stroke-dasharray="3 3""##
        } else {
            r##" stroke="var(--chart-grid)""##
        };
        svg.push_str(&format!(
            r##"<line x1="{left_pad:.1}" y1="{gy:.1}" x2="{:.1}" y2="{gy:.1}" stroke-width="1"{dash}/>"##,
            left_pad + plot_w
        ));
        if pct == 100.0 || pct == 50.0 || pct == 0.0 {
            svg.push_str(&format!(
                r##"<text x="{:.1}" y="{:.1}" text-anchor="end" fill="var(--ink-muted)" font-size="9.5" style="font-family:var(--font-mono)">{pct:.0}%</text>"##,
                left_pad - 5.0,
                gy + 3.0
            ));
        }
        svg.push_str(&format!(
            r##"<text x="{:.1}" y="{:.1}" text-anchor="start" fill="var(--ink-muted)" font-size="9.5" style="font-family:var(--font-mono)">{right_txt}</text>"##,
            left_pad + plot_w + 6.0,
            gy + 3.0
        ));
    }

    // Smooth filled ribbon + crisp bright spline
    svg.push_str(&format!(
        r##"<path d="{area_d}" fill="url(#grad-rsi)"/><path d="{line_d}" fill="none" stroke="var(--chart-bright)" stroke-width="1.6"/>"##
    ));

    // Vertical dashed crosshair + hollow-bordered bright dot
    svg.push_str(&format!(
        r##"<line x1="{hx:.1}" y1="{top_pad:.1}" x2="{hx:.1}" y2="{:.1}" stroke="var(--chart-mid)" stroke-width="0.9" stroke-dasharray="3 3" opacity="0.7"/><circle cx="{hx:.1}" cy="{hy:.1}" r="3.6" fill="var(--chart-bright)" stroke="var(--surface)" stroke-width="1.6"/>"##,
        top_pad + plot_h
    ));

    // Floating dark tooltip box (Numora signature card inside chart)
    let box_w = 128.0;
    let box_h = 54.0;
    let bx = if hx > left_pad + box_w + 18.0 {
        hx - box_w - 12.0
    } else {
        (hx + 12.0).min(left_pad + plot_w - box_w)
    };
    let by = (hy - box_h / 2.0).clamp(top_pad + 4.0, top_pad + plot_h - box_h - 4.0);
    let date_disp = if hdate.is_empty() {
        "Latest".to_string()
    } else {
        short_date(hdate)
    };
    svg.push_str(&format!(
        r##"<rect x="{bx:.1}" y="{by:.1}" width="{box_w:.1}" height="{box_h:.1}" rx="4" fill="var(--chart-tooltip-bg)" stroke="var(--chart-tooltip-border)" stroke-width="1"/>
        <text x="{:.1}" y="{:.1}" fill="var(--ink-secondary)" font-size="9.5" style="font-family:var(--font-mono)">{}</text>
        <circle cx="{:.1}" cy="{:.1}" r="2.2" fill="var(--chart-bright)"/>
        <text x="{:.1}" y="{:.1}" fill="var(--ink-muted)" font-size="9.5" style="font-family:var(--font-mono)">RSI(14)</text>
        <text x="{:.1}" y="{:.1}" text-anchor="end" fill="var(--ink)" font-size="9.5" font-weight="600" style="font-family:var(--font-mono)">{hval:.1}</text>
        <circle cx="{:.1}" cy="{:.1}" r="2.2" fill="var(--chart-mid)"/>
        <text x="{:.1}" y="{:.1}" fill="var(--ink-muted)" font-size="9.5" style="font-family:var(--font-mono)">Regime</text>
        <text x="{:.1}" y="{:.1}" text-anchor="end" fill="var(--ink)" font-size="9.5" font-weight="500" style="font-family:var(--font-mono)">{sig_lbl}</text>"##,
        bx + 9.0,
        by + 15.0,
        esc(&date_disp),
        bx + 11.0,
        by + 28.0,
        bx + 18.0,
        by + 31.0,
        bx + box_w - 9.0,
        by + 31.0,
        bx + 11.0,
        by + 42.0,
        bx + 18.0,
        by + 45.0,
        bx + box_w - 9.0,
        by + 45.0,
    ));

    // Bottom X-axis date ticks (5 ticks)
    let ticks = 5usize.min(pts.len());
    for t in 0..ticks {
        let k = t * (pts.len() - 1) / (ticks - 1).max(1);
        let cx = x_of(k);
        let lbl = short_date(&pts[k].0);
        if !lbl.is_empty() {
            svg.push_str(&format!(
                r##"<text x="{cx:.1}" y="{:.1}" text-anchor="middle" fill="var(--ink-muted)" font-size="9.5" style="font-family:var(--font-mono)">{}</text>"##,
                h - 5.0,
                esc(&lbl)
            ));
        }
    }

    format!(
        r##"<svg class="viz-svg" viewBox="0 0 {w:.1} {h:.1}" role="img" aria-label="RSI 14 momentum spline">{svg}</svg>"##
    )
}

/// Numora Portfolio 20x5 dot-square waffle matrix twin — visualizes real watchlist/coverage mix.
fn waffle_matrix_svg(buckets: &[(&str, usize)]) -> (String, String) {
    let cols = 20usize;
    let rows = 5usize;
    let total_cells = cols * rows;
    let sum: usize = buckets.iter().map(|(_, c)| *c).sum::<usize>().max(1);
    let mut counts: Vec<usize> = buckets
        .iter()
        .map(|(_, c)| (*c * total_cells) / sum)
        .collect();
    let assigned: usize = counts.iter().sum();
    let rem = total_cells.saturating_sub(assigned);
    if rem > 0 {
        if let Some((best_i, _)) = buckets.iter().enumerate().max_by_key(|(_, (_, c))| *c) {
            counts[best_i] += rem;
        }
    }

    let colors = [
        "var(--chart-bright)",
        "var(--chart-mid)",
        "var(--chart-low)",
        "var(--chart-dim)",
    ];
    let sw_cls = ["swatch-s4", "swatch-s3", "swatch-s2", "swatch-s1"];
    let mut cell_colors: Vec<&str> = Vec::with_capacity(total_cells);
    for (idx, &cnt) in counts.iter().enumerate() {
        let col = colors[idx.min(colors.len() - 1)];
        for _ in 0..cnt {
            if cell_colors.len() < total_cells {
                cell_colors.push(col);
            }
        }
    }
    while cell_colors.len() < total_cells {
        cell_colors.push("var(--chart-dim)");
    }

    let cell = 11.0f64;
    let gap = 3.6f64;
    let w = cols as f64 * cell + (cols - 1) as f64 * gap;
    let h = rows as f64 * cell + (rows - 1) as f64 * gap;
    let mut svg = String::new();
    for c in 0..cols {
        for r in 0..rows {
            let idx = c * rows + r;
            let x = c as f64 * (cell + gap);
            let y = r as f64 * (cell + gap);
            svg.push_str(&format!(
                r##"<rect x="{x:.1}" y="{y:.1}" width="{cell:.1}" height="{cell:.1}" rx="1.8" fill="{}"/>"##,
                cell_colors[idx]
            ));
        }
    }
    let waffle_svg = format!(
        r##"<svg class="waffle-svg" viewBox="0 0 {w:.1} {h:.1}" role="img" aria-label="Workspace coverage matrix">{svg}</svg>"##
    );

    let mut legend = String::new();
    for (idx, (lbl, cnt)) in buckets.iter().enumerate() {
        let pct = (*cnt as f64 / sum as f64) * 100.0;
        let sc = sw_cls[idx.min(sw_cls.len() - 1)];
        legend.push_str(&format!(
            r##"<span class="legend-item"><span class="swatch {sc}"></span><span>{}</span><span class="muted">{pct:.0}%</span></span>"##,
            esc(lbl)
        ));
    }
    (
        waffle_svg,
        format!(r##"<div class="waffle-legend">{legend}</div>"##),
    )
}

fn annular_sector_path(cx: f64, cy: f64, r_out: f64, r_in: f64, a0: f64, a1: f64) -> String {
    let sweep = a1 - a0;
    if sweep <= 0.01 {
        return String::new();
    }
    if sweep >= std::f64::consts::TAU - 0.02 {
        let mid = a0 + std::f64::consts::PI;
        return format!(
            "{} {}",
            annular_sector_path(cx, cy, r_out, r_in, a0, mid - 0.005),
            annular_sector_path(cx, cy, r_out, r_in, mid, a0 + std::f64::consts::TAU - 0.005)
        );
    }
    let large = if sweep > std::f64::consts::PI { 1 } else { 0 };
    let ox0 = cx + r_out * a0.cos();
    let oy0 = cy + r_out * a0.sin();
    let ox1 = cx + r_out * a1.cos();
    let oy1 = cy + r_out * a1.sin();
    let ix1 = cx + r_in * a1.cos();
    let iy1 = cy + r_in * a1.sin();
    let ix0 = cx + r_in * a0.cos();
    let iy0 = cy + r_in * a0.sin();
    format!(
        "M {ox0:.2} {oy0:.2} A {r_out:.2} {r_out:.2} 0 {large} 1 {ox1:.2} {oy1:.2} L {ix1:.2} {iy1:.2} A {r_in:.2} {r_in:.2} 0 {large} 0 {ix0:.2} {iy0:.2} Z"
    )
}

/// Numora Unlocks 4-segment diagonal-hatched donut ring twin —
/// shows real L1 Financial, L2 Annual MD&A, L3 ESG verification & pending gap.
fn layers_donut_html(fin_conf: u32, annual_conf: u32, esg_conf: u32) -> String {
    let overall = (fin_conf + annual_conf + esg_conf) / 3;
    let s1 = fin_conf as f64 / 3.0;
    let s2 = annual_conf as f64 / 3.0;
    let s3 = esg_conf as f64 / 3.0;
    let gap = (100.0 - s1 - s2 - s3).max(0.0);

    let segs = [
        (s1, "var(--chart-bright)"),
        (s2, "url(#hatch-donut)"),
        (s3, "var(--chart-mid)"),
        (gap, "var(--chart-dim)"),
    ];
    let non_zero = segs.iter().filter(|(v, _)| *v > 0.5).count();
    let gap_rad = if non_zero > 1 { 0.032 } else { 0.0 };

    let mut cur = -std::f64::consts::FRAC_PI_2;
    let mut paths = String::new();
    for (val, fill) in segs {
        if val <= 0.5 {
            continue;
        }
        let span = (val / 100.0) * std::f64::consts::TAU;
        let a0 = cur + gap_rad / 2.0;
        let a1 = cur + span - gap_rad / 2.0;
        if a1 > a0 + 0.01 {
            let d = annular_sector_path(60.0, 60.0, 54.0, 44.0, a0, a1);
            paths.push_str(&format!(r##"<path d="{d}" fill="{fill}"/>"##));
        }
        cur += span;
    }

    let donut_svg = format!(
        r##"<svg width="120" height="120" viewBox="0 0 120 120" role="img" aria-label="Research layer verification donut">
          <defs><pattern id="hatch-donut" width="5" height="5" patternUnits="userSpaceOnUse" patternTransform="rotate(-45)"><line x1="0" y1="0" x2="0" y2="5" stroke="var(--chart-bright)" stroke-width="1.8"/></pattern></defs>
          <circle cx="60" cy="60" r="55.5" fill="none" stroke="var(--border)" stroke-width="0.8"/>
          <circle cx="60" cy="60" r="42.5" fill="none" stroke="var(--border)" stroke-width="0.8"/>
          {paths}
          <text x="60" y="57" text-anchor="middle" fill="var(--ink)" font-size="21" font-weight="500" style="font-family:var(--font-mono)">{overall}%</text>
          <text x="60" y="72" text-anchor="middle" fill="var(--ink-muted)" font-size="10" style="font-family:var(--font-mono)">Verified</text>
        </svg>"##
    );

    format!(
        r##"<div class="donut-layout">
          {donut_svg}
          <div class="donut-legend">
            <a class="donut-row" href="#financials"><span class="donut-row-label"><span class="swatch swatch-s4"></span>L1 Financials</span><span class="donut-row-val">{fin_conf}%</span></a>
            <a class="donut-row" href="#layer2"><span class="donut-row-label"><span class="swatch swatch-hatch"></span>L2 Annual MD&amp;A</span><span class="donut-row-val">{annual_conf}%</span></a>
            <a class="donut-row" href="#layer3"><span class="donut-row-label"><span class="swatch swatch-s3"></span>L3 ESG Stress</span><span class="donut-row-val">{esg_conf}%</span></a>
            <a class="donut-row" href="#upload-panel"><span class="donut-row-label"><span class="swatch swatch-s1"></span>Pending Gap</span><span class="donut-row-val">{gap:.0}%</span></a>
          </div>
        </div>"##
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

fn pct_arrow_html(v: Option<f64>) -> String {
    match v {
        Some(x) if x.is_finite() => {
            let (cls, arrow) = if x > 0.0005 {
                ("up", "↑")
            } else if x < -0.0005 {
                ("down", "↓")
            } else {
                ("flat", "·")
            };
            format!(
                r#"<span class="{cls} stat-nums">{arrow} {:.2}%</span>"#,
                x.abs() * 100.0
            )
        }
        _ => r#"<span class="flat">n/a</span>"#.to_string(),
    }
}

async fn home(State(state): State<Arc<AppState>>, Query(q): Query<Q>) -> Html<String> {
    let lang = lang_of(&q);
    let lang_s = lang.as_str();
    let settings_now = state
        .settings
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let is_nyse = q
        .idx
        .as_deref()
        .map(|s| s.eq_ignore_ascii_case("NYSE") || s.eq_ignore_ascii_case("US"))
        .unwrap_or(false);
    let idx_key = if is_nyse { "NYSE" } else { "IHSG" };
    let active_market = if is_nyse { Market::Us } else { Market::Idx };
    let active_tickers = if is_nyse {
        crate::tickers::liquid_nyse()
    } else {
        liquid_idx()
    };
    let watchlist_list = state.db.watchlist().unwrap_or_default();

    // Run ALL network calls concurrently in one parallel join for instant loads.
    // Each quote has a UI budget: a slow or rate-limited symbol keeps warming
    // the cache in the background instead of holding the page hostage.
    const QUOTE_BUDGET: std::time::Duration = std::time::Duration::from_millis(2500);
    let (ihsg, nyse, spx, quotes, watch_results) = tokio::join!(
        crate::yahoo::within_budget(QUOTE_BUDGET, crate::yahoo::fetch_quote_cached("^JKSE")),
        crate::yahoo::within_budget(QUOTE_BUDGET, crate::yahoo::fetch_quote_cached("^NYA")),
        crate::yahoo::within_budget(QUOTE_BUDGET, crate::yahoo::fetch_quote_cached("^GSPC")),
        futures_util::future::join_all(active_tickers.iter().cloned().map(|t| async move {
            let info = lookup(&t, Some(active_market))
                .unwrap_or_else(|| crate::tickers::generic(&t, active_market));
            let sym = info.yahoo_symbol.clone();
            crate::yahoo::within_budget(QUOTE_BUDGET, async move {
                crate::yahoo::fetch_quote_cached(&sym).await
            })
            .await
        })),
        futures_util::future::join_all(watchlist_list.iter().cloned().map(|(t, m)| async move {
            let info = lookup(&t, Some(m)).unwrap_or_else(|| crate::tickers::generic(&t, m));
            let sym = info.yahoo_symbol.clone();
            let q = crate::yahoo::within_budget(QUOTE_BUDGET, async move {
                crate::yahoo::fetch_quote_light_cached(&sym).await
            })
            .await;
            (t, m, info.name, q)
        })),
    );

    let hero_quote = if is_nyse { &nyse } else { &ihsg };
    let (hero_emblem, hero_code, hero_sym, hero_sub, hero_ccy, hero_open_t, hero_comps_qs) =
        if is_nyse {
            (
                "NY",
                "NYSE",
                "^NYA",
                "NYSE Composite Index · US",
                "USD",
                "JPM",
                "market=US&amp;tickers=JPM,V,WMT,NVDA,MSFT",
            )
        } else {
            (
                "JK",
                "IHSG",
                "^JKSE",
                "Jakarta Composite Index · IDX",
                "IDR",
                "BBCA",
                "market=IDX&amp;tickers=BBCA,BBRI,BMRI,BBNI",
            )
        };

    let mut movers_html = String::new();
    let mut up_cnt = 0usize;
    let mut dn_cnt = 0usize;
    let mut fl_cnt = 0usize;
    let price_digits = if is_nyse { 2 } else { 0 };
    for (t, r) in active_tickers.iter().zip(quotes.iter()) {
        if let Ok(qv) = r {
            match qv.change_pct {
                Some(c) if c > 0.0005 => up_cnt += 1,
                Some(c) if c < -0.0005 => dn_cnt += 1,
                _ => fl_cnt += 1,
            }
            let cname = lookup(t, Some(active_market))
                .map(|i| i.name)
                .unwrap_or_else(|| qv.name.clone());
            movers_html.push_str(&format!(
                r##"<tr><td><a class="co-cell" href="/stock/{t}?market={}&amp;lang={lang_s}">{}<span class="ticker">{t}</span><span class="muted xs">{}</span></a></td>
                <td class="num stat-nums">{}</td><td class="num">{}</td><td>{}</td></tr>"##,
                active_market.as_str(),
                logo_img(t, "co-logo-xs"),
                esc(&cname),
                qv.price
                    .map(|p| fmt_commas(p, price_digits))
                    .unwrap_or_else(|| "n/a".into()),
                pct_html(qv.change_pct),
                sparkline(&qv.closes, 118.0, 26.0)
            ));
        }
    }

    let hero_price = hero_quote
        .as_ref()
        .ok()
        .and_then(|v| v.price)
        .map(|p| fmt_commas(p, 2))
        .unwrap_or_else(|| "n/a".to_string());
    let hero_chg = hero_quote.as_ref().ok().and_then(|v| v.change_pct);
    let ihsg_price = ihsg
        .as_ref()
        .ok()
        .and_then(|v| v.price)
        .map(|p| fmt_commas(p, 0))
        .unwrap_or_else(|| "n/a".to_string());
    let ihsg_chg = ihsg.as_ref().ok().and_then(|v| v.change_pct);
    let nyse_price = nyse
        .as_ref()
        .ok()
        .and_then(|v| v.price)
        .map(|p| fmt_commas(p, 0))
        .unwrap_or_else(|| "n/a".to_string());
    let nyse_chg = nyse.as_ref().ok().and_then(|v| v.change_pct);
    let sp_price = spx
        .as_ref()
        .ok()
        .and_then(|v| v.price)
        .map(|p| fmt_commas(p, 0))
        .unwrap_or_else(|| "n/a".to_string());
    let sp_chg = spx.as_ref().ok().and_then(|v| v.change_pct);

    let range_key = q.range.as_deref().unwrap_or("1m");
    let chart_tf = match range_key {
        "1w" => "7d",
        "1m" => "1m",
        "3m" => "1y",
        _ => "all",
    };
    let idx_chart = match hero_quote {
        Ok(v) => candle_chart(v, chart_tf, "candles", false, true),
        Err(_) => format!(
            r##"<div class="chart-stage"><p class="muted small">{hero_code} chart unavailable.</p></div>"##
        ),
    };
    let idx_heatmap = activity_heatmap_svg(hero_quote.as_ref().ok());
    let chart_caption = match range_key {
        "1w" => format!("{hero_code} ({hero_sym}) · 1-week sessions"),
        "1m" => format!("{hero_code} ({hero_sym}) · 1-month sessions"),
        "3m" => format!("{hero_code} ({hero_sym}) · 3-month sessions"),
        _ => format!("{hero_code} ({hero_sym}) · 1-year sessions"),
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
                r##"<a href="/?idx={idx_key}&amp;range={k}&amp;lang={lang_s}"{cls}>{label}</a>"##,
            )
        })
        .collect::<String>();
    let ihsg_sw_cls = if !is_nyse { " active" } else { "" };
    let nyse_sw_cls = if is_nyse { " active" } else { "" };
    let index_switch = format!(
        r##"<span class="tf-group" role="group" aria-label="Switch market index"><a class="tf-btn{ihsg_sw_cls}" href="/?idx=IHSG&amp;range={range_key}&amp;lang={lang_s}">IHSG</a><a class="tf-btn{nyse_sw_cls}" href="/?idx=NYSE&amp;range={range_key}&amp;lang={lang_s}">NYSE</a></span>"##
    );

    let ohlc_html = match hero_quote {
        Ok(qv) if !qv.ohlc.is_empty() => {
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

    // Market breadth vertical barcode
    let tot_q = (up_cnt + dn_cnt + fl_cnt).max(1) as f64;
    let p_dn = dn_cnt as f64 / tot_q * 100.0;
    let p_up = up_cnt as f64 / tot_q * 100.0;
    let p_fl = (100.0 - p_dn - p_up).max(0.0);
    let dn_cls = if p_dn >= p_up && p_dn >= p_fl {
        " is-primary"
    } else {
        ""
    };
    let up_cls = if p_up > p_dn && p_up >= p_fl {
        " is-primary"
    } else {
        ""
    };
    let fl_cls = if p_fl > p_dn && p_fl > p_up {
        " is-primary"
    } else {
        " is-dim"
    };
    let breadth_cols = format!(
        r##"<div class="barcode-cols" style="grid-template-columns:minmax(78px,{c1:.2}fr) minmax(84px,{c2:.2}fr) minmax(58px,{c3:.2}fr)">
          <div class="barcode-col{dn_cls}"><span class="barcode-col-label">Declining</span><span class="barcode-col-pct">{p_dn:.0}%</span></div>
          <div class="barcode-col{up_cls}"><span class="barcode-col-label">Advancing</span><span class="barcode-col-pct">{p_up:.0}%</span></div>
          <div class="barcode-col{fl_cls}"><span class="barcode-col-label">Flat</span><span class="barcode-col-pct">{p_fl:.0}%</span></div>
        </div>"##,
        c1 = (p_dn / 100.0).clamp(0.24, 0.56),
        c2 = (p_up / 100.0).clamp(0.24, 0.56),
        c3 = (p_fl / 100.0).clamp(0.18, 0.34),
    );
    let breadth_svg = {
        let total_bars = 54usize;
        let b1 = ((p_dn / 100.0) * total_bars as f64).round() as usize;
        let b2 = ((p_up / 100.0) * total_bars as f64).round() as usize;
        let b1 = b1.min(total_bars);
        let b2 = b2.min(total_bars - b1);
        let w = 324.0f64;
        let h = 68.0f64;
        let step = (w - 8.0) / total_bars as f64;
        let mut s = String::new();
        if b1 > 0 && b1 < total_bars {
            let d1 = 4.0 + b1 as f64 * step - step * 0.25;
            s.push_str(&format!(
                r##"<line x1="{d1:.1}" y1="0" x2="{d1:.1}" y2="{h:.1}" stroke="var(--border-strong)" stroke-width="1"/>"##
            ));
        }
        if b2 > 0 && (b1 + b2) < total_bars {
            let d2 = 4.0 + (b1 + b2) as f64 * step - step * 0.25;
            s.push_str(&format!(
                r##"<line x1="{d2:.1}" y1="0" x2="{d2:.1}" y2="{h:.1}" stroke="var(--border-strong)" stroke-width="1"/>"##
            ));
        }
        for i in 0..total_bars {
            let x = 4.0 + i as f64 * step;
            let fill = if i < b1 {
                if !dn_cls.is_empty() {
                    "var(--chart-bright)"
                } else {
                    "var(--chart-mid)"
                }
            } else if i < b1 + b2 {
                if !up_cls.is_empty() {
                    "var(--chart-bright)"
                } else {
                    "var(--chart-mid)"
                }
            } else {
                "var(--chart-low)"
            };
            s.push_str(&format!(
                r##"<rect x="{x:.1}" y="6" width="2.4" height="{:.1}" rx="1" fill="{fill}"/>"##,
                h - 10.0
            ));
        }
        format!(
            r##"<svg class="viz-svg" viewBox="0 0 {w:.1} {h:.1}" role="img" aria-label="Market breadth">{s}</svg>"##
        )
    };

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
            let t = &active_tickers[i];
            if let Ok(qv) = &quotes[i] {
                let spark = sparkline(&qv.closes, 170.0, 28.0);
                let vol_s = format!("Vol {}", fmt_money(qv.volume, ""));
                s.push_str(&format!(
                    r##"<div class="tile"><div style="display:flex;justify-content:space-between;align-items:center;gap:6px"><a class="co-cell" href="/stock/{t}?market={}&amp;lang={lang_s}">{}<span class="ticker">{t}</span></a>{}</div><div class="tprice stat-nums">{}</div><div class="tmeta">{vol_s}</div>{spark}</div>"##,
                    active_market.as_str(),
                    logo_img(t, "co-logo-xs"),
                    pct_html(qv.change_pct),
                    qv.price
                        .map(|p| fmt_commas(p, price_digits))
                        .unwrap_or_else(|| "n/a".into()),
                ));
            }
        }
        s
    };

    let filings_loaded = state.db.filing_ticker_count().unwrap_or(0);
    let (waffle_svg, waffle_legend) = waffle_matrix_svg(&[
        ("Advancing", up_cnt),
        ("Declining", dn_cnt),
        ("Flat", fl_cnt),
        ("Filings", filings_loaded as usize),
    ]);

    let watch_rows = {
        let mut s = String::new();
        for (t, m, name, q) in &watch_results {
            let (price, chg, cur) = match q {
                Ok(qv) => (
                    qv.price
                        .map(|p| fmt_commas(p, 2))
                        .unwrap_or_else(|| "n/a".into()),
                    pct_html(qv.change_pct),
                    qv.currency.clone(),
                ),
                Err(_) => ("n/a".to_string(), "n/a".to_string(), String::new()),
            };
            s.push_str(&format!(
                r##"<div class="watchrow" data-watch-ticker="{t}"><a class="co-cell" href="/stock/{t}?market={}&amp;lang={lang_s}">{}<span class="ticker">{t}</span></a><span class="wr-main"><span class="wr-name">{}</span></span><span class="wr-vals"><span class="stat-nums">{price}</span> <span class="muted xs">{}</span><br>{chg}</span><button type="button" class="watch-rm-btn" data-watch-rm="{t}" aria-label="Remove {t}" title="Remove {t} from watchlist">&times;</button></div>"##,
                m.as_str(),
                logo_img(t, "co-logo-xs"),
                esc(name),
                esc(&cur),
            ));
        }
        if s.is_empty() {
            s.push_str(r##"<div class="wl-empty">Watchlist is empty. Use the search box above to add stocks.</div>"##);
        }
        s
    };

    let watch_title = pick("Market & Watchlist", "Pasar & Watchlist", lang);
    let sum_title = pick("Research Terminal", "Terminal Riset", lang);
    let sum_text = pick(
        "Three-layer local equity research: audited financial baseline, annual-report MD&A verification, and ESG stress test — plus DCF valuation & Excel models.",
        "Riset ekuitas lokal tiga lapis: baseline keuangan auditan, verifikasi MD&A laporan tahunan, dan uji stres ESG — plus valuasi DCF & model Excel.",
        lang,
    );
    let open_comps = pick("Comps", "Comps", lang);
    let settings_link = pick("API Settings", "Pengaturan API", lang);
    let movers_title = if is_nyse {
        pick(
            "Most active / liquid NYSE stocks",
            "Saham NYSE paling likuid",
            lang,
        )
    } else {
        pick(
            "Most active / liquid IDX stocks",
            "Saham IDX paling likuid",
            lang,
        )
    };
    let try_text = pick("Quick workspaces:", "Workspace cepat:", lang);
    let tiles_title = pick("Most active", "Paling aktif", lang);
    let see_all = pick("See all", "Lihat semua", lang);

    let body = format!(
        r##"<div class="bento-grid">
  <div class="col-stack">
    <section class="panel" aria-label="{hero_code} Composite chart">
      <div class="chart-topbar">
        <div class="asset-badge">
          <span class="asset-emblem">{hero_emblem}</span>
          <div class="asset-id">
            <div class="asset-ticker-row"><span class="asset-ticker">{hero_code}</span><span class="muted small">{hero_sym}</span></div>
            <span class="asset-sub">{hero_sub}</span>
          </div>
        </div>
        <div class="chart-toolbar-right">
          {index_switch}
          <span class="rangepills">{range_pills}</span>
          <a class="btn-pill" href="/stock/{hero_open_t}?market={}&amp;lang={lang_s}">Open {hero_open_t} →</a>
        </div>
      </div>
      <div class="chart-price-bar">
        <div class="price-cluster">
          <span class="price-big">{hero_price}</span>
          <span class="price-ccy">PTS</span>
          <span class="delta {hero_dcls}">{hero_chg_html}</span>
          <div class="ohlc-strip">{ohlc_html}</div>
        </div>
        <span class="small muted">{chart_caption}</span>
      </div>
      {idx_chart}
    </section>

    <div class="bento-split">
      <section class="panel">
        <div class="panel-head">
          <h2 class="panel-title">Activity Heatmap</h2>
          <span class="xs muted">{hero_code} daily intensity</span>
        </div>
        {idx_heatmap}
      </section>
      <section class="panel">
        <div class="panel-head">
          <h2 class="panel-title">Market Breadth</h2>
          <span class="xs muted">Liquid {idx_key} ({tot_int})</span>
        </div>
        {breadth_cols}
        {breadth_svg}
        <div class="card-foot-bar">
          <span>Up <strong>{up_cnt}</strong> · Down <strong>{dn_cnt}</strong></span>
          <a class="card-foot-link" href="#movers">{see_all} →</a>
        </div>
      </section>
    </div>

    <section class="panel flush" id="movers" aria-label="Liquid stocks">
      <div class="panel-head pad">
        <h2 class="panel-title">{movers_title}</h2>
        <a class="btn-pill" href="/comps?{hero_comps_qs}&amp;lang={lang_s}">{open_comps} →</a>
      </div>
      <div class="table-wrap">
        <table>
          <thead><tr><th>Company</th><th class="num">Price ({hero_ccy})</th><th class="num">Day %</th><th>Trend (1Y)</th></tr></thead>
          <tbody>{movers_html}</tbody>
        </table>
      </div>
    </section>

    <div class="tryrow">
      <span>{try_text}</span>
      <a class="ticker" href="/stock/BBCA?market=IDX&amp;lang={lang_s}">BBCA</a>
      <a class="ticker" href="/stock/ICBP?market=IDX&amp;lang={lang_s}">ICBP</a>
      <a class="ticker" href="/stock/NVDA?market=US&amp;lang={lang_s}">NVDA</a>
      <a class="ticker" href="/stock/MSFT?market=US&amp;lang={lang_s}">MSFT</a>
      <a class="ticker" href="/stock/AAPL?market=US&amp;lang={lang_s}">AAPL</a>
      <a class="ticker" href="/stock/JPM?market=US&amp;lang={lang_s}">JPM</a>
    </div>
  </div>

  <div class="col-stack">
    <section class="panel" id="watchlist">
      <div class="panel-head">
        <div class="panel-head-left">
          <h2 class="panel-title">{watch_title}</h2>
          <a class="btn-pill" href="/comps?{hero_comps_qs}&amp;lang={lang_s}">{open_comps}</a>
        </div>
        <a class="xs muted" href="/stock/{hero_open_t}?market={}&amp;lang={lang_s}">Workspace</a>
      </div>
      <div class="kpi-trio">
        <div class="kpi-cell">
          <span class="kpi-label">IHSG</span>
          <span class="kpi-val">{ihsg_price}</span>
          <span class="kpi-sub">{ihsg_chg_html}</span>
        </div>
        <div class="kpi-cell">
          <span class="kpi-label">NYSE</span>
          <span class="kpi-val">{nyse_price}</span>
          <span class="kpi-sub">{nyse_chg_html}</span>
        </div>
        <div class="kpi-cell">
          <span class="kpi-label">S&amp;P 500</span>
          <span class="kpi-val">{sp_price}</span>
          <span class="kpi-sub">{sp_chg_html}</span>
        </div>
      </div>
      <div class="waffle-wrap">{waffle_svg}{waffle_legend}</div>
      <div class="wl-search-wrap ac-wrap">
        <svg class="search-ico" width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true"><circle cx="11" cy="11" r="7"/><path d="M21 21l-4.35-4.35"/></svg>
        <input id="wlSearchInput" data-wl-mode="rows" type="search" placeholder="Add stock to watchlist (IDX or US)..." autocomplete="off" aria-label="Add stock to watchlist">
        <div id="wlAcMenu" class="ac-menu" role="listbox" aria-label="Watchlist search suggestions"></div>
      </div>
      <div id="watchlistItems" style="margin-top:10px;padding-top:8px;border-top:1px solid var(--border)">{watch_rows}</div>
    </section>

    <section class="panel">
      <div class="panel-head">
        <h2 class="panel-title">{tiles_title}</h2>
        <a class="xs muted" href="#movers">{see_all}</a>
      </div>
      <div class="tiles">{tiles_html}</div>
    </section>

    <section class="panel qa-panel" id="ai-assistant">
      <div class="panel-head">
        <h2 class="panel-title">
          <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true"><rect x="4" y="5" width="16" height="13" rx="2"/><path d="M9 11h.01M15 11h.01M8 21h8M12 18v3"/></svg>
          {sum_title}
        </h2>
        <a class="xs muted" href="/settings?lang={lang_s}">{settings_link}</a>
      </div>
      <div class="qa-feed">
        <div class="qa-msg qa-msg-bot"><p>{sum_text}</p><span class="qa-meta">Local-first · Deterministic + BYOK · {filings_loaded} filings cached</span></div>
      </div>
      <div class="actions" style="margin-top:4px;margin-bottom:8px">
        <a class="btn btn-primary btn-sm" href="/stock/{hero_open_t}?market={}&amp;lang={lang_s}">Open {hero_open_t} Workspace</a>
        <a class="btn btn-sm" href="/comps?{hero_comps_qs}&amp;lang={lang_s}">{open_comps}</a>
      </div>
      <div style="border-top:1px solid var(--border);padding-top:6px">
        <a class="linkrow" href="https://ihsg.midoriresearch.com/" target="_blank" rel="noopener"><span>Midori IHSG terminal</span><span class="muted xs">Snapshot</span></a>
        <a class="linkrow" href="https://teknikal.id/stocks" target="_blank" rel="noopener"><span>Teknikal.id stocks</span><span class="muted xs">Technicals</span></a>
        <a class="linkrow" href="https://www.google.com/finance/quote/BBCA:IDX" target="_blank" rel="noopener"><span>Google Finance</span><span class="muted xs">Quotes</span></a>
      </div>
    </section>
  </div>
</div>"##,
        active_market.as_str(),
        active_market.as_str(),
        active_market.as_str(),
        hero_dcls = delta_class(hero_chg),
        hero_chg_html = pct_arrow_html(hero_chg),
        ihsg_chg_html = pct_arrow_html(ihsg_chg),
        nyse_chg_html = pct_arrow_html(nyse_chg),
        sp_chg_html = pct_arrow_html(sp_chg),
        tot_int = up_cnt + dn_cnt + fl_cnt,
    );
    Html(page_with_settings(
        "Market",
        lang,
        Some(&settings_now),
        &body,
    ))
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

struct FilingQaContext<'a> {
    info: &'a TickerInfo,
    quote: Option<&'a PriceQuote>,
    consensus: Option<&'a Consensus>,
    statements: &'a [FinancialStatement],
    lr: &'a Ratios,
    flags: &'a [Flag],
    peer_median: &'a PeerRow,
    claims: &'a [ClaimCheck],
    esg_issues: &'a [EsgIssue],
    tech: &'a Technicals,
    mda_text: &'a str,
    risk_text: &'a str,
    sustainability_text: &'a str,
    filing_brief: Option<&'a crate::db::FilingBrief>,
    fts_chunks: &'a [crate::db::DocChunk],
}

fn chunk_cite_label(ch: &crate::db::DocChunk) -> String {
    let kind_lbl = match ch.doc_kind.as_str() {
        "esg" => "ESG",
        "annual" => "Annual",
        "financial" => "Financials",
        _ => "Filing",
    };
    if ch.page > 0 {
        format!("{kind_lbl} p.{}", ch.page)
    } else {
        kind_lbl.to_string()
    }
}

/// Instant 0ms peer median computed strictly from in-memory cached Yahoo consensus (no network I/O).
fn instant_peer_median(info: &TickerInfo, db: &Db) -> PeerRow {
    let mut rows: Vec<PeerRow> = Vec::new();
    let peer_list: Vec<String> = if !info.peers.is_empty() {
        info.peers.clone()
    } else {
        crate::tickers::sector_peers(&info.sector, info.market, &info.ticker)
    };
    for p in peer_list.iter().take(5) {
        let pinfo = lookup(p, Some(info.market))
            .or_else(|| lookup(p, None))
            .unwrap_or_else(|| crate::tickers::generic(p, info.market));
        let cons = crate::yahoo::peek_consensus_cached(&pinfo.yahoo_symbol);
        let mut roe = cons.as_ref().and_then(|c| c.roe);
        let mut net_margin = cons.as_ref().and_then(|c| c.profit_margin);
        let mut growth = cons.as_ref().and_then(|c| c.revenue_growth);
        if roe.is_none() || net_margin.is_none() {
            if let Ok(stmts) = db.get_statements(&pinfo.ticker, info.market) {
                if let Some(last) = stmts.last() {
                    let prev = stmts.get(stmts.len().saturating_sub(2));
                    let r = crate::ratios::compute(last, prev);
                    roe = roe.or(r.roe);
                    net_margin = net_margin.or(r.net_margin);
                    growth = growth.or(r.revenue_growth);
                }
            }
        }
        rows.push(PeerRow {
            ticker: pinfo.ticker,
            name: pinfo.name,
            pe: cons.as_ref().and_then(|c| c.trailing_pe.or(c.forward_pe)),
            pbv: cons.as_ref().and_then(|c| c.pbv),
            ev_ebitda: cons.as_ref().and_then(|c| c.ev_ebitda),
            dividend_yield: cons.as_ref().and_then(|c| c.dividend_yield),
            roe,
            net_margin,
            revenue_growth: growth,
            ..Default::default()
        });
    }
    crate::analysis::median_row(&rows)
}

/// Find the latest real local PDF per kind (`financial`, `annual`, `esg`) on disk for a ticker.
async fn find_latest_local_pdfs(ticker: &str) -> HashMap<&'static str, std::path::PathBuf> {
    let mut all_pdfs: Vec<std::path::PathBuf> = Vec::new();
    let root = crate::paths::data_root();
    for dir_s in [
        root.join("raw").join(ticker),
        root.join("uploads").join(ticker),
    ] {
        if let Ok(mut rd) = tokio::fs::read_dir(&dir_s).await {
            while let Ok(Some(e)) = rd.next_entry().await {
                let p = e.path();
                let is_pdf = p
                    .extension()
                    .and_then(|x| x.to_str())
                    .map(|x| x.eq_ignore_ascii_case("pdf"))
                    .unwrap_or(false);
                if !is_pdf {
                    continue;
                }
                let fl = p
                    .file_name()
                    .map(|n| n.to_string_lossy().to_lowercase())
                    .unwrap_or_default();
                if fl.ends_with(".part.pdf") || fl.ends_with(".raw.pdf") {
                    continue;
                }
                if e.metadata().await.map(|m| m.len()).unwrap_or(0) < 1024 {
                    continue;
                }
                all_pdfs.push(p);
            }
        }
    }
    all_pdfs.sort();
    all_pdfs.reverse(); // newest year / filename first
    let mut picked: HashMap<&'static str, std::path::PathBuf> = HashMap::new();
    // Prefer year-tagged financial PDF (e.g. TSM_financial_2025.pdf) over generic alias
    if let Some(p) = all_pdfs
        .iter()
        .find(|p| {
            let nl = p
                .file_name()
                .map(|n| n.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            nl.contains("_financial_20") || nl.contains("financial_20")
        })
        .or_else(|| {
            all_pdfs.iter().find(|p| {
                let nl = p
                    .file_name()
                    .map(|n| n.to_string_lossy().to_lowercase())
                    .unwrap_or_default();
                nl.contains("_financial") || nl.contains("financial_") || nl.contains("keuangan")
            })
        })
    {
        picked.insert("financial", p.clone());
    }
    if let Some(p) = all_pdfs.iter().find(|p| {
        let nl = p
            .file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        nl.contains("_annual") || nl.contains("annual_") || nl.contains("tahunan")
    }) {
        picked.insert("annual", p.clone());
    }
    if let Some(p) = all_pdfs.iter().find(|p| {
        let nl = p
            .file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        nl.contains("_esg")
            || nl.contains("esg_")
            || nl.contains("sustain")
            || nl.contains("keberlanjutan")
    }) {
        picked.insert("esg", p.clone());
    }
    picked
}

fn filing_source_hash(
    pdfs: &HashMap<&'static str, std::path::PathBuf>,
    statements: &[FinancialStatement],
    sections: &HashMap<String, String>,
) -> String {
    use sha2::Digest;
    let mut h = sha2::Sha256::new();
    h.update(b"filing_intel_v1:");
    for k in ["financial", "annual", "esg"] {
        if let Some(p) = pdfs.get(k) {
            h.update(k.as_bytes());
            h.update(p.to_string_lossy().as_bytes());
            if let Ok(md) = std::fs::metadata(p) {
                h.update(md.len().to_le_bytes());
                if let Ok(mt) = md.modified() {
                    if let Ok(dur) = mt.duration_since(std::time::UNIX_EPOCH) {
                        h.update(dur.as_secs().to_le_bytes());
                    }
                }
            }
        }
    }
    h.update((statements.len() as u64).to_le_bytes());
    if let Some(ls) = statements.last() {
        h.update(ls.fiscal_year.to_le_bytes());
        h.update(ls.revenue.unwrap_or(0.0).to_bits().to_le_bytes());
    }
    for k in ["mda", "risk", "sustainability"] {
        let len = sections.get(k).map(|s| s.len() as u64).unwrap_or(0);
        h.update(k.as_bytes());
        h.update(len.to_le_bytes());
    }
    hex::encode(&h.finalize()[..12])
}

fn chunk_plain_section(doc_kind: &str, section: &str, text: &str) -> Vec<crate::db::DocChunk> {
    let clean: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if clean.len() < 80 {
        return Vec::new();
    }
    let chars: Vec<char> = clean.chars().collect();
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos < chars.len() && out.len() < 40 {
        let end = (pos + 760).min(chars.len());
        let seg: String = chars[pos..end].iter().collect();
        out.push(crate::db::DocChunk {
            doc_kind: doc_kind.to_string(),
            page: 0,
            section: section.to_string(),
            text: seg.trim().to_string(),
        });
        if end == chars.len() {
            break;
        }
        pos = end.saturating_sub(60);
    }
    out
}

/// Stage 1 Hybrid Pre-Analyzer (Option B):
/// 1) Runs fast PyMuPDF extraction on all downloaded/uploaded official PDFs (~1-2s each)
/// 2) Indexes clean page-cited chunks into SQLite FTS5 (`doc_chunks_fts`)
/// 3) Builds & caches a structured `local_brief` in `filing_briefs`
/// 4) If an AI API key is configured, spawns a non-blocking 1-time LLM distillation pass
///    to cache an institutional `ai_brief` in SQLite for ultra-fast future chat turns.
async fn index_and_distill_filings(
    db: Db,
    settings: Settings,
    ticker: String,
    market: Market,
    name: String,
    sector: String,
) {
    use std::collections::HashSet;
    use std::sync::{Mutex, OnceLock};
    static IN_FLIGHT: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    let flight_key = format!("{}#{}", ticker.to_uppercase(), market.as_str());
    {
        let set = IN_FLIGHT.get_or_init(|| Mutex::new(HashSet::new()));
        let Ok(mut guard) = set.lock() else { return };
        if !guard.insert(flight_key.clone()) {
            return; // already indexing this ticker
        }
    }
    struct Guard(String);
    impl Drop for Guard {
        fn drop(&mut self) {
            if let Some(set) = IN_FLIGHT.get() {
                if let Ok(mut g) = set.lock() {
                    g.remove(&self.0);
                }
            }
        }
    }
    let _guard = Guard(flight_key);

    let t = ticker.trim().to_uppercase();
    let pdfs = find_latest_local_pdfs(&t).await;
    let statements = db.get_statements(&t, market).unwrap_or_default();
    let mut sections = db.get_sections(&t, market).unwrap_or_default();

    if pdfs.is_empty() && statements.is_empty() && sections.is_empty() {
        return;
    }

    let src_hash = filing_source_hash(&pdfs, &statements, &sections);
    let existing = db.get_filing_brief(&t, market).ok().flatten();
    let chunk_cnt = db.count_doc_chunks(&t, market).unwrap_or(0);

    if let Some(ref ex) = existing {
        if ex.source_hash == src_hash && chunk_cnt > 0 && !ex.local_brief.trim().is_empty() {
            // Already indexed for current PDFs — only run 1-time AI distillation if key is set & ai_brief missing
            if settings.has_key() && ex.ai_brief.trim().is_empty() {
                let db_bg = db.clone();
                let st_bg = settings.clone();
                let t_bg = t.clone();
                let name_bg = name.clone();
                let lb_bg = ex.local_brief.clone();
                let hash_bg = src_hash.clone();
                tokio::spawn(async move {
                    if let Ok((ai_b, model)) =
                        crate::llm::distill_filing_brief(&st_bg, &t_bg, &name_bg, &lb_bg).await
                    {
                        let _ = db_bg.upsert_ai_brief(&t_bg, market, &hash_bg, &ai_b, &model);
                    }
                });
            }
            return;
        }
    }

    let mut hl_drivers: Vec<String> = Vec::new();
    let mut hl_risks: Vec<String> = Vec::new();
    let mut hl_esg: Vec<String> = Vec::new();
    let mut hl_gov: Vec<String> = Vec::new();

    // Extract chunks & highlights in parallel across available PDFs (financial, annual, esg)
    let mut futs = Vec::new();
    for kind in ["financial", "annual", "esg"] {
        if let Some(path) = pdfs.get(kind).cloned() {
            futs.push(async move {
                let res = crate::pdf_worker::extract_pdf_intel(&path, kind).await;
                (kind, res)
            });
        }
    }
    let extracted = futures_util::future::join_all(futs).await;
    for (kind, res) in extracted {
        let Ok(intel) = res else { continue };
        let cite_prefix = match kind {
            "esg" => "ESG",
            "annual" => "Annual",
            "financial" => "Financials",
            _ => "Filing",
        };
        if !intel.chunks.is_empty() {
            let db_chunks: Vec<crate::db::DocChunk> = intel
                .chunks
                .into_iter()
                .map(|c| crate::db::DocChunk {
                    doc_kind: kind.to_string(),
                    page: c.page,
                    section: c.section,
                    text: c.text,
                })
                .collect();
            let _ = db.replace_doc_chunks(&t, market, kind, &db_chunks);
        }
        // Backfill richer section text if extracted PDF has longer content
        for sec_k in ["mda", "risk", "sustainability", "governance"] {
            if let Some(txt) = intel.sections.get(sec_k) {
                let cur_len = sections.get(sec_k).map(|s| s.len()).unwrap_or(0);
                if txt.len() > cur_len && txt.len() >= 200 {
                    let _ = db.upsert_section(&t, market, sec_k, txt);
                    sections.insert(sec_k.to_string(), txt.clone());
                }
            }
        }
        let tag_line = |raw: &str| -> String {
            if let Some(rest) = raw.strip_prefix("[p.") {
                format!("[{cite_prefix} p.{rest}")
            } else {
                format!("[{cite_prefix}] {raw}")
            }
        };
        if let Some(v) = intel.highlights.get("drivers") {
            for s in v.iter().take(4) {
                hl_drivers.push(tag_line(s));
            }
        }
        if let Some(v) = intel.highlights.get("risks") {
            for s in v.iter().take(4) {
                hl_risks.push(tag_line(s));
            }
        }
        if let Some(v) = intel.highlights.get("esg") {
            for s in v.iter().take(4) {
                hl_esg.push(tag_line(s));
            }
        }
        if let Some(v) = intel.highlights.get("governance") {
            for s in v.iter().take(3) {
                hl_gov.push(tag_line(s));
            }
        }
    }

    // If no PDFs were on disk yet, index any DB sections into FTS5 so search still works in <5ms
    if pdfs.is_empty() {
        for (sec_k, doc_k) in [
            ("mda", "annual"),
            ("risk", "annual"),
            ("sustainability", "esg"),
        ] {
            if let Some(txt) = sections.get(sec_k) {
                let chs = chunk_plain_section(doc_k, sec_k, txt);
                if !chs.is_empty() {
                    let _ = db.replace_doc_chunks(&t, market, doc_k, &chs);
                }
            }
        }
    }

    // Build compact, high-signal structured Local Filing Brief
    let mut brief = String::new();
    let ratios_all = crate::ratios::compute_all(&statements);
    let lr = ratios_all.last().cloned().unwrap_or_default();
    if let Some(ls) = statements.last() {
        let prev = statements.get(statements.len().saturating_sub(2));
        let fl = crate::ratios::flags(ls, &lr, prev);
        let fcf = match (ls.cfo, ls.capex) {
            (Some(c), Some(k)) => Some(c - k.abs()),
            (Some(c), None) => Some(c),
            _ => None,
        };
        brief.push_str(&format!(
            "## Financial Baseline [Statements]\n- FY{} ({}): Revenue {} | Gross Margin {} | Op Margin {} | Net Income {} (Net Margin {})\n- Balance Sheet & Cash Flow: Assets {} | Equity {} | Cash {} | Debt {} | CFO {} | FCF {} | ROE {} | Debt/Equity {}\n",
            ls.fiscal_year,
            ls.currency,
            fmt_money(ls.revenue.or(ls.interest_income), &ls.currency),
            fmt_pct(lr.gross_margin),
            fmt_pct(lr.operating_margin),
            fmt_money(ls.net_income, &ls.currency),
            fmt_pct(lr.net_margin),
            fmt_money(ls.total_assets, &ls.currency),
            fmt_money(ls.total_equity, &ls.currency),
            fmt_money(ls.cash, &ls.currency),
            fmt_money(ls.total_debt, &ls.currency),
            fmt_money(ls.cfo, &ls.currency),
            fmt_money(fcf, &ls.currency),
            fmt_pct(lr.roe),
            fmt_num(lr.debt_to_equity, 2),
        ));
        if statements.len() >= 2 {
            let first = &statements[0];
            brief.push_str(&format!(
                "- Multi-Year Span: {} fiscal years (FY{}–FY{})\n",
                statements.len(),
                first.fiscal_year,
                ls.fiscal_year
            ));
        }
        if !fl.is_empty() {
            let fs: Vec<String> = fl
                .iter()
                .take(4)
                .map(|f| format!("[{}] {}", f.severity.to_uppercase(), f.message_en))
                .collect();
            brief.push_str(&format!(
                "- Accounting & Quality Flags: {}\n",
                fs.join("; ")
            ));
        }
    }
    if !hl_drivers.is_empty() {
        brief.push_str("\n## Key Business Drivers & MD&A\n");
        for line in hl_drivers.iter().take(6) {
            brief.push_str(&format!("- {line}\n"));
        }
    }
    if !hl_risks.is_empty() {
        brief.push_str("\n## Key Risk Factors\n");
        for line in hl_risks.iter().take(6) {
            brief.push_str(&format!("- {line}\n"));
        }
    }
    let esg_scan = crate::esg::scan_esg(
        &sector,
        &[
            sections
                .get("sustainability")
                .map(|s| s.as_str())
                .unwrap_or(""),
            sections.get("mda").map(|s| s.as_str()).unwrap_or(""),
            sections.get("risk").map(|s| s.as_str()).unwrap_or(""),
        ],
    );
    if !hl_esg.is_empty() || !esg_scan.is_empty() {
        brief.push_str("\n## Sustainability & ESG Highlights\n");
        for line in hl_esg.iter().take(6) {
            brief.push_str(&format!("- {line}\n"));
        }
        for e in esg_scan.iter().take(4) {
            brief.push_str(&format!(
                "- [ESG {} · {}] {}: {}\n",
                e.dimension,
                e.traffic.to_uppercase(),
                e.issue,
                e.transmission
            ));
        }
    }
    if !hl_gov.is_empty() {
        brief.push_str("\n## Corporate Governance\n");
        for line in hl_gov.iter().take(4) {
            brief.push_str(&format!("- {line}\n"));
        }
    }

    let local_brief: String = brief.trim().chars().take(5500).collect();
    if !local_brief.is_empty() {
        let _ = db.upsert_local_brief(&t, market, &src_hash, &local_brief);
        // Hybrid Option B: 1-time non-blocking LLM distillation pass if user configured an API key
        if settings.has_key() {
            let db_bg = db.clone();
            let st_bg = settings.clone();
            let t_bg = t.clone();
            let name_bg = name.clone();
            let lb_bg = local_brief.clone();
            let hash_bg = src_hash.clone();
            tokio::spawn(async move {
                if let Ok((ai_b, model)) =
                    crate::llm::distill_filing_brief(&st_bg, &t_bg, &name_bg, &lb_bg).await
                {
                    let _ = db_bg.upsert_ai_brief(&t_bg, market, &hash_bg, &ai_b, &model);
                }
            });
        }
    }
}

fn filing_layers_badge(ctx: &FilingQaContext<'_>) -> String {
    let mut parts: Vec<&str> = Vec::new();
    if !ctx.statements.is_empty() {
        parts.push("L1 Financials");
    }
    if !ctx.mda_text.trim().is_empty() || !ctx.risk_text.trim().is_empty() {
        parts.push("L2 Annual/10-K");
    }
    if !ctx.sustainability_text.trim().is_empty() || !ctx.esg_issues.is_empty() {
        parts.push("L3 ESG");
    }
    if parts.is_empty() {
        "Market snapshot".to_string()
    } else {
        parts.join(" + ")
    }
}

/// Retrieve the top relevant text excerpts from loaded Layer 2 (MD&A, Risk Factors) and
/// Layer 3 (Sustainability Report) disclosures for a given question.
fn retrieve_filing_passages(
    question: &str,
    mda_text: &str,
    risk_text: &str,
    sustainability_text: &str,
    max_chunks: usize,
) -> Vec<(&'static str, String)> {
    const STOP: &[&str] = &[
        "what",
        "when",
        "where",
        "which",
        "about",
        "there",
        "their",
        "these",
        "those",
        "would",
        "could",
        "should",
        "company",
        "stock",
        "share",
        "shares",
        "does",
        "have",
        "from",
        "with",
        "this",
        "that",
        "into",
        "they",
        "them",
        "been",
        "were",
        "will",
        "your",
        "show",
        "give",
        "tell",
        "please",
        "explain",
        "summary",
        "summarize",
        "current",
        "situation",
        "yang",
        "dengan",
        "untuk",
        "dari",
        "pada",
        "adalah",
        "tentang",
        "saham",
        "perusahaan",
    ];
    let ql = question.to_lowercase();
    let tokens: Vec<String> = ql
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() >= 3 && !STOP.contains(w))
        .map(|s| s.to_string())
        .collect();

    let wants_risk = [
        "risk", "threat", "headwind", "export", "china", "tariff", "litig", "regul", "cyber",
        "supply", "risiko", "ancaman",
    ]
    .iter()
    .any(|k| ql.contains(k));
    let wants_esg = [
        "esg",
        "sustain",
        "climate",
        "carbon",
        "emission",
        "ghg",
        "board",
        "govern",
        "social",
        "labor",
        "safety",
        "water",
        "keberlanjutan",
        "emisi",
    ]
    .iter()
    .any(|k| ql.contains(k));
    let wants_mda = [
        "mda",
        "md&a",
        "annual",
        "10-k",
        "10k",
        "driver",
        "outlook",
        "guidance",
        "strategy",
        "margin",
        "revenue",
        "growth",
        "segment",
        "loan",
        "deposit",
        "claim",
        "management",
        "laporan tahunan",
    ]
    .iter()
    .any(|k| ql.contains(k));

    let sources: [(&'static str, &str, i32); 3] = [
        (
            "Annual Report MD&A",
            mda_text,
            if wants_mda { 6 } else { 1 },
        ),
        ("Risk Factors", risk_text, if wants_risk { 7 } else { 1 }),
        (
            "Sustainability Report",
            sustainability_text,
            if wants_esg { 7 } else { 1 },
        ),
    ];

    let mut scored: Vec<(i32, &'static str, String)> = Vec::new();
    for (src_label, raw, base_boost) in sources {
        let trimmed = raw.trim();
        if trimmed.len() < 40 {
            continue;
        }
        let flat: String = trimmed
            .chars()
            .take(24000)
            .collect::<String>()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let words: Vec<&str> = flat.split(' ').collect();
        let mut i = 0usize;
        while i < words.len() {
            let end = (i + 58).min(words.len());
            let chunk = words[i..end].join(" ");
            let cl = chunk.to_lowercase();
            let mut sc: i32 = base_boost;
            for tok in &tokens {
                if cl.contains(tok.as_str()) {
                    sc += 12;
                }
            }
            if chunk.chars().any(|c| c.is_ascii_digit()) {
                sc += 2;
            }
            if chunk.contains('%')
                || chunk.contains('$')
                || cl.contains("billion")
                || cl.contains("trillion")
                || cl.contains("triliun")
            {
                sc += 3;
            }
            if sc > base_boost || (tokens.is_empty() && i == 0) {
                let clean_snip: String = chunk.chars().take(340).collect();
                scored.push((sc, src_label, clean_snip));
            }
            i += 44; // slight overlap so sentences aren't sliced awkwardly
        }
    }
    scored.sort_by_key(|a| std::cmp::Reverse(a.0));
    let mut out: Vec<(&'static str, String)> = Vec::new();
    for (_, src, snip) in scored {
        if out.len() >= max_chunks {
            break;
        }
        // Avoid near-duplicate snippets
        let prefix: String = snip.chars().take(48).collect();
        if !out.iter().any(|(_, prev)| prev.starts_with(&prefix)) {
            out.push((src, snip));
        }
    }
    out
}

fn build_filing_llm_prompt(ctx: &FilingQaContext<'_>, question: &str) -> String {
    let latest_s = ctx.statements.last();
    let price_s = ctx
        .quote
        .and_then(|q| q.price)
        .map(|p| format!("{p:.2}"))
        .unwrap_or_else(|| "n/a".into());
    let roe_v = ctx.lr.roe.or_else(|| ctx.consensus.and_then(|c| c.roe));
    let nm_v = ctx
        .lr
        .net_margin
        .or_else(|| ctx.consensus.and_then(|c| c.profit_margin));
    let gr_v = ctx
        .lr
        .revenue_growth
        .or_else(|| ctx.consensus.and_then(|c| c.revenue_growth));
    let mut prompt = format!(
        "Question about {} ({}, sector {}): {}\n\n[Layer 1 — Verified Financial Figures]\n- Price: {} (day {}) | RSI(14): {}\n- Multiples: P/E {} (peer median {}) | PBV {} (peer median {}) | EV/EBITDA {} | Div Yield {}\n- Profitability & Growth: Gross Margin {} | Op Margin {} | Net Margin {} | ROE {} | ROIC {} | Rev Growth {}\n- Balance Sheet & Cash Flow: Current Ratio {} | Debt/Equity {} | Net Debt/EBITDA {} | CFO/NI {}",
        ctx.info.ticker,
        ctx.info.name,
        ctx.info.sector,
        question,
        price_s,
        fmt_pct(ctx.quote.and_then(|q| q.change_pct)),
        fmt_num(ctx.tech.rsi14, 0),
        fmt_num(ctx.consensus.and_then(|c| c.trailing_pe.or(c.forward_pe)), 2),
        fmt_num(ctx.peer_median.pe, 2),
        fmt_num(ctx.consensus.and_then(|c| c.pbv), 2),
        fmt_num(ctx.peer_median.pbv, 2),
        fmt_num(ctx.consensus.and_then(|c| c.ev_ebitda), 2),
        fmt_pct(ctx.consensus.and_then(|c| c.dividend_yield)),
        fmt_pct(ctx.lr.gross_margin),
        fmt_pct(ctx.lr.operating_margin),
        fmt_pct(nm_v),
        fmt_pct(roe_v),
        fmt_pct(ctx.lr.roic),
        fmt_pct(gr_v),
        fmt_num(ctx.lr.current_ratio, 2),
        fmt_num(ctx.lr.debt_to_equity, 2),
        fmt_num(ctx.lr.net_debt_ebitda, 2),
        fmt_num(ctx.lr.cash_conversion, 2),
    );
    if let Some(ls) = latest_s {
        prompt.push_str(&format!(
            "\n- Latest Audited FY{} ({}): Revenue {} | Net Income {} | Total Assets {} | Total Equity {} | Cash {} | Debt {} | CFO {}",
            ls.fiscal_year,
            ls.currency,
            fmt_money(ls.revenue.or(ls.interest_income), &ls.currency),
            fmt_money(ls.net_income, &ls.currency),
            fmt_money(ls.total_assets, &ls.currency),
            fmt_money(ls.total_equity, &ls.currency),
            fmt_money(ls.cash, &ls.currency),
            fmt_money(ls.total_debt, &ls.currency),
            fmt_money(ls.cfo, &ls.currency),
        ));
    }
    if !ctx.flags.is_empty() {
        prompt.push_str("\n- Quality Flags: ");
        let fl_s: Vec<String> = ctx
            .flags
            .iter()
            .take(5)
            .map(|f| format!("[{}] {}", f.severity.to_uppercase(), f.message_en))
            .collect();
        prompt.push_str(&fl_s.join("; "));
    }
    // Pre-Analyzed Filing Intelligence Brief (Hybrid AI brief preferred, else Local structured brief)
    if let Some(brief) = ctx.filing_brief {
        if !brief.ai_brief.trim().is_empty() {
            prompt.push_str("\n\n[Pre-Analyzed Filing Intelligence Brief (Hybrid Distilled)]\n");
            prompt.push_str(&brief.ai_brief.chars().take(3400).collect::<String>());
            prompt.push('\n');
        } else if !brief.local_brief.trim().is_empty() {
            prompt
                .push_str("\n\n[Pre-Analyzed Filing Intelligence Brief (Page-Cited Highlights)]\n");
            prompt.push_str(&brief.local_brief.chars().take(3400).collect::<String>());
            prompt.push('\n');
        }
    } else {
        if !ctx.claims.is_empty() {
            prompt.push_str("\n\n[Layer 2 — Checked Management Claims from Annual Report]\n");
            for c in ctx.claims.iter().take(4) {
                prompt.push_str(&format!(
                    "- [{}] {} ({})\n",
                    c.status.to_uppercase(),
                    c.claim,
                    c.note
                ));
            }
        }
        if !ctx.esg_issues.is_empty() {
            prompt.push_str("\n[Layer 3 — Material ESG Stress-Test Issues]\n");
            for e in ctx.esg_issues.iter().take(5) {
                prompt.push_str(&format!(
                    "- [{} {}] {}: {} (Evidence: {})\n",
                    e.dimension,
                    e.traffic.to_uppercase(),
                    e.issue,
                    e.transmission,
                    e.evidence.chars().take(120).collect::<String>()
                ));
            }
        }
    }

    // Exact BM25-ranked FTS5 passages from the full PDFs (deep-dive grounding with page numbers)
    if !ctx.fts_chunks.is_empty() {
        prompt.push_str("\n[Exact Matched Passages from Indexed Filings (FTS5)]\n");
        for ch in ctx.fts_chunks.iter().take(3) {
            let cite = chunk_cite_label(ch);
            let body: String = ch.text.chars().take(520).collect();
            prompt.push_str(&format!("- [{cite}] \"{body}\"\n"));
        }
    } else {
        let passages = retrieve_filing_passages(
            question,
            ctx.mda_text,
            ctx.risk_text,
            ctx.sustainability_text,
            3,
        );
        if !passages.is_empty() {
            prompt.push_str("\n[Relevant Excerpts from Loaded Filings]\n");
            for (src, snip) in passages {
                prompt.push_str(&format!("- [{}] \"{}...\"\n", src, snip));
            }
        }
    }
    prompt
}

fn deterministic_qa_grounded(ctx: &FilingQaContext<'_>, question: &str) -> String {
    let q = question.to_lowercase();
    let info = ctx.info;
    let ticker = &info.ticker;
    let peer_pe = ctx
        .peer_median
        .pe
        .map(|x| format!("{x:.1}x"))
        .unwrap_or_else(|| "n/a".into());
    if info.is_private {
        let note = info.private_note.as_deref().unwrap_or(
            "Privately held company without public exchange pricing or SEC 10-K filings.",
        );
        return format!(
            "**{} ({})** is a **private / pre-IPO** company. {}\n\n- Public peer set: **{}**\n- Peer-median P/E: **{}** · PBV **{}** · ROE **{}**\n\nNot investment advice.",
            info.ticker,
            info.name,
            note,
            info.peers.join(", "),
            peer_pe,
            fmt_num(ctx.peer_median.pbv, 2),
            fmt_pct(ctx.peer_median.roe),
        );
    }
    let price_s = ctx
        .quote
        .and_then(|x| x.price)
        .map(|p| fmt_commas(p, 2))
        .unwrap_or_else(|| "n/a".into());
    let pe_s = ctx
        .consensus
        .and_then(|c| c.trailing_pe.or(c.forward_pe))
        .map(|x| format!("{x:.1}x"))
        .unwrap_or_else(|| "n/a".into());
    let roe_v = ctx.lr.roe.or_else(|| ctx.consensus.and_then(|c| c.roe));
    let nm_v = ctx
        .lr
        .net_margin
        .or_else(|| ctx.consensus.and_then(|c| c.profit_margin));
    let gr_v = ctx
        .lr
        .revenue_growth
        .or_else(|| ctx.consensus.and_then(|c| c.revenue_growth));

    // 1) Filing Risks & Risk Factors
    if [
        "risk", "threat", "headwind", "danger", "export", "china", "tariff", "litig", "regul",
        "cyber", "supply", "risiko", "ancaman",
    ]
    .iter()
    .any(|k| q.contains(k))
    {
        let mut out = format!("**{ticker} — Key Risks from Loaded Filings & Stress Tests:**\n");
        let fts_risk: Vec<&crate::db::DocChunk> = ctx
            .fts_chunks
            .iter()
            .filter(|c| c.section == "risk" || c.doc_kind == "annual" || c.doc_kind == "esg")
            .take(2)
            .collect();
        if !fts_risk.is_empty() {
            for ch in fts_risk {
                let cite = chunk_cite_label(ch);
                let snip: String = ch.text.chars().take(280).collect();
                out.push_str(&format!("- **[{cite}]** \"{}…\"\n", snip.trim()));
            }
        } else {
            let risk_passages =
                retrieve_filing_passages(question, "", ctx.risk_text, ctx.sustainability_text, 2);
            if !risk_passages.is_empty() {
                for (src, snip) in risk_passages {
                    out.push_str(&format!("- **[{}]** \"{}…\"\n", src, snip));
                }
            } else if !ctx.risk_text.trim().is_empty() {
                let lead: String = ctx
                    .risk_text
                    .split_whitespace()
                    .take(48)
                    .collect::<Vec<_>>()
                    .join(" ");
                out.push_str(&format!("- **[Risk Factors]** \"{}…\"\n", lead));
            } else {
                out.push_str("- **Annual Report Risk Factors** not loaded yet — click **Auto-download filings** or upload the Annual Report PDF.\n");
            }
        }
        let esg_hi: Vec<&EsgIssue> = ctx
            .esg_issues
            .iter()
            .filter(|e| e.traffic == "red" || e.traffic == "amber")
            .take(2)
            .collect();
        for e in esg_hi {
            out.push_str(&format!(
                "- **[ESG {} · {}]** **{}** — {}\n",
                e.dimension,
                e.traffic.to_uppercase(),
                e.issue,
                e.transmission
            ));
        }
        for fl in ctx
            .flags
            .iter()
            .filter(|f| f.severity == "red" || f.severity == "amber")
            .take(2)
        {
            out.push_str(&format!(
                "- **[Financial Flag · {}]** {}\n",
                fl.severity.to_uppercase(),
                fl.message_en
            ));
        }
        out.push_str("\nNot investment advice.");
        return out;
    }

    // 2) Annual Report MD&A / Management Claims / Strategy / Guidance
    if [
        "mda",
        "md&a",
        "annual",
        "10-k",
        "10k",
        "management",
        "claim",
        "driver",
        "outlook",
        "guidance",
        "strategy",
        "laporan tahunan",
        "manajemen",
    ]
    .iter()
    .any(|k| q.contains(k))
    {
        let mut out = format!("**{ticker} — Annual Report & MD&A Filing Takeaways:**\n");
        if !ctx.claims.is_empty() {
            let ver = ctx.claims.iter().filter(|c| c.status == "verified").count();
            let con = ctx
                .claims
                .iter()
                .filter(|c| c.status == "contradicted")
                .count();
            out.push_str(&format!(
                "- Checked **{} quantified management claims** against statements (**{} verified**, **{} contradicted**).\n",
                ctx.claims.len(),
                ver,
                con
            ));
            for c in ctx.claims.iter().take(2) {
                out.push_str(&format!(
                    "- **[{}]** \"{}\"\n",
                    c.status.to_uppercase(),
                    c.claim.chars().take(180).collect::<String>()
                ));
            }
        }
        let fts_ann: Vec<&crate::db::DocChunk> = ctx
            .fts_chunks
            .iter()
            .filter(|c| c.doc_kind == "annual" || c.section == "mda")
            .take(2)
            .collect();
        if !fts_ann.is_empty() {
            for ch in fts_ann {
                let cite = chunk_cite_label(ch);
                let snip: String = ch.text.chars().take(280).collect();
                out.push_str(&format!("- **[{cite}]** \"{}…\"\n", snip.trim()));
            }
        } else {
            let mda_passages = retrieve_filing_passages(question, ctx.mda_text, "", "", 2);
            if !mda_passages.is_empty() {
                for (src, snip) in mda_passages {
                    out.push_str(&format!("- **[{}]** \"{}…\"\n", src, snip));
                }
            } else if !ctx.mda_text.trim().is_empty() {
                let lead: String = ctx
                    .mda_text
                    .split_whitespace()
                    .take(50)
                    .collect::<Vec<_>>()
                    .join(" ");
                out.push_str(&format!("- **[Annual Report MD&A]** \"{}…\"\n", lead));
            } else {
                out.push_str("- No Annual Report / 10-K MD&A text is loaded yet. Run **Auto-download filings** or upload the Annual Report PDF.\n");
            }
        }
        out.push_str("\nNot investment advice.");
        return out;
    }

    // 3) Sustainability / ESG Disclosures
    if [
        "esg",
        "sustain",
        "climate",
        "carbon",
        "emission",
        "ghg",
        "govern",
        "board",
        "social",
        "environment",
        "water",
        "renewable",
        "net zero",
        "keberlanjutan",
        "emisi",
    ]
    .iter()
    .any(|k| q.contains(k))
    {
        let red = ctx.esg_issues.iter().filter(|e| e.traffic == "red").count();
        let amb = ctx
            .esg_issues
            .iter()
            .filter(|e| e.traffic == "amber")
            .count();
        let grn = ctx
            .esg_issues
            .iter()
            .filter(|e| e.traffic == "green")
            .count();
        let gry = ctx
            .esg_issues
            .iter()
            .filter(|e| e.traffic == "grey")
            .count();
        let mut out = format!(
            "**{ticker} — Sustainability & ESG Stress Test ({}):**\n- Summary: **{} Red** · **{} Amber** · **{} Green** · **{} Undisclosed**\n",
            info.sector, red, amb, grn, gry
        );
        let fts_esg: Vec<&crate::db::DocChunk> = ctx
            .fts_chunks
            .iter()
            .filter(|c| c.doc_kind == "esg" || c.section == "esg")
            .take(2)
            .collect();
        if !fts_esg.is_empty() {
            for ch in fts_esg {
                let cite = chunk_cite_label(ch);
                let snip: String = ch.text.chars().take(280).collect();
                out.push_str(&format!("- **[{cite}]** \"{}…\"\n", snip.trim()));
            }
        } else {
            let esg_passages =
                retrieve_filing_passages(question, "", "", ctx.sustainability_text, 1);
            if let Some((src, snip)) = esg_passages.first() {
                out.push_str(&format!("- **[{}]** \"{}…\"\n", src, snip));
            }
        }
        for e in ctx.esg_issues.iter().take(2) {
            out.push_str(&format!(
                "- **[{} · {}]** **{}** — {}\n",
                e.dimension,
                e.traffic.to_uppercase(),
                e.issue,
                e.transmission
            ));
        }
        out.push_str("\nNot investment advice.");
        return out;
    }

    // 4) Balance Sheet, Cash Flow, Debt & Dividend
    if [
        "debt", "cash", "fcf", "balance", "leverage", "dividend", "capex", "utang", "kas",
        "dividen", "arus kas",
    ]
    .iter()
    .any(|k| q.contains(k))
    {
        if let Some(ls) = ctx.statements.last() {
            let fcf = match (ls.cfo, ls.capex) {
                (Some(c), Some(k)) => Some(c - k.abs()),
                (Some(c), None) => Some(c),
                _ => None,
            };
            return format!(
                "**{ticker} — FY{} Financial Position & Cash Flow [Statements]:**\n- **Cash:** {} vs **Total Debt:** {}\n- **Operating Cash Flow:** {} | **Free Cash Flow:** {}\n- **Current Ratio:** {} | **Debt/Equity:** {} | **Net Debt/EBITDA:** {}\n- **Dividend Yield:** {} | **Cash Conversion (CFO/NI):** {}\n\nNot investment advice.",
                ls.fiscal_year,
                fmt_money(ls.cash, &ls.currency),
                fmt_money(ls.total_debt, &ls.currency),
                fmt_money(ls.cfo, &ls.currency),
                fmt_money(fcf, &ls.currency),
                fmt_num(ctx.lr.current_ratio, 2),
                fmt_num(ctx.lr.debt_to_equity, 2),
                fmt_num(ctx.lr.net_debt_ebitda, 2),
                fmt_pct(ctx.consensus.and_then(|c| c.dividend_yield)),
                fmt_num(ctx.lr.cash_conversion, 2),
            );
        }
    }

    // 5) Valuation
    if (q.contains("valu") || q.contains("p/e") || q.contains("murah") || q.contains("mahal"))
        && !q.contains("peer")
        && !q.contains("compar")
        && !q.contains("comps")
    {
        return format!(
            "**{ticker}** trades at **P/E {pe_s}** vs peer median **{peer_pe}**.\n- Multiples: **PBV {}**, **EV/EBITDA {}**, **Dividend Yield {}**\n- Fundamentals: **ROE {}**, **Net Margin {}**, **Rev Growth {}**\n- Use the **Live Valuation Sandbox** or download **Model .xlsx** for Bear/Base/Bull intrinsic value scenarios.\n\nNot investment advice.",
            ctx.consensus.and_then(|c| c.pbv).map(|x| format!("{x:.2}x")).unwrap_or_else(|| "n/a".into()),
            ctx.consensus.and_then(|c| c.ev_ebitda).map(|x| format!("{x:.1}x")).unwrap_or_else(|| "n/a".into()),
            fmt_pct(ctx.consensus.and_then(|c| c.dividend_yield)),
            fmt_pct(roe_v),
            fmt_pct(nm_v),
            fmt_pct(gr_v),
        );
    }

    // 6) Margin & Profitability
    if q.contains("margin") || q.contains("roe") || q.contains("profit") || q.contains("laba") {
        let mut out = format!(
            "**{ticker}** profitability profile **[Statements]**:\n- **Gross Margin:** {} · **Operating Margin:** {} · **Net Margin:** {}\n- **ROE:** {} · **ROIC:** {} · **Cash Conversion:** {}\n",
            fmt_pct(ctx.lr.gross_margin),
            fmt_pct(ctx.lr.operating_margin),
            fmt_pct(nm_v),
            fmt_pct(roe_v),
            fmt_pct(ctx.lr.roic),
            fmt_num(ctx.lr.cash_conversion, 2)
        );
        let mda_hits = retrieve_filing_passages(question, ctx.mda_text, "", "", 1);
        if let Some((src, snip)) = mda_hits.first() {
            out.push_str(&format!("- **[{}]** \"{}…\"\n", src, snip));
        }
        out.push_str("\nNot investment advice.");
        return out;
    }

    // 7) Peers
    if q.contains("peer") || q.contains("compar") || q.contains("comps") {
        let peer_list = if info.peers.is_empty() {
            "dynamically resolved industry peers".to_string()
        } else {
            info.peers.join(", ")
        };
        return format!(
            "**{ticker}** industry peer set (**{}**): **{}**.\n- Subject P/E: **{pe_s}** vs peer median **{peer_pe}**\n- Peer-median PBV: **{}** · EV/EBITDA: **{}** · ROE: **{}**\n\nOpen **Full comps** for the side-by-side matrix.",
            info.sector,
            peer_list,
            fmt_num(ctx.peer_median.pbv, 2),
            fmt_num(ctx.peer_median.ev_ebitda, 1),
            fmt_pct(ctx.peer_median.roe),
        );
    }

    // 8) News
    if q.contains("news") || q.contains("berita") || q.contains("catalyst") {
        return format!(
            "Latest headlines for **{ticker}** are shown in the **Recent Related News** panel on the right, with relevance scores and official filing badges."
        );
    }

    // 9) Specific free-text filing search (prefer sub-5ms SQLite FTS5 page-cited chunks!)
    if !question.trim().is_empty() {
        if !ctx.fts_chunks.is_empty() {
            let mut out =
                format!("**{ticker} — Relevant Page-Cited Excerpts from Indexed Filings:**\n");
            for ch in ctx.fts_chunks.iter().take(3) {
                let cite = chunk_cite_label(ch);
                let snip: String = ch.text.chars().take(320).collect();
                out.push_str(&format!("- **[{cite}]** \"{}…\"\n", snip.trim()));
            }
            out.push_str(&format!(
                "\nSnapshot: Price **{}**, **P/E {pe_s}** (peers **{peer_pe}**), **ROE {}**, **Net Margin {}**.\n\nNot investment advice.",
                price_s,
                fmt_pct(roe_v),
                fmt_pct(nm_v),
            ));
            return out;
        }
        let hits = retrieve_filing_passages(
            question,
            ctx.mda_text,
            ctx.risk_text,
            ctx.sustainability_text,
            2,
        );
        if !hits.is_empty() {
            let mut out = format!("**{ticker} — Relevant Matches from Loaded Filings:**\n");
            for (src, snip) in hits {
                out.push_str(&format!("- **[{}]** \"{}…\"\n", src, snip));
            }
            out.push_str(&format!(
                "\nSnapshot: Price **{}**, **P/E {pe_s}** (peers **{peer_pe}**), **ROE {}**, **Net Margin {}**.\n\nNot investment advice.",
                price_s,
                fmt_pct(roe_v),
                fmt_pct(nm_v),
            ));
            return out;
        }
    }

    // 10) Default 3-layer snapshot
    let layers_s = filing_layers_badge(ctx);
    format!(
        "**{ticker} ({})** — 3-Layer Snapshot (`{layers_s}`):\n- **Market:** Price **{}** · P/E **{pe_s}** (peers **{peer_pe}**) · PBV **{}**\n- **Quality:** ROE **{}** · Net Margin **{}** · Rev Growth **{}**\n- **Filings Ready:** {} FY statements · {} MD&A claims · {} ESG issues\n\nAsk me anything about the loaded Annual Report, Risk Factors, ESG, or financials! Not investment advice.",
        info.name,
        price_s,
        fmt_num(ctx.consensus.and_then(|c| c.pbv), 2),
        fmt_pct(roe_v),
        fmt_pct(nm_v),
        fmt_pct(gr_v),
        ctx.statements.len(),
        ctx.claims.len(),
        ctx.esg_issues.len(),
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
    let (mut info, market) = resolve_ticker_and_market(&q, &ticker).await;
    // Remember where the user was, so the desktop app can resume this workspace.
    let _ = state.db.set_pref(
        "workspace:last",
        &format!("{}|{}", sanitize_ticker(&info.ticker), market.as_str()),
    );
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
    let cmp_on = q.cmp.as_deref() == Some("1");
    let qa_text = q.qa.clone().unwrap_or_default();
    let qa_text = qa_text.trim().to_string();

    let ticker_owned = info.ticker.clone();
    let cmp_v = if cmp_on { "1" } else { "0" };
    let stock_url_ext =
        |tfv: &str, cmodev: &str, scalev: &str, smav: &str, cmpv: &str, yearsv: usize| -> String {
            format!(
                "/stock/{}?market={}&lang={}&tf={}&cmode={}&scale={}&sma={}&cmp={}&years={}",
                ticker_owned,
                market.as_str(),
                lang_s,
                tfv,
                cmodev,
                scalev,
                smav,
                cmpv,
                yearsv
            )
        };
    let stock_url = |tfv: &str, cmodev: &str, scalev: &str, smav: &str, yearsv: usize| -> String {
        stock_url_ext(tfv, cmodev, scalev, smav, cmp_v, yearsv)
    };
    let scale_v = if log_scale { "log" } else { "linear" };
    let sma_v = if sma_on { "1" } else { "0" };

    // Saved personal thesis note & target buy price from local SQLite
    let note_pref_key = format!("note:{}:{}", market.as_str(), info.ticker);
    let saved_note: serde_json::Value = state
        .db
        .get_pref(&note_pref_key)
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
        .unwrap_or_else(|| serde_json::json!({}));
    let note_target_buy = saved_note.get("target_buy").and_then(|v| v.as_f64());
    let note_thesis_txt = saved_note
        .get("thesis")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let note_updated_at = saved_note
        .get("updated_at")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    // Instant local SQLite lookups before firing one unified parallel network fan-out
    let mut statements: Vec<FinancialStatement> = if info.is_private {
        Vec::new()
    } else {
        state
            .db
            .get_statements(&info.ticker, market)
            .unwrap_or_default()
    };
    let sections = if info.is_private {
        HashMap::new()
    } else {
        state
            .db
            .get_sections(&info.ticker, market)
            .unwrap_or_default()
    };
    let mut mda_text = sections.get("mda").cloned().unwrap_or_default();
    let mut risk_text = sections.get("risk").cloned().unwrap_or_default();
    let sustainability_text = sections.get("sustainability").cloned().unwrap_or_default();

    let watch_union: Vec<(String, Market)> = state.db.watchlist().unwrap_or_default();
    let watch_futs = watch_union.iter().map(|(t, m)| {
        let inf = lookup(t, Some(*m)).unwrap_or_else(|| crate::tickers::generic(t, *m));
        let sym = inf.yahoo_symbol.clone();
        async move { crate::yahoo::fetch_quote_light_cached(&sym).await }
    });

    // Optional background-safe US SEC 10-K section fetch (never stalls page render beyond 1.5s)
    let sec_sec_handle = if !info.is_private && market == Market::Us && mda_text.is_empty() {
        let cik_opt = info.cik.clone();
        let t_clone = info.ticker.clone();
        let db_state = state.clone();
        Some(tokio::spawn(async move {
            let cik = match cik_opt {
                Some(c) => c,
                None => match crate::sec::ticker_map().await {
                    Ok(m) => match m.get(&t_clone) {
                        Some((c, _)) => c.clone(),
                        None => return None,
                    },
                    Err(_) => return None,
                },
            };
            if let Ok((mda, risk)) = crate::sec::fetch_filing_sections(&cik).await {
                let _ = db_state
                    .db
                    .upsert_section(&t_clone, Market::Us, "mda", &mda);
                let _ = db_state
                    .db
                    .upsert_section(&t_clone, Market::Us, "risk", &risk);
                return Some((mda, risk));
            }
            None
        }))
    } else {
        None
    };

    let is_idx_locale = market == Market::Idx;
    let gq1 = if info.is_private {
        info.name.clone()
    } else {
        format!("{} {}", info.name, info.ticker)
    };
    let gq2 = if info.is_private {
        format!("{} valuation IPO", info.ticker)
    } else if is_idx_locale {
        format!("{} saham", info.ticker)
    } else {
        format!("{} stock", info.ticker)
    };
    let is_priv = info.is_private;
    let yf_sym = info.yahoo_symbol.clone();
    let idx_ticker = info.ticker.clone();
    let need_us_sec_stmts = !is_priv && statements.is_empty() && market == Market::Us;
    let sec_cik_hint = info.cik.clone();
    let sec_ticker_clone = info.ticker.clone();

    // ONE unified parallel fan-out for all live market, news, peers, watchlist & SEC data!
    let (
        quote_r,
        cons_r,
        news_r,
        g1,
        g2,
        idx_anns,
        ihsg_r,
        spx_r,
        peers,
        watch_quotes,
        sec_stmts_opt,
        sec_sections_opt,
    ) = tokio::join!(
        async {
            if is_priv {
                Err(anyhow::anyhow!("private company"))
            } else {
                crate::yahoo::fetch_quote_cached(&yf_sym).await
            }
        },
        async {
            if is_priv {
                Err(anyhow::anyhow!("private company"))
            } else {
                crate::yahoo::fetch_consensus_cached(&yf_sym).await
            }
        },
        async {
            if is_priv {
                Ok(Vec::new())
            } else {
                crate::yahoo::fetch_news_cached(&yf_sym).await
            }
        },
        crate::yahoo::fetch_google_news_lang_cached(&gq1, is_idx_locale),
        crate::yahoo::fetch_google_news_lang_cached(&gq2, is_idx_locale),
        async {
            if !is_priv && market == Market::Idx {
                tokio::time::timeout(
                    std::time::Duration::from_millis(2200),
                    crate::idx::announcements(&idx_ticker, 8),
                )
                .await
                .ok()
                .and_then(|r| r.ok())
            } else {
                None
            }
        },
        async {
            if cmp_on && market == Market::Idx {
                crate::yahoo::fetch_quote_cached("^JKSE").await
            } else {
                crate::yahoo::fetch_quote_light_cached("^JKSE").await
            }
        },
        async {
            if cmp_on && market == Market::Us {
                crate::yahoo::fetch_quote_cached("^GSPC").await
            } else {
                crate::yahoo::fetch_quote_light_cached("^GSPC").await
            }
        },
        crate::analysis::fetch_peers(&info, &state.db),
        futures_util::future::join_all(watch_futs),
        async {
            if !need_us_sec_stmts {
                return None;
            }
            let cik = match sec_cik_hint {
                Some(c) => Some(c),
                None => crate::sec::ticker_map()
                    .await
                    .ok()
                    .and_then(|m| m.get(&sec_ticker_clone).map(|(c, _)| c.clone())),
            };
            if let Some(c) = cik {
                let r = tokio::time::timeout(
                    std::time::Duration::from_millis(4500),
                    crate::sec::fetch_statements(&sec_ticker_clone, &c),
                )
                .await
                .ok()
                .and_then(|x| x.ok());
                r.map(|stmts| (c, stmts))
            } else {
                None
            }
        },
        async {
            if let Some(h) = sec_sec_handle {
                tokio::time::timeout(std::time::Duration::from_millis(1500), h)
                    .await
                    .ok()
                    .and_then(|r| r.ok())
                    .flatten()
            } else {
                None
            }
        },
    );

    let quote = quote_r.ok();
    let consensus = cons_r.ok();

    // Enrich dynamic company name & industry from live Yahoo profile / quote
    if let Some(prof) = crate::yahoo::cached_profile(&info.ticker) {
        if info.name == info.ticker && !prof.name.is_empty() {
            info.name = prof.name;
        }
        if (info.sector == "general" || info.sector.is_empty()) && !prof.industry.is_empty() {
            info.sector = prof.industry;
        }
    }
    if info.name == info.ticker {
        if let Some(qname) = quote
            .as_ref()
            .map(|x| x.name.clone())
            .filter(|n| !n.is_empty() && n != &info.yahoo_symbol)
        {
            info.name = qname;
        }
    }

    let mut news_items: Vec<NewsItem> = news_r.unwrap_or_default();
    if let Ok(v) = g1 {
        news_items.extend(v);
    }
    if let Ok(v) = g2 {
        news_items.extend(v);
    }
    // title relevance filter
    {
        let mut keywords: Vec<String> = vec![info.ticker.to_lowercase()];
        for a in &info.aliases {
            keywords.push(a.to_lowercase());
        }
        for w in info.name.to_lowercase().split_whitespace() {
            let w = w.trim_matches(|c: char| !c.is_alphanumeric());
            if w.len() > 3 && !["inc", "corp", "tbk", "pt", "the", "dan", "ltd", "llc"].contains(&w)
            {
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
    if let Some(anns) = idx_anns {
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

    if let Some((cik, stmts)) = sec_stmts_opt {
        if info.cik.is_none() {
            info.cik = Some(cik);
        }
        for s in &stmts {
            let _ = state.db.upsert_statement(s);
        }
        statements = stmts;
    }
    statements.sort_by(|a, b| a.period_end.cmp(&b.period_end));
    statements.dedup_by(|a, b| a.period_end == b.period_end);
    let ratios_all = crate::ratios::compute_all(&statements);
    let latest_r = ratios_all.last().cloned().unwrap_or_default();

    if let Some((mda, risk)) = sec_sections_opt {
        if !mda.trim().is_empty() {
            let _ = state.db.upsert_section(&info.ticker, market, "mda", &mda);
        }
        if !risk.trim().is_empty() {
            let _ = state.db.upsert_section(&info.ticker, market, "risk", &risk);
        }
        mda_text = mda;
        risk_text = risk;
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

    let peer_median = crate::analysis::median_row(&peers);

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
        let w_logo = logo_img(t, "co-logo-xs");
        watch_pills.push_str(&format!(
            r##"<div class="watch-pill-item" data-watch-ticker="{t}"><a class="watch-pill{active}" href="/stock/{t}?market={}&amp;lang={}"><span class="watch-pill-left">{w_logo}<span>{t}</span></span><span class="{dcls}">{pct_s}</span></a><button type="button" class="watch-rm-btn" data-watch-rm="{t}" aria-label="Remove {t}" title="Remove {t} from watchlist">&times;</button></div>"##,
            m.as_str(),
            lang_s
        ));
    }
    if watch_pills.is_empty() {
        watch_pills.push_str(r##"<div class="wl-empty">Watchlist is empty. Use the search box above to add stocks.</div>"##);
    }

    let filings_loaded = state.db.filing_ticker_count().unwrap_or(0);

    // Watchlist coverage breakdown for Numora 20x5 waffle matrix
    let mut idx_banks_n = 0usize;
    let mut idx_other_n = 0usize;
    let mut us_n = 0usize;
    for (t, m) in &watch_union {
        if *m == Market::Us {
            us_n += 1;
        } else {
            let is_b = lookup(t, Some(*m)).map(|i| i.is_bank).unwrap_or(false);
            if is_b {
                idx_banks_n += 1;
            } else {
                idx_other_n += 1;
            }
        }
    }
    let pending_cov = watch_union.len().saturating_sub(filings_loaded as usize);
    let (waffle_svg, waffle_legend) = waffle_matrix_svg(&[
        ("IDX Banks", idx_banks_n.max(1)),
        ("IDX Other", idx_other_n),
        ("US", us_n),
        ("Pending", pending_cov),
    ]);

    let ihsg_price_s = ihsg_r
        .as_ref()
        .ok()
        .and_then(|q| q.price)
        .map(|p| fmt_commas(p, 0))
        .unwrap_or_else(|| "n/a".into());
    let ihsg_chg_html = pct_arrow_html(ihsg_r.as_ref().ok().and_then(|q| q.change_pct));
    let spx_price_s = spx_r
        .as_ref()
        .ok()
        .and_then(|q| q.price)
        .map(|p| fmt_commas(p, 0))
        .unwrap_or_else(|| "n/a".into());
    let spx_chg_html = pct_arrow_html(spx_r.as_ref().ok().and_then(|q| q.change_pct));
    let cov_pct = if watch_union.is_empty() {
        0.0
    } else {
        (filings_loaded as f64 / watch_union.len() as f64 * 100.0).min(100.0)
    };

    // chart + toolbar (Numora inline controls)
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
    let candles_cls = if cmode == "candles" { " active" } else { "" };
    let line_cls = if cmode == "line" { " active" } else { "" };
    let candles_href = stock_url(tf, "candles", scale_v, sma_v, years_n);
    let line_href = stock_url(tf, "line", scale_v, sma_v, years_n);
    let linear_cls = if !log_scale { " active" } else { "" };
    let log_cls = if log_scale { " active" } else { "" };
    let linear_href = stock_url(tf, cmode, "linear", sma_v, years_n);
    let log_href = stock_url(tf, cmode, "log", sma_v, years_n);
    let sma_cls = if sma_on { " active" } else { "" };
    let sma_mark = if sma_on { "✓" } else { "" };
    let sma_href = stock_url(tf, cmode, scale_v, if sma_on { "0" } else { "1" }, years_n);
    let cmp_bench_lbl = if market == Market::Idx {
        "IHSG"
    } else {
        "S&P 500"
    };
    let cmp_cls = if cmp_on { " active" } else { "" };
    let cmp_mark = if cmp_on { "✓" } else { "" };
    let cmp_href = stock_url_ext(
        tf,
        cmode,
        scale_v,
        sma_v,
        if cmp_on { "0" } else { "1" },
        years_n,
    );

    // Quick intrinsic valuation baseline (microseconds in memory) for Live DCF Sandbox & Fair Value chart line
    let cur_price_opt = quote.as_ref().and_then(|x| x.price);
    let (val_opt, assump_opt) = if !info.is_private {
        if let Some(last_s) = statements.last() {
            let prev_s = if statements.len() >= 2 {
                Some(&statements[statements.len() - 2])
            } else {
                None
            };
            let mut s_val = last_s.clone();
            if let Some(csh) = consensus.as_ref().and_then(|c| c.shares_outstanding) {
                if csh > 0.0 {
                    let mismatch = s_val
                        .shares_outstanding
                        .map(|sh| sh <= 0.0 || (sh / csh).max(csh / sh) > 1.8)
                        .unwrap_or(true);
                    if mismatch {
                        s_val.shares_outstanding = Some(csh);
                    }
                }
            }
            let a = crate::valuation::defaults_for(
                &s_val,
                prev_s,
                market,
                consensus.as_ref().and_then(|c| c.beta),
            );
            let v = crate::valuation::evaluate(&s_val, a.clone(), cur_price_opt);
            (Some(v), Some(a))
        } else {
            (None, None)
        }
    } else {
        (None, None)
    };
    let mut ref_lines_vec: Vec<(&str, f64)> = Vec::new();
    if let Some(fv) = val_opt.as_ref().and_then(|v| v.base_value) {
        if fv.is_finite() && fv > 0.0 {
            ref_lines_vec.push(("Fair Val", fv));
        }
    }
    if let Some(tb) = note_target_buy {
        if tb.is_finite() && tb > 0.0 {
            ref_lines_vec.push(("Target Buy", tb));
        }
    }

    let private_banner_html = if info.is_private {
        let note = info.private_note.as_deref().unwrap_or(
            "This is a privately held company (not listed on a public exchange). Live market price and public filings are unavailable; compare against public industry peers below.",
        );
        format!(
            r##"<div class="private-banner" style="margin-bottom:10px"><span class="ac-tag ac-tag-priv">PRIVATE / PRE-IPO</span><div><strong>{}</strong> — {}</div></div>"##,
            esc(&info.name),
            esc(note)
        )
    } else {
        String::new()
    };
    let bench_arg = if cmp_on {
        if market == Market::Idx {
            ihsg_r
                .as_ref()
                .ok()
                .map(|b| (info.ticker.as_str(), "IHSG", b))
        } else {
            spx_r
                .as_ref()
                .ok()
                .map(|b| (info.ticker.as_str(), "S&P 500", b))
        }
    } else {
        None
    };
    let chart_html = if info.is_private {
        format!(
            r##"<div class="chart-stage"><p class="muted small" style="padding:18px 8px">{}</p></div>"##,
            pick(
                "Privately held company — no public exchange price series. Use the Valuation & Peers panel below to benchmark publicly traded industry comps.",
                "Perusahaan privat — tidak ada seri harga bursa publik. Gunakan panel Valuasi & Peer di bawah untuk membandingkan peer publik di industri yang sama.",
                lang
            )
        )
    } else {
        match &quote {
            Some(qv) => {
                candle_chart_ext(qv, tf, cmode, log_scale, sma_on, bench_arg, &ref_lines_vec)
            }
            None => format!(
                r##"<div class="chart-stage"><p class="muted small" style="padding:18px 8px">{}</p></div>"##,
                pick(
                    "Chart data unavailable (Yahoo).",
                    "Data grafik tidak tersedia (Yahoo).",
                    lang
                )
            ),
        }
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

    // Numora analytics widgets (100% real data)
    let heatmap_svg = activity_heatmap_svg(quote.as_ref());
    let (barcode_mode, barcode_cols, barcode_svg, barcode_foot) =
        capital_barcode_widget(&statements, quote.as_ref(), &latest_r);
    let (fin_bars_sub, fin_bars_kpis, fin_bars_svg) =
        financial_bars_widget(&statements, &ratios_all, quote.as_ref(), years_n);
    let rsi_svg = rsi_spline_svg(quote.as_ref(), &tech, tf);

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

    // valuation panel: strip + industry peer evaluation + peer table
    let cons = consensus.as_ref();
    let subj_pe = cons.and_then(|c| c.trailing_pe.or(c.forward_pe));
    let subj_pbv = cons.and_then(|c| c.pbv);
    let subj_roe = latest_r.roe.or_else(|| cons.and_then(|c| c.roe));
    let val_strip = format!(
        r##"<div class="val-strip">
          <div class="val-cell"><span class="val-k">P/E</span><span class="val-v">{}</span></div>
          <div class="val-cell"><span class="val-k">PBV</span><span class="val-v">{}</span></div>
          <div class="val-cell"><span class="val-k">Div yield</span><span class="val-v">{}</span></div>
          <div class="val-cell"><span class="val-k">EV/EBITDA</span><span class="val-v">{}</span></div>
          <div class="val-cell"><span class="val-k">RSI(14)</span><span class="val-v">{}</span></div>
        </div>"##,
        fmt_num(subj_pe, 2),
        fmt_num(subj_pbv, 2),
        fmt_pct(cons.and_then(|c| c.dividend_yield)),
        fmt_num(cons.and_then(|c| c.ev_ebitda), 2),
        fmt_num(tech.rsi14, 0),
    );
    let peer_eval_html = {
        let sector_lbl = esc(&info.sector);
        let pn = peers.len();
        if info.is_private {
            format!(
                r##"<div class="peer-eval-bar"><span>Industry: <strong>{sector_lbl}</strong> · {pn} public comps · Median P/E <strong>{}</strong> · PBV <strong>{}</strong> · ROE <strong>{}</strong></span><span class="badge">Public benchmarks</span></div>"##,
                fmt_num(peer_median.pe, 1),
                fmt_num(peer_median.pbv, 2),
                fmt_pct(peer_median.roe),
            )
        } else if let (Some(sp), Some(mp)) = (subj_pe, peer_median.pe) {
            if mp > 0.0 && sp > 0.0 {
                let diff = (sp - mp) / mp * 100.0;
                let (verdict, bcls) = if diff <= -10.0 {
                    (format!("Discount vs peers ({:+.0}%)", diff), "badge green")
                } else if diff >= 10.0 {
                    (format!("Premium vs peers ({:+.0}%)", diff), "badge amber")
                } else {
                    (format!("In-line with peers ({:+.0}%)", diff), "badge")
                };
                format!(
                    r##"<div class="peer-eval-bar"><span>Industry: <strong>{sector_lbl}</strong> ({pn} peers) · P/E <strong>{sp:.1}x</strong> vs median <strong>{mp:.1}x</strong></span><span class="{bcls}">{verdict}</span></div>"##,
                )
            } else {
                format!(
                    r##"<div class="peer-eval-bar"><span>Industry: <strong>{sector_lbl}</strong> · {pn} industry peers evaluated</span><span class="badge">Relative comps</span></div>"##,
                )
            }
        } else if let (Some(sb), Some(mb)) = (subj_pbv, peer_median.pbv) {
            if mb > 0.0 && sb > 0.0 {
                let diff = (sb - mb) / mb * 100.0;
                let (verdict, bcls) = if diff <= -10.0 {
                    (format!("PBV discount ({:+.0}%)", diff), "badge green")
                } else if diff >= 10.0 {
                    (format!("PBV premium ({:+.0}%)", diff), "badge amber")
                } else {
                    (format!("PBV in-line ({:+.0}%)", diff), "badge")
                };
                format!(
                    r##"<div class="peer-eval-bar"><span>Industry: <strong>{sector_lbl}</strong> ({pn} peers) · PBV <strong>{sb:.2}x</strong> vs median <strong>{mb:.2}x</strong></span><span class="{bcls}">{verdict}</span></div>"##,
                )
            } else {
                format!(
                    r##"<div class="peer-eval-bar"><span>Industry: <strong>{sector_lbl}</strong> · {pn} industry peers evaluated</span><span class="badge">Relative comps</span></div>"##,
                )
            }
        } else {
            format!(
                r##"<div class="peer-eval-bar"><span>Industry: <strong>{sector_lbl}</strong> · {pn} industry peers evaluated</span><span class="badge">Relative comps</span></div>"##,
            )
        }
    };
    let mut peer_rows = String::new();
    if !info.is_private {
        let subj_logo = logo_img(&info.ticker, "co-logo-xs");
        peer_rows.push_str(&format!(
            r##"<tr><td><a class="co-cell mono" href="/stock/{}?market={}&amp;lang={}">{subj_logo}<span><strong>{}</strong></span></a></td><td class="num">{}</td><td class="num">{}</td><td class="num">{}</td><td class="num">{}</td><td class="num">{}</td></tr>"##,
            info.ticker,
            market.as_str(),
            lang_s,
            info.ticker,
            fmt_num(quote.as_ref().and_then(|q| q.price), 2),
            pct_html(quote.as_ref().and_then(|q| q.change_pct)),
            fmt_num(subj_pe, 1),
            fmt_num(subj_pbv, 2),
            fmt_pct(subj_roe),
        ));
    }
    for p in &peers {
        let pm = lookup(&p.ticker, Some(market))
            .or_else(|| lookup(&p.ticker, None))
            .map(|x| x.market)
            .unwrap_or(market);
        let p_logo = logo_img(&p.ticker, "co-logo-xs");
        let pname_short: String = p.name.chars().take(18).collect();
        peer_rows.push_str(&format!(
            r##"<tr class="row-clickable"><td><a class="co-cell mono" href="/stock/{}?market={}&amp;lang={}">{p_logo}<span>{}</span><span class="xs muted">{}</span></a></td><td class="num">{}</td><td class="num">{}</td><td class="num">{}</td><td class="num">{}</td><td class="num">{}</td></tr>"##,
            p.ticker,
            pm.as_str(),
            lang_s,
            p.ticker,
            esc(&pname_short),
            fmt_num(p.price, 2),
            pct_html(p.change_pct),
            fmt_num(p.pe, 1),
            fmt_num(p.pbv, 2),
            fmt_pct(p.roe),
        ));
    }
    peer_rows.push_str(&format!(
        r##"<tr class="row-summary"><td>Peer median</td><td class="num">—</td><td class="num">{}</td><td class="num">{}</td><td class="num">{}</td><td class="num">{}</td></tr>"##,
        pct_html(peer_median.change_pct),
        fmt_num(peer_median.pe, 1),
        fmt_num(peer_median.pbv, 2),
        fmt_pct(peer_median.roe),
    ));
    let comps_tickers_param = {
        let mut tlist: Vec<String> = Vec::new();
        if !info.is_private {
            tlist.push(info.ticker.clone());
        }
        for p in &peers {
            if !tlist.contains(&p.ticker) {
                tlist.push(p.ticker.clone());
            }
        }
        if tlist.is_empty() {
            info.ticker.clone()
        } else {
            tlist.join(",")
        }
    };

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
            let st_cls = match c.status.as_str() {
                "verified" => "badge green",
                "contradicted" => "badge red",
                _ => "badge",
            };
            s.push_str(&format!(
                r##"<div class="claim-item"><span class="{st_cls}">{}</span><span>{}</span></div>"##,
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
                r##"<div class="esg-item"><span class="{badge_cls}">{} {}</span><div><strong>{}</strong> <span class="muted">{}</span></div></div>"##,
                esc(&e.dimension),
                esc(&e.traffic),
                esc(&e.issue),
                esc(&e.transmission)
            ));
        }
        s
    };

    // AI assistant (Layer 1-3 filing-grounded: deterministic + BYOK LLM when configured)
    let settings_now = state
        .settings
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let filing_brief = if info.is_private {
        None
    } else {
        state
            .db
            .get_filing_brief(&info.ticker, market)
            .ok()
            .flatten()
    };
    let indexed_chunks_cnt = if info.is_private {
        0
    } else {
        state.db.count_doc_chunks(&info.ticker, market).unwrap_or(0)
    };
    let has_local_pdfs = !info.is_private && !find_latest_local_pdfs(&info.ticker).await.is_empty();
    // Lazy non-blocking backfill: index any existing downloaded PDFs (TSM/NVDA/BBCA/etc.)
    // or kick off the 1-time Hybrid AI brief distillation if an API key was recently added.
    let need_backfill = !info.is_private
        && (has_local_pdfs || !mda_text.is_empty() || !sustainability_text.is_empty())
        && (filing_brief.is_none()
            || (has_local_pdfs && indexed_chunks_cnt == 0)
            || (settings_now.has_key()
                && filing_brief
                    .as_ref()
                    .map(|b| b.ai_brief.trim().is_empty())
                    .unwrap_or(true)));
    if need_backfill {
        let db_bg = state.db.clone();
        let st_bg = settings_now.clone();
        let t_bg = info.ticker.clone();
        let n_bg = info.name.clone();
        let sec_bg = info.sector.clone();
        tokio::spawn(async move {
            index_and_distill_filings(db_bg, st_bg, t_bg, market, n_bg, sec_bg).await;
        });
    }
    let qa_fts_chunks: Vec<crate::db::DocChunk> = if !qa_text.is_empty() && !info.is_private {
        state
            .db
            .search_doc_chunks(&info.ticker, market, &qa_text, 3)
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let (qa_brief_cls, qa_brief_label) = match &filing_brief {
        Some(b) if !b.ai_brief.trim().is_empty() => ("badge green qa-brief-pill", "Hybrid Brief"),
        Some(b) if !b.local_brief.trim().is_empty() => ("badge green qa-brief-pill", "Local Brief"),
        _ if need_backfill => ("badge amber qa-brief-pill", "Indexing…"),
        _ => ("badge qa-brief-pill", "No Brief"),
    };
    let flags_qa = match statements.last() {
        Some(last_s) => {
            let prev = if statements.len() >= 2 {
                Some(&statements[statements.len() - 2])
            } else {
                None
            };
            crate::ratios::flags(last_s, &latest_r, prev)
        }
        None => Vec::new(),
    };
    let qa_ctx = FilingQaContext {
        info: &info,
        quote: quote.as_ref(),
        consensus: cons,
        statements: &statements,
        lr: &latest_r,
        flags: &flags_qa,
        peer_median: &peer_median,
        claims: &claims,
        esg_issues: &esg_issues,
        tech: &tech,
        mda_text: &mda_text,
        risk_text: &risk_text,
        sustainability_text: &sustainability_text,
        filing_brief: filing_brief.as_ref(),
        fts_chunks: &qa_fts_chunks,
    };
    let qa_layers_badge = filing_layers_badge(&qa_ctx);
    let qa_answer: String = if !qa_text.is_empty() && settings_now.has_key() {
        let prompt = build_filing_llm_prompt(&qa_ctx, &qa_text);
        match crate::llm::complete(
            &settings_now,
            "You are an institutional equity research analyst. Answer concisely using ONLY the supplied verified financial statements, annual report MD&A, risk factors, and ESG disclosures. Cite sources inline like [Statements], [MD&A], [Risk Factors], or [ESG]. Never fabricate numbers. Not investment advice.",
            &prompt,
            650,
        )
        .await
        {
            Ok(t) if !t.trim().is_empty() => t,
            _ => deterministic_qa_grounded(&qa_ctx, &qa_text),
        }
    } else {
        deterministic_qa_grounded(&qa_ctx, &qa_text)
    };
    let qa_mode_stamp = if !qa_text.is_empty() && settings_now.has_key() {
        format!(
            "BYOK · {} · {}",
            settings_now.provider.as_str(),
            qa_layers_badge
        )
    } else {
        format!("Grounded · {}", qa_layers_badge)
    };
    let qa_prompt_disp = if qa_text.is_empty() {
        format!("Give me a 3-layer research snapshot for {}", info.ticker)
    } else {
        qa_text.clone()
    };
    let qa_feed = format!(
        r##"<div class="qa-msg qa-msg-user">{}<span class="qa-meta">You</span></div><div class="qa-msg qa-msg-bot">{}<span class="qa-meta">{}</span></div>"##,
        esc(&qa_prompt_disp),
        render_chat_md(&qa_answer),
        esc(&qa_mode_stamp)
    );
    let qa_chips = ["Filing risks", "MD&A takeaways", "ESG exposure", "Valuation summary", "Peer check"]
        .iter()
        .map(|label| {
            let enc = percent_encoding::utf8_percent_encode(
                label,
                percent_encoding::NON_ALPHANUMERIC,
            )
            .to_string();
            format!(
                r##"<a class="chip-btn qa-chip-ajax" data-qa-q="{}" href="/stock/{}?market={}&amp;lang={}&amp;qa={}">{label}</a>"##,
                esc(label),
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
            let sum_trim = n.summary.trim();
            let title_trim = n.title.trim();
            let dup_summary = sum_trim.is_empty()
                || sum_trim.eq_ignore_ascii_case(title_trim)
                || sum_trim.to_lowercase().starts_with(
                    &title_trim
                        .to_lowercase()
                        .chars()
                        .take(36)
                        .collect::<String>(),
                );
            s.push_str(&format!(
                r##"<article class="news-item"><a class="title" href="{}" target="_blank" rel="noopener noreferrer">{}</a><div class="news-meta"><span>{}</span><span>{}</span>{}{}<span class="news-chips"><span class="scorechip" title="Relevance score">{rel}% match</span><span class="scorechip ghost" title="Source confidence">{conf}% conf</span></span></div>{}</article>"##,
                esc(safe_http_url(&n.link)),
                esc(&n.title),
                esc(&n.source),
                esc(&n.published),
                official,
                tags,
                if dup_summary {
                    String::new()
                } else {
                    format!(r##"<p class="summary">{}</p>"##, esc(sum_trim))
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
      <p class="small muted" id="jobNote" style="margin-top:8px">Downloading and extracting documents. Large annual reports can take a minute.</p>
      <script>(function(){{var panel=document.getElementById('jobPanel');if(!panel)return;var id=panel.dataset.jobId;var bar=document.getElementById('jobBar');var stage=document.getElementById('jobStage');var note=document.getElementById('jobNote');document.querySelectorAll('#uploadSubmitBtn,#autoDlBtn').forEach(function(b){{b.disabled=true;}});if(panel)panel.scrollIntoView({{block:'start'}});function poll(){{fetch('/job/'+id+'/status').then(function(r){{if(!r.ok)throw new Error('nf');return r.json();}}).then(function(s){{if(bar)bar.style.width=s.pct+'%';document.querySelectorAll('#jobPanel .job-stages li').forEach(function(li){{var min=+li.dataset.min;li.classList.toggle('is-done',!!s.done||s.pct>min);li.classList.toggle('is-active',!s.done&&s.pct>=min);}});if(stage)stage.textContent=s.stage||'';if(s.done){{if(s.error){{if(note)note.textContent='Failed: '+s.error;if(bar)bar.classList.add('error');}}else{{if(note)note.textContent='Done, refreshing…';var p=new URLSearchParams(location.search);p.delete('job');p.set('saved','1');if(s.note)p.set('warn',s.note);setTimeout(function(){{location.search=p.toString();}},350);}}}}else{{setTimeout(poll,800);}}}}).catch(function(){{if(note)note.textContent='Status unavailable. Refresh the page in a moment to see loaded filings.';}});}}poll();}})();</script>
    </section>"##,
            esc(job_id)
        ),
        _ => String::new(),
    };
    let (report_pdf_btn_html, model_btn_html) = if statements.is_empty() {
        (
            format!(
                r##"<span class="btn btn-sm disabled" aria-disabled="true" title="{}">Report .pdf</span>"##,
                esc(&pick(
                    "Upload or auto-download financial statements first",
                    "Unggah atau unduh otomatis laporan keuangan terlebih dahulu",
                    lang
                )),
            ),
            format!(
                r##"<span class="btn btn-sm disabled" aria-disabled="true" title="{}">{}</span>"##,
                esc(&pick(
                    "Upload or auto-download financial statements first",
                    "Unggah atau unduh otomatis laporan keuangan terlebih dahulu",
                    lang
                )),
                pick("Model .xlsx", "Model .xlsx", lang)
            ),
        )
    } else {
        let rpdf_url = format!(
            "/report-pdf/{}?market={}&lang={}",
            esc(&info.ticker),
            market.as_str(),
            lang_s
        );
        (
            format!(
                r##"<a class="btn btn-sm" href="{rpdf_url}" data-pdf-url="{rpdf_url}" data-pdf-title="{} Institutional Equity Research Report.pdf" target="_blank" rel="noopener">Report .pdf</a>"##,
                esc(&info.ticker),
            ),
            format!(
                r##"<a class="btn btn-sm" href="/model/{}?market={}">{}</a>"##,
                esc(&info.ticker),
                market.as_str(),
                pick("Model .xlsx", "Model .xlsx", lang)
            ),
        )
    };

    let (doc_status_html, upload_slots_html) = {
        // Real local files in both data/raw/<TICKER> (auto-downloaded) and
        // data/uploads/<TICKER> (manually uploaded) so both the status panel
        // AND the choose-file slots stay completely synchronized.
        let mut local_pdfs: Vec<(String, u64)> = Vec::new();
        let root = crate::paths::data_root();
        for dir_s in [
            root.join("raw").join(&info.ticker),
            root.join("uploads").join(&info.ticker),
        ] {
            if let Ok(mut rd) = tokio::fs::read_dir(&dir_s).await {
                while let Ok(Some(e)) = rd.next_entry().await {
                    let p = e.path();
                    let is_pdf = p
                        .extension()
                        .and_then(|x| x.to_str())
                        .map(|x| x.eq_ignore_ascii_case("pdf"))
                        .unwrap_or(false);
                    if is_pdf {
                        if let Some(name) = p.file_name() {
                            let fname = name.to_string_lossy().to_string();
                            let fl = fname.to_lowercase();
                            if fl.ends_with(".part.pdf") || fl.ends_with(".raw.pdf") {
                                continue;
                            }
                            let kb = e.metadata().await.map(|m| m.len() / 1024).unwrap_or(0);
                            if kb == 0 {
                                continue;
                            }
                            if !local_pdfs.iter().any(|(n, _)| n == &fname) {
                                local_pdfs.push((fname, kb));
                            }
                        }
                    }
                }
            }
        }
        local_pdfs.sort();
        let size_s = |kb: u64| -> String {
            if kb >= 1024 {
                format!("{:.1} MB", kb as f64 / 1024.0)
            } else {
                format!("{} KB", kb.max(1))
            }
        };
        let find_pdf = |keys: &[&str]| -> Option<&(String, u64)> {
            local_pdfs.iter().find(|(n, _)| {
                let nl = n.to_lowercase();
                keys.iter().any(|k| nl.contains(k))
            })
        };
        let mut fin_year_pdfs: Vec<&(String, u64)> = local_pdfs
            .iter()
            .filter(|(n, _)| {
                let nl = n.to_lowercase();
                nl.contains("_financial_20") || nl.contains("financial_20")
            })
            .collect();
        fin_year_pdfs.sort_by(|a, b| b.0.cmp(&a.0));
        let fin_pdf_single = find_pdf(&["_financial", "financial_", "auto_financial", "keuangan"]);
        let fin_pdfs: Vec<&(String, u64)> = if !fin_year_pdfs.is_empty() {
            fin_year_pdfs
        } else {
            fin_pdf_single.into_iter().collect()
        };
        let fin_pdf = fin_pdfs.first().copied();
        let ann_pdf = find_pdf(&["_annual", "annual_", "tahunan"]);
        let esg_pdf = find_pdf(&["_esg", "esg_", "sustain", "keberlanjutan"]);

        let pdf_url_for = |fname: &str| -> String {
            let enc_f =
                percent_encoding::utf8_percent_encode(fname, percent_encoding::NON_ALPHANUMERIC)
                    .to_string();
            format!("/pdf/{}/{}", esc(&info.ticker), enc_f)
        };
        let eye_ico = r##"<svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" aria-hidden="true"><path d="M1 12s4-7 11-7 11 7 11 7-4 7-11 7-11-7-11-7z"/><circle cx="12" cy="12" r="3"/></svg>"##;
        let file_li_url = |name: &str, meta: &str, url: &str, modal_title: &str| -> String {
            let view_lbl = pick("View PDF", "Lihat PDF", lang);
            let meta_html = if meta.is_empty() {
                String::new()
            } else {
                format!(r##" <span class="muted">· {}</span>"##, esc(meta))
            };
            format!(
                r##"<li><span class="file-list-info"><span class="fname">{}</span>{}</span><a class="pdf-view-btn" href="{url}" target="_blank" rel="noopener" data-pdf-url="{url}" data-pdf-title="{}" title="{}">{eye_ico}<span>{view_lbl}</span></a></li>"##,
                esc(name),
                meta_html,
                esc(modal_title),
                esc(&format!("Open {modal_title}")),
            )
        };
        let file_li_pdf = |name: &str, meta: &str| -> String {
            let url = pdf_url_for(name);
            file_li_url(name, meta, &url, name)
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
                r##"<div class="doc-row"><span>{}</span><span class="badge {}">{}</span></div><p class="xs muted" style="margin-bottom:4px">{}</p>{}"##,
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
            "Not downloaded yet. Use Auto-download or upload below",
            "Belum diunduh. Gunakan Unduh otomatis atau unggah di bawah",
            lang,
        );
        // --- financial statements (REAL official PDFs only — never fake summaries) ---
        let (fin_detail, fin_files) = if !fin_pdfs.is_empty() {
            let detail = if let (Some(first), Some(last)) = (statements.first(), statements.last())
            {
                let src_short = short_source(&last.source);
                pick(
                    &format!(
                        "{} official PDFs · FY{}–FY{} · {}",
                        fin_pdfs.len(),
                        first.fiscal_year,
                        last.fiscal_year,
                        src_short
                    ),
                    &format!(
                        "{} PDF resmi · FY{}–FY{} · {}",
                        fin_pdfs.len(),
                        first.fiscal_year,
                        last.fiscal_year,
                        src_short
                    ),
                    lang,
                )
            } else {
                pick(
                    &format!("{} official financial statement PDF(s)", fin_pdfs.len()),
                    &format!("{} PDF laporan keuangan resmi", fin_pdfs.len()),
                    lang,
                )
            };
            let mut items = String::new();
            for (name, kb) in &fin_pdfs {
                items.push_str(&file_li_pdf(name, &size_s(*kb)));
            }
            (detail, list_html(&items))
        } else if !statements.is_empty() {
            let first = &statements[0];
            let last = statements.last().unwrap();
            let src_short = short_source(&last.source);
            let detail = pick(
                &format!(
                    "{} statements (FY{}–FY{}, {}) · Official PDFs not downloaded yet — click Auto-download",
                    statements.len(),
                    first.fiscal_year,
                    last.fiscal_year,
                    src_short
                ),
                &format!(
                    "{} laporan (FY{}–FY{}, {}) · PDF resmi belum diunduh — klik Unduh otomatis",
                    statements.len(),
                    first.fiscal_year,
                    last.fiscal_year,
                    src_short
                ),
                lang,
            );
            (detail, String::new())
        } else {
            (
                pick(
                    "No statements yet. Use Auto-download or upload a PDF",
                    "Belum ada laporan. Gunakan Unduh otomatis atau unggah PDF",
                    lang,
                ),
                String::new(),
            )
        };
        // --- annual report (REAL official PDF only) ---
        let (ann_detail, ann_files) = if let Some((name, kb)) = ann_pdf {
            let mut parts: Vec<String> =
                vec![pick("1 official PDF", "1 PDF resmi", lang).to_string()];
            if !mda_text.is_empty() {
                parts.push("MD&A".to_string());
            }
            if !risk_text.is_empty() {
                parts.push(pick("Risk factors", "Faktor risiko", lang).to_string());
            }
            (
                parts.join(" · "),
                list_html(&file_li_pdf(name, &size_s(*kb))),
            )
        } else if l2_done {
            (
                pick(
                    "MD&A & risk text cached · Click Auto-download for official Annual Report PDF",
                    "Teks MD&A & risiko tersimpan · Klik Unduh otomatis untuk PDF Laporan Tahunan resmi",
                    lang,
                ),
                String::new(),
            )
        } else {
            (pending_detail.clone(), String::new())
        };
        // --- sustainability report (REAL official PDF only) ---
        let (esg_detail, esg_files) = if let Some((name, kb)) = esg_pdf {
            let detail = pick(
                "1 official PDF · Sustainability report",
                "1 PDF resmi · Laporan keberlanjutan",
                lang,
            );
            (
                detail.to_string(),
                list_html(&file_li_pdf(name, &size_s(*kb))),
            )
        } else if l3_done {
            (
                pick(
                    "Sustainability disclosures loaded · Click Auto-download or upload official PDF",
                    "Pengungkapan keberlanjutan dimuat · Klik Unduh otomatis atau unggah PDF resmi",
                    lang,
                ),
                String::new(),
            )
        } else {
            (pending_detail.clone(), String::new())
        };
        let status_html = format!(
            "{}{}{}",
            row(
                "Financial statements",
                fin_pdf.is_some(),
                &fin_detail,
                &fin_files
            ),
            row("Annual report", ann_pdf.is_some(), &ann_detail, &ann_files),
            row(
                "Sustainability report",
                esg_pdf.is_some(),
                &esg_detail,
                &esg_files
            )
        );

        // --- synchronized custom choose-file slots (honest real-PDF status) ---
        let slot_html = |id: &str,
                         name: &str,
                         label: &str,
                         loaded: bool,
                         badge_txt: &str,
                         status_txt: &str,
                         required: bool,
                         view_target: Option<(&str, &str)>|
         -> String {
            let loaded_cls = if loaded { " is-loaded" } else { "" };
            let badge_cls = if loaded { "green" } else { "" };
            let btn_txt = if loaded {
                pick("Replace PDF", "Ganti PDF", lang)
            } else {
                pick("Choose file", "Pilih berkas", lang)
            };
            let req_attr = if required { " required" } else { "" };
            let view_btn = match view_target {
                Some((url, title_str)) => {
                    let lbl = pick("View", "Lihat", lang);
                    format!(
                        r##"<a class="pdf-view-btn pdf-view-btn-slot" href="{url}" target="_blank" rel="noopener" data-pdf-url="{url}" data-pdf-title="{}" title="{}">{eye_ico}<span>{lbl}</span></a>"##,
                        esc(title_str),
                        esc(&format!("View {title_str}")),
                    )
                }
                None => String::new(),
            };
            format!(
                r##"<div class="file-slot{loaded_cls}">
  <div class="file-slot-head">
    <label for="file-{id}">{label}</label>
    <span class="badge {badge_cls} file-slot-badge">{badge_txt}</span>
  </div>
  <div class="file-slot-box">
    <input id="file-{id}" class="file-slot-native" type="file" name="{name}" accept=".pdf"{req_attr}>
    <label for="file-{id}" class="file-slot-btn">{btn_txt}</label>
    <span class="file-slot-name" title="{st}">{st}</span>
    {view_btn}
  </div>
</div>"##,
                st = esc(status_txt),
                badge_txt = esc(badge_txt),
            )
        };
        let no_file = pick("No file selected", "Belum ada berkas", lang);
        let (fin_loaded, fin_badge, fin_slot_txt) = if fin_pdfs.len() >= 2 {
            (
                true,
                pick("Loaded", "Termuat", lang),
                format!("{} PDFs · latest {}", fin_pdfs.len(), fin_pdfs[0].0),
            )
        } else if let Some((n, kb)) = fin_pdf {
            (
                true,
                pick("Loaded", "Termuat", lang),
                format!("{n} · {}", size_s(*kb)),
            )
        } else if l1_done {
            (
                false,
                pick("No PDF", "Belum PDF", lang),
                pick(
                    "XBRL cached · click Auto-download for PDFs",
                    "Data XBRL ada · klik Unduh otomatis",
                    lang,
                ),
            )
        } else {
            (false, pick("Pending", "Menunggu", lang), no_file.clone())
        };
        let (ann_loaded, ann_badge, ann_slot_txt) = if let Some((n, kb)) = ann_pdf {
            (
                true,
                pick("Loaded", "Termuat", lang),
                format!("{n} · {}", size_s(*kb)),
            )
        } else if l2_done {
            (
                false,
                pick("No PDF", "Belum PDF", lang),
                pick(
                    "Text cached · click Auto-download for PDF",
                    "Teks ada · klik Unduh otomatis",
                    lang,
                ),
            )
        } else {
            (false, pick("Optional", "Opsional", lang), no_file.clone())
        };
        let (esg_loaded, esg_badge, esg_slot_txt) = if let Some((n, kb)) = esg_pdf {
            (
                true,
                pick("Loaded", "Termuat", lang),
                format!("{n} · {}", size_s(*kb)),
            )
        } else if l3_done {
            (
                false,
                pick("No PDF", "Belum PDF", lang),
                pick(
                    "ESG text cached · upload or Auto-download PDF",
                    "Teks ESG ada · unggah atau Unduh otomatis",
                    lang,
                ),
            )
        } else {
            (false, pick("Optional", "Opsional", lang), no_file)
        };
        let fin_view_pair: Option<(String, String)> =
            fin_pdf.map(|(n, _)| (pdf_url_for(n), n.clone()));
        let ann_view_pair: Option<(String, String)> =
            ann_pdf.map(|(n, _)| (pdf_url_for(n), n.clone()));
        let esg_view_pair: Option<(String, String)> =
            esg_pdf.map(|(n, _)| (pdf_url_for(n), n.clone()));
        let slots = format!(
            "{}{}{}",
            slot_html(
                "financial",
                "financial",
                "Financial statements PDF",
                fin_loaded,
                &fin_badge,
                &fin_slot_txt,
                !fin_loaded && !l1_done,
                fin_view_pair
                    .as_ref()
                    .map(|(u, t)| (u.as_str(), t.as_str())),
            ),
            slot_html(
                "annual",
                "annual",
                "Annual report PDF (optional)",
                ann_loaded,
                &ann_badge,
                &ann_slot_txt,
                false,
                ann_view_pair
                    .as_ref()
                    .map(|(u, t)| (u.as_str(), t.as_str())),
            ),
            slot_html(
                "esg",
                "esg",
                "Sustainability report PDF (optional)",
                esg_loaded,
                &esg_badge,
                &esg_slot_txt,
                false,
                esg_view_pair
                    .as_ref()
                    .map(|(u, t)| (u.as_str(), t.as_str())),
            ),
        );
        (status_html, slots)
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
    let layers_donut = layers_donut_html(fin_conf, annual_conf, esg_conf);
    let hero_logo = logo_img(&info.ticker, "");

    // Unified 3-Layer Executive Summary (synthesizes L1 Financials, L2 Annual Report MD&A, L3 ESG Stress Test)
    let exec_summary_html = {
        let layers_cnt = (l1_done as usize) + (l2_done as usize) + (l3_done as usize);
        let red_esg = esg_issues.iter().filter(|e| e.traffic == "red").count();
        let amber_esg = esg_issues.iter().filter(|e| e.traffic == "amber").count();
        let grey_esg = esg_issues.iter().filter(|e| e.traffic == "grey").count();
        let verified_claims = claims.iter().filter(|c| c.status == "verified").count();
        let contradicted_claims = claims.iter().filter(|c| c.status == "contradicted").count();
        let pe_diff = match (subj_pe, peer_median.pe) {
            (Some(s), Some(m)) if s > 0.0 && m > 0.0 => Some((s - m) / m * 100.0),
            _ => None,
        };

        let (stance_lbl, stance_cls) = if info.is_private {
            ("Private / Pre-IPO Profile", "badge amber")
        } else if !l1_done {
            ("Initial Market Snapshot · Filings Pending", "badge")
        } else if matches!(subj_roe, Some(r) if r >= 0.15)
            && matches!(pe_diff, Some(d) if d <= -10.0)
        {
            ("High Return · Discount vs Peers", "badge green")
        } else if matches!(subj_roe, Some(r) if r >= 0.15)
            && matches!(pe_diff, Some(d) if d >= 15.0)
        {
            ("Quality Compounder · Premium Multiple", "badge amber")
        } else if matches!(subj_roe, Some(r) if r >= 0.12) {
            ("Solid Profitability · Balanced Multiple", "badge green")
        } else if red_esg > 0 || contradicted_claims > 0 {
            ("Elevated Risk Flags · Review Carefully", "badge red")
        } else {
            ("Mixed Fundamentals · Verify Catalysts", "badge")
        };

        // Paragraph 1: Layer 1 Financials & Valuation
        let p1 = if info.is_private {
            format!(
                "<strong>{} ({})</strong> is privately held in the <strong>{}</strong> industry. Because no public stock quote or audited 10-K is available, analysis benchmarks it against {} publicly listed peers trading at a median P/E of <strong>{}</strong> and median PBV of <strong>{}</strong>.",
                esc(&info.name),
                esc(&info.ticker),
                esc(&info.sector),
                peers.len(),
                fmt_num(peer_median.pe, 1),
                fmt_num(peer_median.pbv, 2),
            )
        } else if let Some(last_s) = statements.last() {
            let rev_s = fmt_money(last_s.revenue.or(last_s.interest_income), &last_s.currency);
            let ni_s = fmt_money(last_s.net_income, &last_s.currency);
            let span_str = if statements.len() >= 2 {
                format!("FY{}–FY{}", statements[0].fiscal_year, last_s.fiscal_year)
            } else {
                format!("FY{}", last_s.fiscal_year)
            };
            let cagr_txt = if statements.len() >= 2 {
                let first = &statements[0];
                let sp = (last_s.fiscal_year - first.fiscal_year).max(1) as f64;
                match (
                    first.revenue.or(first.interest_income),
                    last_s.revenue.or(last_s.interest_income),
                ) {
                    (Some(a), Some(b)) if a > 0.0 && b > 0.0 => {
                        format!(
                            ", compounding revenue at <strong>{:.1}% CAGR</strong> over {}",
                            ((b / a).powf(1.0 / sp) - 1.0) * 100.0,
                            span_str
                        )
                    }
                    _ => String::new(),
                }
            } else {
                String::new()
            };
            let val_rel = match pe_diff {
                Some(d) if d <= -10.0 => format!("trading at a <strong>{:.0}% P/E discount</strong> to its {} peers ({} vs {} median)", d.abs(), esc(&info.sector), fmt_num(subj_pe, 1), fmt_num(peer_median.pe, 1)),
                Some(d) if d >= 10.0 => format!("trading at a <strong>{:.0}% P/E premium</strong> to its {} peers ({} vs {} median)", d, esc(&info.sector), fmt_num(subj_pe, 1), fmt_num(peer_median.pe, 1)),
                Some(_) => format!("trading roughly <strong>in-line</strong> with {} peers (P/E {} vs {} median)", esc(&info.sector), fmt_num(subj_pe, 1), fmt_num(peer_median.pe, 1)),
                None => format!("priced at <strong>{} {}</strong> with P/E {} and PBV {}", price_s, cur, fmt_num(subj_pe, 1), fmt_num(subj_pbv, 2)),
            };
            format!(
                "<strong>Financial Baseline (Layer 1):</strong> {} ({}) generated <strong>{}</strong> in revenue and <strong>{}</strong> in net income in FY{}{}. Profitability stands at <strong>{} ROE</strong> and <strong>{} net margin</strong>, while the shares are currently {}.",
                esc(&info.name),
                esc(&info.ticker),
                rev_s,
                ni_s,
                last_s.fiscal_year,
                cagr_txt,
                fmt_pct(subj_roe),
                fmt_pct(latest_r.net_margin.or_else(|| cons.and_then(|c| c.profit_margin))),
                val_rel,
            )
        } else {
            format!(
                "<strong>Financial Baseline (Layer 1):</strong> Market quotes show {} ({}) at <strong>{} {}</strong> (P/E {}, PBV {}, ROE {}). Click <strong>Auto-download filings</strong> or upload audited financial statements to unlock multi-year CAGR, cash-flow, and balance-sheet verification.",
                esc(&info.name),
                esc(&info.ticker),
                price_s,
                cur,
                fmt_num(subj_pe, 1),
                fmt_num(subj_pbv, 2),
                fmt_pct(subj_roe),
            )
        };

        // Paragraph 2: Layer 2 Annual Report MD&A
        let p2 = if l2_done {
            let driver_snip = claims
                .first()
                .map(|c| {
                    let t: String = c.claim.chars().take(150).collect();
                    format!(" Key management focus: <em>\"{}\"</em>.", esc(&t))
                })
                .unwrap_or_default();
            let check_str = if claims.is_empty() {
                "Annual report MD&A & risk disclosures are loaded for qualitative review."
                    .to_string()
            } else {
                format!(
                    "Checked <strong>{} quantified management claims</strong> against reported statements ({} verified, {} contradicted, {} requiring manual footnote check).",
                    claims.len(),
                    verified_claims,
                    contradicted_claims,
                    claims.len().saturating_sub(verified_claims + contradicted_claims),
                )
            };
            format!(
                "<strong>Annual Report &amp; MD&amp;A (Layer 2):</strong> {check_str}{driver_snip}"
            )
        } else {
            "<strong>Annual Report &amp; MD&amp;A (Layer 2):</strong> Not loaded yet. Auto-download or upload the Annual Report PDF to audit management's growth narrative and risk factors against financial reality.".to_string()
        };

        // Paragraph 3: Layer 3 ESG Stress Test
        let p3 = if l3_done || !esg_issues.is_empty() {
            let top_risks: Vec<String> = esg_issues
                .iter()
                .filter(|e| e.traffic == "red" || e.traffic == "amber")
                .take(2)
                .map(|e| format!("<strong>{}</strong> ({})", esc(&e.issue), esc(&e.dimension)))
                .collect();
            let top_note = if top_risks.is_empty() {
                "No high-severity red/amber ESG flags detected in the scanned disclosure."
                    .to_string()
            } else {
                format!("Primary watchpoints: {}.", top_risks.join(" and "))
            };
            format!(
                "<strong>Sustainability &amp; ESG Stress Test (Layer 3):</strong> Flagged <strong>{} red</strong>, <strong>{} amber</strong>, and <strong>{} undisclosed</strong> material {} issues. {}",
                red_esg,
                amber_esg,
                grey_esg,
                esc(&info.sector),
                top_note,
            )
        } else {
            "<strong>Sustainability &amp; ESG Stress Test (Layer 3):</strong> Sustainability disclosure not loaded yet. Auto-download or upload the Sustainability Report PDF to stress-test environmental, social, and governance risks.".to_string()
        };

        // 3-Column Takeaways: Strengths, Watchpoints, Valuation & Bottom Line
        let mut strengths: Vec<String> = Vec::new();
        if let Some(r) = subj_roe {
            if r >= 0.14 {
                strengths.push(format!(
                    "Strong capital efficiency with <strong>{:.1}% ROE</strong> (peer median {}).",
                    r * 100.0,
                    fmt_pct(peer_median.roe)
                ));
            }
        }
        if let Some(nm) = latest_r
            .net_margin
            .or_else(|| cons.and_then(|c| c.profit_margin))
        {
            if nm >= 0.15 {
                strengths.push(format!(
                    "High profitability at <strong>{:.1}% net margin</strong>.",
                    nm * 100.0
                ));
            }
        }
        if let Some(g) = latest_r
            .revenue_growth
            .or_else(|| cons.and_then(|c| c.revenue_growth))
        {
            if g > 0.03 {
                strengths.push(format!("Positive top-line momentum (<strong>{:+.1}%</strong> latest YoY revenue growth).", g * 100.0));
            }
        }
        if let Some(dy) = cons.and_then(|c| c.dividend_yield) {
            if dy >= 0.03 {
                strengths.push(format!(
                    "Cash return supported by <strong>{:.1}% dividend yield</strong>.",
                    dy * 100.0
                ));
            }
        }
        if let Some(d) = pe_diff {
            if d <= -10.0 {
                strengths.push(format!(
                    "Attractive valuation at a <strong>{:.0}% P/E discount</strong> vs {} peers.",
                    d.abs(),
                    esc(&info.sector)
                ));
            }
        }
        if strengths.is_empty() {
            strengths.push(format!(
                "Active coverage in <strong>{}</strong> with {} comparable industry peers tracked.",
                esc(&info.sector),
                peers.len()
            ));
            if l1_done {
                strengths.push(format!("<strong>{} fiscal years</strong> of financial statements verified in local database.", statements.len()));
            }
        }

        let mut risks: Vec<String> = Vec::new();
        if let Some(d) = pe_diff {
            if d >= 15.0 {
                risks.push(format!("Valuation carries a <strong>+{:.0}% P/E premium</strong> vs sector median — leaves less margin of safety if growth slows.", d));
            }
        }
        if let Some(last_s) = statements.last() {
            let fcf = match (last_s.cfo, last_s.capex) {
                (Some(c), Some(k)) => Some(c - k.abs()),
                (Some(c), None) => Some(c),
                _ => None,
            };
            if matches!(fcf, Some(v) if v < 0.0) {
                risks.push(format!("Latest annual free cash flow is negative (<strong>{}</strong>); monitor funding &amp; capex discipline.", fmt_money(fcf, &last_s.currency)));
            }
        }
        for e in esg_issues
            .iter()
            .filter(|e| e.traffic == "red" || e.traffic == "amber")
            .take(2)
        {
            risks.push(format!(
                "<strong>ESG ({})</strong>: {} — {}",
                esc(&e.dimension),
                esc(&e.issue),
                esc(&e.transmission)
            ));
        }
        if grey_esg > 0 && risks.len() < 3 {
            risks.push(format!(
                "<strong>{} undisclosed material ESG topic(s)</strong> require investor follow-up.",
                grey_esg
            ));
        }
        if layers_cnt < 3 && !info.is_private {
            risks.push(format!("Only <strong>{}/3 research layers</strong> loaded; complete missing filings for full conviction.", layers_cnt));
        }
        if risks.is_empty() {
            risks.push("Continue monitoring quarterly earnings delivery, margin trajectory, and macro rate sensitivity.".to_string());
        }

        let mut bottom: Vec<String> = Vec::new();
        if info.is_private {
            bottom.push(format!("No live public share price; track news catalysts and peer multiples (median P/E <strong>{}</strong>).", fmt_num(peer_median.pe, 1)));
        } else {
            bottom.push(format!("Price <strong>{} {}</strong> · P/E <strong>{}</strong> vs peers <strong>{}</strong> · PBV <strong>{}</strong>.", price_s, cur, fmt_num(subj_pe, 1), fmt_num(peer_median.pe, 1), fmt_num(subj_pbv, 2)));
            let rsi_txt = match tech.rsi14 {
                Some(r) if r >= 70.0 => {
                    format!("RSI(14) at <strong>{r:.0} (Overbought)</strong> — momentum stretched.")
                }
                Some(r) if r <= 30.0 => format!(
                    "RSI(14) at <strong>{r:.0} (Oversold)</strong> — potential contrarian setup."
                ),
                Some(r) => format!(
                    "RSI(14) at <strong>{r:.0} (Neutral/Balanced)</strong> technical regime."
                ),
                None => "Technical RSI data pending quote history.".to_string(),
            };
            bottom.push(rsi_txt);
            bottom.push(format!("Coverage score: <strong>{}%</strong> across {}/3 layers. Export <strong>Report .md</strong> or <strong>Model .xlsx</strong> for full DCF scenarios.", (fin_conf + annual_conf + esg_conf) / 3, layers_cnt));
        }

        let li_join = |v: &[String]| -> String {
            v.iter().take(3).map(|x| format!("<li>{x}</li>")).collect()
        };
        let brief_box_html = match &filing_brief {
            Some(b) if !b.ai_brief.trim().is_empty() => format!(
                r##"<div class="exec-brief-box"><div class="exec-brief-head"><span>Pre-Analyzed Filing Intelligence Brief</span><span class="badge green">Hybrid AI · {}</span></div><div class="exec-brief-body">{}</div></div>"##,
                esc(&b.ai_model),
                render_chat_md(&b.ai_brief),
            ),
            Some(b) if !b.local_brief.trim().is_empty() => {
                // Show concise page-cited highlights from the pre-analyzed local brief
                let mut bullets: Vec<&str> = b
                    .local_brief
                    .lines()
                    .filter(|l| {
                        l.trim_start().starts_with("- [Annual")
                            || l.trim_start().starts_with("- [ESG")
                            || l.trim_start().starts_with("- [Financials")
                    })
                    .take(5)
                    .collect();
                if bullets.is_empty() {
                    bullets = b
                        .local_brief
                        .lines()
                        .filter(|l| l.trim_start().starts_with("- "))
                        .take(4)
                        .collect();
                }
                if bullets.is_empty() {
                    String::new()
                } else {
                    format!(
                        r##"<div class="exec-brief-box"><div class="exec-brief-head"><span>Pre-Analyzed Filing Highlights (Page-Cited)</span><span class="badge green">Indexed · {} chunks</span></div><div class="exec-brief-body">{}</div></div>"##,
                        indexed_chunks_cnt,
                        render_chat_md(&bullets.join("\n")),
                    )
                }
            }
            _ => String::new(),
        };
        format!(
            r##"<section class="panel" id="exec-summary" data-widget="exec_summary" data-widget-label="Executive Summary">
      <div class="panel-head">
        <h2 class="panel-title">Executive Summary · 3-Layer Synthesis</h2>
        <div class="panel-head-right">
          <span class="badge">{layers_cnt}/3 Layers</span>
          <span class="{stance_cls}">{stance_lbl}</span>
          <button type="button" class="widget-hide-btn" title="Hide this box (re-enable in Settings)" aria-label="Hide Executive Summary">&times;</button>
        </div>
      </div>
      <div class="exec-stance-bar">
        <div class="exec-stance-left">
          {logo_sm}
          <span><strong>{t_code}</strong> · {t_name} ({t_sec})</span>
        </div>
        <span class="xs muted">Synthesized from Financial Statements, Annual Report &amp; Sustainability Report · Not investment advice</span>
      </div>
      <div class="exec-narrative">
        <p>{p1}</p>
        <p>{p2}</p>
        <p>{p3}</p>
      </div>
      <div class="exec-grid">
        <div class="exec-card">
          <div class="exec-card-head"><span>Key Strengths</span><span class="up">▲</span></div>
          <ul>{s_li}</ul>
        </div>
        <div class="exec-card">
          <div class="exec-card-head"><span>Watchpoints &amp; Risks</span><span class="down">▼</span></div>
          <ul>{r_li}</ul>
        </div>
        <div class="exec-card">
          <div class="exec-card-head"><span>Valuation &amp; Bottom Line</span><span>◆</span></div>
          <ul>{b_li}</ul>
        </div>
      </div>
      {brief_box_html}
    </section>"##,
            logo_sm = logo_img(&info.ticker, "co-logo-sm"),
            t_code = esc(&info.ticker),
            t_name = esc(&info.name),
            t_sec = esc(&info.sector),
            s_li = li_join(&strengths),
            r_li = li_join(&risks),
            b_li = li_join(&bottom),
            brief_box_html = brief_box_html,
        )
    };

    // Interactive Valuation / DCF Sandbox widget (toggleable via + Boxes & Presets)
    let dcf_sandbox_html = {
        if let (Some(last_s), Some(assump), Some(val_res)) =
            (statements.last(), assump_opt.as_ref(), val_opt.as_ref())
        {
            let shares = last_s
                .shares_outstanding
                .or_else(|| cons.and_then(|c| c.shares_outstanding))
                .unwrap_or(0.0);
            let is_bank = last_s.is_bank;
            let rev0 = last_s.revenue.or(last_s.interest_income).unwrap_or(0.0);
            let net_debt = match (last_s.total_debt, last_s.cash) {
                (Some(d), Some(c)) => d - c,
                (Some(d), None) => d,
                _ => 0.0,
            };
            let bvps = match (last_s.total_equity, shares > 0.0) {
                (Some(eq), true) => eq / shares,
                _ => 0.0,
            };
            let roe_pct = latest_r
                .roe
                .or_else(|| cons.and_then(|c| c.roe))
                .unwrap_or(0.15)
                .clamp(0.05, 0.30)
                * 100.0;
            let coe_pct = (assump.risk_free + assump.beta * assump.erp).clamp(0.07, 0.18) * 100.0;
            let (s1_v, s2_v, s3_v, s4_v) = if is_bank {
                (
                    roe_pct,
                    coe_pct,
                    (assump.terminal_growth * 100.0).clamp(1.0, 6.0),
                    0.0,
                )
            } else {
                (
                    (assump.revenue_growth * 100.0).clamp(-5.0, 35.0),
                    (assump.ebitda_margin * 100.0).clamp(5.0, 75.0),
                    (assump.wacc * 100.0).clamp(5.0, 18.0),
                    (assump.terminal_growth * 100.0).clamp(1.0, 6.0),
                )
            };
            let cfg_json = serde_json::json!({
                "ticker": info.ticker,
                "market": market.as_str(),
                "currency": cur,
                "is_bank": is_bank,
                "price": cur_price_opt.unwrap_or(0.0),
                "rev": rev0,
                "da_pct": assump.depreciation_pct_revenue,
                "capex_pct": assump.capex_pct_revenue,
                "tax": assump.tax_rate,
                "wc_days": assump.wc_days,
                "net_debt": net_debt,
                "shares": shares,
                "bvps": bvps,
                "s1": (s1_v * 10.0).round() / 10.0,
                "s2": (s2_v * 10.0).round() / 10.0,
                "s3": (s3_v * 10.0).round() / 10.0,
                "s4": (s4_v * 10.0).round() / 10.0,
            })
            .to_string();
            let (
                l1,
                min1,
                max1,
                st1,
                l2,
                min2,
                max2,
                st2,
                l3,
                min3,
                max3,
                st3,
                l4,
                min4,
                max4,
                st4,
                method_tag,
            ) = if is_bank {
                (
                    "Sustainable ROE",
                    "5",
                    "30",
                    "0.5",
                    "Cost of Equity",
                    "7",
                    "18",
                    "0.2",
                    "Terminal Growth g",
                    "1",
                    "6",
                    "0.2",
                    "BVPS Stress Adj.",
                    "-20",
                    "20",
                    "1",
                    "Justified P/B · Bank",
                )
            } else {
                (
                    "5Y Rev Growth",
                    "-5",
                    "35",
                    "0.5",
                    "EBITDA Margin",
                    "5",
                    "75",
                    "0.5",
                    "Discount Rate (WACC)",
                    "5",
                    "18",
                    "0.2",
                    "Terminal Growth g",
                    "1",
                    "6",
                    "0.2",
                    "5Y FCFF DCF",
                )
            };
            let init_fv = val_res
                .base_value
                .map(|v| format!("{cur} {}", fmt_axis_num(v)))
                .unwrap_or_else(|| "n/a".into());
            format!(
                r##"<section class="panel" id="dcfSandbox" data-widget="dcf_sandbox" data-widget-label="Valuation Sandbox (DCF)" data-dcf="{cfg}">
      <div class="panel-head">
        <div class="panel-head-left">
          <h2 class="panel-title">Valuation Sandbox</h2>
          <span class="badge">{method_tag}</span>
        </div>
        <div class="panel-head-right">
          <span class="tf-group" role="group" aria-label="Valuation scenario presets">
            <button type="button" class="tf-btn" data-dcf-case="bear">Bear</button>
            <button type="button" class="tf-btn active" data-dcf-case="base">Base</button>
            <button type="button" class="tf-btn" data-dcf-case="bull">Bull</button>
          </span>
          <button type="button" class="widget-hide-btn" title="Hide Valuation Sandbox" aria-label="Hide Valuation Sandbox">&times;</button>
        </div>
      </div>
      <div class="dcf-kpis">
        <div class="dcf-kpi"><span class="dcf-kpi-k">Fair Value / Share</span><span class="dcf-kpi-v" id="dcfFv">{init_fv}</span></div>
        <div class="dcf-kpi"><span class="dcf-kpi-k">Upside / Downside</span><span class="dcf-kpi-v" id="dcfUp">—</span></div>
        <div class="dcf-kpi"><span class="dcf-kpi-k">Margin of Safety</span><span class="dcf-kpi-v" id="dcfMos">—</span></div>
        <div class="dcf-kpi"><span class="dcf-kpi-k">Model Signal</span><span class="badge" id="dcfVerd">Base</span></div>
      </div>
      <div class="dcf-sliders">
        <label class="dcf-row"><span class="dcf-row-head"><span>{l1}</span><strong id="dcfV1">{s1_v:.1}%</strong></span><input id="dcfS1" class="dcf-slider" type="range" min="{min1}" max="{max1}" step="{st1}" value="{s1_v:.1}"></label>
        <label class="dcf-row"><span class="dcf-row-head"><span>{l2}</span><strong id="dcfV2">{s2_v:.1}%</strong></span><input id="dcfS2" class="dcf-slider" type="range" min="{min2}" max="{max2}" step="{st2}" value="{s2_v:.1}"></label>
        <label class="dcf-row"><span class="dcf-row-head"><span>{l3}</span><strong id="dcfV3">{s3_v:.1}%</strong></span><input id="dcfS3" class="dcf-slider" type="range" min="{min3}" max="{max3}" step="{st3}" value="{s3_v:.1}"></label>
        <label class="dcf-row"><span class="dcf-row-head"><span>{l4}</span><strong id="dcfV4">{s4_v:.1}%</strong></span><input id="dcfS4" class="dcf-slider" type="range" min="{min4}" max="{max4}" step="{st4}" value="{s4_v:.1}"></label>
      </div>
      <div class="card-foot-bar" style="margin-top:10px">
        <span id="dcfSub" class="xs muted">Move sliders to stress-test fair value in real time.</span>
        <a id="dcfExportBtn" class="btn btn-sm" href="/model/{t}?market={m}">Export Custom .xlsx</a>
      </div>
    </section>"##,
                cfg = esc(&cfg_json),
                t = esc(&info.ticker),
                m = market.as_str(),
            )
        } else {
            r##"<section class="panel" id="dcfSandbox" data-widget="dcf_sandbox" data-widget-label="Valuation Sandbox (DCF)">
      <div class="panel-head">
        <h2 class="panel-title">Valuation Sandbox</h2>
        <div class="panel-head-right">
          <span class="badge">Needs Layer 1</span>
          <button type="button" class="widget-hide-btn" title="Hide Valuation Sandbox" aria-label="Hide Valuation Sandbox">&times;</button>
        </div>
      </div>
      <p class="small muted">Load financial statements (click <strong>Auto-download filings</strong> or upload a PDF) to unlock interactive Bear/Base/Bull DCF &amp; Justified P/B sliders.</p>
    </section>"##
                .to_string()
        }
    };

    // Personal Research Thesis Notes & Target Buy Price (SQLite-persisted per stock)
    let thesis_notes_html = {
        let tgt_val_s = note_target_buy
            .map(|v| {
                if cur.eq_ignore_ascii_case("IDR") {
                    format!("{v:.0}")
                } else {
                    format!("{v:.2}")
                }
            })
            .unwrap_or_default();
        let saved_st = if note_updated_at.is_empty() {
            "Stored locally in SQLite · private to this device".to_string()
        } else {
            format!("Saved locally · {}", note_updated_at)
        };
        format!(
            r##"<section class="panel" id="thesis-notes" data-widget="thesis_notes" data-widget-label="Personal Thesis & Target">
      <div class="panel-head">
        <h2 class="panel-title">Personal Thesis &amp; Target</h2>
        <div class="panel-head-right">
          <span class="badge" id="noteTargetDist">No target set</span>
          <button type="button" class="widget-hide-btn" title="Hide Personal Thesis & Target" aria-label="Hide Personal Thesis">&times;</button>
        </div>
      </div>
      <form id="thesisNotesForm" class="notes-form" data-ticker="{t}" data-market="{m}" data-price="{cp}">
        <div class="notes-target-row">
          <label for="noteTargetInput" class="xs muted">Target Buy ({cur})</label>
          <input id="noteTargetInput" type="number" step="any" min="0" value="{tgt_val_s}" placeholder="e.g. {ph}">
          <button type="submit" class="btn btn-sm btn-primary">Save</button>
        </div>
        <textarea id="noteThesisInput" rows="3" maxlength="4000" placeholder="Write your investment thesis, entry catalysts, or red flags for {t}...">{thesis_e}</textarea>
        <div class="xs muted" id="noteSaveStatus">{saved_st}</div>
      </form>
    </section>"##,
            t = esc(&info.ticker),
            m = market.as_str(),
            cp = cur_price_opt.unwrap_or(0.0),
            cur = esc(&cur),
            ph = cur_price_opt
                .map(|p| fmt_axis_num(p * 0.90))
                .unwrap_or_else(|| "100".to_string()),
            thesis_e = esc(&note_thesis_txt),
            saved_st = esc(&saved_st),
        )
    };

    let body = format!(
        r##"{err_banner}{uploaded_banner}{warn_banner}{job_panel_html}
<div class="ws-customize-bar" id="wsCustomizeBar">
  <div class="ws-customize-left">
    <span class="ws-edit-only" style="color:var(--ink);font-weight:500">Layout Edit Mode</span>
    <span class="ws-edit-only">Drag any box onto another to swap · Click ⇄ on paired boxes to flip · Choose a role Preset</span>
  </div>
  <div class="ws-customize-right">
    <span class="badge" id="wsHiddenCount" style="display:none"></span>
    <div class="ws-add-wrap">
      <button type="button" class="btn btn-sm" id="wsPresetBtn" title="Switch between role-based workspace presets (Stock Reader, Technical & Numbers, Fundamental, Executive Brief)">Presets ▾</button>
      <div class="ws-add-menu ws-preset-menu" id="wsPresetMenu">
        <div class="ws-add-head">Workspace Presets · Role Layouts</div>
        <div id="wsPresetList"></div>
      </div>
    </div>
    <div class="ws-add-wrap">
      <button type="button" class="btn btn-sm" id="wsAddBoxBtn" title="Show or hide any box directly in Workspace">+ Boxes ▾</button>
      <div class="ws-add-menu" id="wsAddMenu">
        <div class="ws-add-head">Show / Hide Workspace Boxes</div>
        <div id="wsAddList"></div>
      </div>
    </div>
    <button type="button" class="btn btn-sm ws-edit-only" id="wsResetLayoutBtn" title="Restore default box positions and show all boxes">Reset Layout</button>
    <button type="button" class="btn btn-sm" id="wsEditToggleBtn" title="Drag, swap, or rearrange any workspace box">Customize Layout</button>
  </div>
</div>
<div class="bento-grid" id="wsGrid">
  <div class="col-stack" data-ws-col="left">
    <section class="panel" id="overview" data-widget="overview" data-widget-label="Stock Chart & Overview">
      <div class="chart-topbar">
        <div class="asset-badge">
          {hero_logo}
          <div class="asset-id">
            <div class="asset-ticker-row"><span class="asset-ticker">{ticker}</span><span class="xs muted">{sector} · {cur}</span></div>
            <span class="asset-sub">{name}</span>
          </div>
        </div>
        <div class="chart-toolbar-mid">
          <div class="tf-group" role="group" aria-label="Chart mode">
            <a class="tf-btn{candles_cls}" href="{candles_href}" title="Candlesticks" aria-label="Candlesticks">
              <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true"><path d="M9 4v4M9 16v4M7 8h4v8H7zM17 6v3M17 15v5M15 9h4v6h-4z"/></svg>
            </a>
            <a class="tf-btn{line_cls}" href="{line_href}" title="Line chart" aria-label="Line chart">
              <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true"><path d="M3 17l6-6 4 4 8-9"/></svg>
            </a>
          </div>
          <a class="check-pill{sma_cls}" href="{sma_href}" title="Toggle 20-day Simple Moving Average">
            <span class="check-box" aria-hidden="true">{sma_mark}</span>
            <span>SMA 20</span>
          </a>
          <a class="check-pill{cmp_cls}" href="{cmp_href}" title="Compare normalized % return vs {cmp_bench_lbl}">
            <span class="check-box" aria-hidden="true">{cmp_mark}</span>
            <span>vs {cmp_bench_lbl}</span>
          </a>
          <div class="slash-group" aria-label="Price scale">
            <a class="slash-item{linear_cls}" href="{linear_href}">Linear</a>
            <span class="slash-sep">/</span>
            <a class="slash-item{log_cls}" href="{log_href}">Log</a>
          </div>
        </div>
        <div class="chart-toolbar-right">
          <span class="tf-group" role="group" aria-label="Timeframe">{tf_group}</span>
          <a class="btn btn-primary btn-sm" href="/report/{ticker}?market={market}&amp;lang={l}">{dl_report}</a>
          {report_pdf_btn_html}
          {model_btn_html}
          <button type="button" class="widget-hide-btn" title="Hide Stock Chart & Overview (re-enable in Settings)" aria-label="Hide Stock Chart">&times;</button>
        </div>
      </div>

      <div class="chart-price-bar">
        <div class="price-cluster">
          <span class="price-big">{price}</span>
          <span class="price-ccy">{cur}</span>
          <span class="delta {dcls}">{chg_arrow}</span>
          <div class="ohlc-strip">{ohlc_html}</div>
        </div>
        <div class="slash-group">
          <a class="slash-item" href="https://www.google.com/finance/quote/{google}" target="_blank" rel="noopener">Google</a>
          <span class="slash-sep">/</span>
          <a class="slash-item" href="https://teknikal.id/stocks/{yf}" target="_blank" rel="noopener">Teknikal</a>
          <span class="slash-sep">/</span>
          <a class="slash-item" href="https://ihsg.midoriresearch.com/" target="_blank" rel="noopener">Midori</a>
        </div>
      </div>

      {private_banner_html}
      {chart_html}

      <div class="layer-strip">
        <a class="step-btn{done1}" href="#financials"><span class="step-title">1. Financial baseline</span><span class="step-state"><span class="step-dot"></span>{state1}</span></a>
        <a class="step-btn{done2}" href="#layer2"><span class="step-title">2. Annual reports</span><span class="step-state"><span class="step-dot"></span>{state2}</span></a>
        <a class="step-btn{done3}" href="#layer3"><span class="step-title">3. ESG stress test</span><span class="step-state"><span class="step-dot"></span>{state3}</span></a>
      </div>
      <div class="chart-foot" id="layer-note">
        <span>{layer_note}</span>
        <span>{fetched}</span>
      </div>
    </section>

    <div class="bento-split">
      <section class="panel" aria-label="Trading activity heatmap" data-widget="heatmap" data-widget-label="Activity Heatmap">
        <div class="panel-head">
          <h2 class="panel-title">Activity Heatmap</h2>
          <div class="panel-head-right">
            <span class="xs muted">Vol &amp; Move Intensity</span>
            <a class="icon-btn" href="/report/{ticker}?market={market}&amp;lang={l}" title="Download full report">
              <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true"><path d="M12 3v12m0 0l-4-4m4 4l4-4M4 17v2a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-2"/></svg>
            </a>
            <button type="button" class="widget-hide-btn" title="Hide Activity Heatmap (re-enable in Settings)" aria-label="Hide Activity Heatmap">&times;</button>
          </div>
        </div>
        {heatmap_svg}
      </section>

      <section class="panel" aria-label="Capital structure distribution" data-widget="capital" data-widget-label="Capital Structure">
        <div class="panel-head">
          <h2 class="panel-title">Capital Structure</h2>
          <div class="panel-head-right">
            <div class="slash-group">
              <span class="slash-item active">{barcode_mode}</span>
              <span class="slash-sep">/</span>
              <a class="slash-item" href="#financials">Statements</a>
            </div>
            <button type="button" class="widget-hide-btn" title="Hide Capital Structure (re-enable in Settings)" aria-label="Hide Capital Structure">&times;</button>
          </div>
        </div>
        {barcode_cols}
        {barcode_svg}
        <div class="card-foot-bar">
          <span>{barcode_foot}</span>
          <a class="card-foot-link" href="#financials">See all</a>
        </div>
      </section>
    </div>

    <div class="bento-split">
      <section class="panel" aria-label="Financials and volume comparison" data-widget="fin_flow" data-widget-label="Financials / Flow">
        <div class="panel-head">
          <h2 class="panel-title">Financials / Flow</h2>
          <div class="panel-head-right">
            <span class="tf-group">{years_group}</span>
            <button type="button" class="widget-hide-btn" title="Hide Financials / Flow (re-enable in Settings)" aria-label="Hide Financials / Flow">&times;</button>
          </div>
        </div>
        {fin_bars_kpis}
        {fin_bars_svg}
        <div class="card-foot-bar">
          <span>{fin_bars_sub}</span>
          <a class="card-foot-link" href="#financials">Table →</a>
        </div>
      </section>

      <section class="panel" aria-label="RSI 14 momentum curve" data-widget="rsi" data-widget-label="RSI(14) Momentum">
        <div class="panel-head">
          <h2 class="panel-title">RSI(14) Momentum</h2>
          <div class="panel-head-right">
            <span class="tf-group">{tf_group}</span>
            <button type="button" class="widget-hide-btn" title="Hide RSI(14) Momentum (re-enable in Settings)" aria-label="Hide RSI Momentum">&times;</button>
          </div>
        </div>
        {rsi_svg}
      </section>
    </div>

    <section class="panel" id="financials" data-widget="financials" data-widget-label="Financials & Ratios">
      <div class="panel-head">
        <h2 class="panel-title">Financials &amp; Ratios ({fin_years})</h2>
        <div class="panel-head-right">
          <span class="confchip" title="Statement coverage confidence">{fin_conf}%</span>
          <span class="tf-group">{years_group}</span>
          <button type="button" class="widget-hide-btn" title="Hide Financials & Ratios (re-enable in Settings)" aria-label="Hide Financials & Ratios">&times;</button>
        </div>
      </div>
      {fin_summary_html}
      {fin_html}
      <p class="xs muted" style="margin-top:8px">{fin_note}</p>
    </section>

    <section class="panel" data-widget="peers" data-widget-label="Valuation & Peers">
      <div class="panel-head">
        <h2 class="panel-title">Valuation &amp; Peers</h2>
        <div class="panel-head-right">
          <a class="btn-pill" href="/comps?market={market}&amp;tickers={comps_tickers}&amp;lang={l}">Full comps</a>
          <button type="button" class="widget-hide-btn" title="Hide Valuation & Peers (re-enable in Settings)" aria-label="Hide Valuation & Peers">&times;</button>
        </div>
      </div>
      {val_strip}
      {peer_eval_html}
      <div class="table-wrap"><table><thead><tr><th>Company</th><th class="num">Price</th><th class="num">Day %</th><th class="num">P/E</th><th class="num">PBV</th><th class="num">ROE</th></tr></thead><tbody>{peer_rows}</tbody></table></div>
    </section>

    {dcf_sandbox_html}

    <div class="bento-split">
      <section class="panel" id="layer2" data-widget="layer2" data-widget-label="2. Annual Reports">
        <div class="panel-head">
          <h2 class="panel-title">2. Annual Reports</h2>
          <div class="panel-head-right">
            <span class="confchip" title="MD&amp;A evidence confidence">{annual_conf}%</span>
            <span class="xs muted">MD&amp;A vs statements</span>
            <button type="button" class="widget-hide-btn" title="Hide Annual Reports (re-enable in Settings)" aria-label="Hide Annual Reports">&times;</button>
          </div>
        </div>
        {layer2_summary_html}
        {layer2_html}
      </section>

      <section class="panel" id="layer3" data-widget="layer3" data-widget-label="3. ESG Stress Test">
        <div class="panel-head">
          <h2 class="panel-title">3. ESG Stress Test</h2>
          <div class="panel-head-right">
            <span class="confchip" title="ESG disclosure confidence">{esg_conf}%</span>
            <span class="xs muted">Material issues</span>
            <button type="button" class="widget-hide-btn" title="Hide ESG Stress Test (re-enable in Settings)" aria-label="Hide ESG Stress Test">&times;</button>
          </div>
        </div>
        {layer3_summary_html}
        {layer3_html}
      </section>
    </div>

    {exec_summary_html}
  </div>

  <div class="col-stack" data-ws-col="right">
    <section class="panel" id="watchlist" data-widget="watchlist" data-widget-label="Watchlist">
      <div class="panel-head">
        <div class="panel-head-left">
          <h2 class="panel-title">Watchlist</h2>
          <a class="btn-pill" href="/comps?market={market}&amp;tickers={comps_tickers}&amp;lang={l}">Comps</a>
        </div>
        <div class="panel-head-right">
          <a class="icon-btn" href="#upload-panel" title="Upload filings">
            <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true"><path d="M12 15V3m0 0l-4 4m4-4l4 4M4 17v2a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-2"/></svg>
          </a>
          <button type="button" class="widget-hide-btn" title="Hide Watchlist (re-enable in Settings)" aria-label="Hide Watchlist">&times;</button>
        </div>
      </div>
      <div class="kpi-trio">
        <div class="kpi-cell">
          <span class="kpi-label">IHSG</span>
          <span class="kpi-val">{ihsg_price_s}</span>
          <span class="kpi-sub">{ihsg_chg_html}</span>
        </div>
        <div class="kpi-cell">
          <span class="kpi-label">S&amp;P 500</span>
          <span class="kpi-val">{spx_price_s}</span>
          <span class="kpi-sub">{spx_chg_html}</span>
        </div>
        <div class="kpi-cell">
          <span class="kpi-label">Filings</span>
          <span class="kpi-val">{filings_loaded}/{watch_len}</span>
          <span class="kpi-sub up">↑ {cov_pct:.0}%</span>
        </div>
      </div>
      <div class="waffle-wrap">{waffle_svg}{waffle_legend}</div>
      <div class="wl-search-wrap ac-wrap">
        <svg class="search-ico" width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true"><circle cx="11" cy="11" r="7"/><path d="M21 21l-4.35-4.35"/></svg>
        <input id="wlSearchInput" data-wl-mode="pills" type="search" placeholder="Add stock to watchlist..." autocomplete="off" aria-label="Add stock to watchlist">
        <div id="wlAcMenu" class="ac-menu" role="listbox" aria-label="Watchlist search suggestions"></div>
      </div>
      <div class="watchlist-grid" id="watchlistItems">{watch_pills}</div>
    </section>

    {thesis_notes_html}

    <section class="panel" aria-label="Research layer verification" data-widget="layers_donut" data-widget-label="Research Layers">
      <div class="panel-head">
        <h2 class="panel-title">Research Layers</h2>
        <div class="panel-head-right">
          <div class="slash-group">
            <a class="slash-item active" href="#financials">L1</a>
            <span class="slash-sep">/</span>
            <a class="slash-item" href="#layer2">L2</a>
            <span class="slash-sep">/</span>
            <a class="slash-item" href="#layer3">L3</a>
          </div>
          <button type="button" class="widget-hide-btn" title="Hide Research Layers (re-enable in Settings)" aria-label="Hide Research Layers">&times;</button>
        </div>
      </div>
      {layers_donut}
    </section>

    <section class="panel qa-panel" id="ai-assistant" data-widget="ai_assistant" data-widget-label="AI Assistant" data-qa-ticker="{ticker}" data-qa-market="{market}">
      <div class="panel-head">
        <h2 class="panel-title">
          <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true"><rect x="4" y="5" width="16" height="13" rx="2"/><path d="M9 11h.01M15 11h.01M8 21h8M12 18v3"/></svg>
          AI Assistant
        </h2>
        <div class="panel-head-right">
          <span id="qaBriefPill" class="{qa_brief_cls}" title="Pre-analyzed Filing Intelligence Brief · {qa_layers_badge}">{qa_brief_label}</span>
          <a class="icon-btn" href="/settings?lang={l}" title="Configure AI API key">
            <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true"><circle cx="12" cy="12" r="3"/><path d="M12 2v3M12 19v3M2 12h3M19 12h3"/></svg>
          </a>
          <button type="button" class="widget-hide-btn" title="Hide AI Assistant (re-enable in Settings)" aria-label="Hide AI Assistant">&times;</button>
        </div>
      </div>
      <div class="qa-feed" id="qa-feed">{qa_feed}</div>
      <div class="qa-chips">{qa_chips}</div>
      <p class="xs muted" style="margin-bottom:8px">{ai_note}</p>
      <form class="qa-form-bar" id="qaAjaxForm" method="get" action="/stock/{ticker}">
        <input type="hidden" name="market" value="{market}">
        <input type="hidden" name="lang" value="{l}">
        <input type="hidden" name="tf" value="{tf}">
        <input type="hidden" name="cmode" value="{cmode}">
        <input type="hidden" name="scale" value="{scale_v}">
        <input type="hidden" name="years" value="{years_n}">
        <svg class="qa-lead-ico" width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true"><path d="M21.44 11.05l-9.19 9.19a6 6 0 0 1-8.49-8.49l9.19-9.19a4 4 0 0 1 5.66 5.66l-9.2 9.19a2 2 0 0 1-2.83-2.83l8.49-8.48"/></svg>
        <input id="qaInput" name="qa" placeholder="Ask about {ticker} filings, risks, MD&amp;A, ESG..." aria-label="Ask about this stock and its filings" autocomplete="off">
        <button type="button" id="qaStopBtn" class="qa-stop-btn" aria-label="Stop streaming" title="Stop generating">■ Stop</button>
        <button type="submit" id="qaSendBtn" class="qa-send-btn" aria-label="Send question" title="Send">
          <svg width="15" height="15" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><path d="M3.4 20.4l17.45-7.48a1 1 0 0 0 0-1.84L3.4 3.6a.993.993 0 0 0-1.39.91L2 9.12c0 .5.37.93.87.99L17 12 2.87 13.88c-.5.07-.87.5-.87 1l.01 4.61c0 .71.73 1.2 1.39.91z"/></svg>
        </button>
      </form>
    </section>

    <section class="panel" id="upload-panel" data-widget="upload" data-widget-label="Upload & Filings">
      <div class="panel-head">
        <h2 class="panel-title">Upload &amp; Filings</h2>
        <div class="panel-head-right">
          <span class="xs muted">{input_files_label}</span>
          <button type="button" class="widget-hide-btn" title="Hide Upload & Filings (re-enable in Settings)" aria-label="Hide Upload & Filings">&times;</button>
        </div>
      </div>
      <div style="margin-bottom:10px">{doc_status_html}</div>
      <form class="upload-form" method="post" action="/upload" enctype="multipart/form-data">
        <input type="hidden" name="ticker" value="{ticker}">
        <input type="hidden" name="market" value="{market}">
        <input type="hidden" name="lang" value="{l}">
        <div class="dropzone">
          {upload_slots_html}
        </div>
        <button type="submit" class="btn btn-primary" id="uploadSubmitBtn">{upload_btn_label}</button>
      </form>
      <form method="post" action="/auto-download" style="margin-top:8px">
        <input type="hidden" name="ticker" value="{ticker}">
        <input type="hidden" name="market" value="{market}">
        <input type="hidden" name="lang" value="{l}">
        <button type="submit" class="btn" id="autoDlBtn" style="width:100%">{auto_dl}</button>
        <p class="xs muted" style="margin-top:6px">{auto_dl_note}</p>
      </form>
    </section>

    <section class="panel" id="news" data-widget="news" data-widget-label="Recent Related News">
      <div class="panel-head">
        <h2 class="panel-title">Recent Related News</h2>
        <div class="panel-head-right">
          <span class="badge">{news_count}</span>
          <button type="button" class="widget-hide-btn" title="Hide Recent Related News (re-enable in Settings)" aria-label="Hide Recent Related News">&times;</button>
        </div>
      </div>
      {news_metrics}
      <div class="news-list">{news}</div>
    </section>
  </div>
</div>"##,
        err_banner = err_banner,
        uploaded_banner = uploaded_banner,
        warn_banner = warn_banner,
        hero_logo = hero_logo,
        private_banner_html = private_banner_html,
        peer_eval_html = peer_eval_html,
        comps_tickers = comps_tickers_param,
        upload_slots_html = upload_slots_html,
        exec_summary_html = exec_summary_html,
        ticker = esc(&info.ticker),
        name = esc(&info.name),
        sector = esc(&info.sector),
        cur = cur,
        google = esc(&info.google_symbol),
        yf = esc(&info.yahoo_symbol),
        market = market.as_str(),
        l = lang_s,
        dl_report = pick("Report .md", "Laporan .md", lang),
        price = price_s,
        dcls = delta_class(quote.as_ref().and_then(|x| x.change_pct)),
        chg_arrow = pct_arrow_html(quote.as_ref().and_then(|x| x.change_pct)),
        fetched = fetched_s,
        done1 = if l1_done { " is-done" } else { "" },
        done2 = if l2_done { " is-done" } else { "" },
        done3 = if l3_done { " is-done" } else { "" },
        state1 = step_state(l1_done),
        state2 = step_state(l2_done),
        state3 = step_state(l3_done),
        tf_group = tf_group,
        candles_cls = candles_cls,
        line_cls = line_cls,
        candles_href = candles_href,
        line_href = line_href,
        linear_cls = linear_cls,
        log_cls = log_cls,
        linear_href = linear_href,
        log_href = log_href,
        sma_cls = sma_cls,
        sma_mark = sma_mark,
        sma_href = sma_href,
        cmp_cls = cmp_cls,
        cmp_mark = cmp_mark,
        cmp_href = cmp_href,
        cmp_bench_lbl = cmp_bench_lbl,
        report_pdf_btn_html = report_pdf_btn_html,
        dcf_sandbox_html = dcf_sandbox_html,
        thesis_notes_html = thesis_notes_html,
        tf = tf,
        cmode = cmode,
        scale_v = scale_v,
        years_n = years_n,
        ohlc_html = ohlc_html,
        chart_html = chart_html,
        layer_note = layer_note,
        heatmap_svg = heatmap_svg,
        barcode_mode = barcode_mode,
        barcode_cols = barcode_cols,
        barcode_svg = barcode_svg,
        barcode_foot = barcode_foot,
        fin_bars_sub = fin_bars_sub,
        fin_bars_kpis = fin_bars_kpis,
        fin_bars_svg = fin_bars_svg,
        rsi_svg = rsi_svg,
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
        layer2_html = layer2_html,
        layer3_html = layer3_html,
        ihsg_price_s = ihsg_price_s,
        ihsg_chg_html = ihsg_chg_html,
        spx_price_s = spx_price_s,
        spx_chg_html = spx_chg_html,
        filings_loaded = filings_loaded,
        watch_len = watch_union.len(),
        cov_pct = cov_pct,
        waffle_svg = waffle_svg,
        waffle_legend = waffle_legend,
        watch_pills = watch_pills,
        layers_donut = layers_donut,
        qa_feed = qa_feed,
        qa_chips = qa_chips,
        qa_brief_cls = qa_brief_cls,
        qa_brief_label = qa_brief_label,
        qa_layers_badge = esc(&qa_layers_badge),
        ai_note = if settings_now.has_key() {
            pick(
                "AI key configured · answers use verified figures only.",
                "Kunci AI terkonfigurasi · jawaban memakai angka terverifikasi.",
                lang,
            )
        } else {
            pick(
                "Deterministic mode active · add an API key in Settings for LLM answers.",
                "Mode deterministik aktif · tambah kunci API di Pengaturan untuk jawaban LLM.",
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
        input_files_label = pick("Local files", "Berkas lokal", lang),
        upload_btn_label = upload_btn_label,
        job_panel_html = job_panel_html,
        model_btn_html = model_btn_html,
    );
    // Warm the report narrative while the user reads, so the PDF export does
    // not wait on the LLM. Deduplicated per ticker/market/model.
    if !info.is_private {
        spawn_narrative_warm(&state, &settings_now, &info.ticker, market, lang);
    }
    Html(page_with_settings(
        &info.ticker,
        lang,
        Some(&settings_now),
        &body,
    ))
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
    let ticker = sanitize_ticker(form.get("ticker").map(|s| s.as_str()).unwrap_or("BBCA"));
    let ticker = if ticker.is_empty() {
        "BBCA".to_string()
    } else {
        ticker
    };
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
    let job_id = new_job_with(&state, "Auto-download", &ticker, &base);
    let state2 = state.clone();
    let job_id2 = job_id.clone();
    let settings = state2
        .settings
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    tokio::spawn(async move {
        job_set(&state2, &job_id2, "Downloading financial statements…", 20);
        let result: Result<()> = async {
        if market == Market::Us {
            let mut info = lookup(&ticker, Some(Market::Us))
                .unwrap_or_else(|| crate::tickers::generic(&ticker, Market::Us));
            if info.cik.is_none() {
                if let Ok(map) = crate::sec::ticker_map().await {
                    if let Some((cik, name)) = map.get(&ticker) {
                        info.cik = Some(cik.clone());
                        if info.name == info.ticker {
                            info.name = name.clone();
                        }
                    }
                }
            }
            // Fetch SEC EDGAR XBRL (both us-gaap & ifrs-full) + Yahoo consensus/profile in parallel
            let cik_opt = info.cik.clone();
            let (sec_res, cons_res) = tokio::join!(
                async {
                    if let Some(cik) = &cik_opt {
                        crate::sec::fetch_statements(&ticker, cik).await.ok()
                    } else {
                        None
                    }
                },
                crate::yahoo::fetch_consensus_cached(&info.yahoo_symbol),
            );
            let mut stmts: Vec<FinancialStatement> = sec_res.unwrap_or_default();
            let sec_ccy = stmts
                .last()
                .map(|s| s.currency.clone())
                .filter(|c| !c.is_empty());

            // Supplement with Yahoo financials ONLY if SEC returned < 5 years AND currencies match
            // (prevents mixing e.g. TWD Yahoo rows into USD SEC statements on ADRs like TSM)
            if stmts.len() < 5 {
                if let Ok(yf_s) = crate::yahoo::fetch_financials(
                    &info.yahoo_symbol,
                    &ticker,
                    Market::Us,
                    info.is_bank,
                    &info.name,
                )
                .await
                {
                    for ys in yf_s {
                        if let Some(ref ccy) = sec_ccy {
                            if !ys.currency.is_empty() && &ys.currency != ccy {
                                continue;
                            }
                        }
                        if let Some(existing) = stmts.iter_mut().find(|s| s.fiscal_year == ys.fiscal_year) {
                            fill_missing(existing, &ys);
                        } else {
                            stmts.push(ys);
                        }
                    }
                    stmts.sort_by(|a, b| a.period_end.cmp(&b.period_end));
                }
            }
            // Align ADR shares_outstanding with Yahoo traded ADR share count when ratio differs >1.8x
            if let Ok(cons) = &cons_res {
                if let Some(csh) = cons.shares_outstanding.filter(|&x| x > 0.0) {
                    for s in stmts.iter_mut() {
                        let mismatch = s
                            .shares_outstanding
                            .map(|sh| sh <= 0.0 || (sh / csh).max(csh / sh) > 1.8)
                            .unwrap_or(true);
                        if mismatch {
                            s.shares_outstanding = Some(csh);
                        }
                    }
                }
            }
            if stmts.is_empty() {
                anyhow::bail!("No financial statements found via SEC EDGAR or Yahoo for {ticker}");
            }
            // Replace stale/mismatched cached rows when SEC provides a full clean multi-year series
            if stmts.len() >= 3 && sec_ccy.is_some() {
                let _ = state2.db.clear_statements(&ticker, Market::Us);
            }
            for s in &stmts {
                let _ = state2.db.upsert_statement(s);
            }
            job_set(
                &state2,
                &job_id2,
                &format!(
                    "Saved {} fiscal years · Downloading official SEC financial PDFs, Annual Report & Sustainability Report…",
                    stmts.len()
                ),
                45,
            );

            // Download REAL official company PDFs (5Y SEC Audited Financial Statements,
            // official Annual Report / Form ARS / 10-K or 20-F, and official Sustainability Report)
            let outdir = crate::paths::data_root().join("raw").join(&ticker);
            let domain = crate::tickers::domain_for(&ticker)
                .or_else(|| crate::yahoo::cached_domain_from_profile(&ticker));
            let bundle = if let Some(cik) = &info.cik {
                crate::pdf_worker::fetch_us_bundle(&ticker, cik, &outdir, domain.as_deref())
                    .await
                    .unwrap_or_default()
            } else {
                crate::pdf_worker::IdxBundle::default()
            };

            job_set(
                &state2,
                &job_id2,
                "Extracting MD&A, Risk Factors & Sustainability disclosures from real filings…",
                78,
            );

            // 1) SEC 10-K/20-F HTML sections
            let mut mda_best = String::new();
            let mut risk_best = String::new();
            let mut esg_best = String::new();
            if let Some(cik) = &info.cik {
                if let Ok((mda, risk)) = crate::sec::fetch_filing_sections(cik).await {
                    mda_best = mda;
                    risk_best = risk;
                }
            }
            // 2) Extract directly from downloaded real Annual Report PDF (fills gaps & enriches 20-F/ARS)
            if let Some(ann_path) = &bundle.annual {
                if let Ok(secs) =
                    crate::pdf_worker::extract_pdf_sections(std::path::Path::new(ann_path), "annual")
                        .await
                {
                    if let Some(m) = secs.get("mda") {
                        if m.len() > mda_best.len() {
                            mda_best = m.clone();
                        }
                    }
                    if let Some(r) = secs.get("risk") {
                        if r.len() > risk_best.len() {
                            risk_best = r.clone();
                        }
                    }
                    if let Some(s) = secs.get("sustainability") {
                        if esg_best.is_empty() && s.len() >= 400 {
                            esg_best = s.clone();
                        }
                    }
                }
            }
            // 3) Extract directly from downloaded real corporate Sustainability Report PDF
            if let Some(esg_path) = &bundle.esg {
                if let Ok(secs) =
                    crate::pdf_worker::extract_pdf_sections(std::path::Path::new(esg_path), "esg")
                        .await
                {
                    if let Some(s) = secs.get("sustainability").filter(|x| !x.trim().is_empty()) {
                        esg_best = s.clone();
                    }
                    if let Some(g) = secs.get("governance").filter(|x| !x.trim().is_empty()) {
                        let _ = state2.db.upsert_section(&ticker, Market::Us, "governance", g);
                    }
                }
            }
            if !mda_best.trim().is_empty() {
                let _ = state2.db.upsert_section(&ticker, Market::Us, "mda", &mda_best);
            }
            if !risk_best.trim().is_empty() {
                let _ = state2.db.upsert_section(&ticker, Market::Us, "risk", &risk_best);
            }
            if !esg_best.trim().is_empty() {
                let _ = state2
                    .db
                    .upsert_section(&ticker, Market::Us, "sustainability", &esg_best);
            }

            // Surface honest partial status if any real company PDF could not be discovered publicly
            let mut missing: Vec<&str> = Vec::new();
            if bundle.financial.is_none() && bundle.financials.is_empty() {
                missing.push("financial statement PDFs");
            }
            if bundle.annual.is_none() {
                missing.push("official annual report PDF");
            }
            if bundle.esg.is_none() {
                missing.push("official sustainability report PDF");
            }
            if !missing.is_empty() {
                let extra = if !bundle.warnings.is_empty() {
                    format!(" ({})", bundle.warnings.join("; "))
                } else if let Some(err) = &bundle.error {
                    format!(" ({err})")
                } else {
                    String::new()
                };
                job_set_note(
                    &state2,
                    &job_id2,
                    &format!(
                        "Downloaded {} financial PDF year(s){}, but could not locate a public {}{}. Upload the official PDF manually if available.",
                        bundle.financials.len(),
                        if bundle.annual.is_some() { " + official Annual Report PDF" } else { "" },
                        missing.join(" & "),
                        extra
                    ),
                );
            }
            job_set(
                &state2,
                &job_id2,
                "Building searchable filing index & intelligence brief…",
                90,
            );
            index_and_distill_filings(
                state2.db.clone(),
                settings.clone(),
                ticker.clone(),
                Market::Us,
                info.name.clone(),
                info.sector.clone(),
            )
            .await;
            job_set(&state2, &job_id2, "Official filings downloaded & analyzed", 97);
            Ok(())
        } else {
            let info = lookup(&ticker, Some(Market::Idx))
                .unwrap_or_else(|| crate::tickers::generic(&ticker, Market::Idx));
            // Always fetch Yahoo + StockAnalysis in parallel so EVERY IDX ticker gets
            // full 5+ years of Income, Balance Sheet, and Cash Flow data immediately!
            let (yf_res, sa_res, cons_res) = tokio::join!(
                crate::yahoo::fetch_financials(
                    &info.yahoo_symbol,
                    &ticker,
                    Market::Idx,
                    info.is_bank,
                    &info.name,
                ),
                crate::stockanalysis::fetch_balance_cashflow(&ticker),
                crate::yahoo::fetch_consensus_cached(&info.yahoo_symbol),
            );
            let mut merged_stmts = yf_res.unwrap_or_default();
            if let Ok(sa_map) = sa_res {
                for s in merged_stmts.iter_mut() {
                    if let Some(sa) = sa_map.get(&s.fiscal_year) {
                        fill_missing(s, sa);
                    }
                }
                for (fy, sa) in &sa_map {
                    if !merged_stmts.iter().any(|s| s.fiscal_year == *fy) {
                        let mut sa = sa.clone();
                        sa.is_bank = info.is_bank;
                        sa.company_name = info.name.clone();
                        merged_stmts.push(sa);
                    }
                }
                merged_stmts.sort_by(|a, b| a.period_end.cmp(&b.period_end));
            }
            if let Ok(cons) = cons_res {
                if let Some(sh) = cons.shares_outstanding {
                    for s in merged_stmts.iter_mut() {
                        if s.shares_outstanding.is_none() {
                            s.shares_outstanding = Some(sh);
                        }
                    }
                }
            }
            for s in &merged_stmts {
                let _ = state2.db.upsert_statement(s);
            }
            job_set(
                &state2,
                &job_id2,
                "Downloading 5-year IDX financial PDFs, annual report & sustainability…",
                55,
            );
            // Always run the 5-year IDX harvester (GetFinancialReport periode=audit for FY2021..FY2025 + arf + sr)
            let outdir = crate::paths::data_root().join("raw").join(&ticker);
            let bundle = crate::pdf_worker::fetch_idx_bundle(&ticker, &outdir)
                .await
                .unwrap_or_default();
            if !bundle.financials.is_empty()
                || bundle.financial.is_some()
                || bundle.annual.is_some()
                || bundle.esg.is_some()
            {
                job_set(
                    &state2,
                    &job_id2,
                    &format!(
                        "Analyzing {} IDX financial PDFs, annual report & ESG…",
                        bundle.financials.len().max(usize::from(bundle.financial.is_some()))
                    ),
                    80,
                );
                // Extract & upsert each of the downloaded 5-year financial statement PDFs
                let fin_paths: Vec<std::path::PathBuf> = if !bundle.financials.is_empty() {
                    bundle
                        .financials
                        .iter()
                        .map(|f| std::path::PathBuf::from(&f.path))
                        .collect()
                } else {
                    bundle
                        .financial
                        .clone()
                        .map(std::path::PathBuf::from)
                        .into_iter()
                        .collect()
                };
                for (i, fp) in fin_paths.iter().enumerate() {
                    let req = crate::analysis::AnalysisRequest {
                        ticker: ticker.clone(),
                        market: Some(Market::Idx),
                        lang: Lang::parse(&lang_s),
                        pdf: Some(fp.clone()),
                        annual_pdf: if i == 0 {
                            bundle.annual.clone().map(std::path::PathBuf::from)
                        } else {
                            None
                        },
                        esg_pdf: if i == 0 {
                            bundle.esg.clone().map(std::path::PathBuf::from)
                        } else {
                            None
                        },
                        use_llm: false,
                        ..Default::default()
                    };
                    let _ = crate::analysis::analyze(&state2.db, &settings, &req).await;
                }
                if fin_paths.is_empty() && (bundle.annual.is_some() || bundle.esg.is_some()) {
                    let req = crate::analysis::AnalysisRequest {
                        ticker: ticker.clone(),
                        market: Some(Market::Idx),
                        lang: Lang::parse(&lang_s),
                        pdf: None,
                        annual_pdf: bundle.annual.clone().map(std::path::PathBuf::from),
                        esg_pdf: bundle.esg.clone().map(std::path::PathBuf::from),
                        use_llm: false,
                        ..Default::default()
                    };
                    let _ = crate::analysis::analyze(&state2.db, &settings, &req).await;
                }
            } else if merged_stmts.is_empty() {
                let links = crate::idx::find_pdf_links(&ticker).await.context(
                    "IDX disclosure search is unavailable right now. Upload the audited PDF in the panel above instead.",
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
                let dest = outdir.join(format!("{}_financial.pdf", ticker));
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
            }
            // Surface partial downloads transparently if annual or sustainability report was unavailable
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
                        "Statements saved ({} PDF years downloaded), but the {} could not be downloaded from IDX{}. Upload the PDFs in the panel on the right instead.",
                        bundle.financials.len(),
                        missing.join(" & "),
                        detail
                    ),
                );
            }
            job_set(
                &state2,
                &job_id2,
                "Building searchable filing index & intelligence brief…",
                92,
            );
            index_and_distill_filings(
                state2.db.clone(),
                settings.clone(),
                ticker.clone(),
                Market::Idx,
                info.name.clone(),
                info.sector.clone(),
            )
            .await;
            Ok(())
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

    let sec_map = crate::sec::ticker_map().await.ok();
    let mut futs = Vec::new();
    for t in list.clone() {
        let state_db = state.clone();
        let sec_hit = sec_map.as_ref().and_then(|m| m.get(&t).cloned());
        futs.push(async move {
            let mut info = lookup(&t, Some(market))
                .or_else(|| lookup(&t, None))
                .unwrap_or_else(|| {
                    if let Some((cik, name)) = sec_hit {
                        let mut g = crate::tickers::generic(&t, Market::Us);
                        g.cik = Some(cik);
                        g.name = name;
                        g
                    } else {
                        crate::tickers::generic(&t, market)
                    }
                });
            let (quote, cons) = if info.is_private {
                (None, None)
            } else {
                let (qr, cr) = tokio::join!(
                    crate::yahoo::fetch_quote_light_cached(&info.yahoo_symbol),
                    crate::yahoo::fetch_consensus_cached(&info.yahoo_symbol),
                );
                (qr.ok(), cr.ok())
            };
            if info.name == info.ticker {
                if let Some(qname) = quote
                    .as_ref()
                    .map(|x| x.name.clone())
                    .filter(|n| !n.is_empty() && n != &info.yahoo_symbol)
                {
                    info.name = qname;
                }
            }
            let mut roe = None;
            let mut margin = None;
            let mut growth = None;
            if let Ok(stmts) = state_db.db.get_statements(&info.ticker, info.market) {
                if let Some(last) = stmts.last() {
                    let prev = stmts.get(stmts.len().saturating_sub(2));
                    let r = crate::ratios::compute(last, prev);
                    roe = r.roe;
                    margin = r.net_margin;
                    growth = r.revenue_growth;
                }
            }
            if let Some(c) = &cons {
                roe = roe.or(c.roe);
                margin = margin.or(c.profit_margin);
                growth = growth.or(c.revenue_growth);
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
        let row_logo = logo_img(&info.ticker, "co-logo-xs");
        rows_html.push_str(&format!(
            r##"<tr><td><a class="co-cell ticker" href="/stock/{}?market={}&amp;lang={}">{row_logo}<span>{}</span></a> <span class="muted xs">{}</span></td>
            <td class="num">{}</td><td class="num">{}</td><td class="num">{}</td><td class="num">{}</td><td class="num">{}</td><td class="num">{}</td><td class="num">{}</td><td class="num">{}</td></tr>"##,
            info.ticker,
            info.market.as_str(),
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
        v.sort_by(|a, b| a.total_cmp(b));
        Some(v[v.len() / 2])
    };
    let med_pe = med(&|p| p.pe);
    let med_pbv = med(&|p| p.pbv);
    let med_ev = med(&|p| p.ev_ebitda);
    let med_div = med(&|p| p.dividend_yield);
    let med_roe = med(&|p| p.roe);
    let med_nm = med(&|p| p.net_margin);
    let med_gr = med(&|p| p.revenue_growth);

    // Best-in-group winners for 4 At-a-Glance Highlights cards + subtle table highlights
    let best_pe = peers
        .iter()
        .filter_map(|p| p.pe.filter(|v| v.is_finite() && *v > 0.0).map(|v| (p, v)))
        .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
    let best_pbv = peers
        .iter()
        .filter_map(|p| p.pbv.filter(|v| v.is_finite() && *v > 0.0).map(|v| (p, v)))
        .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
    let best_div = peers
        .iter()
        .filter_map(|p| {
            p.dividend_yield
                .filter(|v| v.is_finite() && *v > 0.0)
                .map(|v| (p, v))
        })
        .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
    let best_roe = peers
        .iter()
        .filter_map(|p| p.roe.filter(|v| v.is_finite()).map(|v| (p, v)))
        .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
    let best_nm = peers
        .iter()
        .filter_map(|p| p.net_margin.filter(|v| v.is_finite()).map(|v| (p, v)))
        .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
    let best_gr = peers
        .iter()
        .filter_map(|p| p.revenue_growth.filter(|v| v.is_finite()).map(|v| (p, v)))
        .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));

    let highlights_html = {
        let card = |eyebrow: &str,
                    hint: &str,
                    winner: Option<(&PeerRow, f64)>,
                    fmt_val: &dyn Fn(f64) -> String,
                    sub_txt: String|
         -> String {
            match winner {
                Some((p, v)) => format!(
                    r##"<a class="comps-win-card" href="/stock/{t}?market={m}&amp;lang={l}">
  <div class="comps-win-top"><span class="comps-win-k">{eyebrow}</span><span class="badge green">{hint}</span></div>
  <div class="comps-win-main">{logo}<div><div class="comps-win-ticker">{t}</div><div class="comps-win-name">{nm}</div></div><div class="comps-win-val stat-nums">{val}</div></div>
  <div class="comps-win-sub">{sub}</div>
</a>"##,
                    t = esc(&p.ticker),
                    m = lookup(&p.ticker, Some(market))
                        .map(|x| x.market)
                        .unwrap_or(market)
                        .as_str(),
                    l = lang.as_str(),
                    logo = logo_img(&p.ticker, "co-logo-sm"),
                    nm = esc(&p.name),
                    val = esc(&fmt_val(v)),
                    sub = esc(&sub_txt),
                ),
                None => format!(
                    r##"<div class="comps-win-card"><div class="comps-win-top"><span class="comps-win-k">{eyebrow}</span><span class="badge">{hint}</span></div><div class="comps-win-val muted" style="margin-top:8px">n/a</div><div class="comps-win-sub">Add public peers with reported data</div></div>"##,
                ),
            }
        };
        let pe_sub = match (best_pe, med_pe) {
            (Some((_, v)), Some(m)) if m > 0.0 => {
                format!("{:.0}% vs group median ({m:.1}x)", (v / m - 1.0) * 100.0)
            }
            _ => "Lowest earnings multiple in group".to_string(),
        };
        let roe_sub = match med_roe {
            Some(m) => format!("Group median ROE: {:.1}%", m * 100.0),
            None => "Highest return on shareholder equity".to_string(),
        };
        let div_sub = match med_div {
            Some(m) => format!("Group median yield: {:.1}%", m * 100.0),
            None => "Highest annual cash dividend yield".to_string(),
        };
        let gr_sub = match med_gr {
            Some(m) => format!("Group median YoY growth: {:+.1}%", m * 100.0),
            None => "Fastest year-over-year revenue expansion".to_string(),
        };
        format!(
            r##"<div class="comps-highlights">{}{}{}{}</div>"##,
            card(
                "Lowest P/E",
                "Cheapest",
                best_pe,
                &|v| format!("{v:.1}x"),
                pe_sub
            ),
            card(
                "Highest ROE",
                "Most Profitable",
                best_roe,
                &|v| format!("{:.1}%", v * 100.0),
                roe_sub
            ),
            card(
                "Best Div Yield",
                "Income Leader",
                best_div,
                &|v| format!("{:.1}%", v * 100.0),
                div_sub
            ),
            card(
                "Fastest Growth",
                "Top Momentum",
                best_gr,
                &|v| format!("{:+.1}%", v * 100.0),
                gr_sub
            ),
        )
    };

    // Rebuild enriched sortable table rows with P/E vs Median badges, best-in-col tint & inline micro-bars
    rows_html.clear();
    let max_roe_abs = peers
        .iter()
        .filter_map(|p| p.roe.filter(|v| v.is_finite()).map(|v| v.abs()))
        .fold(0.25f64, f64::max);
    let max_nm_abs = peers
        .iter()
        .filter_map(|p| p.net_margin.filter(|v| v.is_finite()).map(|v| v.abs()))
        .fold(0.25f64, f64::max);
    for (idx, (info, _quote, _cons, _roe, _margin, _growth)) in results.iter().enumerate() {
        let pr = &peers[idx];
        let row_logo = logo_img(&info.ticker, "co-logo-xs");
        let is_best_pe = best_pe.map(|(w, _)| w.ticker == pr.ticker).unwrap_or(false);
        let is_best_pbv = best_pbv
            .map(|(w, _)| w.ticker == pr.ticker)
            .unwrap_or(false);
        let is_best_div = best_div
            .map(|(w, _)| w.ticker == pr.ticker)
            .unwrap_or(false);
        let is_best_roe = best_roe
            .map(|(w, _)| w.ticker == pr.ticker)
            .unwrap_or(false);
        let is_best_nm = best_nm.map(|(w, _)| w.ticker == pr.ticker).unwrap_or(false);
        let is_best_gr = best_gr.map(|(w, _)| w.ticker == pr.ticker).unwrap_or(false);

        let pe_tag = match (pr.pe, med_pe) {
            (Some(sp), Some(mp)) if sp > 0.0 && mp > 0.0 => {
                let d = (sp - mp) / mp * 100.0;
                if d <= -10.0 {
                    format!(r##" <span class="comps-mini-tag up">{:+.0}%</span>"##, d)
                } else if d >= 10.0 {
                    format!(r##" <span class="comps-mini-tag warn">{:+.0}%</span>"##, d)
                } else {
                    String::new()
                }
            }
            _ => String::new(),
        };
        let bar_cell = |v_opt: Option<f64>, max_v: f64, is_best: bool| -> String {
            match v_opt {
                Some(v) if v.is_finite() => {
                    let w_pct = ((v.abs() / max_v).clamp(0.0, 1.0) * 100.0).round();
                    let cls = if is_best { "num is-best" } else { "num" };
                    let fill_cls = if v < 0.0 {
                        "comps-bar-fill is-neg"
                    } else {
                        "comps-bar-fill"
                    };
                    format!(
                        r##"<td class="{cls}" data-val="{v:.6}"><div class="comps-bar-cell"><span>{}</span><span class="comps-bar-track"><span class="{fill_cls}" style="width:{w_pct}%"></span></span></div></td>"##,
                        fmt_pct(Some(v))
                    )
                }
                _ => r##"<td class="num muted" data-val="">n/a</td>"##.to_string(),
            }
        };
        let num_val = |o: Option<f64>| {
            o.filter(|v| v.is_finite())
                .map(|v| format!("{v:.6}"))
                .unwrap_or_default()
        };
        rows_html.push_str(&format!(
            r##"<tr class="comps-data-row" data-ticker="{t}" data-name="{nm}">
  <td><a class="co-cell ticker" href="/stock/{t}?market={m}&amp;lang={l}">{row_logo}<span>{t}</span></a> <span class="muted xs">{nm}</span></td>
  <td class="num stat-nums" data-val="{v_p}">{s_p}</td>
  <td class="num{c_pe}" data-val="{v_pe}">{s_pe}{pe_tag}</td>
  <td class="num{c_pbv}" data-val="{v_pbv}">{s_pbv}</td>
  <td class="num" data-val="{v_ev}">{s_ev}</td>
  <td class="num{c_div}" data-val="{v_div}">{s_div}</td>
  {roe_td}
  {nm_td}
  <td class="num{c_gr}" data-val="{v_gr}">{s_gr}</td>
</tr>"##,
            t = esc(&info.ticker),
            m = info.market.as_str(),
            l = lang.as_str(),
            nm = esc(&info.name),
            v_p = num_val(pr.price),
            s_p = fmt_num(pr.price, 2),
            c_pe = if is_best_pe { " is-best" } else { "" },
            v_pe = num_val(pr.pe),
            s_pe = fmt_num(pr.pe, 1),
            c_pbv = if is_best_pbv { " is-best" } else { "" },
            v_pbv = num_val(pr.pbv),
            s_pbv = fmt_num(pr.pbv, 2),
            v_ev = num_val(pr.ev_ebitda),
            s_ev = fmt_num(pr.ev_ebitda, 1),
            c_div = if is_best_div { " is-best" } else { "" },
            v_div = num_val(pr.dividend_yield),
            s_div = fmt_pct(pr.dividend_yield),
            roe_td = bar_cell(pr.roe, max_roe_abs, is_best_roe),
            nm_td = bar_cell(pr.net_margin, max_nm_abs, is_best_nm),
            c_gr = if is_best_gr { " is-best" } else { "" },
            v_gr = num_val(pr.revenue_growth),
            s_gr = pct_html(pr.revenue_growth),
        ));
    }
    let median_row_html = format!(
        r##"<tr class="row-summary"><td>{}</td><td class="num">—</td><td class="num">{}</td><td class="num">{}</td><td class="num">{}</td><td class="num">{}</td><td class="num">{}</td><td class="num">{}</td><td class="num">{}</td></tr>"##,
        pick("Peer median (benchmark)", "Median peer (benchmark)", lang),
        fmt_num(med_pe, 1),
        fmt_num(med_pbv, 2),
        fmt_num(med_ev, 1),
        fmt_pct(med_div),
        fmt_pct(med_roe),
        fmt_pct(med_nm),
        fmt_pct(med_gr),
    );

    // Numora hatched paired bar comparison across peers (P/E hatched vs EV/EBITDA solid)
    let comps_chart_svg = {
        let w = 780.0f64;
        let h = 162.0f64;
        let left_pad = 38.0;
        let top_pad = 10.0;
        let bot_pad = 24.0;
        let plot_w = w - left_pad - 12.0;
        let plot_h = h - top_pad - bot_pad;
        let max_v = peers
            .iter()
            .flat_map(|p| [p.pe.unwrap_or(0.0), p.ev_ebitda.or(p.pbv).unwrap_or(0.0)])
            .filter(|x| x.is_finite() && *x > 0.0)
            .fold(0.0f64, f64::max)
            .max(10.0);
        let mut s = String::from(
            r##"<defs><pattern id="hatch-comps" width="5" height="5" patternUnits="userSpaceOnUse" patternTransform="rotate(-45)"><line x1="0" y1="0" x2="0" y2="5" stroke="var(--chart-bright)" stroke-width="1.8"/></pattern></defs>"##,
        );
        for lv in 0..=3 {
            let frac = lv as f64 / 3.0;
            let gy = top_pad + plot_h * frac;
            let val = max_v * (1.0 - frac);
            s.push_str(&format!(
                r##"<line x1="{left_pad:.1}" y1="{gy:.1}" x2="{:.1}" y2="{gy:.1}" stroke="var(--chart-grid)" stroke-width="1"/><text x="{:.1}" y="{:.1}" text-anchor="end" fill="var(--ink-muted)" font-size="9.5" style="font-family:var(--font-mono)">{val:.0}x</text>"##,
                w - 10.0,
                left_pad - 6.0,
                gy + 3.0
            ));
        }
        let n = peers.len().max(1);
        let gw = plot_w / n as f64;
        let bw = (gw * 0.28).clamp(12.0, 26.0);
        let ig = 5.0;
        for (i, p) in peers.iter().enumerate() {
            let gx = left_pad + i as f64 * gw + gw / 2.0;
            let a = p.pe.unwrap_or(0.0).max(0.0);
            let b = p.ev_ebitda.or(p.pbv).unwrap_or(0.0).max(0.0);
            let ha = (a / max_v * plot_h).max(2.0);
            let hb = (b / max_v * plot_h).max(2.0);
            let xa = gx - bw - ig / 2.0;
            let xb = gx + ig / 2.0;
            let ya = top_pad + plot_h - ha;
            let yb = top_pad + plot_h - hb;
            s.push_str(&format!(
                r##"<g><title>{t} · P/E {a:.1}x · EV/EBITDA or PBV {b:.1}x</title><rect x="{xa:.1}" y="{ya:.1}" width="{bw:.1}" height="{ha:.1}" rx="1.5" fill="url(#hatch-comps)" stroke="var(--border-strong)" stroke-width="0.6"/><rect x="{xb:.1}" y="{yb:.1}" width="{bw:.1}" height="{hb:.1}" rx="1.5" fill="var(--chart-ice)"/><text x="{gx:.1}" y="{:.1}" text-anchor="middle" fill="var(--ink-secondary)" font-size="10" style="font-family:var(--font-mono)">{t}</text></g>"##,
                h - 5.0,
                t = esc(&p.ticker)
            ));
        }
        format!(
            r##"<svg class="viz-svg" viewBox="0 0 {w:.1} {h:.1}" role="img" aria-label="Peer valuation multiples comparison">{s}</svg>"##
        )
    };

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
    let settings_now = state
        .settings
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let lang_s = lang.as_str();
    let presets_bar_html = format!(
        r##"<div class="comps-presets">
    <span class="preset-bar-label">1-Click Starter Packs:</span>
    <a class="chip-btn" href="/comps?market=IDX&amp;tickers=BBCA,BBRI,BMRI,BBNI&amp;lang={lang_s}">IDX Big 4 Banks</a>
    <a class="chip-btn" href="/comps?market=IDX&amp;tickers=ICBP,INDF,TLKM,ASII,UNVR&amp;lang={lang_s}">IDX Consumer &amp; Telco</a>
    <a class="chip-btn" href="/comps?market=US&amp;tickers=NVDA,AMD,AVGO,TSM,INTC&amp;lang={lang_s}">US AI &amp; Semis</a>
    <a class="chip-btn" href="/comps?market=US&amp;tickers=MSFT,AAPL,GOOGL,AMZN,META&amp;lang={lang_s}">US Big Tech</a>
    <a class="chip-btn" href="/comps?market=US&amp;tickers=JPM,BAC,WFC,GS,MS&amp;lang={lang_s}">US Major Banks</a>
  </div>"##
    );
    let body = format!(
        r##"<section class="panel comps-hero">
  <div class="panel-head">
    <div>
      <h1 style="margin-bottom:4px">{}</h1>
      <p class="small muted">{}</p>
    </div>
    <div class="panel-head-right">
      <span class="badge">{market_s} · {peer_n} stocks</span>
      <button type="button" class="btn btn-sm" id="compsCsvBtn" title="Export comparison table as CSV">Export CSV</button>
    </div>
  </div>
  {presets_bar_html}
  <form method="get" action="/comps" id="compsForm" class="comps-builder">
    <input type="hidden" id="compsTickers" name="tickers" value="{}">
    <div class="comps-picker-row">
      <div class="field ac-wrap" style="flex:1 1 320px">
        <label for="compsSearchInp">{}</label>
        <input id="compsSearchInp" type="search" placeholder="Search any company or ticker to add (e.g. BBCA, Nvidia, MSFT)..." autocomplete="off" aria-autocomplete="list" aria-controls="compsAcMenu">
        <div id="compsAcMenu" class="ac-menu" role="listbox" aria-label="Ticker suggestions"></div>
      </div>
      <div class="field" style="flex:0 0 150px"><label>{}</label><select id="compsMarket" name="market"><option value="IDX"{m_idx}>IDX (Indonesia)</option><option value="US"{m_us}>US Market</option></select></div>
      <div class="field" style="flex:0 0 130px"><label>{}</label><select name="lang"><option value="en"{l_en}>English</option><option value="id"{l_id}>Bahasa</option><option value="bilingual"{l_bi}>EN + ID</option></select></div>
      <div class="field" style="flex:0 0 auto;justify-content:flex-end"><label>&nbsp;</label><button type="submit" class="btn btn-primary">{}</button></div>
    </div>
    <div class="comps-chips-wrap">
      <span class="xs muted">Selected ({peer_n}/12):</span>
      <div id="compsChips" class="comps-chips"></div>
    </div>
  </form>
</section>

{highlights_html}

<section class="panel flush">
  <div class="panel-head pad">
    <div>
      <h2 class="panel-title">Peer Comparison Matrix</h2>
      <p class="xs muted" style="margin-top:2px">Click any column header to sort · Green highlights mark the best value in each metric · Hover column names for plain-English definitions</p>
    </div>
    <span class="xs muted">Click any stock row to open full workspace →</span>
  </div>
  <div class="table-wrap">
    <table id="compsTable">
      <thead>
        <tr>
          <th class="sortable" data-col="0" data-type="str" title="Company ticker and name">{} <span class="sort-ico">⇅</span></th>
          <th class="num sortable" data-col="1" data-type="num" title="Latest share price in local market currency">Price <span class="sort-ico">⇅</span></th>
          <th class="num sortable" data-col="2" data-type="num" title="Price-to-Earnings ratio — lower typically means cheaper relative to earnings">P/E ⓘ <span class="sort-ico">⇅</span></th>
          <th class="num sortable" data-col="3" data-type="num" title="Price-to-Book Value — share price divided by net asset value per share (key metric for banks)">PBV ⓘ <span class="sort-ico">⇅</span></th>
          <th class="num sortable" data-col="4" data-type="num" title="Enterprise Value / EBITDA — compares total business value to operating cash profit">EV/EBITDA ⓘ <span class="sort-ico">⇅</span></th>
          <th class="num sortable" data-col="5" data-type="num" title="Annual cash dividend yield paid to shareholders">Div % ⓘ <span class="sort-ico">⇅</span></th>
          <th class="num sortable" data-col="6" data-type="num" title="Return on Equity — how much profit the company generates per unit of shareholder equity (higher is stronger)">ROE ⓘ <span class="sort-ico">⇅</span></th>
          <th class="num sortable" data-col="7" data-type="num" title="Net Profit Margin — percentage of revenue kept as bottom-line net income">Net Margin ⓘ <span class="sort-ico">⇅</span></th>
          <th class="num sortable" data-col="8" data-type="num" title="Year-over-Year Revenue Growth rate">Rev Growth ⓘ <span class="sort-ico">⇅</span></th>
        </tr>
      </thead>
      <tbody id="compsTbody">{}</tbody>
      <tfoot>{}</tfoot>
    </table>
  </div>
</section>

<section class="panel">
  <div class="panel-head">
    <div>
      <h2 class="panel-title">Valuation Multiples Visual Spread</h2>
      <p class="xs muted" style="margin-top:2px">Compare how the market prices each company's earnings (P/E) vs operating cash flow / book value</p>
    </div>
    <div class="waffle-legend" style="margin-top:0">
      <span class="legend-item"><span class="swatch swatch-hatch"></span>P/E Ratio</span>
      <span class="legend-item"><span class="swatch swatch-s4"></span>EV/EBITDA or PBV</span>
    </div>
  </div>
  {comps_chart_svg}
</section>
<p class="xs muted" style="padding:0 2px">{}</p>
<script>
(function(){{
  var hiddenInp=document.getElementById('compsTickers');
  var searchInp=document.getElementById('compsSearchInp');
  var menu=document.getElementById('compsAcMenu');
  var chips=document.getElementById('compsChips');
  var mktSel=document.getElementById('compsMarket');
  var form=document.getElementById('compsForm');
  if(hiddenInp&&searchInp&&menu&&chips){{
    function getList(){{
      var seen={{}}, out=[];
      (hiddenInp.value||'').split(',').forEach(function(s){{
        var t=s.trim().toUpperCase().replace(/[^A-Z0-9._-]/g,'');
        if(t&&!seen[t]&&out.length<12){{ seen[t]=1; out.push(t); }}
      }});
      return out;
    }}
    function setList(arr){{
      hiddenInp.value=arr.join(',');
      renderChips();
    }}
    function renderChips(){{
      var list=getList();
      if(!list.length){{
        chips.innerHTML='<span class="xs muted">No stocks selected yet — pick a starter pack or search above.</span>';
        return;
      }}
      chips.innerHTML=list.map(function(safe){{
        return '<span class="comps-chip">'
          +'<img class="co-logo co-logo-xs" src="/api/logo/'+encodeURIComponent(safe)+'" alt="'+safe+'">'
          +'<span>'+safe+'</span>'
          +'<button type="button" class="comps-chip-rm" data-t="'+safe+'" aria-label="Remove '+safe+'">&times;</button>'
        +'</span>';
      }}).join('');
      chips.querySelectorAll('.comps-chip-rm').forEach(function(btn){{
        btn.addEventListener('click',function(){{
          var rm=btn.dataset.t;
          setList(getList().filter(function(x){{ return x!==rm; }}));
        }});
      }});
    }}
    function addTicker(t,mkt){{
      var clean=String(t||'').trim().toUpperCase().replace(/[^A-Z0-9._-]/g,'');
      if(!clean)return;
      var list=getList();
      if(list.indexOf(clean)===-1&&list.length<12){{ list.push(clean); }}
      if(mktSel&&(mkt==='US'||mkt==='IDX')&&list.length===1){{ mktSel.value=mkt; }}
      setList(list);
      searchInp.value='';
      searchInp.focus();
    }}
    searchInp.addEventListener('keydown',function(e){{
      if(e.key==='Enter'&&!menu.classList.contains('is-open')){{
        var raw=(searchInp.value||'').trim();
        if(raw){{
          e.preventDefault();
          raw.split(',').forEach(function(part){{ addTicker(part,''); }});
        }}
      }}
    }});
    if(form)form.addEventListener('submit',function(){{
      var raw=(searchInp.value||'').trim();
      if(raw){{ raw.split(',').forEach(function(part){{ addTicker(part,''); }}); }}
    }});
    function initAc(){{
      if(!window.bindStockAutocomplete){{ setTimeout(initAc,30); return; }}
      window.bindStockAutocomplete(searchInp,menu,{{
        onSelect:function(it){{ addTicker(it.ticker,it.market); }}
      }});
    }}
    renderChips();
    initAc();
  }}

  // Click-to-sort Peer Matrix columns
  var tbl=document.getElementById('compsTable');
  var tbody=document.getElementById('compsTbody');
  if(tbl&&tbody){{
    var sortCol=-1, sortAsc=true;
    tbl.querySelectorAll('th.sortable').forEach(function(th){{
      th.addEventListener('click',function(){{
        var col=parseInt(th.dataset.col,10);
        var typ=th.dataset.type||'num';
        if(sortCol===col){{ sortAsc=!sortAsc; }}
        else {{ sortCol=col; sortAsc=(col===0||col===2||col===3||col===4); }}
        tbl.querySelectorAll('th.sortable').forEach(function(h){{
          h.classList.remove('is-sort-asc','is-sort-desc');
        }});
        th.classList.add(sortAsc?'is-sort-asc':'is-sort-desc');
        var rows=Array.prototype.slice.call(tbody.querySelectorAll('tr.comps-data-row'));
        rows.sort(function(a,b){{
          if(typ==='str'){{
            var sa=(a.dataset.ticker||'');
            var sb=(b.dataset.ticker||'');
            return sortAsc?sa.localeCompare(sb):sb.localeCompare(sa);
          }}
          var ta=a.children[col]&&a.children[col].dataset.val;
          var tb=b.children[col]&&b.children[col].dataset.val;
          var na=(ta!==undefined&&ta!=='')?parseFloat(ta):NaN;
          var nb=(tb!==undefined&&tb!=='')?parseFloat(tb):NaN;
          if(!isFinite(na)&&!isFinite(nb))return 0;
          if(!isFinite(na))return 1;
          if(!isFinite(nb))return -1;
          return sortAsc?(na-nb):(nb-na);
        }});
        rows.forEach(function(r){{ tbody.appendChild(r); }});
      }});
    }});
  }}

  // Safe CSV Export (neutralizes spreadsheet formula-injection prefixes =, +, -, @)
  var csvBtn=document.getElementById('compsCsvBtn');
  if(csvBtn&&tbl){{
    function csvCell(s){{
      var t=String(s||'').replace(/\s+/g,' ').trim();
      if(/^[=+\-@\t\r]/.test(t))t="'"+t;
      return '"'+t.replace(/"/g,'""')+'"';
    }}
    csvBtn.addEventListener('click',function(){{
      var lines=[];
      lines.push(['Ticker','Company','Price','P/E','PBV','EV/EBITDA','Div %','ROE','Net Margin','Rev Growth'].map(csvCell).join(','));
      tbl.querySelectorAll('tbody tr.comps-data-row').forEach(function(tr){{
        var cells=tr.querySelectorAll('td');
        var vals=[tr.dataset.ticker||'', tr.dataset.name||''];
        for(var i=1;i<cells.length;i++){{ vals.push(cells[i].textContent||''); }}
        lines.push(vals.map(csvCell).join(','));
      }});
      var blob=new Blob([lines.join('\r\n')],{{type:'text/csv;charset=utf-8;'}});
      var url=URL.createObjectURL(blob);
      var a=document.createElement('a');
      a.href=url;
      a.download='idx_research_comps.csv';
      document.body.appendChild(a);
      a.click();
      document.body.removeChild(a);
      setTimeout(function(){{ URL.revokeObjectURL(url); }},1000);
    }});
  }}
}})();
</script>"##,
        pick("Compare Stocks Side by Side", "Bandingkan Saham Secara Berdampingan", lang),
        pick("Pick a 1-click industry starter pack or search any company below. Spot the cheapest multiple, highest ROE, and fastest growth at a glance.", "Pilih paket industri 1-klik atau cari perusahaan di bawah. Temukan valuasi termurah, ROE tertinggi, dan pertumbuhan tercepat secara instan.", lang),
        esc(&tickers_raw),
        pick("Add a company (search by name or ticker)", "Tambah perusahaan (cari nama atau ticker)", lang),
        pick("Market", "Pasar", lang),
        pick("Language", "Bahasa", lang),
        pick("Compare Now", "Bandingkan", lang),
        pick("Company", "Perusahaan", lang),
        rows_html,
        median_row_html,
        pick("Grouped by market/currency — no cross-currency averaging. Footer row shows the peer group median benchmark.", "Dikelompokkan per pasar/mata uang — tanpa rata-rata lintas mata uang. Baris bawah menampilkan median benchmark peer.", lang),
        market_s = market.as_str(),
        peer_n = peers.len(),
        m_idx = m_idx,
        m_us = m_us,
        l_en = l_en,
        l_id = l_id,
        l_bi = l_bi,
        presets_bar_html = presets_bar_html,
        highlights_html = highlights_html,
    );
    Html(page_with_settings(
        "Comps",
        lang,
        Some(&settings_now),
        &body,
    ))
}

async fn settings_page(State(state): State<Arc<AppState>>, Query(q): Query<Q>) -> Html<String> {
    let lang = lang_of(&q);
    let lang_s = lang.as_str();
    let s = state
        .settings
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let key_configured = s.has_key();
    let key_status = s
        .resolved_key()
        .map(|k| mask_key(&k))
        .unwrap_or_else(|| "(not set)".to_string());
    let hidden_widgets: Vec<String> = state
        .db
        .get_pref("hidden_widgets")
        .and_then(|raw| serde_json::from_str::<Vec<String>>(&raw).ok())
        .unwrap_or_default();

    let banner = if q.saved.is_some() {
        format!(
            r##"<div class="notice"><strong>✓</strong> {}</div>"##,
            pick(
                "Settings saved for this session (and .env if you enabled remember).",
                "Pengaturan tersimpan untuk sesi ini (dan .env bila Anda aktifkan ingat).",
                lang
            )
        )
    } else if let Some(t) = &q.test {
        format!(
            r##"<div class="notice"><strong>✓</strong> {}</div>"##,
            esc(t)
        )
    } else if let Some(e) = &q.err {
        format!(
            r##"<div class="notice warn"><strong>!</strong> {}</div>"##,
            esc(e)
        )
    } else {
        String::new()
    };

    let left_widgets: [(&str, &str, &str); 11] = [
        ("overview", "Stock Chart & Overview", "Hero price header, interactive candlestick/line/benchmark overlay chart, and 3-layer progress strip."),
        ("heatmap", "Activity Heatmap", "Volatility and volume intensity grid across recent trading sessions."),
        ("capital", "Capital Structure", "Balance sheet breakdown rendered as a monochrome vertical barcode."),
        ("fin_flow", "Financials / Flow", "Diagonal-hatched Revenue vs Net Income multi-year bar comparison."),
        ("rsi", "RSI(14) Momentum", "Smooth 14-day relative strength momentum spline and regime callout."),
        ("financials", "Financials & Ratios", "3Y / 5Y audited financial statement table with ROE and margin ratios."),
        ("peers", "Valuation & Peers", "Multiples strip, industry evaluation verdict, and same-sector peer matrix."),
        ("dcf_sandbox", "Valuation Sandbox (DCF)", "Interactive Bear/Base/Bull DCF & Justified P/B sliders with custom Excel model export."),
        ("layer2", "2. Annual Reports (MD&A)", "Quantified management claims extracted and cross-checked against statements."),
        ("layer3", "3. ESG Stress Test", "Material environmental, social, and governance exposure flags."),
        ("exec_summary", "Executive Summary", "Unified 3-layer synthesis combining financials, annual report, and ESG findings."),
    ];
    let right_widgets: [(&str, &str, &str); 6] = [
        ("watchlist", "Watchlist", "Customizable stock watchlist with live search, remove on hover, and benchmark KPIs."),
        ("thesis_notes", "Personal Thesis & Target", "Local SQLite journal for your investment thesis, catalysts, and entry buy price."),
        ("layers_donut", "Research Layers", "Donut chart showing Layer 1, Layer 2, and Layer 3 verification coverage."),
        ("ai_assistant", "AI Assistant", "Interactive 3-layer filing Q&A reading statements, MD&A, risk factors, and ESG disclosures."),
        ("upload", "Upload & Filings", "Local PDF viewer buttons, file upload slots, and 5-year auto-download."),
        ("news", "Recent Related News", "Scored company headlines and official exchange filing announcements."),
    ];

    let render_toggle_cards = |items: &[(&str, &str, &str)]| -> String {
        let mut out = String::new();
        for (id, name, desc) in items {
            let on = !hidden_widgets.iter().any(|h| h == id);
            let checked = if on { " checked" } else { "" };
            let on_cls = if on { " is-on" } else { "" };
            out.push_str(&format!(
                r##"<label class="widget-toggle-card{on_cls}" data-wt-card="{id}">
  <span class="widget-toggle-meta">
    <span class="widget-toggle-name">{name}</span>
    <span class="widget-toggle-desc">{desc}</span>
  </span>
  <span class="switch">
    <input type="checkbox" class="wt-checkbox" data-wt-id="{id}"{checked}>
    <span class="switch-track"></span>
  </span>
</label>"##
            ));
        }
        out
    };
    let left_cards_html = render_toggle_cards(&left_widgets);
    let right_cards_html = render_toggle_cards(&right_widgets);
    let total_widgets = left_widgets.len() + right_widgets.len();
    let active_widgets = total_widgets.saturating_sub(
        left_widgets
            .iter()
            .chain(right_widgets.iter())
            .filter(|(id, _, _)| hidden_widgets.iter().any(|h| h == id))
            .count(),
    );

    let sp_opts = [
        ("llm-native", "LLM-native / none"),
        ("tavily", "Tavily Search"),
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

    let providers: [(&str, &str, &str, &str); 6] = [
        ("gemini", "Gemini", "Google AI", "gemini-2.5-flash"),
        ("openai", "OpenAI", "GPT models", "gpt-4o-mini"),
        (
            "anthropic",
            "Anthropic",
            "Claude",
            "claude-3-5-sonnet-latest",
        ),
        (
            "openrouter",
            "OpenRouter",
            "Multi-model",
            "google/gemini-2.5-flash",
        ),
        ("ollama", "Ollama", "Local LLM", "llama3.2"),
        ("custom", "Custom", "OpenAI-compat", ""),
    ];
    let provider_pills_html: String = providers
        .iter()
        .map(|(id, title, sub, def_m)| {
            let act = if s.provider.as_str() == *id { " is-active" } else { "" };
            format!(
                r##"<button type="button" class="provider-pill{act}" data-prov="{id}" data-model="{def_m}"><span>{title}</span><small>{sub}</small></button>"##
            )
        })
        .collect();
    let key_badge = if key_configured {
        r##"<span class="badge green">Key configured</span>"##
    } else {
        r##"<span class="badge">Deterministic mode</span>"##
    };
    let key_url = s.provider.key_help_url();

    let body = format!(
        r##"<div class="settings-stack">
{banner}

<section class="panel" id="customize-workspace">
  <div class="panel-head">
    <div>
      <h1 style="margin-bottom:4px">{}</h1>
      <p class="small muted">{}</p>
    </div>
    <div class="panel-head-right">
      <span class="badge green" id="wtActiveCount">{active_widgets}/{total_widgets} active</span>
      <a class="btn btn-sm" href="/workspace?lang={lang_s}">Open Workspace →</a>
    </div>
  </div>
  <div class="preset-bar">
    <span class="preset-bar-label">Role Presets (synced with Workspace):</span>
    <button type="button" class="btn btn-sm" data-preset="full">Full Terminal</button>
    <button type="button" class="btn btn-sm" data-preset="stock_reader">Stock Reader</button>
    <button type="button" class="btn btn-sm" data-preset="tech_numbers">Technical &amp; Numbers</button>
    <button type="button" class="btn btn-sm" data-preset="fundamental">Fundamental Deep-Dive</button>
    <button type="button" class="btn btn-sm" data-preset="exec_minimal">Executive Brief</button>
    <button type="button" class="btn btn-sm btn-primary" id="wtResetBtn" style="margin-left:auto">Reset Default</button>
  </div>
  <div class="widget-group-title">Left Canvas · Charts &amp; Analysis</div>
  <div class="widget-toggle-grid">{left_cards_html}</div>
  <div class="widget-group-title">Right Rail · Watchlist, AI &amp; Filings</div>
  <div class="widget-toggle-grid">{right_cards_html}</div>
  <p class="xs muted" style="margin-top:12px" id="wtSaveStatus">Changes save automatically and apply instantly across your Workspace. You can also click the × button on any box directly in Workspace.</p>
</section>

<section class="panel" id="appearance-settings">
  <div class="panel-head">
    <div>
      <h2 class="panel-title">Display &amp; Appearance</h2>
      <p class="xs muted" style="margin-top:3px">Personalize contrast, interactive halftone background, and reading comfort.</p>
    </div>
    <div class="panel-head-right">
      <div class="tf-group" id="setSoundGroup" aria-label="Intro sound">
        <button type="button" class="tf-btn" data-set-sound="on">Sound On</button>
        <button type="button" class="tf-btn" data-set-sound="off">Muted</button>
      </div>
      <button type="button" class="btn btn-sm" id="replayIntroBtn" title="Replay the glowing-dots IDX Research intro animation">Replay Intro ↻</button>
    </div>
  </div>
  <div class="appearance-grid">
    <div class="appearance-card">
      <div>
        <div class="widget-toggle-name">Color Theme</div>
        <div class="widget-toggle-desc">Switch between matte obsidian dark and crisp light mode.</div>
      </div>
      <div class="tf-group" id="setThemeGroup">
        <button type="button" class="tf-btn" data-set-theme="dark">Dark Obsidian</button>
        <button type="button" class="tf-btn" data-set-theme="light">Light</button>
      </div>
    </div>
    <div class="appearance-card">
      <div>
        <div class="widget-toggle-name">Halftone Wave Background</div>
        <div class="widget-toggle-desc">Interactive glowing white dot-wave terrain behind glass panels.</div>
      </div>
      <div class="tf-group" id="setFxGroup">
        <button type="button" class="tf-btn" data-set-fx="on">Animated On</button>
        <button type="button" class="tf-btn" data-set-fx="off">Static Off</button>
      </div>
    </div>
    <div class="appearance-card">
      <div>
        <div class="widget-toggle-name">Text Size</div>
        <div class="widget-toggle-desc">Scale the entire dashboard typography for comfortable viewing.</div>
      </div>
      <div class="tf-group" id="setFontGroup">
        <button type="button" class="tf-btn" data-set-font="md">Standard</button>
        <button type="button" class="tf-btn" data-set-font="lg">Large</button>
        <button type="button" class="tf-btn" data-set-font="xl">Extra Large</button>
      </div>
    </div>
  </div>
</section>

<section class="panel" id="ai-keys">
  <div class="panel-head">
    <div>
      <h2 class="panel-title">{}</h2>
      <p class="xs muted" style="margin-top:3px;max-width:86ch">{}</p>
    </div>
    <div class="panel-head-right">
      {key_badge}
      <span class="badge">Local only · BYOK</span>
    </div>
  </div>
  <form method="post" action="/settings/save">
    <input type="hidden" name="lang" value="{lang_s}">
    <input type="hidden" name="provider" id="providerSelect" value="{}">
    <div class="widget-group-title">1. Choose LLM Provider</div>
    <div class="provider-grid" id="providerGrid">{provider_pills_html}</div>
    <div class="widget-group-title">2. Credentials &amp; Model</div>
    <div class="form-grid form-grid-settings">
      <div class="field">
        <label for="inpApiKey">{}</label>
        <input id="inpApiKey" name="api_key" type="password" autocomplete="off" placeholder="{}">
        <div class="hint">{}: <strong>{}</strong> · <a id="keyHelpLink" href="{}" target="_blank" rel="noopener"{}>Get API key ↗</a><span id="keyHelpNone"{}>No key needed for local endpoint</span></div>
      </div>
      <div class="field">
        <label for="inpModel">{}</label>
        <input id="inpModel" name="model" value="{}">
        <div class="hint">{}</div>
      </div>
      <div class="field">
        <label for="inpBaseUrl">{}</label>
        <input id="inpBaseUrl" name="base_url" value="{}" placeholder="Leave blank for provider default">
        <div class="hint">{}</div>
      </div>
      <div class="field">
        <label for="inpSearchProv">{}</label>
        <select id="inpSearchProv" name="search_provider">{sp_opts}</select>
        <div class="hint">{}</div>
      </div>
      <div class="field" style="grid-column:1/-1">
        <label for="inpSearchKey">{}</label>
        <input id="inpSearchKey" name="search_key" type="password" autocomplete="off" placeholder="{}">
      </div>
    </div>
    <label class="widget-toggle-card" style="margin-top:14px">
      <span class="widget-toggle-meta">
        <span class="widget-toggle-name">{}</span>
        <span class="widget-toggle-desc">Writes your key to local .env (gitignored, never leaves this machine).</span>
      </span>
      <span class="switch">
        <input type="checkbox" name="remember" value="1">
        <span class="switch-track"></span>
      </span>
    </label>
    <div class="actions" style="margin-top:14px">
      <button type="submit" class="btn btn-primary">{}</button>
      <button type="submit" class="btn" formaction="/settings/test">{}</button>
    </div>
  </form>
</section>
<div class="notice"><strong>{}</strong> {}</div>
</div>
<script>
(function(){{
  var ALL_IDS=(window.IDXWidgets&&window.IDXWidgets.getAllIds)?window.IDXWidgets.getAllIds():['overview','heatmap','capital','fin_flow','rsi','financials','peers','dcf_sandbox','layer2','layer3','exec_summary','watchlist','thesis_notes','layers_donut','ai_assistant','upload','news'];
  function syncCheckboxes(hiddenList){{
    var hset=new Set(hiddenList||[]);
    var active=0;
    document.querySelectorAll('.wt-checkbox').forEach(function(cb){{
      var on=!hset.has(cb.dataset.wtId);
      cb.checked=on;
      if(on)active++;
      var card=cb.closest('.widget-toggle-card');
      if(card)card.classList.toggle('is-on',on);
    }});
    var badge=document.getElementById('wtActiveCount');
    if(badge)badge.textContent=active+'/'+ALL_IDS.length+' active';
  }}
  function saveCurrent(msg){{
    var hidden=[];
    document.querySelectorAll('.wt-checkbox').forEach(function(cb){{
      if(!cb.checked)hidden.push(cb.dataset.wtId);
    }});
    syncCheckboxes(hidden);
    if(window.IDXWidgets)window.IDXWidgets.setHidden(hidden);
    var st=document.getElementById('wtSaveStatus');
    if(st)st.textContent=msg||'Saved! Your Workspace layout has been updated.';
  }}
  document.querySelectorAll('.wt-checkbox').forEach(function(cb){{
    cb.addEventListener('change',function(){{ saveCurrent('Saved! Workspace boxes updated.'); }});
  }});
  document.querySelectorAll('[data-preset]').forEach(function(btn){{
    btn.addEventListener('click',function(){{
      var key=btn.dataset.preset;
      if(window.IDXWidgets&&window.IDXWidgets.applyPreset){{
        window.IDXWidgets.applyPreset(key);
        syncCheckboxes(window.IDXWidgets.getHidden());
      }}
      var st=document.getElementById('wtSaveStatus');
      if(st)st.textContent='Applied "'+btn.textContent.trim()+'" role preset (visibility + box order synced).';
    }});
  }});
  var rb=document.getElementById('wtResetBtn');
  if(rb)rb.addEventListener('click',function(){{
    syncCheckboxes([]);
    if(window.IDXWidgets)window.IDXWidgets.resetAll();
    var st=document.getElementById('wtSaveStatus');
    if(st)st.textContent='All workspace boxes and default positions restored.';
  }});
  window.addEventListener('idx-widgets-synced',function(e){{ syncCheckboxes(e.detail||[]); }});
  if(window.IDXWidgets)syncCheckboxes(window.IDXWidgets.getHidden());

  // Appearance controls
  function refreshAppear(){{
    var th=document.documentElement.dataset.theme==='light'?'light':'dark';
    var fx=document.documentElement.dataset.fx==='off'?'off':'on';
    var fn=localStorage.getItem('idx-font')||'md';
    var sn=localStorage.getItem('idx-sound')==='off'?'off':'on';
    document.querySelectorAll('[data-set-theme]').forEach(function(b){{ b.classList.toggle('active',b.dataset.setTheme===th); }});
    document.querySelectorAll('[data-set-fx]').forEach(function(b){{ b.classList.toggle('active',b.dataset.setFx===fx); }});
    document.querySelectorAll('[data-set-font]').forEach(function(b){{ b.classList.toggle('active',b.dataset.setFont===fn); }});
    document.querySelectorAll('[data-set-sound]').forEach(function(b){{ b.classList.toggle('active',b.dataset.setSound===sn); }});
  }}
  document.querySelectorAll('[data-set-theme]').forEach(function(b){{
    b.addEventListener('click',function(){{
      var v=b.dataset.setTheme;
      document.documentElement.dataset.theme=v;
      localStorage.setItem('idx-theme',v);
      document.querySelectorAll('[data-set-sound]').forEach(function(b){{
    b.addEventListener('click',function(){{
      localStorage.setItem('idx-sound',b.dataset.setSound);
      refreshAppear();
    }});
  }});
  window.addEventListener('idx-sound-changed',refreshAppear);
  var riBtn=document.getElementById('replayIntroBtn');
  if(riBtn)riBtn.addEventListener('click',function(){{
    if(window.IDXReplayIntro)window.IDXReplayIntro();
  }});
  refreshAppear();
    }});
  }});
  document.querySelectorAll('[data-set-fx]').forEach(function(b){{
    b.addEventListener('click',function(){{
      var want=b.dataset.setFx;
      var cur=document.documentElement.dataset.fx==='off'?'off':'on';
      if(want!==cur){{
        var fxBtn=document.getElementById('fxBtn');
        if(fxBtn)fxBtn.click();
        else {{ document.documentElement.dataset.fx=want; localStorage.setItem('idx-fx',want); }}
      }}
      document.querySelectorAll('[data-set-sound]').forEach(function(b){{
    b.addEventListener('click',function(){{
      localStorage.setItem('idx-sound',b.dataset.setSound);
      refreshAppear();
    }});
  }});
  window.addEventListener('idx-sound-changed',refreshAppear);
  var riBtn=document.getElementById('replayIntroBtn');
  if(riBtn)riBtn.addEventListener('click',function(){{
    if(window.IDXReplayIntro)window.IDXReplayIntro();
  }});
  refreshAppear();
    }});
  }});
  document.querySelectorAll('[data-set-font]').forEach(function(b){{
    b.addEventListener('click',function(){{
      var v=b.dataset.setFont;
      localStorage.setItem('idx-font',v);
      if(v==='lg'||v==='xl')document.documentElement.dataset.font=v;
      else delete document.documentElement.dataset.font;
      document.querySelectorAll('[data-set-sound]').forEach(function(b){{
    b.addEventListener('click',function(){{
      localStorage.setItem('idx-sound',b.dataset.setSound);
      refreshAppear();
    }});
  }});
  window.addEventListener('idx-sound-changed',refreshAppear);
  var riBtn=document.getElementById('replayIntroBtn');
  if(riBtn)riBtn.addEventListener('click',function(){{
    if(window.IDXReplayIntro)window.IDXReplayIntro();
  }});
  refreshAppear();
    }});
  }});
  document.querySelectorAll('[data-set-sound]').forEach(function(b){{
    b.addEventListener('click',function(){{
      localStorage.setItem('idx-sound',b.dataset.setSound);
      refreshAppear();
    }});
  }});
  window.addEventListener('idx-sound-changed',refreshAppear);
  var riBtn=document.getElementById('replayIntroBtn');
  if(riBtn)riBtn.addEventListener('click',function(){{
    if(window.IDXReplayIntro)window.IDXReplayIntro();
  }});
  refreshAppear();

  // Provider pill switcher
  var hiddenProv=document.getElementById('providerSelect');
  var modelInp=document.getElementById('inpModel');
  var helpLink=document.getElementById('keyHelpLink');
  var helpNone=document.getElementById('keyHelpNone');
  var urls={{gemini:'https://aistudio.google.com/apikey',openai:'https://platform.openai.com/api-keys',anthropic:'https://console.anthropic.com/settings/keys',openrouter:'https://openrouter.ai/keys'}};
  function updProv(p,defModel){{
    if(hiddenProv)hiddenProv.value=p;
    document.querySelectorAll('.provider-pill').forEach(function(b){{ b.classList.toggle('is-active',b.dataset.prov===p); }});
    if(defModel&&modelInp)modelInp.value=defModel;
    var u=urls[p];
    if(helpLink&&helpNone){{
      if(u){{ helpLink.href=u; helpLink.style.display=''; helpNone.style.display='none'; }}
      else {{ helpLink.style.display='none'; helpNone.style.display=''; }}
    }}
  }}
  document.querySelectorAll('.provider-pill').forEach(function(b){{
    b.addEventListener('click',function(){{ updProv(b.dataset.prov,b.dataset.model); }});
  }});
}})();
</script>"##,
        pick("Customize Workspace", "Kustomisasi Workspace", lang),
        pick(
            "Toggle any research box on or off to build your ideal terminal layout. Hidden boxes can be restored anytime here.",
            "Aktifkan atau nonaktifkan kotak riset apa pun untuk menyusun tampilan terminal Anda. Kotak tersembunyi dapat dikembalikan kapan saja di sini.",
            lang
        ),
        pick("AI & Search API Keys (BYOK)", "Kunci API AI & Pencarian (BYOK)", lang),
        pick(
            "Optional: connect Gemini, OpenAI, Claude, OpenRouter, or local Ollama for AI narrative answers. Keys stay strictly on this machine.",
            "Opsional: hubungkan Gemini, OpenAI, Claude, OpenRouter, atau Ollama lokal untuk narasi AI. Kunci hanya tersimpan di perangkat ini.",
            lang
        ),
        esc(s.provider.as_str()),
        pick("API Key", "Kunci API", lang),
        pick("Paste key or leave blank to keep current", "Tempel kunci atau kosongkan untuk mempertahankan saat ini", lang),
        pick("Current", "Saat ini", lang),
        esc(&key_status),
        key_url,
        if key_url.is_empty() { " style=\"display:none\"" } else { "" },
        if key_url.is_empty() { "" } else { " style=\"display:none\"" },
        pick("Model", "Model", lang),
        esc(&s.model),
        pick("Pre-filled fast default; customize anytime for larger models.", "Default cepat terisi otomatis; ubah kapan saja untuk model lain.", lang),
        pick("Base URL (advanced / local)", "Base URL (lanjutan / lokal)", lang),
        esc(&s.base_url),
        pick("Only required for Ollama, OpenRouter, or custom OpenAI-compatible servers.", "Hanya diperlukan untuk Ollama, OpenRouter, atau server kustom.", lang),
        pick("Live Search Provider (optional)", "Provider Pencarian Langsung (opsional)", lang),
        pick("Yahoo Finance and IDX announcements already work without a search key.", "Yahoo Finance dan pengumuman IDX sudah berfungsi tanpa kunci pencarian.", lang),
        pick("Search API Key (optional)", "Kunci API Pencarian (opsional)", lang),
        pick("Paste Tavily or Brave key (optional)", "Tempel kunci Tavily atau Brave (opsional)", lang),
        pick("Remember key on this device", "Ingat kunci di perangkat ini", lang),
        pick("Save Settings", "Simpan Pengaturan", lang),
        pick("Test Connection", "Uji Koneksi", lang),
        pick("Key resolution order:", "Urutan resolusi kunci:", lang),
        pick("Settings page (this session) → environment variable → local .env file.", "Halaman pengaturan (sesi ini) → variabel lingkungan → berkas .env lokal.", lang),
        active_widgets = active_widgets,
        total_widgets = total_widgets,
        left_cards_html = left_cards_html,
        right_cards_html = right_cards_html,
        provider_pills_html = provider_pills_html,
        key_badge = key_badge,
        sp_opts = sp_opts,
    );
    Html(page_with_settings("Settings", lang, Some(&s), &body))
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
        let bt = b.trim();
        if bt.is_empty() || bt.starts_with("https://") || bt.starts_with("http://") {
            s.base_url = bt.to_string();
        }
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
    let mut s = state
        .settings
        .write()
        .unwrap_or_else(PoisonError::into_inner);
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
    let base = state
        .settings
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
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
    let mut pending_files: Vec<(String, String, Vec<u8>)> = Vec::new();
    let mut invalid_pdf_err: Option<String> = None;
    while let Ok(Some(field)) = multipart.next_field().await {
        let name = field.name().unwrap_or("").to_string();
        if name == "financial" || name == "annual" || name == "esg" {
            if let Some(fname) = field.file_name().map(|s| s.to_string()) {
                if !fname.is_empty() {
                    let bytes = field.bytes().await.unwrap_or_default();
                    if !bytes.is_empty() {
                        if !bytes.starts_with(b"%PDF-") {
                            invalid_pdf_err = Some(format!(
                                "Rejected '{}' — uploaded files must be valid PDF documents.",
                                sanitize_filename(&fname, "file")
                            ));
                        } else {
                            pending_files.push((name, fname, bytes.to_vec()));
                        }
                    }
                }
            }
        } else if let Ok(text) = field.text().await {
            match name.as_str() {
                "ticker" => {
                    let s = sanitize_ticker(&text);
                    if !s.is_empty() {
                        ticker = s;
                    }
                }
                "market" => market_s = text,
                "lang" => lang_s = Lang::parse(&text).as_str().to_string(),
                _ => {}
            }
        }
    }
    let market = if market_s.trim().to_uppercase() == "US" {
        Market::Us
    } else {
        Market::Idx
    };
    if let Some(err_msg) = invalid_pdf_err {
        let enc_e =
            percent_encoding::utf8_percent_encode(&err_msg, percent_encoding::NON_ALPHANUMERIC)
                .to_string();
        return Redirect::to(&format!(
            "/stock/{}?market={}&lang={}&err={}",
            ticker,
            market.as_str(),
            lang_s,
            enc_e
        ));
    }
    let mut saved_files: HashMap<String, std::path::PathBuf> = HashMap::new();
    for (name, fname, bytes) in pending_files {
        let dir = crate::paths::data_root().join("uploads").join(&ticker);
        let _ = tokio::fs::create_dir_all(&dir).await;
        let path = dir.join(format!(
            "{}_{}",
            name,
            sanitize_filename(&fname, &format!("{}.pdf", name))
        ));
        if tokio::fs::write(&path, &bytes).await.is_ok() {
            saved_files.insert(name, path);
        }
    }
    let job_id = new_job_with(
        &state,
        "Filing analysis",
        &ticker,
        &format!(
            "/stock/{}?market={}&lang={}",
            ticker.to_uppercase(),
            market.as_str(),
            lang_s
        ),
    );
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
        let settings = state2
            .settings
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let res = crate::analysis::analyze(&state2.db, &settings, &req).await;
        job_set(
            &state2,
            &job_id2,
            "Building searchable filing index & intelligence brief…",
            88,
        );
        let inf = lookup(&req.ticker, req.market)
            .unwrap_or_else(|| crate::tickers::generic(&req.ticker, market));
        index_and_distill_filings(
            state2.db.clone(),
            settings,
            inf.ticker.clone(),
            market,
            inf.name.clone(),
            inf.sector.clone(),
        )
        .await;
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
    AxPath(ticker_raw): AxPath<String>,
    Query(q): Query<Q>,
) -> Response {
    let ticker = sanitize_ticker(&ticker_raw);
    if ticker.is_empty() {
        return (StatusCode::BAD_REQUEST, "Invalid ticker").into_response();
    }
    let lang = lang_of(&q);
    let market = market_of(&q, &ticker);
    let settings = state
        .settings
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let req = crate::analysis::AnalysisRequest {
        ticker: ticker.clone(),
        market: Some(market),
        lang,
        use_llm: false,
        ..Default::default()
    };
    match crate::analysis::analyze(&state.db, &settings, &req).await {
        Ok(a) => {
            let narrative = crate::narrative::build(&settings, &a).await;
            let md = crate::analysis::render_markdown_with_narrative(&a, lang, Some(&narrative));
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
        Err(e) => analysis_error("report markdown", e),
    }
}

async fn report_pdf_dl(
    State(state): State<Arc<AppState>>,
    AxPath(ticker_raw): AxPath<String>,
    Query(q): Query<Q>,
) -> Response {
    let ticker = sanitize_ticker(&ticker_raw);
    if ticker.is_empty() {
        return (StatusCode::BAD_REQUEST, "Invalid ticker").into_response();
    }
    let lang = lang_of(&q);
    let market = market_of(&q, &ticker);
    let settings = state
        .settings
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let req = crate::analysis::AnalysisRequest {
        ticker: ticker.clone(),
        market: Some(market),
        lang,
        growth_override: q.growth.filter(|v| v.is_finite() && *v > -0.5 && *v < 1.0),
        wacc_override: q.wacc.filter(|v| v.is_finite() && *v > 0.02 && *v < 0.35),
        terminal_override: q
            .terminal
            .filter(|v| v.is_finite() && *v > -0.02 && *v < 0.12),
        use_llm: false,
        ..Default::default()
    };
    match crate::analysis::analyze(&state.db, &settings, &req).await {
        Ok(a) => {
            let secs = state
                .db
                .get_sections(&a.info.ticker, a.info.market)
                .unwrap_or_default();
            let risk_text = secs.get("risk").cloned().unwrap_or_default();
            let currency = a.latest.currency.clone();
            let source_summary = a.latest.source.clone();

            // One validated English narrative, cached by its inputs. The PDF
            // cache key hashes the whole payload with a stable generated_at,
            // so a change in any table, flag, or slot produces a fresh file.
            let narrative = crate::narrative::build(&settings, &a).await;
            let mut payload = serde_json::json!({
                "kind": "report",
                "ticker": a.info.ticker,
                "name": a.info.name,
                "market": a.info.market.as_str(),
                "sector": a.info.sector,
                "currency": currency,
                "source_summary": source_summary,
                "generated_at": "",
                "price": a.quote.as_ref().and_then(|x| x.price),
                "pe": a.consensus.as_ref().and_then(|c| c.trailing_pe.or(c.forward_pe)),
                "pbv": a.consensus.as_ref().and_then(|c| c.pbv),
                "ev_ebitda": a.consensus.as_ref().and_then(|c| c.ev_ebitda),
                "roe": a.ratios.last().and_then(|r| r.roe).or_else(|| a.consensus.as_ref().and_then(|c| c.roe)),
                "valuation": a.valuation,
                "assumptions": a.assumptions,
                "statements": a.statements,
                "ratios": a.ratios,
                "flags": a.flags,
                "peers": a.peers,
                "claims": a.claims,
                "risk_text": risk_text,
                "esg_issues": a.esg,
                "news": a.news,
                "narrative": narrative,
            });

            use sha2::{Digest, Sha256};
            let mut hasher = Sha256::new();
            hasher.update(b"report_v2");
            if let Ok(bytes) = serde_json::to_vec(&payload) {
                hasher.update(&bytes);
            }
            let h = hex::encode(hasher.finalize());
            let out_pdf = crate::paths::data_root().join("cache/pdfs").join(format!(
                "{}_report_{}.pdf",
                a.info.ticker,
                &h[..16]
            ));

            if !out_pdf.exists() {
                payload["generated_at"] =
                    serde_json::json!(chrono::Utc::now().format("%Y-%m-%d %H:%M UTC").to_string());
                if let Err(e) = crate::pdf_worker::render_filing_pdf(&payload, &out_pdf).await {
                    return internal_error("render report PDF", e);
                }
            }
            match tokio::fs::read(&out_pdf).await {
                Ok(bytes) => {
                    let mut headers = HeaderMap::new();
                    headers.insert(header::CONTENT_TYPE, "application/pdf".parse().unwrap());
                    headers.insert(
                        header::CONTENT_DISPOSITION,
                        format!(
                            "inline; filename=\"report_{}_{}.pdf\"",
                            a.info.ticker, a.latest.fiscal_year
                        )
                        .parse()
                        .unwrap(),
                    );
                    headers.insert(
                        header::CACHE_CONTROL,
                        "private, max-age=300".parse().unwrap(),
                    );
                    (StatusCode::OK, headers, bytes).into_response()
                }
                Err(e) => internal_error("read report PDF", e),
            }
        }
        Err(e) => analysis_error("report PDF analysis", e),
    }
}

async fn model_dl(
    State(state): State<Arc<AppState>>,
    AxPath(ticker_raw): AxPath<String>,
    Query(q): Query<Q>,
) -> Response {
    let ticker = sanitize_ticker(&ticker_raw);
    if ticker.is_empty() {
        return (StatusCode::BAD_REQUEST, "Invalid ticker").into_response();
    }
    let market = market_of(&q, &ticker);
    let settings = state
        .settings
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let req = crate::analysis::AnalysisRequest {
        ticker: ticker.clone(),
        market: Some(market),
        lang: Lang::En,
        growth_override: q.growth.filter(|v| v.is_finite() && *v > -0.5 && *v < 1.0),
        wacc_override: q.wacc.filter(|v| v.is_finite() && *v > 0.02 && *v < 0.35),
        terminal_override: q
            .terminal
            .filter(|v| v.is_finite() && *v > -0.02 && *v < 0.12),
        use_llm: false,
        ..Default::default()
    };
    match crate::analysis::analyze(&state.db, &settings, &req).await {
        Ok(a) => {
            let out_dir = crate::paths::outputs_dir();
            let _ = tokio::fs::create_dir_all(&out_dir).await;
            let path = out_dir
                .join(format!(
                    "model_{}_{}.xlsx",
                    a.info.ticker, a.latest.fiscal_year
                ))
                .to_string_lossy()
                .into_owned();
            let secs = state
                .db
                .get_sections(&a.info.ticker, a.info.market)
                .unwrap_or_default();
            let mut mda_text = secs.get("mda").cloned().unwrap_or_default();
            let mut risk_text = secs.get("risk").cloned().unwrap_or_default();
            let esg_text = secs.get("sustainability").cloned().unwrap_or_default();
            if a.info.market == Market::Us && mda_text.is_empty() {
                if let Some(cik) = a.info.cik.as_deref() {
                    if let Ok((m, r)) = crate::sec::fetch_filing_sections(cik).await {
                        if !m.trim().is_empty() {
                            let _ =
                                state
                                    .db
                                    .upsert_section(&a.info.ticker, a.info.market, "mda", &m);
                        }
                        if !r.trim().is_empty() {
                            let _ =
                                state
                                    .db
                                    .upsert_section(&a.info.ticker, a.info.market, "risk", &r);
                        }
                        mda_text = m;
                        risk_text = r;
                    }
                }
            }
            let ticker_hdr = a.info.ticker.clone();
            let year_hdr = a.latest.fiscal_year;
            let write_path = path.clone();
            // The xlsx writer is CPU + blocking file I/O: keep it off the async runtime.
            let written = tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<u8>> {
                crate::excel::write_full_model(&write_path, &a, &mda_text, &risk_text, &esg_text)?;
                Ok(std::fs::read(&write_path)?)
            })
            .await;
            match written {
                Ok(Ok(bytes)) => {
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
                            ticker_hdr, year_hdr
                        )
                        .parse()
                        .unwrap(),
                    );
                    (StatusCode::OK, headers, bytes).into_response()
                }
                Ok(Err(e)) => internal_error("write Excel model", e),
                Err(e) => internal_error("write Excel model task", e),
            }
        }
        Err(e) => analysis_error("Excel model analysis", e),
    }
}

async fn job_status(State(state): State<Arc<AppState>>, AxPath(id): AxPath<String>) -> Response {
    if let Some(j) = crate::jobs::get(&state.db, &id) {
        return axum::Json(serde_json::json!({
            "stage": j.stage,
            "pct": j.pct,
            "done": j.is_finished(),
            "error": j.error,
            "note": j.note,
            "status": j.status,
        }))
        .into_response();
    }
    // Fall back to the in-memory mirror for jobs created before persistence
    // was wired up in this process (or if a DB write failed).
    let jobs = state.jobs.lock().unwrap_or_else(PoisonError::into_inner);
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

/// Compact list backing the persistent topbar job indicator.
async fn jobs_active(State(state): State<Arc<AppState>>) -> Response {
    let jobs: Vec<serde_json::Value> = crate::jobs::active(&state.db)
        .into_iter()
        .map(|j| {
            serde_json::json!({
                "id": j.id,
                "kind": j.kind,
                "ticker": j.ticker,
                "href": j.href,
                "stage": j.stage,
                "pct": j.pct,
                "status": j.status,
                "error": j.error,
            })
        })
        .collect();
    axum::Json(serde_json::json!({ "jobs": jobs })).into_response()
}

async fn api_search(Query(q): Query<Q>) -> impl IntoResponse {
    let query = q.q.unwrap_or_default();
    let query = query.trim();
    if query.is_empty() {
        return axum::Json(crate::tickers::search_local("", None, 8));
    }
    let m_filter = q
        .market
        .as_deref()
        .and_then(|m| match m.trim().to_uppercase().as_str() {
            "IDX" => Some(Market::Idx),
            "US" => Some(Market::Us),
            _ => None,
        });
    let mut results = crate::tickers::search_local(query, m_filter, 8);
    let mut seen: std::collections::HashSet<(String, String)> = results
        .iter()
        .map(|h| (h.ticker.clone(), h.market.clone()))
        .collect();

    // Supplement with SEC EDGAR ~10k US ticker map (cached in memory) + live Yahoo Finance search concurrently
    let (sec_r, yahoo_hits) = tokio::join!(
        async {
            if matches!(m_filter, Some(Market::Idx)) {
                return Vec::new();
            }
            let ql = query.to_lowercase();
            let mut out: Vec<(i32, crate::tickers::SearchHit)> = Vec::new();
            if let Ok(map) = crate::sec::ticker_map().await {
                for (t, (_cik, name)) in &map {
                    let tl = t.to_lowercase();
                    let nl = name.to_lowercase();
                    let sc = if tl == ql {
                        950
                    } else if tl.starts_with(&ql) {
                        700
                    } else if nl.starts_with(&ql) {
                        550
                    } else if nl.contains(&ql) {
                        350
                    } else {
                        0
                    };
                    if sc > 0 {
                        out.push((
                            sc,
                            crate::tickers::SearchHit {
                                ticker: t.clone(),
                                name: name.clone(),
                                market: "US".to_string(),
                                exchange: "US".to_string(),
                                sector: "US Equity".to_string(),
                                is_private: false,
                                logo: format!("/api/logo/{t}"),
                            },
                        ));
                    }
                }
            }
            out.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.ticker.cmp(&b.1.ticker)));
            out.into_iter().take(6).map(|(_, h)| h).collect::<Vec<_>>()
        },
        crate::yahoo::search_yahoo_cached(query),
    );

    for hit in yahoo_hits.into_iter().chain(sec_r) {
        if let Some(mf) = m_filter {
            if hit.market != mf.as_str() {
                continue;
            }
        }
        let key = (hit.ticker.clone(), hit.market.clone());
        if seen.insert(key) {
            results.push(hit);
            if results.len() >= 10 {
                break;
            }
        }
    }
    axum::Json(results)
}

fn monogram_svg(ticker: &str) -> Vec<u8> {
    let letters: String = ticker
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(2)
        .collect::<String>()
        .to_uppercase();
    let letters = if letters.is_empty() {
        "?".to_string()
    } else {
        letters
    };
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><rect width="64" height="64" rx="12" fill="#181a1e"/><text x="32" y="40" text-anchor="middle" fill="#eceef0" font-family="ui-monospace,Consolas,monospace" font-size="24" font-weight="700">{letters}</text></svg>"##
    )
    .into_bytes()
}

async fn api_logo(AxPath(ticker_raw): AxPath<String>) -> Response {
    use std::sync::{Mutex, OnceLock};
    static MEM: OnceLock<Mutex<HashMap<String, (&'static str, Vec<u8>)>>> = OnceLock::new();
    let clean: String = ticker_raw
        .trim()
        .to_uppercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(16)
        .collect();
    if clean.is_empty() {
        return (
            [
                (header::CONTENT_TYPE, "image/svg+xml"),
                (header::CACHE_CONTROL, "public, max-age=86400"),
            ],
            monogram_svg("?"),
        )
            .into_response();
    }
    let cache = MEM.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(map) = cache.lock() {
        if let Some((ct, bytes)) = map.get(&clean) {
            return (
                [
                    (header::CONTENT_TYPE, *ct),
                    (header::CACHE_CONTROL, "public, max-age=86400"),
                ],
                bytes.clone(),
            )
                .into_response();
        }
    }
    let disk_path = crate::paths::data_root()
        .join("cache/logos")
        .join(format!("{clean}.png"));
    if let Ok(bytes) = tokio::fs::read(&disk_path).await {
        if bytes.len() > 100 {
            if let Ok(mut map) = cache.lock() {
                map.insert(clean.clone(), ("image/png", bytes.clone()));
            }
            return (
                [
                    (header::CONTENT_TYPE, "image/png"),
                    (header::CACHE_CONTROL, "public, max-age=86400"),
                ],
                bytes,
            )
                .into_response();
        }
    }

    // Resolve company domain (curated map -> cached Yahoo assetProfile -> quick Yahoo lookup)
    let mut domain = crate::tickers::domain_for(&clean)
        .or_else(|| crate::yahoo::cached_domain_from_profile(&clean));
    if domain.is_none() {
        let info_opt = lookup(&clean, None);
        let sym = info_opt
            .as_ref()
            .map(|i| i.yahoo_symbol.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| clean.clone());
        let _ = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            crate::yahoo::fetch_consensus_cached(&sym),
        )
        .await;
        domain = crate::yahoo::cached_domain_from_profile(&clean);
    }

    if let Some(dom) = domain {
        static LOGO_HTTP: OnceLock<reqwest::Client> = OnceLock::new();
        let cl = LOGO_HTTP.get_or_init(|| {
            reqwest::Client::builder()
                .connect_timeout(std::time::Duration::from_secs(3))
                .timeout(std::time::Duration::from_secs(4))
                .pool_max_idle_per_host(16)
                .build()
                .unwrap_or_default()
        });
        let candidates = [
            format!(
                "https://t2.gstatic.com/faviconV2?client=SOCIAL&type=FAVICON&fallback_opts=TYPE,SIZE,URL&url=https://www.{dom}&size=128"
            ),
            format!(
                "https://t2.gstatic.com/faviconV2?client=SOCIAL&type=FAVICON&fallback_opts=TYPE,SIZE,URL&url=https://{dom}&size=128"
            ),
            format!("https://www.google.com/s2/favicons?domain={dom}&sz=128"),
        ];
        for url in &candidates {
            if let Ok(resp) = cl.get(url).send().await {
                if resp.status().is_success() {
                    if let Ok(bytes) = resp.bytes().await {
                        if bytes.len() > 160 {
                            let vec_b = bytes.to_vec();
                            let _ = tokio::fs::create_dir_all(
                                crate::paths::data_root().join("cache/logos"),
                            )
                            .await;
                            let _ = tokio::fs::write(&disk_path, &vec_b).await;
                            if let Ok(mut map) = cache.lock() {
                                map.insert(clean.clone(), ("image/png", vec_b.clone()));
                            }
                            return (
                                [
                                    (header::CONTENT_TYPE, "image/png"),
                                    (header::CACHE_CONTROL, "public, max-age=86400"),
                                ],
                                vec_b,
                            )
                                .into_response();
                        }
                    }
                }
            }
        }
    }

    let svg = monogram_svg(&clean);
    if let Ok(mut map) = cache.lock() {
        map.insert(clean, ("image/svg+xml", svg.clone()));
    }
    (
        [
            (header::CONTENT_TYPE, "image/svg+xml"),
            (header::CACHE_CONTROL, "public, max-age=3600"),
        ],
        svg,
    )
        .into_response()
}

async fn serve_pdf(AxPath((ticker_raw, filename_raw)): AxPath<(String, String)>) -> Response {
    let ticker: String = ticker_raw
        .trim()
        .to_uppercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(16)
        .collect();
    let filename = percent_encoding::percent_decode_str(&filename_raw)
        .decode_utf8_lossy()
        .to_string();
    if ticker.is_empty()
        || filename.is_empty()
        || filename.contains('/')
        || filename.contains('\\')
        || filename.contains("..")
        || filename.contains('\0')
        || !filename.to_ascii_lowercase().ends_with(".pdf")
    {
        return (StatusCode::BAD_REQUEST, "Invalid PDF path").into_response();
    }
    let root = crate::paths::data_root();
    let candidates = [
        root.join("raw").join(&ticker).join(&filename),
        root.join("uploads").join(&ticker).join(&filename),
    ];
    for path in &candidates {
        if let Ok(bytes) = tokio::fs::read(path).await {
            let safe_disp: String = filename
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || "._- ".contains(*c))
                .collect();
            let mut headers = HeaderMap::new();
            headers.insert(header::CONTENT_TYPE, "application/pdf".parse().unwrap());
            headers.insert(
                header::CONTENT_DISPOSITION,
                format!("inline; filename=\"{}\"", safe_disp)
                    .parse()
                    .unwrap(),
            );
            headers.insert(
                header::CACHE_CONTROL,
                "private, max-age=300".parse().unwrap(),
            );
            return (StatusCode::OK, headers, bytes).into_response();
        }
    }
    (StatusCode::NOT_FOUND, "PDF not found on this device").into_response()
}

/// Serve ONLY real downloaded or uploaded official company filing PDFs on disk.
/// Never fabricates a synthetic summary PDF in place of a real company filing.
async fn serve_filing_pdf(
    State(_state): State<Arc<AppState>>,
    AxPath((ticker_raw, kind_raw)): AxPath<(String, String)>,
    Query(q): Query<Q>,
) -> Response {
    let kind = kind_raw.trim().to_lowercase();
    if !matches!(kind.as_str(), "financial" | "annual" | "esg") {
        return (StatusCode::BAD_REQUEST, "Unsupported filing kind").into_response();
    }
    let ticker_clean = sanitize_ticker(&ticker_raw);
    if ticker_clean.is_empty() {
        return (StatusCode::BAD_REQUEST, "Invalid ticker").into_response();
    }
    let (info, _market) = resolve_ticker_and_market(&q, &ticker_clean).await;
    let ticker = sanitize_ticker(&info.ticker);
    if ticker.is_empty() {
        return (StatusCode::BAD_REQUEST, "Invalid ticker").into_response();
    }

    let keys: &[&str] = match kind.as_str() {
        "financial" => &["_financial", "financial_", "auto_financial", "keuangan"],
        "annual" => &["_annual", "annual_", "tahunan"],
        _ => &["_esg", "esg_", "sustain", "keberlanjutan"],
    };
    let mut local_candidates: Vec<std::path::PathBuf> = Vec::new();
    let root = crate::paths::data_root();
    for dir_s in [
        root.join("raw").join(&ticker),
        root.join("uploads").join(&ticker),
    ] {
        if let Ok(mut rd) = tokio::fs::read_dir(&dir_s).await {
            while let Ok(Some(e)) = rd.next_entry().await {
                let p = e.path();
                if p.extension()
                    .and_then(|x| x.to_str())
                    .map(|x| x.eq_ignore_ascii_case("pdf"))
                    .unwrap_or(false)
                {
                    let nl = p
                        .file_name()
                        .map(|n| n.to_string_lossy().to_lowercase())
                        .unwrap_or_default();
                    if nl.ends_with(".part.pdf") || nl.ends_with(".raw.pdf") {
                        continue;
                    }
                    if keys.iter().any(|k| nl.contains(k)) {
                        local_candidates.push(p);
                    }
                }
            }
        }
    }
    local_candidates.sort();
    local_candidates.reverse(); // latest year first
    if let Some(local_p) = local_candidates.first() {
        if let Ok(bytes) = tokio::fs::read(local_p).await {
            if bytes.starts_with(b"%PDF") {
                let fname = local_p
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| format!("{ticker}_{kind}.pdf"));
                let safe_disp: String = fname
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric() || "._- ".contains(*c))
                    .collect();
                let mut headers = HeaderMap::new();
                headers.insert(header::CONTENT_TYPE, "application/pdf".parse().unwrap());
                headers.insert(
                    header::CONTENT_DISPOSITION,
                    format!("inline; filename=\"{safe_disp}\"").parse().unwrap(),
                );
                headers.insert(
                    header::CACHE_CONTROL,
                    "private, max-age=300".parse().unwrap(),
                );
                return (StatusCode::OK, headers, bytes).into_response();
            }
        }
    }

    (
        StatusCode::NOT_FOUND,
        format!(
            "Official {kind} PDF for {ticker} is not downloaded yet. Click 'Auto-download filings' or upload the official company PDF in the Upload & Filings panel."
        ),
    )
        .into_response()
}

#[derive(Deserialize)]
struct WatchlistPayload {
    ticker: String,
    #[serde(default)]
    market: Option<String>,
}

async fn api_watchlist_add(
    State(state): State<Arc<AppState>>,
    axum::Json(body): axum::Json<WatchlistPayload>,
) -> impl IntoResponse {
    let raw = body.ticker.trim().to_uppercase();
    if raw.is_empty() {
        return axum::Json(serde_json::json!({"ok": false, "error": "empty ticker"}));
    }
    let q_hint = Q {
        market: body.market.clone(),
        ..Default::default()
    };
    let (info, market) = resolve_ticker_and_market(&q_hint, &raw).await;
    let _ = state.db.add_watch(&info.ticker, market);
    let quote = if info.is_private {
        None
    } else {
        crate::yahoo::fetch_quote_light_cached(&info.yahoo_symbol)
            .await
            .ok()
    };
    let name = if info.name != info.ticker {
        info.name.clone()
    } else {
        quote
            .as_ref()
            .map(|x| x.name.clone())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| info.ticker.clone())
    };
    let currency = quote
        .as_ref()
        .map(|x| x.currency.clone())
        .filter(|c| !c.is_empty())
        .unwrap_or_else(|| market.currency().to_string());
    axum::Json(serde_json::json!({
        "ok": true,
        "ticker": info.ticker,
        "market": market.as_str(),
        "name": name,
        "price": quote.as_ref().and_then(|x| x.price),
        "change_pct": quote.as_ref().and_then(|x| x.change_pct),
        "currency": currency,
        "logo": format!("/api/logo/{}", info.ticker),
    }))
}

async fn api_watchlist_remove(
    State(state): State<Arc<AppState>>,
    axum::Json(body): axum::Json<WatchlistPayload>,
) -> impl IntoResponse {
    let t = body.ticker.trim().to_uppercase();
    if !t.is_empty() {
        let _ = state.db.remove_watch(&t);
    }
    axum::Json(serde_json::json!({"ok": true, "ticker": t}))
}

#[derive(Deserialize)]
struct WidgetPrefsPayload {
    #[serde(default)]
    hidden: Vec<String>,
    #[serde(default)]
    layout: Option<serde_json::Value>,
}

async fn api_get_widgets(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    let hidden: Vec<String> = state
        .db
        .get_pref("hidden_widgets")
        .and_then(|raw| serde_json::from_str::<Vec<String>>(&raw).ok())
        .unwrap_or_default();
    let layout: Option<serde_json::Value> = state
        .db
        .get_pref("workspace_layout")
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok());
    axum::Json(serde_json::json!({"ok": true, "hidden": hidden, "layout": layout}))
}

async fn api_set_widgets(
    State(state): State<Arc<AppState>>,
    axum::Json(body): axum::Json<WidgetPrefsPayload>,
) -> impl IntoResponse {
    let mut clean: Vec<String> = body
        .hidden
        .into_iter()
        .map(|s| {
            s.chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
                .take(32)
                .collect::<String>()
        })
        .filter(|s| !s.is_empty())
        .collect();
    clean.sort();
    clean.dedup();
    if let Ok(json_s) = serde_json::to_string(&clean) {
        let _ = state.db.set_pref("hidden_widgets", &json_s);
    }
    if let Some(ref lay) = body.layout {
        if let Ok(lay_s) = serde_json::to_string(lay) {
            if lay_s.len() < 4096 {
                let _ = state.db.set_pref("workspace_layout", &lay_s);
            }
        }
    }
    axum::Json(serde_json::json!({"ok": true, "hidden": clean, "layout": body.layout}))
}

#[derive(Deserialize)]
struct QaPayload {
    ticker: String,
    #[serde(default)]
    market: Option<String>,
    question: String,
}

const QA_SYSTEM_PROMPT: &str = "You are an institutional equity research analyst. Answer concisely using ONLY the supplied verified financial metrics, pre-analyzed Filing Intelligence Brief, and exact page-cited passages. Cite sources inline like [Statements], [Annual p.26], or [ESG p.18]. Never fabricate numbers. Not investment advice.";

struct PreparedQa {
    prompt: String,
    fallback_answer: String,
    layers: String,
    brief_tag: &'static str,
    brief_label: &'static str,
    prep_ms: u128,
}

/// Instant (<5ms) zero-network-wait QA context assembly strictly from SQLite + in-memory caches.
async fn prepare_qa_instant(
    state: &Arc<AppState>,
    ticker_clean: &str,
    market_hint: Option<String>,
    question: &str,
) -> PreparedQa {
    let t0 = std::time::Instant::now();
    let market_opt = market_hint.as_deref().map(|m| {
        if m.trim().eq_ignore_ascii_case("US") {
            Market::Us
        } else {
            Market::Idx
        }
    });
    let info = lookup(ticker_clean, market_opt)
        .or_else(|| lookup(ticker_clean, None))
        .unwrap_or_else(|| {
            crate::tickers::generic(ticker_clean, market_opt.unwrap_or(Market::Idx))
        });
    let market = info.market;

    let mut statements = if info.is_private {
        Vec::new()
    } else {
        state
            .db
            .get_statements(&info.ticker, market)
            .unwrap_or_default()
    };
    statements.sort_by(|a, b| a.period_end.cmp(&b.period_end));
    statements.dedup_by(|a, b| a.period_end == b.period_end);

    let secs = if info.is_private {
        HashMap::new()
    } else {
        state
            .db
            .get_sections(&info.ticker, market)
            .unwrap_or_default()
    };
    let mda_text = secs.get("mda").cloned().unwrap_or_default();
    let risk_text = secs.get("risk").cloned().unwrap_or_default();
    let sustainability_text = secs.get("sustainability").cloned().unwrap_or_default();

    let filing_brief = if info.is_private {
        None
    } else {
        state
            .db
            .get_filing_brief(&info.ticker, market)
            .ok()
            .flatten()
    };
    let fts_chunks = if info.is_private {
        Vec::new()
    } else {
        state
            .db
            .search_doc_chunks(&info.ticker, market, question, 3)
            .unwrap_or_default()
    };

    // Trigger non-blocking background indexing if PDFs exist on disk without an index yet
    if !info.is_private
        && filing_brief.is_none()
        && !find_latest_local_pdfs(&info.ticker).await.is_empty()
    {
        let db_bg = state.db.clone();
        let st_bg = state
            .settings
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let t_bg = info.ticker.clone();
        let n_bg = info.name.clone();
        let s_bg = info.sector.clone();
        tokio::spawn(async move {
            index_and_distill_filings(db_bg, st_bg, t_bg, market, n_bg, s_bg).await;
        });
    }

    // Instant 0ms memory-cache peeks (ZERO Yahoo / SEC network calls during chat!)
    let quote_r = if info.is_private {
        None
    } else {
        crate::yahoo::peek_quote_cached(&info.yahoo_symbol)
    };
    let cons_r = if info.is_private {
        None
    } else {
        crate::yahoo::peek_consensus_cached(&info.yahoo_symbol)
    };
    let peer_median = instant_peer_median(&info, &state.db);

    let ratios_all = crate::ratios::compute_all(&statements);
    let latest_r = ratios_all.last().cloned().unwrap_or_default();
    let flags = match statements.last() {
        Some(last_s) => {
            let prev = if statements.len() >= 2 {
                Some(&statements[statements.len() - 2])
            } else {
                None
            };
            crate::ratios::flags(last_s, &latest_r, prev)
        }
        None => Vec::new(),
    };
    let tech = match &quote_r {
        Some(qv) => crate::yahoo::technicals(&qv.closes),
        None => Technicals::default(),
    };
    let claims = crate::esg::extract_claims(&mda_text, latest_r.revenue_growth);
    let esg_issues = crate::esg::scan_esg(
        &info.sector,
        &[
            sustainability_text.as_str(),
            mda_text.as_str(),
            risk_text.as_str(),
        ],
    );
    let ctx = FilingQaContext {
        info: &info,
        quote: quote_r.as_ref(),
        consensus: cons_r.as_ref(),
        statements: &statements,
        lr: &latest_r,
        flags: &flags,
        peer_median: &peer_median,
        claims: &claims,
        esg_issues: &esg_issues,
        tech: &tech,
        mda_text: &mda_text,
        risk_text: &risk_text,
        sustainability_text: &sustainability_text,
        filing_brief: filing_brief.as_ref(),
        fts_chunks: &fts_chunks,
    };
    let layers = filing_layers_badge(&ctx);
    let (brief_tag, brief_label) = match &filing_brief {
        Some(b) if !b.ai_brief.trim().is_empty() => ("Hybrid Brief + FTS5", "Hybrid Brief"),
        Some(b) if !b.local_brief.trim().is_empty() => ("Local Brief + FTS5", "Local Brief"),
        _ => ("Sections", "Sections"),
    };
    let prompt = build_filing_llm_prompt(&ctx, question);
    let fallback_answer = deterministic_qa_grounded(&ctx, question);
    let prep_ms = t0.elapsed().as_millis();

    PreparedQa {
        prompt,
        fallback_answer,
        layers,
        brief_tag,
        brief_label,
        prep_ms,
    }
}

async fn api_qa(
    State(state): State<Arc<AppState>>,
    axum::Json(body): axum::Json<QaPayload>,
) -> impl IntoResponse {
    let ticker_clean = sanitize_ticker(&body.ticker);
    let question = body.question.trim().chars().take(600).collect::<String>();
    if ticker_clean.is_empty() || question.is_empty() {
        return axum::Json(serde_json::json!({
            "ok": false,
            "error": "ticker and question are required"
        }));
    }
    let prep = prepare_qa_instant(&state, &ticker_clean, body.market.clone(), &question).await;
    let settings_now = state
        .settings
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let (answer, mode) = if settings_now.has_key() {
        match crate::llm::complete(&settings_now, QA_SYSTEM_PROMPT, &prep.prompt, 650).await {
            Ok(t) if !t.trim().is_empty() => (
                t,
                format!(
                    "BYOK · {} · {} · {}ms prep",
                    settings_now.provider.as_str(),
                    prep.brief_tag,
                    prep.prep_ms
                ),
            ),
            _ => (
                prep.fallback_answer,
                format!("Grounded · {} · {}ms prep", prep.brief_tag, prep.prep_ms),
            ),
        }
    } else {
        (
            prep.fallback_answer,
            format!("Grounded · {} · {}ms prep", prep.brief_tag, prep.prep_ms),
        )
    };
    axum::Json(serde_json::json!({
        "ok": true,
        "answer_html": render_chat_md(&answer),
        "mode": mode,
        "layers": prep.layers,
        "prep_ms": prep.prep_ms,
    }))
}

/// Live SSE streaming AI Assistant endpoint (`POST /api/qa/stream`).
/// Streams `meta`, incremental `delta` token chunks, and final sanitized `done` HTML.
async fn api_qa_stream(
    State(state): State<Arc<AppState>>,
    axum::Json(body): axum::Json<QaPayload>,
) -> Sse<impl futures_util::Stream<Item = std::result::Result<Event, std::convert::Infallible>>> {
    let ticker_clean = sanitize_ticker(&body.ticker);
    let question = body.question.trim().chars().take(600).collect::<String>();
    let (tx, rx) = tokio::sync::mpsc::channel::<Event>(64);

    if ticker_clean.is_empty() || question.is_empty() {
        let _ = tx
            .send(Event::default().event("error").data(
                serde_json::json!({"message": "ticker and question are required"}).to_string(),
            ))
            .await;
    } else {
        let state2 = state.clone();
        let market_hint = body.market.clone();
        tokio::spawn(async move {
            let prep = prepare_qa_instant(&state2, &ticker_clean, market_hint, &question).await;
            let settings_now = state2
                .settings
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();

            // Attempt live provider token streaming if a BYOK API key is configured
            if settings_now.has_key() {
                let mode_str = format!(
                    "BYOK · {} · {} · {}ms prep",
                    settings_now.provider.as_str(),
                    prep.brief_tag,
                    prep.prep_ms
                );
                match crate::llm::complete_stream(
                    &settings_now,
                    QA_SYSTEM_PROMPT,
                    &prep.prompt,
                    650,
                )
                .await
                {
                    Ok(mut llm_rx) => {
                        let _ = tx
                            .send(
                                Event::default().event("meta").data(
                                    serde_json::json!({
                                        "mode": mode_str,
                                        "layers": prep.layers,
                                        "brief_label": prep.brief_label,
                                        "prep_ms": prep.prep_ms,
                                    })
                                    .to_string(),
                                ),
                            )
                            .await;
                        let mut full = String::new();
                        while let Some(chunk_res) = llm_rx.recv().await {
                            if let Ok(delta) = chunk_res {
                                if !delta.is_empty() {
                                    full.push_str(&delta);
                                    let ev = Event::default()
                                        .event("delta")
                                        .data(serde_json::json!({"text": delta}).to_string());
                                    if tx.send(ev).await.is_err() {
                                        return;
                                    }
                                }
                            }
                        }
                        if !full.trim().is_empty() {
                            let _ = tx
                                .send(
                                    Event::default().event("done").data(
                                        serde_json::json!({
                                            "answer_html": render_chat_md(&full),
                                            "mode": mode_str,
                                        })
                                        .to_string(),
                                    ),
                                )
                                .await;
                            return;
                        }
                    }
                    Err(_) => {
                        // Fall through cleanly to grounded streaming below
                    }
                }
            }

            // Grounded deterministic streaming (instant offline/no-key or LLM fallback)
            let mode_str = format!("Grounded · {} · {}ms prep", prep.brief_tag, prep.prep_ms);
            let _ = tx
                .send(
                    Event::default().event("meta").data(
                        serde_json::json!({
                            "mode": mode_str,
                            "layers": prep.layers,
                            "brief_label": prep.brief_label,
                            "prep_ms": prep.prep_ms,
                        })
                        .to_string(),
                    ),
                )
                .await;

            // Stream word-groups smoothly (~16ms pacing) so live typing feels crisp & responsive
            let answer = prep.fallback_answer;
            let mut pos = 0usize;
            let bytes = answer.as_bytes();
            while pos < answer.len() {
                let mut end = (pos + 22).min(answer.len());
                while end < answer.len() && !answer.is_char_boundary(end) {
                    end += 1;
                }
                while end < answer.len()
                    && bytes[end] != b' '
                    && bytes[end] != b'\n'
                    && end - pos < 36
                {
                    end += 1;
                    while end < answer.len() && !answer.is_char_boundary(end) {
                        end += 1;
                    }
                }
                let piece = &answer[pos..end];
                pos = end;
                let ev = Event::default()
                    .event("delta")
                    .data(serde_json::json!({"text": piece}).to_string());
                if tx.send(ev).await.is_err() {
                    return;
                }
                tokio::time::sleep(std::time::Duration::from_millis(16)).await;
            }
            let _ = tx
                .send(
                    Event::default().event("done").data(
                        serde_json::json!({
                            "answer_html": render_chat_md(&answer),
                            "mode": mode_str,
                        })
                        .to_string(),
                    ),
                )
                .await;
        });
    }

    let stream = futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|ev| (Ok(ev), rx))
    });
    Sse::new(stream).keep_alive(KeepAlive::default())
}

#[derive(Deserialize)]
struct NotePayload {
    #[serde(default)]
    market: Option<String>,
    #[serde(default)]
    target_buy: Option<f64>,
    #[serde(default)]
    thesis: String,
}

async fn api_notes_get(
    State(state): State<Arc<AppState>>,
    AxPath(ticker_raw): AxPath<String>,
    Query(q): Query<Q>,
) -> impl IntoResponse {
    let ticker = sanitize_ticker(&ticker_raw);
    if ticker.is_empty() {
        return axum::Json(serde_json::json!({"ok": false}));
    }
    let market = market_of(&q, &ticker);
    let key = format!("note:{}:{}", market.as_str(), ticker);
    let val = state
        .db
        .get_pref(&key)
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
        .unwrap_or_else(|| serde_json::json!({"target_buy": null, "thesis": "", "updated_at": ""}));
    axum::Json(serde_json::json!({
        "ok": true,
        "ticker": ticker,
        "market": market.as_str(),
        "note": val,
    }))
}

async fn api_notes_save(
    State(state): State<Arc<AppState>>,
    AxPath(ticker_raw): AxPath<String>,
    axum::Json(body): axum::Json<NotePayload>,
) -> impl IntoResponse {
    let ticker = sanitize_ticker(&ticker_raw);
    if ticker.is_empty() {
        return axum::Json(serde_json::json!({"ok": false, "error": "invalid ticker"}));
    }
    let mkt = match body
        .market
        .as_deref()
        .map(|s| s.trim().to_uppercase())
        .as_deref()
    {
        Some("US") => Market::Us,
        Some("IDX") => Market::Idx,
        _ => lookup(&ticker, None)
            .map(|i| i.market)
            .unwrap_or(Market::Idx),
    };
    let target_buy = body
        .target_buy
        .filter(|v| v.is_finite() && *v > 0.0 && *v < 1e12);
    let thesis: String = body.thesis.chars().take(4000).collect();
    let updated_at = chrono::Utc::now().format("%Y-%m-%d %H:%M UTC").to_string();
    let key = format!("note:{}:{}", mkt.as_str(), ticker);
    let val = serde_json::json!({
        "target_buy": target_buy,
        "thesis": thesis,
        "updated_at": updated_at,
    });
    if let Ok(raw) = serde_json::to_string(&val) {
        let _ = state.db.set_pref(&key, &raw);
    }
    axum::Json(serde_json::json!({
        "ok": true,
        "ticker": ticker,
        "market": mkt.as_str(),
        "updated_at": updated_at,
    }))
}

async fn health() -> impl IntoResponse {
    axum::Json(serde_json::json!({"ok": true, "service": "idxresearch"}))
}

async fn style_route() -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "text/css")], CSS)
}

async fn nav_js_route() -> impl IntoResponse {
    (
        [(
            header::CONTENT_TYPE,
            "application/javascript; charset=utf-8",
        )],
        NAV_JS,
    )
}

async fn halftone_js_route() -> impl IntoResponse {
    (
        [(
            header::CONTENT_TYPE,
            "application/javascript; charset=utf-8",
        )],
        HALFTONE_JS,
    )
}

async fn favicon_route() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "image/svg+xml"),
            (header::CACHE_CONTROL, "public, max-age=86400"),
        ],
        FAVICON_SVG,
    )
}

async fn font_route(AxPath(file): AxPath<String>) -> Response {
    let bytes: &[u8] = match file.as_str() {
        "plex-sans-var.woff2" => FONT_SANS,
        "plex-mono-400.woff2" => FONT_MONO_400,
        "plex-mono-500.woff2" => FONT_MONO_500,
        "plex-mono-600.woff2" => FONT_MONO_600,
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    ([(header::CONTENT_TYPE, "font/woff2")], bytes).into_response()
}

/// Where the desktop app should land after the intro: the last workspace the
/// user opened, else the same BBCA default as the top-nav Workspace link.
/// The stored value is untrusted (it round-trips through SQLite), so the
/// ticker is sanitized and the market is mapped to a known enum before it
/// goes anywhere near a redirect.
#[cfg(test)]
fn workspace_target(last: Option<&str>) -> String {
    workspace_target_lang(last, None)
}

fn workspace_target_lang(last: Option<&str>, lang: Option<&str>) -> String {
    let parsed = last
        .and_then(|raw| raw.split_once('|'))
        .map(|(t, m)| (sanitize_ticker(t), m));
    let (ticker, market) = parsed
        .filter(|(t, _)| !t.is_empty())
        .map(|(t, m)| {
            let market = if m.eq_ignore_ascii_case("US") {
                Market::Us
            } else {
                Market::Idx
            };
            (t, market)
        })
        .unwrap_or_else(|| ("BBCA".to_string(), Market::Idx));
    let base = format!("/stock/{ticker}?market={}", market.as_str());
    match lang {
        Some(l) => format!("{base}&lang={}", Lang::parse(l).as_str()),
        None => base,
    }
}

async fn workspace_entry(State(state): State<Arc<AppState>>, Query(q): Query<Q>) -> Redirect {
    let last = state.db.get_pref("workspace:last");
    Redirect::to(&workspace_target_lang(last.as_deref(), q.lang.as_deref()))
}

pub fn app(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/", get(home))
        .route("/workspace", get(workspace_entry))
        .route("/stock/{ticker}", get(stock_page))
        .route("/comps", get(comps_page))
        .route("/settings", get(settings_page))
        .route("/settings/save", post(settings_save))
        .route("/settings/test", post(settings_test))
        .route("/upload", post(upload))
        .route("/auto-download", post(auto_download))
        .route("/report/{ticker}", get(report_dl))
        .route("/report-pdf/{ticker}", get(report_pdf_dl))
        .route("/model/{ticker}", get(model_dl))
        .route("/job/{id}/status", get(job_status))
        .route("/jobs/active", get(jobs_active))
        .route("/api/search", get(api_search))
        .route("/api/logo/{ticker}", get(api_logo))
        .route("/api/qa", post(api_qa))
        .route("/api/qa/stream", post(api_qa_stream))
        .route(
            "/api/notes/{ticker}",
            get(api_notes_get).post(api_notes_save),
        )
        .route("/api/watchlist/add", post(api_watchlist_add))
        .route("/api/watchlist/remove", post(api_watchlist_remove))
        .route(
            "/api/prefs/widgets",
            get(api_get_widgets).post(api_set_widgets),
        )
        .route("/pdf/{ticker}/{filename}", get(serve_pdf))
        .route("/filing-pdf/{ticker}/{kind}", get(serve_filing_pdf))
        .route("/health", get(health))
        .route("/favicon.svg", get(favicon_route))
        .route("/style.css", get(style_route))
        .route("/nav.js", get(nav_js_route))
        .route("/halftone.js", get(halftone_js_route))
        .route("/fonts/{file}", get(font_route))
        .layer(DefaultBodyLimit::max(100 * 1024 * 1024))
        .layer(middleware::from_fn(partial_nav))
        .layer(middleware::from_fn(security_headers))
        .layer(middleware::from_fn(same_origin_guard))
        .with_state(state)
}

/// Shared state for the router, without touching the network or the disk.
pub fn state(db: Db, settings: Settings) -> Arc<AppState> {
    // Jobs are rows in SQLite now: anything still "running" from a previous
    // process is stale, and old finished rows can be pruned.
    if let Err(e) = crate::jobs::mark_interrupted(&db) {
        eprintln!("[web] mark interrupted jobs: {e}");
    }
    crate::jobs::prune(&db);
    Arc::new(AppState {
        db,
        settings: std::sync::RwLock::new(settings),
        jobs: std::sync::Mutex::new(std::collections::HashMap::new()),
    })
}

fn narrative_inflight() -> &'static std::sync::Mutex<std::collections::HashSet<String>> {
    static INFLIGHT: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<String>>> =
        std::sync::OnceLock::new();
    INFLIGHT.get_or_init(|| std::sync::Mutex::new(std::collections::HashSet::new()))
}

/// Pre-build the AI report narrative in the background when a workspace page
/// is viewed. One task per ticker/market/model; the cached disk result makes
/// the eventual PDF download instant.
fn spawn_narrative_warm(
    state: &Arc<AppState>,
    settings: &Settings,
    ticker: &str,
    market: Market,
    lang: Lang,
) {
    if !settings.has_key() {
        return;
    }
    let key = format!(
        "{}|{}|{}|{}",
        ticker,
        market.as_str(),
        settings.provider.as_str(),
        settings.model.trim()
    );
    {
        let mut guard = narrative_inflight()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if !guard.insert(key.clone()) {
            return;
        }
    }
    let state = state.clone();
    let settings = settings.clone();
    let ticker = ticker.to_string();
    tokio::spawn(async move {
        let req = crate::analysis::AnalysisRequest {
            ticker: ticker.clone(),
            market: Some(market),
            lang,
            use_llm: false,
            ..Default::default()
        };
        if let Ok(a) = crate::analysis::analyze(&state.db, &settings, &req).await {
            let _ = crate::narrative::build(&settings, &a).await;
        }
        let mut guard = narrative_inflight()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        guard.remove(&key);
    });
}

/// Warm the caches the first page needs. Call from inside a Tokio runtime.
pub fn spawn_prewarm() {
    tokio::spawn(async {
        let _ = tokio::join!(
            crate::sec::ticker_map(),
            crate::yahoo::fetch_quote_cached("^JKSE"),
            crate::yahoo::fetch_quote_cached("^NYA"),
            crate::yahoo::fetch_quote_cached("^GSPC"),
            crate::yahoo::fetch_quote_cached("BBCA.JK"),
            crate::yahoo::fetch_consensus_cached("BBCA.JK"),
        );
    });
}

/// Serve the router on an already-bound listener. Used by the CLI and by the
/// desktop shell, which binds an ephemeral port and loads it in a webview.
pub async fn serve_on(listener: tokio::net::TcpListener, state: Arc<AppState>) -> Result<()> {
    axum::serve(listener, app(state))
        .await
        .map_err(|e| anyhow::anyhow!("server error: {e}"))
}

pub async fn serve(
    db: Db,
    settings: Settings,
    host: String,
    port: u16,
    open_browser: bool,
) -> Result<()> {
    let state = state(db, settings);
    // Background cache pre-warmer: makes first navigation & search instant
    spawn_prewarm();
    let mut candidates: Vec<u16> = Vec::with_capacity(48);
    candidates.push(port);
    for off in 1..=30u16 {
        if let Some(p) = port.checked_add(off) {
            candidates.push(p);
        }
    }
    for p in 18787..=18800u16 {
        if !candidates.contains(&p) {
            candidates.push(p);
        }
    }
    candidates.push(0);

    let mut bound: Option<tokio::net::TcpListener> = None;
    let mut last_err: Option<std::io::Error> = None;
    for p in candidates {
        let try_addr = format!("{}:{}", host, p);
        match tokio::net::TcpListener::bind(&try_addr).await {
            Ok(l) => {
                bound = Some(l);
                break;
            }
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::AddrInUse | std::io::ErrorKind::PermissionDenied
                ) =>
            {
                last_err = Some(e);
            }
            Err(e) => return Err(e.into()),
        }
    }
    let listener = match bound {
        Some(l) => l,
        None => {
            return Err(last_err
                .map(anyhow::Error::from)
                .unwrap_or_else(|| anyhow::anyhow!("failed to bind any local port")));
        }
    };
    let actual_port = listener.local_addr()?.port();
    if actual_port != port {
        println!(
            "Note: port {} is already in use or reserved on this machine; switched automatically to port {}.",
            port, actual_port
        );
    }
    let url = format!("http://{}:{}/", host, actual_port);
    println!("IDX Equity Research dashboard: {}", url);
    let loopback = host == "localhost"
        || host == "::1"
        || host
            .parse::<std::net::IpAddr>()
            .map(|ip| ip.is_loopback())
            .unwrap_or(false);
    if loopback {
        println!("Local only ({}). Press Ctrl+C to stop.", host);
    } else {
        println!(
            "WARNING: listening on {host}, not just this machine. There is no login: anyone who can reach this address can use the dashboard and change settings. Use 127.0.0.1 unless you trust the whole network. Press Ctrl+C to stop."
        );
    }
    if open_browser {
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(400)).await;
            open_url(&url);
        });
    }
    serve_on(listener, state).await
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

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;

    async fn body_text(resp: Response) -> String {
        let bytes = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        String::from_utf8(bytes.to_vec()).unwrap()
    }

    #[tokio::test]
    async fn error_helpers_hide_internal_details() {
        let resp = internal_error("test op", "secret path /home/u/db.sqlite");
        assert_eq!(resp.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let text = body_text(resp).await;
        assert!(!text.contains("secret path"), "body leaked: {text}");
        assert!(!text.contains("db.sqlite"), "body leaked: {text}");

        let resp = analysis_error("test analysis", "upstream timeout at 1.2.3.4");
        assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
        let text = body_text(resp).await;
        assert!(!text.contains("upstream timeout"), "body leaked: {text}");
        assert!(!text.contains("1.2.3.4"), "body leaked: {text}");
    }

    #[test]
    fn workspace_target_resumes_last_workspace_safely() {
        assert_eq!(workspace_target(None), "/stock/BBCA?market=IDX");
        assert_eq!(workspace_target(Some("NVDA|US")), "/stock/NVDA?market=US");
        assert_eq!(workspace_target(Some("bbca|idx")), "/stock/BBCA?market=IDX");
        // A hostile or broken stored value never reaches the redirect raw.
        assert_eq!(
            workspace_target(Some("../../etc/passwd|US")),
            "/stock/ETCPASSWD?market=US"
        );
        assert_eq!(
            workspace_target(Some("NVDA|javascript:alert(1)")),
            "/stock/NVDA?market=IDX"
        );
        assert_eq!(workspace_target(Some("|US")), "/stock/BBCA?market=IDX");
        assert_eq!(workspace_target(Some("garbage")), "/stock/BBCA?market=IDX");
        // Language is carried through only when the caller supplied one, and
        // is normalized through Lang::parse (never reflected raw).
        assert_eq!(
            workspace_target_lang(Some("NVDA|US"), Some("id")),
            "/stock/NVDA?market=US&lang=id"
        );
        assert_eq!(
            workspace_target_lang(Some("NVDA|US"), Some("javascript:alert(1)")),
            "/stock/NVDA?market=US&lang=en"
        );
        assert_eq!(
            workspace_target_lang(Some("NVDA|US"), None),
            "/stock/NVDA?market=US"
        );
    }

    #[tokio::test]
    async fn job_status_survives_poisoned_lock() {
        let db_path = std::env::temp_dir().join(format!(
            "idxresearch_web_test_{}_{}.sqlite",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let state = Arc::new(AppState {
            db: crate::db::Db::open_at(db_path.clone()).unwrap(),
            settings: std::sync::RwLock::new(Settings::default()),
            jobs: std::sync::Mutex::new(std::collections::HashMap::new()),
        });
        // Poison the jobs lock the way a panicking handler would.
        let guard = state.jobs.lock().unwrap();
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _held = guard;
            panic!("poison the jobs lock");
        }));
        assert!(state.jobs.is_poisoned());
        let resp = job_status(State(state.clone()), AxPath("missing".to_string())).await;
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", db_path.display()));
        }
    }
}
