#!/usr/bin/env python3
"""Synthetic end-to-end test for the Python PDF worker.

Builds a small Indonesian-style statement PDF with a ruled table, runs
worker.py, and asserts the extracted fields + section snippets.
Run: python tests/test_worker.py   (requires PyMuPDF)
"""
import json
import os
import subprocess
import sys
import tempfile

sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "python-worker"))
import worker as W  # noqa: E402


def test_parse_number():
    assert W.parse_number("85.000") == 85000.0
    assert W.parse_number("1.234.567") == 1234567.0
    assert W.parse_number("(2.500)") == -2500.0
    assert W.parse_number("12,5") == 12.5
    assert W.parse_number("1,234,567") == 1234567.0
    assert W.parse_number("-") is None
    print("parse_number ok")


def test_worker_end_to_end():
    import fitz

    doc = fitz.open()
    page = doc.new_page(width=700, height=500)
    page.insert_text((40, 40), "LAPORAN POSISI KEUANGAN KONSOLIDASIAN", fontsize=13)
    page.insert_text((40, 60), "31 Desember 2024 (disajikan dalam jutaan Rupiah)", fontsize=10)

    rows = [
        ("Pendapatan", "85.000"),
        ("Beban pokok penjualan", "51.000"),
        ("Laba bruto", "34.000"),
        ("Laba usaha", "12.500"),
        ("Laba tahun berjalan", "9.800"),
        ("Total aset", "120.000"),
        ("Total liabilitas", "70.000"),
        ("Total ekuitas", "50.000"),
        ("Kas dan setara kas", "8.500"),
    ]
    x0, x1, x2 = 40, 300, 460
    y = 90
    rh = 22
    for label, val in rows:
        page.draw_rect(fitz.Rect(x0, y - 14, x2, y + 8), color=(0, 0, 0))
        page.draw_line(fitz.Point(x1, y - 14), fitz.Point(x1, y + 8), color=(0, 0, 0))
        page.insert_text((x0 + 4, y), label, fontsize=10)
        page.insert_text((x1 + 4, y), val, fontsize=10)
        y += rh

    page2 = doc.new_page(width=700, height=500)
    page2.insert_text((40, 40), "ANALISIS DAN PEMBAHASAN MANAJEMEN", fontsize=13)
    page2.insert_text(
        (40, 70),
        "Pendapatan tumbuh 10.0% pada tahun ini seiring kenaikan volume penjualan "
        "dan perbaikan bauran produk di semua segmen bisnis utama perusahaan.",
        fontsize=10,
    )

    with tempfile.TemporaryDirectory() as td:
        pdf = os.path.join(td, "synthetic.pdf")
        doc.save(pdf)
        doc.close()
        worker = os.path.join(os.path.dirname(__file__), "..", "python-worker", "worker.py")
        r = subprocess.run(
            [sys.executable, worker, pdf], capture_output=True, text=True, timeout=120
        )
        assert r.returncode == 0, r.stderr
        out = json.loads(r.stdout[r.stdout.find("{"):])
        print("worker fields:", out.get("fields"), "warnings:", out.get("warnings"))
        assert out["scale"] == 1e6, out["scale"]
        assert out["currency"] == "IDR", out["currency"]
        f = out["fields"]
        assert f["revenue"]["value"] == 85000.0, f
        assert f["net_income"]["value"] == 9800.0, f
        assert f["total_assets"]["value"] == 120000.0, f
        assert "mda" in out["sections"], out["sections"].keys()
        assert "tumbuh" in out["sections"]["mda"].lower()
        print("worker end-to-end ok:", {k: v["value"] for k, v in list(f.items())[:5]})


def test_us_harvester_pymupdf_fallback():
    """Regression: the PyMuPDF fallback must land the PDF at its final name.

    DocumentWriter keeps the .part.pdf handle open; on Windows the final
    os.replace then fails with WinError 32 and the old code swallowed it,
    leaving only *.part.pdf files and zero downloaded financial statements.
    """
    import us_harvester as UH

    html = (
        "<html><body><h1>Test statements</h1>"
        "<table><tr><td>Revenue</td><td>100</td></tr>"
        "<tr><td>Net income</td><td>10</td></tr></table>"
        "<p>" + ("Financial statement body text. " * 60) + "</p>"
        "<p>" + ("More audited table text. " * 60) + "</p>"
        "</body></html>"
    )
    with tempfile.TemporaryDirectory() as td:
        out = os.path.join(td, "TEST_financial_2025.pdf")
        assert UH.html_to_pdf_pymupdf(html, __import__("pathlib").Path(out)) is True
        assert os.path.exists(out), "fallback PDF missing at final path"
        leftovers = [n for n in os.listdir(td) if n.endswith(".part.pdf")]
        assert not leftovers, f"staging leftovers: {leftovers}"
        ok, _, pages = UH.validate_pdf(__import__("pathlib").Path(out), min_bytes=8_000, min_pages=1)
        assert ok and pages >= 1
    print("us_harvester pymupdf fallback ok")


