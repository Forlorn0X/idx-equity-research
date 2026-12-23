# IDX Equity Research

Free, local-first equity research for Indonesian (IDX) and US stocks: filings in, a checked financial model, a valuation and a report out.

[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
![Rust 1.98.1+](https://img.shields.io/badge/Rust-1.98.1%2B-orange.svg)
![Python 3.10+](https://img.shields.io/badge/Python-3.10%2B-3776AB.svg)

**Local-first equity research for Indonesian (IDX) and US stocks: turn company filings into a
financial model you can inspect, a valuation you can challenge, and a report you can keep.**

No account, no hosted service. Download a release zip from GitHub Releases, unzip it, run
`idxresearch`, and your browser opens the dashboard.

> Research aid only, **not investment advice**. Market data may be delayed. Always verify figures
> against primary filings (IDX / SEC EDGAR).

## What is this?

IDX Equity Research is a research workbench that runs on your own computer. It takes company
filings and market data and turns them into a structured view of a business: what it earns, how
much cash it generates, what management claims, and what could go wrong. From there it builds a
forecast and valuation model, then exports a written report and an Excel workbook. It covers
Indonesian stocks listed on the IDX and US stocks, and it works with or without an AI key.

## Who is it for?

- **Independent investors** who want to understand a company's numbers before deciding whether it
  deserves a place in their portfolio, without paying for a professional terminal.
- **Equity analysts and finance students** who want a repeatable first pass over statements, annual
  reports and sustainability disclosures, with every figure traceable to its source.
- **Bank and dividend investors** who care about return on equity, book value and capital
  structure: banks get their own branch of the model instead of a one-size-fits-all DCF.
- **People who cover both markets**, for example comparing Indonesian banks such as BBCA and BBRI
  with US names such as AAPL or JPM inside the same app.
- **Developers and tinkerers** who prefer a small local tool they can read, run and extend under
  the MIT license: a Rust host plus a Python PDF worker.

## Why it is useful

| The problem | What the app does about it |
|---|---|
| Filings are long, and the numbers you need are buried in tables and footnotes. | Rebuilds a clean historical baseline from audited statements: revenue, margins, capex, working capital, debt and free cash flow, plus ROE, ROIC, leverage, liquidity, interest coverage and cash conversion. |
| Management's story may not match the accounts. | Reads the MD&A and risk/governance sections, then checks each quantified management claim against the reported figures: verified, contradicted or unverified. |
| ESG ratings often hide the detail behind one blended score. | Stress-tests sector-material issues with evidence snippets and per-issue traffic lights, and shows how each issue could reach cash flow. There is no opaque blended score. |
| Building a valuation model from scratch takes time and is easy to get wrong. | Builds a driver-based five-year forecast and values the company with a DCF (non-banks) or a justified-PBV/dividend model (banks), including bull/base/bear cases, a sensitivity grid and reverse-DCF implied growth. |
| Warning signs are easy to miss in the detail. | Flags red flags (receivables versus sales, cash conversion, accounting and governance) and benchmarks the company against peers. |
| A one-off analysis goes stale quickly. | Produces a quarterly KPI monitoring plan with explicit invalidation thresholds, plus a Markdown report and an Excel model you can keep. |
| A terminal subscription or a research cloud is a big ask. | Runs locally on `127.0.0.1` with your own data and keys, and works with no AI key at all. The numbers are deterministic; AI only writes narrative from those figures. |
| Downloaded PDFs can turn out to be incomplete stand-ins. | US Auto-download saves official SEC or company PDFs byte for byte. If a fiscal year has no official PDF, the app warns you instead of printing a substitute. |

## Demo

![IDX Equity Research demo: launching the app, browsing a stock workspace and exporting a report](docs/demo/idxresearch-demo.gif)

- [Watch the 60-second demo (MP4)](docs/demo/idxresearch-demo.mp4)
- [Poster frame (PNG)](docs/demo/poster.png)

The recording is made from a build of `main`, driving the real app with no AI key. Every frame is the running app; market data is live and will differ on your machine.

## Screenshots

| Market overview | Stock workspace |
|---|---|
| ![Market overview](docs/screenshots/market-overview.png) | ![Stock workspace](docs/screenshots/stock-workspace.png) |
| IHSG chart, market breadth, movers and watchlist. | One company in depth: price chart, ratios, research layers, filings and news. |

| Comps dashboard |
|---|
| ![Comps dashboard](docs/screenshots/comps-dashboard.png) |
| Compare companies side by side and export the table as CSV. |

The screenshots come from the running app and show live market data captured on 16 December 2026.
The numbers will be different when you run it.

## How the three-layer workflow works

The order is enforced, so a model or an AI narrative never gets ahead of the financial baseline.

```mermaid
flowchart TD
    A["Filings and market data"] --> B["1. Financial baseline"]
    B --> C["2. Annual report context"]
    C --> D["3. ESG stress test"]
    D --> E["4. Forecast, valuation and thesis"]
    E --> F["5. Stress-test and monitor"]
```

1. **Financial baseline.** Audited statements (balance sheet, income statement, cash flow,
   changes in equity) are reconstructed into a clean historical model: revenue, margins, capex,
   working capital, debt and free cash flow, plus ROE, ROIC, leverage, liquidity, interest
   coverage and cash conversion. One-off normalization candidates are flagged for your
   confirmation.
2. **Annual report context.** MD&A and risk/governance sections are extracted, and each
   quantified management claim is checked against the Layer-1 numbers: `verified`,
   `contradicted` or `unverified`.
3. **Sustainability / ESG stress test.** Sector-material issues (carbon costs, palm-oil sourcing,
   financed emissions, labour and governance, among others) are presented with evidence
   snippets, per-issue traffic lights and the cash-flow transmission channel.
4. **Forecast, valuation and thesis.** A driver-based five-year forecast with assumptions tied to
   annual-report evidence. **DCF for non-banks** (for example ICBP or AAPL) and a
   **justified-PBV/dividend model for banks** (for example BBCA or JPM). Includes bull/base/bear
   scenarios, a sensitivity grid, reverse-DCF implied growth, a verdict (under, fair or
   overvalued), a target price and margin of safety against the current price.
5. **Stress-test and monitor.** A red-flag engine checks receivables against sales, cash
   conversion, and accounting or governance signals. Peer benchmarking puts the company next to
   its sector, and a quarterly KPI monitoring plan gives explicit invalidation thresholds, so you
   know what would change the thesis.

## Features

### Research and valuation

- **Three-layer analysis in a fixed order**: audited statements first, then management's
  explanation, then ESG, then forecast and valuation.
- **Valuation that fits the business**: DCF for non-banks, justified-PBV/dividend model for banks,
  with a driver-based five-year forecast.
- **Scenarios and sensitivity**: bull/base/bear cases, a sensitivity grid, reverse-DCF implied
  growth, target price and margin of safety.
- **Risk work**: red-flag engine, peer benchmarking and a quarterly KPI monitoring plan with
  invalidation thresholds.

### One workspace per stock

- Interactive **price chart** with candlestick and line views, several time ranges, a moving
  average, index comparison and your target-buy marker.
- **Financials and ratios** by fiscal year, an interactive valuation sandbox, and a research-layer
  checklist covering the three layers.
- **Watchlist** for the tickers you follow, with quick switching between companies.

### Market and comparison

- **Market overview** with the IHSG chart, market breadth, movers and your watchlist.
- **Comps dashboard**: compare up to 12 stocks on P/E, EV/EBITDA, PBV, dividend yield, ROE, net
  margin and revenue growth, with sortable columns, one-click starter packs (for example IDX Big
  4 Banks or US AI & Semis) and CSV export.
- **Per-stock news**: click any ticker for related Yahoo Finance news plus official IDX
  announcements, deduplicated and tagged, with relevance scores.
- **Consensus versus actuals** when estimates are available.

### Filings and data

- **US Auto-download saves official PDFs only.** Financial statements, annual reports and ESG
  reports come from SEC EDGAR or the company's investor-relations site, saved byte for byte as
  the full official document. If no official PDF exists for a fiscal year, that year is left
  missing with a warning. The app never prints a substitute and labels it official.
- **IDX filings**: Auto-download loads annual statements from Yahoo Finance, with IDX disclosures
  as fallback, then analyzes them. You can also add your own financial statement, annual report
  and sustainability report PDFs.
- **Traceable numbers**: every figure records its provider and fetch time, and numbers are never
  averaged across sources.

### Reports and language

- One-click **Markdown report and Excel model** downloads from the dashboard, and the same
  outputs from the CLI.
- Reports in **English, Bahasa Indonesia or bilingual**.
- Files you keep on disk, not locked inside an account.

### Local-first and AI

- **Works without an AI key.** All numbers are computed by deterministic code. With a key, the AI
  assistant writes narrative and answers questions from precomputed figures only.
- **Bring your own key (BYOK)**: Gemini, OpenAI, Anthropic (Claude), OpenRouter, Ollama/local or
  any OpenAI-compatible endpoint. Optional live search uses Tavily or Brave.
- **No account, no hosted service.** See [Privacy and local-first](#privacy-and-local-first).

## Quick start (end users)

```bash
# 1) Download the release zip for your OS from GitHub Releases and unzip it.
# 2) Run the app:
./idxresearch            # Windows: idxresearch.exe
#    -> your browser opens http://127.0.0.1:8787/?token=... (the per-run token is traded for a cookie)
# 3) Optional: open Settings, paste your AI key, pick a model and Test connection.
```

- **No AI key is required.** Without one the app runs in deterministic mode; the AI only writes
  narrative from precomputed figures.
- **Keys stay local.** Settings keeps a key for the session, or saves it to `.env` in your data
  folder when you ask it to remember. Known providers are pinned to their own host; a custom
  endpoint must be approved once before it ever sees your key (see [SECURITY.md](SECURITY.md)).
- **Different port or no browser?** `idxresearch serve --port 8787 --no-open` starts the dashboard
  without opening a tab and prints the tokenised URL to open.
- **Token required for writes and exports.** The dashboard has no login; every run makes a random
  token. The startup URL hands it to your browser once (cookie + clean redirect), and pages fetch it
  from a `meta` tag for uploads, saves and downloads. A plain `http://127.0.0.1:8787/` bookmark can
  read pages, but writes and exports need the URL printed at startup.
- **Network access is opt-in.** Binding anything other than loopback is refused unless you pass
  `--allow-network`; in that mode every request needs the token, and TLS is not provided.

> **Release note:** release zips are cut from version tags. The latest release, `v0.2.0`, includes
> the official-PDF-only US downloader and the review fixes. See
> [CHANGELOG.md](CHANGELOG.md) for what changed.

## Quick start (CLI)

```bash
idxresearch report AAPL --market US                      # SEC XBRL, no PDF needed
idxresearch report BBCA --pdf path/to/laporan-keuangan.pdf --annual-pdf path/to/annual-report.pdf
idxresearch report ICBP --pdf keuangan.pdf --lang id     # Bahasa report
idxresearch serve --port 8787                            # dashboard
idxresearch config set --provider gemini --key-env GEMINI_API_KEY
idxresearch config test
```

`--lang` accepts `en`, `id` or `bilingual` (default: `bilingual`). The CLI writes
`report_<TICKER>_<FY>_<lang>.md` and `model_<TICKER>_<FY>.xlsx` to `outputs/`; pass `--out-dir` to
put them somewhere else. Exports from the dashboard arrive as browser downloads; the Excel model
is also written to `outputs/` inside your app data folder (see the FAQ below).

## Data sources

| Purpose | Source |
|---|---|
| US financials | SEC EDGAR XBRL (`data.sec.gov`, free, no key, declared User-Agent only) |
| US filings (PDF) | SEC EDGAR and company investor-relations sites, through Auto-download. Official PDFs only. |
| Prices, multiples, estimates, news | Yahoo Finance (`.JK` tickers for IDX) |
| IDX ratio cross-check, announcements, index list | IDX public website endpoints (`idx.co.id/primary/...`), best-effort, falls back to Yahoo |
| Optional IDX snapshot adapter | [Midori Research `idx` CLI](https://ihsg.midoriresearch.com/) (MIT), used only if you install it |
| Cross-check links | [Teknikal.id](https://teknikal.id/stocks), [Google Finance](https://www.google.com/finance) |
| AI narrative (optional) | Your chosen provider: Gemini, OpenAI, Anthropic (Claude), OpenRouter, Ollama/local or a custom OpenAI-compatible endpoint |
| Live search (optional) | Tavily or Brave, if you add a key |

Numbers are never averaged across sources; each figure records its provider and fetch time. For
IDX, PDF and statement extraction is done by the bundled Python worker (`python-worker/`, using
PyMuPDF and pdfplumber). US statements come from structured XBRL.

## Privacy and local-first

- **Your machine is the server.** The dashboard binds to `127.0.0.1` by default and opens
  `http://127.0.0.1:8787/?token=...`. There is no account, no login and no hosted IDX Equity
  Research service; a per-run token plus strict Host/Origin checks keep other web pages from using
  the local server.
- **Your data stays on disk.** The SQLite database, uploads, caches, downloaded PDFs and generated
  outputs live in your app data folder. The FAQ lists the exact locations.
- **Your keys stay yours.** BYOK keys live in the current Settings session, an environment
  variable, or `.env` in your data folder. `.env`, `data/`, `outputs/` and downloaded PDFs are
  gitignored.
- **What leaves your machine:** requests to the public data sources in the table above (Yahoo
  Finance, SEC EDGAR, IDX, and any cross-check links you click), plus optional calls to the AI or
  search provider whose key you configured. With no key, there are no AI or search calls.

## Configuration

Keys resolve in this order: **Settings UI (current session) -> environment variable -> `.env`
file** (in the data folder; `IDXRESEARCH_ENV` overrides the path, and a `.env` in the working
folder is still read as a one-time fallback). Supported LLM providers: Gemini, OpenAI, Anthropic (Claude), OpenRouter, Ollama/local, and
any OpenAI-compatible custom endpoint. Optional live-search keys: Tavily or Brave (on the Settings
page).

See [`.env.example`](.env.example) for optional overrides such as `SEC_USER_AGENT`,
`IDX_PYTHON_WORKER`, `IDXRESEARCH_DATA_DIR` and `IDXRESEARCH_ENV`.

## Development

```bash
# Rust host
cargo build --release

# Python PDF worker (Python 3.10+)
cd python-worker && uv sync    # or: pip install PyMuPDF pdfplumber
cd ..

# Run the dashboard from the repo root, pointing it at the worker
IDX_PYTHON_WORKER=$PWD/python-worker/worker.py cargo run -- serve
# PowerShell: $env:IDX_PYTHON_WORKER="$PWD/python-worker/worker.py"; cargo run -- serve

cargo test                     # Rust tests
python tests/test_worker.py    # Python worker tests (needs PyMuPDF and pdfplumber)
```

**Architecture:** a Rust binary (CLI + Axum web dashboard + SEC/Yahoo/IDX clients + ratios, DCF,
ESG and report engines + SQLite cache) spawns a stateless Python PDF-extraction sidecar over stdio
JSON. See [docs/architecture.md](docs/architecture.md) and the
[database migration and backup guide](docs/migrations.md).

**Design rules:** deterministic math, AI for language only. Ratios, DCF and scenarios are pure
Rust and unit-tested; AI narrative is generated only from precomputed figures and can be turned
off. One analysis object feeds both the Markdown report and the dashboard, so numbers cannot
diverge between outputs.

**Checks and releases:** CI runs formatting, clippy, Rust tests, the Python worker tests, a
dependency check and a secret scan. Tagged releases are built by
`.github/workflows/release.yml`. See [CONTRIBUTING.md](CONTRIBUTING.md) for the contribution
workflow and [CHANGELOG.md](CHANGELOG.md) for notable changes.

## FAQ

### Do I need an AI key?

No. All ratios, forecasts and valuations are computed without one, and the app runs in
deterministic mode. If you add a key for Gemini, OpenAI, Claude (Anthropic), OpenRouter or a local
Ollama/custom endpoint, the AI assistant writes narrative and answers questions from the
precomputed figures. It is not used to calculate the numbers.

### Where is my data stored?

Your data stays on your machine. The app chooses its data folder in this order:

1. `IDXRESEARCH_DATA_DIR`, if you set it.
2. Your platform's app-data folder:
   `%LOCALAPPDATA%\idxresearch` on Windows, `~/Library/Application Support/idxresearch` on macOS,
   and `~/.local/share/idxresearch` on Linux (or `$XDG_DATA_HOME/idxresearch` if that variable is
   set).
3. `data/` in the working directory, as a fallback for plain development runs.

Inside that folder you will find `idxresearch.db` (the SQLite database), plus `uploads/`, `cache/`,
`raw/` for downloaded filings, `outputs/`, and `.env` when you choose Remember. API keys live in
that `.env` or only for the current session. Nothing is sent to an IDX Equity Research server: the app talks
directly to the public data sources listed above and, only if you configure a key, to the AI or
search provider you chose.

### Does the app trade for me?

No. There is no brokerage connection and no way to place orders. It is a research and monitoring
tool: you read the analysis, challenge the assumptions and decide what to do yourself. It is not
investment advice.

### Are the downloaded PDFs official?

For US stocks on `main`, yes. Auto-download saves official PDFs byte for byte from SEC EDGAR or
the company's investor-relations site, for financial statements, annual reports and ESG reports.
The full official filing is saved as-is. If no official PDF exists for a fiscal year, the app
leaves that year missing and shows a warning rather than printing a substitute. This behaviour is
in the latest release, `v0.2.0`.

For IDX stocks, Auto-download loads annual statements from Yahoo Finance with IDX disclosures as
fallback. You can also upload your own financial statement, annual report and sustainability
report PDFs.

### Which operating systems are supported?

Published releases provide `idxresearch-windows-x64.zip` and `idxresearch-linux-x64.zip`
(`v0.2.0`). The release workflow also targets Intel macOS (`x86_64-apple-darwin`), but there is no
macOS zip in the published releases yet; macOS users can build from source. Building from source
needs Rust 1.98.1 or newer (the version pinned in `rust-toolchain.toml`) and Python 3.10 or newer for the PDF worker.

## Disclaimer

IDX Equity Research is a research aid, not investment advice, a recommendation, or a solicitation
to buy or sell any security. Market data may be delayed, estimates may be wrong, and valuation
output depends on assumptions you choose. Always verify figures against primary filings (IDX / SEC
EDGAR), and speak to a licensed professional if you need personal financial advice. Market data
remains subject to each provider's terms.

## License and credits

MIT (see [LICENSE](LICENSE)). Market data remains subject to each provider's terms; use for
personal research.

Built with Rust, Axum, SQLite, Python, PyMuPDF, pdfplumber and other open-source tools. Data comes
from SEC EDGAR, Yahoo Finance and IDX public endpoints. The optional IDX snapshot adapter uses the
[Midori Research `idx` CLI](https://ihsg.midoriresearch.com/) (MIT) only if you install it.
Cross-check links point to [Teknikal.id](https://teknikal.id/stocks) and
[Google Finance](https://www.google.com/finance). Contributions are welcome; see
[CONTRIBUTING.md](CONTRIBUTING.md).
