use crate::models::{FinancialStatement, Market};
use anyhow::Result;
use scraper::{Html, Selector};
use std::collections::BTreeMap;

fn client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0 Safari/537.36")
        .timeout(std::time::Duration::from_secs(30))
        .build()?)
}

fn parse_num(s: &str) -> Option<f64> {
    let t = s.trim();
    if t.is_empty() || t == "-" || t == "—" {
        return None;
    }
    let neg = t.starts_with('(') && t.ends_with(')');
    let clean: String = t
        .chars()
        .filter(|c| c.is_ascii_digit() || *c == '.' || *c == '-')
        .collect();
    if clean.is_empty() || clean == "-" {
        return None;
    }
    // SA uses commas as thousand separators in en-US format
    let clean = clean.replace(',', "");
    let v: f64 = clean.parse().ok()?;
    Some(if neg { -v } else { v })
}

fn apply_balance(st: &mut FinancialStatement, label: &str, v: f64) {
    let l = label.to_lowercase();
    let scale = 1e6; // SA reports in millions IDR
    match l.as_str() {
        "total assets" => st.total_assets = Some(v * scale),
        "total liabilities" => st.total_liabilities = Some(v * scale),
        "shareholders' equity" | "shareholders’ equity" | "total equity" => {
            st.total_equity = Some(v * scale)
        }
        "total debt" => st.total_debt = Some(v * scale),
        "cash & equivalents" | "cash and cash equivalents" => st.cash = Some(v * scale),
        "total current assets" => st.current_assets = Some(v * scale),
        "total current liabilities" => st.current_liabilities = Some(v * scale),
        "accounts receivable" | "receivables" => st.receivables = Some(v * scale),
        "inventory" | "inventories" => st.inventory = Some(v * scale),
        "accounts payable" => st.payables = Some(v * scale),
        "net loans" | "gross loans" => st.loans = Some(v * scale),
        "property, plant & equipment" | "property, plant and equipment" => {
            st.net_ppe = Some(v * scale)
        }
        "total deposits" | "deposits" => st.deposits = Some(v * scale),
        "total common shares outstanding" | "filing date shares outstanding" => {
            // shares count (not millions unless tiny)
            st.shares_outstanding = Some(if v < 1e9 { v * 1e6 } else { v });
        }
        _ => {}
    }
}

fn apply_income(st: &mut FinancialStatement, label: &str, v: f64) {
    let l = label.to_lowercase();
    let scale = 1e6;
    match l.as_str() {
        "revenue" | "total revenue" => st.revenue = Some(v * scale),
        "cost of revenue" | "interest paid on deposits" => st.cogs = Some(v * scale),
        "gross profit" => st.gross_profit = Some(v * scale),
        "operating income" => st.operating_income = Some(v * scale),
        "interest expense" => st.interest_expense = Some(v * scale),
        "interest & investment income" | "interest income on loans" => {
            st.interest_income = Some(v * scale)
        }
        "other non-interest income" => st.other_income = Some(v * scale),
        "pretax income" | "ebt excluding unusual items" => st.pretax_income = Some(v * scale),
        "income tax expense" => st.tax_expense = Some(v * scale),
        "net income" => st.net_income = Some(v * scale),
        "ebitda" => st.ebitda = Some(v * scale),
        "shares outstanding (basic)"
        | "shares outstanding (diluted)"
        | "basic shares outstanding"
        | "diluted shares outstanding"
            if st.shares_outstanding.is_none() =>
        {
            st.shares_outstanding = Some(if v < 1e9 { v * 1e6 } else { v });
        }
        _ => {}
    }
}

fn apply_cashflow(st: &mut FinancialStatement, label: &str, v: f64) {
    let l = label.to_lowercase();
    let scale = 1e6;
    match l.as_str() {
        "operating cash flow" => st.cfo = Some(v * scale),
        "capital expenditures" => st.capex = Some(v * scale),
        "depreciation & amortization" | "depreciation and amortization" => {
            st.depreciation = Some(v * scale)
        }
        "common dividends paid" | "dividends paid" => st.dividends_paid = Some(v.abs() * scale),
        _ => {}
    }
}

