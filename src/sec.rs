use crate::config::sec_user_agent;
use crate::models::{FinancialStatement, Market};
use anyhow::{Context, Result};
use serde_json::Value;
use std::collections::HashMap;

pub fn client() -> Result<reqwest::Client> {
    use std::sync::OnceLock;
    static CL: OnceLock<reqwest::Client> = OnceLock::new();
    Ok(CL
        .get_or_init(|| {
            reqwest::Client::builder()
                .user_agent(sec_user_agent())
                .pool_max_idle_per_host(12)
                .connect_timeout(std::time::Duration::from_secs(5))
                .timeout(std::time::Duration::from_secs(20))
                .build()
                .expect("sec client")
        })
        .clone())
}

async fn get_json(url: &str) -> Result<Value> {
    let c = client()?;
    let resp = crate::http_retry::send(c.get(url).header("Accept", "application/json"))
        .await
        .with_context(|| format!("GET {url}"))?;
    if !resp.status().is_success() {
        anyhow::bail!("SEC GET {url} -> HTTP {}", resp.status());
    }
    Ok(resp.json().await?)
}

/// ticker -> (cik10, name) from SEC's public ticker map (cached in memory + disk).
pub async fn ticker_map() -> Result<HashMap<String, (String, String)>> {
    use std::sync::OnceLock;
    static MEM: OnceLock<tokio::sync::RwLock<Option<HashMap<String, (String, String)>>>> =
        OnceLock::new();
    let lock = MEM.get_or_init(|| tokio::sync::RwLock::new(None));
    {
        let rd = lock.read().await;
        if let Some(ref m) = *rd {
            return Ok(m.clone());
        }
    }
    let cache = crate::paths::data_root()
        .join("cache")
        .join("sec_tickers.json");
    let parsed = if let Ok(txt) = tokio::fs::read_to_string(&cache).await {
        if let Ok(v) = serde_json::from_str::<Value>(&txt) {
            parse_ticker_map(&v)?
        } else {
            let v = get_json("https://www.sec.gov/files/company_tickers.json").await?;
            let _ = tokio::fs::create_dir_all(crate::paths::data_root().join("cache")).await;
            let _ = tokio::fs::write(&cache, serde_json::to_string(&v).unwrap_or_default()).await;
            parse_ticker_map(&v)?
        }
    } else {
        let v = get_json("https://www.sec.gov/files/company_tickers.json").await?;
        let _ = tokio::fs::create_dir_all(crate::paths::data_root().join("cache")).await;
        let _ = tokio::fs::write(&cache, serde_json::to_string(&v).unwrap_or_default()).await;
        parse_ticker_map(&v)?
    };
    let mut wr = lock.write().await;
    *wr = Some(parsed.clone());
    Ok(parsed)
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
    #[allow(dead_code)]
    fp: String,
    days: f64, // duration length (0 for instant)
}

fn collect_facts_from_ns(
    facts: &Value,
    ns: &str,
    tags: &[&str],
    preferred_ccy: Option<&str>,
) -> Vec<(String, Fact)> {
    let mut all = Vec::new();
    let Some(ns_obj) = facts.get("facts").and_then(|f| f.get(ns)) else {
        return all;
    };
    for tag in tags {
        if let Some(units) = ns_obj.get(*tag).and_then(|t| t.get("units")) {
            if let Some(obj) = units.as_object() {
                for (unit_key, arr) in obj {
                    if let Some(want) = preferred_ccy {
                        if unit_key != want {
                            continue;
                        }
                    } else if unit_key == "shares" || unit_key == "pure" || unit_key.contains('/') {
                        continue;
                    }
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
                            all.push((
                                unit_key.clone(),
                                Fact {
                                    end,
                                    val,
                                    form,
                                    filed,
                                    fp,
                                    days,
                                },
                            ));
                        }
                    }
                }
            }
        }
    }
    all
}

fn choose_reporting_currency(facts: &Value) -> String {
    use std::collections::{HashMap, HashSet};
    let mut by_ccy: HashMap<String, HashSet<String>> = HashMap::new();
    for ns in ["us-gaap", "ifrs-full"] {
        for (ccy, f) in collect_facts_from_ns(facts, ns, REV, None) {
            let is_fy = (f.form == "10-K" || f.form == "20-F" || f.form == "40-F")
                && f.days >= 300.0
                && f.days <= 400.0;
            if is_fy && !f.end.is_empty() {
                by_ccy.entry(ccy).or_default().insert(f.end);
            }
        }
    }
    // Prefer USD whenever USD has at least 3 distinct full-year filings (e.g. all US domestic
    // 10-K filers plus ADRs like TSM that publish annual USD convenience translations).
    if by_ccy.get("USD").map(|s| s.len()).unwrap_or(0) >= 3 {
        return "USD".to_string();
    }
    by_ccy
        .into_iter()
        .max_by_key(|(_, s)| s.len())
        .map(|(k, _)| k)
        .unwrap_or_else(|| "USD".to_string())
}

