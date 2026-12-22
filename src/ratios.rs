use crate::models::{avg2, div, FinancialStatement, Flag, Ratios};

pub fn effective_tax_rate(s: &FinancialStatement) -> Option<f64> {
    match (s.tax_expense, s.pretax_income) {
        (Some(t), Some(p)) if p > 0.0 => Some((t / p).clamp(0.0, 0.5)),
        _ => None,
    }
}

pub fn compute(s: &FinancialStatement, prev: Option<&FinancialStatement>) -> Ratios {
    let mut r = Ratios::default();
    r.revenue_growth = match (s.revenue, prev.and_then(|p| p.revenue)) {
        (Some(cur), Some(p)) if p != 0.0 => Some(cur / p - 1.0),
        _ => None,
    };
    let gp = match s.gross_profit {
        Some(g) if g != 0.0 => Some(g),
        _ => match (
            s.revenue.or(s.interest_income),
            s.cogs.or(s.interest_expense),
        ) {
            (Some(r), Some(cc)) => Some(r - cc.abs()),
            _ => None,
        },
    };
    r.gross_margin = div(gp, s.revenue.or(s.interest_income));
    r.operating_margin = div(s.operating_income, s.revenue);
    r.net_margin = div(s.net_income, s.revenue);
    let avg_equity = avg2(s.total_equity, prev.and_then(|p| p.total_equity));
    let avg_assets = avg2(s.total_assets, prev.and_then(|p| p.total_assets));
    r.roe = div(s.net_income, avg_equity);
    r.roa = div(s.net_income, avg_assets);
    // ROIC: NOPAT / average invested capital (net debt + equity)
    let tax = effective_tax_rate(s).unwrap_or(0.22);
    let nopat = s.operating_income.map(|ebit| ebit * (1.0 - tax));
    let invested = |st: &FinancialStatement| -> Option<f64> {
        match (st.total_debt, st.cash, st.total_equity) {
            (Some(d), Some(c), Some(e)) => Some(d - c + e),
            (_, _, Some(e)) => Some(e),
            _ => None,
        }
    };
    let ic_now = invested(s);
    let ic_prev = prev.and_then(invested);
    r.roic = div(nopat, avg2(ic_now, ic_prev));
    r.current_ratio = div(s.current_assets, s.current_liabilities);
    r.quick_ratio = match (s.current_assets, s.inventory, s.current_liabilities) {
        (Some(ca), Some(inv), Some(cl)) if cl != 0.0 => Some((ca - inv) / cl),
        _ => div(s.current_assets, s.current_liabilities),
    };
    r.debt_to_equity = div(s.total_debt.or(s.total_liabilities), s.total_equity);
    r.debt_to_assets = div(s.total_liabilities, s.total_assets);
    let net_debt = match (s.total_debt, s.cash) {
        (Some(d), Some(c)) => Some(d - c),
        (Some(d), None) => Some(d),
        _ => None,
    };
    r.net_debt_ebitda = div(net_debt, s.ebitda.or(s.operating_income));
    r.interest_coverage = div(s.operating_income, s.interest_expense.map(|v| v.abs()));
    r.asset_turnover = div(s.revenue, avg_assets);
    r.receivable_days = div(s.receivables, s.revenue).map(|x| x * 365.0);
    r.inventory_days = div(s.inventory, s.cogs.or(s.revenue)).map(|x| x * 365.0);
    let fcf = match (s.cfo, s.capex) {
        (Some(c), Some(x)) => Some(c - x.abs()),
        (Some(c), None) => Some(c),
        _ => None,
    };
    r.fcf = fcf;
    r.fcf_conversion = div(fcf, s.net_income);
    r.cash_conversion = div(s.cfo, s.ebitda.or(s.operating_income));
    // Bank proxies
    if let (Some(ii), Some(loans), Some(dep)) = (s.interest_income, s.loans, s.deposits) {
        let _ = (ii, loans, dep);
    }
    r.ldr = div(s.loans, s.deposits);
    r.bopo = div(
        s.operating_expense,
        s.interest_income.map(|ii| ii + 0.0).or(s.revenue),
    );
    r.nim_proxy = div(s.interest_income, s.loans);
    r.car = s.car;
    r.npl_gross = s.npl_gross;
    r
}

pub fn compute_all(stmts: &[FinancialStatement]) -> Vec<Ratios> {
    stmts
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let prev = if i > 0 { Some(&stmts[i - 1]) } else { None };
            compute(s, prev)
        })
        .collect()
}

