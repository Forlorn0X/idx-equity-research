#!/usr/bin/env python3
"""
IDX/US PDF extraction worker (Python sidecar).

Usage:  python worker.py <pdf_path>
        python worker.py --version
Stdout: one line starting with IDXJSON: followed by exactly one JSON object:
{
  "fields": {"revenue": {"value": 123, "page": 3, "raw": "..."}, ...},
  "scale": 1000000,          # multiplier implied by "dalam jutaan rupiah" etc.
  "currency": "IDR",
  "period_end": "2024-12-31",
  "sections": {"mda": "...", "risk": "...", "sustainability": "...", "governance": "..."},
  "warnings": [...],
  "pages": 210
}

Stderr is for logs only. Values are RAW as printed (Rust applies `scale`,
except shares_outstanding which is returned as an actual share count).
"""
import json
import os
import re
import sys

JSON_MARKER = "IDXJSON:"


def emit(obj):
    """Print one machine-readable JSON line; the Rust host parses only after the marker."""
    print(JSON_MARKER + json.dumps(obj, ensure_ascii=False))

# Indonesian + English label -> standard field key (consolidated statements)
LABELS = {
    # Income statement
    "pendapatan": "revenue", "pendapatan usaha": "revenue", "penjualan": "revenue",
    "penjualan neto": "revenue", "pendapatan neto": "revenue",
    "revenue": "revenue", "net revenues": "revenue", "sales": "revenue",
    "beban pokok penjualan": "cogs", "harga pokok penjualan": "cogs",
    "beban pokok pendapatan": "cogs", "cost of revenues": "cogs",
    "cost of goods sold": "cogs",
    "laba bruto": "gross_profit", "gross profit": "gross_profit",
    "laba usaha": "operating_income", "laba operasi": "operating_income",
    "operating income": "operating_income", "income from operations": "operating_income",
    "laba tahun berjalan": "net_income", "laba neto": "net_income",
    "laba bersih": "net_income", "net income": "net_income",
    "profit for the year": "net_income", "net profit": "net_income",
    "beban bunga": "interest_expense", "interest expense": "interest_expense",
    "interest expense, net": "interest_expense",
    "pendapatan bunga": "interest_income", "interest income": "interest_income",
    "beban pajak": "tax_expense", "beban pajak penghasilan": "tax_expense",
    "income tax expense": "tax_expense", "tax expense": "tax_expense",
    "laba sebelum pajak": "pretax_income", "income before income taxes": "pretax_income",
    "profit before tax": "pretax_income",
    "penyusutan": "depreciation", "depreciation": "depreciation",
    "amortisasi": "depreciation", "depreciation and amortization": "depreciation",
    # Balance sheet
    "total aset": "total_assets", "total assets": "total_assets",
    "total liabilitas": "total_liabilities", "total liabilities": "total_liabilities",
    "total ekuitas": "total_equity", "total equity": "total_equity",
    "jumlah ekuitas": "total_equity",
    "kas dan setara kas": "cash", "cash and cash equivalents": "cash", "cash": "cash",
    "piutang usaha": "receivables", "trade receivables": "receivables",
    "accounts receivable": "receivables",
    "persediaan": "inventory", "inventories": "inventory", "inventory": "inventory",
    "utang usaha": "payables", "trade payables": "payables",
    "accounts payable": "payables",
    "aset lancar": "current_assets", "current assets": "current_assets",
    "liabilitas jangka pendek": "current_liabilities",
    "current liabilities": "current_liabilities",
    "total pinjaman": "total_debt", "total utang": "total_debt", "total debt": "total_debt",
    "pinjaman jangka panjang": "total_debt", "long-term debt": "total_debt",
    "kredit yang diberikan": "loans", "pinjaman yang diberikan": "loans",
    "simpanan dari nasabah": "deposits", "dana pihak ketiga": "deposits",
    "deposits": "deposits",
    "beban operasional": "operating_expense", "operating expenses": "operating_expense",
    "aset tetap": "net_ppe", "aset tetap neto": "net_ppe", "fixed assets, net": "net_ppe",
    "property and equipment, net": "net_ppe", "property, plant and equipment": "net_ppe",
    # Cash flow
    "kas bersih yang diperoleh dari aktivitas operasi": "cfo",
    "net cash provided by operating activities": "cfo",
    "operating activities": "cfo",
    "perolehan aset tetap": "capex", "pembelian aset tetap": "capex",
    "payments to acquire property": "capex", "capital expenditures": "capex",
    "pembayaran dividen": "dividends_paid", "dividends paid": "dividends_paid",
}

SECTION_KEYS = {
    "mda": ["analisis dan pembahasan manajemen", "pembahasan dan analisis manajemen",
            "management's discussion", "management discussion and analysis",
            "operating and financial review", "item 7.", "item 7 ", "item 5.", "item 5 ",
            "results of operations", "diskusi dan analisis manajemen",
            "pembahasan manajemen", "tinjauan keuangan", "kinerja keuangan", "financial review"],
    "risk": ["faktor risiko", "risk factors", "item 1a", "item 3.d", "item 3d",
             "risiko usaha", "risk management", "manajemen risiko"],
    "sustainability": ["keberlanjutan", "sustainability", "tanggung jawab sosial",
                       "environmental, social", "lingkungan, sosial",
                       "greenhouse gas", "scope 1", "scope 2", "net zero",
                       "renewable energy", "climate change", "carbon emissions",
                       "decarbonization", "water management", "esg"],
    "governance": ["tata kelola perusahaan", "corporate governance", "dewan komisaris",
                   "board of directors", "audit committee"],
}

