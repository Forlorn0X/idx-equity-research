#!/usr/bin/env python3
"""
us_harvester.py — Real official company filing PDF harvester for US & Global ADR stocks.

Downloads genuine official company documents (never synthetic 1-page stubs) into `outdir`:
  1. <TICKER>_financial_<FY>.pdf (up to 5 years) + <TICKER>_financial.pdf
     -> Official verbatim SEC EDGAR audited financial statements (Cover, Audit Info,
        all Statements from FilingSummary.xml + key accounting Notes) printed cleanly
        to PDF via headless Chromium/Edge (or PyMuPDF fallback).
  2. <TICKER>_annual.pdf
     -> Priority 1: Official SEC EDGAR Form ARS (glossy Annual Report PDF).
     -> Priority 2: Official Company Investor Relations Annual Report / 20-F / 10-K PDF.
     -> Priority 3: Complete verbatim SEC EDGAR Form 10-K / 20-F / 40-F primary document
        printed to PDF via headless Chromium/Edge.
  3. <TICKER>_esg.pdf
     -> Official Company Sustainability / ESG / Environmental / Impact Report PDF
        discovered from official corporate ESG portals (curated + dynamic domain crawler),
        strictly validated (%PDF-, multi-page, real sustainability cover text).
"""
from __future__ import annotations

import hashlib
import json
import os
import re
import shutil
import sqlite3
import subprocess
import tempfile
import threading
import time
import xml.etree.ElementTree as ET
from pathlib import Path
from urllib.parse import urljoin, urlparse

PDF_MAGIC = b"%PDF-"
SEC_UA = os.environ.get(
    "SEC_USER_AGENT",
    "IDXEquityResearch/0.1 (research@local.invalid)",
)

# Curated official corporate ESG & IR landing pages for high-traffic US / global ADRs.
# For any ticker not listed here, the harvester dynamically crawls standard corporate ESG/IR
# paths on the company's official domain (resolved from tickers.rs / Yahoo assetProfile).
CURATED_ESG_PAGES: dict[str, list[str]] = {
    "TSM": [
        "https://esg.tsmc.com/en/resources/documents.html",
        "https://esg.tsmc.com/en/update/greenManufacturing/caseStudy/index.html",
    ],
    "NVDA": [
        "https://www.nvidia.com/en-us/sustainability/",
        "https://www.nvidia.com/en-us/csr/",
    ],
    "AAPL": [
        "https://www.apple.com/environment/",
    ],
    "MSFT": [
        "https://www.microsoft.com/en-us/corporate-responsibility/sustainability/report",
        "https://www.microsoft.com/en-us/corporate-responsibility/impact-summary",
    ],
    "GOOGL": ["https://sustainability.google/reports/"],
    "GOOG": ["https://sustainability.google/reports/"],
    "AMZN": ["https://sustainability.aboutamazon.com/reporting-and-downloads"],
    "META": ["https://sustainability.atmeta.com/"],
    "TSLA": ["https://www.tesla.com/impact"],
    "AMD": ["https://www.amd.com/en/corporate/corporate-responsibility.html"],
    "INTC": ["https://www.intel.com/content/www/us/en/corporate-responsibility/corporate-responsibility.html"],
    "AVGO": ["https://www.broadcom.com/company/citizenship"],
    "ASML": ["https://www.asml.com/en/company/sustainability"],
    "JPM": ["https://www.jpmorganchase.com/about/governance/esg"],
    "BAC": ["https://about.bankofamerica.com/en/making-an-impact/annual-and-esg-reports"],
    "GS": ["https://www.goldmansachs.com/our-commitments/sustainability"],
    "MS": ["https://www.morganstanley.com/about-us/sustainability-reports-research"],
    "V": ["https://usa.visa.com/about-visa/esg.html"],
    "MA": ["https://www.mastercard.us/en-us/vision/corp-responsibility/sustainability.html"],
    "WMT": ["https://corporate.walmart.com/purpose/esgreport"],
    "JNJ": ["https://healthforhumanityreport.jnj.com/"],
    "UNH": ["https://www.unitedhealthgroup.com/what-we-do/sustainability.html"],
    "LLY": ["https://esg.lilly.com/"],
    "NVO": ["https://www.novonordisk.com/sustainable-business/esg-portal.html"],
    "KO": ["https://www.coca-colacompany.com/reports"],
    "PG": ["https://us.pg.com/environmental-sustainability/"],
    "XOM": ["https://corporate.exxonmobil.com/sustainability-and-reports"],
    "CVX": ["https://www.chevron.com/sustainability"],
    "SONY": ["https://www.sony.com/en/SonyInfo/csr_report/"],
    "BABA": ["https://www.alibabagroup.com/en-US/esg"],
    "NFLX": ["https://about.netflix.com/en/sustainability"],
    "ORCL": ["https://www.oracle.com/social-impact/"],
    "CRM": ["https://www.salesforce.com/company/stakeholder-impact-report/"],
    "DIS": ["https://impact.disney.com/"],
}

CURATED_IR_ANNUAL_PAGES: dict[str, list[str]] = {
    "TSM": [
        "https://investor.tsmc.com/english/annual-reports",
    ],
    "ASML": [
        "https://www.asml.com/en/investors/annual-report",
    ],
    "NVO": [
        "https://www.novonordisk.com/investors/annual-report.html",
    ],
    "SONY": [
        "https://www.sony.com/en/SonyInfo/IR/library/corporatereport/",
    ],
    "BABA": [
        "https://www.alibabagroup.com/en-US/ir-financial-reports-annual-reports",
    ],
}