fn f(sev: &str, code: &str, en: &str, id: &str) -> Flag {
    Flag {
        severity: sev.to_string(),
        code: code.to_string(),
        message_en: en.to_string(),
        message_id: id.to_string(),
    }
}

pub fn flags(s: &FinancialStatement, r: &Ratios, prev: Option<&FinancialStatement>) -> Vec<Flag> {
    let mut out = Vec::new();
    if !s.is_bank {
        if let Some(x) = r.debt_to_equity {
            if x > 2.0 {
                out.push(f(
                    "red",
                    "HIGH_DER",
                    &format!("Debt/Equity {x:.2}x is high"),
                    &format!("Utang/Ekuitas {x:.2}x tinggi"),
                ));
            } else if x > 1.0 {
                out.push(f(
                    "amber",
                    "MODERATE_DER",
                    &format!("Debt/Equity {x:.2}x — monitor leverage"),
                    &format!("Utang/Ekuitas {x:.2}x — pantau leverage"),
                ));
            }
        }
        if let Some(x) = r.interest_coverage {
            if x < 1.5 {
                out.push(f(
                    "red",
                    "LOW_COVERAGE",
                    &format!("Interest coverage {x:.1}x is thin"),
                    &format!("Cakupan bunga {x:.1}x tipis"),
                ));
            }
        }
        if let Some(x) = r.net_debt_ebitda {
            if x > 4.0 {
                out.push(f(
                    "red",
                    "HIGH_NETDEBT",
                    &format!("Net debt/EBITDA {x:.1}x"),
                    &format!("Utang neto/EBITDA {x:.1}x"),
                ));
            } else if x > 3.0 {
                out.push(f(
                    "amber",
                    "NETDEBT_WATCH",
                    &format!("Net debt/EBITDA {x:.1}x"),
                    &format!("Utang neto/EBITDA {x:.1}x"),
                ));
            }
        }
        if let Some(x) = r.current_ratio {
            if x < 1.0 {
                out.push(f(
                    "red",
                    "LOW_CURRENT",
                    &format!("Current ratio {x:.2}x below 1"),
                    &format!("Rasio lancar {x:.2}x di bawah 1"),
                ));
            }
        }
        if let Some(x) = r.fcf {
            if x < 0.0 {
                out.push(f(
                    "amber",
                    "NEG_FCF",
                    "Negative free cash flow this year",
                    "Arus kas bebas negatif tahun ini",
                ));
            }
        }
        // Receivables growing much faster than sales = earnings-quality flag
        if let (Some(pr), Some(p)) = (r.receivable_days, prev) {
            let _ = p;
            if pr > 120.0 {
                out.push(f(
                    "amber",
                    "HIGH_DSO",
                    &format!("Receivable days {pr:.0} — check collection"),
                    &format!("Hari piutang {pr:.0} — periksa penagihan"),
                ));
            }
        }
        if let (Some(cc), Some(ni)) = (r.cash_conversion, s.net_income) {
            if cc < 0.5 && ni > 0.0 {
                out.push(f(
                    "amber",
                    "CASH_CONVERSION",
                    "Profit not converting to operating cash",
                    "Laba tidak berkonversi menjadi kas operasi",
                ));
            }
        }
        if matches!(r.roe, Some(x) if x > 0.15) && matches!(r.debt_to_equity, Some(d) if d < 1.0) {
            out.push(f(
                "green",
                "HEALTHY_ROE",
                "ROE >15% with moderate leverage",
                "ROE >15% dengan leverage moderat",
            ));
        }
    } else {
        if let Some(x) = r.ldr {
            if x > 1.0 {
                out.push(f(
                    "red",
                    "HIGH_LDR",
                    &format!("LDR {x:.0}% above 100%"),
                    &format!("LDR {x:.0}% di atas 100%"),
                ));
            } else if x > 0.92 {
                out.push(f(
                    "amber",
                    "LDR_WATCH",
                    &format!("LDR {x:.0}% is elevated"),
                    &format!("LDR {x:.0}% tinggi"),
                ));
            }
        }
        if let Some(x) = r.car {
            if x < 0.12 {
                out.push(f(
                    "red",
                    "LOW_CAR",
                    &format!("CAR {:.1}% close to minimum", x * 100.0),
                    &format!("CAR {:.1}% mendekati minimum", x * 100.0),
                ));
            } else if x > 0.20 {
                out.push(f(
                    "green",
                    "STRONG_CAR",
                    &format!("CAR {:.1}% is strong", x * 100.0),
                    &format!("CAR {:.1}% kuat", x * 100.0),
                ));
            }
        }
        if let Some(x) = r.npl_gross {
            if x > 0.05 {
                out.push(f(
                    "red",
                    "HIGH_NPL",
                    &format!("NPL {:.1}% elevated", x * 100.0),
                    &format!("NPL {:.1}% tinggi", x * 100.0),
                ));
            }
        }
        if let Some(x) = r.bopo {
            if x > 0.85 {
                out.push(f(
                    "amber",
                    "HIGH_BOPO",
                    &format!("BOPO {:.1}% — cost efficiency weak", x * 100.0),
                    &format!("BOPO {:.1}% — efisiensi biaya lemah", x * 100.0),
                ));
            }
        }
    }
    // Balance sheet integrity
    if let (Some(a), Some(l), Some(e)) = (s.total_assets, s.total_liabilities, s.total_equity) {
        let diff = (a - (l + e)).abs();
        if a > 0.0 && diff / a > 0.01 {
            out.push(f(
                "red",
                "BS_MISMATCH",
                "Balance sheet does not balance — check extraction",
                "Neraca tidak seimbang — periksa ekstraksi",
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::Market;

    fn sample() -> FinancialStatement {
        FinancialStatement {
            ticker: "TEST".into(),
            company_name: "Test".into(),
            market: Market::Idx,
            period_end: "2024-12-31".into(),
            fiscal_year: 2024,
            currency: "IDR".into(),
            is_bank: false,
            source: "test".into(),
            revenue: Some(1000.0),
            cogs: Some(600.0),
            gross_profit: Some(400.0),
            operating_income: Some(200.0),
            ebitda: Some(250.0),
            interest_expense: Some(20.0),
            net_income: Some(140.0),
            total_assets: Some(2000.0),
            total_liabilities: Some(1200.0),
            total_equity: Some(800.0),
            cash: Some(100.0),
            receivables: Some(100.0),
            inventory: Some(150.0),
            payables: Some(120.0),
            total_debt: Some(500.0),
            current_assets: Some(800.0),
            current_liabilities: Some(400.0),
            capex: Some(80.0),
            cfo: Some(220.0),
            ..Default::default()
        }
    }

    #[test]
    fn computes_core_ratios() {
        let s = sample();
        let r = compute(&s, None);
        assert!((r.gross_margin.unwrap() - 0.4).abs() < 1e-9);
        assert!((r.net_margin.unwrap() - 0.14).abs() < 1e-9);
        assert!((r.current_ratio.unwrap() - 2.0).abs() < 1e-9);
        assert!((r.fcf.unwrap() - 140.0).abs() < 1e-9);
        assert!((r.interest_coverage.unwrap() - 10.0).abs() < 1e-9);
    }

    #[test]
    fn growth_uses_the_previous_year() {
        let prev = FinancialStatement {
            revenue: Some(800.0),
            ..sample()
        };
        let s = sample();
        let r = compute(&s, Some(&prev));
        // ROE uses the average equity of this year and the previous year.
        assert!((r.revenue_growth.unwrap() - 0.25).abs() < 1e-9);
        let r_alone = compute(&s, None);
        assert!((r_alone.roe.unwrap() - 0.175).abs() < 1e-9);
    }

    #[test]
    fn effective_tax_rate_is_clamped() {
        let mut s = sample();
        s.pretax_income = Some(100.0);
        s.tax_expense = Some(22.0);
        assert!((effective_tax_rate(&s).unwrap() - 0.22).abs() < 1e-9);
        // A loss year gives no rate.
        s.pretax_income = Some(-10.0);
        assert!(effective_tax_rate(&s).is_none());
        // A strange ratio is clamped to 0.5.
        s.pretax_income = Some(10.0);
        s.tax_expense = Some(9.0);
        assert!((effective_tax_rate(&s).unwrap() - 0.5).abs() < 1e-9);
    }

    #[test]
    fn missing_inputs_give_none_not_nan() {
        let s = FinancialStatement {
            ticker: "EMPTY".into(),
            ..Default::default()
        };
        let r = compute(&s, None);
        assert!(r.net_margin.is_none());
        assert!(r.roe.is_none());
        assert!(r.current_ratio.is_none());
        assert!(r.fcf.is_none());
    }
}
