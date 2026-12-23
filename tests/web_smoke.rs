//! Router smoke tests: the Axum app must answer on a throwaway database
//! without any project setup, and it must refuse cross-site, tokenless and
//! malformed requests even on loopback.

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use idxresearch::config::Settings;
use idxresearch::db::Db;
use idxresearch::web::{app, state_with_token, AppState};
use tower::ServiceExt;

const TEST_TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const TEST_ORIGIN: &str = "http://127.0.0.1:8787";

/// Minimal [`AppState`] backed by a temporary SQLite file.
fn test_state(dir: &std::path::Path) -> Arc<AppState> {
    let db = Db::open_at(dir.join("test.db")).expect("open temp db");
    state_with_token(db, Settings::default(), TEST_TOKEN.to_string())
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
        .header("host", "127.0.0.1:8787")
        .body(Body::empty())
        .expect("build request");
    let response = tokio::time::timeout(Duration::from_secs(90), app(state).oneshot(request))
        .await
        .expect("GET / answered within 90s")
        .expect("router served GET /");
    assert_eq!(response.status(), StatusCode::OK);
}

/// One synthetic request to send through the router. `None` means the header
/// is absent; the body defaults to empty.
#[derive(Default)]
struct Case<'a> {
    method: &'a str,
    uri: &'a str,
    host: Option<&'a str>,
    origin: Option<&'a str>,
    referer: Option<&'a str>,
    token: Option<&'a str>,
    body: &'a str,
    content_type: Option<&'a str>,
    expected: Option<StatusCode>,
}

impl<'a> Case<'a> {
    fn new(method: &'a str, expected: Option<StatusCode>) -> Self {
        Case {
            method,
            uri: "/api/prefs/widgets",
            expected,
            ..Default::default()
        }
    }
    fn uri(mut self, uri: &'a str) -> Self {
        self.uri = uri;
        self
    }
    fn host(mut self, h: &'a str) -> Self {
        self.host = Some(h);
        self
    }
    fn origin(mut self, o: &'a str) -> Self {
        self.origin = Some(o);
        self
    }
    fn referer(mut self, r: &'a str) -> Self {
        self.referer = Some(r);
        self
    }
    fn token(mut self, t: &'a str) -> Self {
        self.token = Some(t);
        self
    }
    fn json(mut self, body: &'a str) -> Self {
        self.body = body;
        self.content_type = Some("application/json");
        self
    }
    fn build(&self) -> Request<Body> {
        let mut b = Request::builder().method(self.method).uri(self.uri);
        if let Some(h) = self.host {
            b = b.header("host", h);
        }
        if let Some(o) = self.origin {
            b = b.header("origin", o);
        }
        if let Some(r) = self.referer {
            b = b.header("referer", r);
        }
        if let Some(t) = self.token {
            b = b.header("x-idx-token", t);
        }
        if let Some(ct) = self.content_type {
            b = b.header("content-type", ct);
        }
        b.body(Body::from(self.body.to_string()))
            .expect("build request")
    }
}

async fn status_of(
    state: &Arc<AppState>,
    req: Request<Body>,
) -> (StatusCode, axum::http::HeaderMap) {
    let response = app(state.clone())
        .oneshot(req)
        .await
        .expect("router answered");
    (response.status(), response.headers().clone())
}