class TokenBucket:
    def __init__(self, rps: float = 5.0):
        self.rps = max(rps, 0.2)
        self.capacity = max(1.0, self.rps)
        self.tokens = self.capacity
        self.updated = time.monotonic()
        self.lock = threading.Lock()

    def acquire(self) -> None:
        while True:
            with self.lock:
                now = time.monotonic()
                self.tokens = min(
                    self.capacity, self.tokens + (now - self.updated) * self.rps
                )
                self.updated = now
                if self.tokens >= 1.0:
                    self.tokens -= 1.0
                    return
                wait = (1.0 - self.tokens) / self.rps
            time.sleep(wait + 0.02)


class UsManifest:
    def __init__(self, path: Path):
        path.parent.mkdir(parents=True, exist_ok=True)
        self.db = sqlite3.connect(str(path), check_same_thread=False)
        self.db.execute("PRAGMA journal_mode=WAL")
        self.db.execute(
            """CREATE TABLE IF NOT EXISTS us_docs(
                 cache_key TEXT PRIMARY KEY,
                 ticker TEXT, kind TEXT, fiscal_year INTEGER,
                 source_url TEXT, path TEXT, sha256 TEXT, size INTEGER,
                 pages INTEGER, title TEXT, ts TEXT DEFAULT CURRENT_TIMESTAMP)"""
        )
        self.db.commit()

    def get(self, key: str) -> tuple[Path, str, int] | None:
        row = self.db.execute(
            "SELECT path, title, pages FROM us_docs WHERE cache_key=?", (key,)
        ).fetchone()
        if row and row[0] and Path(row[0]).exists() and Path(row[0]).stat().st_size > 10_000:
            return Path(row[0]), str(row[1] or ""), int(row[2] or 0)
        return None

    def put(
        self,
        key: str,
        ticker: str,
        kind: str,
        fy: int,
        url: str,
        path: Path,
        pages: int,
        title: str,
    ) -> None:
        h = hashlib.sha256(path.read_bytes()).hexdigest()
        sz = path.stat().st_size
        self.db.execute(
            """INSERT INTO us_docs(cache_key, ticker, kind, fiscal_year, source_url, path, sha256, size, pages, title)
               VALUES(?,?,?,?,?,?,?,?,?,?)
               ON CONFLICT(cache_key) DO UPDATE SET
                 source_url=excluded.source_url, path=excluded.path,
                 sha256=excluded.sha256, size=excluded.size,
                 pages=excluded.pages, title=excluded.title,
                 ts=CURRENT_TIMESTAMP""",
            (key, ticker, kind, fy, url, str(path), h, sz, pages, title[:160]),
        )
        self.db.commit()


def find_chromium() -> str | None:
    candidates = [
        os.environ.get("IDX_CHROME", ""),
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Google\Chrome\Application\chrome.exe",
        r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
        "/usr/bin/google-chrome",
        "/usr/bin/chromium",
        "/usr/bin/chromium-browser",
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
    ]
    for c in candidates:
        if c and os.path.exists(c):
            return c
    for name in ("msedge", "google-chrome", "chromium", "chromium-browser"):
        p = shutil.which(name)
        if p:
            return p
    return None


def validate_pdf(path: Path, min_bytes: int = 12_000, min_pages: int = 1) -> tuple[bool, str, int]:
    if not path.exists():
        return False, "missing", 0
    sz = path.stat().st_size
    if sz < min_bytes:
        return False, f"too_small:{sz}", 0
    head = path.open("rb").read(2048)
    if PDF_MAGIC not in head:
        return False, "not_pdf", 0
    if b"<html" in head[:512].lower():
        return False, "html_body", 0
    try:
        import pymupdf as fitz

        doc = fitz.open(str(path))
        pages = len(doc)
        doc.close()
    except Exception as exc:
        return False, f"unreadable:{type(exc).__name__}", 0
    if pages < min_pages:
        return False, f"too_few_pages:{pages}", pages
    return True, "", pages


def pdf_front_text(path: Path, max_pages: int = 4) -> str:
    try:
        import pymupdf as fitz

        doc = fitz.open(str(path))
        parts = []
        for i in range(min(max_pages, len(doc))):
            parts.append(doc[i].get_text() or "")
            if sum(len(x) for x in parts) > 3500:
                break
        doc.close()
        return re.sub(r"\s+", " ", " ".join(parts)).lower()
    except Exception:
        return ""


def html_to_pdf_chromium(html_str: str, out_pdf: Path, timeout_sec: int = 90) -> bool:
    """Render official SEC HTML verbatim to PDF using headless Edge/Chrome."""
    browser = find_chromium()
    if not browser:
        return False
    out_abs = out_pdf.resolve()
    out_abs.parent.mkdir(parents=True, exist_ok=True)
    tmp_dir = Path(tempfile.mkdtemp(prefix="idx_sec_pdf_"))
    try:
        html_file = (tmp_dir / "filing.html").resolve()
        part_pdf = (tmp_dir / "out.pdf").resolve()
        html_file.write_text(html_str, encoding="utf-8", errors="ignore")
        file_uri = html_file.as_uri()
        user_data = (tmp_dir / "profile").resolve()
        cmd = [
            browser,
            "--headless=new",
            "--disable-gpu",
            "--no-sandbox",
            "--disable-dev-shm-usage",
            "--disable-extensions",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-background-networking",
            "--run-all-compositor-stages-before-draw",
            "--no-pdf-header-footer",
            f"--user-data-dir={user_data}",
            f"--print-to-pdf={part_pdf}",
            file_uri,
        ]
        # Suppress console window flashes on Windows. Browser output goes to
        # DEVNULL: when launched from the Rust host, stdout/stderr are pipes
        # reserved for the worker's own JSON protocol.
        creationflags = 0x08000000 if os.name == "nt" else 0
        for headless_flag in ("--headless=new", "--headless"):
            cmd[1] = headless_flag
            try:
                subprocess.run(
                    cmd,
                    stdout=subprocess.DEVNULL,
                    stderr=subprocess.DEVNULL,
                    timeout=timeout_sec,
                    creationflags=creationflags,
                )
            except Exception:
                continue
            if part_pdf.exists() and part_pdf.stat().st_size > 10_000:
                ok, _, _ = validate_pdf(part_pdf, min_bytes=10_000, min_pages=1)
                if ok:
                    try:
                        shutil.copy2(part_pdf, out_abs)
                        return True
                    except Exception:
                        continue
        return False
    except Exception:
        return False
    finally:
        shutil.rmtree(tmp_dir, ignore_errors=True)


