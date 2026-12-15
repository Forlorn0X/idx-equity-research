use crate::config::Settings;
use crate::db::Db;
use crate::esg::{extract_claims, scan_esg};
use crate::models::*;
use crate::tickers::{lookup, TickerInfo};
use crate::valuation::{defaults_for, evaluate, Assumptions, Valuation};
use anyhow::{Context, Result};
use futures_util::future::join_all;
use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Debug, Clone, Default)]
pub struct AnalysisRequest {
    pub ticker: String,
    pub market: Option<Market>,
    pub lang: Lang,
    pub pdf: Option<PathBuf>,
    pub annual_pdf: Option<PathBuf>,
    pub esg_pdf: Option<PathBuf>,
    pub growth_override: Option<f64>,
    pub wacc_override: Option<f64>,
    pub terminal_override: Option<f64>,
    pub use_llm: bool,
}

#[derive(Debug, Clone)]
pub struct FullAnalysis {
    pub info: TickerInfo,
    pub statements: Vec<FinancialStatement>,
    pub ratios: Vec<Ratios>,
    pub latest: FinancialStatement,
    pub flags: Vec<Flag>,
    pub valuation: Valuation,
    pub assumptions: Assumptions,
    pub quote: Option<PriceQuote>,
    pub consensus: Option<Consensus>,
    pub peers: Vec<PeerRow>,
    pub peer_median: PeerRow,
    pub news: Vec<NewsItem>,
    pub claims: Vec<ClaimCheck>,
    pub esg: Vec<EsgIssue>,
    pub technicals: Technicals,
    pub ai_narrative_en: Option<String>,
    pub ai_narrative_id: Option<String>,
    pub ai_error: Option<String>,
    pub search_hits: Vec<crate::llm::SearchHit>,
    pub idx_snapshot: Option<crate::idx::IdxSnapshot>,
    pub normalization_notes: Vec<String>,
    pub layer2_available: bool,
    pub layer3_available: bool,
}

fn median(vals: &[Option<f64>]) -> Option<f64> {
    let mut v: Vec<f64> = vals
        .iter()
        .flatten()
        .cloned()
        .filter(|x| x.is_finite())
        .collect();
    if v.is_empty() {
        return None;
    }
    v.sort_by(|a, b| a.total_cmp(b));
    let n = v.len();
    if n % 2 == 1 {
        Some(v[n / 2])
    } else {
        Some((v[n / 2 - 1] + v[n / 2]) / 2.0)
    }
}

pub(crate) async fn resolve_peer_tickers(info: &TickerInfo) -> Vec<String> {
    if !info.peers.is_empty() {
        return info.peers.clone();
    }
    // 1) Live Yahoo industry peer recommendations (fast, cached 30m)
    if !info.yahoo_symbol.is_empty() {
        let mut recs = crate::yahoo::fetch_recommended_peers_cached(&info.yahoo_symbol).await;
        recs.retain(|t| t != &info.ticker);
        if !recs.is_empty() {
            recs.truncate(4);
            return recs;
        }
    }
    // 2) Sector/industry fallback from live profile or TickerInfo.sector
    let sec_hint = crate::yahoo::cached_profile(&info.ticker)
        .map(|p| format!("{} {}", p.industry, p.sector))
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| info.sector.clone());
    crate::tickers::sector_peers(&sec_hint, info.market, &info.ticker)
}

pub(crate) async fn fetch_peers(info: &TickerInfo, db: &Db) -> Vec<PeerRow> {
    let peer_list = resolve_peer_tickers(info).await;
    let mut futs = Vec::new();
    for p in &peer_list {
        let market = info.market;
        let p = p.clone();
        futs.push(async move {
            let pinfo = lookup(&p, Some(market))
                .or_else(|| lookup(&p, None))
                .unwrap_or_else(|| crate::tickers::generic(&p, market));
            let (quote, cons) = tokio::join!(
                crate::yahoo::fetch_quote_light_cached(&pinfo.yahoo_symbol),
                crate::yahoo::fetch_consensus_cached(&pinfo.yahoo_symbol),
            );
            let quote = quote.ok();
            let cons = cons.ok();
            let mut roe = None;
            let mut net_margin = None;
            let mut growth = None;
            if let Ok(stmts) = db.get_statements(&pinfo.ticker, market) {
                if let Some(last) = stmts.last() {
                    let prev = stmts.get(stmts.len().saturating_sub(2));
                    let r = crate::ratios::compute(last, prev);
                    roe = r.roe;
                    net_margin = r.net_margin;
                    growth = r.revenue_growth;
                }
            }
            // Fast fallback from Yahoo financialData (already fetched in consensus — zero extra RTT!)
            if let Some(c) = &cons {
                roe = roe.or(c.roe);
                net_margin = net_margin.or(c.profit_margin);
                growth = growth.or(c.revenue_growth);
            }
            let resolved_name = if pinfo.name == pinfo.ticker {
                quote
                    .as_ref()
                    .map(|q| q.name.clone())
                    .filter(|n| !n.is_empty() && n != &pinfo.yahoo_symbol)
                    .unwrap_or_else(|| pinfo.name.clone())
            } else {
                pinfo.name.clone()
            };
            PeerRow {
                ticker: pinfo.ticker.clone(),
                name: resolved_name,
                price: quote.as_ref().and_then(|q| q.price),
                market_cap: cons.as_ref().and_then(|c| {
                    match (c.shares_outstanding, quote.as_ref().and_then(|q| q.price)) {
                        (Some(sh), Some(pr)) => Some(sh * pr),
                        _ => None,
                    }
                }),
                pe: cons.as_ref().and_then(|c| c.trailing_pe.or(c.forward_pe)),
                pbv: cons.as_ref().and_then(|c| c.pbv),
                ev_ebitda: cons.as_ref().and_then(|c| c.ev_ebitda),
                dividend_yield: cons.as_ref().and_then(|c| c.dividend_yield),
                roe,
                net_margin,
                revenue_growth: growth,
                change_pct: quote.as_ref().and_then(|q| q.change_pct),
            }
        });
    }
    join_all(futs).await
}

