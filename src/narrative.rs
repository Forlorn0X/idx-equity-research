//! AI-assisted narrative slots for the research report PDF.
//!
//! One English LLM call turns verified figures into report prose. The model is
//! not allowed to type digits: it must use `{{placeholder}}` tokens, which are
//! substituted here with values formatted from the same deterministic numbers
//! used by the valuation and financial tables.
//!
//! Every slot is validated independently. A slot that contains digits, an
//! unknown placeholder, or boilerplate is replaced with deterministic text
//! built from the same figures, so a bad model response can never put invented
//! numbers into the report. Valid narratives are cached on disk by a sha256 of
//! the inputs; the prompt version is part of the key.

use crate::analysis::FullAnalysis;
use crate::config::Settings;
use regex::Regex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

/// Bump when the prompt, slot schema, or validation rules change.
pub const PROMPT_VERSION: &str = "narrative-v2";

/// One model call is allowed to take this long; afterwards the deterministic
/// narrative is used and the next request tries again.
const LLM_TIMEOUT: Duration = Duration::from_secs(40);

/// Budget for the first call and for the single corrective retry. Eight slots of
/// prose plus JSON overhead do not fit in the old 1600, which truncated replies.
const FIRST_TOKENS: u32 = 2600;
const RETRY_TOKENS: u32 = 2600;

/// A cached deterministic fallback is retried after this long, so a transient
/// model or timeout failure does not pin the report forever.
const FALLBACK_TTL: Duration = Duration::from_secs(6 * 60 * 60);

/// Narrative slots rendered by the report PDF and the Markdown export.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Narrative {
    pub thesis: String,
    pub valuation: String,
    #[serde(default)]
    pub bull: Vec<String>,
    #[serde(default)]
    pub bear: Vec<String>,
    pub peers: String,
    #[serde(default)]
    pub catalysts: Vec<String>,
    #[serde(default)]
    pub risks: Vec<String>,
    pub watch: String,
    /// `ai` (every required slot), `hybrid` (some slots), or `deterministic`.
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub generated_at: String,
    #[serde(default)]
    pub cache_key: String,
}

impl Narrative {
    pub fn is_ai(&self) -> bool {
        matches!(self.source.as_str(), "ai" | "hybrid")
    }
}

#[derive(Debug, Clone, Default)]
struct FlagView {
    severity: String,
    code: String,
    message: String,
}

#[derive(Debug, Clone, Default)]
struct EsgView {
    dimension: String,
    traffic: String,
    issue: String,
    transmission: String,
}

/// Everything the prompt and the deterministic fallback need, detached from
/// the analysis struct so it can be unit-tested without network fixtures.
#[derive(Debug, Clone, Default)]
struct Facts {
    ticker: String,
    name: String,
    market: String,
    sector: String,
    currency: String,
    is_bank: bool,
    fiscal_year: i64,
    verdict: String,
    method: String,
    price: Option<f64>,
    base: Option<f64>,
    bull: Option<f64>,
    bear: Option<f64>,
    mos: Option<f64>,
    upside: Option<f64>,
    discount: Option<f64>,
    terminal: Option<f64>,
    implied_growth: Option<f64>,
    revenue_growth: Option<f64>,
    net_margin: Option<f64>,
    gross_margin: Option<f64>,
    roe: Option<f64>,
    pe: Option<f64>,
    pbv: Option<f64>,
    ev_ebitda: Option<f64>,
    dividend_yield: Option<f64>,
    beta: Option<f64>,
    fcf: Option<f64>,
    net_debt_ebitda: Option<f64>,
    cash_conversion: Option<f64>,
    receivable_days: Option<f64>,
    nim: Option<f64>,
    npl: Option<f64>,
    car: Option<f64>,
    peer_pe: Option<f64>,
    peer_pbv: Option<f64>,
    peer_roe: Option<f64>,
    peer_growth: Option<f64>,
    peer_margin: Option<f64>,
    technical: String,
    flags: Vec<FlagView>,
    esg: Vec<EsgView>,
    claims_total: usize,
    claims_verified: usize,
    news: Vec<String>,
    peers: Vec<String>,
}

impl Facts {
    fn from_analysis(a: &FullAnalysis) -> Facts {
        let lr = a.ratios.last().cloned().unwrap_or_default();
        let c = a.consensus.clone().unwrap_or_default();
        let v = &a.valuation;
        let currency = if a.latest.currency.trim().is_empty() {
            a.info.market.currency().to_string()
        } else {
            a.latest.currency.clone()
        };
        Facts {
            ticker: a.info.ticker.clone(),
            name: a.info.name.clone(),
            market: a.info.market.as_str().to_string(),
            sector: a.info.sector.clone(),
            currency,
            is_bank: a.latest.is_bank || a.info.is_bank,
            fiscal_year: a.latest.fiscal_year,
            verdict: if v.verdict_en.trim().is_empty() {
                "HOLD".to_string()
            } else {
                v.verdict_en.trim().to_uppercase()
            },
            method: v.method.clone(),
            price: a.quote.as_ref().and_then(|q| q.price).or(v.current_price),
            base: v.base_value.or(v.weighted_value).or(v.value_per_share),
            bull: v.bull_value,
            bear: v.bear_value,
            mos: v.margin_of_safety_price,
            upside: v.upside_pct,
            discount: v.wacc.or(Some(a.assumptions.wacc)),
            terminal: v.terminal_growth.or(Some(a.assumptions.terminal_growth)),
            implied_growth: v.implied_growth_at_price,
            revenue_growth: lr.revenue_growth,
            net_margin: lr.net_margin,
            gross_margin: lr.gross_margin,
            roe: lr.roe.or(c.roe),
            pe: c.trailing_pe.or(c.forward_pe),
            pbv: c.pbv,
            ev_ebitda: c.ev_ebitda,
            dividend_yield: c.dividend_yield,
            beta: c.beta.or(Some(a.assumptions.beta)),
            fcf: lr.fcf,
            net_debt_ebitda: lr.net_debt_ebitda,
            cash_conversion: lr.cash_conversion,
            receivable_days: lr.receivable_days,
            nim: lr.nim_proxy,
            npl: lr.npl_gross,
            car: lr.car,
            peer_pe: a.peer_median.pe,
            peer_pbv: a.peer_median.pbv,
            peer_roe: a.peer_median.roe,
            peer_growth: a.peer_median.revenue_growth,
            peer_margin: a.peer_median.net_margin,
            technical: a.technicals.signal.clone(),
            flags: a
                .flags
                .iter()
                .take(8)
                .map(|f| FlagView {
                    severity: f.severity.clone(),
                    code: f.code.clone(),
                    message: f.message_en.clone(),
                })
                .collect(),
            esg: a
                .esg
                .iter()
                .take(6)
                .map(|e| EsgView {
                    dimension: e.dimension.clone(),
                    traffic: e.traffic.clone(),
                    issue: e.issue.clone(),
                    transmission: e.transmission.clone(),
                })
                .collect(),
            claims_total: a.claims.len(),
            claims_verified: a.claims.iter().filter(|c| c.status == "verified").count(),
            news: a
                .news
                .iter()
                .take(6)
                .map(|n| format!("{} — {}", n.source.trim(), n.title.trim()))
                .collect(),
            peers: a
                .peers
                .iter()
                .take(5)
                .map(|p| format!("{} ({})", p.ticker, p.name))
                .collect(),
        }
    }

    fn digits(&self) -> usize {
        if self.currency.eq_ignore_ascii_case("IDR") {
            0
        } else {
            2
        }
    }

    fn money(&self, v: f64) -> String {
        money_fmt(v, &self.currency, self.digits())
    }

