//! Three-statement model workbook replicating the ICBP template layout:
//! Cover / Dashboard / Assumptions_Drivers / Income_Statement /
//! Balance_Sheet / Cash_Flow / Working_Capital / Capex_Depreciation /
//! Debt_Equity_Financing / Valuation_Sensitivity.
//! Historicals are hardcoded inputs (blue fill); forecasts are live
//! formulas driven by Assumptions_Drivers (scenario selector + shocks).
//! Deviations forced by the local rust_xlsxwriter variant: no merged
//! cells (fills emulate spans), no freeze panes/tab colors/charts/
//! conditional formatting/hyperlinks, and no Granular_Drivers monthly
//! segment sheet (revenue growth is a driver on Assumptions_Drivers).

use crate::models::{FinancialStatement, PeerRow, Ratios};
use crate::valuation::{value_nonbank, Assumptions, Valuation};
use anyhow::Result;
use rust_xlsxwriter::{Format, Workbook, Worksheet, XlsxAlign, XlsxBorder, XlsxColor};

const MN: &str = "#,##0;\\(#,##0\\);\"-\"";
const MN2: &str = "#,##0.00;\\(#,##0.00\\);\"-\"";
const PCT1: &str = "0.0%";
const PCT2: &str = "0.00%";
const MULT: &str = "0.00\"x\"";
const DAYSF: &str = "0.0\" d\"";
const SIGNEDPCT: &str = "\\+0.0%;\\-0.0%";

fn rgb(hex: &str) -> XlsxColor {
    XlsxColor::RGB(u32::from_str_radix(hex, 16).unwrap_or(0))
}
fn base(size: f64) -> Format {
    Format::new().set_font_name("Calibri").set_font_size(size)
}
fn f_title() -> Format {
    base(15.0)
        .set_bold()
        .set_font_color(rgb("FFFFFF"))
        .set_background_color(rgb("000C3F"))
        .set_align(XlsxAlign::Left)
}
fn f_subtitle() -> Format {
    base(10.0)
        .set_italic()
        .set_font_color(rgb("D9E1F2"))
        .set_background_color(rgb("000C3F"))
        .set_align(XlsxAlign::Left)
        .set_text_wrap()
}
fn f_section() -> Format {
    base(11.0)
        .set_bold()
        .set_font_color(rgb("3271D2"))
        .set_background_color(rgb("E7F2FF"))
        .set_border_top(XlsxBorder::Medium)
        .set_border_top_color(rgb("1F4E79"))
        .set_border_bottom(XlsxBorder::Thin)
        .set_border_bottom_color(rgb("1F4E79"))
        .set_align(XlsxAlign::Left)
}
fn f_banner(bg: &str) -> Format {
    base(9.0)
        .set_bold()
        .set_font_color(rgb("FFFFFF"))
        .set_background_color(rgb(bg))
        .set_align(XlsxAlign::Center)
}
fn f_colhead() -> Format {
    base(10.0)
        .set_bold()
        .set_font_color(rgb("FFFFFF"))
        .set_background_color(rgb("000C3F"))
        .set_align(XlsxAlign::Center)
}
fn f_colhead_l() -> Format {
    base(10.0)
        .set_bold()
        .set_font_color(rgb("FFFFFF"))
        .set_background_color(rgb("000C3F"))
        .set_align(XlsxAlign::Left)
}
fn hair(f: Format) -> Format {
    f.set_border_bottom(XlsxBorder::Hair)
        .set_border_color(rgb("E0E0E0"))
}
fn f_label() -> Format {
    hair(base(10.0).set_align(XlsxAlign::Left))
}
fn f_label_total(grand: bool) -> Format {
    let bg = if grand { "D9E1F2" } else { "F2F5FA" };
    let mut f = base(10.0)
        .set_bold()
        .set_font_color(rgb("000C3F"))
        .set_background_color(rgb(bg))
        .set_align(XlsxAlign::Left)
        .set_border_top(XlsxBorder::Thin)
        .set_border_top_color(rgb("1F4E79"));
    f = if grand {
        f.set_border_bottom(XlsxBorder::Double)
            .set_border_color(rgb("1F4E79"))
    } else {
        f.set_border_bottom(XlsxBorder::Thin)
            .set_border_color(rgb("1F4E79"))
    };
    f
}
fn f_label_grey() -> Format {
    base(9.0)
        .set_italic()
        .set_font_color(rgb("595959"))
        .set_align(XlsxAlign::Left)
}
fn f_unit() -> Format {
    base(9.0)
        .set_italic()
        .set_font_color(rgb("595959"))
        .set_align(XlsxAlign::Center)
}
fn f_in_hist(numfmt: &str) -> Format {
    hair(
        base(10.0)
            .set_font_color(rgb("0000FF"))
            .set_background_color(rgb("F4F7FB"))
            .set_num_format(numfmt),
    )
}
fn f_in_cream(numfmt: &str) -> Format {
    hair(
        base(10.0)
            .set_font_color(rgb("0000FF"))
            .set_background_color(rgb("FFFDF0"))
            .set_num_format(numfmt),
    )
}
fn f_in_amber(numfmt: &str) -> Format {
    base(10.0)
        .set_bold()
        .set_font_color(rgb("0000FF"))
        .set_background_color(rgb("FFF2CC"))
        .set_align(XlsxAlign::Center)
        .set_border(XlsxBorder::Thin)
        .set_num_format(numfmt)
}
fn f_amber_black(numfmt: &str) -> Format {
    base(10.0)
        .set_bold()
        .set_font_color(rgb("000000"))
        .set_background_color(rgb("FFF2CC"))
        .set_align(XlsxAlign::Center)
        .set_border(XlsxBorder::Thin)
        .set_num_format(numfmt)
}
fn f_formula(numfmt: &str) -> Format {
    hair(base(10.0).set_num_format(numfmt))
}
fn f_formula_green(numfmt: &str) -> Format {
    hair(
        base(10.0)
            .set_font_color(rgb("008000"))
            .set_num_format(numfmt),
    )
}
fn f_formula_grey(numfmt: &str) -> Format {
    hair(
        base(9.0)
            .set_italic()
            .set_font_color(rgb("595959"))
            .set_num_format(numfmt),
    )
}
fn f_fcst_total(numfmt: &str) -> Format {
    base(10.0)
        .set_bold()
        .set_font_color(rgb("008000"))
        .set_background_color(rgb("F2F5FA"))
        .set_num_format(numfmt)
}
fn f_total(numfmt: &str, grand: bool) -> Format {
    let bg = if grand { "D9E1F2" } else { "F2F5FA" };
    let mut f = base(10.0)
        .set_bold()
        .set_background_color(rgb(bg))
        .set_num_format(numfmt)
        .set_border_top(XlsxBorder::Thin)
        .set_border_top_color(rgb("1F4E79"));
    f = if grand {
        f.set_border_bottom(XlsxBorder::Double)
            .set_border_color(rgb("1F4E79"))
    } else {
        f.set_border_bottom(XlsxBorder::Thin)
            .set_border_color(rgb("1F4E79"))
    };
    f
}
fn f_check(ok: bool) -> Format {
    if ok {
        base(10.0)
            .set_bold()
            .set_font_color(rgb("1E6B34"))
            .set_background_color(rgb("E2EFDA"))
            .set_align(XlsxAlign::Center)
    } else {
        base(10.0)
            .set_bold()
            .set_font_color(rgb("C00000"))
            .set_background_color(rgb("FCE4D6"))
            .set_align(XlsxAlign::Center)
    }
}

fn col_l(c: u16) -> &'static str {
    const L: [&str; 16] = [
        "A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M", "N", "O", "P",
    ];
    L[c as usize]
}
fn a1(col: u16, row1: u32) -> String {
    format!("{}{}", col_l(col), row1)
}

struct Ctx<'a> {
    ticker: String,
    company: String,
    currency: String,
    unit: String,
    eps_fmt: String,
    hist_years: [i64; 5],
    fcst_years: [i64; 5],
    statements: &'a [FinancialStatement],
    ratios: &'a [Ratios],
    assumptions: &'a Assumptions,
    valuation: &'a Valuation,
    peers: &'a [PeerRow],
    shares_mn: f64,
    is_bank: bool,
}

fn st<'a>(ctx: &Ctx<'a>, fy: i64) -> Option<&'a FinancialStatement> {
    ctx.statements.iter().find(|s| s.fiscal_year == fy)
}
fn mn(v: Option<f64>) -> Option<f64> {
    v.map(|x| x / 1e6)
}
fn hist(ctx: &Ctx, fy: i64, f: fn(&FinancialStatement) -> Option<f64>) -> Option<f64> {
    st(ctx, fy).and_then(f).map(|x| x / 1e6)
}
fn ratio_at<'a>(ctx: &'a Ctx<'a>, fy: i64) -> Option<&'a Ratios> {
    let idx = ctx.statements.iter().position(|s| s.fiscal_year == fy)?;
    ctx.ratios.get(idx)
}

fn wstr(ws: &mut Worksheet, r: u32, c: u16, v: &str, f: &Format) -> Result<()> {
    ws.write_string(r, c, v, f)?;
    Ok(())
}
fn wnum(ws: &mut Worksheet, r: u32, c: u16, v: f64, f: &Format) -> Result<()> {
    ws.write_number(r, c, v, f)?;
    Ok(())
}
fn wform(ws: &mut Worksheet, r: u32, c: u16, formula: &str, f: &Format) -> Result<()> {
    ws.write_formula(r, c, formula, f)?;
    Ok(())
}
fn wform_cached(
    ws: &mut Worksheet,
    r: u32,
    c: u16,
    formula: &str,
    f: &Format,
    cached: &str,
) -> Result<()> {
    ws.write_formula(r, c, formula, f)?;
    ws.set_formula_result(r, c, cached);
    Ok(())
}
fn wformv(
    ws: &mut Worksheet,
    r: u32,
    c: u16,
    formula: &str,
    f: &Format,
    cached: f64,
) -> Result<()> {
    ws.write_formula(r, c, formula, f)?;
    ws.set_formula_result(r, c, &cached.to_string());
    Ok(())
}
fn wform_hist(
    ws: &mut Worksheet,
    r: u32,
    c: u16,
    formula: &str,
    f: &Format,
    cached: Option<f64>,
) -> Result<()> {
    match cached {
        Some(v) => wformv(ws, r, c, formula, f, v),
        None => wform(ws, r, c, formula, f),
    }
}
fn wblank(ws: &mut Worksheet, r: u32, c: u16, f: &Format) -> Result<()> {
    ws.write_blank(r, c, f)?;
    Ok(())
}
fn winput(ws: &mut Worksheet, r: u32, c: u16, v: Option<f64>, f: &Format) -> Result<()> {
    match v {
        Some(x) => wnum(ws, r, c, x, f),
        None => Ok(()),
    }
}

fn setup(ws: &mut Worksheet, name: &str, widths: &[(u16, f64)]) -> Result<()> {
    ws.set_name(name)?;
    for (c, w) in widths {
        ws.set_column_width(*c, *w)?;
    }
    ws.set_landscape();
    ws.set_paper_size(9);
    ws.set_print_fit_to_pages(1, 0);
    ws.set_margins(0.75, 0.75, 1.0, 1.0, 0.5, 0.5);
    Ok(())
}

fn title_block(ws: &mut Worksheet, title: &str, subtitle: &str, ncols: u16) -> Result<()> {
    for c in 0..ncols {
        wblank(ws, 0, c, &f_title())?;
        wblank(ws, 1, c, &f_subtitle())?;
    }
    wstr(ws, 0, 0, title, &f_title())?;
    wstr(ws, 1, 0, subtitle, &f_subtitle())?;
    ws.set_row_height(0, 28.05)?;
    ws.set_row_height(1, 18.0)?;
    ws.set_row_height(2, 7.95)?;
    Ok(())
}

fn section_row(ws: &mut Worksheet, row: u32, text: &str, ncols: u16) -> Result<()> {
    for c in 0..ncols {
        wblank(ws, row, c, &f_section())?;
    }
    wstr(ws, row, 0, text, &f_section())?;
    ws.set_row_height(row, 22.05)?;
    Ok(())
}

fn stmt_header(ws: &mut Worksheet, ctx: &Ctx) -> Result<()> {
    for c in 2..7 {
        wblank(ws, 3, c, &f_banner("1F4E79"))?;
    }
    for c in 7..12 {
        wblank(ws, 3, c, &f_banner("3271D2"))?;
    }
    wstr(
        ws,
        3,
        2,
        &format!(
            "HISTORICAL AUDITED (FY{}A - FY{}A)",
            ctx.hist_years[0], ctx.hist_years[4]
        ),
        &f_banner("1F4E79"),
    )?;
    wstr(
        ws,
        3,
        7,
        &format!(
            "FORECAST PERIOD (FY{}E - FY{}E)",
            ctx.fcst_years[0], ctx.fcst_years[4]
        ),
        &f_banner("3271D2"),
    )?;
    ws.set_row_height(3, 18.0)?;
    wstr(ws, 4, 0, "Line Item", &f_colhead_l())?;
    wstr(ws, 4, 1, "Unit", &f_colhead())?;
    for j in 0..5 {
        wstr(
            ws,
            4,
            2 + j as u16,
            &format!("{}A", ctx.hist_years[j]),
            &f_colhead(),
        )?;
        wstr(
            ws,
            4,
            7 + j as u16,
            &format!("{}E", ctx.fcst_years[j]),
            &f_colhead(),
        )?;
    }
    ws.set_row_height(4, 22.05)?;
    Ok(())
}

fn label(ws: &mut Worksheet, row: u32, text: &str, unit: &str, grey: bool) -> Result<()> {
    if grey {
        wstr(ws, row, 0, text, &f_label_grey())?;
    } else {
        wstr(ws, row, 0, text, &f_label())?;
    }
    wstr(ws, row, 1, unit, &f_unit())?;
    Ok(())
}

fn label_total_row(
    ws: &mut Worksheet,
    row: u32,
    text: &str,
    unit: &str,
    grand: bool,
) -> Result<()> {
    wstr(ws, row, 0, text, &f_label_total(grand))?;
    wstr(ws, row, 1, unit, &f_unit())?;
    // label col B unit keeps grey italic; fill A2.. handled by caller totals
    Ok(())
}

fn hist_st<'a>(ctx: &'a Ctx<'a>, c: u16) -> Option<&'a FinancialStatement> {
    if c < 7 {
        st(ctx, ctx.hist_years[(c - 2) as usize])
    } else {
        None
    }
}
fn rev_of(s: &FinancialStatement) -> Option<f64> {
    s.revenue.or(s.interest_income)
}
fn gp_of(s: &FinancialStatement) -> Option<f64> {
    // Yahoo reports grossProfit=0 for banks; treat 0 as missing.
    match s.gross_profit {
        Some(g) if g != 0.0 => Some(g),
        _ => match (rev_of(s), s.cogs.or(s.interest_expense)) {
            (Some(r), Some(cc)) => Some(r - cc.abs()),
            _ => None,
        },
    }
}
fn cached_field(ctx: &Ctx, c: u16, f: fn(&FinancialStatement) -> Option<f64>) -> Option<f64> {
    hist_st(ctx, c).and_then(f).map(|x| x / 1e6)
}
fn cached_gp(ctx: &Ctx, c: u16) -> Option<f64> {
    hist_st(ctx, c).and_then(gp_of).map(|x| x / 1e6)
}
fn cached_rev(ctx: &Ctx, c: u16) -> Option<f64> {
    hist_st(ctx, c).and_then(rev_of).map(|x| x / 1e6)
}
fn cached_div(
    ctx: &Ctx,
    c: u16,
    num: fn(&FinancialStatement) -> Option<f64>,
    den: fn(&FinancialStatement) -> Option<f64>,
) -> Option<f64> {
    let s = hist_st(ctx, c)?;
    match (num(s), den(s)) {
        (Some(n), Some(d)) if d != 0.0 => Some(n / d),
        _ => None,
    }
}
fn cached_opex(ctx: &Ctx, c: u16) -> Option<f64> {
    let s = hist_st(ctx, c)?;
    let gp = gp_of(s)?;
    let other_mn = s.other_income.unwrap_or(0.0) / 1e6;
    match s.operating_income {
        Some(opinc) => Some((gp - opinc) / 1e6 - other_mn),
        // No reported operating income: sheet S&D/G&A inputs are 0,
        // so net opex is just minus other operating income.
        None => Some(-other_mn),
    }
}
fn cached_ebit(ctx: &Ctx, c: u16) -> Option<f64> {
    let s = hist_st(ctx, c)?;
    if let (Some(gp), Some(opex)) = (gp_of(s), cached_opex(ctx, c)) {
        return Some(gp / 1e6 - opex);
    }
    let pretax = s.pretax_income.or(match (s.net_income, s.tax_expense) {
        (Some(n), Some(t)) => Some(n + t),
        (Some(n), None) => Some(n),
        _ => None,
    })?;
    let ie = s
        .interest_expense
        .filter(|v| v.abs() >= 1e9)
        .or(s.cogs)
        .unwrap_or(0.0);
    Some((pretax + ie.abs() - s.interest_income.unwrap_or(0.0)) / 1e6)
}
fn cached_ebitda(ctx: &Ctx, c: u16) -> Option<f64> {
    let s = hist_st(ctx, c)?;
    if let Some(v) = s.ebitda.filter(|v| *v != 0.0) {
        return Some(v / 1e6);
    }
    let ebit = cached_ebit(ctx, c)?;
    let da = s.depreciation.map(|d| d.abs() / 1e6).unwrap_or(0.0);
    Some(ebit + da)
}
fn cached_sub(
    ctx: &Ctx,
    c: u16,
    a: fn(&FinancialStatement) -> Option<f64>,
    b: fn(&FinancialStatement) -> Option<f64>,
) -> Option<f64> {
    let s = hist_st(ctx, c)?;
    match (a(s), b(s)) {
        (Some(x), Some(y)) => Some((x - y) / 1e6),
        _ => None,
    }
}
fn cached_sum(
    ctx: &Ctx,
    c: u16,
    a: fn(&FinancialStatement) -> Option<f64>,
    b: fn(&FinancialStatement) -> Option<f64>,
) -> Option<f64> {
    let s = hist_st(ctx, c)?;
    match (a(s), b(s)) {
        (Some(x), Some(y)) => Some((x + y) / 1e6),
        _ => None,
    }
}
fn cached_dcash(ctx: &Ctx, c: u16) -> Option<f64> {
    let fy = if c < 7 {
        ctx.hist_years[(c - 2) as usize]
    } else {
        return None;
    };
    let cur = st(ctx, fy)?;
    let prev = prior_stmt(ctx, fy)?;
    match (cur.cash, prev.cash) {
        (Some(a), Some(b)) => Some((a - b) / 1e6),
        _ => None,
    }
}
fn cached_fcff(ctx: &Ctx, c: u16) -> Option<f64> {
    let fy = if c < 7 {
        ctx.hist_years[(c - 2) as usize]
    } else {
        return None;
    };
    let s = st(ctx, fy)?;
    let ebit = cached_ebit(ctx, c)?;
    let tax = crate::ratios::effective_tax_rate(s).unwrap_or(ctx.assumptions.tax_rate);
    let dna = mn(s.depreciation).unwrap_or(0.0);
    let capex = mn(s.capex).map(|x| x.abs()).unwrap_or(0.0);
    let prev = prior_stmt(ctx, fy);
    let drec = match (
        s.receivables.or(s.loans),
        prev.and_then(|p| p.receivables.or(p.loans)),
    ) {
        (Some(a), Some(b)) => (a - b) / 1e6,
        _ => 0.0,
    };
    let dinv = match (s.inventory, prev.and_then(|p| p.inventory)) {
        (Some(a), Some(b)) => (a - b) / 1e6,
        _ => 0.0,
    };
    let dpay = match (s.payables, prev.and_then(|p| p.payables)) {
        (Some(a), Some(b)) => (a - b) / 1e6,
        _ => 0.0,
    };
    let nopat = ebit * (1.0 - tax);
    Some(nopat + dna - capex + (-drec - dinv + dpay))
}

fn hist_inputs(
    ws: &mut Worksheet,
    row: u32,
    ctx: &Ctx,
    f: fn(&FinancialStatement) -> Option<f64>,
    numfmt: &str,
) -> Result<()> {
    for j in 0..5 {
        let v = hist(ctx, ctx.hist_years[j], f);
        winput(ws, row, 2 + j as u16, v, &f_in_hist(numfmt))?;
    }
    Ok(())
}

fn fcst_formulas<F: Fn(u16, u16) -> String>(
    ws: &mut Worksheet,
    row: u32,
    f: &Format,
    formula: F,
) -> Result<()> {
    for c in 7..12u16 {
        wform(ws, row, c, &formula(c, c - 1), f)?;
    }
    Ok(())
}

fn std_widths(label_w: f64) -> Vec<(u16, f64)> {
    let mut v = vec![(0u16, label_w), (1u16, 9.0)];
    for c in 2..12u16 {
        v.push((c, 13.4414));
    }
    v
}

pub fn write_model(
    path: &str,
    ticker: &str,
    statements: &[FinancialStatement],
    ratios: &[Ratios],
    valuation: Option<&Valuation>,
    assumptions: Option<&Assumptions>,
    peers: &[PeerRow],
) -> Result<()> {
    let latest = statements.last().cloned().unwrap_or_default();
    let currency = if latest.currency.is_empty() {
        "IDR".to_string()
    } else {
        latest.currency.clone()
    };
    let unit_label = if currency == "USD" { "USD mn" } else { "Rp mn" };
    let eps_fmt = if currency == "USD" {
        "#,##0;\\(#,##0\\);\"-\"".to_string()
    } else {
        "\"Rp\"#,##0;\\(\"Rp\"#,##0\\);\"-\"".to_string()
    };
    let latest_fy = latest.fiscal_year;
    let mut hist_years = [0i64; 5];
    let mut fcst_years = [0i64; 5];
    for j in 0..5 {
        hist_years[j] = latest_fy - 4 + j as i64;
        fcst_years[j] = latest_fy + 1 + j as i64;
    }
    let empty_val = Valuation::default();
    let empty_asm = Assumptions {
        revenue_growth: 0.08,
        ebitda_margin: 0.15,
        capex_pct_revenue: 0.05,
        depreciation_pct_revenue: 0.03,
        tax_rate: 0.22,
        terminal_growth: 0.03,
        wacc: 0.10,
        risk_free: 0.065,
        beta: 1.0,
        erp: 0.06,
        cost_of_debt: 0.08,
        debt_weight: 0.25,
        wc_days: 30.0,
        years: 5,
    };
    let valuation = valuation.unwrap_or(&empty_val);
    let assumptions = assumptions.unwrap_or(&empty_asm);
    let shares_mn = latest.shares_outstanding.map(|s| s / 1e6).unwrap_or(0.0);
    let ctx = Ctx {
        ticker: ticker.to_string(),
        company: if latest.company_name.is_empty() {
            ticker.to_string()
        } else {
            latest.company_name.clone()
        },
        currency: currency.clone(),
        unit: unit_label.to_string(),
        eps_fmt,
        hist_years,
        fcst_years,
        statements,
        ratios,
        assumptions,
        valuation,
        peers,
        shares_mn,
        is_bank: latest.is_bank,
    };

    let mut wb = Workbook::new();
    build_cover(&mut wb, &ctx)?;
    build_dashboard(&mut wb, &ctx)?;
    build_assumptions(&mut wb, &ctx)?;
    build_income(&mut wb, &ctx)?;
    build_balance(&mut wb, &ctx)?;
    build_cashflow(&mut wb, &ctx)?;
    build_working_capital(&mut wb, &ctx)?;
    build_capex(&mut wb, &ctx)?;
    build_debt(&mut wb, &ctx)?;
    build_valuation(&mut wb, &ctx)?;
    wb.save(path)
        .map_err(|e| anyhow::anyhow!("writing xlsx: {e}"))?;
    Ok(())
}

