//! Router smoke tests: the Axum app must answer on a throwaway database
//! without any project setup.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use idxresearch::config::Settings;
use idxresearch::db::Db;
use idxresearch::web::{app, AppState};
use tower::ServiceExt;

/// Minimal [`AppState`] backed by a temporary SQLite file.
fn test_state(dir: &std::path::Path) -> Arc<AppState> {
    let db = Db::open_at(dir.join("test.db")).expect("open temp db");
    Arc::new(AppState {
        db,
        settings: RwLock::new(Settings::default()),
        jobs: Mutex::new(HashMap::new()),
    })
}

#[tokio::test]
async fn get_home_returns_200_on_temp_db() {
    let dir = tempfile::tempdir().expect("temp dir");
    let state = test_state(dir.path());
    // `/` renders quote widgets, so it may call the network; bound the test
    // instead of hanging forever when a host is unreachable.
    let request = Request::builder()
        .uri("/")
        .body(Body::empty())
        .expect("build request");
    let response = tokio::time::timeout(Duration::from_secs(90), app(state).oneshot(request))
        .await
        .expect("GET / answered within 90s")
        .expect("router served GET /");
    assert_eq!(response.status(), StatusCode::OK);
}
