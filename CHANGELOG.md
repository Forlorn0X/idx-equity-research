# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/).

This file is maintained by hand; nothing generates it automatically. Add your
entry under `## [Unreleased]` in the same pull request as your change, using
the usual groups: `Added`, `Changed`, `Deprecated`, `Removed`, `Fixed`,
`Security`. Write for users: what changed, why it matters, and any migration
step.

## [Unreleased]

Security hotfix. No new features; no database migration is needed.

### Security

- **Per-run dashboard token.** Every run generates a random 64-character token. The
  startup URL (`/?token=...`) sets an `HttpOnly; SameSite=Strict` cookie and redirects to
  the clean address; non-GET requests and the export routes (`/report/`, `/report-pdf/`,
  `/model/`) require it as a cookie, `X-Idx-Token` header or hidden form field, even on
  loopback. With `--allow-network`, every request requires it.
- **Strict Host allow-list and mandatory origin checks.** Only loopback host names
  (`localhost`, `*.localhost`, `127.0.0.1`, `::1`) are accepted by default; a bare LAN IP
  is no longer treated as local. Writes require a matching `Origin` or `Referer` (scheme,
  host and port); `Origin: null`, cross-port and token-only requests are refused.
- **API key pinning.** OpenAI and OpenRouter are pinned to their vendor host; a custom
  endpoint must be approved once per `scheme://host:port` before a key is sent. Ollama
  never receives a key. AI and search clients refuse redirects.
- **Network exposure is opt-in.** Binding a non-loopback address is refused unless
  `--allow-network` is passed (with a warning: no TLS).
- **Uploads.** Streaming multipart parsing with the size cap and the `%PDF-` magic check
  enforced before anything is written to disk, and the hidden token field verified before
  the analysis starts.
- **Browser hardening.** Inline scripts and handlers are gone, so the Content-Security-
  Policy drops `'unsafe-inline'` from `script-src`. JSON bodies are capped at 1 MB;
  widget layouts are capped in depth, size and entries; logos, QA and report exports have
  rate and concurrency limits; logo cache is bounded.
- **Legacy data import** skips symbolic links and stops on directory cycles.
- **Saved keys** are written to `.env` in the data folder (or `IDXRESEARCH_ENV`) instead
  of the working directory, quoted and escaped; an old working-folder `.env` is still read.
- **Release build** pins `PyMuPDF<1.28` and `@tauri-apps/cli@2.13.1`; CI also checks the
  desktop shell still compiles.


First release since `v0.1.1`. It adds the changes below and the official-PDF-only
US downloader that was already on `main`.

### Added

- A same-origin guard on the local dashboard: it accepts only local host
  names or bare IP addresses, and it refuses a request that carries a foreign
  `Origin` or `Referer`. A web page open in the same browser can no longer
  post to `/settings/save`, `/upload` or the job routes.
- Hand-calculated unit tests for the DCF, the bank PBV valuation, the
  valuation verdict, the core ratios and the tax rate.
- `SECURITY.md`, an ADR template (`docs/adr/0000-template.md`) and a pull
  request template.
- A CI job for Windows, and a CI job that checks every local Markdown link.

### Changed

- `serve --host` prints an explicit warning when the address is not
  loopback, because the dashboard has no login.
- The declared minimum Rust version is now 1.98.1, the toolchain that CI
  tests. The README badge says the same.
- The CI worker step pins `PyMuPDF<1.28`, as the release does, and the Rust
  tests run with `--locked`.
- Release builds ship the Python PDF worker next to the executable, and tag
  releases are gated on the test suite.
- US Auto-download now downloads official PDFs only (SEC or company
  investor-relations PDFs, saved byte for byte) for financial statements,
  annual reports, and ESG reports. No migration step: restart the app and
  re-run Auto-download for a US ticker; previously downloaded app-printed
  PDFs are replaced on the next download.

### Fixed

- US financial PDFs are no longer rebuilt by printing SEC HTML fragments,
  which could clip wide tables and silently miss notes. When no official
  PDF exists for a fiscal year, the file is left missing with a warning
  instead of a substitute. Annual-report and ESG searches now try more
  official sources before giving up.
