use crate::config::sec_user_agent;
use crate::models::{FinancialStatement, Market};
use anyhow::{Context, Result};
use serde_json::Value;
use std::collections::HashMap;

pub fn client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .user_agent(sec_user_agent())
        .timeout(std::time::Duration::from_secs(60))
        .build()?)
}

async fn get_json(url: &str) -> Result<Value> {
    let c = client()?;
    let resp = c
        .get(url)
        .header("Accept", "application/json")
        .send()
        .await
        .with_context(|| format!("GET {url}"))?;
    if !resp.status().is_success() {
        anyhow::bail!("SEC GET {url} -> HTTP {}", resp.status());
    }
    Ok(resp.json().await?)
}

/// ticker -> (cik10, name) from SEC's public ticker map (no key required).
pub async fn ticker_map() -> Result<HashMap<String, (String, String)>> {
    let cache = std::path::PathBuf::from("data/cache/sec_tickers.json");
    if let Ok(txt) = tokio::fs::read_to_string(&cache).await {
        if let Ok(v) = serde_json::from_str::<Value>(&txt) {
            return parse_ticker_map(&v);
        }
    }
    let v = get_json("https://www.sec.gov/files/company_tickers.json").await?;
    let _ = tokio::fs::create_dir_all("data/cache").await;
    let _ = tokio::fs::write(&cache, serde_json::to_string(&v).unwrap_or_default()).await;
    parse_ticker_map(&v)
}

fn parse_ticker_map(v: &Value) -> Result<HashMap<String, (String, String)>> {
    let mut out = HashMap::new();
    if let Some(obj) = v.as_object() {
        for (_, entry) in obj {
            if let (Some(t), Some(cik), Some(name)) = (
                entry.get("ticker").and_then(|x| x.as_str()),
                entry.get("cik_str").and_then(|x| x.as_u64()),
                entry.get("title").and_then(|x| x.as_str()),
            ) {
                out.insert(t.to_uppercase(), (format!("{:010}", cik), name.to_string()));
            }
        }
    }
    Ok(out)
}

#[derive(Debug, Clone, Default)]
struct Fact {
    end: String,
    val: f64,
    form: String,
    filed: String,
    fp: String,
    days: f64, // duration length (0 for instant)
}

fn facts_for(facts: &Value, tags: &[&str]) -> Vec<Fact> {
    let mut all = Vec::new();
    for tag in tags {
        if let Some(units) = facts
            .get("facts")
            .and_then(|f| f.get("us-gaap"))
            .and_then(|g| g.get(*tag))
            .and_then(|t| t.get("units"))
        {
            if let Some(obj) = units.as_object() {
                // Prefer USD unit when present (avoid mixing currencies); merge
                // across candidate tags because filers switch tags over time
                // (e.g. Apple: Revenues -> RevenueFromContract... in 2019).
                let entries: Vec<(&String, &Value)> = if obj.contains_key("USD") {
                    obj.iter().filter(|(k, _)| k.as_str() == "USD").collect()
                } else {
                    obj.iter().collect()
                };
                for (_, arr) in entries {
                    if let Some(items) = arr.as_array() {
                        for it in items {
                            let end = it
                                .get("end")
                                .and_then(|x| x.as_str())
                                .unwrap_or("")
                                .to_string();
                            let val = it.get("val").and_then(|x| x.as_f64()).unwrap_or(0.0);
                            let form = it
                                .get("form")
                                .and_then(|x| x.as_str())
                                .unwrap_or("")
                                .to_string();
                            let filed = it
                                .get("filed")
                                .and_then(|x| x.as_str())
                                .unwrap_or("")
                                .to_string();
                            let fp = it
                                .get("fp")
                                .and_then(|x| x.as_str())
                                .unwrap_or("")
                                .to_string();
                            let start = it.get("start").and_then(|x| x.as_str());
                            let days = match (start, it.get("end")) {
                                (Some(s), Some(e)) => {
                                    let sd = chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").ok();
                                    let ed = chrono::NaiveDate::parse_from_str(
                                        e.as_str().unwrap_or(""),
                                        "%Y-%m-%d",
                                    )
                                    .ok();
                                    match (sd, ed) {
                                        (Some(a), Some(b)) => (b - a).num_days() as f64 + 1.0,
                                        _ => 0.0,
                                    }
                                }
                                _ => 0.0,
                            };
                            all.push(Fact {
                                end,
                                val,
                                form,
                                filed,
                                fp,
                                days,
                            });
                        }
                    }
                }
            }
        }
    }
    all
}

