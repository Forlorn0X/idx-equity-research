#!/usr/bin/env python3
"""Render clean institutional multi-page PDF filing dossiers from verified JSON data using PyMuPDF Story.

Usage:
    pdf_render.py <payload.json> <output.pdf>
"""
from __future__ import annotations

import html
import json
import os
import re
import sys
from typing import Any, Dict, List, Optional

import pymupdf


CSS = """
* { box-sizing: border-box; }
body {
    font-family: Helvetica, Arial, sans-serif;
    font-size: 9pt;
    line-height: 1.42;
    color: #16181d;
    margin: 0;
    padding: 0;
}
.hero {
    border-bottom: 2px solid #16181d;
    padding-bottom: 10pt;
    margin-bottom: 14pt;
}
.eyebrow {
    font-size: 7.5pt;
    font-weight: bold;
    letter-spacing: 0.9pt;
    text-transform: uppercase;
    color: #5b6370;
    margin-bottom: 3pt;
}
h1 {
    font-size: 16pt;
    font-weight: bold;
    margin: 0 0 4pt 0;
    color: #0e1014;
}
.subtitle {
    font-size: 9pt;
    color: #4b5260;
    margin: 0 0 6pt 0;
}
.meta-row {
    font-size: 8pt;
    color: #525965;
    margin-top: 4pt;
}
.meta-row b { color: #16181d; }
.kpi-grid {
    width: 100%;
    border-collapse: separate;
    border-spacing: 0;
    margin: 10pt 0 14pt 0;
}
.kpi-grid th {
    width: 20%;
    font-size: 7pt;
    font-weight: normal;
    text-transform: uppercase;
    letter-spacing: 0.5pt;
    color: #5f6775;
    text-align: left;
    padding: 5pt 8pt 2pt 8pt;
    border: none;
    border-bottom: 1px solid #d7dce2;
}
.kpi-grid td {
    width: 20%;
    padding: 0 8pt 6pt 8pt;
    vertical-align: top;
    border: none;
    border-bottom: 1px solid #d7dce2;
    font-size: 10.5pt;
    font-weight: bold;
    color: #111318;
}
h2 {
    font-size: 11pt;
    font-weight: bold;
    color: #111318;
    border-bottom: 1px solid #cfd5dd;
    padding-bottom: 3pt;
    margin: 15pt 0 7pt 0;
    page-break-after: avoid;
}
h3 {
    font-size: 9.5pt;
    font-weight: bold;
    color: #1d222b;
    margin: 10pt 0 4pt 0;
    page-break-after: avoid;
}
table.fin {
    width: 100%;
    /* Separate borders keep PyMuPDF from painting a stale row background
       at the wrong cursor position when a table crosses a page break. */
    border-collapse: separate;
    border-spacing: 0;
    margin: 6pt 0 12pt 0;
    font-size: 7.5pt;
}
table.fin th {
    background-color: transparent;
    color: #16181d;
    font-weight: bold;
    text-align: left;
    padding: 4.2pt 4.5pt;
    border: none;
    border-bottom: 2px solid #16181d;
}
table.fin th.num, table.fin td.num {
    text-align: right;
}
table.fin td {
    padding: 3.6pt 4.5pt;
    border-bottom: 1px solid #e1e5eb;
    vertical-align: top;
}
table.fin tr.alt td {
    /* Flat rows: PyMuPDF can repaint zebra fills at stale cursor positions
       when a table crosses a page break. */
    background-color: transparent;
}
table.fin tr.total td {
    font-weight: bold;
    background-color: transparent;
    border-top: 1.5px solid #b8c0cc;
    border-bottom: 1.5px solid #2b303a;
}
table.fin tr.sub td {
    font-style: italic;
    color: #4b5260;
}
.badge {
    display: inline-block;
    padding: 1.5pt 5pt;
    font-size: 7pt;
    font-weight: bold;
    text-transform: uppercase;
    border-radius: 2pt;
    border: 1px solid #c5cbd3;
    background-color: #eff1f4;
    color: #2c323d;
}
.badge-green {
    background-color: #e6f6ec;
    border-color: #82cca0;
    color: #166534;
}
.badge-red {
    background-color: #fdecec;
    border-color: #e59a9a;
    color: #991b1b;
}
.badge-amber {
    background-color: #fef6e4;
    border-color: #e2be6c;
    color: #92400e;
}
.prose p {
    margin: 0 0 6.5pt 0;
    text-align: left;
    font-size: 8.8pt;
    line-height: 1.46;
    color: #1f242d;
}
.callout {
    border-left: 3px solid #16181d;
    background-color: #f6f7f9;
    padding: 7pt 10pt;
    margin: 8pt 0 12pt 0;
    font-size: 8.5pt;
}
.muted { color: #5f6775; }
.small { font-size: 7.8pt; }
"""


def esc(v: Any) -> str:
    """Escape text for HTML and drop replacement characters left by old
    PDF extractions, so the report never prints U+FFFD boxes."""
    s = "" if v is None else str(v)
    s = s.replace("\ufffd?", "\u2014").replace("\ufffd", "")
    return html.escape(s, quote=True)


def safe_url(u: Optional[str]) -> Optional[str]:
    if not u:
        return None
    s = str(u).strip()
    if s.startswith("https://") or s.startswith("http://"):
        return s
    return None


def fmt_num(v: Optional[float], digits: int = 1, suffix: str = "") -> str:
    if v is None:
        return "—"
    try:
        fv = float(v)
        if fv != fv:  # NaN
            return "—"
    except Exception:
        return "—"
    if fv < 0:
        return f"({abs(fv):,.{digits}f}){suffix}"
    return f"{fv:,.{digits}f}{suffix}"


def fmt_pct(v: Optional[float], digits: int = 1) -> str:
    if v is None:
        return "—"
    try:
        fv = float(v) * 100.0
        if fv != fv:
            return "—"
    except Exception:
        return "—"
    return f"{fv:,.{digits}f}%"


