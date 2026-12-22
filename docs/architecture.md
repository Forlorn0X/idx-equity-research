# Architecture

```mermaid
flowchart LR
    subgraph HOST["Rust binary (idxresearch)"]
        CLI["CLI (clap): report / serve / config / prefetch"]
        WEB["Web dashboard (Axum, server-rendered HTML/CSS, 127.0.0.1)"]
        PROVIDERS["Filing providers: SEC XBRL (US), IDX PDF via worker, manual upload"]
        MARKET["Market data: Yahoo (.JK + US), IDX public endpoints, Midori idx"]
        ENGINES["Engines: ratios, DCF/JPBV, scenarios, thesis, ESG, news"]
        CACHE["Cache: SQLite (data/idxresearch.db) + file cache"]
        LLM["LLM: OpenAI-compat / Anthropic / Gemini (BYOK, reqwest)"]
    end
    subgraph WORKER["Python worker"]
        PDF["PyMuPDF (+ pdfplumber fallback): statement tables, sections (MD&A / risk / sustainability / governance), scale + period detection"]
    end
    CLI --> WEB
    WEB --> PROVIDERS
    WEB --> MARKET
    WEB --> ENGINES
    ENGINES --> CACHE
    WEB --> LLM
    PROVIDERS -- "stdio JSON (one job = one PDF, stdout = protocol)" --> PDF
```

```text
Rust binary (idxresearch): CLI | Axum dashboard | SEC/Yahoo/IDX clients | engines | SQLite cache | LLM
        |
        | stdio JSON: one job = one PDF, stdout = protocol
        v
Python worker: PyMuPDF (+ pdfplumber fallback) extracts tables and sections from PDFs
```

Design rules:
- **Python does math, LLM does language.** Ratios/DCF/scenarios are pure Rust and unit-tested; LLM output is generated only from precomputed figures (and may be disabled entirely).
- **Three-layer order is enforced**: financial baseline → annual-report explanation (claims reconciled to statements) → ESG stress test → forecast/valuation/thesis → monitoring.
- **Banks are a separate branch** everywhere (CAR/NPL/LDR/BOPO; justified-PBV valuation).
- **Providers are isolated modules** (`sec.rs`, `yahoo.rs`, `idx.rs`) behind the same normalized `FinancialStatement` model, so a broken source degrades gracefully.
- **Caching is content-based**: statements/news/prices cached in SQLite + `data/cache` (SEC ticker map, companyfacts), so repeat views are near-instant and the Python worker only runs on new PDFs.
- **Single source of truth**: one `FullAnalysis` feeds both the Markdown report and the web dashboard, so numbers cannot diverge between outputs.
