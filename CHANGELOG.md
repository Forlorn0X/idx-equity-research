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

## [0.2.0] - 2026-12-22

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