def fmt_money_scaled(v: Optional[float], div: float, digits: int = 1) -> str:
    if v is None:
        return "—"
    try:
        fv = float(v) / div
        if fv != fv:
            return "—"
    except Exception:
        return "—"
    if fv < 0:
        return f"({abs(fv):,.{digits}f})"
    return f"{fv:,.{digits}f}"


def split_paragraphs(raw: str, max_chars: int = 24000) -> List[str]:
    text = (raw or "").strip()
    if not text:
        return []
    text = text[:max_chars]
    # Normalize line breaks first; if it's a single dense blob from HTML/PDF extraction,
    # break nicely at sentence boundaries every ~420-650 chars.
    text = re.sub(r"\r\n?", "\n", text)
    if "\n\n" in text:
        raw_paras = [re.sub(r"\s+", " ", p).strip() for p in text.split("\n\n")]
        paras = [p for p in raw_paras if len(p) > 20]
    else:
        flat = re.sub(r"\s+", " ", text).strip()
        sentences = re.split(r"(?<=[.!?])\s+(?=[A-Z0-9\"(])", flat)
        paras = []
        buf: List[str] = []
        cur_len = 0
        for sent in sentences:
            s = sent.strip()
            if not s:
                continue
            if cur_len + len(s) > 540 and buf:
                paras.append(" ".join(buf))
                buf = [s]
                cur_len = len(s)
            else:
                buf.append(s)
                cur_len += len(s) + 1
        if buf:
            paras.append(" ".join(buf))
    return paras


def badge_html(label: str, status: str) -> str:
    st = (status or "").lower()
    cls = "badge"
    if st in ("verified", "green", "positive", "low"):
        cls = "badge badge-green"
    elif st in ("contradicted", "red", "high", "negative"):
        cls = "badge badge-red"
    elif st in ("amber", "warning", "medium", "moderate"):
        cls = "badge badge-amber"
    return f'<span class="{cls}">{esc(label)}</span>'


def narrative_bullets(items: Any, limit: int = 4) -> List[str]:
    if not isinstance(items, list):
        return []
    out: List[str] = []
    for item in items[:limit]:
        s = str(item).strip()
        if s:
            out.append(s)
    return out


def narrative_note(nar: Dict[str, Any]) -> str:
    """Provenance line: say plainly whether the prose is AI-assisted."""
    src = str(nar.get("source") or "").lower()
    model = str(nar.get("model") or "").strip()
    if src in ("ai", "hybrid"):
        label = f"AI-assisted synthesis ({esc(model)})" if model else "AI-assisted synthesis"
        detail = "every figure substituted from verified calculations"
        if src == "hybrid":
            detail += " · sections without verified support use deterministic text"
        return f'<p class="muted small">{label} · {detail}.</p>'
    if src == "deterministic":
        return '<p class="muted small">Deterministic synthesis from verified figures.</p>'
    return ""


