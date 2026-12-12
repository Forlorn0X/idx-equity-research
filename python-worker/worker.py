#!/usr/bin/env python3
"""
IDX/US PDF extraction worker (Python sidecar).

Usage:  python worker.py <pdf_path>
Stdout: exactly one JSON object:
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
import re
import sys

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
            "diskusi dan analisis manajemen", "pembahasan manajemen",
            "tinjauan keuangan", "kinerja keuangan"],
    "risk": ["faktor risiko", "risk factors", "risiko usaha", "risk management", "manajemen risiko"],
    "sustainability": ["keberlanjutan", "sustainability", "tanggung jawab sosial",
                       "environmental, social", "lingkungan, sosial"],
    "governance": ["tata kelola perusahaan", "corporate governance", "dewan komisaris"],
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
    sustainability) via browser-impersonated session (curl_cffi), because
    idx.co.id returns 403 to plain clients. Prints one JSON line."""
    import os

    result = {"financial": None, "annual": None, "esg": None, "titles": {}}
    try:
        from curl_cffi import requests as creq

        session = creq.Session(impersonate="chrome")
    except Exception as e:
        result["error"] = f"curl_cffi unavailable: {e}"
        print(json.dumps(result))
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
            except Exception:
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
            except Exception:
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
            except Exception:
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
            except Exception:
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
            # may carry a newer date — size tier wins over cover year.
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
                + " — idx.co.id may be blocking this network (Cloudflare)"
            )
        elif (
            result["financial"] is None
            and result["annual"] is None
            and result["esg"] is None
        ):
            result["error"] = f"No matching IDX disclosures found for {ticker}"
    except Exception as e:
        result["error"] = str(e)[:300]
    print(json.dumps(result))
    return 0


def main():
    if len(sys.argv) >= 4 and sys.argv[1] == "--fetch-idx":
        return fetch_idx_bundle(sys.argv[2], sys.argv[3])
    if len(sys.argv) < 2:
        print("usage: worker.py <pdf_path> | --fetch-idx <TICKER> <outdir>", file=sys.stderr)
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
    print(json.dumps(out, ensure_ascii=False))
    return 0


if __name__ == "__main__":
    sys.exit(main())