STMT_TITLE_HINTS = [
    "laporan posisi keuangan", "statements of financial position",
    "laporan laba rugi", "statements of profit or loss", "income statements",
    "laporan arus kas", "statements of cash flows",
    "laporan perubahan ekuitas", "statements of changes in equity",
]


def parse_number(raw: str):
    """Parse an Indonesian/English financial number. Returns float or None."""
    if raw is None:
        return None
    s = raw.strip()
    if not s or s in {"-", "–", "—", "n/a"}:
        return None
    neg = False
    if s.startswith("(") and s.endswith(")"):
        neg = True
        s = s[1:-1]
    s = s.replace("Rp", "").replace("$", "").replace("USD", "").replace("IDR", "")
    s = s.strip().replace("\u00a0", "").replace(" ", "")
    if not s:
        return None
    # remove trailing % for ratio-like fields (kept numeric as printed)
    s = s.rstrip("%")
    try:
        if "," in s and "." in s:
            # last separator is decimal
            if s.rfind(",") > s.rfind("."):
                s = s.replace(".", "").replace(",", ".")
            else:
                s = s.replace(",", "")
        elif "," in s:
            # could be thousands (1,234,567) or decimal (12,5)
            parts = s.split(",")
            if len(parts) > 2 or (len(parts[-1]) == 3 and len(parts) == 2 and len(parts[0]) <= 3):
                s = s.replace(",", "")
            else:
                s = s.replace(",", ".")
        elif "." in s:
            parts = s.split(".")
            if len(parts) > 2 or (len(parts[-1]) == 3 and len(parts[0]) <= 3 and len(parts) == 2):
                # thousands separators e.g. 1.234.567 or 123.456 (IDR journals use .)
                # only strip if every trailing group has 3 digits
                if all(len(p) == 3 for p in parts[1:]):
                    s = s.replace(".", "")
        v = float(s)
        return -v if neg else v
    except Exception:
        return None


def detect_scale(text_low: str):
    m = re.search(r"(dalam|disajikan dalam|expressed in|in)\s+(jutaan|ribuan|miliaran|triliunan|millions|thousands|billions)\s*(rupiah|rp|idr|usd|dollar)?", text_low)
    if not m:
        if "dalam jutaan" in text_low or "in millions" in text_low:
            return 1e6
        if "dalam miliaran" in text_low or "in billions" in text_low:
            return 1e9
        if "dalam ribuan" in text_low or "in thousands" in text_low:
            return 1e3
        return 1.0
    unit = m.group(2)
    return {"jutaan": 1e6, "millions": 1e6, "miliaran": 1e9, "billions": 1e9,
            "ribuan": 1e3, "thousands": 1e3, "triliunan": 1e12}.get(unit, 1.0)


def extract_with_pymupdf(path):
    import fitz  # PyMuPDF
    doc = fitz.open(path)
    pages_text = []
    for page in doc:
        try:
            txt = page.get_text() or ""
        except Exception:
            txt = ""
        pages_text.append(txt)
    # Only run expensive table detection on statement pages (huge speedup
    # on 300-page annual reports; falls back to all pages if none detected).
    stmt_pages = {
        i
        for i, t in enumerate(pages_text, start=1)
        if any(h in t.lower() for h in STMT_TITLE_HINTS)
    }
    if not stmt_pages:
        stmt_pages = set(range(1, len(pages_text) + 1))
    tables_all = []
    for pno in sorted(stmt_pages):
        page = doc[pno - 1]
        try:
            finder = page.find_tables()
            for tab in finder.tables:
                rows = tab.extract() or []
                tables_all.append((pno, rows))
        except Exception as e:
            print(f"find_tables page {pno}: {e}", file=sys.stderr)
    try:
        toc = doc.get_toc() or []
    except Exception:
        toc = []
    return pages_text, tables_all, len(doc), toc


def extract_with_pdfplumber(path, pages_text_hint):
    import pdfplumber
    tables_all = []
    stmt_hint = {
        i
        for i, t in enumerate(pages_text_hint or [], start=1)
        if any(h in t.lower() for h in STMT_TITLE_HINTS)
    }
    with pdfplumber.open(path) as pdf:
        for pno, page in enumerate(pdf.pages, start=1):
            if stmt_hint and pno not in stmt_hint:
                continue
            try:
                for tab in (page.extract_tables() or []):
                    tables_all.append((pno, tab))
            except Exception as e:
                print(f"pdfplumber page {pno}: {e}", file=sys.stderr)
    return tables_all


def normalize_label(cell) -> str:
    if cell is None:
        return ""
    s = str(cell).lower()
    s = re.sub(r"[^a-z0-9 ]+", " ", s)
    s = re.sub(r"\s+", " ", s).strip()
    return s


