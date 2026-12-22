use crate::models::{div, FinancialStatement, Market};

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Assumptions {
    pub revenue_growth: f64,
    pub ebitda_margin: f64,
    pub capex_pct_revenue: f64,
    pub depreciation_pct_revenue: f64,
    pub tax_rate: f64,
    pub terminal_growth: f64,
    pub wacc: f64,
    pub risk_free: f64,
    pub beta: f64,
    pub erp: f64,
    pub cost_of_debt: f64,
    pub debt_weight: f64,
    pub wc_days: f64, // net working capital days of revenue
    pub years: usize,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ForecastYear {
    pub year: i64,
    pub revenue: f64,
    pub ebitda: f64,
    pub ebit: f64,
    pub nopat: f64,
    pub depreciation: f64,
    pub capex: f64,
    pub change_wc: f64,
    pub fcff: f64,
    pub discount_factor: f64,
    pub pv_fcff: f64,
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct Valuation {
    pub method: String,
    pub wacc: Option<f64>,
    pub terminal_growth: Option<f64>,
    pub enterprise_value: Option<f64>,
    pub equity_value: Option<f64>,
    pub value_per_share: Option<f64>,
    pub base_value: Option<f64>,
    pub bull_value: Option<f64>,
    pub bear_value: Option<f64>,
    pub weighted_value: Option<f64>,
    pub current_price: Option<f64>,
    pub upside_pct: Option<f64>,
    pub margin_of_safety_price: Option<f64>,
    pub verdict_en: String,
    pub verdict_id: String,
    pub implied_growth_at_price: Option<f64>,
    pub sensitivity: Vec<Vec<f64>>, // rows WACC -2..+2pp, cols g -1.5..+1.5pp
    pub forecast: Vec<ForecastYear>,
    pub assumptions: Option<Assumptions>,
    pub note_en: String,
    pub note_id: String,
}

pub fn defaults_for(
    s: &FinancialStatement,
    prev: Option<&FinancialStatement>,
    market: Market,
    beta_hint: Option<f64>,
) -> Assumptions {
    let growth = match (s.revenue, prev.and_then(|p| p.revenue)) {
        (Some(c), Some(p)) if p > 0.0 => (c / p - 1.0).clamp(-0.05, 0.25),
        _ => 0.08,
    };
    let ebitda_margin = div(s.ebitda, s.revenue)
        .or_else(|| div(s.operating_income, s.revenue))
        .unwrap_or(0.15)
        .clamp(-0.2, 0.7);
    let da_pct = div(s.depreciation, s.revenue)
        .unwrap_or(0.03)
        .clamp(0.0, 0.2);
    let capex_pct = div(s.capex.map(|x| x.abs()), s.revenue)
        .unwrap_or(0.05)
        .clamp(0.0, 0.3);
    let tax_rate = crate::ratios::effective_tax_rate(s)
        .unwrap_or(0.22)
        .clamp(0.05, 0.4);
    let wc = match (s.receivables, s.inventory, s.payables, s.revenue) {
        (Some(r), Some(i), Some(p), Some(rev)) if rev != 0.0 => {
            ((r + i - p) / rev * 365.0).clamp(-365.0, 730.0)
        }
        _ => 30.0,
    };
    let risk_free = if market == Market::Us { 0.043 } else { 0.065 };
    let beta = beta_hint.unwrap_or(1.0).clamp(0.2, 2.5);
    let erp = 0.06;
    let cost_e = risk_free + beta * erp;
    let cost_d = match (s.interest_expense, s.total_debt) {
        (Some(i), Some(d)) if d > 0.0 => (i / d).clamp(0.02, 0.15),
        _ => {
            if market == Market::Us {
                0.05
            } else {
                0.08
            }
        }
    };
    let debt_weight = match (s.total_debt, s.total_equity) {
        (Some(d), Some(e)) if d + e > 0.0 => (d / (d + e)).clamp(0.05, 0.6),
        _ => 0.25,
    };
    let wacc = cost_e * (1.0 - debt_weight) + cost_d * (1.0 - tax_rate) * debt_weight;
    Assumptions {
        revenue_growth: growth,
        ebitda_margin,
        capex_pct_revenue: capex_pct,
        depreciation_pct_revenue: da_pct,
        tax_rate,
        terminal_growth: 0.03,
        wacc,
        risk_free,
        beta,
        erp,
        cost_of_debt: cost_d,
        debt_weight,
        wc_days: wc,
        years: 5,
    }
}

fn run_dcf(s: &FinancialStatement, a: &Assumptions) -> (f64, Vec<ForecastYear>) {
    let rev0 = s.revenue.unwrap_or(0.0);
    let mut rev = rev0;
    let mut wc_prev = a.wc_days / 365.0 * rev;
    let mut pv_sum = 0.0;
    let mut years = Vec::new();
    let mut last_fcff = 0.0;
    for i in 1..=a.years {
        rev *= 1.0 + a.revenue_growth;
        let ebitda = rev * a.ebitda_margin;
        let depreciation = rev * a.depreciation_pct_revenue;
        let ebit = ebitda - depreciation;
        let nopat = ebit * (1.0 - a.tax_rate);
        let capex = rev * a.capex_pct_revenue;
        let wc_now = a.wc_days / 365.0 * rev;
        let change_wc = wc_now - wc_prev;
        wc_prev = wc_now;
        let fcff = nopat + depreciation - capex - change_wc;
        let df = 1.0 / (1.0 + a.wacc).powi(i as i32);
        let pv = fcff * df;
        pv_sum += pv;
        last_fcff = fcff;
        years.push(ForecastYear {
            year: s.fiscal_year + i as i64,
            revenue: rev,
            ebitda,
            ebit,
            nopat,
            depreciation,
            capex,
            change_wc,
            fcff,
            discount_factor: df,
            pv_fcff: pv,
        });
    }
    let terminal = if a.wacc > a.terminal_growth {
        last_fcff * (1.0 + a.terminal_growth) / (a.wacc - a.terminal_growth)
    } else {
        last_fcff * 10.0
    };
    let terminal_pv = terminal / (1.0 + a.wacc).powi(a.years as i32);
    (pv_sum + terminal_pv, years)
}

fn value_per_share(s: &FinancialStatement, ev: f64) -> Option<f64> {
    let net_debt = match (s.total_debt, s.cash) {
        (Some(d), Some(c)) => d - c,
        (Some(d), None) => d,
        _ => 0.0,
    };
    let equity = ev - net_debt;
    let shares = s.shares_outstanding?;
    if shares <= 0.0 {
        return None;
    }
    Some(equity / shares)
}

pub fn value_nonbank(
    s: &FinancialStatement,
    a: &Assumptions,
) -> (Option<f64>, Vec<ForecastYear>, f64) {
    let (ev, yrs) = run_dcf(s, a);
    (value_per_share(s, ev), yrs, ev)
}

pub fn value_bank(s: &FinancialStatement, a: &Assumptions, roe_hint: Option<f64>) -> Option<f64> {
    // Justified PBV = (ROE - g) / (CoE - g); value = BVPS * justified PBV
    let equity = s.total_equity?;
    let shares = s.shares_outstanding?;
    if shares <= 0.0 || equity <= 0.0 {
        return None;
    }
    let bvps = equity / shares;
    let roe = roe_hint.unwrap_or(0.15);
    let coe = a.risk_free + a.beta * a.erp;
    let g = a.terminal_growth.min(coe - 0.01);
    let pbv = ((roe - g) / (coe - g)).clamp(0.2, 6.0);
    Some(bvps * pbv)
}

pub fn evaluate(
    s: &FinancialStatement,
    assumptions: Assumptions,
    current_price: Option<f64>,
) -> Valuation {
    let mut v = Valuation::default();
    v.wacc = Some(assumptions.wacc);
    v.terminal_growth = Some(assumptions.terminal_growth);
    v.current_price = current_price;

    if s.is_bank {
        v.method = "Justified PBV (banks)".to_string();
        let roe = div(s.net_income, s.total_equity);
        let base = value_bank(s, &assumptions, roe);
        let mut bull_a = assumptions.clone();
        bull_a.beta = (bull_a.beta - 0.1).max(0.2);
        let bull = value_bank(s, &bull_a, roe.map(|x| x + 0.02));
        let mut bear_a = assumptions.clone();
        bear_a.beta += 0.15;
        let bear = value_bank(s, &bear_a, roe.map(|x| (x - 0.03).max(0.0)));
        v.base_value = base;
        v.bull_value = bull;
        v.bear_value = bear;
        v.note_en =
            "Bank valuation uses justified PBV; DCF on bank cash flows is not applicable.".into();
        v.note_id =
            "Valuasi bank memakai Justified PBV; DCF atas arus kas bank tidak berlaku.".into();
        v.assumptions = Some(assumptions);
        finish(&mut v, current_price, 0.20);
        return v;
    }

    v.method = "FCFF DCF (5y + terminal)".to_string();
    let (base, forecast, ev) = value_nonbank(s, &assumptions);
    v.enterprise_value = Some(ev);
    v.forecast = forecast;
    v.base_value = base;

    let mut bull = assumptions.clone();
    bull.revenue_growth += 0.03;
    bull.ebitda_margin += 0.01;
    bull.wacc -= 0.01;
    v.bull_value = value_nonbank(s, &bull).0;

    let mut bear = assumptions.clone();
    bear.revenue_growth -= 0.04;
    bear.ebitda_margin -= 0.015;
    bear.wacc += 0.01;
    v.bear_value = value_nonbank(s, &bear).0;

    // sensitivity grid
    let mut grid = Vec::new();
    for dw in [-0.02, -0.01, 0.0, 0.01, 0.02] {
        let mut row = Vec::new();
        for dg in [-0.015, -0.0075, 0.0, 0.0075, 0.015] {
            let mut a2 = assumptions.clone();
            a2.wacc += dw;
            a2.terminal_growth = (a2.terminal_growth + dg).min(a2.wacc - 0.01);
            row.push(value_nonbank(s, &a2).0.unwrap_or(0.0));
        }
        grid.push(row);
    }
    v.sensitivity = grid;

    // implied growth at current price (binary search)
    if let (Some(cp), Some(shares)) = (current_price, s.shares_outstanding) {
        if shares > 0.0 && cp > 0.0 {
            let target_ev = cp * shares
                + match (s.total_debt, s.cash) {
                    (Some(d), Some(c)) => d - c,
                    (Some(d), None) => d,
                    _ => 0.0,
                };
            let mut lo = -0.20f64;
            let mut hi = 0.40f64;
            for _ in 0..40 {
                let mid = (lo + hi) / 2.0;
                let mut a2 = assumptions.clone();
                a2.revenue_growth = mid;
                let (ev2, _) = run_dcf(s, &a2);
                if ev2 < target_ev {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            v.implied_growth_at_price = Some((lo + hi) / 2.0);
        }
    }
    v.assumptions = Some(assumptions);
    finish(&mut v, current_price, 0.25);
    v
}

fn finish(v: &mut Valuation, current_price: Option<f64>, mos: f64) {
    let (b, base, bear) = (v.bull_value, v.base_value, v.bear_value);
    let weighted = match (b, base, bear) {
        (Some(x), Some(y), Some(z)) => Some(0.25 * x + 0.5 * y + 0.25 * z),
        (_, Some(y), _) => Some(y),
        (Some(x), _, _) => Some(x),
        _ => None,
    };
    v.weighted_value = weighted;
    v.value_per_share = weighted;
    v.equity_value = weighted;
    if let (Some(w), Some(cp)) = (weighted, current_price) {
        if cp > 0.0 && w > 0.0 {
            v.upside_pct = Some(w / cp - 1.0);
            v.margin_of_safety_price = Some(w * (1.0 - mos));
            if cp < w * (1.0 - mos) {
                v.verdict_en = "Undervalued vs scenario-weighted intrinsic value".into();
                v.verdict_id = "Undervalued terhadap nilai intrinsik tertimbang skenario".into();
            } else if cp > w * 1.10 {
                v.verdict_en = "Overvalued vs scenario-weighted intrinsic value".into();
                v.verdict_id = "Overvalued terhadap nilai intrinsik tertimbang skenario".into();
            } else {
                v.verdict_en = "Fairly valued vs scenario-weighted intrinsic value".into();
                v.verdict_id = "Fairly valued terhadap nilai intrinsik tertimbang skenario".into();
            }
        }
    }
    if v.verdict_en.is_empty() {
        v.verdict_en = "Insufficient data for verdict (need shares outstanding + price)".into();
        v.verdict_id = "Data belum cukup untuk kesimpulan (perlu saham beredar + harga)".into();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::Market;

    fn s() -> FinancialStatement {
        FinancialStatement {
            ticker: "T".into(),
            company_name: "T".into(),
            market: Market::Us,
            period_end: "2024-12-31".into(),
            fiscal_year: 2024,
            currency: "USD".into(),
            is_bank: false,
            source: "test".into(),
            revenue: Some(1000.0),
            ebitda: Some(200.0),
            operating_income: Some(150.0),
            total_debt: Some(200.0),
            cash: Some(50.0),
            shares_outstanding: Some(100.0),
            ..Default::default()
        }
    }

    #[test]
    fn dcf_produces_positive_value_and_scenarios_order() {
        let st = s();
        let a = defaults_for(&st, None, Market::Us, Some(1.0));
        let v = evaluate(&st, a, Some(30.0));
        let base = v.base_value.expect("base value");
        assert!(base > 0.0);
        if let (Some(bull), Some(bear)) = (v.bull_value, v.bear_value) {
            assert!(
                bull >= base && bear <= base,
                "bull {bull} base {base} bear {bear}"
            );
        }
        assert_eq!(v.forecast.len(), 5);
        assert_eq!(v.sensitivity.len(), 5);
    }

    #[test]
    fn hand_checked_dcf_value() {
        // revenue 1000, margin 20%, D&A 0, capex 0, no working capital change,
        // tax 20%, WACC 10%, growth 10%, terminal growth 3% for 2 years.
        let st = FinancialStatement {
            revenue: Some(1000.0),
            ebitda: Some(200.0),
            shares_outstanding: Some(100.0),
            total_debt: Some(0.0),
            cash: Some(0.0),
            ..s()
        };
        let a = Assumptions {
            revenue_growth: 0.10,
            ebitda_margin: 0.20,
            capex_pct_revenue: 0.0,
            depreciation_pct_revenue: 0.0,
            tax_rate: 0.20,
            terminal_growth: 0.03,
            wacc: 0.10,
            risk_free: 0.05,
            beta: 1.0,
            erp: 0.06,
            cost_of_debt: 0.06,
            debt_weight: 0.0,
            wc_days: 0.0,
            years: 2,
        };
        // Year 1: rev 1100, ebit 220, NOPAT 176, FCFF 176, PV 160.0
        // Year 2: rev 1210, ebit 242, NOPAT 193.6, FCFF 193.6, PV 160.0
        // Terminal: 193.6 * 1.03 / (0.10 - 0.03) = 2848.685714..., PV / 1.21 = 2354.285714...
        let (per_share, years, ev) = value_nonbank(&st, &a);
        assert_eq!(years.len(), 2);
        assert!((years[0].nopat - 176.0).abs() < 1e-9);
        assert!((years[0].pv_fcff - 160.0).abs() < 1e-9);
        assert!((years[1].nopat - 193.6).abs() < 1e-9);
        let terminal = 193.6 * 1.03 / 0.07;
        let expected_ev = 160.0 + 193.6 / 1.21 + terminal / 1.21;
        assert!(
            (ev - expected_ev).abs() < 1e-6,
            "ev {ev} expected {expected_ev}"
        );
        // Equity = EV - net debt (0), 100 shares.
        assert!((per_share.unwrap() - expected_ev / 100.0).abs() < 1e-9);
    }

    #[test]
    fn bank_valuation_uses_justified_pbv() {
        // BVPS = 800 / 100 = 8. PBV = (ROE - g) / (CoE - g), clamped to [0.2, 6].
        let st = FinancialStatement {
            is_bank: true,
            total_equity: Some(800.0),
            shares_outstanding: Some(100.0),
            net_income: Some(120.0),
            ..s()
        };
        let a = Assumptions {
            risk_free: 0.05,
            beta: 1.0,
            erp: 0.06,
            terminal_growth: 0.03,
            ..defaults_for(&st, None, Market::Idx, Some(1.0))
        };
        // ROE 15%, CoE 11% -> PBV = (0.15 - 0.03) / (0.11 - 0.03) = 1.5
        let v = value_bank(&st, &a, Some(0.15)).unwrap();
        assert!((v - 8.0 * 1.5).abs() < 1e-9, "value {v}");
        // No equity or shares -> no value.
        let mut empty = st.clone();
        empty.shares_outstanding = None;
        assert!(value_bank(&empty, &a, Some(0.15)).is_none());
    }

    #[test]
    fn verdict_follows_price_against_margin_of_safety() {
        let st = s();
        let a = defaults_for(&st, None, Market::Us, Some(1.0));
        let fair = evaluate(&st, a.clone(), None);
        let intrinsic = fair.value_per_share.expect("weighted value");
        // A low price is undervalued, a very high price is overvalued.
        let cheap = evaluate(&st, a.clone(), Some(intrinsic * 0.5));
        assert!(cheap.verdict_en.starts_with("Undervalued"));
        assert!(cheap.upside_pct.unwrap() > 0.0);
        let rich = evaluate(&st, a, Some(intrinsic * 3.0));
        assert!(rich.verdict_en.starts_with("Overvalued"));
        assert!(rich.upside_pct.unwrap() < 0.0);
    }
}