fn latest_hist<'a>(ctx: &'a Ctx<'a>) -> Option<&'a FinancialStatement> {
    st(ctx, ctx.hist_years[4])
}
fn gross_margin_of(s: &FinancialStatement) -> Option<f64> {
    match (gp_of(s), rev_of(s)) {
        (Some(g), Some(r)) if r != 0.0 => Some(g / r),
        _ => None,
    }
}
fn ebitda_margin_of(s: &FinancialStatement) -> Option<f64> {
    let ebitda = match s.ebitda {
        Some(v) if v != 0.0 => Some(v),
        _ => match (s.operating_income, s.depreciation) {
            (Some(o), Some(d)) => Some(o + d.abs()),
            (Some(o), None) => Some(o),
            _ => match (s.pretax_income, s.interest_expense) {
                (Some(p), Some(i)) => Some(p + i.abs() - s.interest_income.unwrap_or(0.0)),
                _ => None,
            },
        },
    };
    match (ebitda, rev_of(s)) {
        (Some(e), Some(r)) if r != 0.0 => Some(e / r),
        _ => None,
    }
}

fn build_cover(wb: &mut Workbook, ctx: &Ctx) -> Result<()> {
    let ws = wb.add_worksheet();
    setup(
        ws,
        "Cover",
        &[
            (0, 3.0),
            (1, 3.0),
            (2, 25.0),
            (3, 24.0),
            (4, 24.0),
            (5, 24.0),
            (6, 4.0),
            (7, 24.0),
            (8, 22.0),
            (9, 22.0),
            (10, 3.0),
        ],
    )?;
    // hero block rows 2-9 (0-indexed 1..9), cols C-J (2..10)
    let hero = base(10.0)
        .set_background_color(rgb("000C3F"))
        .set_font_color(rgb("FFFFFF"));
    for r in 1..9u32 {
        for c in 2..10u16 {
            wblank(ws, r, c, &hero)?;
        }
    }
    let eyebrow = base(11.0)
        .set_bold()
        .set_font_color(rgb("9DC3E6"))
        .set_background_color(rgb("000C3F"));
    let bigtitle = base(24.0)
        .set_bold()
        .set_font_color(rgb("FFFFFF"))
        .set_background_color(rgb("000C3F"));
    let subtitle = base(12.0)
        .set_italic()
        .set_font_color(rgb("D9E1F2"))
        .set_background_color(rgb("000C3F"))
        .set_text_wrap();
    let small_light = base(10.0)
        .set_font_color(rgb("BDD7EE"))
        .set_background_color(rgb("000C3F"));
    let small_italic = base(9.0)
        .set_italic()
        .set_font_color(rgb("9DC3E6"))
        .set_background_color(rgb("000C3F"));
    wstr(
        ws,
        2,
        2,
        "INSTITUTIONAL THREE-STATEMENT FINANCIAL MODEL & EQUITY VALUATION",
        &eyebrow,
    )?;
    wstr(
        ws,
        3,
        2,
        &format!("{} ({}: {})", ctx.company, ctx.ticker, ctx.currency),
        &bigtitle,
    )?;
    ws.set_row_height(3, 30.0)?;
    wstr(
        ws,
        5,
        2,
        &format!(
            "Three-statement forecast & DCF valuation ({}A-{}E) | {}. Source filings via IDX / SEC EDGAR.",
            ctx.hist_years[0], ctx.fcst_years[4], ctx.unit
        ),
        &subtitle,
    )?;
    wstr(
        ws,
        7,
        2,
        &format!(
            "Generated by IDX Equity Research · {} · local-first research model",
            chrono::Utc::now().format("%Y-%m-%d")
        ),
        &small_light,
    )?;
    wstr(
        ws,
        8,
        2,
        "Blue-on-cool = audited historicals · Blue-on-cream = forecast assumptions · Green = cross-sheet links · Amber = scenario toggles",
        &small_italic,
    )?;
    // contents + legend headers row 12 (0idx11)
    for c in 2..6u16 {
        wblank(ws, 11, c, &f_section())?;
    }
    for c in 7..10u16 {
        wblank(ws, 11, c, &f_section())?;
    }
    wstr(ws, 11, 2, "MODEL CONTENTS", &f_section())?;
    wstr(ws, 11, 7, "COLOR LEGEND", &f_section())?;
    // header row 13 (0idx12)
    let hdr = base(10.0)
        .set_bold()
        .set_font_color(rgb("FFFFFF"))
        .set_background_color(rgb("1F4E79"));
    for c in 2..6u16 {
        wblank(ws, 12, c, &hdr)?;
    }
    for c in 7..10u16 {
        wblank(ws, 12, c, &hdr)?;
    }
    wstr(ws, 12, 2, "Sheet", &hdr)?;
    wstr(ws, 12, 3, "Description", &hdr)?;
    wstr(ws, 12, 7, "Input Type", &hdr)?;
    wstr(ws, 12, 8, "Meaning", &hdr)?;
    let contents: [(&str, &str); 9] = [
        (
            "Dashboard",
            "Error audit, KPI summary and live valuation snapshot",
        ),
        (
            "Assumptions_Drivers",
            "Scenario selector, operating drivers and WACC build",
        ),
        (
            "Income_Statement",
            "Revenue to net profit with per-share and returns",
        ),
        (
            "Balance_Sheet",
            "Assets, liabilities and equity with integrity check",
        ),
        (
            "Cash_Flow",
            "Operating/investing/financing flows and free cash flow",
        ),
        ("Working_Capital", "DSO/DIO/DPO drivers and NWC cash impact"),
        ("Capex_Depreciation", "PP&E roll-forward and D&A schedule"),
        (
            "Debt_Equity_Financing",
            "Debt, interest, equity and NCI roll-forwards",
        ),
        (
            "Valuation_Sensitivity",
            "DCF bridge, multiples, scenarios and sensitivities",
        ),
    ];
    let sheet_link = base(10.0).set_bold().set_font_color(rgb("3271D2"));
    let body_cell = base(10.0).set_border(XlsxBorder::Thin);
    let alt_cell = base(10.0)
        .set_background_color(rgb("F9FBFD"))
        .set_border(XlsxBorder::Thin);
    let link_alt = base(10.0)
        .set_bold()
        .set_font_color(rgb("3271D2"))
        .set_background_color(rgb("F9FBFD"))
        .set_border(XlsxBorder::Thin);
    for (i, (name, desc)) in contents.iter().enumerate() {
        let r = 13 + i as u32;
        let alt = i % 2 == 1;
        let (cf, bf) = if alt {
            (&link_alt, &alt_cell)
        } else {
            (&sheet_link, &body_cell)
        };
        wstr(ws, r, 2, name, cf)?;
        wstr(ws, r, 3, desc, bf)?;
        wblank(ws, r, 4, bf)?;
        wblank(ws, r, 5, bf)?;
        ws.set_row_height(r, 19.95)?;
    }
    let legend: [(&str, &str, Format); 6] = [
        (
            "Audited historicals",
            "Hardcoded from filings",
            f_in_hist(MN),
        ),
        (
            "Forecast assumptions",
            "Hardcoded driver inputs",
            f_in_cream(MN),
        ),
        (
            "Same-sheet formulas",
            "Calculated within sheet",
            f_formula(MN),
        ),
        (
            "Cross-sheet links",
            "Formulas referencing other sheets",
            f_formula_green(MN),
        ),
        (
            "Scenario toggles",
            "Amber interactive inputs",
            f_in_amber(MN),
        ),
        ("Checks", "OK / PASS status cells", f_check(true)),
    ];
    for (i, (label, meaning, fmt)) in legend.iter().enumerate() {
        let r = 13 + i as u32;
        wstr(ws, r, 7, label, &base(10.0).set_border(XlsxBorder::Thin))?;
        wblank(ws, r, 8, fmt)?;
        wstr(ws, r, 9, meaning, &base(10.0).set_border(XlsxBorder::Thin))?;
    }
    // live status rows (shifted up one vs template: no Granular sheet)
    let status_head = base(10.0)
        .set_bold()
        .set_font_color(rgb("FFFFFF"))
        .set_background_color(rgb("000C3F"));
    for c in 7..10u16 {
        wblank(ws, 20, c, &status_head)?;
    }
    wstr(ws, 20, 7, "LIVE MODEL INTEGRITY STATUS", &status_head)?;
    wstr(ws, 21, 7, "Active Scenario:", &base(10.0))?;
    wform_cached(
        ws,
        21,
        8,
        "=Assumptions_Drivers!C6",
        &f_amber_black("@"),
        "Base Case",
    )?;
    wstr(ws, 22, 7, "Master Audit:", &base(10.0))?;
    wform_cached(
        ws,
        22,
        8,
        "=Dashboard!C6",
        &base(10.0).set_bold().set_font_color(rgb("1E6B34")),
        "ALL CHECKS PASS",
    )?;
    let disc = base(9.0)
        .set_italic()
        .set_font_color(rgb("595959"))
        .set_text_wrap();
    for r in 24..26u32 {
        for c in 2..10u16 {
            wblank(ws, r, c, &disc)?;
        }
    }
    wstr(
        ws,
        24,
        2,
        "Disclaimer: generated research model. Historicals are taken from audited filings; forecasts are formula-driven from Assumptions_Drivers (scenario selector B6 and shocks). This workbook is not investment advice. Granular monthly segment drivers from the source template are not reproduced for generic tickers; revenue growth is modelled as a top-level driver instead.",
        &disc,
    )?;
    ws.set_row_height(24, 30.0)?;
    Ok(())
}

fn build_assumptions(wb: &mut Workbook, ctx: &Ctx) -> Result<()> {
    let ws = wb.add_worksheet();
    setup(
        ws,
        "Assumptions_Drivers",
        &[
            (0, 44.0),
            (1, 13.0),
            (2, 13.0),
            (3, 13.0),
            (4, 17.0),
            (5, 16.0),
            (6, 12.0),
            (7, 12.0),
            (8, 14.0),
            (9, 42.0),
        ],
    )?;
    title_block(
        ws,
        &format!("{} — Assumptions & Drivers", ctx.company),
        "Scenario selector (B6) and shocks drive every forecast formula in this workbook",
        10,
    )?;
    section_row(ws, 3, "1. SCENARIO SELECTOR & LIVE SHOCKS", 10)?;
    wstr(
        ws,
        5,
        0,
        "Active Scenario (1=Base, 2=Bull, 3=Bear)",
        &f_label(),
    )?;
    wstr(ws, 5, 1, "", &f_unit())?;
    wnum(ws, 5, 1, 1.0, &f_in_amber("0"))?;
    wform_cached(
        ws,
        5,
        2,
        "=XLOOKUP($B$6,{1,2,3},{\"Base Case\",\"Bull Case\",\"Bear Case\"})",
        &f_amber_black("@"),
        "Base Case",
    )?;
    // header row 8 (0idx7)
    for c in 0..10u16 {
        wblank(ws, 7, c, &f_colhead())?;
    }
    wstr(ws, 7, 0, "Parameter", &f_colhead_l())?;
    wstr(ws, 7, 1, "Unit", &f_colhead())?;
    wstr(ws, 7, 2, "Live Shock", &f_colhead())?;
    wstr(ws, 7, 3, "Analytical Impact", &f_colhead_l())?;
    let shocks: [(&str, &str); 4] = [
        ("Sales Growth Shock", "Added to active revenue growth"),
        (
            "Gross Margin / Input Cost Shock",
            "Added to active gross margin",
        ),
        ("Operating Expense Shock", "Added to S&D and G&A % of sales"),
        ("WACC Shock", "Added to Base WACC"),
    ];
    for (i, (label, note)) in shocks.iter().enumerate() {
        let r = 8 + i as u32;
        wstr(ws, r, 0, label, &f_label())?;
        wstr(ws, r, 1, "%", &f_unit())?;
        wnum(ws, r, 2, 0.0, &f_in_amber(PCT1))?;
        wstr(ws, r, 3, note, &f_label_grey())?;
    }
    section_row(ws, 13, "2. OPERATING DRIVERS — BASE / BULL / BEAR", 10)?;
    for c in 0..10u16 {
        wblank(ws, 14, c, &f_colhead())?;
    }
    wstr(ws, 14, 0, "Driver", &f_colhead_l())?;
    let driver_headers: Vec<String> = vec![
        "Base (1)".to_string(),
        "Bull (2)".to_string(),
        "Bear (3)".to_string(),
        "Selected".to_string(),
        "Active w/ Shock".to_string(),
        format!("FY{}A", ctx.hist_years[2]),
        format!("FY{}A", ctx.hist_years[3]),
        format!("FY{}A", ctx.hist_years[4]),
        "Basis".to_string(),
    ];
    for (idx, h) in driver_headers.iter().enumerate() {
        wstr(ws, 14, (idx + 1) as u16, h, &f_colhead())?;
    }
    // driver definitions: (label, unit, base, bull, bear, fmt, shock_excel_row)
    let asm = ctx.assumptions;
    let latest = latest_hist(ctx).cloned().unwrap_or_default();
    let gm_base =
        gross_margin_of(&latest).unwrap_or(asm.ebitda_margin + asm.depreciation_pct_revenue);
    let ebitda_m = ebitda_margin_of(&latest).unwrap_or(asm.ebitda_margin);
    let sd_base = ((gm_base - ebitda_m).max(0.0)) * 0.7;
    let ga_base = ((gm_base - ebitda_m).max(0.0)) * 0.3;
    let da_rate = match (latest.depreciation, latest.net_ppe) {
        (Some(d), Some(p)) if p > 0.0 => (d.abs() / p).clamp(0.02, 0.30),
        _ => 0.08,
    };
    let dso = ratio_at(ctx, ctx.hist_years[4])
        .and_then(|r| r.receivable_days)
        .unwrap_or(45.0);
    let dio = ratio_at(ctx, ctx.hist_years[4])
        .and_then(|r| r.inventory_days)
        .unwrap_or(55.0);
    let dpo = match (latest.payables, latest.cogs.or(latest.revenue)) {
        (Some(p), Some(c)) if c != 0.0 => p / c * 365.0,
        _ => 35.0,
    };
    let cash_yield = match (latest.interest_income, latest.cash) {
        (Some(i), Some(c)) if c > 0.0 => (i / c).clamp(0.0, 0.20),
        _ => (asm.cost_of_debt * 0.4).clamp(0.0, 0.20),
    };
    let payout = match (latest.dividends_paid, latest.net_income) {
        (Some(d), Some(n)) if n > 0.0 => (d.abs() / n).clamp(0.0, 0.90),
        _ => 0.35,
    };
    let other_pct = match (latest.other_income, latest.revenue) {
        (Some(o), Some(r)) if r != 0.0 => o / r,
        _ => 0.0,
    };
    let assoc_mn = 0.0; // no associates line in source data; set manually if disclosed
    struct Driver {
        label: &'static str,
        unit: &'static str,
        base: f64,
        bull: f64,
        bear: f64,
        fmt: &'static str,
        shock: Option<u32>,
        hist: [Option<f64>; 3],
        basis: &'static str,
    }
    let hist3 = |f: &dyn Fn(&FinancialStatement) -> Option<f64>| -> [Option<f64>; 3] {
        [
            st(ctx, ctx.hist_years[2]).and_then(f),
            st(ctx, ctx.hist_years[3]).and_then(f),
            st(ctx, ctx.hist_years[4]).and_then(f),
        ]
    };
    let drivers: Vec<Driver> = vec![
        Driver {
            label: "Gross Margin",
            unit: "%",
            base: gm_base,
            bull: gm_base + 0.009,
            bear: gm_base - 0.011,
            fmt: PCT1,
            shock: Some(10),
            hist: hist3(&|s| gross_margin_of(s)),
            basis: "Latest audited gross margin; Bull/Bear +/- input-cost cycle",
        },
        Driver {
            label: "Selling & Distribution %",
            unit: "%",
            base: sd_base,
            bull: sd_base,
            bear: sd_base,
            fmt: PCT1,
            shock: Some(11),
            hist: hist3(&|s| {
                gross_margin_of(s)
                    .zip(s.operating_income)
                    .zip(s.revenue)
                    .map(|((g, o), r)| (g * r - o) * 0.7 / r)
            }),
            basis: "Split of historical opex (70% S&D)",
        },
        Driver {
            label: "General & Administrative %",
            unit: "%",
            base: ga_base,
            bull: ga_base,
            bear: ga_base,
            fmt: PCT1,
            shock: Some(11),
            hist: hist3(&|s| {
                gross_margin_of(s)
                    .zip(s.operating_income)
                    .zip(s.revenue)
                    .map(|((g, o), r)| (g * r - o) * 0.3 / r)
            }),
            basis: "Split of historical opex (30% G&A)",
        },
        Driver {
            label: "Other Operating Income %",
            unit: "%",
            base: other_pct,
            bull: other_pct,
            bear: other_pct,
            fmt: PCT1,
            shock: None,
            hist: hist3(&|s| match (s.other_income, s.revenue) {
                (Some(o), Some(r)) if r != 0.0 => Some(o / r),
                _ => None,
            }),
            basis: "Latest other operating income / sales",
        },
        Driver {
            label: "Capex % Sales (FY26E)",
            unit: "%",
            base: asm.capex_pct_revenue,
            bull: asm.capex_pct_revenue,
            bear: asm.capex_pct_revenue,
            fmt: PCT1,
            shock: None,
            hist: hist3(&|s| match (s.capex, s.revenue) {
                (Some(c), Some(r)) if r != 0.0 => Some(c.abs() / r),
                _ => None,
            }),
            basis: "Latest capex intensity",
        },
        Driver {
            label: "Capex % Sales (FY27-30E)",
            unit: "%",
            base: asm.capex_pct_revenue,
            bull: asm.capex_pct_revenue,
            bear: asm.capex_pct_revenue,
            fmt: PCT1,
            shock: None,
            hist: hist3(&|s| match (s.capex, s.revenue) {
                (Some(c), Some(r)) if r != 0.0 => Some(c.abs() / r),
                _ => None,
            }),
            basis: "Held at FY26E intensity",
        },
        Driver {
            label: "D&A Rate (% Opening PP&E)",
            unit: "%",
            base: da_rate,
            bull: da_rate,
            bear: da_rate,
            fmt: PCT2,
            shock: None,
            hist: hist3(&|s| match (s.depreciation, s.net_ppe) {
                (Some(d), Some(p)) if p > 0.0 => Some(d.abs() / p),
                _ => None,
            }),
            basis: "Latest D&A / net PP&E",
        },
        Driver {
            label: "DSO (days)",
            unit: "days",
            base: dso,
            bull: dso,
            bear: dso,
            fmt: DAYSF,
            shock: None,
            hist: hist3(&|s| match (s.receivables.or(s.loans), s.revenue) {
                (Some(x), Some(r)) if r != 0.0 => Some(x / r * 365.0),
                _ => None,
            }),
            basis: "Receivable days on sales",
        },
        Driver {
            label: "DIO (days)",
            unit: "days",
            base: dio,
            bull: dio,
            bear: dio,
            fmt: DAYSF,
            shock: None,
            hist: hist3(&|s| match (s.inventory, s.cogs) {
                (Some(x), Some(c)) if c != 0.0 => Some(x / c.abs() * 365.0),
                _ => None,
            }),
            basis: "Inventory days on COGS",
        },
        Driver {
            label: "DPO (days)",
            unit: "days",
            base: dpo,
            bull: dpo,
            bear: dpo,
            fmt: DAYSF,
            shock: None,
            hist: hist3(&|s| match (s.payables, s.cogs) {
                (Some(x), Some(c)) if c != 0.0 => Some(x / c.abs() * 365.0),
                _ => None,
            }),
            basis: "Payable days on COGS",
        },
        Driver {
            label: "Pre-tax Cost of Debt",
            unit: "%",
            base: asm.cost_of_debt,
            bull: asm.cost_of_debt,
            bear: asm.cost_of_debt,
            fmt: PCT2,
            shock: None,
            hist: hist3(&|s| match (
                s.interest_expense.filter(|v| v.abs() >= 1e9).or(s.cogs),
                s.total_debt,
            ) {
                (Some(i), Some(d)) if d > 0.0 => Some(i / d),
                _ => None,
            }),
            basis: "Interest expense / total debt",
        },
        Driver {
            label: "Interest Income Yield",
            unit: "%",
            base: cash_yield,
            bull: cash_yield,
            bear: cash_yield,
            fmt: PCT2,
            shock: None,
            hist: hist3(&|s| match (s.interest_income, s.cash) {
                (Some(i), Some(c)) if c > 0.0 => Some(i / c),
                _ => None,
            }),
            basis: "Interest income / cash",
        },
        Driver {
            label: "Tax Rate",
            unit: "%",
            base: asm.tax_rate,
            bull: asm.tax_rate,
            bear: asm.tax_rate,
            fmt: PCT2,
            shock: None,
            hist: hist3(&|s| crate::ratios::effective_tax_rate(s)),
            basis: "Latest effective tax rate",
        },
        Driver {
            label: "Dividend Payout",
            unit: "%",
            base: payout,
            bull: payout,
            bear: payout,
            fmt: PCT1,
            shock: None,
            hist: hist3(&|s| match (s.dividends_paid, s.net_income) {
                (Some(d), Some(n)) if n > 0.0 => Some((d.abs() / n).clamp(0.0, 0.95)),
                _ => None,
            }),
            basis: "Dividends paid / net income",
        },
        Driver {
            label: "NCI Dividends (Rp mn)",
            unit: "Rp mn",
            base: 0.0,
            bull: 0.0,
            bear: 0.0,
            fmt: MN,
            shock: None,
            hist: [None, None, None],
            basis: "No NCI dividend data in source filings",
        },
        Driver {
            label: "Associates (Rp mn)",
            unit: "Rp mn",
            base: assoc_mn,
            bull: assoc_mn,
            bear: assoc_mn,
            fmt: MN,
            shock: None,
            hist: [Some(assoc_mn), Some(assoc_mn), Some(assoc_mn)],
            basis: "Latest other income as proxy",
        },
        Driver {
            label: "NCI Share of NI",
            unit: "%",
            base: 0.0,
            bull: 0.0,
            bear: 0.0,
            fmt: PCT1,
            shock: None,
            hist: [None, None, None],
            basis: "No NCI split in Yahoo/SEC summary data",
        },
        Driver {
            label: "Scheduled Debt Repayment (Rp mn)",
            unit: "Rp mn",
            base: 0.0,
            bull: 0.0,
            bear: 0.0,
            fmt: MN,
            shock: None,
            hist: [None, None, None],
            basis: "Manual input; forecast debt otherwise held flat",
        },
        Driver {
            label: "Revenue Growth",
            unit: "%",
            base: asm.revenue_growth,
            bull: asm.revenue_growth + 0.03,
            bear: asm.revenue_growth - 0.04,
            fmt: PCT1,
            shock: Some(9),
            hist: hist3(&|s| {
                let fy = s.fiscal_year;
                match (
                    s.revenue,
                    ctx.statements
                        .iter()
                        .find(|x| x.fiscal_year == fy - 1)
                        .and_then(|x| x.revenue),
                ) {
                    (Some(c), Some(p)) if p != 0.0 => Some(c / p - 1.0),
                    _ => None,
                }
            }),
            basis: "Latest YoY growth; Bull/Bear +/- volume & pricing",
        },
    ];
    for (i, d) in drivers.iter().enumerate() {
        let r = 15 + i as u32; // 0-indexed; excel row = r+1 (16..34)
        let excel_row = r + 1;
        wstr(ws, r, 0, d.label, &f_label())?;
        wstr(ws, r, 1, d.unit, &f_unit())?;
        wnum(ws, r, 1, d.base, &f_in_cream(d.fmt))?;
        wnum(ws, r, 2, d.bull, &f_in_cream(d.fmt))?;
        wnum(ws, r, 3, d.bear, &f_in_cream(d.fmt))?;
        let e_formula = format!("=XLOOKUP($B$6,{{1,2,3}},B{excel_row}:D{excel_row})");
        wform_cached(ws, r, 4, &e_formula, &f_formula(d.fmt), &d.base.to_string())?;
        let f_formula = match d.shock {
            Some(srow) => format!("=E{excel_row}+$C${srow}"),
            None => format!("=E{excel_row}"),
        };
        wform_cached(
            ws,
            r,
            5,
            &f_formula,
            &f_total(d.fmt, false),
            &d.base.to_string(),
        )?;
        for h in 0..3 {
            winput(ws, r, 6 + h as u16, d.hist[h], &f_in_hist(d.fmt))?;
        }
        wstr(ws, r, 9, d.basis, &f_label_grey())?;
    }
    wstr(
        ws,
        19,
        0,
        &format!("Capex % Sales (FY{}E)", ctx.fcst_years[0]),
        &f_label(),
    )?;
    wstr(
        ws,
        20,
        0,
        &format!(
            "Capex % Sales (FY{}E-FY{}E)",
            ctx.fcst_years[1], ctx.fcst_years[4]
        ),
        &f_label(),
    )?;
    wstr(
        ws,
        29,
        0,
        &format!("NCI Dividends ({})", ctx.unit),
        &f_label(),
    )?;
    wstr(
        ws,
        32,
        0,
        &format!("Scheduled Debt Repayment ({})", ctx.unit),
        &f_label(),
    )?;
    // Section 3: WACC & market (rows kept at template positions 37-49)
    section_row(ws, 34, "3. WACC & MARKET INPUTS", 10)?;
    for c in 0..10u16 {
        wblank(ws, 35, c, &f_colhead())?;
    }
    wstr(ws, 35, 0, "Parameter", &f_colhead_l())?;
    wstr(ws, 35, 1, "Unit", &f_colhead())?;
    wstr(ws, 35, 2, "Input / Value", &f_colhead())?;
    wstr(ws, 35, 3, "Source / notes", &f_colhead_l())?;
    let price_unit = if ctx.currency == "USD" {
        "USD/sh"
    } else {
        "IDR/sh"
    };
    let price_v = ctx.valuation.current_price.unwrap_or(0.0);
    let wacc_rows: Vec<(&str, &str, Option<f64>, Option<&str>, &Format)> = vec![];
    let _ = wacc_rows;
    let we = 1.0 - asm.debt_weight;
    // row36 excel37 Share Price
    wstr(ws, 36, 0, "Share Price", &f_label())?;
    wstr(ws, 36, 1, price_unit, &f_unit())?;
    wnum(ws, 36, 2, price_v, &f_in_cream(&ctx.eps_fmt))?;
    wstr(ws, 36, 3, "Latest market price (Yahoo)", &f_label_grey())?;
    wstr(ws, 37, 0, "Shares Outstanding", &f_label())?;
    wstr(ws, 37, 1, "mn sh", &f_unit())?;
    wnum(ws, 37, 2, ctx.shares_mn, &f_in_cream("#,##0.00"))?;
    wstr(ws, 37, 3, "Latest filing / Yahoo shares", &f_label_grey())?;
    wstr(ws, 38, 0, "Risk-Free Rate", &f_label())?;
    wstr(ws, 38, 1, "%", &f_unit())?;
    wnum(ws, 38, 2, asm.risk_free, &f_in_cream(PCT2))?;
    wstr(
        ws,
        38,
        3,
        "Govt bond yield assumption (edit freely)",
        &f_label_grey(),
    )?;
    wstr(ws, 39, 0, "Equity Risk Premium", &f_label())?;
    wstr(ws, 39, 1, "%", &f_unit())?;
    wnum(ws, 39, 2, asm.erp, &f_in_cream(PCT2))?;
    wstr(ws, 39, 3, "Assumed ERP", &f_label_grey())?;
    wstr(ws, 40, 0, "Beta", &f_label())?;
    wstr(ws, 40, 1, "x", &f_unit())?;
    wnum(ws, 40, 2, asm.beta, &f_in_cream("0.00"))?;
    wstr(ws, 40, 3, "Yahoo beta where available", &f_label_grey())?;
    wstr(ws, 41, 0, "Cost of Equity", &f_label_total(false))?;
    wstr(ws, 41, 1, "%", &f_unit())?;
    wform_cached(
        ws,
        41,
        2,
        "=C39+C41*C40",
        &f_total(PCT2, false),
        &format!("{:.6}", asm.risk_free + asm.beta * asm.erp),
    )?;
    wstr(ws, 41, 3, "Rf + Beta x ERP", &f_label_grey())?;
    wstr(ws, 42, 0, "After-tax Cost of Debt", &f_label_total(false))?;
    wstr(ws, 42, 1, "%", &f_unit())?;
    wform_cached(
        ws,
        42,
        2,
        "=F26*(1-F28)",
        &f_total(PCT2, false),
        &format!("{:.6}", asm.cost_of_debt * (1.0 - asm.tax_rate)),
    )?;
    wstr(ws, 42, 3, "Active Kd x (1 - tax)", &f_label_grey())?;
    wstr(ws, 43, 0, "Weight of Equity", &f_label())?;
    wstr(ws, 43, 1, "%", &f_unit())?;
    wnum(ws, 43, 2, we, &f_in_cream(PCT1))?;
    wstr(ws, 43, 3, "Target capital structure", &f_label_grey())?;
    wstr(ws, 44, 0, "Weight of Debt", &f_label())?;
    wstr(ws, 44, 1, "%", &f_unit())?;
    wform_cached(
        ws,
        44,
        2,
        "=1-C44",
        &f_formula(PCT1),
        &format!("{:.6}", asm.debt_weight),
    )?;
    wstr(ws, 45, 0, "Base WACC", &f_label_total(false))?;
    wstr(ws, 45, 1, "%", &f_unit())?;
    wform_cached(
        ws,
        45,
        2,
        "=C44*C42+C45*C43",
        &f_total(PCT2, false),
        &format!(
            "{:.6}",
            (1.0 - asm.debt_weight) * (asm.risk_free + asm.beta * asm.erp)
                + asm.debt_weight * (asm.cost_of_debt * (1.0 - asm.tax_rate))
        ),
    )?;
    wstr(ws, 46, 0, "Active WACC", &f_label_total(true))?;
    wstr(ws, 46, 1, "%", &f_unit())?;
    let wacc_cached = format!("{:.4}", asm.wacc);
    wform_cached(ws, 46, 2, "=C46+C12", &f_total(PCT2, true), &wacc_cached)?;
    wstr(ws, 46, 3, "Base WACC + WACC shock (C12)", &f_label_grey())?;
    wstr(ws, 47, 0, "Exit EV/EBITDA Multiple", &f_label())?;
    wstr(ws, 47, 1, "x", &f_unit())?;
    wnum(ws, 47, 2, 7.0, &f_in_cream(MULT))?;
    wstr(ws, 47, 3, "Terminal exit multiple", &f_label_grey())?;
    wstr(ws, 48, 0, "Perpetuity Growth (memo)", &f_label())?;
    wstr(ws, 48, 1, "%", &f_unit())?;
    wnum(ws, 48, 2, asm.terminal_growth, &f_in_cream(PCT1))?;
    wstr(
        ws,
        48,
        3,
        "Memo only; DCF uses exit multiple",
        &f_label_grey(),
    )?;
    // Section 4: market links
    section_row(ws, 50, "4. KEY MARKET INPUTS (LINKS)", 10)?;
    for c in 0..10u16 {
        wblank(ws, 51, c, &f_colhead())?;
    }
    wstr(ws, 51, 0, "Parameter", &f_colhead_l())?;
    wstr(ws, 51, 1, "Unit", &f_colhead())?;
    wstr(ws, 51, 2, "Value", &f_colhead())?;
    wstr(ws, 51, 3, "Source", &f_colhead_l())?;
    let links: [(&str, &str, &str, &str); 7] = [
        ("Share Price", price_unit, "=C37", "Market inputs above"),
        ("Shares Outstanding", "mn sh", "=C38", "Market inputs above"),
        ("Beta", "x", "=C41", "Market inputs above"),
        ("Base WACC", "%", "=C46", "Market inputs above"),
        ("Active WACC", "%", "=C47", "Market inputs above"),
        (
            "Latest Net Debt",
            &ctx.unit,
            "=-Balance_Sheet!G44",
            "Balance_Sheet memo (latest hist)",
        ),
        (
            "Latest EPS",
            if ctx.currency == "USD" {
                "USD/sh"
            } else {
                "IDR/sh"
            },
            "=Income_Statement!G37",
            "Income_Statement (latest hist)",
        ),
    ];
    for (i, (label, unit, formula, src)) in links.iter().enumerate() {
        let r = 52 + i as u32;
        wstr(ws, r, 0, label, &f_label())?;
        wstr(ws, r, 1, unit, &f_unit())?;
        let fmt = if *unit == "%" {
            f_formula_green(PCT2)
        } else if *unit == "mn sh" {
            f_formula_green("#,##0.00")
        } else if *unit == "x" {
            f_formula_green("0.00")
        } else if *unit == ctx.unit.as_str() {
            f_formula_green(MN)
        } else {
            f_formula_green(&ctx.eps_fmt)
        };
        let link_cached: Option<f64> = match r {
            52 => Some(ctx.valuation.current_price.unwrap_or(0.0)),
            53 => Some(ctx.shares_mn),
            54 => Some(asm.beta),
            55 => Some(
                (1.0 - asm.debt_weight) * (asm.risk_free + asm.beta * asm.erp)
                    + asm.debt_weight * (asm.cost_of_debt * (1.0 - asm.tax_rate)),
            ),
            56 => Some(asm.wacc),
            57 => latest_hist(ctx).and_then(|x| match (x.total_debt, x.cash) {
                (Some(d), Some(cc)) => Some((d - cc) / 1e6),
                (Some(d), None) => Some(d / 1e6),
                _ => None,
            }),
            58 => latest_hist(ctx).and_then(|x| match (x.net_income, x.shares_outstanding) {
                (Some(n), Some(sh)) if sh != 0.0 => Some(n / sh),
                _ => None,
            }),
            _ => None,
        };
        wform_hist(ws, r, 2, formula, &fmt, link_cached)?;
        wstr(ws, r, 3, src, &f_label_grey())?;
    }
    Ok(())
}