def html_to_pdf_pymupdf(html_str: str, out_pdf: Path, max_pages: int = 80) -> bool:
    """Fallback HTML -> PDF renderer via PyMuPDF Story if Chromium is unavailable."""
    writer = None
    story = None
    tmp = None
    try:
        import pymupdf

        try:
            pymupdf.TOOLS.mupdf_display_errors(False)
        except Exception:
            pass
        out_abs = out_pdf.resolve()
        out_abs.parent.mkdir(parents=True, exist_ok=True)
        tmp = out_abs.with_suffix(".part.pdf")
        mediabox = pymupdf.paper_rect("a4")
        where = mediabox + (28, 32, -28, -32)
        story = pymupdf.Story(html=html_str)
        writer = pymupdf.DocumentWriter(str(tmp))
        more = 1
        n = 0
        while more and n < max_pages:
            dev = writer.begin_page(mediabox)
            more, _ = story.place(where)
            story.draw(dev)
            writer.end_page()
            n += 1
        writer.close()
        # Drop the writer/story references before touching the file again:
        # DocumentWriter keeps the output file open, and on Windows the
        # validate/os.replace below then fails with WinError 32 (sharing
        # violation) because the handle is still alive in this frame.
        writer = None
        story = None
        ok, _, _ = validate_pdf(tmp, min_bytes=8_000, min_pages=1)
        if ok:
            os.replace(tmp, out_abs)
            return True
        tmp.unlink(missing_ok=True)
        return False
    except Exception:
        writer = None
        story = None
        if tmp is not None:
            try:
                tmp.unlink(missing_ok=True)
            except Exception:
                pass
        return False


def render_html_to_pdf(html_str: str, out_pdf: Path, timeout_sec: int = 90) -> bool:
    if html_to_pdf_chromium(html_str, out_pdf, timeout_sec=timeout_sec):
        return True
    return html_to_pdf_pymupdf(html_str, out_pdf)


def sec_get(session, bucket: TokenBucket, url: str, timeout: int = 25):
    bucket.acquire()
    return session.get(
        url,
        headers={"User-Agent": SEC_UA, "Accept-Encoding": "gzip, deflate"},
        timeout=timeout,
    )


def extract_body_inner(html_text: str) -> str:
    m = re.search(r"<body[^>]*>(.*)</body>", html_text, re.I | re.S)
    body = m.group(1) if m else html_text
    # Remove any SEC inline script tags (never needed for static print)
    body = re.sub(r"<script\b[^>]*>.*?</script>", "", body, flags=re.I | re.S)
    return body