fn facts_for_ccy(facts: &Value, tags: &[&str], ccy: &str) -> Vec<Fact> {
    let mut out: Vec<Fact> = collect_facts_from_ns(facts, "us-gaap", tags, Some(ccy))
        .into_iter()
        .map(|(_, f)| f)
        .collect();
    let ifrs = collect_facts_from_ns(facts, "ifrs-full", tags, Some(ccy));
    out.extend(ifrs.into_iter().map(|(_, f)| f));
    out
}

fn pick_duration(facts: &[Fact], end: &str) -> Option<f64> {
    // Prefer full-year 10-K/20-F/40-F facts ending at `end`, latest filed.
    let mut best: Option<&Fact> = None;
    for f in facts {
        if f.end != end {
            continue;
        }
        let fy = (f.form == "10-K" || f.form == "20-F" || f.form == "40-F")
            && f.days >= 300.0
            && f.days <= 400.0;
        if !fy {
            continue;
        }
        match best {
            None => best = Some(f),
            Some(b) if f.filed > b.filed => best = Some(f),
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
                Some(b) if f.filed > b.filed => best = Some(f),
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
            Some(b) if f.filed > b.filed => best = Some(f),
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
    // IFRS-full tags (Form 20-F foreign private issuers e.g. TSM, ASML, NVO, SAP, SONY)
    "Revenue",
    "RevenueFromContractsWithCustomers",
    "RevenueFromSaleOfGoods",
];
const NETINC: &[&str] = &[
    "NetIncomeLoss",
    "ProfitLossAttributableToOwnersOfParent",
    "ProfitLoss",
];
const GROSS: &[&str] = &["GrossProfit"];
const OPINC: &[&str] = &["OperatingIncomeLoss", "ProfitLossFromOperatingActivities"];
const COGS: &[&str] = &[
    "CostOfRevenue",
    "CostOfGoodsAndServicesSold",
    "CostOfGoodsSold",
    "CostOfSales",
];
const INTEXP: &[&str] = &[
    "InterestExpense",
    "InterestExpenseDebt",
    "InterestAndDebtExpense",
    "FinanceCosts",
];
const INTINC: &[&str] = &[
    "InterestIncome",
    "InterestIncomeOperating",
    "InvestmentIncomeInterest",
    "FinanceIncome",
    "RevenueFromInterest",
];
const TAX: &[&str] = &[
    "IncomeTaxExpenseBenefit",
    "IncomeTaxExpenseContinuingOperations",
];
const PRETAX: &[&str] = &[
    "IncomeLossFromContinuingOperationsBeforeIncomeTaxesExtraordinaryNoncontrollingInterestAdjustment",
    "IncomeLossFromContinuingOperationsBeforeIncomeTaxes",
    "ProfitLossBeforeTax",
    "AccountingProfit",
];
const DA: &[&str] = &[
    "DepreciationDepletionAndAmortization",
    "DepreciationAmortizationAndAccretionNet",
    "Depreciation",
    "DepreciationAndAmortisationExpense",
    "DepreciationExpense",
];
const AMORT_IFRS: &[&str] = &["AmortisationExpense"];
const CAPEX: &[&str] = &[
    "PaymentsToAcquirePropertyPlantAndEquipment",
    "PaymentsToAcquireProductiveAssets",
    "PurchaseOfPropertyPlantAndEquipmentClassifiedAsInvestingActivities",
    "PurchaseOfPropertyPlantAndEquipment",
];
const CFO: &[&str] = &[
    "NetCashProvidedByUsedInOperatingActivities",
    "CashFlowsFromUsedInOperatingActivities",
];
const DIVPAID: &[&str] = &[
    "PaymentsOfDividendsCommonStock",
    "DividendsCommonStockCashPaid",
    "PaymentsOfDividends",
    "DividendsPaidClassifiedAsFinancingActivities",
    "DividendsPaid",
];
const ASSETS: &[&str] = &["Assets"];
const LIAB: &[&str] = &["Liabilities"];
const EQUITY: &[&str] = &[
    "StockholdersEquity",
    "StockholdersEquityIncludingPortionAttributableToNoncontrollingInterest",
    "EquityAttributableToOwnersOfParent",
    "Equity",
];
const CASH: &[&str] = &[
    "CashAndCashEquivalentsAtCarryingValue",
    "Cash",
    "CashAndCashEquivalents",
];
const REC: &[&str] = &[
    "AccountsReceivableNetCurrent",
    "ReceivablesNetCurrent",
    "CurrentTradeReceivables",
    "TradeAndOtherCurrentReceivables",
];
const INV: &[&str] = &["InventoryNet", "InventoryFinishedGoods", "Inventories"];
const PAY: &[&str] = &[
    "AccountsPayableCurrent",
    "AccruedLiabilitiesCurrent",
    "TradeAndOtherCurrentPayablesToTradeSuppliers",
    "TradeAndOtherCurrentPayables",
];
const CURA: &[&str] = &["AssetsCurrent", "CurrentAssets"];
const CURL: &[&str] = &["LiabilitiesCurrent", "CurrentLiabilities"];
const DEBTCUR: &[&str] = &[
    "DebtCurrent",
    "ShortTermDebt",
    "LongTermDebtCurrent",
    "CurrentPortionOfLongtermBorrowings",
    "ShorttermBorrowings",
    "CurrentBondsIssuedAndCurrentPortionOfNoncurrentBondsIssued",
];
const DEBTLT: &[&str] = &[
    "LongTermDebtNoncurrent",
    "LongTermDebt",
    "NoncurrentPortionOfNoncurrentBondsIssued",
    "LongtermBorrowings",
    "NoncurrentBorrowings",
];
const LOANS: &[&str] = &[
    "LoansAndLeasesReceivableNetReportedAmount",
    "FinancingReceivableExcludingAccruedInterestIncomeCurrent",
    "LoansReceivableNet",
];
const DEPOSITS: &[&str] = &["Deposits", "DepositsFromCustomers"];
const PPE: &[&str] = &[
    "PropertyPlantAndEquipmentNet",
    "PropertyPlantAndEquipmentGross",
    "PropertyPlantAndEquipment",
];

pub async fn fetch_statements(ticker: &str, cik10: &str) -> Result<Vec<FinancialStatement>> {
    let cache = crate::paths::data_root()
        .join("cache")
        .join(format!("sec_{}.json", cik10));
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
        let _ = tokio::fs::create_dir_all(crate::paths::data_root().join("cache")).await;
        let _ = tokio::fs::write(&cache, serde_json::to_string(&v).unwrap_or_default()).await;
        v
    };

    let company_name = facts
        .get("entityName")
        .and_then(|x| x.as_str())
        .unwrap_or(ticker)
        .to_string();

    let ccy = choose_reporting_currency(&facts);
    let rev_f = facts_for_ccy(&facts, REV, &ccy);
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

    let f_net = facts_for_ccy(&facts, NETINC, &ccy);
    let f_gross = facts_for_ccy(&facts, GROSS, &ccy);
    let f_op = facts_for_ccy(&facts, OPINC, &ccy);
    let f_cogs = facts_for_ccy(&facts, COGS, &ccy);
    let f_intexp = facts_for_ccy(&facts, INTEXP, &ccy);
    let f_intinc = facts_for_ccy(&facts, INTINC, &ccy);
    let f_tax = facts_for_ccy(&facts, TAX, &ccy);
    let f_pretax = facts_for_ccy(&facts, PRETAX, &ccy);
    let f_da = facts_for_ccy(&facts, DA, &ccy);
    let f_amort = facts_for_ccy(&facts, AMORT_IFRS, &ccy);
    let f_capex = facts_for_ccy(&facts, CAPEX, &ccy);
    let f_cfo = facts_for_ccy(&facts, CFO, &ccy);
    let f_div = facts_for_ccy(&facts, DIVPAID, &ccy);
    let f_assets = facts_for_ccy(&facts, ASSETS, &ccy);
    let f_liab = facts_for_ccy(&facts, LIAB, &ccy);
    let f_eq = facts_for_ccy(&facts, EQUITY, &ccy);
    let f_cash = facts_for_ccy(&facts, CASH, &ccy);
    let f_rec = facts_for_ccy(&facts, REC, &ccy);
    let f_inv = facts_for_ccy(&facts, INV, &ccy);
    let f_pay = facts_for_ccy(&facts, PAY, &ccy);
    let f_cura = facts_for_ccy(&facts, CURA, &ccy);
    let f_curl = facts_for_ccy(&facts, CURL, &ccy);
    let f_dc = facts_for_ccy(&facts, DEBTCUR, &ccy);
    let f_dlt = facts_for_ccy(&facts, DEBTLT, &ccy);
    let f_loans = facts_for_ccy(&facts, LOANS, &ccy);
    let f_deps = facts_for_ccy(&facts, DEPOSITS, &ccy);
    let f_ppe = facts_for_ccy(&facts, PPE, &ccy);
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
        let depreciation = match (pick_duration(&f_da, end), pick_duration(&f_amort, end)) {
            (Some(d), Some(a)) => Some(d.abs() + a.abs()),
            (Some(d), None) => Some(d.abs()),
            (None, Some(a)) => Some(a.abs()),
            _ => None,
        };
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
            currency: ccy.clone(),
            is_bank,
            source: format!("SEC EDGAR XBRL companyfacts CIK{}", cik10),
            field_sources: Default::default(),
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

/// Return (url, form, filing_date) for the latest 10-K / 20-F / 40-F of a CIK, cached on disk.
pub async fn latest_10k_meta(cik10: &str) -> Result<(String, String, String)> {
    let cache = crate::paths::data_root()
        .join("cache")
        .join(format!("sec_10k_meta_{}.json", cik10));
    if let Ok(txt) = tokio::fs::read_to_string(&cache).await {
        if let Ok(v) = serde_json::from_str::<Value>(&txt) {
            if let (Some(u), Some(f), Some(d)) = (
                v.get("url").and_then(|x| x.as_str()),
                v.get("form").and_then(|x| x.as_str()),
                v.get("date").and_then(|x| x.as_str()),
            ) {
                if !u.is_empty() {
                    return Ok((u.to_string(), f.to_string(), d.to_string()));
                }
            }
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
    let form = forms[i].clone();
    let filing_date = get_col("filingDate", i, "");
    let accession = get_col("accessionNumber", i, "");
    let primary = get_col("primaryDocument", i, "");
    let accession_nodash = accession.replace('-', "");
    let cik_int: u64 = cik10.trim_start_matches('0').parse().unwrap_or(0);
    let url = format!(
        "https://www.sec.gov/Archives/edgar/data/{}/{}/{}",
        cik_int, accession_nodash, primary
    );
    let _ = tokio::fs::create_dir_all(crate::paths::data_root().join("cache")).await;
    let _ = tokio::fs::write(
        &cache,
        serde_json::json!({"url": url, "form": form, "date": filing_date}).to_string(),
    )
    .await;
    Ok((url, form, filing_date))
}

/// Download latest 10-K (or 20-F / 40-F) primary document, strip HTML to text,
/// return (mda_snippet, risk_snippet) up to 28,000 chars each.
pub async fn fetch_filing_sections(cik10: &str) -> Result<(String, String)> {
    let cache_mda = crate::paths::data_root()
        .join("cache")
        .join(format!("sec_sections_v2_{}_mda.txt", cik10));
    let cache_risk = crate::paths::data_root()
        .join("cache")
        .join(format!("sec_sections_v2_{}_risk.txt", cik10));
    if let (Ok(m), Ok(r)) = (
        tokio::fs::read_to_string(&cache_mda).await,
        tokio::fs::read_to_string(&cache_risk).await,
    ) {
        if !m.is_empty() && !r.is_empty() {
            return Ok((m, r));
        }
    }
    let (url, _form, _date) = latest_10k_meta(cik10).await?;
    let c = client()?;
    let html = crate::http_retry::send(c.get(&url))
        .await
        .with_context(|| format!("GET filing {url}"))?
        .text()
        .await?;
    let text = html_to_text(&html);
    let mda = snippet_around(
        &text,
        &[
            "management's discussion",
            "operating and financial review",
            "item 7.",
            "item 7 ",
            "item 5.",
            "item 5 ",
        ],
        28000,
    );
    let risk = snippet_around(
        &text,
        &["item 1a", "item 3.d", "item 3d", "risk factors"],
        24000,
    );
    let _ = tokio::fs::create_dir_all(crate::paths::data_root().join("cache")).await;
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
            let mut we = window_end;
            while we > pos && !lower.is_char_boundary(we) {
                we -= 1;
            }
            let window = &lower[pos..we];
            let score: i64 = scoring
                .iter()
                .map(|w| window.matches(w).count() as i64)
                .sum();
            if score > best_score {
                best_score = score;
                best_pos = pos;
            }
        }
        let mut start = best_pos.saturating_sub(200).min(text.len());
        while start > 0 && !text.is_char_boundary(start) {
            start -= 1;
        }
        return text[start..].chars().take(max_chars).collect();
    }
    text.chars().take(max_chars).collect()
}