    /// Placeholder values that are actually available for this company.
    /// The prompt only allows the tokens returned here.
    fn values(&self) -> HashMap<&'static str, String> {
        let mut m: HashMap<&'static str, String> = HashMap::new();
        macro_rules! put {
            ($key:literal, $val:expr, $fmt:expr) => {
                if let Some(x) = $val {
                    if x.is_finite() {
                        m.insert($key, $fmt(x, self));
                    }
                }
            };
        }
        macro_rules! money {
            ($key:literal, $val:expr) => {
                if let Some(x) = $val {
                    if x.is_finite() {
                        m.insert($key, self.money(x));
                    }
                }
            };
        }
        money!("price", self.price);
        money!("base", self.base);
        money!("bear", self.bear);
        money!("bull", self.bull);
        money!("mos", self.mos);
        put!("upside", self.upside, |x, _f: &Facts| signed_pct(x));
        put!("wacc", self.discount, |x, _f: &Facts| pct(x));
        put!("tg", self.terminal, |x, _f: &Facts| pct(x));
        put!("implied_growth", self.implied_growth, |x, _f: &Facts| pct(
            x
        ));
        put!("growth", self.revenue_growth, |x, _f: &Facts| signed_pct(x));
        put!("margin", self.net_margin, |x, _f: &Facts| pct(x));
        put!("gross_margin", self.gross_margin, |x, _f: &Facts| pct(x));
        put!("roe", self.roe, |x, _f: &Facts| pct(x));
        put!("pe", self.pe, |x, _f: &Facts| ratio(x));
        put!("pbv", self.pbv, |x, _f: &Facts| ratio(x));
        put!("ev_ebitda", self.ev_ebitda, |x, _f: &Facts| ratio(x));
        put!("div_yield", self.dividend_yield, |x, _f: &Facts| pct(x));
        put!("beta", self.beta, |x, _f: &Facts| format!("{x:.2}"));
        put!("fcf", self.fcf, |x, _f: &Facts| compact_money(x));
        put!(
            "net_debt_ebitda",
            self.net_debt_ebitda,
            |x, _f: &Facts| format!("{x:.1}x")
        );
        put!(
            "cash_conversion",
            self.cash_conversion,
            |x, _f: &Facts| format!("{x:.2}x")
        );
        put!(
            "receivable_days",
            self.receivable_days,
            |x, _f: &Facts| format!("{x:.0} days")
        );
        put!("nim", self.nim, |x, _f: &Facts| pct(x));
        put!("npl", self.npl, |x, _f: &Facts| pct(x));
        put!("car", self.car, |x, _f: &Facts| pct(x));
        put!("peer_pe", self.peer_pe, |x, _f: &Facts| ratio(x));
        put!("peer_pbv", self.peer_pbv, |x, _f: &Facts| ratio(x));
        put!("peer_roe", self.peer_roe, |x, _f: &Facts| pct(x));
        put!("peer_growth", self.peer_growth, |x, _f: &Facts| signed_pct(
            x
        ));
        put!("peer_margin", self.peer_margin, |x, _f: &Facts| pct(x));
        if self.fiscal_year > 0 {
            m.insert("fy", format!("FY{}", self.fiscal_year));
        }
        if !self.technical.trim().is_empty() {
            m.insert("tech", self.technical.trim().to_string());
        }
        if self.claims_total > 0 {
            m.insert("claims_verified", self.claims_verified.to_string());
            m.insert("claims_total", self.claims_total.to_string());
        }
        let esg_high = self
            .esg
            .iter()
            .filter(|e| e.traffic.eq_ignore_ascii_case("red"))
            .count();
        if esg_high > 0 {
            m.insert("esg_high", esg_high.to_string());
        }
        m
    }
}

fn placeholder_label(key: &str) -> &'static str {
    match key {
        "price" => "current share price",
        "base" => "base-case fair value per share",
        "bear" => "bear-case value per share",
        "bull" => "bull-case value per share",
        "mos" => "margin-of-safety entry price",
        "upside" => "implied upside to base value (signed)",
        "wacc" => "discount rate (WACC or cost of equity)",
        "tg" => "terminal growth rate",
        "implied_growth" => "revenue growth implied by the current price",
        "growth" => "latest revenue growth (signed)",
        "margin" => "latest net margin",
        "gross_margin" => "latest gross margin",
        "roe" => "latest return on equity",
        "pe" => "current P/E",
        "pbv" => "current P/BV",
        "ev_ebitda" => "current EV/EBITDA",
        "div_yield" => "dividend yield",
        "beta" => "beta",
        "fcf" => "latest free cash flow",
        "net_debt_ebitda" => "net debt to EBITDA",
        "cash_conversion" => "cash conversion (CFO/EBITDA)",
        "receivable_days" => "receivable days",
        "nim" => "net interest margin",
        "npl" => "gross non-performing loan ratio",
        "car" => "capital adequacy ratio",
        "peer_pe" => "peer median P/E",
        "peer_pbv" => "peer median P/BV",
        "peer_roe" => "peer median ROE",
        "peer_growth" => "peer median revenue growth",
        "peer_margin" => "peer median net margin",
        "fy" => "latest fiscal year label",
        "tech" => "technical signal",
        "claims_verified" => "number of management claims verified",
        "claims_total" => "number of management claims checked",
        "esg_high" => "number of high-severity ESG issues",
        _ => "verified figure",
    }
}

// ---------------------------------------------------------------------------
// Formatting
// ---------------------------------------------------------------------------

fn grouped(v: f64, digits: usize) -> String {
    let s = format!("{:.*}", digits, v.abs());
    let (int_part, frac) = match s.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (s.as_str(), None),
    };
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    let bytes = int_part.as_bytes();
    for (i, b) in bytes.iter().enumerate() {
        if i > 0 && (bytes.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(*b as char);
    }
    if let Some(f) = frac {
        out.push('.');
        out.push_str(f);
    }
    if v < 0.0 {
        format!("-{out}")
    } else {
        out
    }
}

fn money_fmt(v: f64, currency: &str, digits: usize) -> String {
    format!("{} {}", currency, grouped(v, digits))
}

fn compact_money(v: f64) -> String {
    let a = v.abs();
    let (val, suffix) = if a >= 1e12 {
        (v / 1e12, "T")
    } else if a >= 1e9 {
        (v / 1e9, "B")
    } else if a >= 1e6 {
        (v / 1e6, "M")
    } else if a >= 1e3 {
        (v / 1e3, "K")
    } else {
        (v, "")
    };
    format!("{val:.2}{suffix}")
}

fn pct(v: f64) -> String {
    format!("{:.1}%", v * 100.0)
}

fn signed_pct(v: f64) -> String {
    format!("{:+.1}%", v * 100.0)
}

fn ratio(v: f64) -> String {
    format!("{v:.1}x")
}

// ---------------------------------------------------------------------------
// Prompt
// ---------------------------------------------------------------------------

fn model_name(s: &Settings) -> String {
    let raw = if s.model.trim().is_empty() {
        s.provider.default_model().to_string()
    } else {
        s.model.trim().to_string()
    };
    raw.chars()
        .filter(|c| c.is_ascii_alphanumeric() || "-_.:/".contains(*c))
        .take(128)
        .collect()
}

fn scrub(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut in_digits = false;
    for ch in raw.chars() {
        if ch.is_ascii_digit() {
            if !in_digits {
                out.push('N');
                in_digits = true;
            }
        } else {
            in_digits = false;
            out.push(ch);
        }
    }
    out
}

fn clip(raw: &str, max: usize) -> String {
    let cleaned = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if cleaned.chars().count() <= max {
        return cleaned;
    }
    let mut s: String = cleaned.chars().take(max).collect();
    s.push('…');
    s
}

fn flag_phrase(f: &FlagView) -> String {
    match f.code.as_str() {
        "HIGH_DER" | "MODERATE_DER" => "leverage is elevated".to_string(),
        "LOW_COVERAGE" => "interest coverage is thin".to_string(),
        "HIGH_NETDEBT" | "NETDEBT_WATCH" => "net debt is elevated".to_string(),
        "LOW_CURRENT" => "liquidity is tight".to_string(),
        "NEG_FCF" => "free cash flow is negative".to_string(),
        "HIGH_DSO" => "receivables collection is slow".to_string(),
        "CASH_CONVERSION" => "profit is not converting to operating cash".to_string(),
        "HEALTHY_ROE" => "return on equity is healthy with moderate leverage".to_string(),
        "HIGH_LDR" | "LDR_WATCH" => "loan-to-deposit ratio is elevated".to_string(),
        "LOW_CAR" => "capital adequacy is close to the minimum".to_string(),
        "STRONG_CAR" => "capital adequacy is strong".to_string(),
        "HIGH_NPL" => "non-performing loans are elevated".to_string(),
        "HIGH_BOPO" => "cost efficiency is weak".to_string(),
        _ => clip(&scrub(&f.message), 120),
    }
}

