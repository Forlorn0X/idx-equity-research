# Architecture

```
┌──────────────────────── Rust binary (idxresearch) ────────────────────────┐
│ CLI (clap) ── report / serve / config / prefetch                          │
│ Web dashboard (Axum, server-rendered HTML/CSS, 127.0.0.1)                 │
│                                                                           │
│  filing providers ── SEC XBRL (US) │ IDX PDF via worker │ manual upload   │
│  market data ─────── Yahoo (.JK + US) │ IDX public endpoints │ Midori idx │
│  engines ─────────── ratios │ DCF/JPBV │ scenarios │ thesis │ ESG │ news │
│  cache ───────────── SQLite (data/idxresearch.db) + file cache            │
│  llm ─────────────── OpenAI-compat / Anthropic / Gemini (BYOK, reqwest)   │
└──────────────┬────────────────────────────────────────────────────────────┘
               │ stdio JSON (one job = one PDF, stdout = protocol)
┌──────────────▼──────────── Python worker ────────────────────────────────┐
│ PyMuPDF (+ pdfplumber fallback): targeted statement tables, sections      │
│ (MD&A / risk / sustainability / governance), scale + period detection     │
└───────────────────────────────────────────────────────────────────────────┘
```

Design rules:
- **Python does math, LLM does language.** Ratios/DCF/scenarios are pure Rust and unit-tested; LLM output is generated only from precomputed figures (and may be disabled entirely).
- **Three-layer order is enforced**: financial baseline → annual-report explanation (claims reconciled to statements) → ESG stress test → forecast/valuation/thesis → monitoring.
- **Banks are a separate branch** everywhere (CAR/NPL/LDR/BOPO; justified-PBV valuation).
- **Providers are isolated modules** (`sec.rs`, `yahoo.rs`, `idx.rs`) behind the same normalized `FinancialStatement` model, so a broken source degrades gracefully.
- **Caching is content-based**: statements/news/prices cached in SQLite + `data/cache` (SEC ticker map, companyfacts), so repeat views are near-instant and the Python worker only runs on new PDFs.
- **Single source of truth**: one `FullAnalysis` feeds both the Markdown report and the web dashboard, so numbers cannot diverge between outputs.