#[tokio::test]
async fn same_origin_guard_rejects_foreign_host_and_origin() {
    let dir = tempfile::tempdir().expect("temp dir");
    let state = test_state(dir.path());
    let ok = Some(StatusCode::OK);
    let no = Some(StatusCode::FORBIDDEN);
    // `None` passed to `.host()/.origin()` etc. is expressed by not calling
    // the setter at all.
    let cases: Vec<Case> = vec![
        // Loopback names are fine for safe GETs.
        Case::new("GET", ok).host("127.0.0.1:8787"),
        Case::new("GET", ok).host("localhost:8787"),
        Case::new("GET", ok).host("[::1]:8787"),
        Case::new("GET", ok)
            .host("127.0.0.1:8787")
            .origin("http://127.0.0.1:8787"),
        Case::new("GET", ok)
            .host("localhost:8787")
            .origin("http://localhost:8787"),
        // Cross-site reads and DNS rebinding are refused.
        Case::new("GET", no)
            .host("127.0.0.1:8787")
            .origin("https://evil.example"),
        Case::new("GET", no)
            .host("127.0.0.1:8787")
            .referer("https://evil.example/page"),
        Case::new("GET", no).host("evil.example:8787"),
        // A bare LAN address is not a local name, even though it may be this
        // machine's own interface address (DNS rebinding / network exposure).
        Case::new("GET", no).host("192.168.1.50:8799"),
        Case::new("GET", no).host("10.0.0.7:8787"),
        // No Host header at all is not a browser request.
        Case::new("GET", no),
        // Writes need BOTH a matching Origin/Referer and the per-run token.
        Case::new("POST", no).host("127.0.0.1:8787").json("{}"),
        Case::new("POST", no)
            .host("127.0.0.1:8787")
            .origin("null")
            .json("{}"),
        Case::new("POST", no)
            .host("127.0.0.1:8787")
            .origin("null")
            .token(TEST_TOKEN)
            .json("{}"),
        Case::new("POST", no)
            .host("127.0.0.1:8787")
            .origin("https://evil.example")
            .token(TEST_TOKEN)
            .json("{}"),
        Case::new("POST", no)
            .host("127.0.0.1:8787")
            .origin("http://127.0.0.1:9999")
            .token(TEST_TOKEN)
            .json("{}"),
        // Token alone is not enough without a same-origin source.
        Case::new("POST", no)
            .host("127.0.0.1:8787")
            .token(TEST_TOKEN)
            .json("{}"),
        // Same-origin alone is not enough without the per-run token.
        Case::new("POST", no)
            .host("127.0.0.1:8787")
            .origin(TEST_ORIGIN)
            .json("{}"),
        // Referer is accepted in place of Origin when it matches Host.
        Case::new("POST", ok)
            .host("127.0.0.1:8787")
            .referer("http://127.0.0.1:8787/settings")
            .token(TEST_TOKEN)
            .json(r#"{"hidden":[]}"#),
        // Matching Origin + header token is accepted.
        Case::new("POST", ok)
            .host("127.0.0.1:8787")
            .origin(TEST_ORIGIN)
            .token(TEST_TOKEN)
            .json(r#"{"hidden":[]}"#),
    ];
    for c in cases {
        let (status, _) = status_of(&state, c.build()).await;
        assert_eq!(
            Some(status),
            c.expected,
            "method={} host={:?} origin={:?} referer={:?} token={:?}",
            c.method,
            c.host,
            c.origin,
            c.referer,
            c.token
        );
    }
}

#[tokio::test]
async fn writes_with_same_origin_and_token_are_accepted() {
    let dir = tempfile::tempdir().expect("temp dir");
    let state = test_state(dir.path());
    // Header token.
    let req = Case::new("POST", None)
        .host("127.0.0.1:8787")
        .origin(TEST_ORIGIN)
        .token(TEST_TOKEN)
        .json(r#"{"hidden":["rsi"]}"#);
    let (status, _) = status_of(&state, req.build()).await;
    assert_eq!(status, StatusCode::OK);
    // Cookie token (what the browser carries after opening /?token=...).
    let req = Request::builder()
        .method("POST")
        .uri("/api/prefs/widgets")
        .header("host", "127.0.0.1:8787")
        .header("origin", TEST_ORIGIN)
        .header("cookie", format!("idx_token={TEST_TOKEN}"))
        .header("content-type", "application/json")
        .body(Body::from(r#"{"hidden":[]}"#))
        .expect("build request");
    let (status, _) = status_of(&state, req).await;
    assert_eq!(status, StatusCode::OK);
    // Wrong token is still refused.
    let req = Case::new("POST", None)
        .host("127.0.0.1:8787")
        .origin(TEST_ORIGIN)
        .token("not-the-token")
        .json(r#"{"hidden":[]}"#);
    let (status, _) = status_of(&state, req.build()).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn startup_token_is_traded_for_strict_cookie_and_clean_redirect() {
    let dir = tempfile::tempdir().expect("temp dir");
    let state = test_state(dir.path());
    let req = Request::builder()
        .uri(format!("/health?token={TEST_TOKEN}&x=1"))
        .header("host", "127.0.0.1:8787")
        .body(Body::empty())
        .expect("build request");
    let (status, headers) = status_of(&state, req).await;
    assert!(status.is_redirection(), "expected redirect, got {status}");
    let loc = headers
        .get("location")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert_eq!(
        loc, "/health?x=1",
        "token must be stripped from the redirect"
    );
    assert!(!loc.contains(TEST_TOKEN));
    let cookie = headers
        .get("set-cookie")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(
        cookie.contains(&format!("idx_token={TEST_TOKEN}")),
        "cookie: {cookie}"
    );
    assert!(cookie.contains("HttpOnly"), "cookie: {cookie}");
    assert!(cookie.contains("SameSite=Strict"), "cookie: {cookie}");

    // A wrong ?token= is not exchanged.
    let req = Request::builder()
        .uri("/health?token=wrong")
        .header("host", "127.0.0.1:8787")
        .body(Body::empty())
        .expect("build request");
    let (status, headers) = status_of(&state, req).await;
    assert_eq!(status, StatusCode::OK);
    assert!(headers.get("set-cookie").is_none());
}

#[tokio::test]
async fn exports_require_token_even_on_loopback() {
    let dir = tempfile::tempdir().expect("temp dir");
    let state = test_state(dir.path());
    for uri in ["/report/BBCA", "/report-pdf/BBCA", "/model/BBCA"] {
        let req = Case::new("GET", None).uri(uri).host("127.0.0.1:8787");
        let (status, _) = status_of(&state, req.build()).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{uri} without token");
    }
}

#[tokio::test]
async fn deep_or_oversized_widget_layout_is_a_400() {
    let dir = tempfile::tempdir().expect("temp dir");
    let state = test_state(dir.path());
    // Depth 5 nested array.
    let deep = r#"{"layout":[[[[[1]]]]]}"#;
    let req = Case::new("POST", None)
        .host("127.0.0.1:8787")
        .origin(TEST_ORIGIN)
        .token(TEST_TOKEN)
        .json(deep);
    let (status, _) = status_of(&state, req.build()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    // Serialized layout >= 4096 bytes.
    let big = format!(r#"{{"layout":{{"cols":"{}"}}}}"#, "a".repeat(4200));
    let req = Case::new("POST", None)
        .host("127.0.0.1:8787")
        .origin(TEST_ORIGIN)
        .token(TEST_TOKEN)
        .json(&big);
    let (status, _) = status_of(&state, req.build()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    // An over-cap body is rejected by the 1 MB limit, not buffered.
    let huge = format!(r#"{{"hidden":["{}"]}}"#, "x".repeat(1_100_000));
    let req = Case::new("POST", None)
        .host("127.0.0.1:8787")
        .origin(TEST_ORIGIN)
        .token(TEST_TOKEN)
        .json(&huge);
    let (status, _) = status_of(&state, req.build()).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn pages_are_served_without_inline_script_and_with_token_meta() {
    let dir = tempfile::tempdir().expect("temp dir");
    let state = test_state(dir.path());
    let req = Case::new("GET", None)
        .uri("/settings")
        .host("127.0.0.1:8787");
    let response = app(state.clone())
        .oneshot(req.build())
        .await
        .expect("router answered");
    let headers = response.headers().clone();
    let csp = headers
        .get("content-security-policy")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(csp.contains("script-src 'self'"), "csp: {csp}");
    assert!(
        !csp.contains("script-src 'self' 'unsafe-inline'"),
        "csp: {csp}"
    );
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("read body");
    let html = String::from_utf8_lossy(&body);
    assert!(
        html.contains("<meta name=\"idx-token\""),
        "token meta missing"
    );
    assert!(!html.contains("<script>"), "inline script present");
    assert!(!html.contains("onsubmit="), "inline handler present");
}

#[tokio::test]
async fn static_assets_resolve_with_their_content_types() {
    let dir = tempfile::tempdir().expect("temp dir");
    let state = test_state(dir.path());
    // The CSP forbids inline scripts, so every script the page references must
    // be served by name — the `/{file}` catch-all must not shadow them.
    let expected = [
        ("/app.js", "application/javascript"),
        ("/app-head.js", "application/javascript"),
        ("/app-comps.js", "application/javascript"),
        ("/app-settings.js", "application/javascript"),
        ("/nav.js", "application/javascript"),
        ("/halftone.js", "application/javascript"),
        ("/style.css", "text/css"),
        ("/page.css", "text/css"),
        ("/favicon.svg", "image/svg+xml"),
        ("/fonts/plex-mono-400.woff2", "font/woff2"),
        // Unknown file name falls through to 404, not the app bundle.
        ("/fonts/nope.woff2", "404"),
        ("/nope.js", "404"),
    ];
    for (uri, ct) in expected {
        let req = Case::new("GET", None).uri(uri).host("127.0.0.1:8787");
        let response = app(state.clone())
            .oneshot(req.build())
            .await
            .expect("router answered");
        let status = response.status();
        if ct == "404" {
            assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
            continue;
        }
        assert_eq!(status, StatusCode::OK, "{uri}");
        let got = response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        assert!(got.starts_with(ct), "{uri}: content-type {got}");
    }
}
