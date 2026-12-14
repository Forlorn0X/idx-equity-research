use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
#[derive(Default)]
pub enum Market {
    #[default]
    Idx,
    Us,
}

impl Market {
    pub fn as_str(&self) -> &'static str {
        match self {
            Market::Idx => "IDX",
            Market::Us => "US",
        }
    }
    pub fn currency(&self) -> &'static str {
        match self {
            Market::Idx => "IDR",
            Market::Us => "USD",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[derive(Default)]
pub enum Lang {
    #[default]
    En,
    Id,
    Bilingual,
}

impl Lang {
    pub fn parse(s: &str) -> Self {
        match s.trim().to_lowercase().as_str() {
            "id" | "indonesian" | "bahasa" => Lang::Id,
            "bilingual" | "both" | "bi" => Lang::Bilingual,
            _ => Lang::En,
        }
    }
    pub fn as_str(&self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Id => "id",
            Lang::Bilingual => "bilingual",
        }
    }
}

/// One normalized fiscal-year statement. All money values are in *actual*
/// currency units (scale already applied) unless noted.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FinancialStatement {
    pub ticker: String,
    pub company_name: String,
    pub market: Market,
    pub period_end: String, // YYYY-MM-DD
    pub fiscal_year: i64,
    pub currency: String,
    pub is_bank: bool,
    pub source: String,
    #[serde(default)]
    pub revenue: Option<f64>,
    #[serde(default)]
    pub cogs: Option<f64>,
    #[serde(default)]
    pub gross_profit: Option<f64>,
    #[serde(default)]
    pub operating_income: Option<f64>,
    #[serde(default)]
    pub ebitda: Option<f64>,
    #[serde(default)]
    pub depreciation: Option<f64>,
    #[serde(default)]
    pub interest_expense: Option<f64>,
    #[serde(default)]
    pub interest_income: Option<f64>,
    #[serde(default)]
    pub tax_expense: Option<f64>,
    #[serde(default)]
    pub pretax_income: Option<f64>,
    #[serde(default)]
    pub net_income: Option<f64>,
    #[serde(default)]
    pub other_income: Option<f64>,
    #[serde(default)]
    pub total_assets: Option<f64>,
    #[serde(default)]
    pub total_liabilities: Option<f64>,
    #[serde(default)]
    pub total_equity: Option<f64>,
    #[serde(default)]
    pub cash: Option<f64>,
    #[serde(default)]
    pub receivables: Option<f64>,
    #[serde(default)]
    pub inventory: Option<f64>,
    #[serde(default)]
    pub payables: Option<f64>,
    #[serde(default)]
    pub total_debt: Option<f64>,
    #[serde(default)]
    pub current_assets: Option<f64>,
    #[serde(default)]
    pub current_liabilities: Option<f64>,
    #[serde(default)]
    pub capex: Option<f64>,
    #[serde(default)]
    pub cfo: Option<f64>,
    #[serde(default)]
    pub dividends_paid: Option<f64>,
    #[serde(default)]
    pub shares_outstanding: Option<f64>,
    // Bank-specific
    #[serde(default)]
    pub net_ppe: Option<f64>,
    #[serde(default)]
    pub loans: Option<f64>,
    #[serde(default)]
    pub deposits: Option<f64>,
    #[serde(default)]
    pub operating_expense: Option<f64>,
    #[serde(default)]
    pub car: Option<f64>,
    #[serde(default)]
    pub npl_gross: Option<f64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Ratios {
    pub revenue_growth: Option<f64>,
    pub gross_margin: Option<f64>,
    pub operating_margin: Option<f64>,
    pub net_margin: Option<f64>,
    pub roe: Option<f64>,
    pub roa: Option<f64>,
    pub roic: Option<f64>,
    pub current_ratio: Option<f64>,
    pub quick_ratio: Option<f64>,
    pub debt_to_equity: Option<f64>,
    pub debt_to_assets: Option<f64>,
    pub net_debt_ebitda: Option<f64>,
    pub interest_coverage: Option<f64>,
    pub asset_turnover: Option<f64>,
    pub receivable_days: Option<f64>,
    pub inventory_days: Option<f64>,
    pub fcf: Option<f64>,
    pub fcf_conversion: Option<f64>,
    pub cash_conversion: Option<f64>,
    pub nim_proxy: Option<f64>,
    pub ldr: Option<f64>,
    pub bopo: Option<f64>,
    pub car: Option<f64>,
    pub npl_gross: Option<f64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PriceQuote {
    pub symbol: String,
    pub name: String,
    pub price: Option<f64>,
    pub change_pct: Option<f64>,
    pub previous_close: Option<f64>,
    pub market_cap: Option<f64>,
    #[serde(default)]
    pub volume: Option<f64>,
    pub currency: String,
    pub fetched_at: String,
    pub closes: Vec<f64>, // daily closes, oldest first (for sparklines/technicals)
    #[serde(default)]
    pub ohlc: Vec<[f64; 4]>, // [open, high, low, close] aligned with closes
    #[serde(default)]
    pub volumes: Vec<f64>,
    #[serde(default)]
    pub dates: Vec<String>, // YYYY-MM-DD aligned with closes
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Consensus {
    pub eps_est_next_quarter: Option<f64>,
    pub eps_est_next_year: Option<f64>,
    pub revenue_est_next_year: Option<f64>,
    pub target_mean: Option<f64>,
    pub target_median: Option<f64>,
    pub num_analysts: Option<f64>,
    pub beta: Option<f64>,
    pub shares_outstanding: Option<f64>,
    pub trailing_pe: Option<f64>,
    pub forward_pe: Option<f64>,
    pub pbv: Option<f64>,
    pub dividend_yield: Option<f64>,
    pub ev_ebitda: Option<f64>,
    #[serde(default)]
    pub roe: Option<f64>,
    #[serde(default)]
    pub profit_margin: Option<f64>,
    #[serde(default)]
    pub revenue_growth: Option<f64>,
    pub source: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NewsItem {
    pub title: String,
    pub link: String,
    pub source: String,
    pub published: String,
    pub summary: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub official: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Flag {
    pub severity: String, // red | amber | green
    pub code: String,
    pub message_en: String,
    pub message_id: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PeerRow {
    pub ticker: String,
    pub name: String,
    pub price: Option<f64>,
    pub market_cap: Option<f64>,
    pub pe: Option<f64>,
    pub pbv: Option<f64>,
    pub ev_ebitda: Option<f64>,
    pub dividend_yield: Option<f64>,
    pub roe: Option<f64>,
    pub net_margin: Option<f64>,
    pub revenue_growth: Option<f64>,
    #[serde(default)]
    pub change_pct: Option<f64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ClaimCheck {
    pub claim: String,
    pub source_ref: String,
    pub status: String, // verified | contradicted | unverified
    pub note: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EsgIssue {
    pub dimension: String, // E | S | G
    pub issue: String,
    pub evidence: String,
    pub traffic: String, // red | amber | green | grey (little disclosure)
    pub horizon: String,
    pub transmission: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Technicals {
    pub rsi14: Option<f64>,
    pub sma20: Option<f64>,
    pub sma50: Option<f64>,
    pub sma200: Option<f64>,
    pub signal: String,
}

pub fn fmt_num(v: Option<f64>, digits: usize) -> String {
    match v {
        Some(x) if x.is_finite() => format!("{:.*}", digits, x),
        _ => "n/a".to_string(),
    }
}

pub fn fmt_pct(v: Option<f64>) -> String {
    match v {
        Some(x) if x.is_finite() => format!("{:.1}%", x * 100.0),
        _ => "n/a".to_string(),
    }
}

pub fn fmt_money(v: Option<f64>, currency: &str) -> String {
    match v {
        Some(x) if x.is_finite() => {
            let a = x.abs();
            let (val, suf) = if a >= 1e12 {
                (x / 1e12, "T")
            } else if a >= 1e9 {
                (x / 1e9, "B")
            } else if a >= 1e6 {
                (x / 1e6, "M")
            } else if a >= 1e3 {
                (x / 1e3, "K")
            } else {
                (x, "")
            };
            format!("{} {:.2}{} {}", currency, val, suf, "")
                .trim()
                .to_string()
        }
        _ => "n/a".to_string(),
    }
}

pub fn div(a: Option<f64>, b: Option<f64>) -> Option<f64> {
    match (a, b) {
        (Some(x), Some(y)) if y != 0.0 && x.is_finite() && y.is_finite() => Some(x / y),
        _ => None,
    }
}

pub fn avg2(a: Option<f64>, b: Option<f64>) -> Option<f64> {
    match (a, b) {
        (Some(x), Some(y)) => Some((x + y) / 2.0),
        (Some(x), None) => Some(x),
        (None, Some(y)) => Some(y),
        _ => None,
    }
}