def build_sec_financial_pdf(
    session,
    bucket: TokenBucket,
    ticker: str,
    cik_int: str,
    acc: str,
    form: str,
    filing_date: str,
    fy: int,
    out_pdf: Path,
) -> tuple[bool, int, str]:
    """
    Build a REAL official SEC Audited Financial Statements PDF for one fiscal year
    straight from SEC EDGAR FilingSummary.xml (Audit Info + ALL Statements + Key Notes).
    """
    acc_nd = acc.replace("-", "")
    base_url = f"https://www.sec.gov/Archives/edgar/data/{cik_int}/{acc_nd}/"
    r_sum = sec_get(session, bucket, base_url + "FilingSummary.xml", timeout=20)
    if r_sum.status_code != 200 or not r_sum.content:
        return False, 0, f"FilingSummary HTTP {r_sum.status_code}"

    try:
        root = ET.fromstring(r_sum.content)
    except Exception as exc:
        return False, 0, f"FilingSummary XML parse error: {exc}"

    reports = root.findall(".//Report")
    selected: list[tuple[str, str, str]] = []  # (category, short_name, html_file)
    notes_added = 0
    # Priority note keywords so we include the core audited financial notes
    key_note_kw = (
        "general",
        "organization",
        "basis of presentation",
        "accounting polic",
        "revenue",
        "segment",
        "debt",
        "borrowing",
        "bond",
        "income tax",
        "earnings per share",
        "property",
        "cash",
        "shareholders",
        "equity",
    )

    for rp in reports:
        hf = (rp.findtext("HtmlFileName") or "").strip()
        if not hf or not hf.lower().endswith((".htm", ".html")):
            continue
        cat = (rp.findtext("MenuCategory") or "").strip()
        sn = (rp.findtext("ShortName") or "").strip()
        sn_l = sn.lower()

        if cat == "Cover":
            if "audit" in sn_l or len(selected) == 0:
                selected.append((cat, sn, hf))
        elif cat == "Statements":
            selected.append((cat, sn, hf))
        elif cat == "Notes" and notes_added < 10:
            if notes_added < 4 or any(k in sn_l for k in key_note_kw):
                selected.append((cat, sn, hf))
                notes_added += 1

    # Ensure we actually have real Statements (not just Cover)
    stmt_count = sum(1 for c, _, _ in selected if c == "Statements")
    if stmt_count == 0:
        # Fallback: take first 8 R*.htm files if MenuCategory was omitted in older 20-F/10-K
        for rp in reports[:10]:
            hf = (rp.findtext("HtmlFileName") or "").strip()
            sn = (rp.findtext("ShortName") or "").strip()
            if hf and hf.lower().endswith((".htm", ".html")):
                selected.append(("Statements", sn, hf))
        if not selected:
            return False, 0, "No statement tables in FilingSummary.xml"

    # Fetch SEC's official report.css if clean CSS (ignore SGML-wrapped files)
    sec_css = ""
    try:
        r_css = sec_get(session, bucket, base_url + "report.css", timeout=12)
        if r_css.status_code == 200 and len(r_css.text) < 200_000 and "<DOCUMENT>" not in r_css.text[:120]:
            sec_css = r_css.text
    except Exception:
        pass

    sections_html: list[str] = []
    for idx, (cat, sn, hf) in enumerate(selected):
        try:
            r_h = sec_get(session, bucket, base_url + hf, timeout=20)
            if r_h.status_code != 200 or not r_h.text:
                continue
            inner = extract_body_inner(r_h.text)
            brk = ' class="sec-section first"' if idx == 0 else ' class="sec-section"'
            sections_html.append(
                f'<section{brk}><div class="sec-cat">{cat} — {sn}</div>{inner}</section>'
            )
        except Exception:
            continue

    if len(sections_html) < 2:
        return False, 0, "Too few official SEC statement tables downloaded"

    print_css = """
    @page { size: A4 landscape; margin: 10mm 10mm 11mm 10mm; }
    body { font-family: Arial, Helvetica, sans-serif; font-size: 8.8pt; color: #111; margin: 0; background: #fff; }
    .sec-banner {
      border-bottom: 2px solid #111; padding: 0 0 8px 0; margin-bottom: 12px;
      display: flex; justify-content: space-between; align-items: baseline; flex-wrap: wrap;
    }
    .sec-banner h1 { font-size: 13pt; margin: 0; color: #000; }
    .sec-banner .meta { font-size: 8.5pt; color: #444; }
    .sec-section { page-break-before: always; }
    .sec-section.first { page-break-before: auto; }
    .sec-cat {
      font-size: 7.5pt; text-transform: uppercase; letter-spacing: 0.06em;
      color: #555; border-bottom: 1px solid #ccc; padding-bottom: 3px; margin-bottom: 8px;
    }
    table.report { width: 100% !important; border-collapse: collapse; font-size: 8pt; margin-bottom: 10px; }
    table.report th { background: #eef1f5; color: #111; border: 1px solid #bfc6d0; padding: 4px 6px; font-weight: 700; text-align: left; }
    table.report td { border-bottom: 1px solid #dfe4ea; padding: 3.5px 6px; vertical-align: top; }
    table.report td.nump, table.report td.num { text-align: right; white-space: nowrap; font-variant-numeric: tabular-nums; }
    table.report tr.reu td, table.report tr.rou td { font-weight: 700; border-top: 1px solid #888; border-bottom: 2px double #111; background: #f6f8fa; }
    table.report tr.ro td { background: #fafbfc; }
    tr { page-break-inside: avoid; }
    """

    full_html = (
        f"<!DOCTYPE html><html><head><meta charset='utf-8'>"
        f"<base href='{base_url}'>"
        f"<style>{sec_css}\n{print_css}</style></head><body>"
        f"<div class='sec-banner'>"
        f"<h1>{ticker} — Official SEC Audited Financial Statements (Form {form}, FY{fy})</h1>"
        f"<div class='meta'>Filed: {filing_date} &nbsp;|&nbsp; Accession: {acc} &nbsp;|&nbsp; Source: SEC EDGAR (sec.gov)</div>"
        f"</div>"
        + "\n".join(sections_html)
        + "</body></html>"
    )

    ok = render_html_to_pdf(full_html, out_pdf, timeout_sec=75)
    if not ok:
        return False, 0, "HTML->PDF render failed"
    valid, reason, pages = validate_pdf(out_pdf, min_bytes=12_000, min_pages=2)
    if not valid:
        out_pdf.unlink(missing_ok=True)
        return False, 0, reason
    return True, pages, f"FY{fy} Official SEC {form} Financial Statements ({pages}p)"