def fetch_idx_bundle(ticker, outdir):
    """Download IDX disclosure PDFs (financial statements / annual report /
    sustainability) via idx_harvester (structured GetFinancialReport rdf/arf/sr
    + GetAllAnnouncement + SQLite manifest + PDF validation), falling back to
    legacy announcement scan if needed. Prints one JSON line."""
    import os
    from pathlib import Path

    try:
        import idx_harvester

        harv = idx_harvester.harvest_idx_ticker(ticker, Path(outdir))
        if harv.get("financial") or harv.get("annual") or harv.get("esg"):
            emit(harv)
            return 0
    except Exception as e:
        print(f"idx_harvester fallback: {e}", file=sys.stderr)

    result = {"financial": None, "annual": None, "esg": None, "titles": {}}
    try:
        from curl_cffi import requests as creq

        session = creq.Session(impersonate="chrome")
    except Exception as e:
        result["error"] = f"curl_cffi unavailable: {e}"
        emit(result)
        return 0
    try:
        session.get("https://www.idx.co.id/", timeout=30)
        items = []
        last_status = 0
        for page in range(1, 5):
            url = (
                "https://www.idx.co.id/primary/NewsAnnouncement/GetAllAnnouncement"
                f"?keywords={ticker}&pageNumber={page}&pageSize=50&lang=id"
            )
            r = session.get(
                url,
                headers={
                    "Accept": "application/json",
                    "Referer": "https://www.idx.co.id/id/berita/pengumuman",
                },
                timeout=30,
            )
            last_status = r.status_code
            if r.status_code != 200:
                break
            data = r.json()
            batch = data.get("Items") or []
            if not batch:
                break
            items.extend(batch)
        os.makedirs(outdir, exist_ok=True)

        def candidates(kind, pred, name_keys):
            """All (score, title, url) attachment candidates for a kind,
            best first. Score prefers descriptive filenames
            (FinancialStatement-YYYY-Tahunan-TICKER.pdf etc.) over the
            small cover-letter main attachment."""
            out = []
            for it in items:
                if str(it.get("Code", "")).strip().upper() != ticker.upper():
                    continue
                title = str(it.get("Title", ""))
                if not pred(title.lower()):
                    continue
                for att in it.get("Attachments") or []:
                    fname = str(
                        att.get("PDFFilename") or att.get("OriginalFilename") or ""
                    ).lower()
                    score = 0
                    for k in name_keys:
                        if k in fname:
                            score += 10
                    # Cross-kind penalties: sustainability PDFs often share
                    # the combined announcement with the annual report.
                    if kind == "annual" and (
                        "keberlanjutan" in fname or "sustainability" in fname
                    ):
                        score -= 25
                    if kind == "esg" and "annual" in fname and "keberlanjutan" not in fname and "sustainability" not in fname:
                        score -= 25
                    if kind == "financial" and "ringkasan" in fname:
                        score -= 25
                    if att.get("IsAttachment") == 0:
                        score += 1
                    p = att.get("FullSavePath", "")
                    if p:
                        out.append((score, title, p))
            out.sort(key=lambda x: -x[0])
            return out

        kinds = {
            "financial": (
                lambda t: "laporan keuangan" in t and "tahunan" in t,
                ["financialstatement", "financial-statement", "keuangan", "financial"],
            ),
            "annual": (
                lambda t: "laporan tahunan" in t and "keuangan" not in t,
                ["annualreport", "annual-report", "annual_report", "laporan-tahunan"],
            ),
            "esg": (
                lambda t: "keberlanjutan" in t or "sustainability" in t,
                ["sustainability", "keberlanjutan", "esg"],
            ),
        }
        # Financial statements: filename scoring works (descriptive names).
        kind = "financial"
        pred, name_keys = kinds[kind]
        best = None
        for _score, title, path in candidates(kind, pred, name_keys):
            url = path if str(path).startswith("http") else f"https://www.idx.co.id{path}"
            try:
                r = session.get(url, timeout=120)
            except Exception as e:
                print(f"IDX fetch {url}: {e}", file=sys.stderr)
                continue
            if r.status_code == 200 and r.content[:4] == b"%PDF":
                dest = os.path.join(outdir, f"{ticker}_{kind}.pdf")
                with open(dest, "wb") as f:
                    f.write(r.content)
                result["titles"][kind] = title
                if best is None or len(r.content) > best[0]:
                    best = (len(r.content), dest)
                if len(r.content) >= 100_000:
                    break
        if best is not None:
            result[kind] = best[1]

        # Annual vs ESG: attachment filenames are opaque hashes for many
        # issuers (e.g. BBCA), and one announcement carries both PDFs.
        # Only inspect the newest matching announcements, download their
        # large attachments, and classify by cover-page text.
        def classify_cover(path):
            try:
                import fitz

                doc = fitz.open(path)
                txt = ""
                for i in range(min(2, len(doc))):
                    txt += (doc[i].get_text() or "") + " "
                    if len(txt) > 600:
                        break
                doc.close()
            except Exception as e:
                print(f"cover classify {path}: {e}", file=sys.stderr)
                return None
            txt = re.sub(r"[\s ]+", " ", txt).lower()
            first = txt[:600]
            has_esg = "keberlanjutan" in first or "sustainability" in first
            has_annual = "laporan tahunan" in first or "annual report" in first
            year_m = re.search(r"(20\d\d)", first)
            cover_year = int(year_m.group(1)) if year_m else 0
            # Cover letters mentioning both should not win over real reports:
            # they are handled by size/year ranking at selection time.
            if has_esg and not has_annual:
                return ("esg", cover_year)
            if has_annual and not has_esg:
                return ("annual", cover_year)
            if has_annual and has_esg:
                esg_pos = min(
                    [p for p in [first.find("keberlanjutan"), first.find("sustainability")] if p >= 0]
                    + [10**9]
                )
                annual_pos = min(
                    [p for p in [first.find("laporan tahunan"), first.find("annual report")] if p >= 0]
                    + [10**9]
                )
                return ("esg", cover_year) if esg_pos < annual_pos else ("annual", cover_year)
            return None

        annual_pred, _ak = kinds["annual"]
        esg_pred, _ek = kinds["esg"]
        matched_items = []
        for it in items:
            if str(it.get("Code", "")).strip().upper() != ticker.upper():
                continue
            title_l = str(it.get("Title", "")).lower()
            if annual_pred(title_l) or esg_pred(title_l):
                matched_items.append(it)
                if len(matched_items) >= 3:
                    break
        pool = []  # (item_order, path, title)
        seen_paths = set()
        for oi, it in enumerate(matched_items):
            for att in it.get("Attachments") or []:
                p = att.get("FullSavePath", "")
                if p and p not in seen_paths:
                    seen_paths.add(p)
                    pool.append((oi, p, str(it.get("Title", ""))))
        cand_dir = os.path.join(outdir, "_cands")
        os.makedirs(cand_dir, exist_ok=True)
        downloaded = []  # (item_order, size, tmp_path, title)
        for oi, path, title in pool:
            url = path if str(path).startswith("http") else f"https://www.idx.co.id{path}"
            try:
                r = session.get(url, timeout=180, stream=True)
            except Exception as e:
                print(f"IDX download {url}: {e}", file=sys.stderr)
                continue
            clen = r.headers.get("Content-Length")
            try:
                clen_val = int(clen) if clen else None
            except Exception:
                clen_val = None
            if clen_val is not None and clen_val < 50_000:
                continue
            try:
                content = b"".join(r.iter_content(65536))
            except Exception as e:
                print(f"IDX read {url}: {e}", file=sys.stderr)
                continue
            if r.status_code == 200 and content[:4] == b"%PDF" and len(content) >= 50_000:
                tmp = os.path.join(cand_dir, f"cand_{len(downloaded)}.pdf")
                with open(tmp, "wb") as f:
                    f.write(content)
                downloaded.append((oi, len(content), tmp, title))
        chosen = {"annual": None, "esg": None}
        best_rank = {}
        for _oi, size, tmp, title in downloaded:
            classified = classify_cover(tmp)
            if not classified:
                continue
            cls, cover_year = classified
            # Real reports are hundreds of KB+; cover letters are ~50KB but
            # may carry a newer date; size tier wins over cover year.
            rank = (1 if size >= 200_000 else 0, cover_year, size)
            if cls in chosen and (cls not in best_rank or rank > best_rank[cls]):
                best_rank[cls] = rank
                chosen[cls] = (size, tmp, title)
        for kind2, pick in chosen.items():
            if pick:
                _size, tmp, title = pick
                dest = os.path.join(outdir, f"{ticker}_{kind2}.pdf")
                with open(tmp, "rb") as src, open(dest, "wb") as dst:
                    dst.write(src.read())
                result[kind2] = dest
                result["titles"][kind2] = title
        if not items:
            result["error"] = (
                "IDX announcements unavailable"
                + (f" (HTTP {last_status})" if last_status else "")
                + ": idx.co.id may be blocking this network (Cloudflare)"
            )
        elif (
            result["financial"] is None
            and result["annual"] is None
            and result["esg"] is None
        ):
            result["error"] = f"No matching IDX disclosures found for {ticker}"
    except Exception as e:
        result["error"] = str(e)[:300]
    emit(result)
    return 0