def test_validate_financial_pdf_rejects_truncated():
    """Regression (TSM FY2025): a PDF ending mid-table at '(Continued)'
    or missing a selected section must fail the completeness gate."""
    import us_harvester as UH

    bad_html = (
        "<html><body><h1>Statements of Cash Flows</h1>"
        "<p>" + ("Cash flow body text. " * 450) + "</p><p>(Continued)</p></body></html>"
    )
    with tempfile.TemporaryDirectory() as td:
        out = os.path.join(td, "bad.pdf")
        assert UH.html_to_pdf_pymupdf(bad_html, __import__("pathlib").Path(out)) is True
        ok, reason, _ = UH.validate_financial_pdf(
            __import__("pathlib").Path(out), ["Statements of Cash Flows"]
        )
        assert not ok and "truncated" in reason, reason
        ok2, reason2, _ = UH.validate_financial_pdf(
            __import__("pathlib").Path(out), ["Income Tax Expense"]
        )
        assert not ok2 and "missing_sections" in reason2, reason2
    print("validate_financial_pdf truncation gate ok")


def _fake_pdf_bytes(pages: int, seed: int = 7, producer: str = "") -> bytes:
    """Incompressible-ish multi-page PDF so size/page gates see a real filing."""
    import random
    import string

    import fitz

    rng = random.Random(seed)
    alphabet = string.ascii_letters + string.digits
    doc = fitz.open()
    for pno in range(pages):
        page = doc.new_page(width=595, height=842)
        y = 40
        while y < 800:
            line = " ".join(
                "".join(rng.choices(alphabet, k=8)) for _ in range(11)
            )
            page.insert_text((36, y), line, fontsize=9)
            y += 14
        page.insert_text((36, 820), f"page {pno + 1} audited financial statements", fontsize=9)
    if producer:
        doc.set_metadata({"producer": producer})
    data = doc.tobytes(deflate=True)
    doc.close()
    return data


class _FakeResp:
    def __init__(self, status_code=200, content=b"", text="", url="", json_data=None):
        self.status_code = status_code
        self.content = content
        self.text = text
        self.url = url
        self._json = json_data or {}

    def json(self):
        return self._json


def _no_chromium_guard(UH):
    """Replace every print-to-PDF entry point with a failing sentinel."""
    saved = {}

    def boom(*a, **k):
        raise AssertionError("Chromium/print path called in official-PDF flow")

    for name in ("render_html_to_pdf", "render_sections_to_pdf", "html_to_pdf_chromium"):
        saved[name] = getattr(UH, name)
        setattr(UH, name, boom)
    return saved


def _restore(UH, saved):
    for name, fn in saved.items():
        setattr(UH, name, fn)


def test_official_financial_pdf_primary_no_chromium():
    """Financial FY from an SEC primary PDF: bytes only, zero Chromium calls."""
    import pathlib

    import us_harvester as UH

    pdf_bytes = _fake_pdf_bytes(15)
    assert len(pdf_bytes) > 50_000, len(pdf_bytes)

    def fake_sec_get(session, bucket, url, timeout=25):
        if url.lower().endswith(".pdf"):
            return _FakeResp(200, content=pdf_bytes, url=url)
        return _FakeResp(404, url=url)

    saved_sec = UH.sec_get
    UH.sec_get = fake_sec_get
    saved_print = _no_chromium_guard(UH)
    try:
        with tempfile.TemporaryDirectory() as td:
            out = pathlib.Path(td) / "TEST_financial_2025.pdf"
            ok, pages, title, src = UH.download_official_financial_pdf(
                None, None, "TEST", "123", "10-K", "2026-01-01",
                "0001234-26-000001", "test-20251231.pdf", 2025, out,
            )
            assert ok and pages >= 5, (title, pages)
            assert src.endswith("test-20251231.pdf"), src
            assert "Official" in title and UH.is_official_pdf_url(src)
            assert out.exists()
            assert not UH.is_app_printed_producer(UH.pdf_producer(out))
    finally:
        UH.sec_get = saved_sec
        _restore(UH, saved_print)
    print("official financial primary pdf (no chromium) ok")


def test_official_financial_html_only_missing_no_print():
    """HTML-only FY: left missing with a reason, never printed, no Chromium."""
    import pathlib

    import us_harvester as UH

    def fake_sec_get(session, bucket, url, timeout=25):
        if url.endswith("index.json"):
            return _FakeResp(200, url=url, json_data={"directory": {"item": []}})
        return _FakeResp(200, content=b"<html>10-K</html>", text="<html>10-K</html>", url=url)

    saved_sec = UH.sec_get
    UH.sec_get = fake_sec_get
    saved_print = _no_chromium_guard(UH)
    try:
        with tempfile.TemporaryDirectory() as td:
            out = pathlib.Path(td) / "TEST_financial_2025.pdf"
            ok, pages, title, src = UH.download_official_financial_pdf(
                None, None, "TEST", "123", "10-K", "2026-01-01",
                "0001234-26-000001", "test-20251231.htm", 2025, out,
            )
            assert not ok and pages == 0, (title, pages)
            assert "no official PDF" in title, title
            assert src == "" and not out.exists()
    finally:
        UH.sec_get = saved_sec
        _restore(UH, saved_print)
    print("official financial html-only missing ok")