def build_sec_annual_pdf(
    session,
    bucket: TokenBucket,
    ticker: str,
    cik_int: str,
    acc: str,
    form: str,
    primary_doc: str,
    filing_date: str,
    out_pdf: Path,
) -> tuple[bool, int, str]:
    """
    Download the REAL complete official SEC Form 10-K / 20-F / 40-F primary document
    and render it faithfully to PDF (verbatim company annual report filing).
    """
    acc_nd = acc.replace("-", "")
    base_url = f"https://www.sec.gov/Archives/edgar/data/{cik_int}/{acc_nd}/"
    doc_url = base_url + primary_doc
    r = sec_get(session, bucket, doc_url, timeout=45)
    if r.status_code != 200 or not r.content:
        return False, 0, f"Primary doc HTTP {r.status_code}"

    # If the SEC primary document is ALREADY a real PDF, save it directly!
    if r.content[:4] == b"%PDF":
        out_pdf.parent.mkdir(parents=True, exist_ok=True)
        tmp = out_pdf.with_suffix(".part.pdf")
        tmp.write_bytes(r.content)
        valid, reason, pages = validate_pdf(tmp, min_bytes=50_000, min_pages=5)
        if valid:
            os.replace(tmp, out_pdf)
            return True, pages, f"Official SEC {form} PDF ({filing_date}, {pages}p)"
        tmp.unlink(missing_ok=True)

    html_raw = r.text
    # Remove hidden inline-XBRL header blocks (<ix:header>...</ix:header>) so print is clean
    html_clean = re.sub(r"<ix:header\b[^>]*>.*?</ix:header>", "", html_raw, flags=re.I | re.S)
    html_clean = re.sub(r"<script\b[^>]*>.*?</script>", "", html_clean, flags=re.I | re.S)
    inject = (
        f"<base href='{base_url}'>"
        "<style>@page{size:A4 portrait;margin:12mm 11mm;} "
        "body{max-width:100%!important;background:#fff!important;} "
        "table{max-width:100%!important;} img{max-width:100%!important;height:auto!important;}</style>"
    )
    if re.search(r"<head[^>]*>", html_clean, re.I):
        html_clean = re.sub(r"(<head[^>]*>)", r"\1" + inject, html_clean, count=1, flags=re.I)
    else:
        html_clean = f"<!DOCTYPE html><html><head><meta charset='utf-8'>{inject}</head><body>{html_clean}</body></html>"

    ok = render_html_to_pdf(html_clean, out_pdf, timeout_sec=120)
    if not ok:
        return False, 0, "SEC 10-K/20-F print-to-PDF failed"
    valid, reason, pages = validate_pdf(out_pdf, min_bytes=40_000, min_pages=5)
    if not valid:
        out_pdf.unlink(missing_ok=True)
        return False, 0, reason
    return True, pages, f"Official SEC Form {form} ({filing_date}, {pages}p)"


def try_download_sec_ars_pdf(
    session,
    bucket: TokenBucket,
    cik_int: str,
    recent: dict,
    out_pdf: Path,
) -> tuple[bool, int, str, str]:
    """
    Check SEC EDGAR Form ARS (Annual Report to Security Holders) — many major US
    companies (NVIDIA, Microsoft, JPM, Walmart, etc.) file their actual glossy
    official Annual Report PDF directly on SEC.gov under Form ARS!
    """
    forms = recent.get("form") or []
    accs = recent.get("accessionNumber") or []
    prims = recent.get("primaryDocument") or []
    dates = recent.get("filingDate") or []

    for i, f in enumerate(forms):
        if f != "ARS":
            continue
        acc = str(accs[i] if i < len(accs) else "")
        prim = str(prims[i] if i < len(prims) else "")
        dt = str(dates[i] if i < len(dates) else "")
        if not acc:
            continue
        acc_nd = acc.replace("-", "")
        base_url = f"https://www.sec.gov/Archives/edgar/data/{cik_int}/{acc_nd}/"
        pdf_urls: list[str] = []
        if prim.lower().endswith(".pdf"):
            pdf_urls.append(base_url + prim)
        else:
            # Inspect index.json for PDF files inside the ARS submission
            try:
                r_idx = sec_get(session, bucket, base_url + "index.json", timeout=15)
                if r_idx.status_code == 200:
                    items = r_idx.json().get("directory", {}).get("item", [])
                    pdfs = [
                        it for it in items
                        if str(it.get("name", "")).lower().endswith(".pdf")
                    ]
                    pdfs.sort(key=lambda x: -int(x.get("size") or 0))
                    for it in pdfs[:3]:
                        pdf_urls.append(base_url + str(it["name"]))
            except Exception:
                pass

        for u in pdf_urls:
            try:
                r = sec_get(session, bucket, u, timeout=90)
                if r.status_code == 200 and r.content[:4] == b"%PDF" and len(r.content) >= 150_000:
                    out_pdf.parent.mkdir(parents=True, exist_ok=True)
                    tmp = out_pdf.with_suffix(".part.pdf")
                    tmp.write_bytes(r.content)
                    ok, _, pages = validate_pdf(tmp, min_bytes=150_000, min_pages=10)
                    if ok:
                        os.replace(tmp, out_pdf)
                        return True, pages, f"Official Annual Report PDF (SEC ARS {dt}, {pages}p)", u
                    tmp.unlink(missing_ok=True)
            except Exception:
                continue
        break  # Only inspect latest ARS
    return False, 0, "", ""


def extract_pdf_links_from_html(html_text: str, page_url: str) -> list[tuple[str, str]]:
    """Return list of (absolute_pdf_url, link_context_text)."""
    out: list[tuple[str, str]] = []
    seen: set[str] = set()
    # Anchor tags with href ending in .pdf (captures anchor text too!)
    for m in re.finditer(
        r'<a\b[^>]*href=["\']([^"\']+\.pdf(?:\?[^"\']*)?)["\'][^>]*>(.*?)</a>',
        html_text,
        re.I | re.S,
    ):
        href = m.group(1).replace("&amp;", "&").strip()
        label = re.sub(r"<[^>]+>", " ", m.group(2))
        label = re.sub(r"\s+", " ", label).strip()
        abs_u = urljoin(page_url, href)
        if abs_u.startswith(("http://", "https://")) and abs_u not in seen:
            seen.add(abs_u)
            out.append((abs_u, label))
    # Any raw PDF URLs inside JSON/script attributes
    for m in re.finditer(
        r'(https?://[^\s"\'<>\\]+\.pdf(?:\?[^\s"\'<>\\]*)?|/[A-Za-z0-9_./%-]+\.pdf)',
        html_text,
        re.I,
    ):
        href = m.group(1).replace("&amp;", "&").strip()
        abs_u = urljoin(page_url, href)
        if abs_u.startswith(("http://", "https://")) and abs_u not in seen:
            seen.add(abs_u)
            out.append((abs_u, ""))
    return out