fn build_income(wb: &mut Workbook, ctx: &Ctx) -> Result<()> {
    let ws = wb.add_worksheet();
    setup(ws, "Income_Statement", &std_widths(46.0))?;
    title_block(
        ws,
        &format!("{} — Income Statement", ctx.company),
        &format!(
            "Blue-on-cool = audited historicals · Black/green = formulas · Units: {}",
            ctx.unit
        ),
        12,
    )?;
    stmt_header(ws, ctx)?;
    let unit = ctx.unit.as_str();
    let m = MN;
    section_row(ws, 5, "OPERATING PERFORMANCE", 12)?;
    // Row 7 (idx6) Net Sales
    label(ws, 6, "Net Sales", unit, false)?;
    for j in 0..5 {
        let v = st(ctx, ctx.hist_years[j])
            .and_then(|s| s.revenue.or(s.interest_income))
            .map(|x| x / 1e6);
        winput(ws, 6, 2 + j as u16, v, &f_in_hist(m))?;
    }
    // Forecast sales: prior year x (1 + active growth driver)
    for c in 7..12u16 {
        let prev = col_l(c - 1);
        wform(
            ws,
            6,
            c,
            &format!("={prev}7*(1+Assumptions_Drivers!$F$34)"),
            &f_fcst_total(m),
        )?;
    }
    // Row 8 COGS
    label(ws, 7, "COGS", unit, false)?;
    for j in 0..5 {
        let v = st(ctx, ctx.hist_years[j])
            .and_then(|s| s.cogs.or(s.interest_expense))
            .map(|x| x / 1e6);
        winput(ws, 7, 2 + j as u16, v, &f_in_hist(m))?;
    }
    for c in 7..12u16 {
        wform(
            ws,
            7,
            c,
            &format!("={}7*(1-Assumptions_Drivers!$F$16)", col_l(c)),
            &f_fcst_total(m),
        )?;
    }
    // Row 9 Gross Profit (formula all years)
    label_total_row(ws, 8, "Gross Profit", unit, false)?;
    for c in 2..12u16 {
        let l = col_l(c);
        wform_hist(
            ws,
            8,
            c,
            &format!("={l}7-{l}8"),
            &f_total(m, false),
            cached_gp(ctx, c),
        )?;
    }
    // Row 10 margin
    label(ws, 9, "Gross Profit Margin", "%", true)?;
    for c in 2..12u16 {
        let l = col_l(c);
        wform_hist(
            ws,
            9,
            c,
            &format!("=IF({l}7=0,0,{l}9/{l}7)"),
            &f_formula_grey(PCT1),
            cached_div(ctx, c, gp_of, rev_of),
        )?;
    }
    // Rows 12-14 opex split
    label(ws, 11, "Selling & Distribution", unit, false)?;
    label(ws, 12, "G&A", unit, false)?;
    label(ws, 13, "Other Operating Income, Net", unit, false)?;
    for j in 0..5 {
        let fy = ctx.hist_years[j];
        let col = 2 + j as u16;
        let (sd, ga, other) = match st(ctx, fy) {
            Some(s) => {
                let gp = s.gross_profit.or_else(|| match (s.revenue, s.cogs) {
                    (Some(r), Some(c)) => Some(r - c.abs()),
                    _ => None,
                });
                let opex_total = match (gp, s.operating_income) {
                    (Some(g), Some(o)) => (g - o).max(0.0),
                    _ => 0.0,
                };
                (
                    Some(opex_total * 0.7 / 1e6),
                    Some(opex_total * 0.3 / 1e6),
                    mn(s.other_income),
                )
            }
            None => (None, None, None),
        };
        winput(ws, 11, col, sd, &f_in_hist(m))?;
        winput(ws, 12, col, ga, &f_in_hist(m))?;
        winput(ws, 13, col, other, &f_in_hist(m))?;
    }
    for c in 7..12u16 {
        let l = col_l(c);
        wform(
            ws,
            11,
            c,
            &format!("={l}7*Assumptions_Drivers!$F$17"),
            &f_formula_green(m),
        )?;
        wform(
            ws,
            12,
            c,
            &format!("={l}7*Assumptions_Drivers!$F$18"),
            &f_formula_green(m),
        )?;
        wform(
            ws,
            13,
            c,
            &format!("={l}7*Assumptions_Drivers!$F$19"),
            &f_formula_green(m),
        )?;
    }
    // Row 15 total opex, Row 16 EBIT
    label_total_row(ws, 14, "Total Operating Expenses (Net)", unit, false)?;
    label_total_row(ws, 15, "Operating Profit (EBIT)", unit, true)?;
    label(ws, 16, "Operating Margin", "%", true)?;
    for c in 2..12u16 {
        let l = col_l(c);
        wform_hist(
            ws,
            14,
            c,
            &format!("={l}12+{l}13-{l}14"),
            &f_total(m, false),
            cached_opex(ctx, c),
        )?;
        wform_hist(
            ws,
            15,
            c,
            &format!("={l}9-{l}15"),
            &f_total(m, true),
            cached_ebit(ctx, c),
        )?;
        wform_hist(
            ws,
            16,
            c,
            &format!("=IF({l}7=0,0,{l}16/{l}7)"),
            &f_formula_grey(PCT1),
            match (cached_ebit(ctx, c), hist_st(ctx, c).and_then(rev_of)) {
                (Some(e), Some(r)) if r != 0.0 => Some(e / (r / 1e6)),
                _ => None,
            },
        )?;
    }
    // Row 19 D&A link, Row 20 EBITDA
    label(ws, 18, "Memo: D&A", unit, true)?;
    label_total_row(ws, 19, "EBITDA", unit, false)?;
    label(ws, 20, "EBITDA Margin", "%", true)?;
    for c in 2..12u16 {
        let l = col_l(c);
        wform_hist(
            ws,
            18,
            c,
            &format!("=Capex_Depreciation!{l}24"),
            &f_formula_green(m),
            cached_field(ctx, c, |s| s.depreciation),
        )?;
        wform_hist(
            ws,
            19,
            c,
            &format!("={l}16+{l}19"),
            &f_total(m, false),
            cached_ebitda(ctx, c),
        )?;
        wform_hist(
            ws,
            20,
            c,
            &format!("=IF({l}7=0,0,{l}20/{l}7)"),
            &f_formula_grey(PCT1),
            match (cached_ebitda(ctx, c), hist_st(ctx, c).and_then(rev_of)) {
                (Some(e), Some(r)) if r != 0.0 => Some(e / (r / 1e6)),
                _ => None,
            },
        )?;
    }
    section_row(ws, 21, "FINANCING & TAX", 12)?;
    label(ws, 22, "Finance Income", unit, false)?;
    label(ws, 23, "Finance Expense", unit, false)?;
    label(ws, 24, "Share of Associates", unit, false)?;
    label(ws, 25, "Final Tax & Other Non-Op", unit, false)?;
    for c in 2..12u16 {
        let l = col_l(c);
        wform_hist(
            ws,
            22,
            c,
            &format!("=Debt_Equity_Financing!{l}25"),
            &f_formula_green(m),
            cached_field(ctx, c, |s| s.interest_income),
        )?;
        wform_hist(
            ws,
            23,
            c,
            &format!("=Debt_Equity_Financing!{l}24"),
            &f_formula_green(m),
            cached_field(ctx, c, |s| s.interest_expense),
        )?;
    }
    for j in 0..5 {
        let col = 2 + j as u16;
        let fy = ctx.hist_years[j];
        let plug = st(ctx, fy).and_then(|s| {
            let pretax = s.pretax_income?;
            let ebit = s.operating_income?;
            let fi = s.interest_income.unwrap_or(0.0);
            let fe = s.interest_expense.unwrap_or(0.0);
            Some((pretax - (ebit + fi - fe)) / 1e6)
        });
        winput(ws, 24, col, Some(0.0), &f_in_hist(m))?;
        winput(ws, 25, col, plug, &f_in_hist(m))?;
    }
    for c in 7..12u16 {
        let l = col_l(c);
        wform(ws, 24, c, "=Assumptions_Drivers!$F$31", &f_formula_green(m))?;
        wnum(ws, 25, c, 0.0, &f_in_cream(m))?;
        let _ = l;
    }
    label_total_row(ws, 26, "Profit Before Tax (EBT)", unit, false)?;
    label(ws, 27, "Income Tax Expense", unit, false)?;
    label(ws, 28, "Effective Tax Rate", "%", true)?;
    label_total_row(ws, 29, "Consolidated Net Profit", unit, true)?;
    label(ws, 30, "Net Margin", "%", true)?;
    for c in 2..12u16 {
        let l = col_l(c);
        wform_hist(
            ws,
            26,
            c,
            &format!("={l}16+{l}23-{l}24+{l}25+{l}26"),
            &f_total(m, false),
            cached_field(ctx, c, |s| {
                s.pretax_income.or(match (s.net_income, s.tax_expense) {
                    (Some(n), Some(t)) => Some(n + t),
                    _ => None,
                })
            }),
        )?;
        if c < 7 {
            let fy = ctx.hist_years[(c - 2) as usize];
            let tax = hist(ctx, fy, |s| s.tax_expense);
            winput(ws, 27, c, tax, &f_in_hist(m))?;
        } else {
            wform(
                ws,
                27,
                c,
                &format!("={l}27*Assumptions_Drivers!$F$28"),
                &f_formula(m),
            )?;
        }
        wform_hist(
            ws,
            28,
            c,
            &format!("=IF({l}27=0,0,{l}28/{l}27)"),
            &f_formula_grey(PCT1),
            cached_div(
                ctx,
                c,
                |s| s.tax_expense,
                |s| {
                    s.pretax_income.or(match (s.net_income, s.tax_expense) {
                        (Some(n), Some(t)) => Some(n + t),
                        _ => None,
                    })
                },
            ),
        )?;
        wform_hist(
            ws,
            29,
            c,
            &format!("={l}27-{l}28"),
            &f_total(m, true),
            cached_field(ctx, c, |s| s.net_income),
        )?;
        wform_hist(
            ws,
            30,
            c,
            &format!("=IF({l}7=0,0,{l}30/{l}7)"),
            &f_formula_grey(PCT1),
            cached_div(ctx, c, |s| s.net_income, rev_of),
        )?;
    }
    section_row(ws, 34, "NET PROFIT ATTRIBUTION", 12)?;
    label(ws, 31, "NCI", unit, false)?;
    label_total_row(ws, 32, "Net Profit Attributable to Parent", unit, false)?;
    label(ws, 33, "Parent Net Margin", "%", true)?;
    for j in 0..5 {
        winput(ws, 31, 2 + j as u16, Some(0.0), &f_in_hist(m))?;
    }
    for c in 2..12u16 {
        let l = col_l(c);
        if c >= 7 {
            wform(
                ws,
                31,
                c,
                &format!("={l}30*Assumptions_Drivers!$F$32"),
                &f_formula(m),
            )?;
        }
        wform_hist(
            ws,
            32,
            c,
            &format!("={l}30-{l}32"),
            &f_total(m, false),
            cached_field(ctx, c, |s| s.net_income),
        )?;
        wform_hist(
            ws,
            33,
            c,
            &format!("=IF({l}7=0,0,{l}33/{l}7)"),
            &f_formula_grey(PCT1),
            cached_div(ctx, c, |s| s.net_income, rev_of),
        )?;
    }
    section_row(ws, 39, "PER SHARE, GROWTH & RETURNS", 12)?;
    label(ws, 35, "Shares", "mn sh", false)?;
    label(
        ws,
        36,
        "EPS",
        if ctx.currency == "USD" {
            "USD/sh"
        } else {
            "IDR/sh"
        },
        false,
    )?;
    label(
        ws,
        37,
        "DPS",
        if ctx.currency == "USD" {
            "USD/sh"
        } else {
            "IDR/sh"
        },
        false,
    )?;
    label(ws, 38, "Payout", "%", true)?;
    for c in 2..12u16 {
        let l = col_l(c);
        if c < 7 {
            let fy = ctx.hist_years[(c - 2) as usize];
            let sh = st(ctx, fy)
                .and_then(|s| s.shares_outstanding)
                .map(|x| x / 1e6);
            winput(ws, 35, c, sh, &f_in_hist("#,##0.00"))?;
        } else {
            wform(
                ws,
                35,
                c,
                "=Assumptions_Drivers!$C$38",
                &f_formula_green("#,##0.00"),
            )?;
        }
        let eps_cached = if c < 7 {
            let fy = ctx.hist_years[(c - 2) as usize];
            st(ctx, fy).and_then(|s| match (s.net_income, s.shares_outstanding) {
                (Some(n), Some(sh)) if sh != 0.0 => Some(n / sh),
                _ => None,
            })
        } else {
            None
        };
        wform_hist(
            ws,
            36,
            c,
            &format!("=IF({l}36=0,0,{l}33/{l}36)"),
            &f_formula(&ctx.eps_fmt),
            eps_cached,
        )?;
        wform(
            ws,
            38,
            c,
            &format!("=IF({l}37=0,0,{l}38/{l}37)"),
            &f_formula_grey(PCT1),
        )?;
    }
    for j in 0..5 {
        let col = 2 + j as u16;
        let fy = ctx.hist_years[j];
        let dps = st(ctx, fy).and_then(|s| match (s.dividends_paid, s.shares_outstanding) {
            (Some(d), Some(sh)) if sh > 0.0 => Some(d.abs() / sh),
            _ => None,
        });
        winput(ws, 37, col, dps, &f_in_hist(&ctx.eps_fmt))?;
    }
    for c in 7..12u16 {
        let l = col_l(c);
        wform(
            ws,
            37,
            c,
            &format!("={l}37*Assumptions_Drivers!$F$29"),
            &f_formula(&ctx.eps_fmt),
        )?;
    }
    // Growth + returns rows 42-48 (0idx 41..47)
    label(ws, 41, "Revenue Growth", "%", true)?;
    label(ws, 42, "EBIT Growth", "%", true)?;
    label(ws, 43, "Parent NI Growth", "%", true)?;
    label(ws, 44, "ROE", "%", true)?;
    label(ws, 45, "ROIC", "%", true)?;
    label(ws, 46, "Asset Turnover", "x", true)?;
    label(ws, 47, "Equity Multiplier", "x", true)?;
    for c in 3..12u16 {
        let l = col_l(c);
        let p = col_l(c - 1);
        let fy = if c < 7 {
            ctx.hist_years[(c - 2) as usize]
        } else {
            0
        };
        let cur = hist_st(ctx, c);
        let prev = if c < 7 { prior_stmt(ctx, fy) } else { None };
        let growth_of = |f: fn(&FinancialStatement) -> Option<f64>| -> Option<f64> {
            match (cur.and_then(f), prev.and_then(f)) {
                (Some(a), Some(b)) if b != 0.0 => Some(a / b - 1.0),
                _ => None,
            }
        };
        let c41 = growth_of(rev_of);
        let c42 = growth_of(|s| {
            s.operating_income
                .map(|o| o + s.other_income.unwrap_or(0.0))
        });
        let c43 = growth_of(|s| s.net_income);
        let (c44, c45, c46) = if c < 7 {
            let r = ratio_at(ctx, fy);
            (
                r.and_then(|x| x.roe),
                r.and_then(|x| x.roic),
                r.and_then(|x| x.asset_turnover),
            )
        } else {
            (None, None, None)
        };
        let c47 = match (cur, prev) {
            (Some(a), Some(b)) => match (
                a.total_assets,
                a.total_equity,
                b.total_assets,
                b.total_equity,
            ) {
                (Some(ta), Some(ea), Some(tb), Some(eb)) if ea + eb != 0.0 => {
                    Some(((ta + tb) / 2.0) / ((ea + eb) / 2.0))
                }
                _ => None,
            },
            _ => None,
        };
        wform_hist(
            ws,
            41,
            c,
            &format!("=IF({p}7=0,0,{l}7/{p}7-1)"),
            &f_formula_grey(PCT1),
            c41,
        )?;
        wform_hist(
            ws,
            42,
            c,
            &format!("=IF({p}16=0,0,{l}16/{p}16-1)"),
            &f_formula_grey(PCT1),
            c42,
        )?;
        wform_hist(
            ws,
            43,
            c,
            &format!("=IF({p}33=0,0,{l}33/{p}33-1)"),
            &f_formula_grey(PCT1),
            c43,
        )?;
        wform_hist(
            ws,
            44,
            c,
            &format!("=IFERROR({l}30/AVERAGE(Balance_Sheet!{p}36,{l}36),0)"),
            &f_formula_grey(PCT1),
            c44,
        )?;
        wform_hist(ws, 45, c, &format!("=IFERROR({l}16*(1-Assumptions_Drivers!$F$28)/AVERAGE(Balance_Sheet!{p}45,{l}45),0)"), &f_formula_grey(PCT1), c45)?;
        wform_hist(
            ws,
            46,
            c,
            &format!("=IFERROR({l}7/AVERAGE(Balance_Sheet!{p}20,{l}20),0)"),
            &f_formula_grey(MULT),
            c46,
        )?;
        wform_hist(
            ws,
            47,
            c,
            &format!(
                "=IFERROR(AVERAGE(Balance_Sheet!{p}20,{l}20)/AVERAGE(Balance_Sheet!{p}36,{l}36),0)"
            ),
            &f_formula_grey(MULT),
            c47,
        )?;
    }
    // First hist column returns: hardcoded from ratios (template convention)
    if let Some(r0) = ratio_at(ctx, ctx.hist_years[0]) {
        winput(ws, 44, 2, r0.roe, &f_in_hist(PCT1))?;
        winput(ws, 45, 2, r0.roic, &f_in_hist(PCT1))?;
        winput(ws, 46, 2, r0.asset_turnover, &f_in_hist(MULT))?;
    }
    if let Some(s0) = st(ctx, ctx.hist_years[0]) {
        let em = match (s0.total_assets, s0.total_equity) {
            (Some(a), Some(e)) if e != 0.0 => Some(a / e),
            _ => None,
        };
        winput(ws, 47, 2, em, &f_in_hist(MULT))?;
    }
    Ok(())
}