def test_ars_retries_past_failed_first():
    """ARS tier keeps trying older filings after the first one fails."""
    import pathlib

    import us_harvester as UH

    good = _fake_pdf_bytes(50, seed=11)
    assert len(good) > 150_000, len(good)

    def fake_sec_get(session, bucket, url, timeout=25):
        if "0000001" in url:
            return _FakeResp(404, url=url)
        if url.lower().endswith(".pdf"):
            return _FakeResp(200, content=good, url=url)
        return _FakeResp(404, url=url)

    saved_sec = UH.sec_get
    UH.sec_get = fake_sec_get
    saved_print = _no_chromium_guard(UH)
    try:
        with tempfile.TemporaryDirectory() as td:
            out = pathlib.Path(td) / "TEST_annual.pdf"
            cands = [
                {"acc": "0000001-26-000001", "prim": "bad.pdf", "fdt": "2026-05-01", "rdt": "2026-01-25"},
                {"acc": "0000002-25-000001", "prim": "good-annual.pdf", "fdt": "2025-05-01", "rdt": "2025-01-26"},
            ]
            ok, pages, title, src = UH.try_download_sec_ars_pdf(None, None, "123", cands, out)
            assert ok and pages >= 10, (title, pages)
            assert src.endswith("good-annual.pdf"), src
    finally:
        UH.sec_get = saved_sec
        _restore(UH, saved_print)
    print("ars retry past first failure ok")


def test_printed_never_labeled_official():
    """HTML primaries are refused and Skia/MuPDF-stamped bytes are rejected."""
    import pathlib

    import us_harvester as UH

    with tempfile.TemporaryDirectory() as td:
        out = pathlib.Path(td) / "TEST_annual.pdf"
        ok, pages, title, src = UH.download_official_sec_primary_pdf(
            None, None, "TEST", "123", "0001234-26-000001", "10-K",
            "test.htm", "2026-01-01", out,
        )
        assert not ok and src == "" and not out.exists(), (title, src)

        skia_bytes = _fake_pdf_bytes(15, seed=3, producer="Skia/PDF m159")
        ok2, _ = UH.save_official_pdf_bytes(skia_bytes, out, min_bytes=10_000, min_pages=1)
        assert not ok2 and not out.exists()

        real_bytes = _fake_pdf_bytes(15, seed=4, producer="Adobe PDF Library 17.0")
        ok3, pages3 = UH.save_official_pdf_bytes(real_bytes, out, min_bytes=10_000, min_pages=1)
        assert ok3 and pages3 == 15 and out.exists()
    print("printed/Skia labeled-official rejection ok")


def test_purge_stale_us_rows():
    """v2/printed and non-PDF-source manifest rows are purged; v3 PDF rows stay."""
    import pathlib

    import us_harvester as UH

    with tempfile.TemporaryDirectory() as td:
        store = UH.UsManifest(pathlib.Path(td) / "manifest.sqlite")
        good = pathlib.Path(td) / "ok.pdf"
        good.write_bytes(_fake_pdf_bytes(6, seed=5))
        store.put("sec_fin:v2:0000123:acc1", "TEST", "financial", 2025,
                  "https://www.sec.gov/FilingSummary.xml", good, 6, "old printed")
        store.put("us_esg:TEST", "TEST", "esg", 2025,
                  "https://example.com/report.pdf", good, 6, "old key")
        store.put("sec_fin:v3:0000123:acc2", "TEST", "financial", 2024,
                  "https://www.sec.gov/x/filing.pdf", good, 6, "official v3")
        store.put("us_ann:v3:TEST:acc3", "TEST", "annual", 2025,
                  "https://www.sec.gov/x/annual.htm", good, 6, "v3 but html source")
        n = UH.purge_stale_us_rows(store, "TEST")
        assert n == 3, n
        assert store.get("sec_fin:v2:0000123:acc1") is None
        assert store.get("us_esg:TEST") is None
        assert store.get("sec_fin:v3:0000123:acc2") is not None
        assert store.get("us_ann:v3:TEST:acc3") is None
        store.db.close()  # Windows: release the file before TemporaryDirectory cleanup
    print("purge stale us rows ok")


if __name__ == "__main__":
    test_parse_number()
    test_worker_end_to_end()
    test_us_harvester_pymupdf_fallback()
    test_validate_financial_pdf_rejects_truncated()
    test_official_financial_pdf_primary_no_chromium()
    test_official_financial_html_only_missing_no_print()
    test_ars_retries_past_failed_first()
    test_printed_never_labeled_official()
    test_purge_stale_us_rows()
    print("ALL WORKER TESTS PASSED")