pub(crate) fn median_row(peers: &[PeerRow]) -> PeerRow {
    PeerRow {
        ticker: "MEDIAN".to_string(),
        name: "Peer median".to_string(),
        pe: median(&peers.iter().map(|p| p.pe).collect::<Vec<_>>()),
        pbv: median(&peers.iter().map(|p| p.pbv).collect::<Vec<_>>()),
        ev_ebitda: median(&peers.iter().map(|p| p.ev_ebitda).collect::<Vec<_>>()),
        dividend_yield: median(&peers.iter().map(|p| p.dividend_yield).collect::<Vec<_>>()),
        roe: median(&peers.iter().map(|p| p.roe).collect::<Vec<_>>()),
        net_margin: median(&peers.iter().map(|p| p.net_margin).collect::<Vec<_>>()),
        revenue_growth: median(&peers.iter().map(|p| p.revenue_growth).collect::<Vec<_>>()),
        change_pct: median(&peers.iter().map(|p| p.change_pct).collect::<Vec<_>>()),
        ..Default::default()
    }
}

pub async fn analyze(db: &Db, settings: &Settings, req: &AnalysisRequest) -> Result<FullAnalysis> {
    // Resolve ticker/market
    let mut info = lookup(&req.ticker, req.market).with_context(|| {
        format!(
            "Unknown ticker '{}'. Pass --market IDX or --market US explicitly.",
            req.ticker
        )
    })?;
    if info.market == Market::Us && info.cik.is_none() {
        if let Ok(map) = crate::sec::ticker_map().await {
            if let Some((cik, name)) = map.get(&info.ticker) {
                info.cik = Some(cik.clone());
                if info.name == info.ticker {
                    info.name = name.clone();
                }
            }
        }
    }

    let mut statements: Vec<FinancialStatement> = Vec::new();
    let mut mda_text = String::new();
    let mut risk_text = String::new();
    let mut sustainability_text = String::new();
    let mut layer2_available = false;
    let mut layer3_available = false;

    if info.market == Market::Us {
        let cik = info
            .cik
            .clone()
            .with_context(|| format!("No CIK found for US ticker {}", info.ticker))?;
        statements = crate::sec::fetch_statements(&info.ticker, &cik).await?;
        for s in &statements {
            let _ = db.upsert_statement(s);
        }
        match crate::sec::fetch_filing_sections(&cik).await {
            Ok((mda, risk)) => {
                mda_text = mda;
                risk_text = risk;
                layer2_available = !mda_text.is_empty();
            }
            Err(e) => {
                eprintln!("warning: SEC filing sections unavailable: {e}");
            }
        }
    } else {
        // IDX: PDF via python worker, or DB cache from earlier upload
        if let Some(pdf) = &req.pdf {
            let out = crate::pdf_worker::extract_pdf(pdf).await?;
            for w in &out.warnings {
                eprintln!("pdf worker: {w}");
            }
            let st = crate::pdf_worker::statement_from_worker(
                &out,
                &info.ticker,
                &info.name,
                Market::Idx,
                info.is_bank,
                &format!("PDF upload: {}", pdf.display()),
            );
            let _ = db.upsert_statement(&st);
            mda_text = out.sections.get("mda").cloned().unwrap_or_default();
            risk_text = out.sections.get("risk").cloned().unwrap_or_default();
            sustainability_text = out
                .sections
                .get("sustainability")
                .cloned()
                .unwrap_or_default();
            layer2_available = !mda_text.is_empty();
            layer3_available = !sustainability_text.is_empty();
        }
        if let Some(apdf) = &req.annual_pdf {
            let secs = crate::pdf_worker::extract_pdf_sections(apdf, "annual")
                .await
                .unwrap_or_default();
            if let Some(m) = secs.get("mda").filter(|s| !s.trim().is_empty()) {
                if m.len() > mda_text.len() {
                    mda_text = m.clone();
                }
            }
            if let Some(r) = secs.get("risk").filter(|s| !s.trim().is_empty()) {
                if r.len() > risk_text.len() {
                    risk_text = r.clone();
                }
            }
            if let Some(s) = secs.get("sustainability").filter(|s| !s.trim().is_empty()) {
                if sustainability_text.is_empty() {
                    sustainability_text = s.clone();
                }
            }
            layer2_available = !mda_text.is_empty();
            layer3_available = layer3_available || !sustainability_text.is_empty();
        }
        if let Some(epdf) = &req.esg_pdf {
            // Skip duplicate extraction when the same file was already
            // processed as the annual report (combined IDX reports).
            if req.annual_pdf.as_ref() != Some(epdf) {
                let secs = crate::pdf_worker::extract_pdf_sections(epdf, "esg")
                    .await
                    .unwrap_or_default();
                let esg_sec = secs.get("sustainability").cloned().unwrap_or_default();
                if !esg_sec.is_empty() {
                    sustainability_text = esg_sec;
                }
                layer3_available = !sustainability_text.is_empty();
            }
        }
        let cached = db.get_statements(&info.ticker, Market::Idx)?;
        let mut merged: HashMap<String, FinancialStatement> = HashMap::new();
        for s in cached {
            merged.insert(s.period_end.clone(), s);
        }
        for s in statements.clone() {
            merged.insert(s.period_end.clone(), s);
        }
        // include just-uploaded pdf statement even if DB write raced
        statements = merged.into_values().collect();
        if statements.is_empty() && req.pdf.is_none() {
            anyhow::bail!(
                "IDX ticker {}: no cached statements. Upload the audited financial-statement PDF \
                 (dashboard upload or CLI --pdf path/to/laporan-keuangan.pdf).",
                info.ticker
            );
        }
    }

    // For US with manual PDF override, worker statement replaces/appends
    if info.market == Market::Us {
        if let Some(pdf) = &req.pdf {
            let out = crate::pdf_worker::extract_pdf(pdf).await?;
            let st = crate::pdf_worker::statement_from_worker(
                &out,
                &info.ticker,
                &info.name,
                Market::Us,
                info.is_bank,
                &format!("PDF upload: {}", pdf.display()),
            );
            let _ = db.upsert_statement(&st);
            statements.retain(|s| s.period_end != st.period_end);
            statements.push(st);
        }
        if let Some(apdf) = &req.annual_pdf {
            let secs = crate::pdf_worker::extract_pdf_sections(apdf, "annual")
                .await
                .unwrap_or_default();
            if let Some(m) = secs.get("mda").filter(|s| !s.trim().is_empty()) {
                mda_text = m.clone();
            }
            if let Some(r) = secs.get("risk").filter(|s| !s.trim().is_empty()) {
                risk_text = r.clone();
            }
            if let Some(s) = secs.get("sustainability").filter(|s| !s.trim().is_empty()) {
                if sustainability_text.is_empty() {
                    sustainability_text = s.clone();
                }
            }
            layer2_available = !mda_text.is_empty();
            layer3_available = layer3_available || !sustainability_text.is_empty();
        }
        if let Some(epdf) = &req.esg_pdf {
            let secs = crate::pdf_worker::extract_pdf_sections(epdf, "esg")
                .await
                .unwrap_or_default();
            if let Some(s) = secs.get("sustainability").filter(|s| !s.trim().is_empty()) {
                sustainability_text = s.clone();
            }
            layer3_available = !sustainability_text.is_empty();
        }
    }

    statements.sort_by(|a, b| a.period_end.cmp(&b.period_end));
    statements.dedup_by(|a, b| a.period_end == b.period_end);
    if statements.len() > 10 {
        statements = statements[statements.len() - 10..].to_vec();
    }
    let latest = statements
        .last()
        .cloned()
        .context("No financial statements available")?;

    // Market data (parallel-ish: sequential calls are each fast; peers use join_all)
    let quote = crate::yahoo::fetch_quote_cached(&info.yahoo_symbol)
        .await
        .ok();
    let consensus = crate::yahoo::fetch_consensus_cached(&info.yahoo_symbol)
        .await
        .ok();
    let idx_snapshot = if info.market == Market::Idx {
        crate::idx::financial_ratios(&info.ticker, latest.fiscal_year)
            .await
            .ok()
            .flatten()
    } else {
        None
    };

    // Fill shares/beta from consensus if missing
    let mut latest = latest;
    if latest.shares_outstanding.is_none() {
        if let Some(c) = &consensus {
            latest.shares_outstanding = c.shares_outstanding;
        }
    }
    if let Some(last) = statements.last_mut() {
        if last.shares_outstanding.is_none() {
            last.shares_outstanding = latest.shares_outstanding;
        }
    }

    let ratios = crate::ratios::compute_all(&statements);
    let latest_ratios = ratios.last().cloned().unwrap_or_default();
    let prev_stmt = statements.get(statements.len().saturating_sub(2));
    let flags = crate::ratios::flags(&latest, &latest_ratios, prev_stmt);

    // Normalization candidates (simple, transparent heuristics)
    let mut normalization_notes = Vec::new();
    if let (Some(oi), Some(pt)) = (latest.other_income, latest.pretax_income) {
        if pt != 0.0 && oi.abs() / pt.abs() > 0.10 {
            normalization_notes.push(format!(
                "Other income/expense is {:.1}% of pre-tax profit — review one-off items in notes before forecast.",
                oi.abs() / pt.abs() * 100.0
            ));
        }
    }
    if let (Some(ni), Some(oi2)) = (latest.net_income, latest.operating_income) {
        if oi2 != 0.0 && (ni - oi2).abs() / oi2.abs() > 0.35 {
            normalization_notes.push(
                "Net income diverges materially from operating income — check non-operating/one-off items."
                    .to_string(),
            );
        }
    }

    // Valuation
    let beta_hint = consensus.as_ref().and_then(|c| c.beta);
    let prev_for_defaults = prev_stmt;
    let mut assumptions = defaults_for(&latest, prev_for_defaults, info.market, beta_hint);
    if let Some(g) = req.growth_override {
        assumptions.revenue_growth = g;
    }
    if let Some(w) = req.wacc_override {
        assumptions.wacc = w;
    }
    if let Some(t) = req.terminal_override {
        assumptions.terminal_growth = t;
    }
    let current_price = quote.as_ref().and_then(|q| q.price);
    let valuation = evaluate(&latest, assumptions.clone(), current_price);

    // Layer 2 claims + Layer 3 ESG
    let claims = extract_claims(&mda_text, latest_ratios.revenue_growth);
    let esg_texts: Vec<&str> = vec![&sustainability_text, &mda_text, &risk_text];
    let esg = scan_esg(&info.sector, &esg_texts);
    layer3_available = layer3_available || esg.iter().any(|e| e.traffic != "grey");

    // News: Yahoo RSS + IDX announcements (official), dedupe by title
    let mut news: Vec<NewsItem> = Vec::new();
    if let Ok(items) = crate::yahoo::fetch_news_cached(&info.yahoo_symbol).await {
        news.extend(items);
    }
    {
        let gq1 = format!("{} {}", info.name, info.ticker);
        let gq2 = format!("{} saham", info.ticker);
        let (g1, g2) = tokio::join!(
            crate::yahoo::fetch_google_news_cached(&gq1),
            crate::yahoo::fetch_google_news_cached(&gq2),
        );
        if let Ok(v) = g1 {
            news.extend(v);
        }
        if let Ok(v) = g2 {
            news.extend(v);
        }
    }
    if info.market == Market::Idx {
        if let Ok(anns) = crate::idx::announcements(&info.ticker, 10).await {
            for (title, date) in anns {
                news.push(NewsItem {
                    title: format!("IDX announcement: {title}"),
                    link: "https://www.idx.co.id/id/perusahaan-tercatat/ringkasan-perusahaan/"
                        .to_string(),
                    source: "IDX announcements".to_string(),
                    published: date,
                    summary: String::new(),
                    tags: vec!["Filing".to_string()],
                    official: true,
                });
            }
        }
    }
    // Relevance filter: Yahoo's ticker RSS includes general market stories.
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
        news.retain(|n| {
            let title = n.title.to_lowercase();
            keywords.iter().any(|k| title.contains(k.as_str()))
        });
    }
    if !news.is_empty() {
        news.sort_by(|a, b| b.published.cmp(&a.published));
        news.dedup_by(|a, b| a.title.to_lowercase() == b.title.to_lowercase());
        let _ = db.upsert_news(&info.ticker, &news);
    }
    if news.is_empty() {
        if let Ok(cached_news) = db.get_news(&info.ticker, 15) {
            news = cached_news;
        }
    }
    news.truncate(15);

    // Optional live search hits (Tavily/Brave BYOK)
    let mut search_hits = Vec::new();
    if matches!(settings.search_provider.as_str(), "tavily" | "brave")
        && settings.resolved_search_key().is_some()
    {
        let q = format!(
            "{} {} latest earnings guidance news",
            info.name, info.ticker
        );
        if let Ok(hits) = crate::llm::web_search(settings, &q, 6).await {
            search_hits = hits;
        }
    }

    // Peers
    let peers = fetch_peers(&info, db).await;
    let peer_median = median_row(&peers);

    let technicals = match &quote {
        Some(q) => crate::yahoo::technicals(&q.closes),
        None => Technicals::default(),
    };

    // AI narrative (optional, after all deterministic numbers exist)
    let mut ai_en: Option<String> = None;
    let mut ai_id: Option<String> = None;
    let mut ai_error: Option<String> = None;
    if req.use_llm && settings.has_key() {
        let data_block = format!(
            "Ticker: {} ({}) latest fiscal year {}, revenue growth {}, net margin {}, ROE {}, \
             valuation method {}, base value/share {}, weighted value {}, current price {}, verdict: {}",
            info.ticker,
            info.name,
            latest.fiscal_year,
            fmt_pct(latest_ratios.revenue_growth),
            fmt_pct(latest_ratios.net_margin),
            fmt_pct(latest_ratios.roe),
            valuation.method,
            fmt_num(valuation.base_value, 2),
            fmt_num(valuation.weighted_value, 2),
            fmt_num(current_price, 2),
            valuation.verdict_en
        );
        let sys_en = "You write equity research summaries. Use ONLY the numbers provided. Never invent figures. Be concise and balanced. This is research, not investment advice.";
        let user_en = format!(
            "Write a short investment thesis summary (max 220 words) from these verified figures only:\n{data_block}\n\
             Include: what the market may be mispricing, 2 bull drivers, 2 bear drivers. Do not add new numbers."
        );
        let user_id = format!(
            "Tulis ringkasan tesis investasi singkat (maks 220 kata) hanya dari angka terverifikasi berikut:\n{data_block}\n\
             Sertakan: kemungkinan salah harga pasar, 2 pendorong bullish, 2 pendorong bearish. Jangan menambah angka baru."
        );
        match req.lang {
            Lang::En => match crate::llm::complete(settings, sys_en, &user_en, 700).await {
                Ok(t) => ai_en = Some(t),
                Err(e) => ai_error = Some(e.to_string()),
            },
            Lang::Id => match crate::llm::complete(settings, sys_en, &user_id, 700).await {
                Ok(t) => ai_id = Some(t),
                Err(e) => ai_error = Some(e.to_string()),
            },
            Lang::Bilingual => {
                let (a, b) = tokio::join!(
                    crate::llm::complete(settings, sys_en, &user_en, 700),
                    crate::llm::complete(settings, sys_en, &user_id, 700)
                );
                match a {
                    Ok(t) => ai_en = Some(t),
                    Err(e) => ai_error = Some(e.to_string()),
                }
                match b {
                    Ok(t) => ai_id = Some(t),
                    Err(e) => {
                        if ai_error.is_none() {
                            ai_error = Some(e.to_string());
                        }
                    }
                }
            }
        }
    }

    // Persist Layer 2/3 document sections for the web workspace
    let _ = db.upsert_section(&info.ticker, info.market, "mda", &mda_text);
    let _ = db.upsert_section(&info.ticker, info.market, "risk", &risk_text);
    let _ = db.upsert_section(
        &info.ticker,
        info.market,
        "sustainability",
        &sustainability_text,
    );

    Ok(FullAnalysis {
        info,
        statements,
        ratios,
        latest,
        flags,
        valuation,
        assumptions,
        quote,
        consensus,
        peers,
        peer_median,
        news,
        claims,
        esg,
        technicals,
        ai_narrative_en: ai_en,
        ai_narrative_id: ai_id,
        ai_error,
        search_hits,
        idx_snapshot,
        normalization_notes,
        layer2_available,
        layer3_available,
    })
}