fn prompt(f: &Facts) -> (String, String) {
    let values = f.values();
    let system = "You are a senior equity research analyst writing the synthesis sections of an institutional research report. \
You write in English. You are given only verified, deterministic data. Never invent facts, figures, dates, events, guidance, \
products, management statements or price targets that are not in the data. Never give investment advice. \
Do not type digits anywhere, not even inside a placeholder name: every number must be one of the supplied {{placeholder}} tokens. \
Return strict JSON only, with no markdown fences and no commentary.";

    let mut d = String::new();
    d.push_str(&format!(
        "Company: {}\nTicker: {}\nMarket: {}\nSector: {}\nCurrency: {}\nVerdict: {}\nValuation method: {}\n",
        f.name, f.ticker, f.market, f.sector, f.currency, f.verdict, f.method
    ));
    let lines: &[(&str, &str)] = &[
        ("fy", "Latest fiscal year"),
        ("price", "Current share price"),
        ("base", "Base-case fair value per share"),
        ("bear", "Bear-case value per share"),
        ("bull", "Bull-case value per share"),
        ("mos", "Margin-of-safety entry price"),
        ("upside", "Implied upside to base value"),
        ("wacc", "Discount rate"),
        ("tg", "Terminal growth"),
        (
            "implied_growth",
            "Revenue growth implied by the current price",
        ),
        ("growth", "Latest revenue growth"),
        ("margin", "Latest net margin"),
        ("gross_margin", "Latest gross margin"),
        ("roe", "Latest return on equity"),
        ("pe", "Current P/E"),
        ("pbv", "Current P/BV"),
        ("ev_ebitda", "Current EV/EBITDA"),
        ("div_yield", "Dividend yield"),
        ("beta", "Beta"),
        ("fcf", "Latest free cash flow"),
        ("net_debt_ebitda", "Net debt/EBITDA"),
        ("cash_conversion", "Cash conversion (CFO/EBITDA)"),
        ("receivable_days", "Receivable days"),
        ("nim", "Net interest margin"),
        ("npl", "Gross NPL ratio"),
        ("car", "Capital adequacy ratio"),
        ("peer_pe", "Peer median P/E"),
        ("peer_pbv", "Peer median P/BV"),
        ("peer_roe", "Peer median ROE"),
        ("peer_growth", "Peer median revenue growth"),
        ("peer_margin", "Peer median net margin"),
        ("tech", "Technical signal"),
    ];
    for (key, label) in lines {
        if values.contains_key(key) {
            d.push_str(label);
            d.push_str(": {{");
            d.push_str(key);
            d.push_str("}}\n");
        }
    }

    if !f.flags.is_empty() {
        d.push_str("\nQuality flags:\n");
        let mut seen = HashSet::new();
        for flag in &f.flags {
            let phrase = flag_phrase(flag);
            if !seen.insert(phrase.clone()) {
                continue;
            }
            d.push_str(&format!("- [{}] {}\n", flag.severity, phrase));
        }
    }
    let esg: Vec<&EsgView> = f
        .esg
        .iter()
        .filter(|e| matches!(e.traffic.to_lowercase().as_str(), "red" | "amber"))
        .collect();
    if !esg.is_empty() {
        d.push_str("\nESG issues:\n");
        for e in esg.iter().take(4) {
            d.push_str(&format!(
                "- [{}] {}: {} — {}\n",
                e.traffic,
                e.dimension,
                clip(&scrub(&e.issue), 90),
                clip(&scrub(&e.transmission), 120)
            ));
        }
    }
    if f.claims_total > 0 && values.contains_key("claims_verified") {
        d.push_str(
            "\nManagement claim cross-checks: {{claims_verified}} of {{claims_total}} verified.\n",
        );
    }
    if !f.news.is_empty() {
        d.push_str("\nRecent headlines:\n");
        for n in f.news.iter().take(5) {
            d.push_str(&format!("- {}\n", clip(&scrub(n), 140)));
        }
    }
    if !f.peers.is_empty() {
        d.push_str(&format!(
            "\nPeer set: {}\n",
            clip(&scrub(&f.peers.join(", ")), 220)
        ));
    }

    let mut allowed = String::new();
    let mut keys: Vec<&&str> = values.keys().collect();
    keys.sort_unstable();
    for key in keys {
        allowed.push_str("- {{");
        allowed.push_str(key);
        allowed.push_str("}}: ");
        allowed.push_str(placeholder_label(key));
        allowed.push('\n');
    }

    let user = format!(
        "Write the narrative slots for the attached equity research report.\n\n\
DATA\n{d}\n\
PLACEHOLDER TOKENS (the only numbers you may use; they are replaced with formatted values)\n{allowed}\n\
RULES\n\
- English only. Plain prose; no markdown, headings, bullet characters or code fences inside strings.\n\
- Use zero digits (0-9) in every string. For the year write {{{{fy}}}}. Spell out counts as words only if needed.\n\
  WRONG: \"P/E of 12\" or \"up 17%\" or \"FY2025\". RIGHT: \"a P/E of {{{{pe}}}}\" or \"upside of {{{{upside}}}}\" or \"in {{{{fy}}}}\".\n\
  A digit anywhere rejects that whole slot and wastes the report.\n\
- Use only facts present in DATA. Do not mention events, products, guidance, management statements or logic not present there.\n\
- thesis: 2-3 sentences (max 85 words) on what the market may be mispricing and why the risk/reward is asymmetric or balanced.\n\
- valuation: 2-3 sentences (max 85 words) on the gap between price and base value, the bear-bull range, and the assumptions that drive the result.\n\
- bull: exactly 3 short bullets, each tied to a specific supplied figure or green flag.\n\
- bear: exactly 3 short bullets, each tied to a specific supplied figure, amber/red flag, claim or ESG issue.\n\
- peers: 1-2 sentences comparing the company's multiples and profitability with the peer medians.\n\
- catalysts: 0-3 short bullets drawn only from the supplied headlines or flags; use an empty array if none are supplied.\n\
- risks: 2-3 short bullets drawn only from the supplied flags, ESG issues and claim cross-checks.\n\
- watch: 2-3 sentences on what would confirm or invalidate the thesis, using the supplied metrics.\n\n\
Return JSON with exactly these keys: thesis (string), valuation (string), bull (array of strings), bear (array of strings), \
peers (string), catalysts (array of strings), risks (array of strings), watch (string).",
    );
    (system.to_string(), user)
}

/// The one corrective follow-up: the original task plus the exact rejection
/// reasons, so a model that merely typed "P/E of 12" can fix it instead of
/// losing the whole slot.
fn retry_prompt(system: &str, user: &str, previous: &str, rejects: &[String]) -> (String, String) {
    let prev = clip(previous.trim(), 4000);
    let mut reasons = String::new();
    for r in rejects.iter().take(16) {
        reasons.push_str("- ");
        reasons.push_str(r);
        reasons.push('\n');
    }
    let user = format!(
        "{user}\n\
         CORRECTION\nThe previous reply was rejected by the validator for these reasons:\n{reasons}\n\
         Previous reply (fix it, do not repeat these mistakes):\n<<<\n{prev}\n>>>\n\
         Return the full JSON again with every key. Use the {{{{placeholder}}}} tokens for all numbers, keep each string within its limit, \
         and keep bull/bear at least two items each. JSON only.",
    );
    (system.to_string(), user)
}

// ---------------------------------------------------------------------------
// Validation and assembly
// ---------------------------------------------------------------------------

fn placeholder_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\{\{([a-z_]+)\}\}").expect("placeholder regex"))
}

fn digit_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"[0-9]").expect("digit regex"))
}

fn banned_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)\b(as an ai|language model|i cannot|i'm sorry|investment advice)\b")
            .expect("banned phrase regex")
    })
}

/// Boolean form of [`slot_reason`], kept for the validator tests.
#[cfg(test)]
fn valid_slot(raw: &str, max_chars: usize, values: &HashMap<&'static str, String>) -> bool {
    slot_reason(raw, max_chars, values).is_none()
}

