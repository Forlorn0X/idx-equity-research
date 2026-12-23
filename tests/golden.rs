//! Golden snapshots for the deterministic web routes, plus marker checks for
//! the stock page.
//!
//! `/stock/{ticker}` fans out to live quote, consensus, news, SEC and IDX
//! sources on every request (`src/web.rs` stock_page), so its HTML cannot be
//! byte-stable without an offline/provider seam. Those two tests therefore pin
//! the status code and stable markers against a fixture DB instead of a full
//! snapshot; everything here that can be exact, is.

use std::sync::Arc;
use std::time::Duration;

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use idxresearch::config::Settings;
use idxresearch::db::Db;
use idxresearch::models::{FinancialStatement, Market};
use idxresearch::web::{app, state_with_token, AppState};
use tower::ServiceExt;

/// [`AppState`] on a throwaway SQLite file, seeded with statements and filing
/// sections for AAPL and BBCA.
fn fixture_state(dir: &std::path::Path) -> Arc<AppState> {
    let db = Db::open_at(dir.join("golden.db")).expect("open fixture db");
    for (fy, revenue) in [(2022i64, 394_328e6), (2023, 383_285e6), (2024, 391_035e6)] {
        db.upsert_statement(&FinancialStatement {
            ticker: "AAPL".into(),
            company_name: "Apple Inc.".into(),
            market: Market::Us,
            period_end: format!("{fy}-09-30"),
            fiscal_year: fy,
            currency: "USD".into(),
            source: "fixture".into(),
            revenue: Some(revenue),
            net_income: Some(revenue * 0.25),
            ..Default::default()
        })
        .expect("seed AAPL statement");
    }
    for (fy, revenue) in [(2022i64, 88_000e9), (2023, 95_000e9), (2024, 101_000e9)] {
        db.upsert_statement(&FinancialStatement {
            ticker: "BBCA".into(),
            company_name: "Bank Central Asia".into(),
            market: Market::Idx,
            period_end: format!("{fy}-12-31"),
            fiscal_year: fy,
            currency: "IDR".into(),
            source: "fixture".into(),
            is_bank: true,
            revenue: Some(revenue),
            net_income: Some(revenue * 0.35),
            ..Default::default()
        })
        .expect("seed BBCA statement");
    }
    db.upsert_section("AAPL", Market::Us, "mda", "Seeded MD&A text.")
        .expect("seed AAPL MD&A");
    db.upsert_section("BBCA", Market::Idx, "mda", "Seeded MD&A text.")
        .expect("seed BBCA MD&A");

    state_with_token(db, Settings::default(), TEST_TOKEN.to_string())
}

/// Fixed per-run token for the golden fixtures (a real server generates a
/// fresh random one at startup).
const TEST_TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const TEST_ORIGIN: &str = "http://127.0.0.1:8787";

async fn send(state: &Arc<AppState>, request: Request<Body>) -> (StatusCode, String) {
    let response = app(state.clone())
        .oneshot(request)
        .await
        .expect("router served request");
    let status = response.status();
    let bytes = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("read response body");
    let body = String::from_utf8(bytes.to_vec()).expect("utf-8 response body");
    (status, body)
}

async fn get(state: &Arc<AppState>, uri: &str) -> (StatusCode, String) {
    let request = Request::builder()
        .uri(uri)
        .header("host", "127.0.0.1:8787")
        .body(Body::empty())
        .expect("build GET request");
    send(state, request).await
}

async fn get_bounded(state: &Arc<AppState>, uri: &str, secs: u64) -> (StatusCode, String) {
    tokio::time::timeout(Duration::from_secs(secs), get(state, uri))
        .await
        .expect("request answered in time")
}

async fn post_json(state: &Arc<AppState>, uri: &str, body: &str) -> (StatusCode, String) {
    let request = Request::builder()
        .method("POST")
        .uri(uri)
        .header("host", "127.0.0.1:8787")
        .header("origin", TEST_ORIGIN)
        .header("x-idx-token", TEST_TOKEN)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .expect("build POST request");
    send(state, request).await
}

const HEALTH_JSON: &str = r#"{"ok":true,"service":"idxresearch"}"#;
const WIDGETS_EMPTY_JSON: &str = r#"{"hidden":[],"layout":null,"ok":true}"#;
const NOTES_BBCA_JSON: &str = r#"{"market":"IDX","note":{"target_buy":null,"thesis":"","updated_at":""},"ok":true,"ticker":"BBCA"}"#;

#[tokio::test]
async fn health_json_golden() {
    let dir = tempfile::tempdir().expect("temp dir");
    let state = fixture_state(dir.path());
    let (status, body) = get(&state, "/health").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, HEALTH_JSON);
}

#[tokio::test]
async fn widgets_json_golden_on_empty_db() {
    let dir = tempfile::tempdir().expect("temp dir");
    let state = fixture_state(dir.path());
    let (status, body) = get(&state, "/api/prefs/widgets").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, WIDGETS_EMPTY_JSON);
}

#[tokio::test]
async fn widgets_json_golden_roundtrip_sorts_and_dedups() {
    let dir = tempfile::tempdir().expect("temp dir");
    let state = fixture_state(dir.path());
    let (status, body) = post_json(
        &state,
        "/api/prefs/widgets",
        r#"{"hidden":["rsi","peers","rsi"],"layout":{"cols":2}}"#,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        r#"{"hidden":["peers","rsi"],"layout":{"cols":2},"ok":true}"#
    );
    let (status, body) = get(&state, "/api/prefs/widgets").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        r#"{"hidden":["peers","rsi"],"layout":{"cols":2},"ok":true}"#
    );
}

#[tokio::test]
async fn notes_json_golden_for_unknown_ticker() {
    let dir = tempfile::tempdir().expect("temp dir");
    let state = fixture_state(dir.path());
    let (status, body) = get(&state, "/api/notes/BBCA?market=IDX").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, NOTES_BBCA_JSON);
}

#[tokio::test]
async fn missing_job_is_404_with_empty_body() {
    let dir = tempfile::tempdir().expect("temp dir");
    let state = fixture_state(dir.path());
    let (status, body) = get(&state, "/job/does-not-exist/status").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(body.is_empty(), "404 body should be empty, got {body:?}");
}

#[tokio::test]
async fn stock_page_renders_aapl_from_fixture_db() {
    let dir = tempfile::tempdir().expect("temp dir");
    let state = fixture_state(dir.path());
    let (status, html) = get_bounded(&state, "/stock/AAPL?market=US&lang=en", 120).await;
    assert_eq!(status, StatusCode::OK);
    assert!(html.contains("<html"), "not an HTML page");
    assert!(html.contains("AAPL"), "ticker missing from page");
    assert!(html.contains("Apple"), "company name missing from page");
}

#[tokio::test]
async fn stock_page_renders_bbca_from_fixture_db() {
    let dir = tempfile::tempdir().expect("temp dir");
    let state = fixture_state(dir.path());
    let (status, html) = get_bounded(&state, "/stock/BBCA?market=IDX&lang=en", 120).await;
    assert_eq!(status, StatusCode::OK);
    assert!(html.contains("<html"), "not an HTML page");
    assert!(html.contains("BBCA"), "ticker missing from page");
    assert!(
        html.contains("Bank Central Asia"),
        "company name missing from page"
    );
}