fn pick_duration(facts: &[Fact], end: &str) -> Option<f64> {
    // Prefer full-year 10-K/20-F facts ending at `end`, latest filed.
    let mut best: Option<&Fact> = None;
    for f in facts {
        if f.end != end {
            continue;
        }
        let fy = (f.form == "10-K" || f.form == "20-F") && f.days >= 300.0 && f.days <= 400.0;
        if !fy {
            continue;
        }
        match best {
            None => best = Some(f),
            Some(b) if f.filed >= b.filed => best = Some(f),
            _ => {}
        }
    }
    best.map(|f| f.val)
}

fn pick_duration_any(facts: &[Fact], end: &str) -> Option<f64> {
    pick_duration(facts, end).or_else(|| {
        let mut best: Option<&Fact> = None;
        for f in facts {
            if f.end != end {
                continue;
            }
            match best {
                None => best = Some(f),
                Some(b) if f.filed >= b.filed => best = Some(f),
                _ => {}
            }
        }
        best.map(|f| f.val)
    })
}

fn pick_instant(facts: &[Fact], end: &str) -> Option<f64> {
    let mut best: Option<&Fact> = None;
    for f in facts {
        if f.end != end {
            continue;
        }
        match best {
            None => best = Some(f),
            Some(b) if f.filed >= b.filed => best = Some(f),
            _ => {}
        }
    }
    best.map(|f| f.val)
}

const REV: &[&str] = &[
    "Revenues",
    "RevenueFromContractWithCustomerExcludingAssessedTax",
    "SalesRevenueNet",
    "RevenueFromContractWithCustomerIncludingAssessedTax",
];
const NETINC: &[&str] = &["NetIncomeLoss", "ProfitLoss"];
const GROSS: &[&str] = &["GrossProfit"];
const OPINC: &[&str] = &["OperatingIncomeLoss"];
const COGS: &[&str] = &[
    "CostOfRevenue",
    "CostOfGoodsAndServicesSold",
    "CostOfGoodsSold",
];
const INTEXP: &[&str] = &[
    "InterestExpense",
    "InterestExpenseDebt",
    "InterestAndDebtExpense",
];
const INTINC: &[&str] = &[
    "InterestIncome",
    "InterestIncomeOperating",
    "InvestmentIncomeInterest",
];
const TAX: &[&str] = &["IncomeTaxExpenseBenefit"];
const PRETAX: &[&str] = &["IncomeLossFromContinuingOperationsBeforeIncomeTaxesExtraordinaryNoncontrollingInterestAdjustment", "IncomeLossFromContinuingOperationsBeforeIncomeTaxes"];
const DA: &[&str] = &[
    "DepreciationDepletionAndAmortization",
    "DepreciationAmortizationAndAccretionNet",
    "Depreciation",
];
const CAPEX: &[&str] = &[
    "PaymentsToAcquirePropertyPlantAndEquipment",
    "PaymentsToAcquireProductiveAssets",
];
const CFO: &[&str] = &["NetCashProvidedByUsedInOperatingActivities"];
const DIVPAID: &[&str] = &[
    "PaymentsOfDividendsCommonStock",
    "DividendsCommonStockCashPaid",
    "PaymentsOfDividends",
];
const ASSETS: &[&str] = &["Assets"];
const LIAB: &[&str] = &["Liabilities"];
const EQUITY: &[&str] = &[
    "StockholdersEquity",
    "StockholdersEquityIncludingPortionAttributableToNoncontrollingInterest",
];
const CASH: &[&str] = &["CashAndCashEquivalentsAtCarryingValue", "Cash"];
const REC: &[&str] = &["AccountsReceivableNetCurrent", "ReceivablesNetCurrent"];
const INV: &[&str] = &["InventoryNet", "InventoryFinishedGoods"];
const PAY: &[&str] = &["AccountsPayableCurrent", "AccruedLiabilitiesCurrent"];
const CURA: &[&str] = &["AssetsCurrent"];
const CURL: &[&str] = &["LiabilitiesCurrent"];
const DEBTCUR: &[&str] = &["DebtCurrent", "ShortTermDebt", "LongTermDebtCurrent"];
const DEBTLT: &[&str] = &["LongTermDebtNoncurrent", "LongTermDebt"];
const LOANS: &[&str] = &[
    "LoansAndLeasesReceivableNetReportedAmount",
    "FinancingReceivableExcludingAccruedInterestIncomeCurrent",
    "LoansReceivableNet",
];
const DEPOSITS: &[&str] = &["Deposits", "DepositsFromCustomers"];
const PPE: &[&str] = &[
    "PropertyPlantAndEquipmentNet",
    "PropertyPlantAndEquipmentGross",
];