def build_financial_html(data: Dict[str, Any]) -> str:
    ticker = data.get("ticker", "")
    name = data.get("name", ticker)
    market = data.get("market", "")
    sector = data.get("sector", "")
    currency = data.get("currency", "USD")
    is_idr = currency.upper() == "IDR"
    unit_div = 1e9 if is_idr else 1e6
    unit_lbl = "IDR Billions" if is_idr else f"{currency} Millions"
    price = data.get("price")
    pe = data.get("pe")
    pbv = data.get("pbv")
    ev_ebitda = data.get("ev_ebitda")
    roe = data.get("roe")
    source_summary = data.get("source_summary", "Verified Filings")
    sec_url = safe_url(data.get("sec_url"))

    all_stmts: List[Dict[str, Any]] = data.get("statements") or []
    ratios: List[Dict[str, Any]] = data.get("ratios") or []
    flags: List[Dict[str, Any]] = data.get("flags") or []
    peers: List[Dict[str, Any]] = data.get("peers") or []

    # Ratios in Rust are index-aligned with statements
    ratio_by_yr = {}
    for s, r in zip(all_stmts, ratios):
        if s.get("fiscal_year") is not None:
            ratio_by_yr[s.get("fiscal_year")] = r
    stmts = sorted(all_stmts, key=lambda s: s.get("fiscal_year", 0))[-5:]

    fy_span = (
        f"FY{stmts[0].get('fiscal_year')}–FY{stmts[-1].get('fiscal_year')}"
        if stmts
        else "No periods loaded"
    )

    parts: List[str] = []
    parts.append(f"""
    <div class="hero">
      <div class="eyebrow">Audited Financial Statements Dossier · Layer 1</div>
      <h1>{esc(ticker)} — {esc(name)}</h1>
      <p class="subtitle">{esc(market)} · Sector: {esc(sector)} · Reporting Currency: {esc(currency)} · Figures in {esc(unit_lbl)} (except per-share &amp; ratios)</p>
      <div class="meta-row">
        <b>Coverage:</b> {esc(fy_span)} ({len(stmts)} fiscal years) &nbsp;|&nbsp;
        <b>Primary Source:</b> {esc(source_summary)} &nbsp;|&nbsp;
        <b>Generated:</b> {esc(data.get('generated_at', ''))}
        {f'<br><b>Official SEC Filing:</b> <a href="{esc(sec_url)}">{esc(sec_url)}</a>' if sec_url else ''}
      </div>
    </div>
    """)

    # KPI strip
    price_s = (
        f"{currency} {fmt_num(price, 0 if is_idr else 2)}" if price is not None else "—"
    )
    parts.append(f"""
    <table class="kpi-grid">
      <thead>
        <tr>
          <th>Last Price</th>
          <th>P/E Ratio</th>
          <th>Price / Book</th>
          <th>EV / EBITDA</th>
          <th>Latest ROE</th>
        </tr>
      </thead>
      <tbody>
        <tr>
          <td>{esc(price_s)}</td>
          <td>{esc(fmt_num(pe, 1, 'x'))}</td>
          <td>{esc(fmt_num(pbv, 2, 'x'))}</td>
          <td>{esc(fmt_num(ev_ebitda, 1, 'x'))}</td>
          <td>{esc(fmt_pct(roe, 1))}</td>
        </tr>
      </tbody>
    </table>
    """)

    if not stmts:
        parts.append('<div class="callout">No historical financial statements are stored in the local database yet. Click <b>Auto-download filings</b> or upload an audited PDF to populate Layer 1 statements.</div>')
        return "\n".join(parts)

    yr_headers = "".join(f'<th class="num">FY{esc(s.get("fiscal_year"))}</th>' for s in stmts)

    def render_stmt_table(title: str, rows_spec: List[tuple]) -> str:
        out = [f"<h2>{esc(title)} <span class=\"muted small\">({esc(unit_lbl)})</span></h2>"]
        out.append('<table class="fin"><thead><tr><th>Line Item</th>' + yr_headers + "</tr></thead><tbody>")
        for idx, spec in enumerate(rows_spec):
            label, getter, kind_row = spec
            vals = [getter(s) for s in stmts]
            if all(v is None for v in vals):
                continue
            cls = ""
            if kind_row == "total":
                cls = ' class="total"'
            elif kind_row == "sub":
                cls = ' class="sub"'
            elif idx % 2 == 1:
                cls = ' class="alt"'
            cells = []
            for v in vals:
                if kind_row == "pct":
                    cells.append(f'<td class="num">{esc(fmt_pct(v, 1))}</td>')
                elif kind_row == "eps":
                    cells.append(f'<td class="num">{esc(fmt_num(v, 0 if is_idr else 2))}</td>')
                elif kind_row == "shares":
                    cells.append(f'<td class="num">{esc(fmt_money_scaled(v, 1e6, 1))}</td>')
                elif kind_row == "ratio":
                    cells.append(f'<td class="num">{esc(fmt_num(v, 2, "x"))}</td>')
                else:
                    cells.append(f'<td class="num">{esc(fmt_money_scaled(v, unit_div, 1))}</td>')
            out.append(f"<tr{cls}><td>{esc(label)}</td>" + "".join(cells) + "</tr>")
        out.append("</tbody></table>")
        return "\n".join(out)

    # 1. Income Statement
    parts.append(render_stmt_table(
        "Consolidated Income Statement",
        [
            ("Revenue / Net Sales", lambda s: s.get("revenue") or s.get("interest_income"), "total"),
            ("Cost of Revenue / COGS", lambda s: s.get("cogs"), "norm"),
            ("Gross Profit", lambda s: s.get("gross_profit") or (
                (s["revenue"] - abs(s["cogs"])) if s.get("revenue") is not None and s.get("cogs") is not None else None
            ), "total"),
            ("Operating Expenses", lambda s: s.get("operating_expense"), "norm"),
            ("Operating Income (EBIT)", lambda s: s.get("operating_income"), "total"),
            ("Depreciation & Amortization", lambda s: s.get("depreciation"), "norm"),
            ("EBITDA", lambda s: s.get("ebitda"), "total"),
            ("Interest Income", lambda s: s.get("interest_income"), "norm"),
            ("Interest Expense", lambda s: s.get("interest_expense"), "norm"),
            ("Other Operating / Non-Op Income", lambda s: s.get("other_income"), "norm"),
            ("Income Before Tax (EBT)", lambda s: s.get("pretax_income"), "norm"),
            ("Income Tax Expense", lambda s: s.get("tax_expense"), "norm"),
            ("Net Income", lambda s: s.get("net_income"), "total"),
            ("Diluted Shares (Millions)", lambda s: s.get("shares_outstanding"), "shares"),
            ("Earnings Per Share (EPS)", lambda s: (
                s["net_income"] / s["shares_outstanding"]
                if s.get("net_income") is not None
                and s.get("shares_outstanding") and s["shares_outstanding"] > 0
                else None
            ), "eps"),
        ],
    ))

    # 2. Balance Sheet
    parts.append(render_stmt_table(
        "Consolidated Balance Sheet",
        [
            ("Cash & Cash Equivalents", lambda s: s.get("cash"), "norm"),
            ("Trade Receivables", lambda s: s.get("receivables"), "norm"),
            ("Inventories", lambda s: s.get("inventory"), "norm"),
            ("Current Assets", lambda s: s.get("current_assets"), "norm"),
            ("Net Fixed Assets (PP&E)", lambda s: s.get("net_ppe"), "norm"),
            ("Loans Gross (Banks)", lambda s: s.get("loans"), "norm"),
            ("Total Assets", lambda s: s.get("total_assets"), "total"),
            ("Trade Payables", lambda s: s.get("payables"), "norm"),
            ("Current Liabilities", lambda s: s.get("current_liabilities"), "norm"),
            ("Total Debt", lambda s: s.get("total_debt"), "norm"),
            ("Customer Deposits (Banks)", lambda s: s.get("deposits"), "norm"),
            ("Total Liabilities", lambda s: s.get("total_liabilities"), "total"),
            ("Total Shareholders' Equity", lambda s: s.get("total_equity"), "total"),
        ],
    ))

    # 3. Cash Flow Statement
    parts.append(render_stmt_table(
        "Consolidated Cash Flow Statement",
        [
            ("Cash Flow from Operations (CFO)", lambda s: s.get("cfo"), "total"),
            ("Capital Expenditure (CapEx)", lambda s: s.get("capex"), "norm"),
            ("Free Cash Flow (CFO − |CapEx|)", lambda s: (
                s["cfo"] - abs(s["capex"]) if s.get("cfo") is not None and s.get("capex") is not None
                else s.get("cfo")
            ), "total"),
            ("Dividends Paid", lambda s: s.get("dividends_paid"), "norm"),
        ],
    ))

    # 4. Key Ratios
    if ratios:
        parts.append(render_stmt_table(
            "Profitability, Returns & Leverage Ratios",
            [
                ("Revenue Growth (YoY)", lambda s: ratio_by_yr.get(s.get("fiscal_year"), {}).get("revenue_growth"), "pct"),
                ("Gross Margin", lambda s: ratio_by_yr.get(s.get("fiscal_year"), {}).get("gross_margin"), "pct"),
                ("Operating Margin", lambda s: ratio_by_yr.get(s.get("fiscal_year"), {}).get("operating_margin"), "pct"),
                ("EBITDA Margin", lambda s: ratio_by_yr.get(s.get("fiscal_year"), {}).get("ebitda_margin"), "pct"),
                ("Net Profit Margin", lambda s: ratio_by_yr.get(s.get("fiscal_year"), {}).get("net_margin"), "pct"),
                ("Return on Equity (ROE)", lambda s: ratio_by_yr.get(s.get("fiscal_year"), {}).get("roe"), "pct"),
                ("Return on Assets (ROA)", lambda s: ratio_by_yr.get(s.get("fiscal_year"), {}).get("roa"), "pct"),
                ("Return on Invested Capital (ROIC)", lambda s: ratio_by_yr.get(s.get("fiscal_year"), {}).get("roic"), "pct"),
                ("Current Ratio", lambda s: ratio_by_yr.get(s.get("fiscal_year"), {}).get("current_ratio"), "ratio"),
                ("Debt / Equity", lambda s: ratio_by_yr.get(s.get("fiscal_year"), {}).get("debt_to_equity"), "ratio"),
                ("Net Debt / EBITDA", lambda s: ratio_by_yr.get(s.get("fiscal_year"), {}).get("net_debt_ebitda"), "ratio"),
                ("CFO / Net Income (Cash Conversion)", lambda s: ratio_by_yr.get(s.get("fiscal_year"), {}).get("cash_conversion"), "ratio"),
            ],
        ))

    # 5. Financial Quality Flags
    if flags:
        parts.append("<h2>Automated Financial Quality Checks</h2>")
        parts.append('<table class="fin"><thead><tr><th style="width:16%">Severity</th><th style="width:26%">Flag</th><th>Diagnostic Evidence</th></tr></thead><tbody>')
        for idx, fl in enumerate(flags):
            cls = ' class="alt"' if idx % 2 == 1 else ""
            sev = fl.get("severity", "info")
            title = fl.get("title") or fl.get("code") or ""
            detail = fl.get("detail") or fl.get("message_en") or fl.get("message_id") or ""
            parts.append(
                f"<tr{cls}><td>{badge_html(sev, sev)}</td>"
                f"<td><b>{esc(title)}</b></td>"
                f"<td>{esc(detail)}</td></tr>"
            )
        parts.append("</tbody></table>")

    # 6. Industry Peers
    if peers:
        parts.append("<h2>Industry Peer Benchmark</h2>")
        parts.append('<table class="fin"><thead><tr><th>Ticker</th><th>Company</th><th class="num">Price</th><th class="num">P/E</th><th class="num">PBV</th><th class="num">EV/EBITDA</th><th class="num">ROE</th><th class="num">Net Margin</th></tr></thead><tbody>')
        for idx, p in enumerate(peers[:8]):
            cls = ' class="alt"' if idx % 2 == 1 else ""
            parts.append(
                f"<tr{cls}><td><b>{esc(p.get('ticker'))}</b></td>"
                f"<td>{esc(p.get('name', ''))}</td>"
                f'<td class="num">{esc(fmt_num(p.get("price"), 2))}</td>'
                f'<td class="num">{esc(fmt_num(p.get("pe"), 1, "x"))}</td>'
                f'<td class="num">{esc(fmt_num(p.get("pbv"), 2, "x"))}</td>'
                f'<td class="num">{esc(fmt_num(p.get("ev_ebitda"), 1, "x"))}</td>'
                f'<td class="num">{esc(fmt_pct(p.get("roe"), 1))}</td>'
                f'<td class="num">{esc(fmt_pct(p.get("net_margin"), 1))}</td></tr>'
            )
        parts.append("</tbody></table>")

    return "\n".join(parts)


