#!/usr/bin/env python3
"""
us_harvester.py — Real official company filing PDF harvester for US & Global ADR stocks.

Downloads genuine official company documents (official PDF bytes only; the app
never prints HTML to PDF and never titles an app-rendered file "Official") into `outdir`:
  1. <TICKER>_financial_<FY>.pdf (up to 5 years) + <TICKER>_financial.pdf
     -> Official PDF bytes for that fiscal year: SEC primary-document PDF, an
        official PDF in the SEC submission index, the SEC Form ARS PDF for that
        period, or the company IR 10-K/20-F PDF. The full official filing PDF is
        shipped as-is (statement-page extraction is unreliable across filers).
        If no official PDF exists for a FY, the file is left missing with a warning.
  2. <TICKER>_annual.pdf
     -> Priority 1: Official SEC EDGAR Form ARS (glossy Annual Report PDF).
     -> Priority 2: Official SEC primary-document PDF (10-K / 20-F / 40-F filed as PDF).
     -> Priority 3: Official Company Investor Relations Annual Report / 20-F / 10-K PDF.
     -> HTML-only filers get annual=None plus a warning; HTML is never printed.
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
import sys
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
    # Verified live: tesla.com/impact links the official Impact Report PDFs
    # (e.g. https://tesla.com/ns_videos/2025-tesla-impact-report.pdf).
    "TSLA": [
        "https://www.tesla.com/impact",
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


def is_official_pdf_url(url: str) -> bool:
    """True when the URL path itself names a PDF (query/fragment ignored)."""
    try:
        return urlparse(url).path.lower().endswith(".pdf")
    except Exception:
        return False


def pdf_producer(path: Path) -> str:
    try:
        import pymupdf as fitz

        doc = fitz.open(str(path))
        prod = str(doc.metadata.get("producer") or "")
        doc.close()
        return prod
    except Exception:
        return ""


def is_app_printed_producer(producer: str) -> bool:
    """Chromium (Skia/PDF) and PyMuPDF/MuPDF stamps mark PDFs this app printed.

    Official downloads must never carry those producers; an app-printed file
    titled 'Official' was exactly the incident behind this rework.
    """
    p = (producer or "").lower()
    return "skia" in p or "mupdf" in p


def save_official_pdf_bytes(
    content: bytes, out_pdf: Path, min_bytes: int, min_pages: int
) -> tuple[bool, int]:
    """Validate official PDF *bytes* and atomically place them at out_pdf.

    Rejects non-PDFs, stubs, and app-printed producers (Skia/MuPDF).
    """
    if not content or content[:4] != b"%PDF" or len(content) < min_bytes:
        return False, 0
    out_pdf.parent.mkdir(parents=True, exist_ok=True)
    tmp = out_pdf.with_suffix(".part.pdf")
    try:
        tmp.write_bytes(content)
        ok, _, pages = validate_pdf(tmp, min_bytes=min_bytes, min_pages=min_pages)
        if not ok:
            tmp.unlink(missing_ok=True)
            return False, pages
        if is_app_printed_producer(pdf_producer(tmp)):
            tmp.unlink(missing_ok=True)
            return False, pages
        os.replace(tmp, out_pdf)
        return True, pages
    except Exception:
        tmp.unlink(missing_ok=True)
        return False, 0


def download_official_pdf(
    get_fn, url: str, out_pdf: Path, min_bytes: int, min_pages: int, timeout: int = 90
) -> tuple[bool, int]:
    """GET url via get_fn(timeout=...) and save validated official PDF bytes."""
    try:
        r = get_fn(url, timeout=timeout)
    except TypeError:
        r = get_fn(url)
    if getattr(r, "status_code", 0) != 200 or not getattr(r, "content", None):
        return False, 0
    return save_official_pdf_bytes(r.content, out_pdf, min_bytes, min_pages)


def purge_stale_us_rows(store: "UsManifest", ticker: str) -> int:
    """Drop pre-v3 cache rows for a ticker (printed/rebuilt or non-PDF sources).

    v3 keys are ``sec_fin:v3:...``, ``us_ann:v3:...``, ``us_esg:v3:...`` and every
    surviving row must point at a .pdf source URL. Returns rows deleted.
    """
    rows = store.db.execute(
        "SELECT cache_key, source_url FROM us_docs WHERE ticker=?", (ticker,)
    ).fetchall()
    doomed = [
        k for k, u in rows
        if ":v3:" not in (k or "") or not is_official_pdf_url(u or "")
    ]
    for k in doomed:
        store.db.execute("DELETE FROM us_docs WHERE cache_key=?", (k,))
    if doomed:
        store.db.commit()
    return len(doomed)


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
        # Suppress console window flashes on Windows. stdout must stay clean
        # (Rust host JSON protocol), but stderr is captured so a failed render
        # leaves a reason instead of failing silently.
        creationflags = 0x08000000 if os.name == "nt" else 0
        for headless_flag in ("--headless=new", "--headless"):
            cmd[1] = headless_flag
            try:
                proc = subprocess.run(
                    cmd,
                    stdout=subprocess.DEVNULL,
                    stderr=subprocess.PIPE,
                    timeout=timeout_sec,
                    creationflags=creationflags,
                )
                if proc.returncode != 0:
                    tail = (proc.stderr or b"")[-400:].decode("utf-8", "replace")
                    print(
                        f"[sec-pdf] chromium failed rc={proc.returncode}: {tail}",
                        file=sys.stderr,
                    )
            except Exception as exc:
                print(f"[sec-pdf] chromium error: {exc}", file=sys.stderr)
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
        # Landscape: SEC statement tables are wide; portrait clips them.
        mediabox = pymupdf.paper_rect("a4-l")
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
        if more:
            # Story still had content left when the page cap hit: the output
            # would be silently truncated, so fail instead of shipping it.
            writer = None
            story = None
            tmp.unlink(missing_ok=True)
            print(
                f"[sec-pdf] pymupdf render truncated at {max_pages} pages",
                file=sys.stderr,
            )
            return False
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
    # Chromium only. The PyMuPDF Story fallback ignores @page landscape and
    # page-break rules and clips wide SEC tables (see TSM FY2025 incident):
    # a loud failure beats a corrupt PDF. html_to_pdf_pymupdf remains for
    # small synthetic documents and tests.
    return html_to_pdf_chromium(html_str, out_pdf, timeout_sec=timeout_sec)


def render_sections_to_pdf(
    section_htmls: list[str], banner_html: str, out_pdf: Path, timeout_sec: int = 45
) -> bool:
    """Render each SEC section with Chromium (landscape) and merge.

    One giant combined HTML previously timed out in headless Chromium and
    the silent fallback shipped a clipped portrait PDF. Per-section jobs
    bound memory/time and make the failing section identifiable.
    """
    import pymupdf as fitz

    out_abs = out_pdf.resolve()
    out_abs.parent.mkdir(parents=True, exist_ok=True)
    tmp_dir = Path(tempfile.mkdtemp(prefix="idx_sec_merge_"))
    parts: list[Path] = []
    try:
        for i, sec_html in enumerate(section_htmls):
            part = tmp_dir / f"part{i:03d}.pdf"
            first = banner_html if i == 0 else ""
            if not render_html_to_pdf(first + sec_html, part, timeout_sec=timeout_sec):
                print(f"[sec-pdf] section {i} render failed", file=sys.stderr)
                return False
            parts.append(part)
        merged = fitz.open()
        for part in parts:
            src = fitz.open(str(part))
            merged.insert_pdf(src)
            src.close()
        tmp_out = tmp_dir / "merged.pdf"
        merged.save(str(tmp_out), deflate=True)
        merged.close()
        ok, _, _ = validate_pdf(tmp_out, min_bytes=12_000, min_pages=2)
        if not ok:
            return False
        shutil.copy2(tmp_out, out_abs)
        return True
    except Exception as exc:
        print(f"[sec-pdf] section merge failed: {exc}", file=sys.stderr)
        return False
    finally:
        shutil.rmtree(tmp_dir, ignore_errors=True)


def validate_financial_pdf(path: Path, expected_names: list[str]) -> tuple[bool, str, int]:
    """Completeness gate for SEC financial PDFs (beyond size/page checks)."""
    ok, reason, pages = validate_pdf(path, min_bytes=12_000, min_pages=2)
    if not ok:
        return ok, reason, pages
    try:
        import pymupdf as fitz

        doc = fitz.open(str(path))
        texts = [p.get_text() or "" for p in doc]
        n = len(doc)
        # Every selected section heading must be present in the output.
        def norm(s: str) -> str:
            return re.sub(r"[^A-Z0-9]", "", s.upper())

        haystack = norm(" ".join(texts))
        missing = [nm for nm in expected_names if norm(nm) not in haystack]
        if missing:
            doc.close()
            return False, f"missing_sections:{missing[:3]}", n
        # Trailing "(Continued)" means the last table was cut off mid-flow.
        if texts and texts[-1].rstrip().endswith("(Continued)"):
            doc.close()
            return False, "truncated_last_page", n
        # Header-only ghost pages indicate a broken table/page split.
        near_empty = sum(1 for t in texts if len(t.strip()) < 120)
        if near_empty > max(1, n // 20):
            doc.close()
            return False, f"near_empty_pages:{near_empty}", n
        # No text may be clipped outside the page rect.
        for page in doc:
            r = page.rect
            for b in page.get_text("blocks"):
                if b[0] < -1 or b[1] < -1 or b[2] > r.width + 1 or b[3] > r.height + 1:
                    doc.close()
                    return False, "clipped_text_outside_page", n
        doc.close()
        return True, "", n
    except Exception as exc:
        return False, f"unreadable:{type(exc).__name__}", pages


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


def _sec_index_pdf_urls(session, bucket, cik_int: str, acc: str, limit: int = 5) -> list[str]:
    """PDF files inside one SEC submission folder, largest first."""
    acc_nd = acc.replace("-", "")
    base_url = f"https://www.sec.gov/Archives/edgar/data/{cik_int}/{acc_nd}/"
    try:
        r_idx = sec_get(session, bucket, base_url + "index.json", timeout=15)
        if r_idx.status_code != 200:
            return []
        items = r_idx.json().get("directory", {}).get("item", [])
        pdfs = [it for it in items if str(it.get("name", "")).lower().endswith(".pdf")]
        pdfs.sort(key=lambda x: -int(x.get("size") or 0))
        return [base_url + str(it["name"]) for it in pdfs[:limit]]
    except Exception:
        return []


def download_official_financial_pdf(
    session,
    bucket: TokenBucket,
    ticker: str,
    cik_int: str,
    form: str,
    filing_date: str,
    acc: str,
    prim: str,
    fy: int,
    out_pdf: Path,
    ars_candidates: list | None = None,
    ir_candidates: list | None = None,
    web_sess=None,
) -> tuple[bool, int, str, str]:
    """FY financials from official PDF *bytes* only. Never prints HTML.

    Priority: (1) SEC primary-document PDF, (2) official PDF inside the SEC
    submission index whose name hints the form/annual/financial statements,
    (3) SEC Form ARS PDF whose reportDate year == fy, (4) company IR annual
    PDF candidates collected for this ticker whose URL/label names fy.
    The full official filing PDF is shipped as-is: extracting statement
    page-ranges reliably across filers is not feasible, and a partial extract
    would look like the truncated PDFs from the earlier incident.
    Returns (ok, pages, title, source_url). No Chromium call is ever made.
    """
    def sec_try(url: str):
        return download_official_pdf(
            lambda u, timeout=90: sec_get(session, bucket, u, timeout=timeout),
            url,
            out_pdf,
            min_bytes=50_000,
            min_pages=5,
            timeout=120,
        )

    acc_nd = acc.replace("-", "")
    base_url = f"https://www.sec.gov/Archives/edgar/data/{cik_int}/{acc_nd}/"

    # 1) SEC primary document filed as a PDF.
    if prim and prim.lower().endswith(".pdf"):
        ok, pages = sec_try(base_url + prim)
        if ok:
            return True, pages, f"Official SEC Form {form} PDF FY{fy} (full filing, {pages}p)", base_url + prim

    # 2) Official PDFs inside the submission index (e.g. a 10-K filed with a
    #    PDF financial-statements exhibit). Name must hint the real document.
    hints = ("10-k", "10k", "20-f", "20f", "40-f", "40f", "financial", "annual")
    form_hint = form.lower().replace("-", "")
    for u in _sec_index_pdf_urls(session, bucket, cik_int, acc):
        nm = urlparse(u).path.lower()
        if any(h in nm for h in hints) or form_hint in nm.replace("-", "").replace("_", ""):
            ok, pages = sec_try(u)
            if ok:
                return True, pages, f"Official SEC Form {form} PDF FY{fy} (full filing, {pages}p)", u

    # 3) SEC Form ARS (glossy annual report, contains audited statements)
    #    for the same reportDate year, newest first.
    for cand in ars_candidates or []:
        if not isinstance(cand, dict):
            continue
        rdt = str(cand.get("rdt") or "")
        if fy and rdt[:4] != str(fy):
            continue
        cacc = str(cand.get("acc") or "")
        cprim = str(cand.get("prim") or "")
        if not cacc or not cprim.lower().endswith(".pdf"):
            continue
        curl = f"https://www.sec.gov/Archives/edgar/data/{cik_int}/{cacc.replace('-', '')}/{cprim}"
        ok, pages = sec_try(curl)
        if ok:
            return True, pages, f"Official SEC ARS Annual Report PDF FY{fy} (audited statements, {pages}p)", curl

    # 4) Company IR annual/10-K/20-F PDF whose URL or label names this FY.
    if ir_candidates and web_sess is not None:
        matched = []
        for sc, u, lbl in ir_candidates:
            comb = (u + " " + lbl).lower()
            years = [int(y) for y in re.findall(r"\b(20\d\d)\b", comb)]
            if fy in years:
                matched.append((sc, u, lbl))
        for sc, u, lbl in sorted(matched, key=lambda x: -x[0]):
            if not is_official_pdf_url(u):
                continue
            ok, pages = download_official_pdf(
                lambda uu, timeout=90: web_sess.get(uu, timeout=timeout, allow_redirects=True),
                u, out_pdf, min_bytes=150_000, min_pages=10, timeout=120,
            )
            if ok:
                fname = urlparse(u).path.rsplit("/", 1)[-1] or "IR annual report"
                return True, pages, f"Official {fname} (Form {form} FY{fy}, {pages}p)", u

    return False, 0, f"no official PDF for FY{fy} (SEC primary/index/ARS/IR); app-printed rebuild disabled", ""


def download_official_sec_primary_pdf(
    session,
    bucket: TokenBucket,
    ticker: str,
    cik_int: str,
    acc: str,
    form: str,
    primary_doc: str,
    filing_date: str,
    out_pdf: Path,
) -> tuple[bool, int, str, str]:
    """Download the SEC primary document only when it is filed as a real PDF.

    HTML primaries return False (never printed); callers fall through to the
    IR annual PDF or report annual=None with a warning.
    """
    if not primary_doc or not primary_doc.lower().endswith(".pdf"):
        return False, 0, "SEC primary document is HTML-only; print-to-PDF disabled", ""
    acc_nd = acc.replace("-", "")
    doc_url = f"https://www.sec.gov/Archives/edgar/data/{cik_int}/{acc_nd}/{primary_doc}"
    ok, pages = download_official_pdf(
        lambda u, timeout=90: sec_get(session, bucket, u, timeout=timeout),
        doc_url, out_pdf, min_bytes=50_000, min_pages=5, timeout=120,
    )
    if not ok:
        return False, 0, f"SEC primary PDF download/validation failed: {primary_doc}", ""
    return True, pages, f"Official SEC Form {form} PDF ({filing_date}, {pages}p)", doc_url


def _ars_candidates_from(recent_or_list) -> list[dict]:
    """Normalize a submissions `recent` dict or candidate list to ARS dicts.

    Each dict: {acc, prim, fdt, rdt}. List inputs keep their order
    (callers pass newest first); dict inputs use filing order (newest first
    in SEC submissions payloads).
    """
    out: list[dict] = []
    if isinstance(recent_or_list, dict):
        forms = recent_or_list.get("form") or []
        accs = recent_or_list.get("accessionNumber") or []
        prims = recent_or_list.get("primaryDocument") or []
        dates = recent_or_list.get("filingDate") or []
        rdates = recent_or_list.get("reportDate") or []
        for i, f in enumerate(forms):
            if f != "ARS":
                continue
            out.append({
                "acc": str(accs[i] if i < len(accs) else ""),
                "prim": str(prims[i] if i < len(prims) else ""),
                "fdt": str(dates[i] if i < len(dates) else ""),
                "rdt": str(rdates[i] if i < len(rdates) else ""),
            })
    elif isinstance(recent_or_list, list):
        for c in recent_or_list:
            if isinstance(c, dict):
                out.append({
                    "acc": str(c.get("acc") or ""),
                    "prim": str(c.get("prim") or ""),
                    "fdt": str(c.get("fdt") or ""),
                    "rdt": str(c.get("rdt") or ""),
                })
            elif isinstance(c, (tuple, list)) and len(c) >= 2:
                out.append({
                    "acc": str(c[0]),
                    "prim": str(c[1]),
                    "fdt": str(c[2]) if len(c) > 2 else "",
                    "rdt": str(c[3]) if len(c) > 3 else "",
                })
    return [c for c in out if c["acc"]]


def try_download_sec_ars_pdf(
    session,
    bucket: TokenBucket,
    cik_int: str,
    recent,
    out_pdf: Path,
) -> tuple[bool, int, str, str]:
    """
    Try SEC EDGAR Form ARS PDFs (the glossy official Annual Report) newest
    first, across every candidate filing supplied (recent window plus older
    submission chunks). Unlike the old code this keeps going past a first
    ARS that fails to download or validate, until one candidate passes.
    `recent` may be a submissions `recent` dict or a list of ARS dicts.
    """
    for cand in _ars_candidates_from(recent):
        acc = cand["acc"]
        prim = cand["prim"]
        dt = cand["fdt"]
        acc_nd = acc.replace("-", "")
        base_url = f"https://www.sec.gov/Archives/edgar/data/{cik_int}/{acc_nd}/"
        pdf_urls: list[str] = []
        if prim.lower().endswith(".pdf"):
            pdf_urls.append(base_url + prim)
        else:
            pdf_urls.extend(_sec_index_pdf_urls(session, bucket, cik_int, acc, limit=3))

        for u in pdf_urls:
            ok, pages = download_official_pdf(
                lambda uu, timeout=90: sec_get(session, bucket, uu, timeout=timeout),
                u, out_pdf, min_bytes=150_000, min_pages=10, timeout=120,
            )
            if ok:
                return True, pages, f"Official Annual Report PDF (SEC ARS {dt}, {pages}p)", u
        # No break: a failed first ARS must not stop the search.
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


def extract_html_links(html_text: str, page_url: str) -> list[tuple[str, str]]:
    """Return (absolute_url, label) for non-PDF anchor links on a page."""
    out: list[tuple[str, str]] = []
    seen: set[str] = set()
    for m in re.finditer(
        r'<a\b[^>]*href=["\']([^"\']+)["\'][^>]*>(.*?)</a>', html_text, re.I | re.S
    ):
        href = m.group(1).replace("&amp;", "&").strip()
        if href.startswith(("#", "javascript:", "mailto:", "tel:")):
            continue
        if href.lower().split("?")[0].endswith(".pdf"):
            continue
        label = re.sub(r"<[^>]+>", " ", m.group(2))
        label = re.sub(r"\s+", " ", label).strip()
        abs_u = urljoin(page_url, href)
        if abs_u.startswith(("http://", "https://")) and abs_u not in seen:
            seen.add(abs_u)
            out.append((abs_u, label))
    return out


def _seed_pages(ticker: str, domain: str | None, kind: str) -> list[str]:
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
                f"https://www.{d}/responsibility/",
                f"https://www.{d}/sustainability/reports/",
            ])
    else:
        pages.extend(CURATED_IR_ANNUAL_PAGES.get(ticker, []))
        if domain:
            d = domain.lower().strip().lstrip("www.")
            pages.extend([
                f"https://investor.{d}/annual-reports",
                f"https://investors.{d}/annual-reports",
                f"https://ir.{d}/annual-reports",
                f"https://investor.{d}/annual-report",
                f"https://investor.{d}/financial-information/annual-reports",
                f"https://investor.{d}/financial-information/sec-filings",
                f"https://www.{d}/investors/annual-reports",
                f"https://www.{d}/annual-reports/",
            ])
    seen_p: set[str] = set()
    uniq: list[str] = []
    for pg in pages:
        if pg not in seen_p:
            seen_p.add(pg)
            uniq.append(pg)
    return uniq


def collect_corporate_candidates(
    web_sess, ticker: str, domain: str | None, kind: str
) -> list[tuple[int, str, str]]:
    """Collect scored official-PDF candidates from IR/ESG pages.

    Visits seed pages (curated plus domain guesses), then follows one level
    of same-host index links whose URL/label matches the kind (annual-report
    indexes, sustainability report indexes), extracting PDF links from those
    too. Bounded: at most 10 seeds + 10 followed pages.
    """
    score_fn = score_esg_pdf if kind == "esg" else score_ir_annual_pdf
    follow_kw = (
        ("sustainability", "esg", "impact", "environment", "responsibility", "climate")
        if kind == "esg"
        else ("annual", "10-k", "20-f", "financial", "sec-filing", "filing")
    )
    scored: list[tuple[int, str, str]] = []
    seen_pdf_urls: set[str] = set()
    visited: set[str] = set()
    follow_queue: list[str] = []

    def harvest_page(url: str) -> None:
        try:
            r = web_sess.get(url, timeout=15, allow_redirects=True)
        except Exception:
            return
        final_url = str(getattr(r, "url", url))
        if getattr(r, "status_code", 0) != 200 or not getattr(r, "text", None):
            return
        # A seed URL may itself be a direct PDF link target.
        if is_official_pdf_url(final_url):
            return
        for u, lbl in extract_pdf_links_from_html(r.text, final_url):
            if u in seen_pdf_urls:
                continue
            seen_pdf_urls.add(u)
            sc = score_fn(u, lbl, ticker)
            if sc > 0:
                scored.append((sc, u, lbl))
        host = urlparse(final_url).netloc
        for u, lbl in extract_html_links(r.text, final_url):
            if urlparse(u).netloc != host or u in visited or u in follow_queue:
                continue
            comb = (u + " " + lbl).lower()
            if any(k in comb for k in follow_kw):
                follow_queue.append(u)

    for pg in _seed_pages(ticker, domain, kind)[:10]:
        visited.add(pg)
        harvest_page(pg)
        if any(x[0] >= 90 for x in scored) and len(follow_queue) == 0:
            break
    followed = 0
    while follow_queue and followed < 10:
        nxt = follow_queue.pop(0)
        if nxt in visited:
            continue
        visited.add(nxt)
        harvest_page(nxt)
        followed += 1
    scored.sort(key=lambda x: -x[0])
    return scored


def try_corporate_candidates(
    web_sess,
    ticker: str,
    kind: str,
    candidates: list[tuple[int, str, str]],
    out_pdf: Path,
    exclude_sha: str | None = None,
    try_limit: int = 12,
) -> tuple[bool, int, str, str]:
    """Download/validate candidates in score order until one passes."""
    for sc, u, lbl in candidates[:try_limit]:
        if not is_official_pdf_url(u):
            continue
        try:
            # Official glossy reports can exceed 100MB (Tesla 2025 Impact
            # Report is ~130MB); a 90s cap made the newest candidate time
            # out and silently fall through to an older edition.
            r = web_sess.get(u, timeout=300, allow_redirects=True)
            if r.status_code != 200 or not r.content or r.content[:4] != b"%PDF":
                continue
            min_sz = 120_000 if kind == "esg" else 250_000
            min_pg = 8 if kind == "esg" else 15
            if len(r.content) < min_sz:
                continue
            if exclude_sha and hashlib.sha256(r.content).hexdigest() == exclude_sha:
                continue
            out_pdf.parent.mkdir(parents=True, exist_ok=True)
            tmp = out_pdf.with_suffix(".part.pdf")
            tmp.write_bytes(r.content)
            ok, _, npages = validate_pdf(tmp, min_bytes=min_sz, min_pages=min_pg)
            if not ok or is_app_printed_producer(pdf_producer(tmp)):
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
    candidates = collect_corporate_candidates(web_sess, ticker, domain, kind)
    return try_corporate_candidates(web_sess, ticker, kind, candidates, out_pdf, exclude_sha=exclude_sha)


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
      - Financial Statements (up to 5 years): official PDF bytes only (SEC
        primary/index PDF, SEC ARS PDF for that FY, or company IR PDF).
        HTML is never printed; a FY with no official PDF stays missing.
      - Annual Report PDF (SEC ARS glossy PDF -> SEC primary PDF -> IR Annual/20-F PDF)
      - Sustainability / ESG Report PDF (official corporate ESG portal PDF)
    """
    from curl_cffi import requests as creq

    ticker_u = ticker.strip().upper()
    outdir = Path(outdir)
    outdir.mkdir(parents=True, exist_ok=True)
    store = UsManifest(manifest_path or Path("data/cache/us_manifest.sqlite"))
    # v3: purge rows recorded for app-printed/rebuilt PDFs or non-PDF sources.
    try:
        purge_stale_us_rows(store, ticker.strip().upper())
    except Exception:
        pass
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
    ars_candidates: list[dict] = []  # SEC Form ARS filings, newest first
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

                seen_ars_acc: set[str] = set()

                def collect(batch: dict) -> None:
                    forms = batch.get("form") or []
                    dates = batch.get("filingDate") or []
                    rdates = batch.get("reportDate") or []
                    accs = batch.get("accessionNumber") or []
                    prims = batch.get("primaryDocument") or []
                    for i, f in enumerate(forms):
                        fdt = str(dates[i] if i < len(dates) else "")
                        rdt = str(rdates[i] if i < len(rdates) else "")
                        acc = str(accs[i] if i < len(accs) else "")
                        prim = str(prims[i] if i < len(prims) else "")
                        if f == "ARS":
                            # Capture every ARS filing (recent + older chunks)
                            # so the annual/financial tiers can retry past a
                            # failed first ARS instead of giving up.
                            if acc and acc not in seen_ars_acc:
                                seen_ars_acc.add(acc)
                                ars_candidates.append(
                                    {"acc": acc, "prim": prim, "fdt": fdt, "rdt": rdt}
                                )
                            continue
                        if len(annual_filings) >= max_years:
                            continue
                        if f not in ("10-K", "20-F", "40-F"):
                            continue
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
                if len(annual_filings) < max_years or not ars_candidates:
                    chunks = filings_obj.get("files") or []
                    chunks.sort(key=lambda c: str(c.get("filingFrom") or ""), reverse=True)
                    chunks_checked = 0
                    for entry in chunks:
                        if len(annual_filings) >= max_years and (ars_candidates or chunks_checked >= 3):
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
                            chunks_checked += 1
                            if r_chunk.status_code == 200:
                                collect(r_chunk.json())
                        except Exception:
                            continue
        except Exception as exc:
            result["warnings"].append(f"SEC submissions lookup failed: {exc}")

    # 1) Official financial PDFs per FY: official bytes only, never printed.
    fin_failures: list[tuple[int, str]] = []
    ir_annual_candidates: list | None = None  # collected lazily, shared per FY
    for fy, form, fdt, acc, prim in annual_filings:
        dest = outdir / f"{ticker_u}_financial_{fy}.pdf"
        # v3: official-PDF-byte downloads only. v2 rows held app-printed PDFs.
        cache_key = f"sec_fin:v3:{cik_clean}:{acc}"
        cached = store.get(cache_key)
        if cached:
            cpath, ctitle, _cpages = cached
            if cpath.resolve() != dest.resolve():
                shutil.copy2(cpath, dest)
            result["financials"].append({"year": fy, "path": str(dest), "title": ctitle})
            continue
        if ir_annual_candidates is None:
            ir_annual_candidates = collect_corporate_candidates(web_sess, ticker_u, domain, "annual")
        ok, pages, title, src_u = download_official_financial_pdf(
            sec_sess, bucket, ticker_u, cik_int, form, fdt, acc, prim, fy, dest,
            ars_candidates=ars_candidates,
            ir_candidates=ir_annual_candidates,
            web_sess=web_sess,
        )
        if ok and is_official_pdf_url(src_u):
            store.put(cache_key, ticker_u, "financial", fy, src_u, dest, pages, title)
            result["financials"].append({"year": fy, "path": str(dest), "title": title})
        else:
            # No official PDF for this FY: leave it missing (never ship a
            # printed substitute) and remove any stale printed file.
            dest.unlink(missing_ok=True)
            fin_failures.append((fy, title))

    if fin_failures:
        fy0, reason0 = fin_failures[0]
        result["warnings"].append(
            f"No official PDF for {len(fin_failures)} FY financial year(s) "
            f"(first: FY{fy0}: {reason0}); those PDFs are left missing, app-printed rebuild disabled"
        )

    if result["financials"]:
        result["financials"].sort(key=lambda x: -x["year"])
        canon = outdir / f"{ticker_u}_financial.pdf"
        shutil.copy2(result["financials"][0]["path"], canon)
        result["financial"] = str(canon)
        result["titles"]["financial"] = result["financials"][0]["title"]

    # 2) Official annual report PDF: SEC ARS -> SEC primary PDF -> IR PDF.
    #    HTML primaries are never printed; failure leaves annual=None + warning.
    ann_dest = outdir / f"{ticker_u}_annual.pdf"
    ann_sha: str | None = None
    latest_fy = annual_filings[0][0] if annual_filings else 2025
    latest_acc = annual_filings[0][3] if annual_filings else ""
    latest_prim = annual_filings[0][4] if annual_filings else ""
    latest_form = annual_filings[0][1] if annual_filings else ""
    latest_fdt = annual_filings[0][2] if annual_filings else ""
    ann_key = f"us_ann:v3:{ticker_u}:{latest_acc or latest_fy}"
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

        def _ann_ok(pages: int, title: str, src_u: str) -> None:
            nonlocal got_ann, ann_sha
            store.put(ann_key, ticker_u, "annual", latest_fy, src_u, ann_dest, pages, title)
            result["annual"] = str(ann_dest)
            result["titles"]["annual"] = title
            ann_sha = hashlib.sha256(ann_dest.read_bytes()).hexdigest()
            got_ann = True

        # Tier 1: Official SEC Form ARS glossy Annual Report PDF
        # (recent + older chunks, newest first, retry past failures).
        if cik_int != "0" and (ars_candidates or recent):
            ok, pages, title, src_u = try_download_sec_ars_pdf(
                sec_sess, bucket, cik_int, ars_candidates or recent, ann_dest
            )
            if ok and is_official_pdf_url(src_u):
                _ann_ok(pages, title, src_u)
        # Tier 2: SEC primary document filed as a PDF (direct byte download).
        if not got_ann and annual_filings and latest_prim.lower().endswith(".pdf"):
            ok, pages, title, src_u = download_official_sec_primary_pdf(
                sec_sess, bucket, ticker_u, cik_int, latest_acc, latest_form,
                latest_prim, latest_fdt, ann_dest,
            )
            if ok and is_official_pdf_url(src_u):
                _ann_ok(pages, title, src_u)
        # Tier 3: Official Company Investor Relations Annual Report / 20-F PDF
        # (widened crawl with 1-level index-link following).
        if not got_ann:
            cands = ir_annual_candidates
            if cands is None:
                cands = collect_corporate_candidates(web_sess, ticker_u, domain, "annual")
            ok, pages, title, src_u = try_corporate_candidates(
                web_sess, ticker_u, "annual", cands, ann_dest
            )
            if ok and is_official_pdf_url(src_u):
                _ann_ok(pages, title, src_u)
        if not got_ann:
            # Remove a stale app-printed annual if one is masquerading here.
            if ann_dest.exists() and is_app_printed_producer(pdf_producer(ann_dest)):
                ann_dest.unlink(missing_ok=True)
            result["warnings"].append(
                f"No official annual-report PDF found for {ticker_u}; SEC HTML filing was not printed to PDF (annual=None)"
            )

    # 3) Official Company Sustainability / ESG Report PDF
    esg_dest = outdir / f"{ticker_u}_esg.pdf"
    esg_key = f"us_esg:v3:{ticker_u}"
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
        if ok and is_official_pdf_url(src_u):
            store.put(esg_key, ticker_u, "esg", latest_fy, src_u, esg_dest, pages, title)
            result["esg"] = str(esg_dest)
            result["titles"]["esg"] = title
        else:
            if esg_dest.exists() and is_app_printed_producer(pdf_producer(esg_dest)):
                esg_dest.unlink(missing_ok=True)
            result["warnings"].append(
                f"No official ESG/sustainability PDF found for {ticker_u} (esg=None)"
            )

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