def fetch_us_bundle(ticker, cik, outdir, domain=None):
    """Download real official US/ADR filings via us_harvester.py:
    - 5 years of SEC EDGAR Audited Financial Statements PDFs
    - Official Annual Report / Form ARS / 10-K / 20-F PDF
    - Official Corporate Sustainability / ESG Report PDF
    Prints one JSON line on stdout."""
    import importlib.util
    from pathlib import Path

    try:
        spec = importlib.util.spec_from_file_location(
            "us_harvester",
            os.path.join(os.path.dirname(os.path.abspath(__file__)), "us_harvester.py"),
        )
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)
        harv = mod.harvest_us_ticker(
            ticker,
            cik,
            Path(outdir),
            domain=(domain.strip() if domain and domain.strip() else None),
        )
        emit(harv)
        return 0
    except Exception as e:
        emit(
            {
                "financial": None,
                "financials": [],
                "annual": None,
                "esg": None,
                "titles": {},
                "warnings": [],
                "error": f"us_harvester error: {str(e)[:300]}",
            }
        )
        return 0


def extract_sections_fast(pdf_path, kind=""):
    """Fast text-only section extraction via PyMuPDF (no slow table detection).
    Designed for large 40p-600p Annual Reports and Sustainability Reports so
    the AI Assistant, Layer 2 MD&A check, and Layer 3 ESG Stress Test read the
    actual downloaded company PDFs in ~1-3 seconds."""
    import pymupdf as fitz

    try:
        fitz.TOOLS.mupdf_display_errors(False)
    except Exception:
        pass

    kind_l = (kind or "").strip().lower()
    warnings = []
    doc = fitz.open(pdf_path)
    npages = len(doc)
    pages_text = []
    for page in doc:
        try:
            txt = page.get_text("text") or ""
        except Exception:
            txt = ""
        pages_text.append(txt)
    try:
        toc = doc.get_toc() or []
    except Exception:
        toc = []
    doc.close()

    joined = re.sub(r"\s+", " ", "\n".join(pages_text))
    low_all = joined.lower()

    caps = {
        "mda": 28000,
        "risk": 24000,
        "sustainability": 28000,
        "governance": 12000,
    }
    scoring_by_sec = {
        "mda": [
            "revenue", "net sales", "gross margin", "operating income", "cash flow",
            "liquidity", "growth", "results of operations", "segment", "outlook",
            "pendapatan", "laba", "margin", "pertumbuhan", "arus kas", "kinerja",
        ],
        "risk": [
            "risk", "adverse", "materially", "uncertainties", "regulation",
            "competition", "supply chain", "cybersecurity", "geopolitical",
            "risiko", "ketidakpastian", "regulasi", "persaingan",
        ],
        "sustainability": [
            "scope 1", "scope 2", "scope 3", "greenhouse gas", "ghg", "emissions",
            "renewable", "net zero", "carbon", "climate", "water", "waste",
            "energy", "diversity", "safety", "governance", "tcfd", "gri", "sasb",
            "keberlanjutan", "emisi", "energi", "terbarukan", "iklim", "lingkungan",
            "sosial", "tata kelola", "limbah", "air",
        ],
        "governance": [
            "board", "committee", "independent", "audit", "compensation",
            "ethics", "compliance", "dewan", "komisaris", "direksi", "tata kelola",
        ],
    }

    target_secs = list(SECTION_KEYS.keys())
    if kind_l == "esg":
        target_secs = ["sustainability", "governance"]
    elif kind_l == "annual":
        target_secs = ["mda", "risk", "governance", "sustainability"]

    sections = {}
    for sec in target_secs:
        needles = SECTION_KEYS[sec]
        cap = caps.get(sec, 20000)
        swords = scoring_by_sec.get(sec, [])
        snippet = None

        # 1) Prefer PDF outline / bookmarks (exact chapter start)
        for n in sorted(needles, key=len, reverse=True):
            for _lvl, title, pg in toc:
                if n in str(title).lower() and 1 <= pg <= npages:
                    joined_pages = "\n".join(pages_text[pg - 1 : min(npages, pg + 18)])
                    cand = re.sub(r"\s+", " ", joined_pages).strip()
                    if len(cand) >= 400:
                        snippet = cand[:cap]
                        break
            if snippet:
                break

        # 2) Best-scoring occurrence past front matter (skip TOC)
        if not snippet:
            best_pos, best_score = None, -1
            threshold = int(len(joined) * (0.02 if kind_l == "esg" else 0.06))
            for n in needles:
                for m in re.finditer(re.escape(n), low_all):
                    pos = m.start()
                    if pos < threshold:
                        continue
                    window = low_all[pos : pos + 6000]
                    score = sum(min(8, window.count(w)) for w in swords)
                    if score > best_score:
                        best_score, best_pos = score, pos
            if best_pos is not None and best_score >= 2:
                snippet = re.sub(r"\s+", " ", joined[best_pos : best_pos + cap]).strip()[:cap]

        # 3) Dedicated ESG report smart aggregator: gather executive summary +
        # top keyword-dense pages (Scope 1/2/3, Renewable Energy, Water, Targets, Governance)
        if sec == "sustainability" and kind_l == "esg":
            scored_pages = []
            for i, pt in enumerate(pages_text):
                pl = pt.lower()
                if len(pl.strip()) < 150:
                    continue
                sc = sum(min(5, pl.count(w)) for w in scoring_by_sec["sustainability"])
                # Bonus for quantitative metrics (%, tCO2e, GWh, MWh, target, 2030, 2040, 2050)
                if re.search(r"\b(tco2|co2e|mwh|gwh|scope\s*[123]|net[\s-]zero|re100|2030|2040|2050)\b", pl):
                    sc += 6
                if i < 12 and sc >= 3:
                    sc += 4  # executive highlights & CEO letter
                if sc >= 3:
                    scored_pages.append((sc, i, pt))
            scored_pages.sort(key=lambda x: (-x[0], x[1]))
            # Keep top informative pages sorted in reading order
            chosen = sorted(scored_pages[:28], key=lambda x: x[1])
            parts = []
            total = 0
            for _sc, idx, pt in chosen:
                clean = re.sub(r"\s+", " ", pt).strip()
                chunk = f"[p.{idx+1}] {clean}"
                if total + len(chunk) + 2 > cap:
                    rem = cap - total
                    if rem > 200:
                        parts.append(chunk[:rem])
                    break
                parts.append(chunk)
                total += len(chunk) + 2
            agg = "\n".join(parts).strip()
            if len(agg) > len(snippet or ""):
                snippet = agg[:cap]

        # 4) Dedicated Annual report fallback if MDA wasn't matched by exact heading
        if sec == "mda" and kind_l == "annual" and not snippet:
            scored_pages = []
            start_pg = min(4, npages)
            for i in range(start_pg, npages):
                pt = pages_text[i]
                pl = pt.lower()
                if len(pl.strip()) < 200:
                    continue
                sc = sum(min(4, pl.count(w)) for w in scoring_by_sec["mda"])
                if sc >= 5:
                    scored_pages.append((sc, i, pt))
            scored_pages.sort(key=lambda x: (-x[0], x[1]))
            chosen = sorted(scored_pages[:18], key=lambda x: x[1])
            parts = []
            total = 0
            for _sc, idx, pt in chosen:
                clean = re.sub(r"\s+", " ", pt).strip()
                chunk = f"[p.{idx+1}] {clean}"
                if total + len(chunk) + 2 > cap:
                    break
                parts.append(chunk)
                total += len(chunk) + 2
            if parts:
                snippet = "\n".join(parts)[:cap]

        if snippet and len(snippet.strip()) >= 120:
            sections[sec] = snippet.strip()

    # ---------- Clean page chunks (for SQLite FTS5) + page-cited Highlights ----------
    doc_kind_norm = (
        "esg" if kind_l == "esg"
        else "annual" if kind_l == "annual"
        else "financial" if kind_l == "financial"
        else "filing"
    )
    # Detect recurring running headers/footers (lines appearing on >=25% of pages)
    line_freq = {}
    if npages >= 6:
        for pt in pages_text:
            seen_ln = set()
            for ln in pt.splitlines():
                s = re.sub(r"\s+", " ", ln).strip()
                if 4 <= len(s) <= 90 and s not in seen_ln:
                    seen_ln.add(s)
                    line_freq[s] = line_freq.get(s, 0) + 1
    hf_thresh = max(4, int(npages * 0.25))
    boilerplate_lines = {k for k, v in line_freq.items() if v >= hf_thresh}

    def clean_page(pt):
        out_lns = []
        for ln in pt.splitlines():
            s = re.sub(r"\s+", " ", ln).strip()
            if not s or s in boilerplate_lines:
                continue
            if re.fullmatch(r"\d{1,4}", s):
                continue
            out_lns.append(s)
        return " ".join(out_lns)

    def classify_page_sec(pl):
        if doc_kind_norm == "esg":
            if any(w in pl for w in ("board of directors", "audit committee", "corporate governance", "dewan komisaris")):
                return "governance"
            return "esg"
        if doc_kind_norm == "financial":
            if any(h in pl for h in STMT_TITLE_HINTS):
                return "statements"
            return "notes"
        # Annual report / 10-K / 20-F
        if any(w in pl for w in ("risk factors", "faktor risiko", "item 1a", "item 3.d", "materially and adversely")):
            return "risk"
        if any(w in pl for w in ("scope 1", "scope 2", "greenhouse gas", "sustainability", "keberlanjutan", "net zero")):
            return "esg"
        if any(w in pl for w in ("board of directors", "corporate governance", "tata kelola", "audit committee")):
            return "governance"
        if any(w in pl for w in ("results of operations", "management's discussion", "operating and financial review", "gross margin", "revenue", "pendapatan", "laba")):
            return "mda"
        return "general"

    def is_toc_like(txt):
        if len(txt) < 160:
            return True
        if txt.count("....") >= 3 or txt.count(". . .") >= 3:
            return True
        alpha = sum(1 for c in txt if c.isalpha())
        return alpha < len(txt) * 0.35

    raw_chunks = []  # (priority, page_no, section, text)
    highlights_pool = {"drivers": [], "risks": [], "esg": [], "governance": []}

    pat_num = re.compile(r"(\d+(?:[.,]\d+)?\s*(%|billion|million|trillion|tco2|co2e|mwh|gwh|mw|gw|usd|idr|rp|twd|b|m|t)\b)", re.I)
    pat_driver = re.compile(r"\b(revenue|net sales|gross margin|operating|profit|earnings|cash flow|capex|capital expenditure|growth|segment|demand|guidance|outlook|dividend|pendapatan|laba|margin|pertumbuhan|kredit|dana pihak ketiga)\b", re.I)
    pat_risk = re.compile(r"\b(risk|adverse|geopolitical|tariff|sanction|supply chain|concentration|cybersecurity|regulatory|litigation|foreign exchange|interest rate|inflation|default|risiko|ketidakpastian|regulasi)\b", re.I)
    pat_esg = re.compile(r"\b(scope\s*[123]|net[\s-]zero|greenhouse gas|ghg|emissions|renewable|re100|carbon|climate|tcfd|ifrs\s*s2|water|waste|sustainability|keberlanjutan|emisi|energi terbarukan|iklim)\b", re.I)
    pat_gov = re.compile(r"\b(board of directors|independent director|audit committee|corporate governance|whistleblowing|anti-corruption|shareholder|dewan komisaris|direksi|tata kelola)\b", re.I)

    for idx, pt in enumerate(pages_text):
        pno = idx + 1
        cleaned = clean_page(pt)
        if is_toc_like(cleaned):
            continue
        pl = cleaned.lower()
        psec = classify_page_sec(pl)

        # Slice page into ~780-char overlapping-free clean chunks at sentence boundaries
        pos = 0
        clen = len(cleaned)
        while pos < clen:
            end = min(clen, pos + 820)
            if end < clen:
                sp = cleaned.rfind(". ", pos + 450, end)
                if sp > pos:
                    end = sp + 1
            seg = cleaned[pos:end].strip()
            pos = end
            if len(seg) < 120:
                continue
            segl = seg.lower()
            prio = 1
            if psec in ("mda", "risk", "esg", "statements", "governance"):
                prio += 3
            if pat_num.search(segl):
                prio += 2
            if pat_esg.search(segl) or pat_driver.search(segl) or pat_risk.search(segl):
                prio += 2
            raw_chunks.append((prio, pno, psec, seg))

        # Extract candidate page-cited highlight sentences (keep fast: scan first 2600 chars/page)
        for sent in re.split(r"(?<=[.!?])\s+", cleaned[:2600]):
            s = sent.strip()
            if not (55 <= len(s) <= 270):
                continue
            sl = s.lower()
            has_n = bool(pat_num.search(sl))
            if doc_kind_norm != "esg" and pat_driver.search(sl) and has_n:
                sc = len(pat_driver.findall(sl)) * 2 + (3 if "%" in s else 1)
                highlights_pool["drivers"].append((sc, pno, f"[p.{pno}] {s}"))
            if pat_risk.search(sl) and (psec == "risk" or "risk" in sl or "risiko" in sl):
                sc = len(pat_risk.findall(sl)) * 2 + (2 if has_n else 0)
                highlights_pool["risks"].append((sc, pno, f"[p.{pno}] {s}"))
            if pat_esg.search(sl):
                sc = len(pat_esg.findall(sl)) * 2 + (3 if has_n else 0)
                highlights_pool["esg"].append((sc, pno, f"[p.{pno}] {s}"))
            if pat_gov.search(sl) and (psec == "governance" or len(pat_gov.findall(sl)) >= 2):
                sc = len(pat_gov.findall(sl)) * 2 + (1 if has_n else 0)
                highlights_pool["governance"].append((sc, pno, f"[p.{pno}] {s}"))

    # Keep up to 220 highest-value chunks sorted in page order
    if len(raw_chunks) > 220:
        raw_chunks.sort(key=lambda x: (-x[0], x[1]))
        raw_chunks = sorted(raw_chunks[:220], key=lambda x: x[1])
    chunks = [
        {"doc_kind": doc_kind_norm, "page": pno, "section": psec, "text": seg}
        for _prio, pno, psec, seg in raw_chunks
    ]

    # Deduplicate and pick top 6 highlight bullets per category
    highlights = {}
    for cat, items in highlights_pool.items():
        items.sort(key=lambda x: (-x[0], x[1]))
        picked = []
        seen_fp = set()
        for _sc, _pno, line in items:
            fp = re.sub(r"[^a-z0-9]+", "", line.lower())[8:58]
            if fp in seen_fp:
                continue
            seen_fp.add(fp)
            picked.append(line)
            if len(picked) >= 6:
                break
        if picked:
            highlights[cat] = picked

    emit(
        {
            "sections": sections,
            "highlights": highlights,
            "chunks": chunks,
            "pages": npages,
            "warnings": warnings,
        }
    )
    return 0