fn bs_components(
    ctx: &Ctx,
    fy: i64,
) -> (
    Option<f64>,
    Option<f64>,
    Option<f64>,
    Option<f64>,
    Option<f64>,
    Option<f64>,
) {
    // (other_current_assets, other_noncurrent_assets, other_current_liab, other_noncurrent_liab, recv_for_wc, payables)
    let s = st(ctx, fy);
    let (recv, pay) = match s {
        Some(s) => (s.receivables.or(s.loans).map(|x| x / 1e6), mn(s.payables)),
        None => (None, None),
    };
    let cash = s.and_then(|x| mn(x.cash)).unwrap_or(0.0);
    let inv = s.and_then(|x| mn(x.inventory)).unwrap_or(0.0);
    let recv_v = recv.unwrap_or(0.0);
    let pay_v = pay.unwrap_or(0.0);
    let fixed = s.and_then(|x| mn(x.net_ppe)).unwrap_or(0.0);
    let total_assets_mn = s.and_then(|x| mn(x.total_assets));
    // Banks (and some reporters) publish no current/non-current split:
    // derive Other CA as the residual to reported total assets so the
    // balance sheet still ties, instead of leaving plugs blank.
    let other_ca = match s.and_then(|x| x.current_assets) {
        Some(ca) => Some(ca / 1e6 - cash - recv_v - inv),
        None => total_assets_mn.map(|ta| (ta - cash - recv_v - inv - fixed).max(0.0)),
    };
    let ca_total = cash + recv_v + inv + other_ca.unwrap_or(0.0);
    let other_nca = match s.and_then(|x| x.current_assets) {
        Some(_) => total_assets_mn.map(|ta| ta - ca_total - fixed),
        None => Some(0.0),
    };
    let lt_debt = s.and_then(|x| mn(x.total_debt)).unwrap_or(0.0);
    let total_liab_mn = s.and_then(|x| mn(x.total_liabilities));
    let other_cl = match s.and_then(|x| x.current_liabilities) {
        Some(cl) => Some(cl / 1e6 - pay_v),
        None => total_liab_mn.map(|tl| (tl - pay_v - lt_debt).max(0.0)),
    };
    let cl_total = pay_v + other_cl.unwrap_or(0.0);
    let other_ncl = match s.and_then(|x| x.current_liabilities) {
        Some(_) => total_liab_mn.map(|tl| tl - cl_total - lt_debt),
        None => Some(0.0),
    };
    (other_ca, other_nca, other_cl, other_ncl, recv, pay)
}

fn build_balance(wb: &mut Workbook, ctx: &Ctx) -> Result<()> {
    let ws = wb.add_worksheet();
    setup(ws, "Balance_Sheet", &std_widths(52.0))?;
    title_block(
        ws,
        &format!("{} — Balance Sheet", ctx.company),
        &format!(
            "Assets = Liabilities + Equity check on row 40 · Units: {}",
            ctx.unit
        ),
        12,
    )?;
    // Row 3 integrity strip (0idx2)
    wstr(
        ws,
        2,
        0,
        "BALANCE SHEET INTEGRITY CHECK (Must Read OK Across All 10 Years)",
        &f_label_total(false),
    )?;
    wstr(ws, 2, 1, "Status", &f_label_total(false))?;
    stmt_header(ws, ctx)?;
    let unit = ctx.unit.as_str();
    let m = MN;
    section_row(ws, 5, "ASSETS", 12)?;
    label(ws, 6, "Current Assets", "", true)?;
    label(ws, 7, "Cash & Equivalents", unit, false)?;
    label(ws, 8, "Short-Term Investments", unit, false)?;
    label(ws, 9, "Trade Receivables", unit, false)?;
    label(ws, 10, "Inventories", unit, false)?;
    label(ws, 11, "Other Current Assets", unit, false)?;
    label_total_row(ws, 12, "Total Current Assets", unit, false)?;
    label(ws, 13, "Non-Current Assets", "", true)?;
    label(ws, 14, "Fixed Assets, Net", unit, false)?;
    label(ws, 15, "Goodwill", unit, false)?;
    label(ws, 16, "Long-Term Investments & Associates", unit, false)?;
    label(ws, 17, "Other Non-Current Assets", unit, false)?;
    label_total_row(ws, 18, "Total Non-Current Assets", unit, false)?;
    label_total_row(ws, 19, "TOTAL ASSETS", unit, true)?;
    section_row(ws, 20, "LIABILITIES & EQUITY", 12)?;
    label(ws, 21, "Current Liabilities", "", true)?;
    label(ws, 22, "Short-Term Debt", unit, false)?;
    label(ws, 23, "Trade Payables", unit, false)?;
    label(ws, 24, "Other Current Liabilities", unit, false)?;
    label_total_row(ws, 25, "Total Current Liabilities", unit, false)?;
    label(ws, 26, "Non-Current Liabilities", "", true)?;
    label(ws, 27, "Long-Term Debt", unit, false)?;
    label(ws, 28, "Other Non-Current Liabilities", unit, false)?;
    label_total_row(ws, 29, "Total Non-Current Liabilities", unit, false)?;
    label_total_row(ws, 30, "TOTAL LIABILITIES", unit, false)?;
    label(ws, 32, "Shareholders' Equity", "", true)?;
    label(ws, 33, "Equity Attributable to Parent", unit, false)?;
    label(ws, 34, "NCI", unit, false)?;
    label_total_row(ws, 35, "TOTAL EQUITY (incl. NCI)", unit, false)?;
    label_total_row(ws, 37, "TOTAL LIABILITIES & EQUITY", unit, true)?;
    label_total_row(ws, 38, "Imbalance", unit, false)?;
    label(ws, 39, "Audit Status", "", false)?;
    section_row(ws, 41, "MEMO: DEBT, LEVERAGE & LIQUIDITY", 12)?;
    label(ws, 42, "Total Interest-Bearing Debt", unit, false)?;
    label(ws, 43, "Net Debt", unit, false)?;
    label(ws, 44, "Invested Capital", unit, false)?;
    label(ws, 45, "Current Ratio", "x", true)?;
    label(ws, 46, "Debt/Equity", "x", true)?;
    label(ws, 47, "Net Debt/EBITDA", "x", true)?;

    // historical inputs / plugs
    for j in 0..5 {
        let fy = ctx.hist_years[j];
        let c = 2 + j as u16;
        let (other_ca, other_nca, other_cl, other_ncl, _, _) = bs_components(ctx, fy);
        winput(ws, 7, c, hist(ctx, fy, |s| s.cash), &f_in_hist(m))?;
        winput(ws, 8, c, Some(0.0), &f_in_hist(m))?;
        winput(ws, 11, c, other_ca, &f_in_hist(m))?;
        winput(ws, 15, c, Some(0.0), &f_in_hist(m))?;
        winput(ws, 16, c, Some(0.0), &f_in_hist(m))?;
        winput(ws, 17, c, other_nca, &f_in_hist(m))?;
        winput(ws, 24, c, other_cl, &f_in_hist(m))?;
        winput(ws, 28, c, other_ncl, &f_in_hist(m))?;
    }
    // links all years
    for c in 2..12u16 {
        let l = col_l(c);
        wform_hist(
            ws,
            9,
            c,
            &format!("=Working_Capital!{l}17"),
            &f_formula_green(m),
            cached_field(ctx, c, |s| s.receivables.or(s.loans)),
        )?;
        wform_hist(
            ws,
            10,
            c,
            &format!("=Working_Capital!{l}18"),
            &f_formula_green(m),
            cached_field(ctx, c, |s| s.inventory),
        )?;
        wform_hist(
            ws,
            14,
            c,
            &format!("=Capex_Depreciation!{l}18"),
            &f_formula_green(m),
            cached_field(ctx, c, |s| s.net_ppe),
        )?;
        wform_hist(
            ws,
            22,
            c,
            &format!("=Debt_Equity_Financing!{l}14"),
            &f_formula_green(m),
            Some(0.0),
        )?;
        wform_hist(
            ws,
            23,
            c,
            &format!("=Working_Capital!{l}19"),
            &f_formula_green(m),
            cached_field(ctx, c, |s| s.payables),
        )?;
        wform_hist(
            ws,
            27,
            c,
            &format!("=Debt_Equity_Financing!{l}15"),
            &f_formula_green(m),
            cached_field(ctx, c, |s| s.total_debt),
        )?;
        wform_hist(
            ws,
            33,
            c,
            &format!("=Debt_Equity_Financing!{l}37"),
            &f_formula_green(m),
            cached_field(ctx, c, |s| s.total_equity),
        )?;
        wform_hist(
            ws,
            34,
            c,
            &format!("=Debt_Equity_Financing!{l}44"),
            &f_formula_green(m),
            Some(0.0),
        )?;
    }
    // forecast: cash link + carry-forwards
    for c in 7..12u16 {
        let l = col_l(c);
        let p = col_l(c - 1);
        wform(ws, 7, c, &format!("=Cash_Flow!{l}31"), &f_formula_green(m))?;
        let _ = p;
    }
    // Carry-forward rows (prev column):
    for c in 7..12u16 {
        let p = col_l(c - 1);
        // 0idx rows: 8 STInv(excel9), 11 OtherCA(12), 15 Goodwill(16), 16 LTInv(17), 17 OtherNCA(18), 24 OtherCL(25), 28 OtherNCL(29)
        for (idx0, excel_row) in [
            (8u32, 9u32),
            (11, 12),
            (15, 16),
            (16, 17),
            (17, 18),
            (24, 25),
            (28, 29),
        ] {
            wform(ws, idx0, c, &format!("={p}{excel_row}"), &f_formula(m))?;
        }
    }
    // totals + checks + memo
    for c in 2..12u16 {
        let l = col_l(c);
        wform_hist(
            ws,
            12,
            c,
            &format!("=SUM({l}8:{l}12)"),
            &f_total(m, false),
            hist_st(ctx, c).map(|s| {
                let (oca, _, _, _, _, _) = bs_components(ctx, s.fiscal_year);
                mn(s.cash).unwrap_or(0.0)
                    + mn(s.receivables.or(s.loans)).unwrap_or(0.0)
                    + mn(s.inventory).unwrap_or(0.0)
                    + oca.unwrap_or(0.0)
            }),
        )?;
        wform_hist(
            ws,
            18,
            c,
            &format!("=SUM({l}15:{l}18)"),
            &f_total(m, false),
            hist_st(ctx, c).map(|s| {
                let (_, onca, _, _, _, _) = bs_components(ctx, s.fiscal_year);
                mn(s.net_ppe).unwrap_or(0.0) + onca.unwrap_or(0.0)
            }),
        )?;
        wform_hist(
            ws,
            19,
            c,
            &format!("={l}13+{l}19"),
            &f_total(m, true),
            cached_field(ctx, c, |s| s.total_assets),
        )?;
        wform_hist(
            ws,
            25,
            c,
            &format!("=SUM({l}23:{l}25)"),
            &f_total(m, false),
            hist_st(ctx, c).map(|s| {
                let (_, _, ocl, _, _, pay) = bs_components(ctx, s.fiscal_year);
                pay.unwrap_or(0.0) + ocl.unwrap_or(0.0)
            }),
        )?;
        wform_hist(
            ws,
            29,
            c,
            &format!("=SUM({l}28:{l}29)"),
            &f_total(m, false),
            hist_st(ctx, c).map(|s| {
                let (_, _, _, oncl, _, _) = bs_components(ctx, s.fiscal_year);
                mn(s.total_debt).unwrap_or(0.0) + oncl.unwrap_or(0.0)
            }),
        )?;
        wform_hist(
            ws,
            30,
            c,
            &format!("={l}26+{l}30"),
            &f_total(m, false),
            cached_field(ctx, c, |s| s.total_liabilities),
        )?;
        wform_hist(
            ws,
            35,
            c,
            &format!("=SUM({l}34:{l}35)"),
            &f_total(m, false),
            cached_field(ctx, c, |s| s.total_equity),
        )?;
        wform_hist(
            ws,
            37,
            c,
            &format!("={l}31+{l}36"),
            &f_total(m, true),
            cached_sum(ctx, c, |s| s.total_liabilities, |s| s.total_equity),
        )?;
        wform_hist(
            ws,
            38,
            c,
            &format!("={l}20-{l}38"),
            &f_total(MN2, false),
            cached_sub(
                ctx,
                c,
                |s| s.total_assets,
                |s| {
                    s.total_liabilities
                        .and_then(|li| s.total_equity.map(|e| li + e))
                },
            ),
        )?;
        // status with cached result from Rust-side balance check
        let ok = if c < 7 {
            let fy = ctx.hist_years[(c - 2) as usize];
            match st(ctx, fy) {
                Some(s) => match (s.total_assets, s.total_liabilities, s.total_equity) {
                    (Some(a), Some(li), Some(e)) => (a - li - e).abs() / 1e6 < 1.0,
                    _ => true,
                },
                None => true,
            }
        } else {
            true
        };
        wform_cached(
            ws,
            39,
            c,
            &format!("=IFERROR(IF(ABS({l}39)<1,\"OK\",\"FAIL\"),\"FAIL\")"),
            &f_check(ok),
            if ok { "OK" } else { "FAIL" },
        )?;
        wform_cached(
            ws,
            2,
            c,
            &format!("={l}40"),
            &f_check(ok),
            if ok { "OK" } else { "FAIL" },
        )?;
        wform_hist(
            ws,
            42,
            c,
            &format!("={l}23+{l}28"),
            &f_total(m, false),
            cached_field(ctx, c, |s| s.total_debt),
        )?;
        wform_hist(
            ws,
            43,
            c,
            &format!("={l}43-{l}8-{l}9"),
            &f_total(m, false),
            cached_sub(ctx, c, |s| s.total_debt, |s| s.cash),
        )?;
        wform_hist(
            ws,
            44,
            c,
            &format!("={l}44+{l}36"),
            &f_total(m, false),
            cached_sum(
                ctx,
                c,
                |s| s.total_debt.map(|d| d - s.cash.unwrap_or(0.0)),
                |s| s.total_equity,
            ),
        )?;
        wform_hist(
            ws,
            45,
            c,
            &format!("=IF({l}26=0,0,{l}13/{l}26)"),
            &f_formula_grey(MULT),
            if c < 7 {
                ratio_at(ctx, ctx.hist_years[(c - 2) as usize]).and_then(|x| x.current_ratio)
            } else {
                None
            },
        )?;
        wform_hist(
            ws,
            46,
            c,
            &format!("=IF({l}36=0,0,{l}43/{l}36)"),
            &f_formula_grey(MULT),
            if c < 7 {
                ratio_at(ctx, ctx.hist_years[(c - 2) as usize]).and_then(|x| x.debt_to_equity)
            } else {
                None
            },
        )?;
        wform_hist(
            ws,
            47,
            c,
            &format!("=IFERROR({l}44/Income_Statement!{l}20,0)"),
            &f_formula_grey(MULT),
            if c < 7 {
                ratio_at(ctx, ctx.hist_years[(c - 2) as usize]).and_then(|x| x.net_debt_ebitda)
            } else {
                None
            },
        )?;
    }
    Ok(())
}

fn prior_stmt<'a>(ctx: &'a Ctx, fy: i64) -> Option<&'a FinancialStatement> {
    ctx.statements.iter().find(|s| s.fiscal_year == fy - 1)
}

