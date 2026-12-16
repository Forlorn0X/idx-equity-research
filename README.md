# IDX Equity Research

**AI-assisted equity research for Indonesian (IDX) and US stocks — local-first, bring-your-own-key.**

Download a release zip from GitHub Releases, unzip, run `idxresearch`, and your browser opens the dashboard. No account, no hosted server: your keys, PDFs, and database stay on your machine.

> Research aid only — **not investment advice**. Market data may be delayed. Always verify figures against primary filings (IDX / SEC EDGAR).

## Screenshots

| Market overview | Stock workspace |
|---|---|
| ![Market overview](docs/screenshots/market-overview.png) | ![Stock workspace](docs/screenshots/stock-workspace.png) |

| Comps dashboard |
|---|
| ![Comps dashboard](docs/screenshots/comps-dashboard.png) |

## What it does

One analysis, three layers, then a model — in this enforced order:

1. **Financial baseline** — audited statements (balance sheet, income, cash flow, equity changes) reconstructed into a clean historical model: revenue/margins/capex/working capital/debt/FCF, plus ROE, ROIC, leverage, liquidity, interest coverage, cash conversion. One-off normalization candidates are flagged for your confirmation.
2. **Annual report context** — MD&A and risk/governance sections are extracted and each quantified management claim is checked against Layer-1 numbers (`verified / contradicted / unverified`).
3. **Sustainability / ESG stress test** — sector-material issues (carbon costs, palm-oil sourcing, financed emissions, labour, governance…) with evidence snippets, per-issue traffic lights (no opaque blended score), and the cash-flow transmission channel.
4. **Forecast, valuation & thesis** — driver-based 5-year forecast with assumptions tied to annual-report evidence; **DCF for non-banks** (ICBP, AAPL) and **justified-PBV/dividend model for banks** (BBCA, JPM); bull/base/bear scenarios, sensitivity grid, reverse-DCF implied growth, verdict (under/fair/overvalued), target price and margin of safety vs current price.
5. **Stress-test & monitor** — red-flag engine (receivables vs sales, cash conversion, accounting/governance flags), peer benchmarking, and a quarterly KPI monitoring plan with explicit invalidation thresholds.

Plus: multi-asset **comps dashboard** (P/E, EV/EBITDA, PBV, margins, growth), **per-stock related news** (click any ticker — Yahoo news + official IDX announcements, deduped and tagged), market overview (IHSG, movers), consensus-vs-actuals when available, and one-click **Markdown report + Excel model** downloads. Reports are available in **English, Bahasa Indonesia, or bilingual**.

For US stocks, **Auto-download** saves official PDFs only — the SEC filing or the company's own published PDF, byte for byte. If no official PDF exists for a fiscal year, that file is left missing with a warning instead of an app-printed substitute.

## Quick start (end users)

```bash
# 1) Download the zip for your OS from GitHub Releases and unzip.
# 2) Run the app:
./idxresearch            # Windows: idxresearch.exe
#    → browser opens http://127.0.0.1:8787
# 3) Open Settings, paste your AI key (Gemini/OpenAI/Claude/OpenRouter/Ollama),
#    pick a model, Test connection. Keys are stored locally only (.env, gitignored).
```

The app works **without any AI key** too — all numbers are deterministic; the LLM only writes narrative from precomputed figures.

## Quick start (CLI)

```bash
idxresearch report AAPL --market US                      # SEC XBRL, no PDF needed
idxresearch report BBCA --pdf path/to/laporan-keuangan.pdf --annual-pdf path/to/annual-report.pdf
idxresearch report ICBP --pdf keuangan.pdf --lang id     # Bahasa report
idxresearch serve --port 8787                            # dashboard
idxresearch config set --provider gemini --key-env GEMINI_API_KEY
idxresearch config test
```

Outputs land in `outputs/` (`report_<TICKER>_<FY>_<lang>.md`, `model_<TICKER>_<FY>.xlsx`).

## Data sources (no registration / no token for MVP)

| Purpose | Source |
|---|---|
| US financials | SEC EDGAR XBRL (`data.sec.gov`, free, no key — declared User-Agent only) |
| Prices, multiples, estimates, news | Yahoo Finance (`.JK` tickers for IDX) |
| IDX ratio cross-check, announcements, index list | IDX public website endpoints (`idx.co.id/primary/...`) — best-effort, falls back to Yahoo |
| Optional IDX snapshot adapter | [Midori Research `idx` CLI](https://ihsg.midoriresearch.com/) (MIT) — used only if you install it |
| Cross-check links | [Teknikal.id](https://teknikal.id/stocks), [Google Finance](https://www.google.com/finance) |

Numbers are never averaged across sources; each figure records its provider and fetch time. PDF/statement extraction for IDX is done by the bundled Python worker (`python-worker/`, PyMuPDF + pdfplumber); US statements come from structured XBRL.

## Development

```bash
# Rust host
cargo build --release
# Python PDF worker (Python 3.10+)
cd python-worker && uv sync   # or: pip install PyMuPDF pdfplumber
IDX_PYTHON_WORKER=$PWD/worker.py cargo run -- serve
cargo test
```

Architecture: Rust binary (CLI + Axum web dashboard + SEC/Yahoo/IDX clients + ratios/DCF/ESG/report engines + SQLite cache) spawning a stateless Python PDF-extraction sidecar over stdio JSON. See `docs/architecture.md`.

## Configuration

Resolution order for keys: **Settings UI (session) → environment variable → `.env` file** (see `.env.example`). Supported LLM providers: Gemini, OpenAI, Anthropic (Claude), OpenRouter, Ollama/local, any OpenAI-compatible custom endpoint. Optional live-search keys: Tavily or Brave (Settings page).

## License

MIT (see `LICENSE`). Market data remains subject to each provider's terms; use for personal research.