def build_annual_html(data: Dict[str, Any]) -> str:
    ticker = data.get("ticker", "")
    name = data.get("name", ticker)
    market = data.get("market", "")
    sector = data.get("sector", "")
    sec_url = safe_url(data.get("sec_url"))
    sec_form = data.get("sec_form") or ("Form 10-K" if market == "US" else "Annual Report")
    sec_date = data.get("sec_filing_date") or ""
    claims: List[Dict[str, Any]] = data.get("claims") or []
    mda_text = data.get("mda_text") or ""
    risk_text = data.get("risk_text") or ""

    parts: List[str] = []
    parts.append(f"""
    <div class="hero">
      <div class="eyebrow">Annual Report &amp; Narrative Verification Dossier · Layer 2</div>
      <h1>{esc(ticker)} — {esc(name)} ({esc(sec_form)})</h1>
      <p class="subtitle">{esc(market)} · Sector: {esc(sector)} {f'· Filed: {esc(sec_date)}' if sec_date else ''}</p>
      <div class="meta-row">
        <b>Quantified Claims Checked:</b> {len(claims)} &nbsp;|&nbsp;
        <b>MD&amp;A Extract:</b> {len(mda_text):,} chars &nbsp;|&nbsp;
        <b>Risk Factors Extract:</b> {len(risk_text):,} chars &nbsp;|&nbsp;
        <b>Generated:</b> {esc(data.get('generated_at', ''))}
        {f'<br><b>Official SEC EDGAR Filing:</b> <a href="{esc(sec_url)}">{esc(sec_url)}</a>' if sec_url else ''}
      </div>
    </div>
    """)

    # Management Claims Verification
    parts.append("<h2>Quantified Management Claims vs. Audited Financials</h2>")
    if claims:
        parts.append('<table class="fin"><thead><tr><th style="width:14%">Status</th><th style="width:15%">Metric</th><th style="width:39%">Management Statement</th><th style="width:32%">Cross-Check Evidence</th></tr></thead><tbody>')
        for idx, c in enumerate(claims):
            cls = ' class="alt"' if idx % 2 == 1 else ""
            st = c.get("status", "unverified")
            src_ref = c.get("source_ref") or c.get("metric") or "MD&A"
            note = c.get("note") or c.get("evidence") or ""
            parts.append(
                f"<tr{cls}><td>{badge_html(st, st)}</td>"
                f"<td><b>{esc(src_ref)}</b></td>"
                f"<td>{esc(c.get('claim', ''))}</td>"
                f"<td>{esc(note)}</td></tr>"
            )
        parts.append("</tbody></table>")
    else:
        parts.append('<div class="callout">No quantified numeric management claims were detected in the loaded narrative excerpt. Full extracted MD&amp;A and Risk Factor disclosures are shown below.</div>')

    # MD&A Section
    parts.append("<h2>Management's Discussion &amp; Analysis (MD&amp;A)</h2>")
    mda_paras = split_paragraphs(mda_text, max_chars=24000)
    if mda_paras:
        parts.append('<div class="prose">')
        for p in mda_paras:
            parts.append(f"<p>{esc(p)}</p>")
        parts.append("</div>")
    else:
        parts.append('<div class="callout">No MD&amp;A text has been loaded for this company yet. Click <b>Auto-download filings</b> or upload the Annual Report PDF.</div>')

    # Risk Factors Section
    parts.append("<h2>Risk Factors</h2>")
    risk_paras = split_paragraphs(risk_text, max_chars=20000)
    if risk_paras:
        parts.append('<div class="prose">')
        for p in risk_paras:
            parts.append(f"<p>{esc(p)}</p>")
        parts.append("</div>")
    else:
        parts.append('<div class="callout">No Risk Factors section extracted yet.</div>')

    return "\n".join(parts)