pub async fn fetch_statements(ticker: &str, cik10: &str) -> Result<Vec<FinancialStatement>> {
    let cache = std::path::PathBuf::from(format!("data/cache/sec_{}.json", cik10));
    let facts: Value = if let Ok(txt) = tokio::fs::read_to_string(&cache).await {
        match serde_json::from_str(&txt) {
            Ok(v) => v,
            Err(_) => {
                get_json(&format!(
                    "https://data.sec.gov/api/xbrl/companyfacts/CIK{}.json",
                    cik10
                ))
                .await?
            }
        }
    } else {
        let v = get_json(&format!(
            "https://data.sec.gov/api/xbrl/companyfacts/CIK{}.json",
            cik10
        ))
        .await?;
        let _ = tokio::fs::create_dir_all("data/cache").await;
        let _ = tokio::fs::write(&cache, serde_json::to_string(&v).unwrap_or_default()).await;
        v
    };

    let company_name = facts
        .get("entityName")
        .and_then(|x| x.as_str())
        .unwrap_or(ticker)
        .to_string();

    let rev_f = facts_for(&facts, REV);
    let mut ends: Vec<String> = rev_f
        .iter()
        .filter(|f| {
            f.days >= 300.0
                && f.days <= 400.0
                && (f.form == "10-K" || f.form == "20-F" || f.form == "40-F")
        })
        .map(|f| f.end.clone())
        .collect();
    ends.sort();
    ends.dedup();
    // keep latest 8 fiscal years
    if ends.len() > 8 {
        ends = ends[ends.len() - 8..].to_vec();
    }

    let f_net = facts_for(&facts, NETINC);
    let f_gross = facts_for(&facts, GROSS);
    let f_op = facts_for(&facts, OPINC);
    let f_cogs = facts_for(&facts, COGS);
    let f_intexp = facts_for(&facts, INTEXP);
    let f_intinc = facts_for(&facts, INTINC);
    let f_tax = facts_for(&facts, TAX);
    let f_pretax = facts_for(&facts, PRETAX);
    let f_da = facts_for(&facts, DA);
    let f_capex = facts_for(&facts, CAPEX);
    let f_cfo = facts_for(&facts, CFO);
    let f_div = facts_for(&facts, DIVPAID);
    let f_assets = facts_for(&facts, ASSETS);
    let f_liab = facts_for(&facts, LIAB);
    let f_eq = facts_for(&facts, EQUITY);
    let f_cash = facts_for(&facts, CASH);
    let f_rec = facts_for(&facts, REC);
    let f_inv = facts_for(&facts, INV);
    let f_pay = facts_for(&facts, PAY);
    let f_cura = facts_for(&facts, CURA);
    let f_curl = facts_for(&facts, CURL);
    let f_dc = facts_for(&facts, DEBTCUR);
    let f_dlt = facts_for(&facts, DEBTLT);
    let f_loans = facts_for(&facts, LOANS);
    let f_deps = facts_for(&facts, DEPOSITS);
    let f_ppe = facts_for(&facts, PPE);
    let shares_facts: Vec<Fact> = {
        // dei namespace
        let mut v = Vec::new();
        if let Some(units) = facts
            .get("facts")
            .and_then(|f| f.get("dei"))
            .and_then(|g| g.get("EntityCommonStockSharesOutstanding"))
            .and_then(|t| t.get("units"))
        {
            if let Some(obj) = units.as_object() {
                for (_, arr) in obj {
                    if let Some(items) = arr.as_array() {
                        for it in items {
                            v.push(Fact {
                                end: it
                                    .get("end")
                                    .and_then(|x| x.as_str())
                                    .unwrap_or("")
                                    .to_string(),
                                val: it.get("val").and_then(|x| x.as_f64()).unwrap_or(0.0),
                                form: it
                                    .get("form")
                                    .and_then(|x| x.as_str())
                                    .unwrap_or("")
                                    .to_string(),
                                filed: it
                                    .get("filed")
                                    .and_then(|x| x.as_str())
                                    .unwrap_or("")
                                    .to_string(),
                                fp: String::new(),
                                days: 0.0,
                            });
                        }
                    }
                }
            }
        }
        v
    };

    let is_bank = !f_deps.is_empty() || !f_loans.is_empty();

    let mut out: Vec<FinancialStatement> = Vec::new();
    for end in &ends {
        let fy: i64 = end.get(0..4).and_then(|s| s.parse().ok()).unwrap_or(0);
        let revenue = pick_duration(&rev_f, end);
        let operating_income = pick_duration(&f_op, end);
        let depreciation = pick_duration(&f_da, end);
        let ebitda = match (operating_income, depreciation) {
            (Some(o), Some(d)) => Some(o + d.abs()),
            (Some(o), None) => Some(o),
            _ => None,
        };
        let debt = match (pick_instant(&f_dc, end), pick_instant(&f_dlt, end)) {
            (Some(a), Some(b)) => Some(a + b),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            _ => None,
        };
        let shares = {
            // latest dei shares filed at or before this period end (approx: latest with end<=end)
            let mut best: Option<&Fact> = None;
            for f in &shares_facts {
                if f.end.as_str() <= end.as_str() {
                    match best {
                        None => best = Some(f),
                        Some(b) if f.end >= b.end => best = Some(f),
                        _ => {}
                    }
                }
            }
            best.map(|f| f.val)
        };
        out.push(FinancialStatement {
            ticker: ticker.to_uppercase(),
            company_name: company_name.clone(),
            market: Market::Us,
            period_end: end.clone(),
            fiscal_year: fy,
            currency: "USD".to_string(),
            is_bank,
            source: format!("SEC EDGAR XBRL companyfacts CIK{}", cik10),
            revenue,
            cogs: pick_duration(&f_cogs, end),
            gross_profit: pick_duration(&f_gross, end),
            operating_income,
            ebitda,
            depreciation,
            interest_expense: pick_duration_any(&f_intexp, end),
            interest_income: pick_duration_any(&f_intinc, end),
            tax_expense: pick_duration(&f_tax, end),
            pretax_income: pick_duration(&f_pretax, end),
            net_income: pick_duration(&f_net, end),
            other_income: None,
            total_assets: pick_instant(&f_assets, end),
            total_liabilities: pick_instant(&f_liab, end),
            total_equity: pick_instant(&f_eq, end),
            cash: pick_instant(&f_cash, end),
            receivables: pick_instant(&f_rec, end),
            inventory: pick_instant(&f_inv, end),
            payables: pick_instant(&f_pay, end),
            total_debt: debt,
            current_assets: pick_instant(&f_cura, end),
            current_liabilities: pick_instant(&f_curl, end),
            capex: pick_duration(&f_capex, end),
            cfo: pick_duration(&f_cfo, end),
            dividends_paid: pick_duration_any(&f_div, end),
            shares_outstanding: shares,
            net_ppe: pick_instant(&f_ppe, end),
            loans: pick_instant(&f_loans, end),
            deposits: pick_instant(&f_deps, end),
            operating_expense: None,
            car: None,
            npl_gross: None,
        });
    }
    out.sort_by(|a, b| a.period_end.cmp(&b.period_end));
    Ok(out)
}