fn tr(key: &str, lang: Lang) -> String {
    let (en, id) = match key {
        "disclaimer" => (
            "Research aid only — not investment advice. Verify figures against primary filings.",
            "Alat bantu riset — bukan saran investasi. Verifikasi angka terhadap filing primer.",
        ),
        "snapshot" => ("Snapshot", "Ringkasan"),
        "layer1" => (
            "Layer 1 — Financial baseline & historical model",
            "Lapis 1 — Baseline keuangan & model historis",
        ),
        "layer2" => (
            "Layer 2 — Why the numbers moved (annual report / MD&A)",
            "Lapis 2 — Mengapa angka berubah (laporan tahunan / MD&A)",
        ),
        "layer3" => (
            "Layer 3 — Sustainability / ESG stress test",
            "Lapis 3 — Uji stres keberlanjutan / ESG",
        ),
        "layer4" => (
            "Layer 4 — Forecast, valuation & scenarios",
            "Lapis 4 — Perkiraan, valuasi & skenario",
        ),
        "thesis" => ("Investment thesis", "Tesis investasi"),
        "monitor" => (
            "Stress test & quarterly monitoring",
            "Uji stres & pemantauan kuartalan",
        ),
        "news" => ("Related news", "Berita terkait"),
        "peers" => ("Peer comparison", "Perbandingan peer"),
        "sources" => ("Sources & methodology", "Sumber & metodologi"),
        "assumptions" => (
            "Key assumptions (editable in app)",
            "Asumsi utama (dapat diubah di aplikasi)",
        ),
        "catalysts" => ("Catalysts", "Katalis"),
        "risks" => ("Risks", "Risiko"),
        _ => (key, key),
    };
    match lang {
        Lang::En => en.to_string(),
        Lang::Id => id.to_string(),
        Lang::Bilingual => en.to_string(),
    }
}

