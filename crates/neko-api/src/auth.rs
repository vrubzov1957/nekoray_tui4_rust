use axum::{
    extract::{Request, State},
    http::{HeaderValue, StatusCode},
    middleware::Next,
    response::Response,
};

use crate::server::ApiState;

pub async fn require_local_auth(
    State(state): State<ApiState>,
    req: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    if let Some(peer) = req
        .extensions()
        .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
    {
        if !peer.0.ip().is_loopback() {
            return Err(StatusCode::FORBIDDEN);
        }
    }

    if let Some(host) = req
        .headers()
        .get(http::header::HOST)
        .and_then(|v| v.to_str().ok())
    {
        let valid_host = host == "localhost"
            || host.starts_with("localhost:")
            || host == "127.0.0.1"
            || host.starts_with("127.0.0.1:")
            || host == "[::1]"
            || host.starts_with("[::1]:");
        if !valid_host {
            return Err(StatusCode::FORBIDDEN);
        }
    }

    let expected = format!("Bearer {}", state.token);
    let expected =
        HeaderValue::from_str(&expected).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    if req.headers().get(http::header::AUTHORIZATION) != Some(&expected) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    Ok(next.run(req).await)
}