def build_esg_html(data: Dict[str, Any]) -> str:
    ticker = data.get("ticker", "")
    name = data.get("name", ticker)
    market = data.get("market", "")
    sector = data.get("sector", "")
    issues: List[Dict[str, Any]] = data.get("esg_issues") or []
    esg_text = data.get("sustainability_text") or ""

    red = sum(1 for e in issues if e.get("traffic") == "red")
    amber = sum(1 for e in issues if e.get("traffic") == "amber")
    green = sum(1 for e in issues if e.get("traffic") == "green")
    grey = sum(1 for e in issues if e.get("traffic") == "grey")

    parts: List[str] = []
    parts.append(f"""
    <div class="hero">
      <div class="eyebrow">Sustainability &amp; ESG Stress-Test Dossier · Layer 3</div>
      <h1>{esc(ticker)} — {esc(name)}</h1>
      <p class="subtitle">{esc(market)} · Sector Materiality Lens: {esc(sector)}</p>
      <div class="meta-row">
        <b>Material Issues Evaluated:</b> {len(issues)} &nbsp;|&nbsp;
        <b>Disclosure Extract:</b> {len(esg_text):,} chars &nbsp;|&nbsp;
        <b>Generated:</b> {esc(data.get('generated_at', ''))}
      </div>
    </div>
    <table class="kpi-grid">
      <tr>
        <td><span class="kpi-lbl">Red (High Risk)</span><span class="kpi-val">{red}</span></td>
        <td><span class="kpi-lbl">Amber (Watch)</span><span class="kpi-val">{amber}</span></td>
        <td><span class="kpi-lbl">Green (Managed)</span><span class="kpi-val">{green}</span></td>
        <td><span class="kpi-lbl">Undisclosed</span><span class="kpi-val">{grey}</span></td>
        <td><span class="kpi-lbl">Total Issues</span><span class="kpi-val">{len(issues)}</span></td>
      </tr>
    </table>
    """)

    parts.append("<h2>Material ESG Risk Matrix &amp; Valuation Transmission</h2>")
    if issues:
        parts.append('<table class="fin"><thead><tr><th style="width:14%">Dimension / Rating</th><th style="width:24%">Material ESG Issue</th><th style="width:30%">Valuation &amp; Risk Transmission</th><th style="width:32%">Disclosure Evidence</th></tr></thead><tbody>')
        for idx, e in enumerate(issues):
            cls = ' class="alt"' if idx % 2 == 1 else ""
            tr = e.get("traffic", "grey")
            dim = e.get("dimension", "ESG")
            parts.append(
                f"<tr{cls}><td>{badge_html(f'{dim} · {tr}', tr)}</td>"
                f"<td><b>{esc(e.get('issue', ''))}</b></td>"
                f"<td>{esc(e.get('transmission', ''))}</td>"
                f"<td>{esc(e.get('evidence', ''))}</td></tr>"
            )
        parts.append("</tbody></table>")
    else:
        parts.append('<div class="callout">No ESG issues have been scored yet. Upload a sustainability report or run Auto-download to stress-test sector-material ESG exposures.</div>')

    parts.append("<h2>Sustainability Report &amp; ESG Disclosure Excerpts</h2>")
    paras = split_paragraphs(esg_text, max_chars=24000)
    if paras:
        parts.append('<div class="prose">')
        for p in paras:
            parts.append(f"<p>{esc(p)}</p>")
        parts.append("</div>")
    else:
        parts.append('<div class="callout">No standalone sustainability report text is cached on disk for this ticker yet. The matrix above reflects sector-materiality screening against available annual report disclosures; upload a sustainability report PDF to enrich evidence.</div>')

    return "\n".join(parts)