fn pick(en: &str, id: &str, lang: Lang) -> String {
    match lang {
        Lang::En => en.to_string(),
        Lang::Id => id.to_string(),
        Lang::Bilingual => en.to_string(),
    }
}

fn render_doc(
    a: &FullAnalysis,
    lang: Lang,
    narrative: Option<&crate::narrative::Narrative>,
) -> String {
    let t = |k: &str| tr(k, lang);
    let mut s = String::new();
    let latest = &a.latest;
    let lr = a.ratios.last().cloned().unwrap_or_default();
    let cur = latest.currency.as_str();

    s.push_str(&format!(
        "# {} — {} ({})\n\n",
        a.info.ticker,
        a.info.name,
        a.info.market.as_str()
    ));
    s.push_str(&format!("_{}_\n\n", t("disclaimer")));
    if let Some(q) = &a.quote {
        s.push_str(&format!(
            "- **{}:** {} {} ({})\n",
            t("snapshot"),
            q.price
                .map(|p| format!("{:.2}", p))
                .unwrap_or_else(|| "n/a".into()),
            q.currency,
            q.fetched_at
        ));
    }
    if let Some(c) = &a.consensus {
        s.push_str(&format!(
            "- **P/E:** {} · **PBV:** {} · **Div yield:** {} · **Beta:** {} · **EV/EBITDA:** {}\n",
            fmt_num(c.trailing_pe.or(c.forward_pe), 2),
            fmt_num(c.pbv, 2),
            fmt_pct(c.dividend_yield),
            fmt_num(c.beta, 2),
            fmt_num(c.ev_ebitda, 2)
        ));
        if c.target_mean.is_some() || c.num_analysts.is_some() {
            s.push_str(&format!(
                "- **Consensus ({since}):** target mean {}, analysts {}\n",
                fmt_num(c.target_mean, 2),
                fmt_num(c.num_analysts, 0),
                since = c.source
            ));
        }
    }
    if let Some(snap) = &a.idx_snapshot {
        s.push_str(&format!(
            "- **IDX published ratios cross-check:** PER {} · PBV {} · ROE {}\n",
            fmt_num(snap.pe, 2),
            fmt_num(snap.pbv, 2),
            fmt_pct(snap.roe)
        ));
    }
    s.push_str(&format!(
        "- **Technicals:** {}\n",
        if a.technicals.signal.is_empty() {
            "n/a".to_string()
        } else {
            a.technicals.signal.clone()
        }
    ));
    s.push_str(&format!(
        "- **Latest period:** {} (FY{}) · Source: {}\n\n",
        latest.period_end, latest.fiscal_year, latest.source
    ));

    // AI narrative. A validated report narrative wins; the older analysis-time
    // text stays as a fallback for callers that still request it.
    if let Some(n) = narrative {
        let heading = match lang {
            Lang::Id => "Ringkasan riset (English)",
            _ if n.is_ai() => "AI-assisted research synthesis",
            _ => "Research synthesis",
        };
        s.push_str(&crate::narrative::render_markdown(n, heading));
    } else {
        let ai = match lang {
            Lang::En => &a.ai_narrative_en,
            Lang::Id => &a.ai_narrative_id,
            Lang::Bilingual => &a.ai_narrative_en,
        };
        if let Some(text) = ai {
            s.push_str(&format!(
                "## {}\n\n{}\n\n",
                pick(
                    "AI summary (numbers verified above)",
                    "Ringkasan AI (angka terverifikasi di atas)",
                    lang
                ),
                text
            ));
        } else if let Some(err) = &a.ai_error {
            s.push_str(&format!(
                "> AI narrative unavailable: {}\n\n",
                err.chars().take(200).collect::<String>()
            ));
        }
    }

    // Layer 1
    s.push_str(&format!("## {}\n\n", t("layer1")));
    let years: Vec<String> = a
        .statements
        .iter()
        .map(|x| format!("FY{}", x.fiscal_year))
        .collect();
    let mut tbl = String::from("| Item |");
    for y in &years {
        tbl.push_str(&format!(" {} |", y));
    }
    tbl.push_str("\n|---|");
    for _ in &years {
        tbl.push_str("---|");
    }
    tbl.push('\n');
    let rowf = |label: &str,
                f: &dyn Fn(&FinancialStatement) -> Option<f64>,
                fmt: &dyn Fn(Option<f64>) -> String| {
        let mut r = format!("| {} |", label);
        for st in &a.statements {
            r.push_str(&format!(" {} |", fmt(f(st))));
        }
        r.push('\n');
        r
    };
    let mfmt = |v: Option<f64>| fmt_money(v, cur);
    tbl.push_str(&rowf("Revenue", &|x| x.revenue, &mfmt));
    tbl.push_str(&rowf("Gross profit", &|x| x.gross_profit, &mfmt));
    tbl.push_str(&rowf("Operating income", &|x| x.operating_income, &mfmt));
    tbl.push_str(&rowf("Net income", &|x| x.net_income, &mfmt));
    tbl.push_str(&rowf("Total assets", &|x| x.total_assets, &mfmt));
    tbl.push_str(&rowf("Total debt", &|x| x.total_debt, &mfmt));
    tbl.push_str(&rowf("Cash", &|x| x.cash, &mfmt));
    tbl.push_str(&rowf("CFO", &|x| x.cfo, &mfmt));
    tbl.push_str(&rowf("Capex", &|x| x.capex, &mfmt));
    tbl.push_str(&rowf(
        "Free cash flow",
        &|x| match (x.cfo, x.capex) {
            (Some(c), Some(k)) => Some(c - k.abs()),
            (Some(c), None) => Some(c),
            _ => None,
        },
        &mfmt,
    ));
    s.push_str(&tbl);
    s.push('\n');
    // latest ratios
    s.push_str(&format!(
        "**{}:** Revenue growth {} · Gross margin {} · Operating margin {} · Net margin {} · ROE {} · ROIC {} · Net debt/EBITDA {} · Interest coverage {} · FCF conversion {}{}{}{}\n\n",
        pick("Latest ratios", "Rasio terbaru", lang),
        fmt_pct(lr.revenue_growth),
        fmt_pct(lr.gross_margin),
        fmt_pct(lr.operating_margin),
        fmt_pct(lr.net_margin),
        fmt_pct(lr.roe),
        fmt_pct(lr.roic),
        fmt_num(lr.net_debt_ebitda, 2),
        fmt_num(lr.interest_coverage, 2),
        fmt_num(lr.fcf_conversion, 2),
        if latest.is_bank { format!(" · LDR {} · CAR {} · NPL(gross) {}", fmt_pct(lr.ldr), fmt_pct(lr.car), fmt_pct(lr.npl_gross)) } else { String::new() },
        if latest.is_bank { format!(" · BOPO {}", fmt_pct(lr.bopo)) } else { String::new() },
        ""
    ));
    if !a.normalization_notes.is_empty() {
        s.push_str(&format!(
            "**{}:**\n",
            pick(
                "Normalization candidates to review",
                "Kandidat normalisasi untuk ditinjau",
                lang
            )
        ));
        for n in &a.normalization_notes {
            s.push_str(&format!("- {}\n", n));
        }
        s.push('\n');
    }
    if !a.flags.is_empty() {
        s.push_str(&format!(
            "**{}:**\n",
            pick("Risk flags", "Tanda risiko", lang)
        ));
        for f in &a.flags {
            s.push_str(&format!(
                "- [{}] {}\n",
                f.severity.to_uppercase(),
                pick(&f.message_en, &f.message_id, lang)
            ));
        }
        s.push('\n');
    }

    // Layer 2
    s.push_str(&format!("## {}\n\n", t("layer2")));
    if !a.layer2_available {
        s.push_str(&format!(
            "_{}_\n\n",
            pick("Annual report / MD&A not analysed for this run. Upload the annual report (or 10-K) to explain why the numbers moved.",
                 "Laporan tahunan / MD&A belum dianalisis. Unggah laporan tahunan (atau 10-K) untuk menjelaskan mengapa angka berubah.", lang)
        ));
    } else if a.claims.is_empty() {
        s.push_str(&format!(
            "_{}_\n\n",
            pick(
                "No quantified management claims detected in MD&A text.",
                "Tidak ada klaim manajemen kuantitatif terdeteksi dalam teks MD&A.",
                lang
            )
        ));
    } else {
        for c in &a.claims {
            s.push_str(&format!(
                "- **[{}]** {} — _{}_\n",
                c.status, c.claim, c.note
            ));
        }
        s.push('\n');
    }

    // Layer 3
    s.push_str(&format!("## {}\n\n", t("layer3")));
    if !a.layer3_available && a.esg.is_empty() {
        s.push_str(&format!(
            "_{}_\n\n",
            pick("Sustainability report not analysed. Upload the sustainability report or annual report ESG chapter to stress-test the long-term thesis.",
                 "Laporan keberlanjutan belum dianalisis. Unggah laporan keberlanjutan atau bab ESG laporan tahunan untuk menguji ketahanan tesis jangka panjang.", lang)
        ));
    } else {
        for e in &a.esg {
            s.push_str(&format!(
                "- **[{}:{}]** {} — transmission: {} · evidence: _{}_\n",
                e.dimension,
                e.traffic.to_uppercase(),
                e.issue,
                e.transmission,
                e.evidence.chars().take(220).collect::<String>()
            ));
        }
        s.push('\n');
    }

    // Layer 4 valuation
    s.push_str(&format!("## {}\n\n", t("layer4")));
    let v = &a.valuation;
    let asm = &a.assumptions;
    s.push_str(&format!(
        "- **Method:** {} · **WACC:** {} · **Terminal growth:** {}\n",
        v.method,
        fmt_pct(v.wacc),
        fmt_pct(v.terminal_growth)
    ));
    s.push_str(&format!(
        "- **{}:** rev growth {} · EBITDA margin {} · capex {} of revenue · tax {}\n",
        t("assumptions"),
        fmt_pct(Some(asm.revenue_growth)),
        fmt_pct(Some(asm.ebitda_margin)),
        fmt_pct(Some(asm.capex_pct_revenue)),
        fmt_pct(Some(asm.tax_rate))
    ));
    s.push_str(&format!(
        "- **Base:** {} · **Bull:** {} · **Bear:** {} · **Weighted (25/50/25):** {}\n",
        fmt_num(v.base_value, 2),
        fmt_num(v.bull_value, 2),
        fmt_num(v.bear_value, 2),
        fmt_num(v.weighted_value, 2)
    ));
    if let Some(ig) = v.implied_growth_at_price {
        s.push_str(&format!(
            "- **{}:** {:.1}% p.a. revenue growth (vs base {:.1}%)\n",
            pick(
                "Market-implied growth at current price",
                "Pertumbuhan tersirat pasar pada harga saat ini",
                lang
            ),
            ig * 100.0,
            asm.revenue_growth * 100.0
        ));
    }
    if !v.forecast.is_empty() {
        s.push_str("\n| Year | Revenue | EBITDA | EBIT | FCFF |\n|---|---|---|---|---|\n");
        for fy in &v.forecast {
            s.push_str(&format!(
                "| {} | {} | {} | {} | {} |\n",
                fy.year,
                fmt_money(Some(fy.revenue), cur),
                fmt_money(Some(fy.ebitda), cur),
                fmt_money(Some(fy.ebit), cur),
                fmt_money(Some(fy.fcff), cur)
            ));
        }
        s.push('\n');
    }
    if !v.sensitivity.is_empty() {
        s.push_str(&format!(
            "**{}** (rows WACC −2pp→+2pp, cols terminal g −1.5pp→+1.5pp):\n\n",
            pick(
                "Sensitivity — value/share",
                "Sensitivitas — nilai/saham",
                lang
            )
        ));
        s.push_str(
            "| WACC\\g | -1.5pp | -0.75pp | base | +0.75pp | +1.5pp |\n|---|---|---|---|---|---|\n",
        );
        for (i, row) in v.sensitivity.iter().enumerate() {
            let dw = [-2.0, -1.0, 0.0, 1.0, 2.0][i];
            s.push_str(&format!("| {:+.0}pp |", dw));
            for val in row {
                s.push_str(&format!(" {} |", fmt_num(Some(*val), 2)));
            }
            s.push('\n');
        }
        s.push('\n');
    }

    // Peers
    if !a.peers.is_empty() {
        s.push_str(&format!("## {}\n\n", t("peers")));
        s.push_str("| Ticker | Price | P/E | PBV | EV/EBITDA | Div% | ROE | Net margin |\n|---|---|---|---|---|---|---|---|\n");
        let prow = |p: &PeerRow| {
            format!(
                "| {} | {} | {} | {} | {} | {} | {} | {} |\n",
                p.ticker,
                fmt_num(p.price, 2),
                fmt_num(p.pe, 2),
                fmt_num(p.pbv, 2),
                fmt_num(p.ev_ebitda, 2),
                fmt_pct(p.dividend_yield),
                fmt_pct(p.roe),
                fmt_pct(p.net_margin)
            )
        };
        for p in &a.peers {
            s.push_str(&prow(p));
        }
        s.push_str(&prow(&a.peer_median));
        s.push('\n');
    }

    // Thesis
    s.push_str(&format!("## {}\n\n", t("thesis")));
    s.push_str(&format!(
        "- **{}:** {}\n",
        pick("Verdict", "Kesimpulan", lang),
        pick(&v.verdict_en, &v.verdict_id, lang)
    ));
    s.push_str(&format!(
        "- **{}:** {} vs current {} ({})\n",
        pick(
            "Target (scenario-weighted)",
            "Target (tertimbang skenario)",
            lang
        ),
        fmt_num(v.weighted_value, 2),
        fmt_num(v.current_price, 2),
        fmt_pct(v.upside_pct)
    ));
    s.push_str(&format!(
        "- **{}:** {}\n",
        pick("Margin-of-safety price", "Harga margin keamanan", lang),
        fmt_num(v.margin_of_safety_price, 2)
    ));
    // Bull/bear deterministic seeds
    let mut bull: Vec<String> = Vec::new();
    let mut bear: Vec<String> = Vec::new();
    if matches!(lr.roe, Some(x) if x > 0.15) {
        bull.push(pick(
            "ROE above 15% — durable profitability",
            "ROE di atas 15% — profitabilitas persisten",
            lang,
        ));
    }
    if matches!(lr.revenue_growth, Some(x) if x > 0.08) {
        bull.push(pick(
            "Revenue growth above 8%",
            "Pertumbuhan pendapatan di atas 8%",
            lang,
        ));
    }
    if matches!(v.upside_pct, Some(x) if x > 0.20) {
        bull.push(pick(
            "Valuation gap vs scenario-weighted intrinsic value",
            "Celah valuasi vs nilai intrinsik tertimbang",
            lang,
        ));
    }
    for f in a
        .flags
        .iter()
        .filter(|f| f.severity == "red" || f.severity == "amber")
    {
        bear.push(pick(&f.message_en, &f.message_id, lang));
    }
    for e in a.esg.iter().filter(|e| e.traffic == "red") {
        bear.push(format!("ESG [{}] {}", e.dimension, e.issue));
    }
    if matches!(v.upside_pct, Some(x) if x < -0.10) {
        bear.push(pick(
            "Price above scenario-weighted intrinsic value",
            "Harga di atas nilai intrinsik tertimbang",
            lang,
        ));
    }
    if bull.is_empty() {
        bull.push(pick(
            "No strong quantitative bull case flagged — see news/catalysts.",
            "Tidak ada kasus bullish kuantitatif kuat — lihat berita/katalis.",
            lang,
        ));
    }
    if bear.is_empty() {
        bear.push(pick(
            "No red/amber flags triggered this period.",
            "Tidak ada tanda merah/kuning periode ini.",
            lang,
        ));
    }
    s.push_str(&format!(
        "- **Bull ({}):** {}\n",
        t("catalysts"),
        bull.join("; ")
    ));
    s.push_str(&format!(
        "- **Bear ({}):** {}\n",
        t("risks"),
        bear.join("; ")
    ));
    s.push('\n');

    // News
    s.push_str(&format!("## {}\n\n", t("news")));
    if a.news.is_empty() {
        s.push_str(&format!(
            "_{}_\n\n",
            pick(
                "No related news fetched (Yahoo RSS / IDX announcements unavailable).",
                "Berita terkait tidak tersedia (Yahoo RSS / pengumuman IDX tidak terjangkau).",
                lang
            )
        ));
    } else {
        for n in a.news.iter().take(10) {
            let badge = if n.official { " 📄" } else { "" };
            s.push_str(&format!(
                "- [{}]({}) — {} · {} · {}{}\n",
                n.title,
                n.link,
                n.source,
                n.published,
                n.tags.join(", "),
                badge
            ));
        }
        s.push('\n');
    }
    if !a.search_hits.is_empty() {
        s.push_str(&format!(
            "**{}:**\n",
            pick("Live search results", "Hasil pencarian langsung", lang)
        ));
        for h in &a.search_hits {
            s.push_str(&format!(
                "- [{}]({}) — {}\n",
                h.title,
                h.url,
                h.snippet.chars().take(180).collect::<String>()
            ));
        }
        s.push('\n');
    }

    // Monitor
    s.push_str(&format!("## {}\n\n", t("monitor")));
    s.push_str(&format!(
        "- {}: {} (base year) — invalidation if <{:.1}% for 2 quarters\n",
        pick("Gross margin", "Margin kotor", lang),
        fmt_pct(lr.gross_margin),
        (lr.gross_margin.unwrap_or(0.2) * 100.0 - 5.0).max(0.0)
    ));
    s.push_str(&format!(
        "- {}: {} days — invalidation if receivables grow >1.5x sales growth\n",
        pick("Receivable days", "Hari piutang", lang),
        fmt_num(lr.receivable_days, 0)
    ));
    s.push_str(&format!(
        "- {}: CFO/EBITDA {} — invalidation if <0.5 for 2 quarters\n",
        pick("Cash conversion", "Konversi kas", lang),
        fmt_num(lr.cash_conversion, 2)
    ));
    s.push_str(&format!(
        "- {}: {} — invalidation if >4x (non-bank)\n",
        pick("Net debt/EBITDA", "Utang neto/EBITDA", lang),
        fmt_num(lr.net_debt_ebitda, 2)
    ));
    s.push_str(&format!(
        "- {}: next earnings filing, dividend ex-date, RUPS/AGM, guidance vs consensus (EPS est {})\n\n",
        pick("Track events", "Pantau peristiwa", lang),
        fmt_num(a.consensus.as_ref().and_then(|c| c.eps_est_next_quarter), 2)
    ));

    s.push_str(&format!("## {}\n\n", t("sources")));
    s.push_str(&format!(
        "- Statements: {} (fiscal years {})\n- Prices/estimates/news: Yahoo Finance{}",
        a.latest.source,
        a.statements
            .iter()
            .map(|x| x.fiscal_year.to_string())
            .collect::<Vec<_>>()
            .join(", "),
        if a.idx_snapshot.is_some() {
            " · IDX published ratios cross-check"
        } else {
            ""
        }
    ));
    s.push_str(&format!(
        "\n- Model: {} · WACC {:.1}% · Terminal g {:.1}% · Generated {}\n",
        v.method,
        v.wacc.unwrap_or(0.0) * 100.0,
        v.terminal_growth.unwrap_or(0.0) * 100.0,
        chrono::Utc::now().format("%Y-%m-%d %H:%M UTC")
    ));
    s.push_str(&format!(
        "\n_{}_\n",
        pick(
            "All calculations are deterministic in Rust; any AI text is generated only from the figures above. Data may be delayed.",
            "Semua perhitungan deterministik dalam Rust; teks AI apa pun hanya dibuat dari angka di atas. Data dapat tertunda.",
            lang
        )
    ));
    s
}

pub fn render_markdown(a: &FullAnalysis, lang: Lang) -> String {
    render_markdown_with_narrative(a, lang, None)
}

/// Markdown export with the validated report narrative inserted near the top.
pub fn render_markdown_with_narrative(
    a: &FullAnalysis,
    lang: Lang,
    narrative: Option<&crate::narrative::Narrative>,
) -> String {
    match lang {
        Lang::Bilingual => {
            format!(
                "# English\n\n{}\n\n---\n\n# Bahasa Indonesia\n\n{}",
                render_doc(a, Lang::En, narrative),
                render_doc(a, Lang::Id, None)
            )
        }
        other => render_doc(a, other, narrative),
    }
}
