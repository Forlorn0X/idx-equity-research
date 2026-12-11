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


if __name__ == "__main__":
    test_parse_number()
    test_worker_end_to_end()
    print("ALL WORKER TESTS PASSED")