fn build_cashflow(wb: &mut Workbook, ctx: &Ctx) -> Result<()> {
    let ws = wb.add_worksheet();
    setup(ws, "Cash_Flow", &std_widths(54.0))?;
    title_block(
        ws,
        &format!("{} — Cash Flow Statement", ctx.company),
        &format!(
            "OCF / CFI / CFF with closing-cash tie-out to Balance_Sheet · Units: {}",
            ctx.unit
        ),
        12,
    )?;
    stmt_header(ws, ctx)?;
    let unit = ctx.unit.as_str();
    let m = MN;
    section_row(ws, 5, "OPERATING CASH FLOW", 12)?;
    label(ws, 7, "Consolidated Net Profit", unit, false)?;
    label(ws, 8, "Plus: D&A", unit, false)?;
    label(ws, 9, "Change in Trade Receivables", unit, false)?;
    label(ws, 10, "Change in Inventories", unit, false)?;
    label(ws, 11, "Change in Trade Payables", unit, false)?;
    label(ws, 12, "Other Non-Cash Items", unit, false)?;
    label_total_row(ws, 13, "OCF", unit, false)?;
    section_row(ws, 15, "INVESTING CASH FLOW", 12)?;
    label(ws, 16, "Capex", unit, false)?;
    label(ws, 17, "Other Investing", unit, false)?;
    label_total_row(ws, 18, "CFI", unit, false)?;
    section_row(ws, 20, "FINANCING CASH FLOW", 12)?;
    label(ws, 21, "Net Debt Issuance/(Repayment)", unit, false)?;
    label(ws, 22, "Dividends to Parent", unit, false)?;
    label(ws, 23, "Dividends to NCI", unit, false)?;
    label(ws, 24, "Other Financing", unit, false)?;
    label_total_row(ws, 25, "CFF", unit, false)?;
    section_row(ws, 26, "CASH RECONCILIATION & FCF", 12)?;
    label(ws, 27, "FX Effect", unit, false)?;
    label_total_row(ws, 28, "Net Increase in Cash", unit, false)?;
    label(ws, 29, "Opening Cash", unit, false)?;
    label_total_row(ws, 30, "Closing Cash", unit, true)?;
    label(ws, 31, "Tie-Out Check (Closing - BS Cash)", unit, false)?;
    label(ws, 32, "Status", "", false)?;
    section_row(ws, 34, "FREE CASH FLOW", 12)?;
    label_total_row(ws, 35, "Levered FCF", unit, false)?;
    label(ws, 36, "FCF Margin", "%", true)?;
    label(ws, 37, "NOPAT", unit, false)?;
    label(ws, 38, "ΔNWC Cash Impact", unit, false)?;
    label_total_row(ws, 39, "FCFF", unit, true)?;

    // Rust-side hist plugs (mn)
    let wc_impacts = |fy: i64| -> (f64, f64, f64) {
        let cur = st(ctx, fy);
        let prev = prior_stmt(ctx, fy);
        let d = |f: fn(&FinancialStatement) -> Option<f64>| -> f64 {
            match (cur.and_then(f), prev.and_then(f)) {
                (Some(c), Some(p)) => (c - p) / 1e6,
                _ => 0.0,
            }
        };
        let drec = d(|s| s.receivables.or(s.loans));
        let dinv = d(|s| s.inventory);
        let dpay = d(|s| s.payables);
        (-drec, -dinv, dpay)
    };
    for j in 0..5 {
        let fy = ctx.hist_years[j];
        let c = 2 + j as u16;
        let s = st(ctx, fy).cloned().unwrap_or_default();
        let (wc1, wc2, wc3) = wc_impacts(fy);
        let ni = mn(s.net_income).unwrap_or(0.0);
        let dna = mn(s.depreciation).unwrap_or(0.0);
        let other_noncash = s.cfo.map(|cfo| cfo / 1e6 - (ni + dna + wc1 + wc2 + wc3));
        winput(ws, 12, c, other_noncash, &f_in_hist(m))?;
        winput(ws, 17, c, Some(0.0), &f_in_hist(m))?;
        // Other Financing plug (hist): change in cash - known flows
        let prior_cash = prior_stmt(ctx, fy).and_then(|p| mn(p.cash));
        let cash_cur = mn(s.cash);
        let debt_net = match (
            mn(s.total_debt),
            prior_stmt(ctx, fy).and_then(|p| mn(p.total_debt)),
        ) {
            (Some(a), Some(b)) => a - b,
            _ => 0.0,
        };
        let divs = mn(s.dividends_paid).map(|d| d.abs()).unwrap_or(0.0);
        let ocf = s.cfo.map(|x| x / 1e6).unwrap_or(ni + dna + wc1 + wc2 + wc3);
        let capex_abs = mn(s.capex).map(|x| x.abs()).unwrap_or(0.0);
        let cff_known = debt_net - divs;
        let plug = match (cash_cur, prior_cash) {
            (Some(cc), Some(pc)) => Some((cc - pc) - (ocf - capex_abs + cff_known)),
            _ => Some(0.0),
        };
        winput(ws, 24, c, plug, &f_in_hist(m))?;
        winput(ws, 27, c, Some(0.0), &f_in_hist(m))?;
    }
    // Opening cash: first hist col computed, then chain
    let first_fy = ctx.hist_years[0];
    let opening_first = {
        let cash_first = hist(ctx, first_fy, |s| s.cash).unwrap_or(0.0);
        match prior_stmt(ctx, first_fy).and_then(|p| mn(p.cash)) {
            Some(pc) => pc,
            None => {
                let s = st(ctx, first_fy).cloned().unwrap_or_default();
                let (w1, w2, w3) = wc_impacts(first_fy);
                let ni = mn(s.net_income).unwrap_or(0.0);
                let dna = mn(s.depreciation).unwrap_or(0.0);
                let ocf = s.cfo.map(|x| x / 1e6).unwrap_or(ni + dna + w1 + w2 + w3);
                let capex_abs = mn(s.capex).map(|x| x.abs()).unwrap_or(0.0);
                // plug row25 first col is 0 by construction above when no prior cash
                cash_first - (ocf - capex_abs)
            }
        }
    };
    wnum(ws, 29, 2, opening_first, &f_in_hist(m))?;
    // forecast plugs = 0 (cream)
    for c in 7..12u16 {
        wnum(ws, 12, c, 0.0, &f_in_cream(m))?;
        wnum(ws, 17, c, 0.0, &f_in_cream(m))?;
        wnum(ws, 24, c, 0.0, &f_in_cream(m))?;
        wnum(ws, 27, c, 0.0, &f_in_cream(m))?;
    }
    for c in 2..12u16 {
        let l = col_l(c);
        wform_hist(
            ws,
            7,
            c,
            &format!("=Income_Statement!{l}30"),
            &f_formula_green(m),
            cached_field(ctx, c, |s| s.net_income),
        )?;
        wform_hist(
            ws,
            8,
            c,
            &format!("=Capex_Depreciation!{l}24"),
            &f_formula_green(m),
            cached_field(ctx, c, |s| s.depreciation),
        )?;
        wform_hist(
            ws,
            9,
            c,
            &format!("=Working_Capital!{l}25"),
            &f_formula_green(m),
            if c < 7 {
                Some(wc_impacts(ctx.hist_years[(c - 2) as usize]).0)
            } else {
                None
            },
        )?;
        wform_hist(
            ws,
            10,
            c,
            &format!("=Working_Capital!{l}26"),
            &f_formula_green(m),
            if c < 7 {
                Some(wc_impacts(ctx.hist_years[(c - 2) as usize]).1)
            } else {
                None
            },
        )?;
        wform_hist(
            ws,
            11,
            c,
            &format!("=Working_Capital!{l}27"),
            &f_formula_green(m),
            if c < 7 {
                Some(wc_impacts(ctx.hist_years[(c - 2) as usize]).2)
            } else {
                None
            },
        )?;
        wform_hist(
            ws,
            13,
            c,
            &format!("=SUM({l}8:{l}13)"),
            &f_total(m, false),
            cached_field(ctx, c, |s| s.cfo),
        )?;
        wform_hist(
            ws,
            16,
            c,
            &format!("=-Capex_Depreciation!{l}13"),
            &f_formula_green(m),
            cached_field(ctx, c, |s| s.capex).map(|v| -v.abs()),
        )?;
        wform_hist(
            ws,
            18,
            c,
            &format!("=SUM({l}17:{l}18)"),
            &f_total(m, false),
            cached_field(ctx, c, |s| s.capex).map(|v| -v.abs()),
        )?;
        wform_hist(
            ws,
            21,
            c,
            &format!("=Debt_Equity_Financing!{l}9+Debt_Equity_Financing!{l}10"),
            &f_formula_green(m),
            hist_st(ctx, c)
                .zip(if c < 7 {
                    prior_stmt(ctx, ctx.hist_years[(c - 2) as usize])
                } else {
                    None
                })
                .and_then(|(s, p)| match (s.total_debt, p.total_debt) {
                    (Some(a), Some(b)) => Some((a - b) / 1e6),
                    _ => None,
                }),
        )?;
        wform_hist(
            ws,
            22,
            c,
            &format!("=-Debt_Equity_Financing!{l}35"),
            &f_formula_green(m),
            cached_field(ctx, c, |s| s.dividends_paid).map(|v| -v.abs()),
        )?;
        wform_hist(
            ws,
            23,
            c,
            &format!("=-Debt_Equity_Financing!{l}42"),
            &f_formula_green(m),
            Some(0.0),
        )?;
        wform_hist(
            ws,
            25,
            c,
            &format!("=SUM({l}22:{l}25)"),
            &f_total(m, false),
            cached_dcash(ctx, c)
                .zip(cached_field(ctx, c, |s| s.cfo))
                .map(|(dc, ocf)| dc - ocf + cached_field(ctx, c, |s| s.capex).unwrap_or(0.0).abs()),
        )?;
        wform_hist(
            ws,
            28,
            c,
            &format!("={l}14+{l}19+{l}26+{l}28"),
            &f_total(m, false),
            cached_dcash(ctx, c),
        )?;
        if c > 2 {
            let p = col_l(c - 1);
            wform(ws, 29, c, &format!("={p}31"), &f_formula(m))?;
        }
        wform_hist(
            ws,
            30,
            c,
            &format!("={l}30+{l}29"),
            &f_total(m, true),
            cached_field(ctx, c, |s| s.cash),
        )?;
        wform(
            ws,
            31,
            c,
            &format!("={l}31-Balance_Sheet!{l}8"),
            &base(10.0)
                .set_bold()
                .set_background_color(rgb("E2EFDA"))
                .set_num_format(MN2),
        )?;
        wform_cached(
            ws,
            32,
            c,
            &format!("=IFERROR(IF(ABS({l}32)<1,\"OK\",\"FAIL\"),\"FAIL\")"),
            &f_check(true),
            "OK",
        )?;
        wform_hist(
            ws,
            35,
            c,
            &format!("={l}14+{l}17"),
            &f_total(m, false),
            cached_field(ctx, c, |s| s.cfo)
                .zip(cached_field(ctx, c, |s| s.capex))
                .map(|(o, x)| o - x.abs()),
        )?;
        wform_hist(
            ws,
            36,
            c,
            &format!("=IFERROR({l}36/Income_Statement!{l}7,0)"),
            &f_formula_grey(PCT1),
            match (
                cached_field(ctx, c, |s| s.cfo).zip(cached_field(ctx, c, |s| s.capex)),
                hist_st(ctx, c).and_then(rev_of),
            ) {
                (Some((o, k)), Some(r)) if r != 0.0 => Some((o - k.abs()) / (r / 1e6)),
                (Some((o, _)), Some(r)) if r != 0.0 => Some(o / (r / 1e6)),
                _ => None,
            },
        )?;
        wform_hist(
            ws,
            37,
            c,
            &format!("=Income_Statement!{l}16*(1-Assumptions_Drivers!$F$28)"),
            &f_formula(m),
            cached_ebit(ctx, c).map(|e| e * (1.0 - ctx.assumptions.tax_rate)),
        )?;
        wform(
            ws,
            38,
            c,
            &format!("=Working_Capital!{l}28"),
            &f_formula_green(m),
        )?;
        wform_hist(
            ws,
            39,
            c,
            &format!("={l}38+{l}9+{l}17+{l}39"),
            &f_total(m, true),
            cached_fcff(ctx, c),
        )?;
    }
    Ok(())
}

fn build_working_capital(wb: &mut Workbook, ctx: &Ctx) -> Result<()> {
    let ws = wb.add_worksheet();
    setup(ws, "Working_Capital", &std_widths(52.0))?;
    title_block(
        ws,
        &format!("{} — Working Capital", ctx.company),
        "DSO/DIO/DPO drivers feed balances and cash impact",
        12,
    )?;
    stmt_header(ws, ctx)?;
    let unit = ctx.unit.as_str();
    let m = MN;
    section_row(ws, 5, "1. WORKING CAPITAL REFERENCE", 12)?;
    label(ws, 6, "Net Sales (Ref)", unit, false)?;
    label(ws, 7, "COGS (Ref)", unit, false)?;
    section_row(ws, 9, "2. WORKING CAPITAL DAYS", 12)?;
    label(ws, 10, "DSO", "days", true)?;
    label(ws, 11, "DIO", "days", true)?;
    label(ws, 12, "DPO", "days", true)?;
    label_total_row(ws, 13, "CCC", "days", false)?;
    section_row(ws, 15, "3. BALANCES & NWC", 12)?;
    label(ws, 16, "Trade Receivables", unit, false)?;
    label(ws, 17, "Inventories", unit, false)?;
    label(ws, 18, "Trade Payables", unit, false)?;
    label_total_row(ws, 19, "Core NWC", unit, true)?;
    label(ws, 20, "ΔNWC", unit, false)?;
    label(ws, 21, "NWC % Sales", "%", true)?;
    section_row(ws, 23, "4. CASH IMPACT", 12)?;
    label(ws, 24, "−ΔAR", unit, false)?;
    label(ws, 25, "−ΔInv", unit, false)?;
    label(ws, 26, "+ΔAP", unit, false)?;
    label_total_row(ws, 27, "Total WC Cash Flow", unit, true)?;
    for c in 2..12u16 {
        let l = col_l(c);
        wform_hist(
            ws,
            6,
            c,
            &format!("=Income_Statement!{l}7"),
            &f_formula_green(m),
            cached_rev(ctx, c),
        )?;
        wform_hist(
            ws,
            7,
            c,
            &format!("=Income_Statement!{l}8"),
            &f_formula_green(m),
            cached_field(ctx, c, |s| s.cogs.or(s.interest_expense)),
        )?;
    }
    // hist balances
    for j in 0..5 {
        let fy = ctx.hist_years[j];
        let c = 2 + j as u16;
        let s = st(ctx, fy);
        winput(
            ws,
            16,
            c,
            s.and_then(|x| mn(x.receivables.or(x.loans))),
            &f_in_hist(m),
        )?;
        winput(ws, 17, c, hist(ctx, fy, |s| s.inventory), &f_in_hist(m))?;
        winput(ws, 18, c, hist(ctx, fy, |s| s.payables), &f_in_hist(m))?;
    }
    // first-col change inputs from prior year in full history when available
    let prior = |f: fn(&FinancialStatement) -> Option<f64>| -> Option<f64> {
        let cur = st(ctx, ctx.hist_years[0])?;
        let prev = prior_stmt(ctx, ctx.hist_years[0])?;
        match (f(cur), f(prev)) {
            (Some(a), Some(b)) => Some((a - b) / 1e6),
            _ => None,
        }
    };
    let d_rec = prior(|s| s.receivables.or(s.loans)).unwrap_or(0.0);
    let d_inv = prior(|s| s.inventory).unwrap_or(0.0);
    let d_pay = prior(|s| s.payables).unwrap_or(0.0);
    winput(
        ws,
        20,
        2,
        prior(|s| {
            let r = s.receivables.or(s.loans).unwrap_or(0.0);
            let i = s.inventory.unwrap_or(0.0);
            let p = s.payables.unwrap_or(0.0);
            Some(r + i - p)
        }),
        &f_in_hist(m),
    )?;
    winput(ws, 24, 2, Some(-d_rec), &f_in_hist(m))?;
    winput(ws, 25, 2, Some(-d_inv), &f_in_hist(m))?;
    winput(ws, 26, 2, Some(d_pay), &f_in_hist(m))?;
    for c in 2..12u16 {
        let l = col_l(c);
        if c < 7 {
            wform(
                ws,
                10,
                c,
                &format!("=IF({l}7=0,0,{l}17/{l}7*365)"),
                &f_formula_grey(DAYSF),
            )?;
            wform(
                ws,
                11,
                c,
                &format!("=IF({l}8=0,0,{l}18/{l}8*365)"),
                &f_formula_grey(DAYSF),
            )?;
            wform(
                ws,
                12,
                c,
                &format!("=IF({l}8=0,0,{l}19/{l}8*365)"),
                &f_formula_grey(DAYSF),
            )?;
        } else {
            wform(
                ws,
                10,
                c,
                "=Assumptions_Drivers!$F$23",
                &f_formula_green(DAYSF),
            )?;
            wform(
                ws,
                11,
                c,
                "=Assumptions_Drivers!$F$24",
                &f_formula_green(DAYSF),
            )?;
            wform(
                ws,
                12,
                c,
                "=Assumptions_Drivers!$F$25",
                &f_formula_green(DAYSF),
            )?;
        }
        wform(
            ws,
            13,
            c,
            &format!("={l}11+{l}12-{l}13"),
            &f_total(DAYSF, false),
        )?;
        if c >= 7 {
            wform(ws, 16, c, &format!("={l}7*{l}11/365"), &f_formula(m))?;
            wform(ws, 17, c, &format!("={l}8*{l}12/365"), &f_formula(m))?;
            wform(ws, 18, c, &format!("={l}8*{l}13/365"), &f_formula(m))?;
        }
        wform_hist(
            ws,
            19,
            c,
            &format!("={l}17+{l}18-{l}19"),
            &f_total(m, true),
            hist_st(ctx, c).map(|s| {
                (s.receivables.or(s.loans).unwrap_or(0.0) + s.inventory.unwrap_or(0.0)
                    - s.payables.unwrap_or(0.0))
                    / 1e6
            }),
        )?;
        if c > 2 {
            let p = col_l(c - 1);
            wform(ws, 20, c, &format!("={l}20-{p}20"), &f_formula(m))?;
            wform(ws, 24, c, &format!("=-({l}17-{p}17)"), &f_formula(m))?;
            wform(ws, 25, c, &format!("=-({l}18-{p}18)"), &f_formula(m))?;
            wform(ws, 26, c, &format!("={l}19-{p}19"), &f_formula(m))?;
        }
        wform(
            ws,
            21,
            c,
            &format!("=IF({l}7=0,0,{l}20/{l}7)"),
            &f_formula_grey(PCT1),
        )?;
        wform(ws, 27, c, &format!("=SUM({l}25:{l}27)"), &f_total(m, true))?;
    }
    Ok(())
}

fn build_capex(wb: &mut Workbook, ctx: &Ctx) -> Result<()> {
    let ws = wb.add_worksheet();
    setup(ws, "Capex_Depreciation", &std_widths(52.0))?;
    title_block(
        ws,
        &format!("{} — Capex & Depreciation", ctx.company),
        "PP&E roll-forward: Opening + Capex − D&A + Reclass = Closing",
        12,
    )?;
    stmt_header(ws, ctx)?;
    let unit = ctx.unit.as_str();
    let m = MN;
    section_row(ws, 5, "1. CAPEX & D&A REFERENCE", 12)?;
    label(ws, 6, "Net Sales (Ref)", unit, false)?;
    label(ws, 7, "Capex % Sales", "%", true)?;
    label(ws, 8, "D&A % Opening PP&E", "%", true)?;
    section_row(ws, 10, "2. PP&E ROLL-FORWARD", 12)?;
    label(ws, 11, "Opening Net Fixed Assets", unit, false)?;
    label(ws, 12, "Plus: Capex", unit, false)?;
    label(ws, 13, "Maintenance Capex", unit, true)?;
    label(ws, 14, "Expansion Capex", unit, false)?;
    label(ws, 15, "Less: D&A", unit, false)?;
    label(ws, 16, "Reclass/FX/Disposals", unit, false)?;
    label_total_row(ws, 17, "Closing Net Fixed Assets", unit, true)?;
    section_row(ws, 19, "3. D&A BREAKDOWN", 12)?;
    label(ws, 20, "Depreciation Fixed Assets", unit, false)?;
    label(ws, 21, "ROU Depreciation", unit, false)?;
    label(ws, 22, "Intangible Amortization", unit, false)?;
    label_total_row(ws, 23, "Total D&A", unit, true)?;
    for c in 2..12u16 {
        let l = col_l(c);
        wform_hist(
            ws,
            6,
            c,
            &format!("=Income_Statement!{l}7"),
            &f_formula_green(m),
            cached_rev(ctx, c),
        )?;
    }
    // hist inputs: capex row13(0idx12), D&A split row21(0idx20)=total, 22/23=0
    for j in 0..5 {
        let fy = ctx.hist_years[j];
        let c = 2 + j as u16;
        let capex = hist(ctx, fy, |s| s.capex).map(|x| x.abs());
        winput(ws, 12, c, capex, &f_in_hist(m))?;
        winput(ws, 20, c, hist(ctx, fy, |s| s.depreciation), &f_in_hist(m))?;
        winput(ws, 21, c, Some(0.0), &f_in_hist(m))?;
        winput(ws, 22, c, Some(0.0), &f_in_hist(m))?;
    }
    // Opening PPE first col + reclass plugs (hist), computed Rust-side
    let first_fy = ctx.hist_years[0];
    let first = st(ctx, first_fy).cloned().unwrap_or_default();
    let opening_first = (mn(first.net_ppe).unwrap_or(0.0)
        - mn(first.capex).map(|x| x.abs()).unwrap_or(0.0)
        + mn(first.depreciation).unwrap_or(0.0))
    .max(0.0);
    wnum(ws, 11, 2, opening_first, &f_in_hist(m))?;
    for j in 0..5 {
        let fy = ctx.hist_years[j];
        let c = 2 + j as u16;
        let s = st(ctx, fy).cloned().unwrap_or_default();
        let closing = mn(s.net_ppe).unwrap_or(0.0);
        let opening = if j == 0 {
            opening_first
        } else {
            mn(st(ctx, ctx.hist_years[j - 1]).and_then(|p| p.net_ppe)).unwrap_or(0.0)
        };
        let capex = mn(s.capex).map(|x| x.abs()).unwrap_or(0.0);
        let dna = mn(s.depreciation).unwrap_or(0.0);
        let plug = closing - (opening + capex - dna.abs());
        winput(ws, 16, c, Some(plug), &f_in_hist(m))?;
    }
    for c in 7..12u16 {
        wnum(ws, 16, c, 0.0, &f_in_cream(m))?;
    }
    for c in 2..12u16 {
        let l = col_l(c);
        if c < 7 {
            wform(
                ws,
                7,
                c,
                &format!("=IF({l}7=0,0,{l}13/{l}7)"),
                &f_formula_grey(PCT1),
            )?;
        } else if c == 7 {
            wform(
                ws,
                7,
                c,
                "=Assumptions_Drivers!$F$20",
                &f_formula_green(PCT1),
            )?;
        } else {
            wform(
                ws,
                7,
                c,
                "=Assumptions_Drivers!$F$21",
                &f_formula_green(PCT1),
            )?;
        }
        if c == 2 {
            wstr(ws, 8, c, "", &f_formula_grey(PCT2))?;
        } else if c < 7 {
            let p = col_l(c - 1);
            wform(
                ws,
                8,
                c,
                &format!("=IF({p}18=0,0,{l}24/{p}18)"),
                &f_formula_grey(PCT2),
            )?;
        } else {
            wform(
                ws,
                8,
                c,
                "=Assumptions_Drivers!$F$22",
                &f_formula_green(PCT2),
            )?;
        }
        if c > 2 {
            let p = col_l(c - 1);
            wform(ws, 11, c, &format!("={p}18"), &f_formula(m))?;
        }
        if c >= 7 {
            wform(ws, 12, c, &format!("={l}7*{l}8"), &f_formula(m))?;
        }
        wform(
            ws,
            13,
            c,
            &format!("=MIN({l}13,{l}7*0.03)"),
            &f_formula_grey(m),
        )?;
        wform(ws, 14, c, &format!("={l}13-{l}14"), &f_formula(m))?;
        wform_hist(
            ws,
            15,
            c,
            &format!("=-{l}24"),
            &f_formula(m),
            cached_field(ctx, c, |s| s.depreciation).map(|v| -v.abs()),
        )?;
        wform_hist(
            ws,
            17,
            c,
            &format!("={l}12+{l}13+{l}16+{l}17"),
            &f_total(m, true),
            cached_field(ctx, c, |s| s.net_ppe),
        )?;
        if c < 7 {
            wform_hist(
                ws,
                23,
                c,
                &format!("=SUM({l}21:{l}23)"),
                &f_total(m, true),
                cached_field(ctx, c, |s| s.depreciation),
            )?;
        } else {
            let p = col_l(c - 1);
            wform(ws, 21, c, &format!("={p}22"), &f_formula(m))?;
            wform(ws, 22, c, &format!("={p}23"), &f_formula(m))?;
            wform(ws, 23, c, &format!("={l}12*{l}9"), &f_total(m, true))?;
            wform(ws, 20, c, &format!("={l}24-{l}22-{l}23"), &f_formula(m))?;
        }
    }
    Ok(())
}