/// Fetch balance-sheet + cash-flow statements (FY columns) from
/// stockanalysis.com for an IDX ticker. Yahoo serves no IDX balance
/// sheet (verified empty), while SA publishes complete tables
/// (S&P Global data) that cross-check against audited IDX PDFs.
pub async fn fetch_balance_cashflow(ticker: &str) -> Result<BTreeMap<i64, FinancialStatement>> {
    let c = client()?;
    let mut by_fy: BTreeMap<i64, FinancialStatement> = BTreeMap::new();
    let date_re = regex::Regex::new(r"([A-Z][a-z]{2}) (\d{1,2}), (\d{4})").unwrap();
    for (page, kind) in [
        ("balance-sheet", 0u8),
        ("cash-flow-statement", 1u8),
        ("income-statement", 2u8),
    ] {
        let url = format!(
            "https://stockanalysis.com/quote/idx/{}/financials/{}/",
            ticker.to_lowercase(),
            page
        );
        let resp = c.get(&url).send().await?;
        if !resp.status().is_success() {
            continue;
        }
        let html = resp.text().await.unwrap_or_default();
        let doc = Html::parse_document(&html);
        let table_sel = Selector::parse("table").unwrap();
        let tr_sel = Selector::parse("tr").unwrap();
        let cell_sel = Selector::parse("th,td").unwrap();
        for table in doc.select(&table_sel) {
            // header: first row containing FY#### columns
            let mut period_ends: Vec<Option<String>> = Vec::new();
            let mut rows: Vec<Vec<String>> = Vec::new();
            for tr in table.select(&tr_sel) {
                let cells: Vec<String> = tr
                    .select(&cell_sel)
                    .map(|cell| cell.text().collect::<Vec<_>>().join(" ").trim().to_string())
                    .collect();
                if cells.is_empty() {
                    continue;
                }
                rows.push(cells);
            }
            if rows.is_empty() {
                continue;
            }
            // find header row with FY#### or TTM
            let mut header_idx: Option<usize> = None;
            for (ri, row) in rows.iter().enumerate() {
                if row
                    .iter()
                    .any(|c| c.contains("FY ") || c.contains("Fiscal"))
                {
                    header_idx = Some(ri);
                    break;
                }
            }
            let Some(hi) = header_idx else { continue };
            let col_fy: Vec<Option<(i64, String)>> = rows[hi]
                .iter()
                .map(|cell| {
                    let t = cell.trim();
                    if let Some(pos) = t.rfind("FY ") {
                        let fy_str = &t[pos + 3..];
                        fy_str
                            .split_whitespace()
                            .next()
                            .and_then(|y| y.parse::<i64>().ok())
                            .map(|fy| (fy, String::new()))
                    } else {
                        None
                    }
                })
                .collect();
            // period ending row right after header
            if hi + 1 < rows.len() {
                period_ends = rows[hi + 1]
                    .iter()
                    .map(|cell| {
                        date_re.captures(cell).map(|cap| {
                            let mon = cap.get(1).map(|m| m.as_str()).unwrap_or("");
                            let mon_n = match mon {
                                "Jan" => 1,
                                "Feb" => 2,
                                "Mar" => 3,
                                "Apr" => 4,
                                "May" => 5,
                                "Jun" => 6,
                                "Jul" => 7,
                                "Aug" => 8,
                                "Sep" => 9,
                                "Oct" => 10,
                                "Nov" => 11,
                                "Dec" => 12,
                                _ => 12,
                            };
                            format!(
                                "{}-{:02}-{}",
                                cap.get(3).map(|m| m.as_str()).unwrap_or(""),
                                mon_n,
                                cap.get(2).map(|m| m.as_str()).unwrap_or("01")
                            )
                        })
                    })
                    .collect();
            }
            for row in rows.iter().skip(hi + 2) {
                if row.is_empty() {
                    continue;
                }
                let label = row[0].clone();
                if label.is_empty() {
                    continue;
                }
                for (ci, cell) in row.iter().enumerate().skip(1) {
                    let Some(Some((fy, _))) = col_fy.get(ci) else {
                        continue;
                    };
                    let Some(v) = parse_num(cell) else {
                        continue;
                    };
                    let period_end = period_ends
                        .get(ci)
                        .cloned()
                        .flatten()
                        .unwrap_or_else(|| format!("{}-12-31", fy));
                    let st = by_fy.entry(*fy).or_insert_with(|| FinancialStatement {
                        ticker: ticker.to_uppercase(),
                        company_name: ticker.to_uppercase(),
                        market: Market::Idx,
                        period_end: period_end.clone(),
                        fiscal_year: *fy,
                        currency: "IDR".to_string(),
                        is_bank: false,
                        source: "StockAnalysis (S&P Global data)".to_string(),
                        ..Default::default()
                    });
                    if st.period_end.is_empty() {
                        st.period_end = period_end;
                    }
                    match kind {
                        0 => apply_balance(st, &label, v),
                        1 => apply_cashflow(st, &label, v),
                        _ => apply_income(st, &label, v),
                    }
                }
            }
        }
    }
    Ok(by_fy)
}