def score_esg_pdf(url: str, label: str, ticker: str) -> int:
    ul = url.lower()
    ll = label.lower()
    comb = ul + " " + ll
    score = 0
    # Positive signals for full corporate Sustainability / ESG Report
    if any(k in comb for k in ("sustainability-report", "sustainability_report", "sustainability report", "environmental-progress", "environmental_progress", "environmental progress", "esg-report", "esg_report", "esg report", "impact-report", "impact_report", "impact report", "corporate-responsibility", "corporate_responsibility", "csr-report", "csr_report")):
        score += 80
    elif any(k in comb for k in ("sustainability", "environmental", "esg", "climate", "impact", "citizenship", "responsibility")):
        score += 40
    else:
        return -100

    # Prefer newest report year
    for yr, bonus in [("2026", 45), ("2025", 38), ("2024", 26), ("2023", 14), ("2022", 6)]:
        if yr in comb:
            score += bonus
            break
    if ticker.lower() in comb:
        score += 12
    # Prefer English edition when multilingual links exist (-e.pdf, _en.pdf)
    if re.search(r"[-_]e\.pdf|[-_]en\.pdf|/en/", ul):
        score += 10
    if re.search(r"[-_]c\.pdf|[-_]zh\.pdf|[-_]jp\.pdf|[-_]cn\.pdf|[-_]de\.pdf|[-_]es\.pdf", ul):
        score -= 40
    # Reject product-specific flyers, regional datacenter sheets, policies, short indices
    bad = (
        "product", "iphone", "ipad", "macbook", "watch", "airpods",
        "datacenter", "data-center", "spain", "australia", "finland", "ireland",
        "sweden", "policy", "charter", "code-of-conduct", "supplier-code",
        "gri-index", "sasb-index", "tcfd-index", "assurance", "factsheet", "fact-sheet",
        "summary-sheet", "highlights", "infographic", "brochure", "errata", "human-rights-statement",
    )
    if any(b in comb for b in bad):
        score -= 65
    return score


def score_ir_annual_pdf(url: str, label: str, ticker: str) -> int:
    ul = url.lower()
    ll = label.lower()
    comb = ul + " " + ll
    score = 0
    if any(k in comb for k in ("20-f", "20f", "10-k", "10k", "annual-report", "annual_report", "annual%20report", "annual report")):
        score += 75
    else:
        return -100
    for yr, bonus in [("2026", 45), ("2025", 38), ("2024", 24), ("2023", 12)]:
        if yr in comb:
            score += bonus
            break
    if any(b in comb for b in ("sustainability", "esg", "proxy", "303a", "notice", "chinese", "-c.pdf", "_ch.")):
        score -= 80
    return score


def crawl_corporate_pdf(
    web_sess,
    ticker: str,
    domain: str | None,
    kind: str,  # "esg" or "annual"
    out_pdf: Path,
    exclude_sha: str | None = None,
) -> tuple[bool, int, str, str]:
    """
    Crawl official corporate ESG or IR pages for a real Sustainability Report or
    Annual Report PDF, strictly validating magic bytes, page count, and cover text.
    """
    pages: list[str] = []
    if kind == "esg":
        pages.extend(CURATED_ESG_PAGES.get(ticker, []))
        if domain:
            d = domain.lower().strip().lstrip("www.")
            pages.extend([
                f"https://esg.{d}/",
                f"https://sustainability.{d}/",
                f"https://www.{d}/sustainability/",
                f"https://www.{d}/esg/",
                f"https://www.{d}/environment/",
                f"https://www.{d}/corporate-responsibility/",
                f"https://www.{d}/impact/",
            ])
    else:
        pages.extend(CURATED_IR_ANNUAL_PAGES.get(ticker, []))
        if domain:
            d = domain.lower().strip().lstrip("www.")
            pages.extend([
                f"https://investor.{d}/annual-reports",
                f"https://investors.{d}/annual-reports",
                f"https://ir.{d}/annual-reports",
            ])

    # Deduplicate pages while preserving priority order
    seen_p: set[str] = set()
    uniq_pages = []
    for p in pages:
        if p not in seen_p:
            seen_p.add(p)
            uniq_pages.append(p)

    scored_pdfs: list[tuple[int, str, str]] = []
    seen_pdf_urls: set[str] = set()
    for pg in uniq_pages[:7]:
        try:
            r = web_sess.get(pg, timeout=12, allow_redirects=True)
            if r.status_code != 200 or not r.text:
                continue
            links = extract_pdf_links_from_html(r.text, str(r.url))
            for u, lbl in links:
                if u in seen_pdf_urls:
                    continue
                seen_pdf_urls.add(u)
                sc = score_esg_pdf(u, lbl, ticker) if kind == "esg" else score_ir_annual_pdf(u, lbl, ticker)
                if sc > 0:
                    scored_pdfs.append((sc, u, lbl))
            # Stop crawling fallback guesses once a curated page yields strong PDF hits
            if any(x[0] >= 90 for x in scored_pdfs):
                break
        except Exception:
            continue

    scored_pdfs.sort(key=lambda x: -x[0])
    for sc, u, lbl in scored_pdfs[:5]:
        try:
            r = web_sess.get(u, timeout=75, allow_redirects=True)
            if r.status_code != 200 or not r.content or r.content[:4] != b"%PDF":
                continue
            min_sz = 120_000 if kind == "esg" else 250_000
            min_pg = 8 if kind == "esg" else 15
            if len(r.content) < min_sz:
                continue
            out_pdf.parent.mkdir(parents=True, exist_ok=True)
            tmp = out_pdf.with_suffix(".part.pdf")
            tmp.write_bytes(r.content)
            ok, _, npages = validate_pdf(tmp, min_bytes=min_sz, min_pages=min_pg)
            if not ok:
                tmp.unlink(missing_ok=True)
                continue
            if exclude_sha:
                h = hashlib.sha256(r.content).hexdigest()
                if h == exclude_sha:
                    tmp.unlink(missing_ok=True)
                    continue
            front = pdf_front_text(tmp, max_pages=4)
            if kind == "esg":
                if not any(k in front for k in ("sustainability", "environmental", "esg", "climate", "emissions", "carbon", "responsibility", "impact")):
                    tmp.unlink(missing_ok=True)
                    continue
            else:
                if "sustainability report" in front[:250] and "annual report" not in front[:250] and "20-f" not in front[:400] and "10-k" not in front[:400]:
                    tmp.unlink(missing_ok=True)
                    continue
            os.replace(tmp, out_pdf)
            fname = urlparse(u).path.rsplit("/", 1)[-1] or f"{ticker}_{kind}.pdf"
            return True, npages, f"Official {fname} ({npages}p)", u
        except Exception:
            continue
    return False, 0, "", ""