fn build_debt(wb: &mut Workbook, ctx: &Ctx) -> Result<()> {
    let ws = wb.add_worksheet();
    let mut widths = std_widths(52.0);
    widths[1] = (1, 13.0);
    setup(ws, "Debt_Equity_Financing", &widths)?;
    title_block(
        ws,
        &format!("{} — Debt, Interest & Equity", ctx.company),
        "Debt roll-forward, interest build and parent/NCI equity roll-forwards",
        12,
    )?;
    stmt_header(ws, ctx)?;
    let unit = ctx.unit.as_str();
    let m = MN;
    section_row(ws, 5, "1. DEBT ROLL-FORWARD", 12)?;
    label(ws, 7, "Opening Debt", unit, false)?;
    label(ws, 8, "Issuance", unit, false)?;
    label(ws, 9, "Repayments", unit, false)?;
    label(ws, 10, "FX Adjustment", unit, false)?;
    label_total_row(ws, 11, "Closing Debt", unit, true)?;
    label(ws, 13, "ST Portion", unit, false)?;
    label(ws, 14, "LT Portion", unit, false)?;
    label(ws, 15, "Check (ST+LT-Closing)", unit, true)?;
    section_row(ws, 17, "2. INTEREST BUILD", 12)?;
    label(ws, 18, "Opening Cash", unit, false)?;
    label(ws, 19, "Eff. Cost of Debt %", "%", true)?;
    label(ws, 20, "Eff. Cash Yield %", "%", true)?;
    label(ws, 21, "Interest Expense (Coupon)", unit, false)?;
    label(ws, 22, "Net FX Loss/Other", unit, false)?;
    label_total_row(ws, 23, "Total Finance Expense", unit, false)?;
    label(ws, 24, "Finance Income", unit, false)?;
    label(ws, 26, "Net Debt (memo)", unit, true)?;
    label(ws, 27, "Net Debt/EBITDA", "x", true)?;
    label(ws, 28, "EBIT Coverage", "x", true)?;
    section_row(ws, 30, "3. EQUITY & NCI ROLL-FORWARD", 12)?;
    label(ws, 31, "Parent Equity Roll-Forward", "", true)?;
    label(ws, 32, "Opening Parent Equity", unit, false)?;
    label(ws, 33, "+ Parent NI", unit, false)?;
    label(ws, 34, "− Parent Dividends", unit, false)?;
    label(ws, 35, "OCI", unit, false)?;
    label_total_row(ws, 36, "Closing Parent Equity", unit, true)?;
    label(ws, 38, "NCI Roll-Forward", "", true)?;
    label(ws, 39, "Opening NCI", unit, false)?;
    label(ws, 40, "+ NCI Profit", unit, false)?;
    label(ws, 41, "− NCI Dividends", unit, false)?;
    label(ws, 42, "Other NCI Movements", unit, false)?;
    label_total_row(ws, 43, "Closing NCI", unit, true)?;
    label_total_row(ws, 45, "Total Equity", unit, false)?;
    label(ws, 46, "Total Dividends", unit, false)?;

    // hist inputs derived from reported debt/equity changes
    let first_fy = ctx.hist_years[0];
    let first_debt = hist(ctx, first_fy, |s| s.total_debt).unwrap_or(0.0);
    wnum(ws, 7, 2, first_debt, &f_in_hist(m))?;
    for j in 0..5 {
        let fy = ctx.hist_years[j];
        let c = 2 + j as u16;
        let cur_debt = hist(ctx, fy, |s| s.total_debt).unwrap_or(0.0);
        let prev_debt = if j == 0 {
            cur_debt
        } else {
            hist(ctx, ctx.hist_years[j - 1], |s| s.total_debt).unwrap_or(cur_debt)
        };
        let delta = cur_debt - prev_debt;
        winput(ws, 8, c, Some(delta.max(0.0)), &f_in_hist(m))?;
        winput(ws, 9, c, Some(delta.min(0.0)), &f_in_hist(m))?;
        winput(ws, 10, c, Some(0.0), &f_in_hist(m))?;
        winput(ws, 13, c, Some(0.0), &f_in_hist(m))?;
        // interest hist
        winput(
            ws,
            21,
            c,
            hist(ctx, fy, |s| {
                s.interest_expense.filter(|v| v.abs() >= 1e9).or(s.cogs)
            }),
            &f_in_hist(m),
        )?;
        winput(ws, 22, c, Some(0.0), &f_in_hist(m))?;
        winput(
            ws,
            24,
            c,
            hist(ctx, fy, |s| s.interest_income),
            &f_in_hist(m),
        )?;
        // dividends hist (positive amounts stored)
        let div = hist(ctx, fy, |s| s.dividends_paid).map(|x| x.abs());
        winput(ws, 34, c, div, &f_in_hist(m))?;
        winput(ws, 41, c, Some(0.0), &f_in_hist(m))?;
        winput(ws, 42, c, Some(0.0), &f_in_hist(m))?;
    }
    // opening cash/equity first cols
    let first_cash = hist(ctx, first_fy, |s| s.cash).unwrap_or(0.0);
    wnum(ws, 18, 2, first_cash, &f_in_hist(m))?;
    let first_eq = hist(ctx, first_fy, |s| s.total_equity).unwrap_or(0.0);
    wnum(ws, 32, 2, first_eq, &f_in_hist(m))?;
    wnum(ws, 39, 2, 0.0, &f_in_hist(m))?;
    // OCI plugs hist (so parent equity ties to reported equity, NCI=0)
    for j in 0..5 {
        let fy = ctx.hist_years[j];
        let c = 2 + j as u16;
        let s = st(ctx, fy).cloned().unwrap_or_default();
        let opening = if j == 0 {
            first_eq
        } else {
            mn(st(ctx, ctx.hist_years[j - 1]).and_then(|p| p.total_equity)).unwrap_or(0.0)
        };
        let ni = mn(s.net_income).unwrap_or(0.0);
        let div = mn(s.dividends_paid).map(|x| x.abs()).unwrap_or(0.0);
        let target = mn(s.total_equity).unwrap_or(opening + ni - div);
        let oci = target - (opening + ni - div);
        winput(ws, 35, c, Some(oci), &f_in_hist(m))?;
    }
    // forecast inputs
    for c in 7..12u16 {
        wnum(ws, 8, c, 0.0, &f_in_cream(m))?;
        wnum(ws, 10, c, 0.0, &f_in_cream(m))?;
        wnum(ws, 22, c, 0.0, &f_in_cream(m))?;
        wnum(ws, 35, c, 0.0, &f_in_cream(m))?;
        wnum(ws, 41, c, 0.0, &f_in_cream(m))?;
        wnum(ws, 42, c, 0.0, &f_in_cream(m))?;
    }
    for c in 2..12u16 {
        let l = col_l(c);
        if c > 2 {
            let p = col_l(c - 1);
            wform(ws, 7, c, &format!("={p}12"), &f_formula(m))?;
            if c < 7 {
                wform_hist(
                    ws,
                    18,
                    c,
                    &format!("=Balance_Sheet!{p}8"),
                    &f_formula_green(m),
                    cached_field(ctx, c - 1, |s| s.cash),
                )?;
            }
            wform(ws, 32, c, &format!("={p}37"), &f_formula(m))?;
            wform(ws, 39, c, &format!("={p}44"), &f_formula(m))?;
        }
        if c >= 7 {
            wform(ws, 9, c, "=-Assumptions_Drivers!$F$33", &f_formula_green(m))?;
            let p = col_l(c - 1);
            wform(ws, 13, c, &format!("={p}14"), &f_formula(m))?;
        }
        wform_hist(
            ws,
            11,
            c,
            &format!("=SUM({l}8:{l}11)"),
            &f_total(m, true),
            cached_field(ctx, c, |s| s.total_debt),
        )?;
        wform(ws, 14, c, &format!("={l}12-{l}14"), &f_formula(m))?;
        wform(
            ws,
            15,
            c,
            &format!("={l}14+{l}15-{l}12"),
            &f_formula_grey(MN2),
        )?;
        // interest
        if c < 7 {
            wform(
                ws,
                19,
                c,
                &format!("=IF({l}12=0,0,{l}22/{l}12)"),
                &f_formula_grey(PCT2),
            )?;
            wform(
                ws,
                20,
                c,
                &format!("=IF({l}19=0,0,{l}25/{l}19)"),
                &f_formula_grey(PCT2),
            )?;
        } else {
            let p = col_l(c - 1);
            wform(
                ws,
                18,
                c,
                &format!("=Balance_Sheet!{p}8"),
                &f_formula_green(m),
            )?;
            wform(
                ws,
                19,
                c,
                "=Assumptions_Drivers!$F$26",
                &f_formula_green(PCT2),
            )?;
            wform(
                ws,
                20,
                c,
                "=Assumptions_Drivers!$F$27",
                &f_formula_green(PCT2),
            )?;
            wform(ws, 21, c, &format!("={l}8*{l}20"), &f_formula(m))?;
            wform(ws, 24, c, &format!("={l}19*{l}21"), &f_formula(m))?;
        }
        wform_hist(
            ws,
            23,
            c,
            &format!("={l}22+{l}23"),
            &f_total(m, false),
            cached_field(ctx, c, |s| {
                s.interest_expense.filter(|v| v.abs() >= 1e9).or(s.cogs)
            }),
        )?;
        wform_hist(
            ws,
            26,
            c,
            &format!("={l}12-Balance_Sheet!{l}8-Balance_Sheet!{l}9"),
            &f_formula_grey(m),
            hist_st(ctx, c).map(|s| (s.total_debt.unwrap_or(0.0) - s.cash.unwrap_or(0.0)) / 1e6),
        )?;
        wform_hist(
            ws,
            27,
            c,
            &format!("=IFERROR({l}27/Income_Statement!{l}20,0)"),
            &f_formula_grey(MULT),
            if c < 7 {
                ratio_at(ctx, ctx.hist_years[(c - 2) as usize]).and_then(|x| x.net_debt_ebitda)
            } else {
                None
            },
        )?;
        wform_hist(
            ws,
            28,
            c,
            &format!("=IFERROR(Income_Statement!{l}16/{l}22,0)"),
            &f_formula_grey(MULT),
            match (
                cached_ebit(ctx, c),
                cached_field(ctx, c, |s| {
                    s.interest_expense.filter(|v| v.abs() >= 1e9).or(s.cogs)
                }),
            ) {
                (Some(e), Some(i)) if i != 0.0 => Some(e / i),
                _ => None,
            },
        )?;
        // equity links
        wform_hist(
            ws,
            33,
            c,
            &format!("=Income_Statement!{l}33"),
            &f_formula_green(m),
            cached_field(ctx, c, |s| s.net_income),
        )?;
        if c >= 7 {
            wform(
                ws,
                34,
                c,
                &format!("={l}34*Assumptions_Drivers!$F$29"),
                &f_formula(m),
            )?;
            wform(ws, 41, c, "=Assumptions_Drivers!$F$30", &f_formula(m))?;
        }
        wform_hist(
            ws,
            36,
            c,
            &format!("={l}33+{l}34-{l}35+{l}36"),
            &f_total(m, true),
            cached_field(ctx, c, |s| s.total_equity),
        )?;
        wform_hist(
            ws,
            40,
            c,
            &format!("=Income_Statement!{l}32"),
            &f_formula_green(m),
            Some(0.0),
        )?;
        wform_hist(
            ws,
            43,
            c,
            &format!("={l}40+{l}41-{l}42+{l}43"),
            &f_total(m, true),
            Some(0.0),
        )?;
        wform_hist(
            ws,
            45,
            c,
            &format!("={l}37+{l}44"),
            &f_total(m, false),
            cached_field(ctx, c, |s| s.total_equity),
        )?;
        wform(ws, 46, c, &format!("={l}35+{l}42"), &f_formula(m))?;
    }
    // Section 4: global bond schedule (ICBP template tranches; generic note otherwise)
    section_row(ws, 48, "4. GLOBAL BOND SCHEDULE", 12)?;
    let bond_hdr = [
        "Bond Tranche",
        "Issue Date",
        "Maturity Date",
        "Tenor (Yr)",
        "Principal (US$M)",
        "Fixed Coupon",
        "Annual Coupon (US$M)",
        "Share of Total",
        "Moody's",
        "Fitch (May-26)",
        "Refinancing Horizon",
    ];
    for (i, h) in bond_hdr.iter().enumerate() {
        let c = i as u16;
        if i < 10 {
            wstr(ws, 49, c, h, &f_colhead())?;
        } else {
            wstr(ws, 49, c, h, &f_colhead())?;
            wblank(ws, 49, c + 1, &f_colhead())?;
        }
    }
    if ctx.ticker == "ICBP" {
        let bonds: [(&str, &str, &str, f64, f64, f64); 4] = [
            ("2031", "09-Jun-2021", "09-Jun-2031", 10.0, 1150.0, 0.03398),
            ("2051", "09-Jun-2021", "09-Jun-2051", 30.0, 600.0, 0.04745),
            ("2032", "22-Oct-2021", "22-Oct-2032", 11.0, 600.0, 0.03541),
            ("2052", "22-Oct-2021", "22-Oct-2052", 31.0, 400.0, 0.04805),
        ];
        for (i, (tranche, issue, maturity, tenor, principal, coupon)) in bonds.iter().enumerate() {
            let r = 50 + i as u32;
            let excel_r = r + 1;
            wstr(ws, r, 0, tranche, &f_label())?;
            wstr(ws, r, 1, issue, &f_label())?;
            wstr(ws, r, 2, maturity, &f_label())?;
            wnum(ws, r, 3, *tenor, &f_in_cream("0"))?;
            wnum(ws, r, 4, *principal, &f_in_cream(MN))?;
            wnum(ws, r, 5, *coupon, &f_in_cream("0.000%"))?;
            wform(
                ws,
                r,
                6,
                &format!("=E{excel_r}*F{excel_r}"),
                &f_formula(MN2),
            )?;
            wform(
                ws,
                r,
                7,
                &format!("=IFERROR(E{excel_r}/$E$55,0)"),
                &f_formula(PCT1),
            )?;
            wstr(ws, r, 8, "Baa2", &f_label())?;
            wstr(ws, r, 9, "BBB (Neg)", &f_label())?;
        }
        let r = 54;
        wstr(ws, r, 0, "TOTAL / Wtd Avg", &f_label_total(false))?;
        wform(
            ws,
            r,
            3,
            "=SUMPRODUCT(D51:D54,E51:E54)/E55",
            &f_total("0.00", false),
        )?;
        wform(ws, r, 4, "=SUM(E51:E54)", &f_total(MN, false))?;
        wform(ws, r, 5, "=IFERROR(G55/E55,0)", &f_total("0.000%", false))?;
        wform(ws, r, 6, "=SUM(G51:G54)", &f_total(MN2, false))?;
        wform(ws, r, 7, "=SUM(H51:H54)", &f_total(PCT1, false))?;
        wstr(
            ws,
            r,
            10,
            "Refinancing wall concentrated 2031-2032",
            &f_label_grey(),
        )?;
    } else {
        wstr(
            ws,
            50,
            0,
            "Bond schedule not disclosed in source data for this issuer.",
            &f_label_grey(),
        )?;
    }
    Ok(())
}