/// Why a slot was rejected, or `None` when it is valid. One reason per slot,
/// shortest first, so the corrective retry can quote it back to the model.
fn slot_reason(
    raw: &str,
    max_chars: usize,
    values: &HashMap<&'static str, String>,
) -> Option<String> {
    let text = raw.trim();
    if text.is_empty() {
        return Some("is empty".to_string());
    }
    if text.chars().count() > max_chars {
        return Some(format!("is longer than {max_chars} characters"));
    }
    if let Some(m) = digit_re().find(text) {
        return Some(format!(
            "contains the digit '{}'; write every number as a {{{{placeholder}}}} token",
            m.as_str()
        ));
    }
    if banned_re().is_match(text) {
        return Some("uses a banned phrase (AI/disclaimer boilerplate)".to_string());
    }
    let mut unknown: Option<String> = None;
    placeholder_re().replace_all(text, |caps: &regex::Captures| {
        if values.contains_key(&caps[1]) {
            ""
        } else {
            unknown.get_or_insert_with(|| caps[1].to_string());
            ""
        }
    });
    if let Some(name) = unknown {
        return Some(format!(
            "uses the unknown placeholder {{{{{name}}}}}; use only supplied tokens"
        ));
    }
    let stripped = placeholder_re().replace_all(text, "");
    if stripped.contains('{') || stripped.contains('}') {
        return Some("has a stray brace outside a {{placeholder}}".to_string());
    }
    if stripped.contains("```") {
        return Some("contains a code fence".to_string());
    }
    None
}

fn substitute(raw: &str, values: &HashMap<&'static str, String>) -> Option<String> {
    let mut unknown = false;
    let out = placeholder_re().replace_all(raw.trim(), |caps: &regex::Captures| {
        match values.get(&caps[1]) {
            Some(v) => v.clone(),
            None => {
                unknown = true;
                String::new()
            }
        }
    });
    if unknown {
        None
    } else {
        Some(out.into_owned())
    }
}

fn slot(
    raw: Option<String>,
    max_chars: usize,
    values: &HashMap<&'static str, String>,
    field: &str,
    rejects: &mut Vec<String>,
) -> Option<String> {
    let text = raw?;
    if let Some(why) = slot_reason(&text, max_chars, values) {
        rejects.push(format!("{field} {why}"));
        return None;
    }
    substitute(&text, values)
}

fn list_slot(
    raw: Vec<String>,
    min_items: usize,
    max_items: usize,
    max_chars: usize,
    values: &HashMap<&'static str, String>,
    require_placeholder: bool,
    field: &str,
    rejects: &mut Vec<String>,
) -> Option<Vec<String>> {
    let mut out = Vec::new();
    if raw.len() < min_items {
        rejects.push(format!("{field} needs at least {min_items} items"));
    }
    for (i, item) in raw.into_iter().enumerate() {
        if require_placeholder && !placeholder_re().is_match(&item) {
            rejects.push(format!(
                "{field}[{i}] has no {{{{placeholder}}}}; tie it to a supplied figure"
            ));
            continue;
        }
        if let Some(s) = slot(
            Some(item),
            max_chars,
            values,
            &format!("{field}[{i}]"),
            rejects,
        ) {
            out.push(s);
        }
        if out.len() >= max_items {
            break;
        }
    }
    if out.len() >= min_items {
        Some(out)
    } else {
        rejects.push(format!(
            "{field} kept only {} of {min_items} required items",
            out.len()
        ));
        None
    }
}

fn extract_json(raw: &str) -> Option<&str> {
    let t = raw.trim();
    let t = t
        .strip_prefix("```json")
        .or_else(|| t.strip_prefix("```"))
        .unwrap_or(t)
        .trim();
    let t = t.strip_suffix("```").unwrap_or(t).trim();
    let start = t.find('{')?;
    let end = t.rfind('}')?;
    if end <= start {
        return None;
    }
    Some(&t[start..=end])
}

