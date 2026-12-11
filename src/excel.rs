use crate::models::{FinancialStatement, Ratios};
use crate::valuation::{Assumptions, Valuation};
use anyhow::Result;
use rust_xlsxwriter::{Format, Workbook, Worksheet};

fn w_str(ws: &mut Worksheet, row: u32, col: u16, val: &str, fmt: &Format) -> Result<()> {
    ws.write_string(row, col, val, fmt)?;
    Ok(())
}
fn w_num(ws: &mut Worksheet, row: u32, col: u16, val: f64, fmt: &Format) -> Result<()> {
    ws.write_number(row, col, val, fmt)?;
    Ok(())
}

pub fn write_model(
    path: &str,
    ticker: &str,
    statements: &[FinancialStatement],
    ratios: &[Ratios],
    valuation: Option<&Valuation>,
    assumptions: Option<&Assumptions>,
) -> Result<()> {
    let mut wb = Workbook::new(path);
    let bold = Format::new().set_bold();
    let plain = Format::new();
    let money = Format::new().set_num_format("#,##0");
    let pct = Format::new().set_num_format("0.0%");
    let num2 = Format::new().set_num_format("0.00");

    {
        let ws = wb.add_worksheet();
        ws.set_name("Historicals")?;
        ws.set_column_width(0, 34.0)?;
        w_str(
            ws,
            0,
            0,
            &format!("{} — Historical Financials", ticker),
            &bold,
        )?;
        for (j, s) in statements.iter().enumerate() {
            let col = (j + 1) as u16;
            ws.set_column_width(col, 20.0)?;
            w_str(ws, 1, col, &format!("FY{}", s.fiscal_year), &bold)?;
        }
        let rows: Vec<(&str, fn(&FinancialStatement) -> Option<f64>)> = vec![
            ("Revenue", |s| s.revenue),
            ("COGS", |s| s.cogs),
            ("Gross profit", |s| s.gross_profit),
            ("Operating income (EBIT)", |s| s.operating_income),
            ("EBITDA", |s| s.ebitda),
            ("Interest expense", |s| s.interest_expense),
            ("Net income", |s| s.net_income),
            ("Cash", |s| s.cash),
            ("Receivables", |s| s.receivables),
            ("Inventory", |s| s.inventory),
            ("Payables", |s| s.payables),
            ("Total debt", |s| s.total_debt),
            ("Total assets", |s| s.total_assets),
            ("Total liabilities", |s| s.total_liabilities),
            ("Total equity", |s| s.total_equity),
            ("Capex", |s| s.capex),
            ("CFO", |s| s.cfo),
            ("Dividends paid", |s| s.dividends_paid),
        ];
        for (i, (label, f)) in rows.iter().enumerate() {
            let row = (i + 3) as u32;
            w_str(ws, row, 0, label, &plain)?;
            for (j, s) in statements.iter().enumerate() {
                let col = (j + 1) as u16;
                if let Some(v) = f(s) {
                    w_num(ws, row, col, v, &money)?;
                }
            }
        }
        let fcf_row = (rows.len() + 3) as u32;
        w_str(ws, fcf_row, 0, "Free cash flow (CFO - Capex)", &plain)?;
        for (j, s) in statements.iter().enumerate() {
            let col = (j + 1) as u16;
            if let (Some(cfo), Some(cx)) = (s.cfo, s.capex) {
                w_num(ws, fcf_row, col, cfo - cx.abs(), &money)?;
            }
        }
    }

    {
        let ws = wb.add_worksheet();
        ws.set_name("Ratios")?;
        ws.set_column_width(0, 36.0)?;
        w_str(ws, 0, 0, &format!("{} — Key Ratios", ticker), &bold)?;
        for (j, s) in statements.iter().enumerate() {
            let col = (j + 1) as u16;
            ws.set_column_width(col, 16.0)?;
            w_str(ws, 1, col, &format!("FY{}", s.fiscal_year), &bold)?;
        }
        let rows: Vec<(&str, fn(&Ratios) -> Option<f64>, bool)> = vec![
            ("Revenue growth", |r| r.revenue_growth, true),
            ("Gross margin", |r| r.gross_margin, true),
            ("Operating margin", |r| r.operating_margin, true),
            ("Net margin", |r| r.net_margin, true),
            ("ROE", |r| r.roe, true),
            ("ROIC", |r| r.roic, true),
            ("Current ratio", |r| r.current_ratio, false),
            ("Net debt/EBITDA", |r| r.net_debt_ebitda, false),
            ("Interest coverage", |r| r.interest_coverage, false),
            ("FCF conversion", |r| r.fcf_conversion, false),
            ("Cash conversion (CFO/EBITDA)", |r| r.cash_conversion, false),
        ];
        for (i, (label, f, is_pct)) in rows.iter().enumerate() {
            let row = (i + 3) as u32;
            w_str(ws, row, 0, label, &plain)?;
            for (j, r) in ratios.iter().enumerate() {
                let col = (j + 1) as u16;
                if let Some(v) = f(r) {
                    if *is_pct {
                        w_num(ws, row, col, v, &pct)?;
                    } else {
                        w_num(ws, row, col, v, &num2)?;
                    }
                }
            }
        }
    }

    if let (Some(v), Some(a)) = (valuation, assumptions) {
        let ws = wb.add_worksheet();
        ws.set_name("Forecast_DCF")?;
        ws.set_column_width(0, 36.0)?;
        w_str(
            ws,
            0,
            0,
            &format!("{} — Forecast & DCF Assumptions", ticker),
            &bold,
        )?;
        let items: Vec<(&str, f64, &str)> = vec![
            ("Revenue growth", a.revenue_growth, "%"),
            ("EBITDA margin", a.ebitda_margin, "%"),
            ("Capex % revenue", a.capex_pct_revenue, "%"),
            ("Tax rate", a.tax_rate, "%"),
            ("Terminal growth", a.terminal_growth, "%"),
            ("WACC", a.wacc, "%"),
            ("Risk-free rate", a.risk_free, "%"),
            ("Beta", a.beta, "x"),
            ("ERP", a.erp, "%"),
            ("Cost of debt (pre-tax)", a.cost_of_debt, "%"),
            ("Debt weight", a.debt_weight, "%"),
            ("Net WC days", a.wc_days, "days"),
        ];
        for (i, (label, val, unit)) in items.iter().enumerate() {
            let row = (i + 2) as u32;
            w_str(ws, row, 0, label, &plain)?;
            w_str(ws, row, 1, unit, &plain)?;
            if *unit == "%" {
                w_num(ws, row, 2, *val, &pct)?;
            } else {
                w_num(ws, row, 2, *val, &num2)?;
            }
        }
        let start = (items.len() + 4) as u32;
        let headers = [
            "Year",
            "Revenue",
            "EBITDA",
            "EBIT",
            "NOPAT",
            "FCFF",
            "Discount factor",
            "PV of FCFF",
        ];
        for (j, h) in headers.iter().enumerate() {
            ws.set_column_width(j as u16, 18.0)?;
            w_str(ws, start, j as u16, h, &bold)?;
        }
        for (j, fy) in v.forecast.iter().enumerate() {
            let row = start + 1 + j as u32;
            w_num(ws, row, 0, fy.year as f64, &plain)?;
            w_num(ws, row, 1, fy.revenue, &money)?;
            w_num(ws, row, 2, fy.ebitda, &money)?;
            w_num(ws, row, 3, fy.ebit, &money)?;
            w_num(ws, row, 4, fy.nopat, &money)?;
            w_num(ws, row, 5, fy.fcff, &money)?;
            w_num(ws, row, 6, fy.discount_factor, &num2)?;
            w_num(ws, row, 7, fy.pv_fcff, &money)?;
        }
        let mut row = start + 2 + v.forecast.len() as u32;
        let mut put = |ws: &mut Worksheet, label: &str, val: Option<f64>| -> Result<()> {
            w_str(ws, row, 0, label, &plain)?;
            if let Some(x) = val {
                w_num(ws, row, 1, x, &money)?;
            }
            row += 1;
            Ok(())
        };
        put(ws, "Base value / share", v.base_value)?;
        put(ws, "Bull value / share", v.bull_value)?;
        put(ws, "Bear value / share", v.bear_value)?;
        put(ws, "Scenario-weighted value / share", v.weighted_value)?;
        put(ws, "Current price", v.current_price)?;
        put(ws, "Margin-of-safety price", v.margin_of_safety_price)?;
    }

    wb.close()
        .map_err(|e| anyhow::anyhow!("writing xlsx: {e}"))?;
    Ok(())
}