/// Download latest 10-K (or 20-F) primary document, strip HTML to text,
/// return (mda_snippet, risk_snippet) capped in size.
pub async fn fetch_filing_sections(cik10: &str) -> Result<(String, String)> {
    let cache_mda = std::path::PathBuf::from(format!("data/cache/sec_sections_{}_mda.txt", cik10));
    let cache_risk =
        std::path::PathBuf::from(format!("data/cache/sec_sections_{}_risk.txt", cik10));
    if let (Ok(m), Ok(r)) = (
        tokio::fs::read_to_string(&cache_mda).await,
        tokio::fs::read_to_string(&cache_risk).await,
    ) {
        if !m.is_empty() && !r.is_empty() {
            return Ok((m, r));
        }
    }
    let sub = get_json(&format!(
        "https://data.sec.gov/submissions/CIK{}.json",
        cik10
    ))
    .await?;
    let recent = sub
        .get("filings")
        .and_then(|f| f.get("recent"))
        .cloned()
        .unwrap_or(Value::Null);
    let get_col = |name: &str, i: usize, fallback: &str| -> String {
        recent
            .get(name)
            .and_then(|a| a.as_array())
            .and_then(|a| a.get(i))
            .and_then(|x| x.as_str())
            .unwrap_or(fallback)
            .to_string()
    };
    let forms: Vec<String> = recent
        .get("form")
        .and_then(|a| a.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    let mut idx_found: Option<usize> = None;
    for (i, f) in forms.iter().enumerate() {
        if f == "10-K" || f == "20-F" || f == "40-F" {
            idx_found = Some(i);
            break;
        }
    }
    let i = idx_found.context("No 10-K/20-F filing found in SEC submissions")?;
    let accession = get_col("accessionNumber", i, "");
    let primary = get_col("primaryDocument", i, "");
    let accession_nodash = accession.replace('-', "");
    let cik_int: u64 = cik10.trim_start_matches('0').parse().unwrap_or(0);
    let url = format!(
        "https://www.sec.gov/Archives/edgar/data/{}/{}/{}",
        cik_int, accession_nodash, primary
    );
    let c = client()?;
    let html = c
        .get(&url)
        .send()
        .await
        .with_context(|| format!("GET filing {url}"))?
        .text()
        .await?;
    let text = html_to_text(&html);
    let mda = snippet_around(&text, &["management's discussion", "item 7"], 9000);
    let risk = snippet_around(&text, &["item 1a", "risk factors"], 9000);
    let _ = tokio::fs::create_dir_all("data/cache").await;
    let _ = tokio::fs::write(&cache_mda, &mda).await;
    let _ = tokio::fs::write(&cache_risk, &risk).await;
    Ok((mda, risk))
}

pub fn html_to_text(html: &str) -> String {
    use scraper::{Html, Selector};
    let doc = Html::parse_document(html);
    let sel = Selector::parse("body").unwrap();
    let body = doc.select(&sel).next();
    let raw = match body {
        Some(b) => b.text().collect::<Vec<_>>().join(" "),
        None => doc.root_element().text().collect::<Vec<_>>().join(" "),
    };
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn snippet_around(text: &str, needles: &[&str], max_chars: usize) -> String {
    let lower = text.to_lowercase();
    // The first occurrence is usually the table of contents. Score every
    // later occurrence by finance-keyword density in the following window
    // and pick the best (the real section), not the first.
    let scoring = [
        "results of operations",
        "liquidity",
        "net sales",
        "revenue",
        "operating income",
        "cash flows",
        "critical accounting",
        "risk factors",
    ];
    for n in needles {
        let positions: Vec<usize> = lower.match_indices(n).map(|(p, _)| p).collect();
        if positions.is_empty() {
            continue;
        }
        let threshold = text.len() / 20; // skip TOC (first ~5%)
        let mut best_pos = positions[0];
        let mut best_score: i64 = -1;
        for &pos in &positions {
            if pos < threshold {
                continue;
            }
            let window_end = (pos + 6000).min(lower.len());
            let window = &lower[pos..window_end];
            let score: i64 = scoring
                .iter()
                .map(|w| window.matches(w).count() as i64)
                .sum();
            if score > best_score {
                best_score = score;
                best_pos = pos;
            }
        }
        let start = best_pos.saturating_sub(200);
        return text.chars().skip(start).take(max_chars).collect();
    }
    text.chars().take(max_chars).collect()
}