def build_report_html(data: Dict[str, Any]) -> str:
    """Full 3-Layer Institutional Equity Research Report PDF (Executive Thesis + Valuation + Financials + Peers + L2 MD&A + L3 ESG)."""
    ticker = data.get("ticker", "")
    name = data.get("name", ticker)
    market = data.get("market", "")
    sector = data.get("sector", "")
    currency = data.get("currency", "USD")
    is_idr = currency.upper() == "IDR"
    price = data.get("price")
    val = data.get("valuation") or {}
    assump = data.get("assumptions") or {}
    claims: List[Dict[str, Any]] = data.get("claims") or []
    esg_issues: List[Dict[str, Any]] = data.get("esg_issues") or []
    news: List[Dict[str, Any]] = data.get("news") or []
    verdict = val.get("verdict_en") or "HOLD"
    v_status = "green" if "BUY" in verdict.upper() or "UNDER" in verdict.upper() else (
        "red" if "SELL" in verdict.upper() or "OVER" in verdict.upper() else "amber"
    )
    base_v = val.get("base_value") or val.get("value_per_share")
    bear_v = val.get("bear_value")
    bull_v = val.get("bull_value")
    mos_v = val.get("margin_of_safety_price")
    upside = val.get("upside_pct")
    wacc = val.get("wacc") or assump.get("wacc")
    tg = val.get("terminal_growth") or assump.get("terminal_growth")
    method = val.get("method") or "Intrinsic Valuation"
    digits = 0 if is_idr else 2

    nar = data.get("narrative")
    if not isinstance(nar, dict):
        nar = {}
    nar_thesis = str(nar.get("thesis") or "").strip()
    nar_valuation = str(nar.get("valuation") or "").strip()
    nar_peers = str(nar.get("peers") or "").strip()
    nar_watch = str(nar.get("watch") or "").strip()
    nar_bull = narrative_bullets(nar.get("bull"), 4)
    nar_bear = narrative_bullets(nar.get("bear"), 4)
    nar_catalysts = narrative_bullets(nar.get("catalysts"), 3)
    nar_risks = narrative_bullets(nar.get("risks"), 4)
    nar_note = (
        narrative_note(nar)
        if (nar_thesis or nar_valuation or nar_peers or nar_watch or nar_bull or nar_bear)
        else ""
    )

    parts: List[str] = []
    parts.append(f"""
    <div class="hero">
      <div class="eyebrow">Institutional 3-Layer Equity Research Report</div>
      <h1>{esc(ticker)} — {esc(name)} &nbsp; {badge_html(verdict, v_status)}</h1>
      <p class="subtitle">{esc(market)} · Sector: {esc(sector)} · Currency: {esc(currency)} · Method: {esc(method)}</p>
      <div class="meta-row">
        <b>Generated:</b> {esc(data.get('generated_at', ''))} &nbsp;|&nbsp;
        <b>Source:</b> {esc(data.get('source_summary', 'Verified Local Filings & Market Data'))}
      </div>
    </div>
    <table class="kpi-grid">
      <thead>
        <tr>
          <th>Market Price</th>
          <th>Base Fair Value</th>
          <th>Implied Upside</th>
          <th>Bear / Bull Range</th>
          <th>Margin of Safety</th>
        </tr>
      </thead>
      <tbody>
        <tr>
          <td>{esc(currency)} {esc(fmt_num(price, digits))}</td>
          <td>{esc(currency)} {esc(fmt_num(base_v, digits))}</td>
          <td>{esc(fmt_pct(upside, 1))}</td>
          <td>{esc(fmt_num(bear_v, digits))} – {esc(fmt_num(bull_v, digits))}</td>
          <td>{esc(currency)} {esc(fmt_num(mos_v, digits))}</td>
        </tr>
      </tbody>
    </table>
    """)

    if nar_thesis:
        parts.append("<h2>Executive Thesis</h2>")
        if nar_note:
            parts.append(nar_note)
        parts.append('<div class="prose">')
        for para in split_paragraphs(nar_thesis, max_chars=2400):
            parts.append(f"<p>{esc(para)}</p>")
        parts.append("</div>")

    # Valuation Scenarios & Key Assumptions
    parts.append("<h2>1. Executive Valuation &amp; Scenario Analysis</h2>")
    parts.append(
        '<table class="fin"><thead><tr><th>Scenario / Parameter</th><th class="num">Value</th><th>Notes</th></tr></thead><tbody>'
        f'<tr><td><b>Bear Case Intrinsic Value</b></td><td class="num">{esc(currency)} {esc(fmt_num(bear_v, digits))}</td><td>Conservative growth &amp; higher discount rate stress</td></tr>'
        f'<tr class="total"><td><b>Base Case Intrinsic Value</b></td><td class="num">{esc(currency)} {esc(fmt_num(base_v, digits))}</td><td>{esc(method)} · WACC/CoE {esc(fmt_pct(wacc, 1))} · Terminal g {esc(fmt_pct(tg, 1))}</td></tr>'
        f'<tr><td><b>Bull Case Intrinsic Value</b></td><td class="num">{esc(currency)} {esc(fmt_num(bull_v, digits))}</td><td>Stronger top-line &amp; margin execution</td></tr>'
        f'<tr class="alt"><td><b>Margin of Safety Entry</b></td><td class="num">{esc(currency)} {esc(fmt_num(mos_v, digits))}</td><td>Target downside cushion vs Base Fair Value</td></tr>'
        f'<tr><td><b>Implied Growth at Current Price</b></td><td class="num">{esc(fmt_pct(val.get("implied_growth_at_price"), 1))}</td><td>5-year revenue growth currently priced in by market</td></tr>'
        '</tbody></table>'
    )
    if val.get("note_en"):
        parts.append(f'<div class="callout">{esc(val.get("note_en"))}</div>')
    if nar_valuation:
        parts.append('<div class="prose">')
        for para in split_paragraphs(nar_valuation, max_chars=2400):
            parts.append(f"<p>{esc(para)}</p>")
        parts.append("</div>")

    # Forecast cash flows if available (non-bank DCF)
    forecast = val.get("forecast") or []
    if forecast:
        unit_div = 1e9 if is_idr else 1e6
        unit_lbl = "IDR Bn" if is_idr else f"{currency} Mn"
        parts.append(f"<h3>5-Year Free Cash Flow Projection ({esc(unit_lbl)})</h3>")
        parts.append('<table class="fin"><thead><tr><th>Year</th><th class="num">Revenue</th><th class="num">EBITDA</th><th class="num">NOPAT</th><th class="num">CapEx</th><th class="num">FCFF</th><th class="num">PV(FCFF)</th></tr></thead><tbody>')
        for idx, fy in enumerate(forecast):
            cls = ' class="alt"' if idx % 2 == 1 else ""
            parts.append(
                f"<tr{cls}><td><b>FY{esc(fy.get('year'))}</b></td>"
                f'<td class="num">{esc(fmt_money_scaled(fy.get("revenue"), unit_div, 1))}</td>'
                f'<td class="num">{esc(fmt_money_scaled(fy.get("ebitda"), unit_div, 1))}</td>'
                f'<td class="num">{esc(fmt_money_scaled(fy.get("nopat"), unit_div, 1))}</td>'
                f'<td class="num">{esc(fmt_money_scaled(fy.get("capex"), unit_div, 1))}</td>'
                f'<td class="num">{esc(fmt_money_scaled(fy.get("fcff"), unit_div, 1))}</td>'
                f'<td class="num">{esc(fmt_money_scaled(fy.get("pv_fcff"), unit_div, 1))}</td></tr>'
            )
        parts.append("</tbody></table>")

    # Narrative sections: validated AI slots, or deterministic fallback text.
    sec = 2
    if nar_bull or nar_bear:
        parts.append(f"<h2>{sec}. Investment Drivers</h2>")
        parts.append(
            '<table class="fin"><thead><tr><th style="width:50%">Bull case</th>'
            '<th style="width:50%">Bear case</th></tr></thead><tbody><tr>'
        )
        for items in (nar_bull, nar_bear):
            if items:
                cell = "".join(
                    f'<p style="margin:0 0 4pt 0">• {esc(x)}</p>' for x in items
                )
            else:
                cell = '<p class="muted">—</p>'
            parts.append(f"<td>{cell}</td>")
        parts.append("</tr></tbody></table>")
        sec += 1
    if nar_peers:
        parts.append(f'<h2>{sec}. Relative Positioning</h2><div class="prose">')
        for para in split_paragraphs(nar_peers, max_chars=1800):
            parts.append(f"<p>{esc(para)}</p>")
        parts.append("</div>")
        sec += 1

    # Older analysis-time narrative, kept for callers that do not send slots.
    ai_nar = (data.get("ai_narrative") or "").strip()
    if ai_nar and not nar_thesis:
        parts.append(f'<h2>{sec}. Research Synthesis Narrative</h2><div class="prose">')
        for para in split_paragraphs(ai_nar, max_chars=8000):
            parts.append(f"<p>{esc(para)}</p>")
        parts.append("</div>")

    # Layer 1 Financials + Ratios + Flags + Peers (reuse clean table engine without duplicate hero)
    fin_body = build_financial_html(data)
    # Strip the duplicate hero + kpi-grid from build_financial_html by slicing from first <h2>
    h2_pos = fin_body.find("<h2>")
    if h2_pos != -1:
        parts.append(fin_body[h2_pos:])

    # Layer 2 Claims + Highlights
    parts.append("<h2>Layer 2 · Annual Report Claims &amp; Risk Highlights</h2>")
    if claims:
        parts.append('<table class="fin"><thead><tr><th style="width:14%">Status</th><th style="width:16%">Source</th><th style="width:40%">Claim</th><th style="width:30%">Verification</th></tr></thead><tbody>')
        for idx, c in enumerate(claims[:10]):
            cls = ' class="alt"' if idx % 2 == 1 else ""
            st = c.get("status", "unverified")
            parts.append(
                f"<tr{cls}><td>{badge_html(st, st)}</td>"
                f"<td><b>{esc(c.get('source_ref') or 'MD&A')}</b></td>"
                f"<td>{esc(c.get('claim', ''))}</td>"
                f"<td>{esc(c.get('note') or c.get('evidence') or '')}</td></tr>"
            )
        parts.append("</tbody></table>")
    else:
        parts.append('<div class="callout">No quantified management claims extracted yet. Load the Annual Report PDF or SEC 10-K to populate Layer 2 cross-checks.</div>')

    risk_paras = split_paragraphs(data.get("risk_text") or "", max_chars=4500)[:4]
    if risk_paras:
        parts.append("<h3>Key Filing Risk Factor Excerpts</h3><div class=\"prose\">")
        for p in risk_paras:
            parts.append(f"<p>{esc(p)}</p>")
        parts.append("</div>")

    # Layer 3 ESG Summary
    parts.append("<h2>Layer 3 · Material ESG Stress Test</h2>")
    if esg_issues:
        parts.append('<table class="fin"><thead><tr><th style="width:15%">Rating</th><th style="width:26%">Material Issue</th><th style="width:32%">Financial Transmission</th><th style="width:27%">Evidence</th></tr></thead><tbody>')
        for idx, e in enumerate(esg_issues[:10]):
            cls = ' class="alt"' if idx % 2 == 1 else ""
            tr = e.get("traffic", "grey")
            dim = e.get("dimension", "ESG")
            parts.append(
                f"<tr{cls}><td>{badge_html(f'{dim} · {tr}', tr)}</td>"
                f"<td><b>{esc(e.get('issue', ''))}</b></td>"
                f"<td>{esc(e.get('transmission', ''))}</td>"
                f"<td>{esc(e.get('evidence', ''))}</td></tr>"
            )
        parts.append("</tbody></table>")
    else:
        parts.append('<div class="callout">No sustainability disclosure loaded yet. Upload the Sustainability Report PDF to stress-test ESG exposures.</div>')

    # Narrative risks, catalysts and invalidation triggers
    if nar_catalysts or nar_risks or nar_watch:
        parts.append("<h2>Catalysts, Risks &amp; What Would Change the View</h2>")
        if nar_catalysts:
            parts.append('<div class="prose"><h3>Catalyst watch</h3>')
            for item in nar_catalysts:
                parts.append(f"<p>• {esc(item)}</p>")
            parts.append("</div>")
        if nar_risks:
            parts.append('<div class="prose"><h3>Key risks</h3>')
            for item in nar_risks:
                parts.append(f"<p>• {esc(item)}</p>")
            parts.append("</div>")
        if nar_watch:
            parts.append('<div class="prose"><h3>What would change the view</h3>')
            for para in split_paragraphs(nar_watch, max_chars=1800):
                parts.append(f"<p>{esc(para)}</p>")
            parts.append("</div>")

    if nar_note and not nar_thesis:
        parts.append(nar_note)

    # Recent Catalysts / News
    if news:
        parts.append("<h2>Recent Catalysts &amp; Exchange Announcements</h2>")
        parts.append('<table class="fin"><thead><tr><th style="width:18%">Source</th><th style="width:18%">Date</th><th>Headline</th></tr></thead><tbody>')
        for idx, n in enumerate(news[:8]):
            cls = ' class="alt"' if idx % 2 == 1 else ""
            parts.append(
                f"<tr{cls}><td><b>{esc(n.get('source', ''))}</b></td>"
                f"<td>{esc(n.get('published', ''))}</td>"
                f"<td>{esc(n.get('title', ''))}</td></tr>"
            )
        parts.append("</tbody></table>")

    parts.append('<p class="muted small" style="margin-top:12pt">Disclaimer: Generated locally from verified financial statements, exchange filings, and market feeds. Informational research tool only — not investment advice.</p>')
    return "\n".join(parts)


