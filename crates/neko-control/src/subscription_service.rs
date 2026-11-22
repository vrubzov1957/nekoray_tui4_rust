use futures_util::StreamExt;
use neko_domain::{ErrorCode, PublicError};
use neko_import::source::{DecodedText, SourceLimits, decode_text_bytes};
use reqwest::redirect::Policy;
use tokio_util::sync::CancellationToken;

const MAX_COMPRESSED_BYTES: u64 = 32 * 1024 * 1024;
const MAX_DECOMPRESSED_BYTES: usize = 64 * 1024 * 1024;

pub fn client() -> Result<reqwest::Client, PublicError> {
    reqwest::Client::builder()
        .redirect(Policy::limited(5))
        .connect_timeout(std::time::Duration::from_secs(10))
        .timeout(std::time::Duration::from_secs(60))
        .user_agent("nekotui-rs/0.1")
        .build()
        .map_err(|e| {
            PublicError::new(ErrorCode::Internal, "HTTP client initialization failed")
                .detail(e.to_string())
        })
}

pub async fn fetch(
    client: &reqwest::Client,
    url: &str,
    etag: Option<&str>,
    last_modified: Option<&str>,
) -> Result<(String, Option<String>, Option<String>), PublicError> {
    fetch_cancellable(client, url, etag, last_modified, None).await
}

/// Fetch a subscription/import URL with bounded redirect/body expansion and an optional
/// operation cancellation token. Reqwest transparently decodes gzip/brotli/deflate, so the
/// content-length guard bounds the wire body when advertised and the streamed accumulator
/// independently caps decoded content at 64 MiB.
///
/// `Cache-Control: no-cache` asks every intermediary to revalidate rather than answer from a
/// five-minute freshness window. GitHub's raw endpoint advertises `max-age=300`, and a cached
/// response can otherwise answer a deliberate refresh with the previous body while the source has
/// already changed — the user sees "refreshed" and an unchanged catalogue.
pub async fn fetch_cancellable(
    client: &reqwest::Client,
    url: &str,
    etag: Option<&str>,
    last_modified: Option<&str>,
    cancellation: Option<&CancellationToken>,
) -> Result<(String, Option<String>, Option<String>), PublicError> {
    let parsed = reqwest::Url::parse(url).map_err(|e| {
        PublicError::new(ErrorCode::InvalidArgument, "invalid subscription URL")
            .detail(e.to_string())
    })?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "subscription URL must be HTTP or HTTPS",
        ));
    }

    let mut req = client
        .get(parsed)
        .header(reqwest::header::CACHE_CONTROL, "no-cache");
    if let Some(value) = etag {
        req = req.header(reqwest::header::IF_NONE_MATCH, value);
    }
    if let Some(value) = last_modified {
        req = req.header(reqwest::header::IF_MODIFIED_SINCE, value);
    }

    let send = req.send();
    let res = match cancellation {
        Some(token) => tokio::select! {
            biased;
            () = token.cancelled() => return Err(cancelled()),
            result = send => result,
        },
        None => send.await,
    }
    .map_err(|e| {
        PublicError::new(
            ErrorCode::SubscriptionFetchFailed,
            "subscription request failed",
        )
        .detail(e.to_string())
        .retryable(true)
    })?;

    if res.status() == reqwest::StatusCode::NOT_MODIFIED {
        return Ok((
            String::new(),
            etag.map(str::to_string),
            last_modified.map(str::to_string),
        ));
    }
    let res = res.error_for_status().map_err(|e| {
        PublicError::new(
            ErrorCode::SubscriptionFetchFailed,
            "subscription HTTP status failed",
        )
        .detail(e.to_string())
        .retryable(true)
    })?;
    if res
        .content_length()
        .is_some_and(|len| len > MAX_COMPRESSED_BYTES)
    {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "subscription wire body exceeds 32 MiB limit",
        ));
    }
    let new_etag = res
        .headers()
        .get(reqwest::header::ETAG)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let new_lm = res
        .headers()
        .get(reqwest::header::LAST_MODIFIED)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);

    let mut body = Vec::new();
    let mut stream = res.bytes_stream();
    loop {
        let next = match cancellation {
            Some(token) => tokio::select! {
                biased;
                () = token.cancelled() => return Err(cancelled()),
                value = stream.next() => value,
            },
            None => stream.next().await,
        };
        let Some(chunk) = next else {
            break;
        };
        let chunk = chunk.map_err(|e| {
            PublicError::new(
                ErrorCode::SubscriptionFetchFailed,
                "subscription body read failed",
            )
            .detail(e.to_string())
        })?;
        if body.len().saturating_add(chunk.len()) > MAX_DECOMPRESSED_BYTES {
            return Err(PublicError::new(
                ErrorCode::InvalidArgument,
                "subscription decoded body exceeds 64 MiB limit",
            ));
        }
        body.extend_from_slice(&chunk);
    }

    let decoded = decode_text_bytes(&body, SourceLimits::default())?;
    log_decode_stage(&decoded);
    Ok((decoded.text, new_etag, new_lm))
}

