#!/usr/bin/env python3
"""
idx_harvester.py — structured IDX filing harvester (adapted from finscrape.py).

Uses IDX's public GetFinancialReport (rdf/arf/sr) and GetAllAnnouncement
endpoints with polite per-host rate limiting, SQLite resumable manifest,
atomic downloads, and strict PDF validation.
"""
from __future__ import annotations

import hashlib
import json
import os
import re
import shutil
import sqlite3
import threading
import time
from pathlib import Path
from urllib.parse import quote, urlparse

PDF_MAGIC = b"%PDF-"
PDF_MIN_BYTES = 8 * 1024

DEFAULT_YEARS = [2025, 2024, 2023, 2022, 2021]
IDX_BASE = "https://www.idx.co.id"
REPORT_TYPES = {"financial": "rdf", "annual": "arf", "esg": "sr"}


class TokenBucket:
    def __init__(self, rps: float = 2.0):
        self.rps = max(rps, 0.1)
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
            time.sleep(wait + 0.05)


class ManifestStore:
    def __init__(self, path: Path):
        path.parent.mkdir(parents=True, exist_ok=True)
        self.lock = threading.Lock()
        self.db = sqlite3.connect(str(path), check_same_thread=False)
        self.db.execute("PRAGMA journal_mode=WAL")
        self.db.execute(
            """CREATE TABLE IF NOT EXISTS docs(
                 url TEXT PRIMARY KEY, source TEXT, kind TEXT, ticker TEXT,
                 fiscal_year INTEGER, path TEXT, sha256 TEXT, size INTEGER,
                 pages INTEGER, status TEXT, attempts INTEGER DEFAULT 0,
                 note TEXT, ts TEXT DEFAULT CURRENT_TIMESTAMP)"""
        )
        self.db.commit()

    def get_ok_path(self, url: str) -> str | None:
        row = self.db.execute(
            "SELECT path FROM docs WHERE url=? AND status='ok'", (url,)
        ).fetchone()
        if row and row[0] and Path(row[0]).exists():
            return row[0]
        return None

    def record(
        self,
        url: str,
        source: str,
        kind: str,
        ticker: str,
        fiscal_year: int,
        status: str,
        path: str = "",
        sha256: str = "",
        size: int = 0,
        pages: int = 0,
        note: str = "",
    ) -> None:
        with self.lock:
            self.db.execute(
                """INSERT INTO docs(url, source, kind, ticker, fiscal_year, path, sha256, size, pages, status, attempts, note)
                   VALUES(?,?,?,?,?,?,?,?,?,?,1,?)
                   ON CONFLICT(url) DO UPDATE SET
                     path=excluded.path, sha256=excluded.sha256, size=excluded.size,
                     pages=excluded.pages, status=excluded.status,
                     attempts=docs.attempts+1, note=excluded.note, ts=CURRENT_TIMESTAMP""",
                (url, source, kind, ticker, fiscal_year, path, sha256, size, pages, status, note),
            )
            self.db.commit()


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as fh:
        for chunk in iter(lambda: fh.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def validate_pdf(path: Path) -> tuple[bool, str, int]:
    p = Path(path)
    if not p.exists():
        return False, "missing", 0
    size = p.stat().st_size
    if size < PDF_MIN_BYTES:
        return False, f"too_small:{size}", 0
    head = p.open("rb").read(2048)
    if PDF_MAGIC not in head:
        return False, "not_pdf", 0
    if b"<html" in head[:512].lower():
        return False, "html_body", 0
    try:
        import pymupdf as fitz

        doc = fitz.open(str(p))
        pages = len(doc)
        doc.close()
    except Exception:
        try:
            from pypdf import PdfReader

            pages = len(PdfReader(str(p)).pages)
        except Exception as exc:
            return False, f"unreadable:{type(exc).__name__}", 0
    if pages == 0:
        return False, "zero_pages", 0
    return True, "", pages


def slug(text: str, limit: int = 80) -> str:
    return re.sub(r"[^A-Za-z0-9._-]+", "_", text).strip("_")[:limit]


def classify_cover(path: Path) -> tuple[str, int] | None:
    try:
        import pymupdf as fitz

        doc = fitz.open(str(path))
        txt = ""
        for i in range(min(2, len(doc))):
            txt += (doc[i].get_text() or "") + " "
            if len(txt) > 650:
                break
        doc.close()
    except Exception:
        return None
    txt = re.sub(r"[\s\u00a0]+", " ", txt).lower()
    first = txt[:650]
    has_esg = "keberlanjutan" in first or "sustainability" in first
    has_annual = "laporan tahunan" in first or "annual report" in first
    year_m = re.search(r"(20\d\d)", first)
    cover_year = int(year_m.group(1)) if year_m else 0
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


class PoliteFetcher:
    def __init__(self, rps: float = 2.0):
        from curl_cffi import requests as creq

        self.session = creq.Session(impersonate="chrome")
        self.bucket = TokenBucket(rps)
        self._warmed = False
        self.last_status = 0

    def _headers(self, referer: str | None = None, expect_json: bool = False) -> dict:
        h = {
            "Accept": "application/json, text/plain, */*" if expect_json else "*/*",
            "Accept-Language": "en-US,en;q=0.9,id;q=0.8",
            "Referer": referer or (IDX_BASE + "/"),
        }
        return h

    def _warmup(self) -> None:
        if self._warmed:
            return
        self._warmed = True
        try:
            self.session.get(IDX_BASE + "/", timeout=15, allow_redirects=True)
        except Exception:
            pass

    def get_json(self, url: str, referer: str | None = None) -> dict:
        self.bucket.acquire()
        self._warmup()
        r = self.session.get(url, headers=self._headers(referer, True), timeout=25)
        self.last_status = r.status_code
        if r.status_code != 200:
            raise RuntimeError(f"HTTP {r.status_code}")
        return r.json()

    def download(self, url: str, dest: Path, referer: str | None = None) -> bool:
        self.bucket.acquire()
        self._warmup()
        r = self.session.get(url, headers=self._headers(referer, False), timeout=120)
        self.last_status = r.status_code
        if r.status_code != 200 or not r.content or r.content[:4] != b"%PDF":
            return False
        dest.parent.mkdir(parents=True, exist_ok=True)
        tmp = dest.with_suffix(dest.suffix + ".part")
        tmp.write_bytes(r.content)
        tmp.replace(dest)
        return True


def harvest_idx_ticker(
    ticker: str,
    outdir: Path,
    manifest_path: Path | None = None,
    years: list[int] | None = None,
) -> dict:
    """
    Download latest Financial Statement (rdf), Annual Report (arf), and
    Sustainability Report (sr + announcements) for one IDX ticker into `outdir`:
      <outdir>/<TICKER>_financial.pdf
      <outdir>/<TICKER>_annual.pdf
      <outdir>/<TICKER>_esg.pdf
    """
    ticker_u = ticker.strip().upper()
    outdir = Path(outdir)
    outdir.mkdir(parents=True, exist_ok=True)
    years = years or DEFAULT_YEARS
    store = ManifestStore(
        manifest_path or Path("data/cache/idx_manifest.sqlite")
    )
    result: dict = {
        "financial": None,
        "financials": [],
        "annual": None,
        "esg": None,
        "titles": {},
    }

    try:
        fetcher = PoliteFetcher(rps=2.0)
    except Exception as exc:
        result["error"] = f"curl_cffi unavailable: {exc}"
        return result

    archive_dir = outdir / "_harvester"
    archive_dir.mkdir(parents=True, exist_ok=True)

    def try_save(url_path: str, kind: str, year: int, name_hint: str, title: str) -> Path | None:
        if not url_path:
            return None
        url = url_path if url_path.startswith("http") else IDX_BASE + url_path
        cached = store.get_ok_path(url)
        if cached:
            return Path(cached)
        fname = slug(name_hint or urlparse(url).path.rsplit("/", 1)[-1] or f"{kind}.pdf")
        if not fname.lower().endswith(".pdf"):
            fname += ".pdf"
        dest = archive_dir / f"{year}_{kind}_{fname}"
        try:
            ok_dl = fetcher.download(url, dest, referer=IDX_BASE + "/")
        except Exception as exc:
            store.record(url, "idx", kind, ticker_u, year, "error", note=str(exc)[:180])
            return None
        if not ok_dl:
            dest.unlink(missing_ok=True)
            store.record(url, "idx", kind, ticker_u, year, "invalid", note=f"http_{fetcher.last_status}")
            return None
        ok, reason, pages = validate_pdf(dest)
        if not ok:
            dest.unlink(missing_ok=True)
            store.record(url, "idx", kind, ticker_u, year, "invalid", note=reason)
            return None
        store.record(
            url,
            "idx",
            kind,
            ticker_u,
            year,
            "ok",
            path=str(dest),
            sha256=sha256_file(dest),
            size=dest.stat().st_size,
            pages=pages,
            note=title[:120],
        )
        return dest

    def pick_best(
        kind: str,
        candidates: list[tuple[int, int, str, str, str]],
        exclude_sha: str | None = None,
    ) -> Path | None:
        """candidates: (year, score, file_path, file_name, title)"""
        candidates.sort(key=lambda x: (-x[0], -x[1]))
        best_path: Path | None = None
        best_rank = (-1, 0)  # (match_quality, size)
        for year, _score, fpath, fname, title in candidates[:12]:
            saved = try_save(fpath, kind, year, fname, title)
            if not saved:
                continue
            sz = saved.stat().st_size
            if exclude_sha and sha256_file(saved) == exclude_sha:
                continue
            quality = 1
            if kind in ("annual", "esg"):
                cls_res = classify_cover(saved)
                if kind == "esg":
                    # Strictly reject pure Annual Reports from overwriting Sustainability Report!
                    if cls_res and cls_res[0] == "annual":
                        continue
                    quality = 3 if (cls_res and cls_res[0] == "esg") else 1
                elif kind == "annual":
                    if cls_res and cls_res[0] == "esg":
                        continue
                    quality = 3 if (cls_res and cls_res[0] == "annual") else 1
            elif kind == "financial":
                fn_l = saved.name.lower()
                # Prefer full company-issued audited financial statement PDFs (with auditor opinion & notes)
                # over IDX's compact XBRL cover summary (FinancialStatement-YYYY-Tahunan-*.pdf)
                is_xbrl_form = "financialstatement-" in fn_l
                quality = 3 if (not is_xbrl_form and sz >= 400_000) else (2 if not is_xbrl_form else 1)

            rank = (quality, sz)
            if rank > best_rank:
                best_rank = rank
                best_path = saved
                result["titles"][kind] = title or fname
            # Only stop early once we have a verified, full-length company document
            if kind == "financial" and quality == 3 and sz >= 1_200_000:
                break
            if kind in ("annual", "esg") and quality == 3 and sz >= 800_000:
                break
        return best_path

    # 1) Structured GetFinancialReport endpoint (from file-4ra.py: rdf, arf, sr)
    #    For financial statements, harvest ALL 5 years (e.g. 2025..2021) so the user
    #    gets a full 5-year audited financial statement PDF archive for every ticker.
    last_err = None
    fin_by_year: dict[int, tuple[Path, str]] = {}

    for year in years:
        # IDX GetFinancialReport stores audited full-year financial statements under periode="audit"
        periodes = ["audit", "tahunan", "tw3", "tw2", "tw1"] if year == years[0] else ["audit", "tahunan"]
        year_cands: list[tuple[int, int, str, str, str]] = []
        for periode in periodes:
            url = (
                f"{IDX_BASE}/primary/ListedCompany/GetFinancialReport"
                f"?indexFrom=0&pageSize=50&year={year}"
                f"&periode={periode}&reportType=rdf&kodeEmiten={ticker_u}"
            )
            try:
                data = fetcher.get_json(
                    url,
                    referer=f"{IDX_BASE}/id/perusahaan-tercatat/laporan-keuangan-dan-tahunan/",
                )
            except Exception as exc:
                last_err = str(exc)
                continue
            results = data.get("Results") or []
            for item in results:
                for att in item.get("Attachments") or []:
                    fp = att.get("File_Path") or ""
                    fn = str(att.get("File_Name") or "")
                    fn_l = fn.lower()
                    if not fp or not (fn_l.endswith(".pdf") or ".pdf" in fp.lower()):
                        continue
                    score = 0
                    if periode in ("audit", "tahunan"):
                        score += 60
                    # Strongly prefer the company's full audited financial statement PDF
                    # (e.g. Lapkeu_BCA_Des_25.pdf) over IDX's XBRL summary form
                    if any(k in fn_l for k in ("lapkeu", "konsolidasi", "audited", "consolidated", "fs_", "lk_")):
                        score += 55
                    elif any(k in fn_l for k in ("financial", "keuangan", "laporan")) and not fn_l.startswith("financialstatement-"):
                        score += 35
                    elif fn_l.startswith("financialstatement-"):
                        score += 10
                    if any(k in fn_l for k in ("ringkasan", "cover", "pernyataan", "checklist", "surat")):
                        score -= 45
                    year_cands.append((year, score, fp, fn, f"FY{year} Audited Financial Statement ({periode})"))
            if year_cands:
                break
        if year_cands:
            best_y = pick_best("financial", year_cands)
            if best_y:
                year_dest = outdir / f"{ticker_u}_financial_{year}.pdf"
                shutil.copy2(best_y, year_dest)
                fin_by_year[year] = (year_dest, result["titles"].get("financial") or f"FY{year} Audited Financial Statement")

    ann_sha: str | None = None
    for kind in ("annual", "esg"):
        rtype = REPORT_TYPES[kind]
        cands: list[tuple[int, int, str, str, str]] = []
        for year in years:
            url = (
                f"{IDX_BASE}/primary/ListedCompany/GetFinancialReport"
                f"?indexFrom=0&pageSize=50&year={year}"
                f"&periode=tahunan&reportType={rtype}&kodeEmiten={ticker_u}"
            )
            try:
                data = fetcher.get_json(
                    url,
                    referer=f"{IDX_BASE}/id/perusahaan-tercatat/laporan-keuangan-dan-tahunan/",
                )
            except Exception as exc:
                last_err = str(exc)
                continue
            found_year = False
            results = data.get("Results") or []
            for item in results:
                for att in item.get("Attachments") or []:
                    fp = att.get("File_Path") or ""
                    fn = str(att.get("File_Name") or "")
                    fn_l = fn.lower()
                    if not fp or not (fn_l.endswith(".pdf") or ".pdf" in fp.lower()):
                        continue
                    score = 40
                    if kind == "annual":
                        if any(k in fn_l for k in ("annual", "tahunan", "ar_")):
                            score += 20
                        if "keberlanjutan" in fn_l or "sustainability" in fn_l:
                            score -= 35
                    elif kind == "esg":
                        if any(k in fn_l for k in ("sustainability", "keberlanjutan", "esg", "sr_")):
                            score += 25
                        if "annualreport" in fn_l or "laporan_tahunan" in fn_l:
                            score -= 30
                    cands.append((year, score, fp, fn, f"{kind} {year} tahunan"))
                    found_year = True
            if found_year:
                break
        best = pick_best(kind, cands, exclude_sha=ann_sha if kind == "esg" else None)
        if best:
            final_dest = outdir / f"{ticker_u}_{kind}.pdf"
            shutil.copy2(best, final_dest)
            result[kind] = str(final_dest)
            if kind == "annual":
                ann_sha = sha256_file(final_dest)

    # 2) Announcements fallback for missing financial years (to complete all 5 years)
    #    and missing sustainability / annual report PDFs
    if len(fin_by_year) < len(years) or not (result["annual"] and result["esg"]):
        ann_items = []
        queries = [
            (ticker_u, 1),
            (ticker_u, 2),
            (ticker_u, 3),
            (f"{ticker_u} laporan keuangan", 1),
            (f"{ticker_u} laporan keuangan", 2),
            (f"{ticker_u} keberlanjutan", 1),
            (f"{ticker_u} laporan tahunan", 1),
        ]
        for kw, page_no in queries:
            url = (
                f"{IDX_BASE}/primary/NewsAnnouncement/GetAllAnnouncement"
                f"?keywords={quote(kw)}&pageNumber={page_no}&pageSize=50&lang=id"
            )
            try:
                data = fetcher.get_json(
                    url, referer=f"{IDX_BASE}/id/berita/pengumuman"
                )
                batch = data.get("Items") or []
                ann_items.extend(batch)
            except Exception as exc:
                last_err = str(exc)
                break

        seen_paths: set[str] = set()
        target_years_set = set(years)
        for it in ann_items:
            if str(it.get("Code", "")).strip().upper() != ticker_u:
                continue
            title = str(it.get("Title", ""))
            tl = title.lower()
            pub_s = str(it.get("PublishDate") or "")
            for att in it.get("Attachments") or []:
                fp = str(att.get("FullSavePath") or "")
                if not fp or fp in seen_paths or ".pdf" not in fp.lower():
                    continue
                seen_paths.add(fp)
                fn = str(att.get("OriginalFilename") or att.get("PDFFilename") or "")
                fn_l = fn.lower()
                hint_kind = None
                if (
                    ("laporan keuangan" in tl and "tidak diaudit" not in tl and "interim" not in tl and ("tahunan" in tl or "diaudit" in tl or "audited" in tl))
                    or ("financialstatement" in fn_l and "tahunan" in fn_l)
                ):
                    if "ringkasan" not in fn_l and "checklist" not in fn_l and "pernyataan" not in fn_l:
                        hint_kind = "financial"
                elif not result["esg"] and ("keberlanjutan" in tl or "sustainability" in tl or "keberlanjutan" in fn_l or "sustainability" in fn_l):
                    hint_kind = "esg"
                elif not result["annual"] and ("laporan tahunan" in tl or "annual" in fn_l) and "keuangan" not in tl:
                    hint_kind = "annual"
                if not hint_kind:
                    continue

                if hint_kind == "financial":
                    # Determine fiscal year from filename/title/publish date
                    ym = re.search(r"(202[0-9])", fn_l) or re.search(r"(202[0-9])", tl)
                    fy = int(ym.group(1)) if ym else 0
                    if fy == 0:
                        pm = re.search(r"(202[0-9])", pub_s)
                        if pm:
                            fy = int(pm.group(1)) - 1
                    if fy not in target_years_set or fy in fin_by_year:
                        continue
                    saved = try_save(fp, "financial", fy, fn, title)
                    if not saved or saved.stat().st_size < 80_000:
                        continue
                    year_dest = outdir / f"{ticker_u}_financial_{fy}.pdf"
                    shutil.copy2(saved, year_dest)
                    fin_by_year[fy] = (year_dest, title or f"FY{fy} Financial Statement")
                else:
                    saved = try_save(fp, hint_kind, years[0], fn, title)
                    if not saved or saved.stat().st_size < 120_000:
                        continue
                    if ann_sha and hint_kind == "esg" and sha256_file(saved) == ann_sha:
                        continue
                    cls_res = classify_cover(saved) if hint_kind in ("annual", "esg") else None
                    target_kind = cls_res[0] if cls_res else hint_kind
                    if result.get(target_kind) is None:
                        final_dest = outdir / f"{ticker_u}_{target_kind}.pdf"
                        shutil.copy2(saved, final_dest)
                        result[target_kind] = str(final_dest)
                        result["titles"][target_kind] = title
                        if target_kind == "annual":
                            ann_sha = sha256_file(final_dest)
            if len(fin_by_year) >= len(years) and result["annual"] and result["esg"]:
                break

    # Assemble sorted 5-year financial statements list (newest -> oldest) + canonical latest copy
    if fin_by_year:
        sorted_yrs = sorted(fin_by_year.keys(), reverse=True)
        for yr in sorted_yrs:
            p, ttl = fin_by_year[yr]
            result["financials"].append({"year": yr, "path": str(p), "title": ttl})
        latest_p, latest_ttl = fin_by_year[sorted_yrs[0]]
        canon_dest = outdir / f"{ticker_u}_financial.pdf"
        shutil.copy2(latest_p, canon_dest)
        result["financial"] = str(canon_dest)
        result["titles"]["financial"] = latest_ttl

    if not (result["financial"] or result["annual"] or result["esg"]):
        if last_err:
            result["error"] = f"IDX download unavailable ({last_err}); upload PDF manually if IDX blocks automated access."
        else:
            result["error"] = f"No matching IDX disclosures found for {ticker_u}"
    return result


if __name__ == "__main__":
    import sys

    if len(sys.argv) < 3:
        print("usage: idx_harvester.py <TICKER> <OUTDIR>", file=sys.stderr)
        sys.exit(2)
    out = harvest_idx_ticker(sys.argv[1], Path(sys.argv[2]))
    print(json.dumps(out))