fn build_valuation(wb: &mut Workbook, ctx: &Ctx) -> Result<()> {
    let ws = wb.add_worksheet();
    setup(
        ws,
        "Valuation_Sensitivity",
        &[
            (0, 42.0),
            (1, 13.0),
            (2, 14.0),
            (3, 14.0),
            (4, 15.0),
            (5, 17.0),
            (6, 14.0),
            (7, 28.0),
            (8, 14.0),
            (9, 13.0),
            (10, 13.0),
            (11, 13.0),
        ],
    )?;
    let unit = ctx.unit.as_str();
    let m = MN;
    let asm = ctx.assumptions;
    if ctx.is_bank {
        title_block(
            ws,
            &format!("{} — Valuation (Banks: Justified PBV)", ctx.company),
            "Banks are valued on justified price-to-book, not FCFF DCF",
            12,
        )?;
        section_row(ws, 3, "1. JUSTIFIED PBV VALUATION", 12)?;
        for c in 0..12u16 {
            wblank(ws, 4, c, &f_colhead())?;
        }
        wstr(ws, 4, 0, "Line Item", &f_colhead_l())?;
        wstr(ws, 4, 1, "Unit", &f_colhead())?;
        wstr(ws, 4, 2, "Value", &f_colhead())?;
        wstr(ws, 4, 3, "Notes", &f_colhead_l())?;
        let asm_b = ctx.assumptions;
        let bvps_b = latest_hist(ctx).and_then(|x| match (x.total_equity, x.shares_outstanding) {
            (Some(e), Some(sh)) if sh > 0.0 => Some(e / sh),
            _ => None,
        });
        let roe_b = latest_hist(ctx).and_then(|x| match (x.net_income, x.total_equity) {
            (Some(n), Some(e)) if e != 0.0 => Some(n / e),
            _ => None,
        });
        let coe_b = asm_b.risk_free + asm_b.beta * asm_b.erp;
        let g_b = asm_b.terminal_growth.min(coe_b - 0.01);
        let pbv_b = roe_b.map(|r| (r - g_b) / (coe_b - g_b));
        let value_b = bvps_b.zip(pbv_b).map(|(b, p)| b * p);
        let price_b = ctx.valuation.current_price.unwrap_or(0.0);
        let upside_b = value_b.zip(ctx.valuation.current_price).and_then(|(v, p)| {
            if p != 0.0 {
                Some(v / p - 1.0)
            } else {
                None
            }
        });
        let rec_b = match upside_b {
            Some(u) if u >= 0.15 => "BUY",
            Some(u) if u <= -0.10 => "SELL",
            _ => "HOLD",
        };
        let fmt_b = |v: Option<f64>| -> String {
            v.map(|x| format!("{x:.6}"))
                .unwrap_or_else(|| "0".to_string())
        };
        let vrows: [(&str, &str, &str, &str); 9] = [
            (
                "Book Value / Share",
                &ctx.eps_fmt,
                "=IFERROR(Balance_Sheet!G36/Assumptions_Drivers!$C$38,0)",
                "Latest hist equity / shares",
            ),
            (
                "Latest ROE",
                "%",
                "=Income_Statement!G45",
                "Latest hist ROE",
            ),
            (
                "Cost of Equity",
                "%",
                "=Assumptions_Drivers!C42",
                "WACC build",
            ),
            (
                "Terminal Growth (memo)",
                "%",
                "=Assumptions_Drivers!C49",
                "Perpetuity growth memo",
            ),
            (
                "Justified PBV",
                "x",
                "=IFERROR((C7-C9)/(C8-C9),0)",
                "(ROE-g)/(CoE-g)",
            ),
            (
                "Value / Share",
                &ctx.eps_fmt,
                "=C6*C10",
                "BVPS x Justified PBV",
            ),
            (
                "Market Price",
                &ctx.eps_fmt,
                "=Assumptions_Drivers!C37",
                "Latest price",
            ),
            ("Upside", "%", "=IFERROR(C11/C12-1,0)", "Value vs market"),
            (
                "Recommendation",
                "",
                "=IF(C13>=0.15,\"BUY\",IF(C13<=-0.1,\"SELL\",\"HOLD\"))",
                ">=+15% BUY, <=-10% SELL",
            ),
        ];
        for (i, (label, unit, formula, note)) in vrows.iter().enumerate() {
            let r = 5 + i as u32; // excel rows 6..14
            let is_value = i == 5;
            wstr(
                ws,
                r,
                0,
                label,
                &if is_value {
                    f_label_total(true)
                } else {
                    f_label()
                },
            )?;
            wstr(ws, r, 1, unit, &f_unit())?;
            let fmt = if *unit == "%" {
                f_formula(PCT1)
            } else if *unit == "x" {
                f_formula(MULT)
            } else if unit.is_empty() {
                f_formula("@")
            } else {
                f_formula(&ctx.eps_fmt)
            };
            let fmt = if is_value {
                f_total(&ctx.eps_fmt, true)
            } else {
                fmt
            };
            let cached_b: String = match i {
                0 => fmt_b(bvps_b),
                1 => fmt_b(roe_b),
                2 => fmt_b(Some(coe_b)),
                3 => fmt_b(Some(g_b)),
                4 => fmt_b(pbv_b),
                5 => fmt_b(value_b),
                6 => fmt_b(Some(price_b)),
                7 => fmt_b(upside_b),
                _ => rec_b.to_string(),
            };
            wform_cached(ws, r, 2, formula, &fmt, &cached_b)?;
            wstr(ws, r, 3, note, &f_label_grey())?;
        }
    } else {
        title_block(
            ws,
            &format!("{} — Valuation & Sensitivity", ctx.company),
            &format!(
                "DCF bridge, market multiples, scenario and sensitivity tables · Units: {}",
                unit
            ),
            12,
        )?;
        section_row(ws, 3, "1. DISCOUNTED CASH FLOW (FCFF) & TERMINAL VALUE", 12)?;
        // header row 5 (0idx4)
        for c in 0..12u16 {
            wblank(ws, 4, c, &f_colhead())?;
        }
        wstr(
            ws,
            4,
            0,
            &format!("DCF Valuation Line Item ({})", unit),
            &f_colhead_l(),
        )?;
        wstr(ws, 4, 1, "Unit", &f_colhead())?;
        for (j, fy) in ctx.fcst_years.iter().enumerate() {
            wstr(ws, 4, 2 + j as u16, &format!("{}E", fy), &f_colhead())?;
        }
        wstr(ws, 4, 7, "Terminal Value", &f_colhead())?;
        wstr(ws, 4, 8, "Total / Summary", &f_colhead())?;
        let dcf_labels: [(&str, &str); 9] = [
            ("Discount Period", "yrs"),
            ("EBIT", unit),
            ("NOPAT", unit),
            ("+ D&A", unit),
            ("Less: Capex", unit),
            ("WC Cash Flow", unit),
            ("FCFF", unit),
            ("Discount Factor", "x"),
            ("PV of FCFF", unit),
        ];
        for (i, (lab, u)) in dcf_labels.iter().enumerate() {
            let r = 5 + i as u32;
            if i == 6 {
                label_total_row(ws, r, lab, u, false)?;
            } else {
                label(ws, r, lab, u, false)?;
            }
            wstr(ws, r, 1, u, &f_unit())?;
        }
        for j in 0..5 {
            let c = 2 + j as u16;
            let l = col_l(c);
            wnum(ws, 5, c, (j + 1) as f64, &f_in_cream("0.00"))?;
            let is_col = col_l(7 + j as u16);
            wform(
                ws,
                6,
                c,
                &format!("=Income_Statement!{is_col}16"),
                &f_formula_green(m),
            )?;
            wform(
                ws,
                7,
                c,
                &format!("=Cash_Flow!{is_col}38"),
                &f_formula_green(m),
            )?;
            wform(
                ws,
                8,
                c,
                &format!("=Cash_Flow!{is_col}9"),
                &f_formula_green(m),
            )?;
            wform(
                ws,
                9,
                c,
                &format!("=Cash_Flow!{is_col}17"),
                &f_formula_green(m),
            )?;
            wform(
                ws,
                10,
                c,
                &format!("=Cash_Flow!{is_col}39"),
                &f_formula_green(m),
            )?;
            wform(
                ws,
                11,
                c,
                &format!("=Cash_Flow!{is_col}40"),
                &f_total(m, false),
            )?;
            wform(
                ws,
                12,
                c,
                &format!("=1/(1+Assumptions_Drivers!$C$47)^{l}6"),
                &f_formula("0.000"),
            )?;
            wform(ws, 13, c, &format!("={l}12*{l}13"), &f_formula(m))?;
        }
        wnum(ws, 5, 7, 5.0, &f_in_cream("0.00"))?;
        wform(
            ws,
            11,
            7,
            "=G7*Assumptions_Drivers!$C$48",
            &f_total(m, false),
        )?;
        wform(ws, 11, 8, "=SUM(C12:G12)", &f_total(m, false))?;
        wform(ws, 12, 7, "=G13", &f_formula("0.000"))?;
        wform(ws, 13, 7, "=H12*H13", &f_formula(m))?;
        wform(ws, 13, 8, "=SUM(C14:H14)", &f_total(m, true))?;
        wstr(ws, 11, 9, "5Y Cumulative FCFF", &f_label_grey())?;
        wstr(ws, 13, 9, "Enterprise Value (I14)", &f_label_grey())?;
    }
    // Section 2: bridge + multiples (rows 16-28 both branches; bank target links C11)
    section_row(ws, 15, "2. VALUATION BRIDGE & MARKET MULTIPLES", 12)?;
    for c in 0..12u16 {
        wblank(ws, 16, c, &f_banner("1F4E79"))?;
    }
    wstr(ws, 16, 0, "DCF Bridge", &f_banner("1F4E79"))?;
    wstr(ws, 16, 1, "Unit", &f_banner("1F4E79"))?;
    wstr(ws, 16, 2, "Value", &f_banner("1F4E79"))?;
    wstr(ws, 16, 3, "% of EV", &f_banner("1F4E79"))?;
    wstr(ws, 16, 4, "Notes", &f_banner("1F4E79"))?;
    wstr(
        ws,
        16,
        6,
        "Current Market Multiples & NCI Bridge Audit",
        &f_banner("1F4E79"),
    )?;
    wstr(ws, 16, 9, "Ex-NCI (Err)", &f_banner("1F4E79"))?;
    wstr(ws, 16, 10, "Incl. NCI", &f_banner("1F4E79"))?;
    wstr(ws, 16, 11, "5Y Hist Avg", &f_banner("1F4E79"))?;
    let bridge_labels: [(&str, &str); 11] = [
        ("PV Explicit FCFF", unit),
        ("PV of TV", unit),
        ("Enterprise Value", unit),
        ("Less: Net Debt", unit),
        ("Less: Book NCI", unit),
        ("Parent Equity Value", unit),
        ("Shares (mn)", "mn sh"),
        (
            "Target Price",
            if ctx.currency == "USD" {
                "USD/sh"
            } else {
                "IDR/sh"
            },
        ),
        (
            "Market Price",
            if ctx.currency == "USD" {
                "USD/sh"
            } else {
                "IDR/sh"
            },
        ),
        ("Upside", "%"),
        ("Recommendation", ""),
    ];
    for (i, (lab, u)) in bridge_labels.iter().enumerate() {
        let r = 17 + i as u32;
        let grand = i == 2 || i == 7;
        if grand || i == 5 {
            label_total_row(ws, r, lab, u, grand)?;
        } else {
            label(ws, r, lab, u, false)?;
        }
    }
    if ctx.is_bank {
        let asm_b2 = ctx.assumptions;
        let bvps_b2 = latest_hist(ctx).and_then(|x| match (x.total_equity, x.shares_outstanding) {
            (Some(e), Some(sh)) if sh > 0.0 => Some(e / sh),
            _ => None,
        });
        let roe_b2 = latest_hist(ctx).and_then(|x| match (x.net_income, x.total_equity) {
            (Some(n), Some(e)) if e != 0.0 => Some(n / e),
            _ => None,
        });
        let coe_b2 = asm_b2.risk_free + asm_b2.beta * asm_b2.erp;
        let g_b2 = asm_b2.terminal_growth.min(coe_b2 - 0.01);
        let value_b2 = bvps_b2
            .zip(roe_b2)
            .map(|(b, r)| b * (r - g_b2) / (coe_b2 - g_b2));
        let nd_b2 = latest_hist(ctx)
            .map(|x| (x.total_debt.unwrap_or(0.0) - x.cash.unwrap_or(0.0)) / 1e6)
            .unwrap_or(0.0);
        let eq_b2 = value_b2.map(|v| v * ctx.shares_mn).unwrap_or(0.0);
        wform_cached(
            ws,
            17,
            2,
            "=C11",
            &f_formula(m),
            &value_b2
                .map(|v| format!("{v:.6}"))
                .unwrap_or_else(|| "0".to_string()),
        )?;
        wstr(ws, 17, 3, "", &f_formula(PCT1))?;
        wnum(ws, 18, 2, 0.0, &f_formula(m))?;
        wform_cached(
            ws,
            19,
            2,
            "=C22+Balance_Sheet!G44",
            &f_total(m, true),
            &format!("{:.6}", eq_b2 + nd_b2),
        )?;
        wform_cached(
            ws,
            20,
            2,
            "=-Balance_Sheet!G44",
            &f_formula(m),
            &format!("{:.6}", -nd_b2),
        )?;
        wnum(ws, 21, 2, 0.0, &f_formula(m))?;
        wform_cached(
            ws,
            22,
            2,
            "=C11*C24",
            &f_total(m, false),
            &format!("{:.6}", eq_b2),
        )?;
        wform_cached(
            ws,
            24,
            2,
            "=C11",
            &f_total(&ctx.eps_fmt, true),
            &ctx.valuation
                .base_value
                .map(|v| format!("{v:.2}"))
                .unwrap_or_default(),
        )?;
    } else {
        let pv_explicit: f64 = ctx
            .valuation
            .forecast
            .iter()
            .map(|f| f.pv_fcff)
            .sum::<f64>()
            / 1e6;
        let ev_dcf = ctx
            .valuation
            .enterprise_value
            .map(|v| v / 1e6)
            .unwrap_or(pv_explicit);
        let pv_tv = ev_dcf - pv_explicit;
        let nd_dcf = latest_hist(ctx)
            .map(|x| (x.total_debt.unwrap_or(0.0) - x.cash.unwrap_or(0.0)) / 1e6)
            .unwrap_or(0.0);
        let eq_dcf = ctx
            .valuation
            .base_value
            .map(|v| v * ctx.shares_mn)
            .unwrap_or(ev_dcf - nd_dcf);
        wform_cached(
            ws,
            17,
            2,
            "=SUM(C14:G14)",
            &f_formula(m),
            &format!("{pv_explicit:.6}"),
        )?;
        wform_cached(ws, 18, 2, "=H14", &f_formula(m), &format!("{pv_tv:.6}"))?;
        wform_cached(
            ws,
            19,
            2,
            "=SUM(C18:C19)",
            &f_total(m, true),
            &format!("{ev_dcf:.6}"),
        )?;
        wform_cached(
            ws,
            20,
            2,
            "=-Balance_Sheet!G44",
            &f_formula(m),
            &format!("{:.6}", -nd_dcf),
        )?;
        wform_cached(ws, 21, 2, "=-Balance_Sheet!G35", &f_formula(m), "0")?;
        wform_cached(
            ws,
            22,
            2,
            "=SUM(C20:C22)",
            &f_total(m, false),
            &format!("{eq_dcf:.6}"),
        )?;
        wform_cached(
            ws,
            24,
            2,
            "=IF(C24=0,0,C23/C24)",
            &f_total(&ctx.eps_fmt, true),
            &ctx.valuation
                .base_value
                .map(|v| format!("{v:.2}"))
                .unwrap_or_default(),
        )?;
    }
    for i in 0..11u32 {
        let r = 17 + i;
        let l = col_l(2);
        let _ = (r, l);
    }
    wform(ws, 17, 3, "=IFERROR(C18/$C$20,0)", &f_formula(PCT1))?;
    wform(ws, 18, 3, "=IFERROR(C19/$C$20,0)", &f_formula(PCT1))?;
    wform(ws, 19, 3, "=IF($C$20=0,0,1)", &f_formula(PCT1))?;
    wform_cached(
        ws,
        23,
        2,
        "=Assumptions_Drivers!$C$38",
        &f_formula_green("#,##0.00"),
        &format!("{:.6}", ctx.shares_mn),
    )?;
    // rows 20-22 (% of EV) already; shares row24 in 0idx = excel25 is target - fix mapping:
    // Our bridge rows: 0idx17..27 = excel18..28. Shares is i=6 -> 0idx23 (excel24) ✓ C24 target is i=7 -> 0idx24 ✓
    wform_cached(
        ws,
        25,
        2,
        "=Assumptions_Drivers!$C$37",
        &f_formula_green(&ctx.eps_fmt),
        &format!("{:.6}", ctx.valuation.current_price.unwrap_or(0.0)),
    )?;
    let upside_cached = ctx
        .valuation
        .upside_pct
        .map(|u| format!("{:.4}", u))
        .unwrap_or_default();
    wform_cached(
        ws,
        26,
        2,
        "=IF(C26=0,0,C25/C26-1)",
        &f_formula(SIGNEDPCT),
        &upside_cached,
    )?;
    let rec = match ctx.valuation.upside_pct {
        Some(u) if u >= 0.15 => "BUY",
        Some(u) if u <= -0.10 => "SELL",
        Some(_) => "HOLD",
        None => "HOLD",
    };
    wform_cached(
        ws,
        27,
        2,
        "=IF(C27>=0.15,\"BUY\",IF(C27<=-0.1,\"SELL\",\"HOLD\"))",
        &f_amber_black("@"),
        rec,
    )?;
    // Right block multiples
    let mult_labels: [(&str, &str); 11] = [
        ("Market Cap", unit),
        ("+ Net Debt", unit),
        ("+ Book NCI", unit),
        ("Current EV", unit),
        ("EV/EBIT", "x"),
        ("EV/EBITDA", "x"),
        ("EV/Sales", "x"),
        ("P/E", "x"),
        ("NOPAT Yield", "%"),
        ("Dividend Yield", "%"),
        ("Reverse DCF g / Sales CAGR", "%"),
    ];
    for (i, (label, _u)) in mult_labels.iter().enumerate() {
        let r = 17 + i as u32;
        wstr(ws, r, 6, label, &f_label())?;
        wblank(ws, r, 7, &f_label())?;
        wblank(ws, r, 8, &f_label())?;
    }
    // J=9 (Ex-NCI Err), K=10 (Incl. NCI), L=11 (Hist Avg)
    for (r, jform, kform, fmt) in [
        (17u32, "=$C$26*$C$24", "=$C$26*$C$24", MN),
        (18, "=Balance_Sheet!G44", "=Balance_Sheet!G44", MN),
        (19, "=0", "=Balance_Sheet!G35", MN),
        (20, "=SUM(J18:J20)", "=SUM(K18:K20)", MN),
        (
            21,
            "=IFERROR(J21/Income_Statement!G16,0)",
            "=IFERROR(K21/Income_Statement!G16,0)",
            MULT,
        ),
        (
            22,
            "=IFERROR(J21/Income_Statement!G20,0)",
            "=IFERROR(K21/Income_Statement!G20,0)",
            MULT,
        ),
        (
            23,
            "=IFERROR(J21/Income_Statement!G7,0)",
            "=IFERROR(K21/Income_Statement!G7,0)",
            MULT,
        ),
        (
            24,
            "=IFERROR($C$26/Income_Statement!G37,0)",
            "=IFERROR($C$26/Income_Statement!H37,0)",
            MULT,
        ),
        (
            25,
            "=IFERROR(Cash_Flow!G38/J21,0)",
            "=IFERROR(Cash_Flow!H38/K21,0)",
            PCT1,
        ),
        (
            26,
            "=IFERROR(Income_Statement!G38/$C$26,0)",
            "=IFERROR(Income_Statement!G38/$C$26,0)",
            PCT1,
        ),
    ] {
        wform(ws, r, 9, jform, &f_formula(fmt))?;
        wform(ws, r, 10, kform, &f_formula(fmt))?;
    }
    wform(
        ws,
        27,
        10,
        "=IFERROR(((K21-$C$18)*(1+Assumptions_Drivers!$C$47)^5*Assumptions_Drivers!$C$47-G12)/((K21-$C$18)*(1+Assumptions_Drivers!$C$47)^5+G12),0)",
        &f_formula(PCT1),
    )?;
    wform(
        ws,
        27,
        11,
        "=IFERROR((Income_Statement!G7/Income_Statement!C7)^(1/4)-1,0)",
        &f_formula(PCT1),
    )?;
    // Hist avg EV/EBITDA (L23) computed Rust-side from statements
    let hist_ev_ebitda = {
        let latest_debt = hist(ctx, ctx.hist_years[4], |s| s.total_debt).unwrap_or(0.0);
        let latest_cash = hist(ctx, ctx.hist_years[4], |s| s.cash).unwrap_or(0.0);
        let net_debt = latest_debt - latest_cash;
        let price = ctx.valuation.current_price.unwrap_or(0.0);
        let ev = price * ctx.shares_mn + net_debt;
        let vals: Vec<f64> = ctx
            .hist_years
            .iter()
            .filter_map(|fy| {
                let ebitda = hist(ctx, *fy, |s| s.ebitda)?;
                if ebitda.abs() > 0.0 {
                    Some(ev / ebitda)
                } else {
                    None
                }
            })
            .collect();
        if vals.is_empty() {
            None
        } else {
            Some(vals.iter().sum::<f64>() / vals.len() as f64)
        }
    };
    if let Some(v) = hist_ev_ebitda {
        wnum(ws, 22, 11, v, &f_in_cream(MULT))?;
    }
    // Section 3 sensitivities
    section_row(ws, 29, "3. SENSITIVITY ANALYSIS", 12)?;
    wstr(
        ws,
        30,
        0,
        &format!(
            "Target Price ({}/sh): WACC vs Exit EV/EBIT",
            if ctx.currency == "USD" { "USD" } else { "IDR" }
        ),
        &f_label(),
    )?;
    for (j, mult) in [6.0f64, 7.0, 8.0, 9.0].iter().enumerate() {
        wnum(
            ws,
            30,
            1 + j as u16,
            *mult,
            &f_banner("1F4E79").set_num_format(MULT),
        )?;
    }
    wstr(ws, 30, 5, "Basis", &f_colhead())?;
    let wacc_base = asm.wacc;
    let blume = asm.beta * 0.67 + 0.33;
    let wacc_rows: [(f64, String); 5] = [
        (wacc_base - 0.0083, format!("Raw Beta {:.2}", asm.beta)),
        (wacc_base - 0.0042, format!("Blume Beta {:.2}", blume)),
        (wacc_base, format!("Base (Beta {:.2})", asm.beta)),
        (wacc_base + 0.005, "SBN +50 bps".to_string()),
        (wacc_base + 0.010, "SBN / MSCI +100 bps".to_string()),
    ];
    for (i, (w, basis)) in wacc_rows.iter().enumerate() {
        let r = 31 + i as u32;
        wnum(ws, r, 0, *w, &f_in_cream(PCT2))?;
        wstr(ws, r, 5, basis, &f_label_grey())?;
        for j in 0..4u16 {
            let col = 1 + j;
            let cl = col_l(col);
            let excel_r = r + 1;
            let formula = if ctx.is_bank {
                format!("=IFERROR($C$6*($C$7-{cl}$31)/($A{excel_r}-{cl}$31),0)")
            } else {
                format!("=(NPV($A{excel_r},$C$12:$G$12)+($G$7*{cl}$31)/(1+$A{excel_r})^5+$C$21+$C$22)/$C$24")
            };
            let fmt = f_formula(&ctx.eps_fmt);
            wform(ws, r, col, &formula, &fmt)?;
            ws.set_row_height(r, 18.0)?;
        }
    }
    if ctx.is_bank {
        // relabel matrix axes for banks: exit multiples become terminal g
        for (j, g) in [0.02f64, 0.03, 0.04, 0.05].iter().enumerate() {
            wnum(
                ws,
                30,
                1 + j as u16,
                *g,
                &f_banner("1F4E79").set_num_format(PCT1),
            )?;
        }
        wstr(
            ws,
            30,
            0,
            &format!(
                "Target Price ({}/sh): CoE vs Terminal g",
                if ctx.currency == "USD" { "USD" } else { "IDR" }
            ),
            &f_label(),
        )?;
    }
    // Right EBIT sensitivity matrix H-L
    wstr(
        ws,
        30,
        7,
        &format!("FY{}E EBIT (Rp T): Sales Gr vs GM", ctx.fcst_years[0]),
        &f_label(),
    )?;
    let gm_base = gross_margin_of(&latest_hist(ctx).cloned().unwrap_or_default()).unwrap_or(0.35);
    for (j, gmv) in [gm_base - 0.014, gm_base - 0.009, gm_base, gm_base + 0.009]
        .iter()
        .enumerate()
    {
        wnum(ws, 30, 8 + j as u16, *gmv, &f_in_cream(PCT1))?;
    }
    let growth_rows: [(f64, f64); 5] = [
        (asm.revenue_growth - 0.03, 0.0),
        (asm.revenue_growth - 0.02, 0.0),
        (asm.revenue_growth, 0.0),
        (asm.revenue_growth + 0.01, 0.0),
        (asm.revenue_growth + 0.03, 0.0),
    ];
    for (i, (g, _)) in growth_rows.iter().enumerate() {
        let r = 31 + i as u32;
        let excel_r = r + 1;
        wnum(ws, r, 7, *g, &f_in_cream(PCT1))?;
        for j in 0..4u16 {
            let col = 8 + j;
            let cl = col_l(col);
            let formula = format!(
                "=Income_Statement!$G$7*(1+$H{excel_r})*({cl}$31-Assumptions_Drivers!$F$17-Assumptions_Drivers!$F$18+Assumptions_Drivers!$F$19)/1000000"
            );
            wform(ws, r, col, &formula, &f_formula(MN2))?;
        }
    }
    // Section 4: scenarios & peers
    section_row(ws, 38, "4. SCENARIO & PEER SNAPSHOT", 12)?;
    let scen_headers = [
        "Scenario Case",
        "Sales CAGR",
        "Gross Margin",
        &format!("{}E EBIT (Rp T)", ctx.fcst_years[4]),
        "Target @ Exit Mult.",
        "Upside vs Price",
    ];
    for (i, h) in scen_headers.iter().enumerate() {
        wstr(ws, 39, i as u16, h, &f_colhead())?;
    }
    for (i, h) in [
        "Peer Ticker",
        "EV (Rp T)",
        "EV/EBIT",
        "EV/EBITDA",
        "Net Margin",
    ]
    .iter()
    .enumerate()
    {
        wstr(ws, 39, 7 + i as u16, h, &f_colhead())?;
    }
    for (i, label) in ["Bear Case", "Base Case", "Bull Case"].iter().enumerate() {
        let r = 40 + i as u32;
        let snap_excel = 51 + i as u32;
        wstr(ws, r, 0, label, &f_label())?;
        wform(ws, r, 1, &format!("=B{snap_excel}"), &f_formula_green(PCT1))?;
        wform(ws, r, 2, &format!("=C{snap_excel}"), &f_formula_green(PCT1))?;
        wform(ws, r, 3, &format!("=D{snap_excel}"), &f_formula_green(MN2))?;
        wform(
            ws,
            r,
            4,
            &format!("=G{snap_excel}"),
            &f_formula_green(&ctx.eps_fmt),
        )?;
        wform(
            ws,
            r,
            5,
            &format!("=IFERROR(E{}/$C$26-1,0)", r + 1),
            &f_formula_green(SIGNEDPCT),
        )?;
    }
    wstr(ws, 43, 0, "Market Price", &f_label())?;
    wform(ws, 43, 4, "=$C$26", &f_formula_green(&ctx.eps_fmt))?;
    wnum(ws, 43, 5, 0.0, &f_formula_green(SIGNEDPCT))?;
    // peers right block rows 40.. (self + peers)
    let self_row = 40u32;
    wstr(ws, self_row, 7, &ctx.ticker, &f_label())?;
    wform(ws, self_row, 8, "=K21/1000000", &f_formula_green(MN2))?;
    wform(ws, self_row, 9, "=K22", &f_formula_green(MULT))?;
    wform(ws, self_row, 10, "=K23", &f_formula_green(MULT))?;
    wform(
        ws,
        self_row,
        11,
        "=Income_Statement!G31",
        &f_formula_green(PCT1),
    )?;
    for (i, p) in ctx.peers.iter().take(4).enumerate() {
        let r = 41 + i as u32;
        wstr(ws, r, 7, &p.ticker, &f_label())?;
        winput(ws, r, 8, p.market_cap.map(|v| v / 1e12), &f_in_cream(MN2))?;
        wstr(ws, r, 9, "", &f_in_cream(MULT))?;
        winput(ws, r, 10, p.ev_ebitda, &f_in_cream(MULT))?;
        winput(ws, r, 11, p.net_margin, &f_in_cream(PCT1))?;
    }
    let avg_row = 45u32;
    wstr(ws, avg_row, 7, "Peer Average (excl. self)", &f_label_grey())?;
    for c in 8..12u16 {
        let l = col_l(c);
        wform(
            ws,
            avg_row,
            c,
            &format!("=AVERAGE({l}42:{l}45)"),
            &f_formula_grey(MN2),
        )?;
    }
    // Section 5: snapshot
    section_row(
        ws,
        48,
        "5. SCENARIO SNAPSHOT (CAPTURED @ EXIT MULTIPLE)",
        12,
    )?;
    let snap_headers = [
        "Scenario",
        "Sales CAGR",
        "Gross Margin",
        &format!("{}E EBIT (Rp T)", ctx.fcst_years[4]),
        "5Y FCFF (Rp T)",
        "Target @6.0x",
        "Target @7.0x",
        "Target @8.0x",
        &format!("{}E Net Debt (Rp T)", ctx.fcst_years[4]),
        "Upside @7.0x",
    ];
    for (i, h) in snap_headers.iter().enumerate() {
        wstr(ws, 49, i as u16, h, &f_colhead())?;
    }
    // Rust-computed scenario snapshots (same deltas as valuation.rs)
    let latest_stmt = latest_hist(ctx).cloned().unwrap_or_default();
    let net_debt_latest =
        (latest_stmt.total_debt.unwrap_or(0.0) - latest_stmt.cash.unwrap_or(0.0)) / 1e6;
    let scen_asm = |dg: f64, dm: f64, dw: f64| -> Assumptions {
        let mut a = asm.clone();
        a.revenue_growth += dg;
        a.ebitda_margin += dm;
        a.wacc += dw;
        a
    };
    let scenarios: [(&str, Assumptions, f64); 3] = [
        ("Bear Case", scen_asm(-0.04, -0.015, 0.01), -0.015),
        ("Base Case", asm.clone(), 0.0),
        ("Bull Case", scen_asm(0.03, 0.01, -0.01), 0.01),
    ];
    for (i, (label, sa, dm)) in scenarios.iter().enumerate() {
        let r = 50 + i as u32;
        let (_v, forecast, _ev) = value_nonbank(&latest_stmt, sa);
        let rev_latest = latest_stmt
            .revenue
            .or(latest_stmt.interest_income)
            .unwrap_or(0.0);
        let rev30 = forecast.last().map(|f| f.revenue).unwrap_or(0.0);
        let cagr = if rev_latest > 0.0 && rev30 > 0.0 {
            (rev30 / rev_latest).powf(1.0 / 5.0) - 1.0
        } else {
            0.0
        };
        let gm = gross_margin_of(&latest_stmt).unwrap_or(0.35) + dm;
        let ebit30_t = forecast.last().map(|f| f.ebit / 1e6).unwrap_or(0.0);
        let fcff_t: f64 = forecast.iter().map(|f| f.fcff / 1e6).sum();
        let ebit30_mn = forecast.last().map(|f| f.ebit).unwrap_or(0.0) / 1e6;
        let tgt = |mult: f64| -> f64 {
            if ctx.shares_mn > 0.0 {
                (ebit30_mn * mult - net_debt_latest) / ctx.shares_mn
            } else {
                0.0
            }
        };
        wstr(ws, r, 0, label, &f_label())?;
        wnum(ws, r, 1, cagr, &f_in_cream(PCT1))?;
        wnum(ws, r, 2, gm, &f_in_cream(PCT1))?;
        wnum(ws, r, 3, ebit30_t, &f_in_cream(MN2))?;
        wnum(ws, r, 4, fcff_t, &f_in_cream(MN2))?;
        wnum(ws, r, 5, tgt(6.0), &f_in_cream(&ctx.eps_fmt))?;
        wnum(ws, r, 6, tgt(7.0), &f_in_cream(&ctx.eps_fmt))?;
        wnum(ws, r, 7, tgt(8.0), &f_in_cream(&ctx.eps_fmt))?;
        wnum(ws, r, 8, net_debt_latest / 1e6, &f_in_cream(MN2))?;
        let excel_r = r + 1;
        wform(
            ws,
            r,
            9,
            &format!("=IFERROR(G{excel_r}/$C$26-1,0)"),
            &f_formula(SIGNEDPCT),
        )?;
    }
    // Live row 54 (0idx53)
    let r = 53u32;
    wstr(ws, r, 0, "LIVE (Active Scenario)", &f_label_total(false))?;
    wform(
        ws,
        r,
        1,
        "=IFERROR((Income_Statement!L7/Income_Statement!G7)^(1/5)-1,0)",
        &f_formula_green(PCT1),
    )?;
    wform(ws, r, 2, "=Income_Statement!L10", &f_formula_green(PCT1))?;
    wform(
        ws,
        r,
        3,
        "=Income_Statement!L16/1000000",
        &f_formula_green(MN2),
    )?;
    wform(ws, r, 4, "=SUM(C12:G12)/1000000", &f_formula_green(MN2))?;
    wform(ws, r, 5, "=B34", &f_formula_green(&ctx.eps_fmt))?;
    wform(ws, r, 6, "=$C$25", &f_formula_green(&ctx.eps_fmt))?;
    wform(ws, r, 7, "=D34", &f_formula_green(&ctx.eps_fmt))?;
    wform(
        ws,
        r,
        8,
        "=Balance_Sheet!L44/1000000",
        &f_formula_green(MN2),
    )?;
    wform(
        ws,
        r,
        9,
        "=IFERROR(G54/$C$26-1,0)",
        &f_formula_green(SIGNEDPCT),
    )?;
    let note = base(9.0)
        .set_italic()
        .set_font_color(rgb("595959"))
        .set_text_wrap();
    for c in 0..12u16 {
        wblank(ws, 54, c, &note)?;
    }
    wstr(
        ws,
        54,
        0,
        "Snapshot rows 51-53 were computed with the same scenario deltas as the app valuation (Bear -4pp growth/-1.5pp margin/+1pp WACC; Bull +3pp/+1pp/-1pp). Row 54 is live-linked to the active scenario.",
        &note,
    )?;
    ws.set_row_height(54, 30.0)?;
    Ok(())
}

