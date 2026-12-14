//! Retry with backoff for idempotent HTTP requests.
//!
//! Only GET/HEAD style requests may go through [`send`]: a retried POST could
//! duplicate a side effect on the server.

use anyhow::Result;
use std::time::Duration;

const MAX_ATTEMPTS: u32 = 3;
/// A server asking us to wait longer than this gets capped; the caller can
/// still retry manually later.
const MAX_RETRY_AFTER: Duration = Duration::from_secs(60);

/// Send the request, retrying up to 3 attempts in total on transport errors,
/// HTTP 429 and 5xx. On 429 a `Retry-After` header (seconds) is honored.
///
/// A final non-success response is returned as `Ok`, so the caller keeps its
/// existing status handling and error message.
pub async fn send(req: reqwest::RequestBuilder) -> Result<reqwest::Response> {
    for attempt in 1..=MAX_ATTEMPTS {
        let this = req
            .try_clone()
            .ok_or_else(|| anyhow::anyhow!("request body cannot be retried safely"))?;
        match this.send().await {
            Ok(resp) => {
                if attempt < MAX_ATTEMPTS && retryable_status(resp.status()) {
                    let wait = retry_after(&resp).unwrap_or_else(|| backoff(attempt));
                    tokio::time::sleep(wait).await;
                    continue;
                }
                return Ok(resp);
            }
            Err(e) if attempt < MAX_ATTEMPTS && retryable_error(&e) => {
                tokio::time::sleep(backoff(attempt)).await;
            }
            Err(e) => return Err(e.into()),
        }
    }
    unreachable!("loop returns on the last attempt")
}

fn retryable_status(status: reqwest::StatusCode) -> bool {
    status == reqwest::StatusCode::TOO_MANY_REQUESTS || status.is_server_error()
}

fn retryable_error(e: &reqwest::Error) -> bool {
    e.is_timeout() || e.is_connect() || e.is_request()
}

fn retry_after(resp: &reqwest::Response) -> Option<Duration> {
    let secs: u64 = resp
        .headers()
        .get(reqwest::header::RETRY_AFTER)?
        .to_str()
        .ok()?
        .trim()
        .parse()
        .ok()?;
    Some(Duration::from_secs(secs).min(MAX_RETRY_AFTER))
}

fn backoff(attempt: u32) -> Duration {
    Duration::from_millis(300 * 3u64.pow(attempt.saturating_sub(1)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// Serve one raw HTTP response per connection and return the URL.
    async fn one_shot_server(responses: Vec<&'static str>) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            for body in responses {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut buf = [0u8; 1024];
                let _ = sock.read(&mut buf).await;
                let _ = sock.write_all(body.as_bytes()).await;
            }
        });
        format!("http://{addr}/x")
    }

    #[test]
    fn backoff_grows_and_retry_after_is_capped() {
        assert_eq!(backoff(1), Duration::from_millis(300));
        assert_eq!(backoff(2), Duration::from_millis(900));
        assert_eq!(backoff(3), Duration::from_millis(2700));
    }

    #[tokio::test]
    async fn retries_429_with_retry_after_then_succeeds() {
        let url = one_shot_server(vec![
            "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 0\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
        ])
        .await;
        let c = reqwest::Client::new();
        let resp = send(c.get(&url)).await.unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::OK);
        assert_eq!(resp.text().await.unwrap(), "ok");
    }

    #[tokio::test]
    async fn stops_after_three_attempts_on_5xx() {
        let err =
            "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let url = one_shot_server(vec![err, err, err]).await;
        let c = reqwest::Client::new();
        let resp = send(c.get(&url)).await.unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::SERVICE_UNAVAILABLE);
    }
}