fn str_field(v: Option<&serde_json::Value>) -> Option<String> {
    v.and_then(|x| x.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn str_vec_field(v: Option<&serde_json::Value>) -> Vec<String> {
    v.and_then(|x| x.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// Validate the model's JSON and assemble a narrative, keeping deterministic
/// text for slots that fail validation. The rejection reasons are always
/// returned (even when the narrative itself is `None`) so the caller can ask
/// the model once more with concrete feedback.
fn assemble(raw: &str, f: &Facts) -> (Option<Narrative>, Vec<String>) {
    let mut rejects: Vec<String> = Vec::new();
    let Some(json) = extract_json(raw) else {
        rejects.push("the reply was not JSON; return one JSON object with the keys below".into());
        return (None, rejects);
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(json) else {
        rejects.push("the JSON did not parse; check quotes, commas and no trailing text".into());
        return (None, rejects);
    };
    let Some(obj) = value.as_object() else {
        rejects.push("the top-level JSON value must be an object".into());
        return (None, rejects);
    };
    let values = f.values();
    let mut n = deterministic(f);

    let mut ai_slots = 0usize;
    if let Some(s) = slot(
        str_field(obj.get("thesis")),
        900,
        &values,
        "thesis",
        &mut rejects,
    ) {
        n.thesis = s;
        ai_slots += 1;
    }
    if let Some(s) = slot(
        str_field(obj.get("valuation")),
        900,
        &values,
        "valuation",
        &mut rejects,
    ) {
        n.valuation = s;
        ai_slots += 1;
    }
    if let Some(s) = slot(
        str_field(obj.get("peers")),
        700,
        &values,
        "peers",
        &mut rejects,
    ) {
        n.peers = s;
        ai_slots += 1;
    }
    if let Some(s) = slot(
        str_field(obj.get("watch")),
        800,
        &values,
        "watch",
        &mut rejects,
    ) {
        n.watch = s;
        ai_slots += 1;
    }
    if let Some(items) = list_slot(
        str_vec_field(obj.get("bull")),
        2,
        4,
        280,
        &values,
        true,
        "bull",
        &mut rejects,
    ) {
        n.bull = items;
        ai_slots += 1;
    }
    if let Some(items) = list_slot(
        str_vec_field(obj.get("bear")),
        2,
        4,
        280,
        &values,
        true,
        "bear",
        &mut rejects,
    ) {
        n.bear = items;
        ai_slots += 1;
    }
    let catalysts = str_vec_field(obj.get("catalysts"));
    if !catalysts.is_empty() {
        if let Some(items) = list_slot(
            catalysts,
            1,
            3,
            260,
            &values,
            false,
            "catalysts",
            &mut rejects,
        ) {
            n.catalysts = items;
            ai_slots += 1;
        }
    }
    if let Some(items) = list_slot(
        str_vec_field(obj.get("risks")),
        2,
        4,
        300,
        &values,
        false,
        "risks",
        &mut rejects,
    ) {
        n.risks = items;
        ai_slots += 1;
    }

    if ai_slots == 0 {
        return (None, rejects);
    }
    n.source = if ai_slots >= 6 { "ai" } else { "hybrid" }.to_string();
    (Some(n), rejects)
}

// ---------------------------------------------------------------------------
// Deterministic fallback
// ---------------------------------------------------------------------------

fn push_sentence(out: &mut String, text: String) {
    if out.is_empty() {
        out.push_str(&text);
    } else {
        out.push(' ');
        out.push_str(&text);
    }
}

fn end_sentence(text: &str) -> String {
    let t = text.trim();
    if t.is_empty() || t.ends_with(['.', '!', '?']) {
        t.to_string()
    } else {
        format!("{t}.")
    }
}

fn deterministic(f: &Facts) -> Narrative {
    let mut thesis = format!("{} ({}) ", f.name, f.ticker);
    match (f.price, f.base) {
        (Some(p), Some(b)) => {
            thesis.push_str(&format!(
                "trades at {} against a base-case fair value of {}",
                f.money(p),
                f.money(b)
            ));
            if let Some(u) = f.upside {
                thesis.push_str(&format!(", implying {} upside", signed_pct(u)));
            }
            thesis.push('.');
        }
        (Some(p), None) => {
            thesis.push_str(&format!("trades at {}.", f.money(p)));
        }
        _ => thesis.push_str("is valued from the supplied audited financials."),
    }
    push_sentence(
        &mut thesis,
        format!("The valuation uses the {} method", f.method),
    );
    let mut basis = String::new();
    if let Some(w) = f.discount {
        basis.push_str(&format!("at a {} discount rate", pct(w)));
    }
    if let Some(g) = f.terminal {
        if basis.is_empty() {
            basis.push_str(&format!("at {} terminal growth", pct(g)));
        } else {
            basis.push_str(&format!(" and {} terminal growth", pct(g)));
        }
    }
    if !basis.is_empty() {
        thesis.push(' ');
        thesis.push_str(&basis);
        thesis.push('.');
    }
    if let (Some(bear), Some(bull)) = (f.bear, f.bull) {
        push_sentence(
            &mut thesis,
            format!(
                "The bear-bull range is {} to {}.",
                f.money(bear),
                f.money(bull)
            ),
        );
    }
    if let Some(flag) = f.flags.iter().find(|x| x.severity == "red") {
        push_sentence(
            &mut thesis,
            end_sentence(&format!("The main red flag is {}", flag.message)),
        );
    }

    let mut valuation = format!(
        "The {} model yields {} per share",
        f.method,
        f.base.map(|x| f.money(x)).unwrap_or_else(|| "n/a".into())
    );
    if let Some(p) = f.price {
        valuation.push_str(&format!(" versus a market price of {}", f.money(p)));
    }
    if let Some(u) = f.upside {
        valuation.push_str(&format!(" ({} implied upside)", signed_pct(u)));
    }
    valuation.push('.');
    if let Some(m) = f.mos {
        push_sentence(
            &mut valuation,
            format!("The margin-of-safety entry is {}.", f.money(m)),
        );
    }
    if let Some(ig) = f.implied_growth {
        push_sentence(
            &mut valuation,
            format!(
                "At the current price, the market implies {} revenue growth over five years.",
                pct(ig)
            ),
        );
    }
    if let (Some(w), Some(g)) = (f.discount, f.terminal) {
        push_sentence(
            &mut valuation,
            format!(
                "A {} discount rate and {} terminal growth drive the result.",
                pct(w),
                pct(g)
            ),
        );
    }

    let mut bull: Vec<String> = Vec::new();
    let mut shortfalls: Vec<String> = Vec::new();

    // Only call a metric a bull point when it actually beats the peer median;
    // a shortfall belongs in the bear case.
    match (f.revenue_growth, f.peer_growth) {
        (Some(g), Some(pg)) if g >= pg => bull.push(format!(
            "Revenue growth of {} versus a peer median of {}.",
            signed_pct(g),
            signed_pct(pg)
        )),
        (Some(g), Some(pg)) => shortfalls.push(format!(
            "Revenue growth of {} trails the peer median of {}.",
            signed_pct(g),
            signed_pct(pg)
        )),
        (Some(g), None) => bull.push(format!(
            "Revenue growth of {} in the latest fiscal year.",
            signed_pct(g)
        )),
        _ => {}
    }
    match (f.net_margin, f.peer_margin) {
        (Some(m), Some(pm)) if m >= pm => bull.push(format!(
            "Net margin of {} versus a peer median of {}.",
            pct(m),
            pct(pm)
        )),
        (Some(m), Some(pm)) => shortfalls.push(format!(
            "Net margin of {} trails the peer median of {}.",
            pct(m),
            pct(pm)
        )),
        (Some(m), None) => bull.push(format!("Net margin of {}.", pct(m))),
        _ => {}
    }
    match (f.roe, f.peer_roe) {
        (Some(r), Some(pr)) if r >= pr => bull.push(format!(
            "ROE of {} versus a peer median of {}.",
            pct(r),
            pct(pr)
        )),
        (Some(r), Some(pr)) => shortfalls.push(format!(
            "ROE of {} trails the peer median of {}.",
            pct(r),
            pct(pr)
        )),
        (Some(r), None) => bull.push(format!("ROE of {}.", pct(r))),
        _ => {}
    }
    if bull.len() < 3 {
        if let (Some(pe), Some(ppe)) = (f.pe, f.peer_pe) {
            if pe < ppe {
                bull.push(format!(
                    "P/E of {} below the peer median of {}.",
                    ratio(pe),
                    ratio(ppe)
                ));
            }
        }
    }
    if bull.len() < 3 {
        if let Some(fcf) = f.fcf {
            if fcf > 0.0 {
                bull.push(format!(
                    "Free cash flow of {} in the latest year.",
                    compact_money(fcf)
                ));
            }
        }
    }
    if bull.len() < 3 {
        if let Some(d) = f.dividend_yield {
            if d > 0.0 {
                bull.push(format!("Dividend yield of {}.", pct(d)));
            }
        }
    }
    if bull.len() < 3 {
        if let Some(beta) = f.beta {
            bull.push(format!(
                "Beta of {:.2} frames the market sensitivity.",
                beta
            ));
        }
    }
    if bull.len() < 3 {
        if let Some(b) = f.base {
            bull.push(format!("Base-case fair value of {} per share.", f.money(b)));
        }
    }
    bull.truncate(3);

    let mut bear: Vec<String> = Vec::new();
    if let Some(n) = f.net_debt_ebitda {
        if n > 3.0 {
            bear.push(format!(
                "Net debt/EBITDA of {:.1}x leaves limited headroom.",
                n
            ));
        }
    }
    for flag in f.flags.iter().filter(|x| x.severity != "green").take(2) {
        bear.push(end_sentence(&flag.message));
    }
    if let Some(e) = f.esg.iter().find(|x| x.traffic == "red") {
        bear.push(end_sentence(&format!(
            "ESG stress: {} ({}) transmits through {}",
            e.issue, e.dimension, e.transmission
        )));
    }
    bear.extend(shortfalls);
    if bear.len() < 3 {
        if let (Some(pe), Some(ppe)) = (f.pe, f.peer_pe) {
            if pe > ppe {
                bear.push(format!(
                    "P/E of {} is above the peer median of {}.",
                    ratio(pe),
                    ratio(ppe)
                ));
            }
        }
    }
    if bear.len() < 2 {
        bear.push("Execution risk remains around the forecast assumptions.".to_string());
    }
    if bear.len() < 2 {
        bear.push(
            "The valuation is sensitive to the discount rate and terminal growth.".to_string(),
        );
    }
    bear.truncate(4);

    let mut peers = format!(
        "{} trades at {} P/E and {} P/BV",
        f.ticker,
        f.pe.map(ratio).unwrap_or_else(|| "n/a".into()),
        f.pbv.map(ratio).unwrap_or_else(|| "n/a".into())
    );
    if let (Some(pe), Some(pbv)) = (f.peer_pe, f.peer_pbv) {
        peers.push_str(&format!(
            " versus peer medians of {} and {}",
            ratio(pe),
            ratio(pbv)
        ));
    }
    peers.push('.');
    if let (Some(r), Some(pr)) = (f.roe, f.peer_roe) {
        push_sentence(
            &mut peers,
            format!(
                "ROE of {} compares with a peer median of {}.",
                pct(r),
                pct(pr)
            ),
        );
    }
    if let (Some(g), Some(pg)) = (f.revenue_growth, f.peer_growth) {
        push_sentence(
            &mut peers,
            format!(
                "Revenue growth of {} compares with a peer median of {}.",
                signed_pct(g),
                signed_pct(pg)
            ),
        );
    }

    let catalysts: Vec<String> = f.news.iter().take(3).cloned().collect();

    let mut risks: Vec<String> = f
        .flags
        .iter()
        .filter(|x| x.severity != "green")
        .take(2)
        .map(|x| end_sentence(&x.message))
        .collect();
    for e in f.esg.iter().filter(|x| x.traffic == "red").take(1) {
        risks.push(end_sentence(&format!(
            "{} — {}: {}",
            e.dimension, e.issue, e.transmission
        )));
    }
    if f.claims_total > 0 {
        risks.push(format!(
            "Management claims: {} of {} cross-checks verified.",
            f.claims_verified, f.claims_total
        ));
    }
    if risks.len() < 2 {
        risks.push("Filing disclosures should be re-checked before the next results.".to_string());
    }
    risks.truncate(4);

    let mut watch = String::new();
    let mut triggers: Vec<String> = Vec::new();
    if f.is_bank {
        if let Some(nim) = f.nim {
            triggers.push(format!("a net interest margin below {}", pct(nim)));
        }
        if let Some(npl) = f.npl {
            triggers.push(format!("gross NPLs above {}", pct(npl)));
        }
        if let Some(car) = f.car {
            triggers.push(format!("a capital adequacy ratio below {}", pct(car)));
        }
    } else {
        if let Some(gm) = f.gross_margin {
            triggers.push(format!(
                "a gross margin below {}",
                pct((gm - 0.05).max(0.0))
            ));
        }
        if let Some(days) = f.receivable_days {
            triggers.push(format!("receivable days above {:.0}", days * 1.5));
        }
        if let Some(cc) = f.cash_conversion {
            triggers.push(format!("cash conversion below {:.2}x", cc.min(0.5)));
        }
    }
    if !triggers.is_empty() {
        let joined = triggers.join(", ");
        let mut chars = joined.chars();
        let lead = chars
            .next()
            .map(|c| c.to_uppercase().collect::<String>())
            .unwrap_or_default();
        watch.push_str(&format!(
            "{lead}{} would weaken the thesis. ",
            chars.as_str()
        ));
    }
    if let Some(b) = f.base {
        push_sentence(
            &mut watch,
            format!(
                "A sustained move above {} with revenue growth at or above {} would confirm it.",
                f.money(b),
                f.revenue_growth
                    .map(pct)
                    .unwrap_or_else(|| "the current rate".into())
            ),
        );
    }
    if watch.trim().is_empty() {
        watch = "Track the next filing for changes to revenue growth, margins and leverage."
            .to_string();
    }

    Narrative {
        thesis,
        valuation,
        bull,
        bear,
        peers,
        catalysts,
        risks,
        watch,
        source: "deterministic".to_string(),
        model: String::new(),
        // Kept empty so the PDF cache key stays stable when no model is
        // configured; the report header carries the real generation time.
        generated_at: String::new(),
        cache_key: String::new(),
    }
}

// ---------------------------------------------------------------------------
// Cache
// ---------------------------------------------------------------------------

fn cache_key(f: &Facts, settings: &Settings) -> String {
    let mut h = Sha256::new();
    h.update(PROMPT_VERSION.as_bytes());
    h.update(settings.provider.as_str().as_bytes());
    h.update(model_name(settings).as_bytes());
    for s in [
        f.ticker.as_str(),
        f.name.as_str(),
        f.market.as_str(),
        f.sector.as_str(),
        f.currency.as_str(),
        f.verdict.as_str(),
        f.method.as_str(),
        f.technical.as_str(),
    ] {
        h.update(s.as_bytes());
        h.update([0u8]);
    }
    h.update(f.fiscal_year.to_le_bytes());
    h.update([u8::from(f.is_bank)]);
    let nums = [
        f.price,
        f.base,
        f.bull,
        f.bear,
        f.mos,
        f.upside,
        f.discount,
        f.terminal,
        f.implied_growth,
        f.revenue_growth,
        f.net_margin,
        f.gross_margin,
        f.roe,
        f.pe,
        f.pbv,
        f.ev_ebitda,
        f.dividend_yield,
        f.beta,
        f.fcf,
        f.net_debt_ebitda,
        f.cash_conversion,
        f.receivable_days,
        f.nim,
        f.npl,
        f.car,
        f.peer_pe,
        f.peer_pbv,
        f.peer_roe,
        f.peer_growth,
        f.peer_margin,
    ];
    for n in nums {
        h.update(
            n.filter(|x| x.is_finite())
                .unwrap_or(f64::NAN)
                .to_bits()
                .to_le_bytes(),
        );
    }
    for flag in &f.flags {
        h.update(flag.severity.as_bytes());
        h.update(flag.code.as_bytes());
        h.update(flag.message.as_bytes());
        h.update([0u8]);
    }
    for e in &f.esg {
        h.update(e.dimension.as_bytes());
        h.update(e.traffic.as_bytes());
        h.update(e.issue.as_bytes());
        h.update(e.transmission.as_bytes());
        h.update([0u8]);
    }
    h.update(f.claims_total.to_le_bytes());
    h.update(f.claims_verified.to_le_bytes());
    for n in &f.news {
        h.update(n.as_bytes());
        h.update([0u8]);
    }
    for p in &f.peers {
        h.update(p.as_bytes());
        h.update([0u8]);
    }
    hex::encode(h.finalize())
}

fn cache_dir() -> PathBuf {
    crate::paths::data_root().join("cache").join("narratives")
}

fn cache_path(f: &Facts, key: &str) -> PathBuf {
    let safe: String = f
        .ticker
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' {
                c
            } else {
                '_'
            }
        })
        .collect();
    cache_dir().join(format!("{safe}_{}.json", &key[..16.min(key.len())]))
}

fn key_lock(key: &str) -> std::sync::Arc<tokio::sync::Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<String, std::sync::Arc<tokio::sync::Mutex<()>>>>> =
        OnceLock::new();
    let map = LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = map.lock().unwrap_or_else(|e| e.into_inner());
    guard
        .entry(key.to_string())
        .or_insert_with(|| std::sync::Arc::new(tokio::sync::Mutex::new(())))
        .clone()
}

async fn read_cache(path: &Path) -> Option<Narrative> {
    let bytes = tokio::fs::read(path).await.ok()?;
    let n: Narrative = serde_json::from_slice(&bytes).ok()?;
    if n.thesis.trim().is_empty() || n.source.trim().is_empty() {
        return None;
    }
    // A cached fallback is only trusted for a while: the old code never cached
    // it, so a stale fallback would otherwise pin the report forever.
    if n.source == "deterministic" {
        let fresh = tokio::fs::metadata(path)
            .await
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.elapsed().ok())
            .map(|age| age < FALLBACK_TTL)
            .unwrap_or(false);
        if !fresh {
            return None;
        }
    }
    Some(n)
}