def render_pdf(payload: Dict[str, Any], out_path: str) -> int:
    kind = (payload.get("kind") or "financial").lower()
    if kind == "report":
        body = build_report_html(payload)
        doc_title = "Institutional Equity Research Report"
    elif kind == "annual":
        body = build_annual_html(payload)
        doc_title = "Annual Report / 10-K Dossier"
    elif kind == "esg":
        body = build_esg_html(payload)
        doc_title = "Sustainability & ESG Stress-Test Dossier"
    else:
        body = build_financial_html(payload)
        doc_title = "Financial Statements Dossier"

    ticker = payload.get("ticker", "EQUITY")
    name = payload.get("name", ticker)
    html_doc = f"<!DOCTYPE html><html><head><meta charset='utf-8'></head><body>{body}</body></html>"

    os.makedirs(os.path.dirname(os.path.abspath(out_path)), exist_ok=True)
    tmp_raw = out_path + ".raw.pdf"
    tmp_final = out_path + ".part"

    mediabox = pymupdf.paper_rect("a4")
    where = mediabox + (38, 46, -38, -42)

    story = pymupdf.Story(html=html_doc, user_css=CSS)
    writer = pymupdf.DocumentWriter(tmp_raw)
    more = 1
    page_count = 0
    max_pages = 30
    while more and page_count < max_pages:
        device = writer.begin_page(mediabox)
        more, _ = story.place(where)
        story.draw(device)
        writer.end_page()
        page_count += 1
    writer.close()
    if more:
        # Content remained when the page cap hit: raise instead of serving
        # a silently truncated dossier.
        writer = None
        story = None
        try:
            os.remove(tmp_raw)
        except OSError:
            pass
        raise RuntimeError(f"pdf_render truncated at {max_pages} pages")
    # Drop the writer reference: it keeps tmp_raw open on Windows, which made
    # the cleanup os.remove below fail silently and left *.raw.pdf litter.
    writer = None
    story = None

    # Stamp crisp running header & footer with page X of Y
    doc = pymupdf.open(tmp_raw)
    total = len(doc)
    header_txt = f"{ticker} · {name} — {doc_title}"
    footer_left = "IDX Equity Research · Institutional Filing Dossier · Generated from verified data"
    for i, page in enumerate(doc, start=1):
        w = page.rect.width
        h = page.rect.height
        # Subtle header rule + text (skip page 1 since hero block is at top)
        if i > 1:
            page.insert_text(
                (38, 28),
                header_txt[:95],
                fontsize=7.5,
                fontname="helv",
                color=(0.38, 0.41, 0.46),
            )
            page.draw_line((38, 33), (w - 38, 33), color=(0.82, 0.85, 0.88), width=0.5)
        # Footer rule + page number
        page.draw_line((38, h - 32), (w - 38, h - 32), color=(0.82, 0.85, 0.88), width=0.5)
        page.insert_text(
            (38, h - 21),
            footer_left,
            fontsize=7.2,
            fontname="helv",
            color=(0.42, 0.45, 0.50),
        )
        pg_label = f"Page {i} of {total}"
        page.insert_text(
            (w - 38 - len(pg_label) * 3.8, h - 21),
            pg_label,
            fontsize=7.2,
            fontname="helv",
            color=(0.35, 0.38, 0.43),
        )
    doc.save(tmp_final, deflate=True, garbage=3)
    doc.close()
    try:
        os.remove(tmp_raw)
    except OSError:
        pass
    os.replace(tmp_final, out_path)
    return total


def main() -> int:
    if len(sys.argv) < 3:
        print("usage: pdf_render.py <payload.json> <out.pdf>", file=sys.stderr)
        return 2
    payload_path = sys.argv[1]
    out_path = sys.argv[2]
    with open(payload_path, "r", encoding="utf-8") as f:
        payload = json.load(f)
    pages = render_pdf(payload, out_path)
    print(json.dumps({"ok": True, "path": out_path, "pages": pages}))
    return 0


if __name__ == "__main__":
    sys.exit(main())
