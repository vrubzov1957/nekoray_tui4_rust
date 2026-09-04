use neko_domain::{ErrorCode, PublicError};
use reqwest::redirect::Policy;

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
    if let Some(v) = etag {
        req = req.header(reqwest::header::IF_NONE_MATCH, v);
    }
    if let Some(v) = last_modified {
        req = req.header(reqwest::header::IF_MODIFIED_SINCE, v);
    }
    let res = req.send().await.map_err(|e| {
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
    let bytes = res.bytes().await.map_err(|e| {
        PublicError::new(
            ErrorCode::SubscriptionFetchFailed,
            "subscription body read failed",
        )
        .detail(e.to_string())
    })?;
    if bytes.len() > 32 * 1024 * 1024 {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "subscription body exceeds 32 MiB",
        ));
    }
    let text = String::from_utf8(bytes.to_vec()).map_err(|e| {
        PublicError::new(ErrorCode::ParseFailed, "subscription is not UTF-8 text")
            .detail(e.to_string())
    })?;
    Ok((text, new_etag, new_lm))
}