def harvest_us_ticker(
    ticker: str,
    cik10: str,
    outdir: Path,
    domain: str | None = None,
    max_years: int = 5,
    manifest_path: Path | None = None,
) -> dict:
    """
    Download REAL official company PDFs for a US / Global ADR stock:
      - Financial Statements (up to 5 years, directly from SEC FilingSummary.xml)
      - Annual Report PDF (SEC ARS glossy PDF -> IR Annual/20-F PDF -> full verbatim SEC 10-K/20-F PDF)
      - Sustainability / ESG Report PDF (official corporate ESG portal PDF)
    """
    from curl_cffi import requests as creq

    ticker_u = ticker.strip().upper()
    outdir = Path(outdir)
    outdir.mkdir(parents=True, exist_ok=True)
    store = UsManifest(manifest_path or Path("data/cache/us_manifest.sqlite"))
    bucket = TokenBucket(rps=5.0)
    sec_sess = creq.Session()
    web_sess = creq.Session(impersonate="chrome")

    result: dict = {
        "financial": None,
        "financials": [],
        "annual": None,
        "esg": None,
        "titles": {},
        "warnings": [],
    }

    cik_clean = re.sub(r"\D", "", cik10 or "").zfill(10)
    cik_int = cik_clean.lstrip("0") or "0"

    recent: dict = {}
    annual_filings: list[tuple[int, str, str, str, str]] = []  # (fy, form, filing_date, acc, prim)
    if cik_int != "0":
        try:
            r_sub = sec_get(
                sec_sess,
                bucket,
                f"https://data.sec.gov/submissions/CIK{cik_clean}.json",
                timeout=20,
            )
            if r_sub.status_code == 200:
                sub = r_sub.json()
                filings_obj = sub.get("filings", {}) or {}
                recent = filings_obj.get("recent", {}) or {}
                seen_fy: set[int] = set()

                def collect(batch: dict) -> None:
                    forms = batch.get("form") or []
                    dates = batch.get("filingDate") or []
                    rdates = batch.get("reportDate") or []
                    accs = batch.get("accessionNumber") or []
                    prims = batch.get("primaryDocument") or []
                    for i, f in enumerate(forms):
                        if len(annual_filings) >= max_years:
                            return
                        if f not in ("10-K", "20-F", "40-F"):
                            continue
                        fdt = str(dates[i] if i < len(dates) else "")
                        rdt = str(rdates[i] if i < len(rdates) else "")
                        acc = str(accs[i] if i < len(accs) else "")
                        prim = str(prims[i] if i < len(prims) else "")
                        if not acc:
                            continue
                        # Determine fiscal year from reportDate (prefer) or filingDate
                        fy = 0
                        if len(rdt) >= 4 and rdt[:4].isdigit():
                            fy = int(rdt[:4])
                            # January fiscal year-end (like NVDA Jan 25, 2026) is FY2026
                        elif len(fdt) >= 4 and fdt[:4].isdigit():
                            fy = int(fdt[:4])
                        if fy == 0 or fy in seen_fy:
                            continue
                        seen_fy.add(fy)
                        annual_filings.append((fy, f, fdt, acc, prim))

                collect(recent)
                # Busy filers (e.g. Walmart) only expose ~3 years of 10-Ks in
                # the "recent" window; older filings live in the extra JSON
                # chunks listed under filings.files. Fetch those (newest
                # first) until max_years annual filings are collected.
                if len(annual_filings) < max_years:
                    chunks = filings_obj.get("files") or []
                    chunks.sort(key=lambda c: str(c.get("filingFrom") or ""), reverse=True)
                    for entry in chunks:
                        if len(annual_filings) >= max_years:
                            break
                        name = str(entry.get("name") or "")
                        if not name:
                            continue
                        try:
                            r_chunk = sec_get(
                                sec_sess,
                                bucket,
                                f"https://data.sec.gov/submissions/{name}",
                                timeout=20,
                            )
                            if r_chunk.status_code == 200:
                                collect(r_chunk.json())
                        except Exception:
                            continue
        except Exception as exc:
            result["warnings"].append(f"SEC submissions lookup failed: {exc}")

    # 1) Official SEC Audited Financial Statements PDFs (up to 5 years!)
    fin_failures: list[tuple[int, str]] = []
    for fy, form, fdt, acc, _prim in annual_filings:
        dest = outdir / f"{ticker_u}_financial_{fy}.pdf"
        cache_key = f"sec_fin:{cik_clean}:{acc}"
        cached = store.get(cache_key)
        if cached:
            cpath, ctitle, _cpages = cached
            if cpath.resolve() != dest.resolve():
                shutil.copy2(cpath, dest)
            result["financials"].append({"year": fy, "path": str(dest), "title": ctitle})
            continue
        ok, pages, title = build_sec_financial_pdf(
            sec_sess, bucket, ticker_u, cik_int, acc, form, fdt, fy, dest
        )
        if ok:
            acc_nd = acc.replace("-", "")
            src_u = f"https://www.sec.gov/Archives/edgar/data/{cik_int}/{acc_nd}/FilingSummary.xml"
            store.put(cache_key, ticker_u, "financial", fy, src_u, dest, pages, title)
            result["financials"].append({"year": fy, "path": str(dest), "title": title})
        else:
            # build_sec_financial_pdf returns the failure reason in `title`.
            fin_failures.append((fy, title))

    if fin_failures:
        fy0, reason0 = fin_failures[0]
        result["warnings"].append(
            f"SEC financial PDF build failed for {len(fin_failures)} year(s) "
            f"(first: FY{fy0}: {reason0})"
        )

    if result["financials"]:
        result["financials"].sort(key=lambda x: -x["year"])
        canon = outdir / f"{ticker_u}_financial.pdf"
        shutil.copy2(result["financials"][0]["path"], canon)
        result["financial"] = str(canon)
        result["titles"]["financial"] = result["financials"][0]["title"]

    # 2) Official Full Annual Report PDF (SEC ARS -> Corporate IR -> Complete SEC 10-K/20-F)
    ann_dest = outdir / f"{ticker_u}_annual.pdf"
    ann_sha: str | None = None
    latest_fy = annual_filings[0][0] if annual_filings else 2025
    latest_acc = annual_filings[0][3] if annual_filings else ""
    ann_key = f"us_ann:{ticker_u}:{latest_acc or latest_fy}"
    cached_ann = store.get(ann_key)
    if cached_ann:
        cpath, ctitle, _cpages = cached_ann
        if cpath.resolve() != ann_dest.resolve():
            shutil.copy2(cpath, ann_dest)
        result["annual"] = str(ann_dest)
        result["titles"]["annual"] = ctitle
        ann_sha = hashlib.sha256(ann_dest.read_bytes()).hexdigest()
    else:
        got_ann = False
        # Tier 1: Official SEC Form ARS glossy Annual Report PDF
        if recent and cik_int != "0":
            ok, pages, title, src_u = try_download_sec_ars_pdf(sec_sess, bucket, cik_int, recent, ann_dest)
            if ok:
                store.put(ann_key, ticker_u, "annual", latest_fy, src_u, ann_dest, pages, title)
                result["annual"] = str(ann_dest)
                result["titles"]["annual"] = title
                ann_sha = hashlib.sha256(ann_dest.read_bytes()).hexdigest()
                got_ann = True
        # Tier 2: Official Company Investor Relations Annual Report / 20-F PDF
        if not got_ann:
            ok, pages, title, src_u = crawl_corporate_pdf(web_sess, ticker_u, domain, "annual", ann_dest)
            if ok:
                store.put(ann_key, ticker_u, "annual", latest_fy, src_u, ann_dest, pages, title)
                result["annual"] = str(ann_dest)
                result["titles"]["annual"] = title
                ann_sha = hashlib.sha256(ann_dest.read_bytes()).hexdigest()
                got_ann = True
        # Tier 3: Complete verbatim SEC Form 10-K / 20-F / 40-F printed to PDF
        if not got_ann and annual_filings:
            fy0, form0, fdt0, acc0, prim0 = annual_filings[0]
            ok, pages, title = build_sec_annual_pdf(
                sec_sess, bucket, ticker_u, cik_int, acc0, form0, prim0, fdt0, ann_dest
            )
            if ok:
                acc_nd = acc0.replace("-", "")
                src_u = f"https://www.sec.gov/Archives/edgar/data/{cik_int}/{acc_nd}/{prim0}"
                store.put(ann_key, ticker_u, "annual", fy0, src_u, ann_dest, pages, title)
                result["annual"] = str(ann_dest)
                result["titles"]["annual"] = title
                ann_sha = hashlib.sha256(ann_dest.read_bytes()).hexdigest()

    # 3) Official Company Sustainability / ESG Report PDF
    esg_dest = outdir / f"{ticker_u}_esg.pdf"
    esg_key = f"us_esg:{ticker_u}"
    cached_esg = store.get(esg_key)
    if cached_esg:
        cpath, ctitle, _cpages = cached_esg
        if cpath.resolve() != esg_dest.resolve():
            shutil.copy2(cpath, esg_dest)
        result["esg"] = str(esg_dest)
        result["titles"]["esg"] = ctitle
    else:
        ok, pages, title, src_u = crawl_corporate_pdf(
            web_sess, ticker_u, domain, "esg", esg_dest, exclude_sha=ann_sha
        )
        if ok:
            store.put(esg_key, ticker_u, "esg", latest_fy, src_u, esg_dest, pages, title)
            result["esg"] = str(esg_dest)
            result["titles"]["esg"] = title

    if not (result["financial"] or result["annual"] or result["esg"]):
        result["error"] = f"No official SEC or corporate PDF filings found for {ticker_u}"
    return result


if __name__ == "__main__":
    import sys

    if len(sys.argv) < 4:
        print("usage: us_harvester.py <TICKER> <CIK> <OUTDIR> [DOMAIN]", file=sys.stderr)
        sys.exit(2)
    dom = sys.argv[4] if len(sys.argv) >= 5 and sys.argv[4].strip() else None
    out = harvest_us_ticker(sys.argv[1], sys.argv[2], Path(sys.argv[3]), domain=dom)
    print(json.dumps(out))