async fn write_cache(path: &Path, n: &Narrative) {
    let Some(dir) = path.parent() else {
        return;
    };
    if tokio::fs::create_dir_all(dir).await.is_err() {
        return;
    }
    let Ok(buf) = serde_json::to_vec_pretty(n) else {
        return;
    };
    let tmp = path.with_extension("json.tmp");
    if tokio::fs::write(&tmp, &buf).await.is_ok() {
        let _ = tokio::fs::rename(&tmp, path).await;
    }
}

// ---------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------

/// Build the narrative for a completed analysis. Never fails: a missing key, a
/// timeout, or an invalid model response yields deterministic text.
pub async fn build(settings: &Settings, a: &FullAnalysis) -> Narrative {
    let facts = Facts::from_analysis(a);
    let key = cache_key(&facts, settings);
    let path = cache_path(&facts, &key);

    if let Some(mut cached) = read_cache(&path).await {
        cached.cache_key = key;
        return cached;
    }
    if !settings.has_key() {
        let mut n = deterministic(&facts);
        n.cache_key = key;
        return n;
    }

    // One call per key: a PDF click racing the background warmer waits here and
    // then reads the cache instead of paying for a second completion.
    let lock = key_lock(&key);
    let _guard = lock.lock().await;
    if let Some(mut cached) = read_cache(&path).await {
        cached.cache_key = key;
        return cached;
    }

    let n = resolve_model(settings, &facts, |system, user, max_tokens| {
        let settings = settings.clone();
        let system = system.to_string();
        let user = user.to_string();
        async move {
            tokio::time::timeout(
                LLM_TIMEOUT,
                crate::llm::complete(&settings, &system, &user, max_tokens),
            )
            .await
        }
    })
    .await;
    let mut n = n;
    n.cache_key = key.clone();
    // Cache deterministic fallbacks too: otherwise every PDF click re-pays the
    // LLM timeout for the same inputs. A later retry after a bump of
    // PROMPT_VERSION produces a new key and a fresh attempt.
    write_cache(&path, &n).await;
    n
}

/// Ask the model, validate, and retry at most once with the rejection reasons.
/// Falls back to deterministic text when nothing validates. Pure of I/O apart
/// from the injected `complete`, so it is unit-testable.
async fn resolve_model<F, Fut>(settings: &Settings, facts: &Facts, complete: F) -> Narrative
where
    F: Fn(String, String, u32) -> Fut,
    Fut: std::future::Future<
        Output = std::result::Result<
            std::result::Result<String, anyhow::Error>,
            tokio::time::error::Elapsed,
        >,
    >,
{
    let (system, user) = prompt(facts);
    let raw = match call(&complete, &system, &user, FIRST_TOKENS).await {
        Ok(text) => text,
        Err(reason) => {
            eprintln!("narrative: LLM call failed: {reason}");
            return deterministic(facts);
        }
    };
    let (mut parsed, rejects) = assemble(&raw, facts);
    if !rejects.is_empty() {
        let (rs, ru) = retry_prompt(&system, &user, &raw, &rejects);
        match call(&complete, &rs, &ru, RETRY_TOKENS).await {
            Ok(text) => {
                let (retry_parsed, retry_rejects) = assemble(&text, facts);
                if retry_parsed.is_some() {
                    parsed = retry_parsed;
                    if !retry_rejects.is_empty() {
                        eprintln!(
                            "narrative: kept deterministic text for {} slot(s) after retry",
                            retry_rejects.len()
                        );
                    }
                }
            }
            Err(reason) => eprintln!("narrative: corrective retry failed: {reason}"),
        }
    }
    match parsed {
        Some(mut n) => {
            n.model = model_name(settings);
            n
        }
        None => {
            eprintln!("narrative: model response failed validation; using deterministic text");
            deterministic(facts)
        }
    }
}

