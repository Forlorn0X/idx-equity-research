# Contributing

Thanks for helping improve IDX Equity Research. It is a small local-first
project: a Rust host (CLI + Axum dashboard) and a Python PDF-extraction worker
sidecar.

## Prerequisites

- **Rust 1.82+** (`rust-version` in `Cargo.toml`).
- **Python 3.10+** for the PDF worker.
- **[uv](https://docs.astral.sh/uv/)** (recommended) or plain `pip`.
- No AI key is needed to build or test. Keys are only for live LLM calls, and
  they live in `.env` (gitignored) or the Settings page.

## Build and run

```bash
# Rust host
cargo build --release
cargo run -- serve            # dashboard on http://127.0.0.1:8787
cargo run -- report AAPL --market US

# Python PDF worker (needed for IDX PDF extraction)
cd python-worker && uv sync   # uv.lock is committed; or: pip install PyMuPDF pdfplumber
```

When running `serve` from the repo root, point the host at the worker:

```bash
# bash
IDX_PYTHON_WORKER=$PWD/python-worker/worker.py cargo run -- serve
# PowerShell
$env:IDX_PYTHON_WORKER="$PWD/python-worker/worker.py"; cargo run -- serve
```

## Tests

```bash
cargo test                     # Rust unit + integration tests
python tests/test_worker.py    # Python worker tests (needs PyMuPDF and pdfplumber)
```

The worker tests run from the repo root. Install the worker dependencies first
(`cd python-worker && uv sync`, or `pip install PyMuPDF pdfplumber`).

## CI gates

Every push to `main` and every pull request runs `.github/workflows/ci.yml`.
A change is mergeable only when all of it is green:

| Job | Gate |
|---|---|
| `rust` | `cargo fmt --check` |
| `rust` | `cargo clippy -- -D warnings` |
| `rust` | `cargo test` |
| `python-worker` | `pip install PyMuPDF pdfplumber` then `python tests/test_worker.py` |
| `secret-scan` | gitleaks, so no API keys or tokens in commits |

Run the same commands locally before pushing. For Rust style, plain
`cargo fmt` fixes most `fmt --check` failures; for clippy, fix the warning
rather than adding `#[allow(...)]` unless the lint is genuinely wrong here.

Release builds are produced by `.github/workflows/release.yml` on a tag.

## Pull requests

- Keep each PR focused on one change; the team reviews in slices.
- Add an entry under `## [Unreleased]` in `CHANGELOG.md` for anything a user
  would notice (features, behavior changes, fixes, migration steps).
- Update the docs you touched: `README.md` for user-facing behavior,
  `docs/architecture.md` for structure, and an ADR for bigger decisions.
- Never commit `.env`, keys, `data/`, `outputs/`, or downloaded PDFs
  (`*.pdf` is ignored except `tests/fixtures/*.pdf`).
- Use the SEC-style User-Agent env var (`SEC_USER_AGENT`) when testing live
  EDGAR calls; be polite with rate limits on Yahoo and IDX endpoints.

## License

By contributing you agree that your work is licensed under the MIT license
(see `LICENSE`).