/// Record the decode stage only when it changed the text, so an ordinary refresh logs nothing. The
/// body is otherwise reduced to a `String` here and its decode metadata is dropped.
fn log_decode_stage(decoded: &DecodedText) {
    if decoded.repaired_mojibake == 0 && decoded.sanitized_controls == 0 {
        return;
    }
    tracing::debug!(
        target: "neko_import::pipeline",
        stage = "subscription_decode",
        encoding = decoded.encoding,
        sanitized_controls = decoded.sanitized_controls,
        repaired_mojibake = decoded.repaired_mojibake,
        "subscription body decoded"
    );
}

fn cancelled() -> PublicError {
    PublicError::new(ErrorCode::Cancelled, "subscription fetch cancelled")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    /// Serve exactly one request and hand the caller its raw text. `Content-Length` is written from
    /// the body, so a test only has to say what the status and body are.
    fn serve_once(status: &str, body: &str) -> (String, std::thread::JoinHandle<String>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr");
        let status = status.to_owned();
        let body = body.to_owned();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut request = Vec::new();
            let mut chunk = [0u8; 1024];
            loop {
                let read = stream.read(&mut chunk).expect("read");
                if read == 0 {
                    break;
                }
                request.extend_from_slice(&chunk[..read]);
                if request.windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(response.as_bytes()).expect("write");
            stream.flush().expect("flush");
            String::from_utf8_lossy(&request).into_owned()
        });
        (format!("http://{addr}/sub"), handle)
    }

    /// A deliberate refresh must not be answered from an intermediary's freshness window. The raw
    /// body is returned and the request carries the revalidation header.
    #[tokio::test]
    async fn a_refresh_asks_intermediaries_to_revalidate() {
        let (url, handle) = serve_once("200 OK", "hello");
        let client = client().expect("client");
        let (body, _, _) = fetch_cancellable(&client, &url, None, None, None)
            .await
            .expect("fetch");
        assert_eq!(body, "hello");
        let request = handle.join().expect("server thread");
        let lower = request.to_ascii_lowercase();
        assert!(lower.contains("cache-control: no-cache"), "{request}");
        assert!(!lower.contains("if-none-match:"), "{request}");
    }

    /// The conditional path stays available for callers that have validators: a `304` is a no-op
    /// with the stored metadata, not an empty subscription error.
    #[tokio::test]
    async fn a_conditional_fetch_keeps_the_stored_validators_on_304() {
        let (url, handle) = serve_once("304 Not Modified", "");
        let client = client().expect("client");
        let (body, etag, _) = fetch_cancellable(
            &client,
            &url,
            Some("\"v1\""),
            Some("Sun, 22 Nov 2026 19:00:00 GMT"),
            None,
        )
        .await
        .expect("fetch");
        assert!(body.is_empty());
        assert_eq!(etag.as_deref(), Some("\"v1\""));
        let request = handle.join().expect("server thread");
        let lower = request.to_ascii_lowercase();
        assert!(lower.contains("if-none-match: \"v1\""), "{request}");
        assert!(lower.contains("if-modified-since:"), "{request}");
    }
}