def main():
    if len(sys.argv) == 2 and sys.argv[1] == "--version":
        print(json.dumps({"protocol": 1, "version": "0.1.0"}))
        return 0
    if len(sys.argv) >= 4 and sys.argv[1] == "--fetch-idx":
        return fetch_idx_bundle(sys.argv[2], sys.argv[3])
    if len(sys.argv) >= 5 and sys.argv[1] == "--fetch-us":
        dom = sys.argv[5] if len(sys.argv) >= 6 else None
        return fetch_us_bundle(sys.argv[2], sys.argv[3], sys.argv[4], domain=dom)
    if len(sys.argv) >= 3 and sys.argv[1] == "--extract-sections":
        k = sys.argv[3] if len(sys.argv) >= 4 else ""
        return extract_sections_fast(sys.argv[2], kind=k)
    if len(sys.argv) >= 4 and sys.argv[1] == "--render-pdf":
        import importlib.util
        spec = importlib.util.spec_from_file_location(
            "pdf_render",
            os.path.join(os.path.dirname(os.path.abspath(__file__)), "pdf_render.py"),
        )
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)
        with open(sys.argv[2], "r", encoding="utf-8") as f:
            payload = json.load(f)
        pages = mod.render_pdf(payload, sys.argv[3])
        emit({"ok": True, "path": sys.argv[3], "pages": pages})
        return 0
    if len(sys.argv) < 2:
        print("usage: worker.py <pdf_path> | --version | --fetch-idx <TICKER> <outdir> | --fetch-us <TICKER> <CIK> <outdir> [domain] | --extract-sections <pdf> [kind] | --render-pdf <json> <out.pdf>", file=sys.stderr)
        sys.exit(2)
    path = sys.argv[1]
    warnings = []

    pages_text, tables_all, npages, toc = extract_with_pymupdf(path)
    full_text = "\n".join(pages_text)
    full_low = full_text.lower()

    # If PyMuPDF found few tables, try pdfplumber as supplement.
    if len(tables_all) < 2:
        try:
            extra = extract_with_pdfplumber(path, pages_text)
            if extra:
                tables_all = extra
        except Exception as e:
            warnings.append(f"pdfplumber unavailable: {e}")

    scale = detect_scale(full_low)
    currency = "IDR" if ("rupiah" in full_low or " rp " in f" {full_low} ") else "USD"

    # period end: look for "31 Desember 2024" / "December 31, 2024" near statement titles
    period_end = ""
    m = re.findall(r"(31\s+desember|desember\s+31|december\s+31[,.]?|31\s+december)\s*,?\s*(20\d\d)", full_low)
    if m:
        period_end = f"{m[-1][1]}-12-31"
    else:
        m2 = re.findall(r"(20\d\d)-(\d\d)-(\d\d)", full_text)
        if m2:
            y, mo, d = m2[len(m2) // 2]
            period_end = f"{y}-{mo}-{d}"

    # Only parse tables on statement pages (fast + avoids junk tables).
    stmt_pages = set()
    for i, t in enumerate(pages_text, start=1):
        low = t.lower()
        if any(h in low for h in STMT_TITLE_HINTS):
            stmt_pages.add(i)
    if not stmt_pages:
        stmt_pages = set(range(1, npages + 1))
        warnings.append("Statement pages not located by title; scanned all tables.")

    fields = {}
    for pno, rows in tables_all:
        if pno not in stmt_pages:
            continue
        for row in rows:
            if not row or len(row) < 2:
                continue
            label_raw = row[0]
            label = normalize_label(label_raw)
            if not label:
                continue
            # longest contained known label wins ("total aset lancar" must map
            # to current_assets via "aset lancar", not total_assets)
            key = None
            best_score = -1
            for known, fld in LABELS.items():
                if known in label:
                    score = len(known) + (1000 if label == known else 0)
                    if score > best_score:
                        key = fld
                        best_score = score
            if key is None:
                # total_debt heuristics
                if label.startswith("total") and ("pinjaman" in label or "utang" in label or "debt" in label):
                    key = "total_debt"
                else:
                    continue
            # first numeric cell after label = current-period value (skip share counts pages)
            val = None
            raw_used = None
            for cell in row[1:]:
                if cell is None:
                    continue
                v = parse_number(str(cell))
                if v is not None:
                    val = v
                    raw_used = str(cell)
                    break
            if val is None:
                continue
            # keep first occurrence; prefer later pages overwrite for totals confusion guard:
            if key not in fields:
                fields[key] = {"value": val, "page": pno, "raw": raw_used}

    # Shares outstanding: search text lines "saham beredar / shares outstanding" numbers
    # (returned UNSCALED)
    for t in pages_text:
        for line in t.splitlines():
            low = line.lower()
            if "saham beredar" in low or "shares outstanding" in low or "weighted average" in low:
                nums = re.findall(r"[\d][\d.,]*", line)
                for n in nums:
                    v = parse_number(n)
                    if v and v > 1e6:
                        fields.setdefault("shares_outstanding", {"value": v, "page": 0, "raw": n})
                        break

    # CAR / NPL for banks (percent printed -> fraction)
    for keyname, pats in [("car", [r"rasio kecukupan modal", r"capital adequacy"]),
                          ("npl_gross", [r"npl bruto", r"gross npl", r"non-performing loan"])]:
        for t in pages_text:
            for line in t.splitlines():
                low = line.lower()
                if any(re.search(p, low) for p in pats):
                    mm = re.search(r"(\d+(?:[.,]\d+)?)\s*%", line)
                    if mm:
                        v = parse_number(mm.group(1))
                        if v is not None:
                            fields[keyname] = {"value": v / 100.0 if v > 1 else v, "page": 0, "raw": mm.group(0)}
                    break

    # Sections snippets: prefer PDF bookmarks (real chapters), else the
    # best-scoring occurrence past the front matter (first hit = TOC).
    sections = {}
    joined = re.sub(r"\s+", " ", full_text)
    low_all = joined.lower()
    scoring_words = ["pendapatan", "laba", "revenue", "profit", "margin", "pertumbuhan",
                     "growth", "risiko", "risk", "hasil operasi", "results of operations",
                     "arus kas", "cash flow", "emisi", "keberlanjutan", "tata kelola"]
    for sec, needles in SECTION_KEYS.items():
        snippet = None
        # 1) bookmarks
        for n in sorted(needles, key=len, reverse=True):
            for _lvl, title, pg in toc:
                if n in str(title).lower() and 1 <= pg <= len(pages_text):
                    joined_pages = "\n".join(pages_text[pg - 1:pg + 2])
                    snippet = re.sub(r"\s+", " ", joined_pages).strip()[:9000]
                    break
            if snippet:
                break
        # 2) best occurrence past front matter
        if not snippet:
            for n in needles:
                positions = [m.start() for m in re.finditer(re.escape(n), low_all)]
                if not positions:
                    continue
                threshold = int(len(joined) * 0.08)
                best_pos, best_score = positions[0], -1
                for pos in positions:
                    if pos < threshold:
                        continue
                    window = low_all[pos:pos + 4000]
                    score = sum(window.count(w) for w in scoring_words)
                    if score > best_score:
                        best_score, best_pos = score, pos
                start = best_pos
                cap = 20000 if sec == "mda" else 9000
                snippet = re.sub(r"\s+", " ", joined[start:start + cap]).strip()[:cap]
                break
        if snippet:
            sections[sec] = snippet

    out = {
        "fields": fields,
        "scale": scale,
        "currency": currency,
        "period_end": period_end,
        "sections": sections,
        "warnings": warnings,
        "pages": npages,
    }
    emit(out)
    return 0


if __name__ == "__main__":
    sys.exit(main())
