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
