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

### Changed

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
