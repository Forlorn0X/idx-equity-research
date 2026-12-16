//! idxresearch library target.
//!
//! All application modules live here so integration tests can use the crate
//! as a library; `src/main.rs` is only the CLI entry point.

#![allow(clippy::type_complexity)]
#![allow(clippy::too_many_arguments)]
#![allow(clippy::field_reassign_with_default)]

pub mod analysis;
pub mod config;
pub mod db;
pub mod esg;
pub mod excel;
pub mod http_retry;
pub mod idx;
pub mod jobs;
pub mod llm;
pub mod models;
pub mod narrative;
pub mod paths;
pub mod pdf_worker;
pub mod ratios;
pub mod sec;
pub mod stockanalysis;
pub mod tickers;
pub mod valuation;
pub mod web;
pub mod yahoo;