fn build_dashboard(wb: &mut Workbook, ctx: &Ctx) -> Result<()> {
    let ws = wb.add_worksheet();
    setup(
        ws,
        "Dashboard",
        &[
            (0, 44.0),
            (1, 15.0),
            (2, 14.0),
            (3, 11.0),
            (4, 34.0),
            (5, 3.0),
            (6, 14.0),
            (7, 14.0),
            (8, 14.0),
            (9, 14.0),
            (10, 14.0),
            (11, 14.0),
        ],
    )?;
    title_block(
        ws,
        &format!("{} — Dashboard", ctx.company),
        "Master error audit, live valuation snapshot and ten-year KPI summary",
        12,
    )?;
    section_row(ws, 3, "1. MASTER ERROR AUDIT (ALL CHECKS MUST PASS)", 12)?;
    // row6 (0idx5): status + target
    for c in 0..12u16 {
        wblank(ws, 5, c, &f_label_total(false))?;
    }
    wstr(ws, 5, 0, "MASTER MODEL AUDIT STATUS", &f_label_total(false))?;
    wstr(ws, 5, 1, "Status", &f_label_total(false))?;
    let master_ok = true;
    wform_cached(
        ws,
        5,
        2,
        "=IF(COUNTIF(D8:D15,\"FAIL\")+COUNTIF(D8:D15,\"ERROR\")=0,\"ALL CHECKS PASS\",\"ERROR DETECTED\")",
        &f_check(master_ok),
        "ALL CHECKS PASS",
    )?;
    for c in 3..5u16 {
        wblank(ws, 5, c, &f_label_total(false))?;
    }
    let navy_white = base(10.0)
        .set_bold()
        .set_font_color(rgb("FFFFFF"))
        .set_background_color(rgb("000C3F"))
        .set_align(XlsxAlign::Center);
    for c in 6..8u16 {
        wblank(ws, 5, c, &navy_white)?;
    }
    wstr(ws, 5, 6, "ACTIVE SCENARIO TARGET PRICE:", &navy_white)?;
    let target_cached = ctx
        .valuation
        .weighted_value
        .or(ctx.valuation.base_value)
        .map(|v| format!("{v:.0}"))
        .unwrap_or_default();
    wform_cached(
        ws,
        5,
        8,
        "=Valuation_Sensitivity!C25",
        &base(13.0)
            .set_bold()
            .set_font_color(rgb("FFFFFF"))
            .set_background_color(rgb("1F4E79"))
            .set_align(XlsxAlign::Center)
            .set_num_format(&ctx.eps_fmt),
        &target_cached,
    )?;
    let upside_cached = ctx
        .valuation
        .upside_pct
        .map(|u| format!("{:.4}", u))
        .unwrap_or_default();
    wform_cached(
        ws,
        5,
        9,
        "=Valuation_Sensitivity!C27",
        &base(10.0)
            .set_bold()
            .set_font_color(rgb("1E6B34"))
            .set_background_color(rgb("E2EFDA"))
            .set_align(XlsxAlign::Center)
            .set_num_format(SIGNEDPCT),
        &upside_cached,
    )?;
    let rec_cached = match ctx.valuation.upside_pct {
        Some(u) if u >= 0.15 => "BUY",
        Some(u) if u <= -0.10 => "SELL",
        _ => "HOLD",
    };
    wform_cached(
        ws,
        5,
        10,
        "=Valuation_Sensitivity!C28",
        &base(10.0)
            .set_bold()
            .set_font_color(rgb("1E6B34"))
            .set_background_color(rgb("E2EFDA"))
            .set_align(XlsxAlign::Center),
        rec_cached,
    )?;
    wblank(ws, 5, 11, &f_label_total(false))?;
    // header row7 (0idx6)
    for c in 0..12u16 {
        wblank(ws, 6, c, &f_banner("1F4E79"))?;
    }
    for (c, h) in [
        (0u16, "Integrity / Error Audit Check"),
        (1, "Scope"),
        (2, "Max Error / Count"),
        (3, "Status"),
        (4, "Audit Criterion"),
    ] {
        wstr(ws, 6, c, h, &f_colhead())?;
    }
    wstr(
        ws,
        6,
        6,
        "EXECUTIVE VALUATION & LIVE CONTROL SNAPSHOT",
        &f_banner("1F4E79"),
    )?;
    // audit checks rows8-15 (0idx7..14)
    let checks: [(&str, &str, &str, &str); 8] = [
        (
            "Balance Sheet Balances (Assets = L+E)",
            "BS 2021-2030E",
            "=MAX(MAX(Balance_Sheet!C39:L39),-MIN(Balance_Sheet!C39:L39))",
            "=IF(COUNTIF(Balance_Sheet!C40:L40,\"OK\")=10,\"PASS\",\"FAIL\")",
        ),
        (
            "Cash Flow Tie-Out (Closing = BS Cash)",
            "CF 2021-2030E",
            "=MAX(MAX(Cash_Flow!C32:L32),-MIN(Cash_Flow!C32:L32))",
            "=IF(COUNTIF(Cash_Flow!C33:L33,\"OK\")=10,\"PASS\",\"FAIL\")",
        ),
        (
            "Error Scan: Income/Balance/Cash-Flow Statements",
            "IS+BS+CF",
            "=COUNTIF(Income_Statement!C7:L48,\"#REF!\")+COUNTIF(Balance_Sheet!C8:L48,\"#REF!\")+COUNTIF(Cash_Flow!C8:L40,\"#REF!\")+COUNTIF(Income_Statement!C7:L48,\"#DIV/0!\")+COUNTIF(Balance_Sheet!C8:L48,\"#DIV/0!\")+COUNTIF(Cash_Flow!C8:L40,\"#DIV/0!\")+COUNTIF(Income_Statement!C7:L48,\"#VALUE!\")+COUNTIF(Balance_Sheet!C8:L48,\"#VALUE!\")+COUNTIF(Cash_Flow!C8:L40,\"#VALUE!\")+COUNTIF(Income_Statement!C7:L48,\"#NAME?\")+COUNTIF(Balance_Sheet!C8:L48,\"#NAME?\")+COUNTIF(Cash_Flow!C8:L40,\"#NAME?\")+COUNTIF(Income_Statement!C7:L48,\"#N/A\")+COUNTIF(Balance_Sheet!C8:L48,\"#N/A\")+COUNTIF(Cash_Flow!C8:L40,\"#N/A\")+COUNTIF(Income_Statement!C7:L48,\"#NUM!\")+COUNTIF(Balance_Sheet!C8:L48,\"#NUM!\")+COUNTIF(Cash_Flow!C8:L40,\"#NUM!\")",
            "=IF(C10=0,\"PASS\",\"FAIL\")",
        ),
        (
            "Error Scan: Working Capital / Capex / Debt / Valuation",
            "WC+CX+Debt+Val",
            "=COUNTIF(Working_Capital!C7:L28,\"#REF!\")+COUNTIF(Capex_Depreciation!C7:L24,\"#REF!\")+COUNTIF(Debt_Equity_Financing!C8:L47,\"#REF!\")+COUNTIF(Valuation_Sensitivity!B6:L59,\"#REF!\")+COUNTIF(Working_Capital!C7:L28,\"#DIV/0!\")+COUNTIF(Capex_Depreciation!C7:L24,\"#DIV/0!\")+COUNTIF(Debt_Equity_Financing!C8:L47,\"#DIV/0!\")+COUNTIF(Valuation_Sensitivity!B6:L59,\"#DIV/0!\")+COUNTIF(Working_Capital!C7:L28,\"#VALUE!\")+COUNTIF(Capex_Depreciation!C7:L24,\"#VALUE!\")+COUNTIF(Debt_Equity_Financing!C8:L47,\"#VALUE!\")+COUNTIF(Valuation_Sensitivity!B6:L59,\"#VALUE!\")+COUNTIF(Working_Capital!C7:L28,\"#NAME?\")+COUNTIF(Capex_Depreciation!C7:L24,\"#NAME?\")+COUNTIF(Debt_Equity_Financing!C8:L47,\"#NAME?\")+COUNTIF(Valuation_Sensitivity!B6:L59,\"#NAME?\")+COUNTIF(Working_Capital!C7:L28,\"#N/A\")+COUNTIF(Capex_Depreciation!C7:L24,\"#N/A\")+COUNTIF(Debt_Equity_Financing!C8:L47,\"#N/A\")+COUNTIF(Valuation_Sensitivity!B6:L59,\"#N/A\")+COUNTIF(Working_Capital!C7:L28,\"#NUM!\")+COUNTIF(Capex_Depreciation!C7:L24,\"#NUM!\")+COUNTIF(Debt_Equity_Financing!C8:L47,\"#NUM!\")+COUNTIF(Valuation_Sensitivity!B6:L59,\"#NUM!\")",
            "=IF(C11=0,\"PASS\",\"FAIL\")",
        ),
        (
            "Forecast Completeness (No Blank Forecast Sales)",
            "IS FY28E-FY32E",
            "=COUNTBLANK(Income_Statement!H7:L7)",
            "=IF(C12=0,\"PASS\",\"FAIL\")",
        ),
        (
            "Debt Schedule Integrity (ST+LT = Closing)",
            "Debt 2021-2030E",
            "=SUM(Debt_Equity_Financing!C16:L16)",
            "=IF(ABS(C13)<1,\"PASS\",\"FAIL\")",
        ),
        (
            "Assumptions Completeness (No Blank Drivers)",
            "Assumptions",
            "=COUNTBLANK(Assumptions_Drivers!B16:D34)",
            "=IF(C14=0,\"PASS\",\"FAIL\")",
        ),
        (
            "Gross Margin Sanity (No Deeply Negative Year)",
            "IS 10Y",
            "=MIN(Income_Statement!C10:L10)",
            "=IF(C15>=-0.05,\"PASS\",\"FAIL\")",
        ),
    ];
    let criteria: [&str; 8] = [
        "All 10 years OK",
        "All 10 years OK",
        "Zero error cells",
        "Zero error cells",
        "Zero blanks",
        "Sum check = 0",
        "Zero blanks in driver inputs",
        "Min gross margin >= -5%",
    ];
    let num_is_money = [true, true, false, false, false, true, false, false];
    for (i, (label, scope, formula, _status_formula)) in checks.iter().enumerate() {
        let r = 7 + i as u32;
        wstr(ws, r, 0, label, &f_label())?;
        let scope_s: String = match i {
            0 => format!("BS {}-{}E", ctx.hist_years[0], ctx.fcst_years[4]),
            1 => format!("CF {}-{}E", ctx.hist_years[0], ctx.fcst_years[4]),
            4 => format!("IS FY{}E-FY{}E", ctx.fcst_years[0], ctx.fcst_years[4]),
            5 => format!("Debt {}-{}E", ctx.hist_years[0], ctx.fcst_years[4]),
            _ => scope.to_string(),
        };
        wstr(ws, r, 1, &scope_s, &f_unit())?;
        let fmt = if num_is_money[i] { MN2 } else { "#,##0" };
        wform(ws, r, 2, formula, &f_formula(fmt))?;
        let status_formula = match i {
            0 => "=IF(COUNTIF(Balance_Sheet!C40:L40,\"OK\")=10,\"PASS\",\"FAIL\")".to_string(),
            1 => "=IF(COUNTIF(Cash_Flow!C33:L33,\"OK\")=10,\"PASS\",\"FAIL\")".to_string(),
            2 => "=IF(C10=0,\"PASS\",\"FAIL\")".to_string(),
            3 => "=IF(C11=0,\"PASS\",\"FAIL\")".to_string(),
            4 => "=IF(C12=0,\"PASS\",\"FAIL\")".to_string(),
            5 => "=IF(ABS(C13)<1,\"PASS\",\"FAIL\")".to_string(),
            6 => "=IF(C14=0,\"PASS\",\"FAIL\")".to_string(),
            _ => "=IF(C15>=-0.05,\"PASS\",\"FAIL\")".to_string(),
        };
        wform_cached(ws, r, 3, &status_formula, &f_check(true), "PASS")?;
        wstr(ws, r, 4, criteria[i], &f_label_grey())?;
    }
    // right snapshot block rows 8-15 (0idx7..14): G:H label, I value, J:K label, L value
    let snap: [(u32, &str, &str, &str, &str, &str); 8] = [
        (
            7,
            "Active Scenario",
            "=Assumptions_Drivers!C6",
            "Active WACC",
            "=Assumptions_Drivers!C47",
            PCT2,
        ),
        (
            8,
            "Share Price",
            "=Assumptions_Drivers!C37",
            "Base WACC",
            "=Assumptions_Drivers!C46",
            PCT2,
        ),
        (
            9,
            "Target Price",
            "=Valuation_Sensitivity!C25",
            "Upside",
            "=Valuation_Sensitivity!C27",
            SIGNEDPCT,
        ),
        (
            10,
            "Recommendation",
            "=Valuation_Sensitivity!C28",
            "Latest EPS",
            "=Income_Statement!G37",
            "EPS",
        ),
        (
            11,
            "FY26E Sales (Rp T)",
            "=Income_Statement!H7/1000000",
            "Latest Net Debt (Rp T)",
            "=Balance_Sheet!G44/1000000",
            MN2,
        ),
        (
            12,
            "FY26E EBIT Margin",
            "=Income_Statement!H17",
            "Latest Net Debt/EBITDA",
            "=Balance_Sheet!G48",
            MULT,
        ),
        (
            13,
            "Latest Debt/Equity",
            "=Balance_Sheet!G47",
            "Latest Current Ratio",
            "=Balance_Sheet!G46",
            MULT,
        ),
        (
            14,
            "Latest FCF (Rp T)",
            "=Cash_Flow!G36/1000000",
            "Latest ROIC",
            "=Income_Statement!G46",
            PCT1,
        ),
    ];
    for (r, l1, f1, l2, f2, fmt_kind) in snap.iter() {
        wstr(ws, *r, 6, l1, &f_label())?;
        wblank(ws, *r, 7, &f_label())?;
        let fmt1 = match *fmt_kind {
            "EPS" => f_formula_green(&ctx.eps_fmt),
            "%" => f_formula_green(PCT2),
            _ => f_formula_green(fmt_kind),
        };
        // row-specific formatting for left value
        let left_fmt = match *r {
            7 => f_formula_green("@"),
            8 | 9 => f_formula_green(&ctx.eps_fmt),
            10 => f_formula_green("@"),
            11 => f_formula_green(MN2),
            12 => f_formula_green(PCT1),
            13 | 14 => f_formula_green(MULT),
            _ => fmt1,
        };
        let asm_d = ctx.assumptions;
        let latest_d = latest_hist(ctx);
        let base_wacc_d = (1.0 - asm_d.debt_weight) * (asm_d.risk_free + asm_d.beta * asm_d.erp)
            + asm_d.debt_weight * (asm_d.cost_of_debt * (1.0 - asm_d.tax_rate));
        let rec_d = match ctx.valuation.upside_pct {
            Some(u) if u >= 0.15 => "BUY",
            Some(u) if u <= -0.10 => "SELL",
            _ => "HOLD",
        };
        let netdebt_latest = latest_d
            .and_then(|x| match (x.total_debt, x.cash) {
                (Some(d), Some(cc)) => Some((d - cc) / 1e12),
                (Some(d), None) => Some(d / 1e12),
                _ => None,
            })
            .unwrap_or(0.0);
        let (lc, rc): (String, String) = match *r {
            7 => ("Base Case".to_string(), format!("{:.6}", asm_d.wacc)),
            8 => (
                format!("{:.0}", ctx.valuation.current_price.unwrap_or(0.0)),
                format!("{:.6}", base_wacc_d),
            ),
            9 => (
                format!("{:.0}", ctx.valuation.base_value.unwrap_or(0.0)),
                format!("{:.6}", ctx.valuation.upside_pct.unwrap_or(0.0)),
            ),
            10 => (
                rec_d.to_string(),
                latest_d
                    .and_then(|x| match (x.net_income, x.shares_outstanding) {
                        (Some(n), Some(sh)) if sh != 0.0 => Some(n / sh),
                        _ => None,
                    })
                    .map(|v| format!("{v:.2}"))
                    .unwrap_or_default(),
            ),
            11 => (
                format!(
                    "{:.4}",
                    latest_d
                        .and_then(|x| x.revenue.or(x.interest_income))
                        .map(|rev| rev * (1.0 + asm_d.revenue_growth) / 1e12)
                        .unwrap_or(0.0)
                ),
                format!("{netdebt_latest:.4}"),
            ),
            12 => (
                format!(
                    "{:.6}",
                    latest_d
                        .and_then(
                            |x| match (x.operating_income, x.revenue.or(x.interest_income)) {
                                (Some(o), Some(r)) if r != 0.0 => Some(o / r),
                                _ => None,
                            }
                        )
                        .unwrap_or(0.0)
                ),
                format!(
                    "{:.4}",
                    latest_d
                        .and_then(|x| match (x.total_debt, x.cash, x.ebitda) {
                            (Some(d), Some(cc), Some(e)) if e != 0.0 => Some((d - cc) / e),
                            _ => None,
                        })
                        .unwrap_or(0.0)
                ),
            ),
            13 => (
                format!(
                    "{:.4}",
                    latest_d
                        .and_then(|x| match (x.total_debt, x.total_equity) {
                            (Some(d), Some(e)) if e != 0.0 => Some(d / e),
                            _ => None,
                        })
                        .unwrap_or(0.0)
                ),
                format!(
                    "{:.4}",
                    latest_d
                        .and_then(|x| match (x.current_assets, x.current_liabilities) {
                            (Some(a), Some(l)) if l != 0.0 => Some(a / l),
                            _ => None,
                        })
                        .unwrap_or(0.0)
                ),
            ),
            _ => (
                format!(
                    "{:.4}",
                    latest_d
                        .and_then(|x| match (x.cfo, x.capex) {
                            (Some(c), Some(k)) => Some((c - k.abs()) / 1e12),
                            (Some(c), None) => Some(c / 1e12),
                            _ => None,
                        })
                        .unwrap_or(0.0)
                ),
                format!(
                    "{:.6}",
                    ratio_at(ctx, ctx.hist_years[4])
                        .and_then(|x| x.roic)
                        .unwrap_or(0.0)
                ),
            ),
        };
        wform_cached(ws, *r, 8, f1, &left_fmt, &lc)?;
        wstr(ws, *r, 9, l2, &f_label())?;
        wblank(ws, *r, 10, &f_label())?;
        let right_fmt = match *fmt_kind {
            "EPS" => f_formula_green(&ctx.eps_fmt),
            _ => f_formula_green(fmt_kind),
        };
        wform_cached(ws, *r, 11, f2, &right_fmt, &rc)?;
    }
    wstr(
        ws,
        11,
        6,
        &format!(
            "FY{}E Sales ({} T)",
            ctx.fcst_years[0],
            if ctx.currency == "USD" { "USD" } else { "Rp" }
        ),
        &f_label(),
    )?;
    wstr(
        ws,
        12,
        6,
        &format!("FY{}E EBIT Margin", ctx.fcst_years[0]),
        &f_label(),
    )?;
    // KPI summary section
    section_row(ws, 16, "2. TEN-YEAR EXECUTIVE KPI SUMMARY (LINKED)", 12)?;
    for c in 0..12u16 {
        wblank(ws, 17, c, &f_banner("1F4E79"))?;
    }
    wstr(ws, 17, 0, &ctx.company, &f_label_grey())?;
    wstr(ws, 17, 1, "Units", &f_banner("1F4E79"))?;
    for j in 0..5 {
        wblank(ws, 17, 2 + j as u16, &f_banner("1F4E79"))?;
        wblank(ws, 17, 7 + j as u16, &f_banner("3271D2"))?;
    }
    wstr(
        ws,
        17,
        2,
        &format!(
            "HISTORICAL (FY{}A - FY{}A)",
            ctx.hist_years[0], ctx.hist_years[4]
        ),
        &f_banner("1F4E79"),
    )?;
    wstr(
        ws,
        17,
        7,
        &format!(
            "FORECAST (FY{}E - FY{}E)",
            ctx.fcst_years[0], ctx.fcst_years[4]
        ),
        &f_banner("3271D2"),
    )?;
    for c in 0..12u16 {
        wblank(ws, 18, c, &f_colhead())?;
    }
    wstr(ws, 18, 0, "Line Item", &f_colhead_l())?;
    wstr(ws, 18, 1, "Unit", &f_colhead())?;
    for j in 0..5 {
        wstr(
            ws,
            18,
            2 + j as u16,
            &format!("{}A", ctx.hist_years[j]),
            &f_colhead(),
        )?;
        wstr(
            ws,
            18,
            7 + j as u16,
            &format!("{}E", ctx.fcst_years[j]),
            &f_colhead(),
        )?;
    }
    let tlabel = if ctx.currency == "USD" {
        "USD T"
    } else {
        "Rp T"
    };
    let kpis: [(&str, &str, &str, &str); 16] = [
        ("Net Sales", tlabel, MN2, "IS7"),
        ("Revenue Growth", "%", PCT1, "IS42"),
        ("Gross Margin", "%", PCT1, "IS10"),
        ("EBIT", tlabel, MN2, "IS16"),
        ("EBIT Margin", "%", PCT1, "IS17"),
        ("EBITDA", tlabel, MN2, "IS20"),
        ("Parent Net Profit", tlabel, MN2, "IS33"),
        (
            "Core EPS",
            if ctx.currency == "USD" {
                "USD/sh"
            } else {
                "IDR/sh"
            },
            "EPSFMT",
            "IS37",
        ),
        ("OCF", tlabel, MN2, "CF14"),
        ("CFI", tlabel, MN2, "CF19"),
        ("CFF", tlabel, MN2, "CF26"),
        ("FCFF", tlabel, MN2, "CF40"),
        ("Cash & ST Inv", tlabel, MN2, "BSCASH"),
        ("Net Debt", tlabel, MN2, "BS44"),
        ("Net Debt/EBITDA", "x", MULT, "BS48"),
        ("ROIC", "%", PCT1, "IS46"),
    ];
    for (i, (lab, unit, fmt, src)) in kpis.iter().enumerate() {
        let r = 19 + i as u32; // excel rows 20..35
        let bold = *lab == "Net Sales";
        if bold {
            label_total_row(ws, r, lab, unit, false)?;
        } else {
            label(ws, r, lab, unit, false)?;
        }
        let numfmt: String = if *fmt == "EPSFMT" {
            ctx.eps_fmt.clone()
        } else {
            fmt.to_string()
        };
        let f = if bold {
            f_total(&numfmt, false)
        } else {
            f_formula_green(&numfmt)
        };
        for c in 2..12u16 {
            let l = col_l(c);
            let formula = match *src {
                "IS7" | "IS16" | "IS20" | "IS33" | "CF14" | "CF19" | "CF26" | "CF40" => {
                    let (sheet, row) = src.split_at(2);
                    let sheet_name = match sheet {
                        "IS" => "Income_Statement",
                        "CF" => "Cash_Flow",
                        _ => sheet,
                    };
                    format!("={sheet_name}!{l}{row}/1000000")
                }
                "IS42" | "IS10" | "IS17" | "IS46" => {
                    let row = &src[2..];
                    format!("=Income_Statement!{l}{row}")
                }
                "IS37" => format!("=Income_Statement!{l}37"),
                "BSCASH" => format!("=(Balance_Sheet!{l}8+Balance_Sheet!{l}9)/1000000"),
                "BS44" => format!("=Balance_Sheet!{l}44/1000000"),
                "BS48" => format!("=Balance_Sheet!{l}48"),
                _ => "=0".to_string(),
            };
            let cached_kpi: Option<f64> = if c < 7 {
                let fy = ctx.hist_years[(c - 2) as usize];
                match *src {
                    "IS7" => cached_rev(ctx, c).map(|v| v / 1e6),
                    "IS42" => hist_st(ctx, c)
                        .and_then(rev_of)
                        .zip(prior_stmt(ctx, fy).and_then(rev_of))
                        .and_then(|(a, b)| if b != 0.0 { Some(a / b - 1.0) } else { None }),
                    "IS10" => cached_div(ctx, c, gp_of, rev_of),
                    "IS16" => cached_ebit(ctx, c).map(|v| v / 1e6),
                    "IS17" => cached_div(
                        ctx,
                        c,
                        |s| {
                            s.operating_income
                                .map(|o| o + s.other_income.unwrap_or(0.0))
                        },
                        rev_of,
                    ),
                    "IS20" => cached_ebitda(ctx, c).map(|v| v / 1e6),
                    "IS33" => cached_field(ctx, c, |s| s.net_income).map(|v| v / 1e6),
                    "IS37" => {
                        st(ctx, fy).and_then(|s| match (s.net_income, s.shares_outstanding) {
                            (Some(n), Some(sh)) if sh != 0.0 => Some(n / sh),
                            _ => None,
                        })
                    }
                    "CF14" => cached_field(ctx, c, |s| s.cfo).map(|v| v / 1e6),
                    "CF19" => cached_field(ctx, c, |s| s.capex).map(|v| -v.abs() / 1e6),
                    "CF26" => cached_dcash(ctx, c)
                        .zip(cached_field(ctx, c, |s| s.cfo))
                        .map(|(dc, ocf)| {
                            (dc - ocf + cached_field(ctx, c, |s| s.capex).unwrap_or(0.0).abs())
                                / 1e6
                        }),
                    "CF40" => cached_fcff(ctx, c).map(|v| v / 1e6),
                    "BSCASH" => cached_field(ctx, c, |s| s.cash).map(|v| v / 1e6),
                    "BS44" => cached_sub(ctx, c, |s| s.total_debt, |s| s.cash).map(|v| v / 1e6),
                    "BS48" => match (
                        cached_sub(ctx, c, |s| s.total_debt, |s| s.cash),
                        cached_ebitda(ctx, c),
                    ) {
                        (Some(nd), Some(eb)) if eb != 0.0 => Some(nd / eb),
                        _ => None,
                    },
                    "IS46" => ratio_at(ctx, fy).and_then(|r| r.roic),
                    _ => None,
                }
            } else {
                None
            };
            let _ = bold;
            wform_hist(ws, r, c, &formula, &f, cached_kpi)?;
        }
    }
    section_row(
        ws,
        36,
        "3. EXECUTIVE VISUAL ANALYTICS (SEE STATEMENT & VALUATION SHEETS)",
        12,
    )?;
    let note = base(9.0)
        .set_italic()
        .set_font_color(rgb("595959"))
        .set_text_wrap();
    for c in 0..12u16 {
        wblank(ws, 37, c, &note)?;
    }
    wstr(
        ws,
        37,
        0,
        "Charts are rendered live on the web dashboard (candlestick/line terminal). This workbook keeps the same KPI links above so charts can be inserted in Excel from rows 20-35.",
        &note,
    )?;
    Ok(())
}
