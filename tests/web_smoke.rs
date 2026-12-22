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
async fn serve_on_answers_on_the_bound_listener() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let dir = tempfile::tempdir().expect("temp dir");
    let state = test_state(dir.path());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind ephemeral port");
    let addr = listener.local_addr().expect("local addr");
    let server = tokio::spawn(idxresearch::web::serve_on(listener, state));

    let mut stream = tokio::net::TcpStream::connect(addr)
        .await
        .expect("connect to server");
    stream
        .write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .await
        .expect("write request");
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).await.expect("read response");
    let text = String::from_utf8_lossy(&buf);
    assert!(
        text.starts_with("HTTP/1.1 200"),
        "unexpected response: {text}"
    );

    server.abort();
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

#[tokio::test]
async fn same_origin_guard_rejects_foreign_host_and_origin() {
    let dir = tempfile::tempdir().expect("temp dir");
    let state = test_state(dir.path());
    let ask = |host: &'static str, origin: Option<&'static str>, referer: Option<&'static str>| {
        let mut b = Request::builder().uri("/health").header("host", host);
        if let Some(o) = origin {
            b = b.header("origin", o);
        }
        if let Some(r) = referer {
            b = b.header("referer", r);
        }
        b.body(Body::empty()).expect("build request")
    };
    let cases = [
        // (host, origin, referer, expected)
        ("127.0.0.1:8787", None, None, StatusCode::OK),
        ("localhost:8787", None, None, StatusCode::OK),
        (
            "127.0.0.1:8787",
            Some("http://127.0.0.1:8787"),
            None,
            StatusCode::OK,
        ),
        (
            "localhost:8787",
            Some("http://localhost:8787"),
            None,
            StatusCode::OK,
        ),
        (
            "127.0.0.1:8787",
            Some("https://evil.example"),
            None,
            StatusCode::FORBIDDEN,
        ),
        (
            "127.0.0.1:8787",
            None,
            Some("https://evil.example/page"),
            StatusCode::FORBIDDEN,
        ),
        // DNS rebinding: a public name that resolves to the loopback address.
        ("evil.example:8787", None, None, StatusCode::FORBIDDEN),
    ];
    for (host, origin, referer, expected) in cases {
        let response = app(state.clone())
            .oneshot(ask(host, origin, referer))
            .await
            .expect("router answered");
        assert_eq!(
            response.status(),
            expected,
            "host={host} origin={origin:?} referer={referer:?}"
        );
    }
}
