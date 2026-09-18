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

    let mut req = client.get(parsed);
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