async fn call<F, Fut>(
    complete: &F,
    system: &str,
    user: &str,
    max_tokens: u32,
) -> Result<String, String>
where
    F: Fn(String, String, u32) -> Fut,
    Fut: std::future::Future<
        Output = std::result::Result<
            std::result::Result<String, anyhow::Error>,
            tokio::time::error::Elapsed,
        >,
    >,
{
    match complete(system.to_string(), user.to_string(), max_tokens).await {
        Ok(Ok(text)) => Ok(text),
        Ok(Err(e)) => Err(e.to_string()),
        Err(_) => Err("timed out".to_string()),
    }
}

/// Markdown block for the export, with a caller-chosen heading.
pub fn render_markdown(n: &Narrative, heading: &str) -> String {
    let mut s = String::new();
    s.push_str(&format!("## {heading}\n\n"));
    if !n.thesis.trim().is_empty() {
        s.push_str(n.thesis.trim());
        s.push_str("\n\n");
    }
    if !n.valuation.trim().is_empty() {
        s.push_str(n.valuation.trim());
        s.push_str("\n\n");
    }
    if !n.bull.is_empty() || !n.bear.is_empty() {
        s.push_str("### Investment drivers\n\n");
        for b in &n.bull {
            s.push_str(&format!("- **Bull:** {}\n", b.trim()));
        }
        for b in &n.bear {
            s.push_str(&format!("- **Bear:** {}\n", b.trim()));
        }
        s.push('\n');
    }
    if !n.peers.trim().is_empty() {
        s.push_str(&format!(
            "### Relative positioning\n\n{}\n\n",
            n.peers.trim()
        ));
    }
    if !n.catalysts.is_empty() {
        s.push_str("### Catalysts\n\n");
        for c in &n.catalysts {
            s.push_str(&format!("- {}\n", c.trim()));
        }
        s.push('\n');
    }
    if !n.risks.is_empty() {
        s.push_str("### Key risks\n\n");
        for r in &n.risks {
            s.push_str(&format!("- {}\n", r.trim()));
        }
        s.push('\n');
    }
    if !n.watch.trim().is_empty() {
        s.push_str(&format!(
            "### What would change the view\n\n{}\n\n",
            n.watch.trim()
        ));
    }
    if n.is_ai() {
        let model = if n.model.trim().is_empty() {
            "the configured model".to_string()
        } else {
            n.model.trim().to_string()
        };
        s.push_str(&format!(
            "_AI-assisted synthesis from verified figures ({model}); every number is substituted deterministically._\n\n"
        ));
    } else {
        s.push_str(
            "_Deterministic synthesis from verified figures; add an LLM API key in Settings for AI-assisted prose._\n\n",
        );
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts() -> Facts {
        Facts {
            ticker: "BBCA".into(),
            name: "Bank Central Asia".into(),
            market: "IDX".into(),
            sector: "Financials".into(),
            currency: "IDR".into(),
            fiscal_year: 2025,
            verdict: "BUY".into(),
            method: "Excess Return".into(),
            price: Some(9500.0),
            base: Some(11200.0),
            bear: Some(8200.0),
            bull: Some(13100.0),
            mos: Some(9800.0),
            upside: Some(0.178_947),
            discount: Some(0.105),
            terminal: Some(0.03),
            implied_growth: Some(0.072),
            revenue_growth: Some(0.091),
            net_margin: Some(0.35),
            roe: Some(0.21),
            pe: Some(18.2),
            pbv: Some(3.1),
            ev_ebitda: Some(12.4),
            dividend_yield: Some(0.028),
            beta: Some(0.9),
            peer_pe: Some(15.0),
            peer_pbv: Some(2.2),
            peer_roe: Some(0.17),
            peer_growth: Some(0.08),
            peer_margin: Some(0.28),
            technical: "Bullish".into(),
            flags: vec![FlagView {
                severity: "amber".into(),
                code: "NETDEBT_WATCH".into(),
                message: "Net debt/EBITDA 3.2x".into(),
            }],
            esg: vec![],
            claims_total: 5,
            claims_verified: 3,
            news: vec!["Antara — Bank reports quarterly results".into()],
            peers: vec!["BBRI (Bank Rakyat Indonesia)".into()],
            ..Default::default()
        }
    }

    fn values() -> HashMap<&'static str, String> {
        facts().values()
    }

    #[test]
    fn extracts_json_from_fences_and_prose() {
        let raw = "Here you go:\n```json\n{\"thesis\":\"ok\"}\n```\n";
        assert_eq!(extract_json(raw), Some("{\"thesis\":\"ok\"}"));
        assert_eq!(extract_json("{\"a\":1}"), Some("{\"a\":1}"));
        assert_eq!(extract_json("no json"), None);
    }

    #[test]
    fn formats_money_and_percentages() {
        let f = facts();
        assert_eq!(f.money(9500.0), "IDR 9,500");
        assert_eq!(f.money(-1234.0), "IDR -1,234");
        assert_eq!(money_fmt(1234.5, "USD", 2), "USD 1,234.50");
        assert_eq!(signed_pct(0.178_947), "+17.9%");
        assert_eq!(pct(0.105), "10.5%");
        assert_eq!(ratio(18.2), "18.2x");
    }

    #[test]
    fn validation_rejects_digits_and_unknown_placeholders() {
        let v = values();
        assert!(valid_slot("The base value is {{base}}.", 200, &v));
        assert!(!valid_slot("The base value is 11200.", 200, &v));
        assert!(!valid_slot("The base value is {{nope}}.", 200, &v));
        assert!(!valid_slot("", 200, &v));
        assert!(!valid_slot("As an AI, I cannot say.", 200, &v));
        assert!(!valid_slot("Unclosed {{base", 200, &v));
    }

    #[test]
    fn substitution_uses_formatted_values() {
        let v = values();
        let out = substitute("Price {{price}}, upside {{upside}}.", &v).unwrap();
        assert_eq!(out, "Price IDR 9,500, upside +17.9%.");
        assert!(substitute("Unknown {{missing}}.", &v).is_none());
    }

    #[test]
    fn assembles_valid_json_and_keeps_deterministic_fallbacks() {
        let raw = r#"{
            "thesis": "The market may be mispricing {{ticker_placeholder}}",
            "valuation": "Base value is {{base}} against a price of {{price}}.",
            "bull": ["Revenue growth of {{growth}}.", "ROE of {{roe}}.", "P/E of {{pe}}."],
            "bear": ["Net debt/EBITDA of {{net_debt_ebitda}}.", "P/E of {{pe}}.", "Margin of {{margin}}."],
            "peers": "P/E {{pe}} versus peers at {{peer_pe}}.",
            "catalysts": ["Recent quarterly results."],
            "risks": ["Leverage is elevated.", "Margin execution matters."],
            "watch": "Watch {{net_debt_ebitda}} and {{margin}}."
        }"#;
        let (n, rejects) = assemble(raw, &facts());
        let n = n.expect("some slots should validate");
        // Unknown placeholder kills only the thesis slot.
        assert!(n.thesis.contains("Bank Central Asia"));
        assert!(n.valuation.contains("IDR 11,200"));
        assert_eq!(n.bull.len(), 3);
        assert_eq!(n.catalysts, vec!["Recent quarterly results."]);
        assert!(n.is_ai());
        assert!(rejects.iter().any(|r| r.starts_with("thesis")));
    }

    #[test]
    fn digit_output_falls_back_per_slot() {
        let raw = r#"{
            "thesis": "Price is 9500 today.",
            "valuation": "Base value is {{base}}.",
            "bull": ["Growth is 9.1%.", "ROE is strong.", "Valuation is reasonable."],
            "bear": ["Leverage is elevated.", "Margins can compress."],
            "peers": "Trades in line with peers.",
            "catalysts": [],
            "risks": ["Leverage is elevated.", "Margins can compress."],
            "watch": "Watch the next filing."
        }"#;
        let (n, rejects) = assemble(raw, &facts());
        let n = n.expect("valid slots remain");
        assert!(!n.thesis.contains("9500"));
        assert!(n.valuation.contains("IDR 11,200"));
        // The whole bull list is rejected because only one item survives.
        assert_eq!(n.bull.len(), 3);
        assert!(n.bull[0].contains("Revenue growth"));
        assert!(rejects.iter().any(|r| r.contains("digit")));
    }

    #[test]
    fn slot_reasons_name_the_specific_failure() {
        let v = values();
        let digit = slot_reason("P/E of 12 looks cheap.", 200, &v).unwrap();
        assert!(digit.contains("digit '1'"), "{digit}");
        let unknown = slot_reason("Base is {{nope}}.", 200, &v).unwrap();
        assert!(
            unknown.contains("{{nope}}") || unknown.contains("nope"),
            "{unknown}"
        );
        let brace = slot_reason("Unclosed {{base", 200, &v).unwrap();
        assert!(brace.contains("brace"), "{brace}");
        assert!(slot_reason("Base is {{base}}.", 200, &v).is_none());
    }

    fn reply(json: &str) -> std::result::Result<String, anyhow::Error> {
        Ok(json.to_string())
    }

    fn good_reply() -> &'static str {
        r#"{"thesis":"The market may underprice resilience at {{pe}} against {{base}}.","valuation":"Base {{base}} against {{price}}.","bull":["Growth {{growth}}.","ROE {{roe}}."],"bear":["Leverage {{ev_ebitda}}.","Margin {{margin}}."],"peers":"P/E {{pe}} versus {{peer_pe}}.","catalysts":[],"risks":["Leverage is elevated.","Margin execution matters."],"watch":"Watch {{ev_ebitda}} and {{margin}}."}"#
    }

    #[tokio::test]
    async fn resolve_retries_once_and_accepts_the_fixed_reply() {
        let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let c = calls.clone();
        let n = resolve_model(&Settings::default(), &facts(), move |_s, user, _tokens| {
            let c = c.clone();
            async move {
                c.lock().unwrap().push(user);
                std::result::Result::<
                    std::result::Result<String, anyhow::Error>,
                    tokio::time::error::Elapsed,
                >::Ok(if c.lock().unwrap().len() == 1 {
                    reply("{\"thesis\":\"Price of 9500 is cheap.\"}")
                } else {
                    reply(good_reply())
                })
            }
        })
        .await;
        assert_eq!(calls.lock().unwrap().len(), 2, "exactly one retry");
        let retry = &calls.lock().unwrap()[1];
        assert!(retry.contains("CORRECTION"), "reasons are fed back");
        assert!(retry.contains("digit"), "the digit rejection is quoted");
        assert_eq!(n.source, "ai");
        assert!(n.thesis.contains("18.2x") && n.thesis.contains("IDR 11,200"));
    }

    #[tokio::test]
    async fn resolve_caps_at_one_retry_then_falls_back() {
        let count = std::sync::Arc::new(std::sync::Mutex::new(0u32));
        let c = count.clone();
        let n = resolve_model(&Settings::default(), &facts(), move |_s, _user, _tokens| {
            let c = c.clone();
            async move {
                *c.lock().unwrap() += 1;
                std::result::Result::<
                    std::result::Result<String, anyhow::Error>,
                    tokio::time::error::Elapsed,
                >::Ok(reply("{\"thesis\":\"Price of 9500 is cheap.\"}"))
            }
        })
        .await;
        assert_eq!(
            *count.lock().unwrap(),
            2,
            "first call plus one retry, no loop"
        );
        assert_eq!(n.source, "deterministic");
    }

    #[tokio::test]
    async fn resolve_skips_the_retry_when_the_first_reply_is_valid() {
        let count = std::sync::Arc::new(std::sync::Mutex::new(0u32));
        let c = count.clone();
        let n = resolve_model(&Settings::default(), &facts(), move |_s, _user, _tokens| {
            let c = c.clone();
            async move {
                *c.lock().unwrap() += 1;
                std::result::Result::<
                    std::result::Result<String, anyhow::Error>,
                    tokio::time::error::Elapsed,
                >::Ok(reply(good_reply()))
            }
        })
        .await;
        assert_eq!(*count.lock().unwrap(), 1);
        assert!(n.is_ai());
    }

    #[tokio::test]
    async fn deterministic_fallback_is_cached_for_the_ttl() {
        let dir = std::env::temp_dir().join(format!("idx-narrative-cache-{}", std::process::id()));
        let path = dir.join("fallback.json");
        let mut n = deterministic(&facts());
        n.cache_key = "k".into();
        write_cache(&path, &n).await;
        let cached = read_cache(&path).await.expect("fresh fallback is cached");
        assert_eq!(cached.source, "deterministic");
        // Backdate the file past the TTL: a stale fallback must not be reused.
        let old = std::time::SystemTime::now() - FALLBACK_TTL - Duration::from_secs(60);
        let f = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        f.set_modified(old).unwrap();
        assert!(
            read_cache(&path).await.is_none(),
            "expired fallback is retried"
        );
        // An AI narrative is kept regardless of age.
        n.source = "ai".into();
        write_cache(&path, &n).await;
        assert!(read_cache(&path).await.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn deterministic_narrative_is_complete() {
        let n = deterministic(&facts());
        assert_eq!(n.source, "deterministic");
        assert!(n.thesis.contains("IDR 9,500"));
        assert!(n.thesis.contains("IDR 11,200"));
        assert!(n
            .thesis
            .contains("The valuation uses the Excess Return method"));
        assert!(!n.thesis.contains(". at"));
        assert!(n.valuation.contains("Excess Return"));
        assert!(n.bull.len() >= 3);
        assert!(n.bear.len() >= 2);
        assert!(n.peers.contains("peer medians"));
        assert!(!n.catalysts.is_empty());
        assert!(n.risks.len() >= 2);
        assert!(n.watch.contains("confirm"));
        let md = render_markdown(&n, "Research synthesis");
        assert!(md.contains("Investment drivers"));
        assert!(md.contains("What would change the view"));
    }

    #[test]
    fn deterministic_cases_follow_peer_medians() {
        let mut f = facts();
        f.revenue_growth = Some(0.02);
        f.peer_growth = Some(0.08);
        f.net_margin = Some(0.20);
        f.peer_margin = Some(0.28);
        f.roe = Some(0.12);
        f.peer_roe = Some(0.17);
        let n = deterministic(&f);
        assert!(n.bull.iter().all(|b| !b.contains("Revenue growth")));
        assert!(n
            .bear
            .iter()
            .any(|b| b.contains("Revenue growth") && b.contains("trails")));
        assert!(n
            .bear
            .iter()
            .any(|b| b.contains("Net margin") && b.contains("trails")));
        assert!(n
            .bear
            .iter()
            .any(|b| b.contains("ROE") && b.contains("trails")));

        let mut bank = facts();
        bank.is_bank = true;
        bank.nim = Some(0.05);
        bank.npl = Some(0.02);
        bank.car = Some(0.18);
        let b = deterministic(&bank);
        assert!(b.watch.starts_with("A net interest margin below 5.0%"));
    }

    #[test]
    fn cache_key_tracks_inputs_and_model() {
        let f = facts();
        let s = Settings::default();
        let k1 = cache_key(&f, &s);
        let mut f2 = f.clone();
        f2.base = Some(11300.0);
        assert_ne!(k1, cache_key(&f2, &s));
        let mut s2 = s.clone();
        s2.model = "another-model".into();
        assert_ne!(k1, cache_key(&f, &s2));
        assert_eq!(k1.len(), 64);
    }

    #[test]
    fn prompt_has_no_digits_from_free_text() {
        let (system, user) = prompt(&facts());
        assert!(!system.is_empty());
        assert!(user.contains("{{base}}"));
        assert!(user.contains("Quality flags"));
        // Flag text is turned into a digit-free phrase.
        assert!(!user.contains("3.2x"));
    }
}
