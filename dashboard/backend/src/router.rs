//! Dashboard API and health endpoint.

use std::{
    path::{Path as FsPath, PathBuf},
    str::FromStr,
    sync::Arc,
    time::Duration,
};

use axum::{
    Json, Router,
    body::{Body, Bytes},
    extract::{DefaultBodyLimit, Extension, Path, Query, Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{delete, get, patch, post, put},
};
use serde::Deserialize;
use serde_json::{Value, json};
use shared::database::{Database, schema_version};
use sqlx::{Postgres, QueryBuilder, Row};
use tracing::{Level, event};

use crate::assets;
use crate::audit;
use crate::auth::{self, User};
use crate::certificate;
use crate::websites;

/// Name of the HttpOnly session cookie handed out by POST /api/auth/login.
const SESSION_COOKIE: &str = "wg_session";

/// CSP for JSON API responses and health checks.
const API_CSP: &str =
    "default-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'";
/// CSP for the bundled panel. Inline styles are required by Vue style bindings.
const PANEL_CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self'; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'";
/// PDF site assets are the one case that may be framed: the console previews
/// them same-origin. HTML assets deliberately stay outside this path.
const ASSET_PDF_CSP: &str =
    "default-src 'self'; frame-ancestors 'self'; base-uri 'none'; form-action 'none'";

#[derive(Clone)]
struct AppState {
    database: Database,
    /// Service tokens accepted as bearer credentials. More than one entry keeps
    /// the previous token valid while it is rotated out.
    service_tokens: Arc<[String]>,
    session_ttl_secs: u64,
    /// Raw access-log retention; the geo map can only cover this window.
    raw_retention_days: i32,
    /// Built panel directory; when unset only /health and /api are served.
    static_root: Option<Arc<PathBuf>>,
}

pub fn router(
    database: Database,
    service_tokens: Vec<String>,
    session_ttl_secs: u64,
    raw_retention_days: i32,
    static_dir: Option<PathBuf>,
) -> Router {
    let state = AppState {
        database,
        service_tokens: Arc::from(service_tokens),
        session_ttl_secs,
        raw_retention_days,
        static_root: static_dir.map(Arc::new),
    };

    let read = Router::new()
        .route("/api/summary", get(summary))
        .route("/api/openapi.json", get(openapi))
        .route("/api/websites", get(websites))
        .route("/api/websites/{id}", get(website))
        .route("/api/certificates", get(certificates))
        .route("/api/dns-providers", get(dns_providers))
        .route("/api/gateways", get(gateways))
        .route("/api/geo", get(geo))
        .route("/api/qps", get(qps))
        .route("/api/logs", get(logs))
        .route("/api/waf/summary", get(waf_summary))
        .route("/api/auth/me", get(me))
        .route("/api/auth/logout", post(logout))
        .route("/api/auth/totp/status", get(totp_status))
        .route("/api/auth/totp/bind", post(bind_totp).delete(unbind_totp))
        .route("/api/auth/totp/confirm", post(confirm_totp))
        .route("/api/websites/{id}/assets", get(list_website_assets))
        .route(
            "/api/websites/{id}/assets/{*path}",
            get(download_website_asset),
        )
        .route("/api/websites/{id}/versions", get(website_versions));

    let site_write = Router::new()
        .route(
            "/api/websites/{id}/assets/{*path}",
            put(upload_website_asset).delete(delete_website_asset),
        )
        .route("/api/websites/{id}/assets/move", post(move_website_asset))
        .route("/api/websites/{id}/assets/copy", post(copy_website_asset))
        .route(
            "/api/websites/{id}/assets/delete",
            post(batch_delete_website_assets),
        )
        .route(
            "/api/websites/{id}/versions/{version_id}/rollback",
            post(rollback_website),
        )
        .layer(DefaultBodyLimit::max(assets::MAX_ASSET_BYTES + 1))
        .route_layer(middleware::from_fn(require_site_writer));

    let certificate_write = Router::new()
        .route("/api/certificates", post(create_certificate))
        .route("/api/certificates/issue", post(issue_certificate))
        .route("/api/certificates/{id}", delete(delete_certificate))
        .route("/api/certificates/{id}/issue", post(reissue_certificate))
        .route_layer(middleware::from_fn(require_certificate_writer));

    let admin = Router::new()
        .route("/api/dns-providers", post(create_dns_provider))
        .route("/api/dns-providers/{id}", delete(delete_dns_provider))
        .route("/api/websites", post(create_website))
        .route(
            "/api/websites/{id}",
            put(update_website).delete(delete_website),
        )
        .route(
            "/api/gateways/{id}",
            patch(update_gateway).delete(delete_gateway),
        )
        .route("/api/users", get(list_users).post(create_user))
        .route("/api/users/{id}", patch(update_user).delete(delete_user))
        .route("/api/users/{id}/totp", post(reset_user_totp))
        .route("/api/users/{id}/revoke", post(revoke_user))
        .route(
            "/api/settings/acme-proxy",
            get(get_acme_proxy).put(put_acme_proxy),
        )
        .route("/api/audit-logs", get(list_audit_logs))
        .route_layer(middleware::from_fn(require_admin));

    let protected = read
        .merge(site_write)
        .merge(certificate_write)
        .merge(admin)
        // Audit runs inside auth so the request extensions already contain the
        // authenticated user; the last route_layer is the outermost one.
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            audit_mutations,
        ))
        .route_layer(middleware::from_fn_with_state(state.clone(), require_auth));

    Router::new()
        .route("/health", get(health))
        .route("/api/auth/login", post(login))
        .merge(protected)
        .fallback(serve_panel)
        .layer(middleware::from_fn(security_headers))
        .with_state(state)
}

/// Serve the built panel with SPA history fallback. Unknown /api paths stay
/// JSON 404s so API clients never receive index.html.
async fn serve_panel(State(state): State<AppState>, headers: HeaderMap, uri: Uri) -> Response {
    let secure = is_https(&headers);
    let path = uri.path();
    if path == "/api" || path.starts_with("/api/") {
        let mut response = api_not_found();
        apply_security_headers(response.headers_mut(), secure, path);
        return response;
    }

    let response = match state.static_root.as_deref() {
        None => api_not_found(),
        Some(root) => match safe_join(root, path.trim_start_matches('/')) {
            Some(file) if file.is_file() => match tokio::fs::read(&file).await {
                Ok(bytes) => static_response(&file, bytes),
                Err(_) => panel_index(root).await,
            },
            _ => panel_index(root).await,
        },
    };

    let mut response = response;
    apply_security_headers(response.headers_mut(), secure, path);
    response
}

async fn panel_index(root: &FsPath) -> Response {
    let index = root.join("index.html");
    match tokio::fs::read(&index).await {
        Ok(bytes) => static_response(&index, bytes),
        Err(_) => {
            let mut response = Response::new(Body::from("panel not available\n"));
            *response.status_mut() = StatusCode::NOT_FOUND;
            response.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/plain; charset=utf-8"),
            );
            response
        }
    }
}

/// Join a URL path to the static root, rejecting traversal and absolute paths.
fn safe_join(root: &FsPath, relative: &str) -> Option<PathBuf> {
    let mut path = root.to_path_buf();
    let mut found = false;
    for segment in relative.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." || segment.contains('\\') || segment.contains('\0') {
            return None;
        }
        path.push(segment);
        found = true;
    }
    found.then_some(path)
}

fn static_response(path: &FsPath, bytes: Vec<u8>) -> Response {
    let content_type = content_type(path);
    let cache = if path_has_hashed_assets(path) {
        "public, max-age=31536000, immutable"
    } else if content_type.starts_with("text/html") {
        "no-store"
    } else {
        "no-cache"
    };
    let mut response = Response::new(Body::from(bytes));
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    response
}

fn path_has_hashed_assets(path: &FsPath) -> bool {
    path.components().any(|component| {
        component
            .as_os_str()
            .to_str()
            .is_some_and(|value| value == "assets")
    })
}

fn content_type(path: &FsPath) -> &'static str {
    match path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

fn api_not_found() -> Response {
    (StatusCode::NOT_FOUND, Json(json!({ "error": "not found" }))).into_response()
}

/// Add hardening response headers to every dashboard response. The API only
/// returns JSON, so a deny-all CSP is safe here.
async fn security_headers(request: Request, next: Next) -> Response {
    let secure = is_https(request.headers());
    let path = request.uri().path().to_string();
    let mut response = next.run(request).await;
    apply_security_headers(response.headers_mut(), secure, &path);
    response
}

fn apply_security_headers(headers: &mut HeaderMap, secure: bool, path: &str) {
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_ascii_lowercase();
    // Only the bundled panel itself gets the permissive panel CSP. An uploaded
    // site asset that happens to be HTML is untrusted content and stays on the
    // deny-all API policy even though its content type is text/html.
    let is_panel_html = content_type.starts_with("text/html") && !path.contains("/assets/");
    // JSON (or body-less) responses are API output: deny everything and never
    // cache. Static assets keep the cache policy set by the file handler.
    let is_api = content_type.is_empty() || content_type.starts_with("application/json");
    // The console previews PDF site assets in a same-origin iframe; every
    // other response keeps the stricter DENY policy.
    let is_pdf_asset = content_type.starts_with("application/pdf") && path.contains("/assets/");

    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(if is_panel_html {
            PANEL_CSP
        } else if is_pdf_asset {
            ASSET_PDF_CSP
        } else {
            API_CSP
        }),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::X_FRAME_OPTIONS,
        HeaderValue::from_static(if is_pdf_asset { "SAMEORIGIN" } else { "DENY" }),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    if is_api {
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    headers.insert(
        "permissions-policy",
        HeaderValue::from_static("geolocation=(), microphone=(), camera=()"),
    );
    if secure {
        headers.insert(
            header::STRICT_TRANSPORT_SECURITY,
            HeaderValue::from_static("max-age=31536000"),
        );
    }
}

async fn require_auth(State(state): State<AppState>, mut request: Request, next: Next) -> Response {
    let user = match bearer_token(request.headers()) {
        Some(token) if is_service_token(&state.service_tokens, token) => Some(service_user()),
        Some(token) => auth::authenticate(&state.database, token).await,
        None => match session_token(request.headers()) {
            Some(token) => auth::authenticate(&state.database, token).await,
            None => None,
        },
    };

    match user {
        Some(user) => {
            request.extensions_mut().insert(user);
            next.run(request).await
        }
        None => {
            let mut response = (
                StatusCode::UNAUTHORIZED,
                Json(json!({ "error": "unauthorized" })),
            )
                .into_response();
            // Drop a session cookie that no longer authenticates (expired or
            // revoked) so the browser stops replaying it.
            if session_token(request.headers()).is_some() {
                set_cookie(
                    &mut response,
                    cleared_session_cookie(is_https(request.headers())),
                );
            }
            response
        }
    }
}

fn service_user() -> User {
    User {
        id: "service".to_string(),
        username: "service".to_string(),
        role: "service".to_string(),
    }
}

fn bearer_token(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn session_token(headers: &HeaderMap) -> Option<&str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|pair| pair.split_once('='))
        .find_map(|(name, value)| {
            let (name, value) = (name.trim(), value.trim());
            (name == SESSION_COOKIE && !value.is_empty()).then_some(value)
        })
}

/// Compare a candidate against every configured service token without exiting
/// early, so the comparison does not leak position information.
fn is_service_token(tokens: &[String], candidate: &str) -> bool {
    let mut matched = false;
    for token in tokens {
        matched |= constant_time_eq(token.as_bytes(), candidate.as_bytes());
    }
    matched
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    let mut difference = (left.len() ^ right.len()) as u32;
    for index in 0..left.len().min(right.len()) {
        difference |= u32::from(left[index] ^ right[index]);
    }
    difference == 0
}

fn session_cookie(token: &str, ttl_secs: u64, secure: bool) -> String {
    let mut cookie =
        format!("{SESSION_COOKIE}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age={ttl_secs}");
    if secure {
        cookie.push_str("; Secure");
    }
    cookie
}

fn cleared_session_cookie(secure: bool) -> String {
    let mut cookie = format!("{SESSION_COOKIE}=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0");
    if secure {
        cookie.push_str("; Secure");
    }
    cookie
}

fn set_cookie(response: &mut Response, cookie: String) {
    if let Ok(value) = HeaderValue::from_str(&cookie) {
        response.headers_mut().insert(header::SET_COOKIE, value);
    }
}

/// A TLS-terminating reverse proxy is expected to set X-Forwarded-Proto.
fn is_https(headers: &HeaderMap) -> bool {
    headers
        .get("x-forwarded-proto")
        .and_then(|value| value.to_str().ok())
        .map(|value| {
            value
                .split(',')
                .next()
                .unwrap_or(value)
                .trim()
                .eq_ignore_ascii_case("https")
        })
        .unwrap_or(false)
}

async fn require_admin(request: Request, next: Next) -> Response {
    match request.extensions().get::<User>() {
        Some(user) if auth::is_admin(user) => next.run(request).await,
        _ => (
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "admin role required" })),
        )
            .into_response(),
    }
}

async fn require_site_writer(request: Request, next: Next) -> Response {
    match request.extensions().get::<User>() {
        Some(user) if auth::can_write_certificates(user) => next.run(request).await,
        _ => (
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "site write permission required" })),
        )
            .into_response(),
    }
}

async fn require_certificate_writer(request: Request, next: Next) -> Response {
    match request.extensions().get::<User>() {
        Some(user) if auth::can_write_certificates(user) => next.run(request).await,
        _ => (
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "certificate write permission required" })),
        )
            .into_response(),
    }
}

#[derive(Debug, Deserialize)]
struct LoginRequest {
    username: String,
    code: String,
}

/// Best-effort client IP from a reverse proxy. The dashboard trusts these
/// headers only when it is deployed behind a trusted proxy (documented).
fn forwarded_ip(headers: &HeaderMap) -> Option<String> {
    headers
        .get("x-forwarded-for")
        .and_then(|value| value.to_str().ok())
        .map(|value| value.split(',').next().unwrap_or(value).trim().to_string())
        .or_else(|| {
            headers
                .get("x-real-ip")
                .and_then(|value| value.to_str().ok())
                .map(str::to_string)
        })
}

fn spawn_audit_login(
    database: Database,
    username: String,
    user: Option<User>,
    status: i32,
    address: Option<String>,
    action: &'static str,
) {
    tokio::spawn(async move {
        let actor = match user.as_ref() {
            Some(user) => audit::Actor::from_user(user),
            None => audit::Actor::anonymous(&username),
        };
        if let Err(error) = audit::record(
            &database,
            actor,
            action,
            Some("POST"),
            Some("/api/auth/login"),
            Some(status),
            address.as_deref(),
            json!({}),
        )
        .await
        {
            event!(Level::WARN, %error, "failed to record the login audit log");
        }
    });
}

async fn login(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<LoginRequest>,
) -> Result<Response, ApiError> {
    if payload.username.trim().is_empty() || payload.code.trim().is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "username and code are required" })),
        ));
    }

    let last_ip = forwarded_ip(&headers);

    match auth::login(
        &state.database,
        payload.username.trim(),
        payload.code.trim(),
        last_ip.clone(),
        state.session_ttl_secs,
    )
    .await
    .map_err(internal)?
    {
        auth::LoginOutcome::Success(success) => {
            spawn_audit_login(
                state.database.clone(),
                success.user.username.clone(),
                Some(success.user.clone()),
                200,
                last_ip,
                "auth.login",
            );
            // The JWT never reaches JavaScript: it is delivered as an HttpOnly,
            // SameSite=Strict cookie (SameSite blocks cross-site CSRF) and the
            // JSON body only reports the authenticated user.
            let mut response = Json(json!({
                "user": success.user,
                "expires_in": state.session_ttl_secs,
            }))
            .into_response();
            set_cookie(
                &mut response,
                session_cookie(&success.token, state.session_ttl_secs, is_https(&headers)),
            );
            Ok(response)
        }
        auth::LoginOutcome::Invalid => {
            spawn_audit_login(
                state.database.clone(),
                payload.username.trim().to_string(),
                None,
                401,
                last_ip,
                "auth.login_failed",
            );
            crate::metrics::record_auth_failure();
            tokio::time::sleep(Duration::from_millis(500)).await;
            Err((
                StatusCode::UNAUTHORIZED,
                Json(json!({ "error": "invalid username or code" })),
            ))
        }
        auth::LoginOutcome::Throttled { retry_after_secs } => {
            spawn_audit_login(
                state.database.clone(),
                payload.username.trim().to_string(),
                None,
                429,
                last_ip,
                "auth.login_throttled",
            );
            crate::metrics::record_auth_throttled();
            Err((
                StatusCode::TOO_MANY_REQUESTS,
                Json(json!({
                    "error": "too many login attempts",
                    "retry_after_secs": retry_after_secs,
                })),
            ))
        }
    }
}

/// Record every mutating request after it completes. The middleware sits
/// inside require_auth, so the user extension is already available.
async fn audit_mutations(State(state): State<AppState>, request: Request, next: Next) -> Response {
    let method = request.method().clone();
    let path = request.uri().path().to_string();
    let address = forwarded_ip(request.headers());
    let user = request.extensions().get::<User>().cloned();
    let response = next.run(request).await;

    if matches!(
        method,
        Method::POST | Method::PUT | Method::PATCH | Method::DELETE
    ) {
        let status = response.status().as_u16() as i32;
        let database = state.database.clone();
        tokio::spawn(async move {
            let actor = match user.as_ref() {
                Some(user) => audit::Actor::from_user(user),
                None => audit::Actor::anonymous("unknown"),
            };
            if let Err(error) = audit::record(
                &database,
                actor,
                "http.write",
                Some(method.as_str()),
                Some(&path),
                Some(status),
                address.as_deref(),
                json!({}),
            )
            .await
            {
                event!(Level::WARN, %error, "failed to record the audit log");
            }
        });
    }
    response
}

#[derive(Debug, Deserialize)]
struct AuditQuery {
    page: Option<i64>,
    page_size: Option<i64>,
    q: Option<String>,
    action: Option<String>,
    user: Option<String>,
    from: Option<String>,
    to: Option<String>,
}

async fn list_audit_logs(
    State(state): State<AppState>,
    Query(query): Query<AuditQuery>,
) -> Result<Json<Value>, ApiError> {
    let (page, page_size, _) = page_window(query.page, Some(query.page_size.unwrap_or(50)));
    let from = parse_time_filter(query.from.as_deref(), "from")?;
    let to = parse_time_filter(query.to.as_deref(), "to")?;
    let filter = audit::AuditFilter {
        q: trimmed(query.q.as_deref()),
        action: trimmed(query.action.as_deref()),
        user: trimmed(query.user.as_deref()),
        from: from.as_deref(),
        to: to.as_deref(),
    };
    let (items, total) = audit::list(&state.database, filter, page, page_size)
        .await
        .map_err(internal)?;
    Ok(Json(json!({
        "items": items,
        "total": total,
        "page": page,
        "page_size": page_size,
    })))
}

async fn list_website_assets(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<assets::AssetList>, ApiError> {
    assets::list(&state.database, &id)
        .await
        .map(Json)
        .map_err(asset_error)
}

async fn download_website_asset(
    State(state): State<AppState>,
    Path((id, path)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    match assets::get(&state.database, &id, &path).await {
        Ok(Some(asset)) => {
            let mut response = Response::new(Body::from(asset.content));
            if let Ok(value) = HeaderValue::from_str(&asset.content_type) {
                response.headers_mut().insert(header::CONTENT_TYPE, value);
            }
            if let Ok(value) = HeaderValue::from_str(&format!("\"{}\"", asset.etag)) {
                response.headers_mut().insert(header::ETAG, value);
            }
            // The dashboard uses this endpoint for previews as well as
            // downloads; never let a stale browser cache hide a freshly
            // uploaded asset.
            response
                .headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            Ok(response)
        }
        Ok(None) => Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "asset not found" })),
        )),
        Err(error) => Err(asset_error(error)),
    }
}

async fn upload_website_asset(
    State(state): State<AppState>,
    Path((id, path)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<assets::AssetMeta>, ApiError> {
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok());
    // If-Match drives the inline editor's optimistic concurrency check;
    // If-None-Match: * lets the upload dialog detect an overwrite.
    let if_match = headers
        .get(header::IF_MATCH)
        .and_then(|value| value.to_str().ok())
        .map(|value| value.trim().trim_matches('"').to_string())
        .filter(|value| !value.is_empty() && value != "*");
    let if_none_match = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.trim() == "*");
    let policy = assets::WritePolicy {
        if_match,
        if_none_match,
    };
    assets::put_checked(&state.database, &id, &path, body, content_type, &policy)
        .await
        .map(Json)
        .map_err(asset_error)
}

#[derive(Debug, Deserialize)]
struct AssetMoveRequest {
    from: String,
    to: String,
}

async fn move_website_asset(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(request): Json<AssetMoveRequest>,
) -> Result<Json<assets::AssetMeta>, ApiError> {
    assets::move_asset(&state.database, &id, &request.from, &request.to)
        .await
        .map(Json)
        .map_err(asset_error)
}

async fn copy_website_asset(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(request): Json<AssetMoveRequest>,
) -> Result<Json<assets::AssetMeta>, ApiError> {
    assets::copy(&state.database, &id, &request.from, &request.to)
        .await
        .map(Json)
        .map_err(asset_error)
}

#[derive(Debug, Deserialize)]
struct AssetDeleteRequest {
    paths: Vec<String>,
}

async fn batch_delete_website_assets(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(request): Json<AssetDeleteRequest>,
) -> Result<Json<Value>, ApiError> {
    assets::delete_many(&state.database, &id, &request.paths)
        .await
        .map(|deleted| Json(json!({ "deleted": deleted })))
        .map_err(asset_error)
}

async fn delete_website_asset(
    State(state): State<AppState>,
    Path((id, path)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    match assets::delete(&state.database, &id, &path).await {
        Ok(true) => Ok(Json(json!({ "status": "deleted" }))),
        Ok(false) => Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "asset not found" })),
        )),
        Err(error) => Err(asset_error(error)),
    }
}

fn asset_error(error: assets::AssetError) -> ApiError {
    match error {
        assets::AssetError::NotFound => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "website not found" })),
        ),
        assets::AssetError::Invalid(message) => {
            (StatusCode::BAD_REQUEST, Json(json!({ "error": message })))
        }
        assets::AssetError::TooLarge | assets::AssetError::Quota => (
            StatusCode::PAYLOAD_TOO_LARGE,
            Json(json!({ "error": "asset quota exceeded (16 MiB per site)" })),
        ),
        assets::AssetError::Conflict(message) => {
            (StatusCode::CONFLICT, Json(json!({ "error": message })))
        }
        assets::AssetError::Database(error) => internal(error),
    }
}

async fn me(Extension(user): Extension<User>) -> Json<Value> {
    Json(json!({ "user": user }))
}

async fn logout(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    if user.role != "service" {
        auth::revoke_tokens(&state.database, &user.id)
            .await
            .map_err(internal)?;
    }
    let mut response = Json(json!({ "status": "ok" })).into_response();
    set_cookie(&mut response, cleared_session_cookie(is_https(&headers)));
    Ok(response)
}

async fn totp_status(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
) -> Result<Json<Value>, ApiError> {
    if user.role == "service" {
        return Ok(Json(
            json!({ "bound": false, "enrolled_at": null, "devices": 0 }),
        ));
    }
    let status = auth::totp_status(&state.database, &user.id)
        .await
        .map_err(internal)?;
    Ok(Json(json!(status)))
}

/// Phase 1 of the two-phase binding: stage a candidate secret and return the
/// enrollment material. The response explicitly reports bound:false because
/// the active secret is not replaced until /api/auth/totp/confirm succeeds.
async fn bind_totp(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
) -> Result<Json<Value>, ApiError> {
    if user.role == "service" {
        return Err(bad_request("service tokens cannot bind a TOTP secret"));
    }
    let challenge = auth::bind_totp(&state.database, &user.id, &user.username)
        .await
        .map_err(internal)?;
    Ok(Json(json!({
        "bound": false,
        "secret": challenge.secret,
        "otpauth_url": challenge.otpauth_url,
        "expires_at": challenge.expires_at,
        "qr_svg": challenge.qr_svg,
    })))
}

#[derive(Debug, Deserialize)]
struct ConfirmTotpRequest {
    code: String,
}

/// Phase 2 of the two-phase binding: verify a code from the staged secret,
/// then atomically replace users_client_secrets and drop the pending row.
async fn confirm_totp(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Json(payload): Json<ConfirmTotpRequest>,
) -> Result<Json<Value>, ApiError> {
    if user.role == "service" {
        return Err(bad_request("service tokens cannot confirm a TOTP secret"));
    }
    match auth::confirm_totp(&state.database, &user.id, &payload.code)
        .await
        .map_err(internal)?
    {
        auth::TotpConfirmOutcome::Bound => Ok(Json(json!({ "bound": true }))),
        outcome => Err(bad_request(
            outcome.message().unwrap_or("invalid TOTP code"),
        )),
    }
}

async fn unbind_totp(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
) -> Result<Json<Value>, ApiError> {
    if user.role == "service" {
        return Err(bad_request("service tokens cannot unbind a TOTP secret"));
    }
    let unbound = auth::unbind_totp(&state.database, &user.id)
        .await
        .map_err(internal)?;
    Ok(Json(json!({ "unbound": unbound, "bound": false })))
}

async fn list_users(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let users = auth::list_users(&state.database).await.map_err(internal)?;
    Ok(Json(json!({ "items": users })))
}

#[derive(Debug, Deserialize)]
struct CreateUserRequest {
    username: String,
    role: String,
}

async fn create_user(
    State(state): State<AppState>,
    Json(payload): Json<CreateUserRequest>,
) -> Result<Json<Value>, ApiError> {
    let (user, totp_secret) = auth::create_user(&state.database, &payload.username, &payload.role)
        .await
        .map_err(auth_error)?;
    Ok(Json(json!({ "user": user, "totp_secret": totp_secret })))
}

#[derive(Debug, Deserialize)]
struct UpdateUserRequest {
    username: Option<String>,
    role: Option<String>,
}

async fn update_user(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(payload): Json<UpdateUserRequest>,
) -> Result<Json<Value>, ApiError> {
    if payload.username.is_none() && payload.role.is_none() {
        return Err(bad_request("nothing to update"));
    }
    match auth::update_user(
        &state.database,
        &id,
        payload.username.as_deref(),
        payload.role.as_deref(),
    )
    .await
    .map_err(auth_error)?
    {
        Some(user) => Ok(Json(json!({ "user": user }))),
        None => Err(not_found("user")),
    }
}

async fn delete_user(
    State(state): State<AppState>,
    Extension(current): Extension<User>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    if id == current.id {
        return Err(bad_request("cannot delete the current user"));
    }
    let target = auth::get_user(&state.database, &id)
        .await
        .map_err(internal)?;
    let Some(target) = target else {
        return Err(not_found("user"));
    };
    if target.role == "admin"
        && auth::count_admins(&state.database)
            .await
            .map_err(internal)?
            <= 1
    {
        return Err(bad_request("cannot delete the last admin"));
    }
    match auth::delete_user(&state.database, &id)
        .await
        .map_err(internal)?
    {
        true => Ok(Json(json!({ "deleted": true }))),
        false => Err(not_found("user")),
    }
}

async fn reset_user_totp(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    match auth::reset_totp(&state.database, &id)
        .await
        .map_err(internal)?
    {
        Some(secret) => Ok(Json(json!({ "totp_secret": secret }))),
        None => Err(not_found("user")),
    }
}

async fn revoke_user(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    match auth::revoke_tokens(&state.database, &id)
        .await
        .map_err(internal)?
    {
        true => Ok(Json(json!({ "revoked": true }))),
        false => Err(not_found("user")),
    }
}

async fn create_website(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Json(input): Json<websites::WebsiteInput>,
) -> Result<Json<Value>, ApiError> {
    let id = websites::create(&state.database, input, websites::actor_id(&user))
        .await
        .map_err(bad_request)?;
    Ok(Json(json!({ "id": id })))
}

async fn update_website(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path(id): Path<String>,
    Json(input): Json<websites::WebsiteInput>,
) -> Result<Json<Value>, ApiError> {
    match websites::update(&state.database, &id, input, websites::actor_id(&user))
        .await
        .map_err(bad_request)?
    {
        true => Ok(Json(json!({ "updated": true }))),
        false => Err(not_found("website")),
    }
}

async fn delete_website(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    match websites::delete(&state.database, &id, websites::actor_id(&user))
        .await
        .map_err(internal)?
    {
        true => Ok(Json(json!({ "deleted": true }))),
        false => Err(not_found("website")),
    }
}

#[derive(Debug, Deserialize)]
struct WebsiteVersionQuery {
    page: Option<i64>,
    page_size: Option<i64>,
}

/// Snapshot history for one website. Reading is allowed for every authenticated
/// role (and service tokens); only the rollback route requires write access.
async fn website_versions(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(query): Query<WebsiteVersionQuery>,
) -> Result<Json<Value>, ApiError> {
    let (page, page_size, offset) = page_window(query.page, query.page_size);
    let (items, total) = websites::list_versions(&state.database, &id, page_size, offset)
        .await
        .map_err(internal)?;
    Ok(Json(json!({
        "items": items,
        "total": total,
        "page": page,
        "page_size": page_size,
    })))
}

async fn rollback_website(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Path((id, version_id)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    match websites::rollback(&state.database, &id, &version_id, websites::actor_id(&user))
        .await
        .map_err(internal)?
    {
        websites::RollbackOutcome::Applied(website) => Ok(Json(json!({ "website": website }))),
        websites::RollbackOutcome::WebsiteMissing => Err(not_found("website")),
        websites::RollbackOutcome::VersionMissing => Err(not_found("website version")),
        websites::RollbackOutcome::InvalidSnapshot(message) => Err(bad_request(message)),
    }
}

#[derive(Debug, Deserialize)]
struct UpdateGatewayRequest {
    name: Option<String>,
    country: Option<String>,
    city: Option<String>,
    address: Option<String>,
}

async fn update_gateway(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(payload): Json<UpdateGatewayRequest>,
) -> Result<Json<Value>, ApiError> {
    let result = sqlx::query(
        "UPDATE gateways
            SET name = COALESCE($2, name),
                country = COALESCE($3, country),
                city = COALESCE($4, city),
                address = COALESCE($5, address)
          WHERE id = $1",
    )
    .bind(&id)
    .bind(payload.name)
    .bind(payload.country)
    .bind(payload.city)
    .bind(payload.address)
    .execute(state.database.pool())
    .await
    .map_err(internal)?;
    if result.rows_affected() == 0 {
        return Err(not_found("gateway"));
    }
    Ok(Json(json!({ "updated": true })))
}

async fn delete_gateway(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let result = sqlx::query("DELETE FROM gateways WHERE id = $1")
        .bind(&id)
        .execute(state.database.pool())
        .await
        .map_err(internal)?;
    if result.rows_affected() == 0 {
        return Err(not_found("gateway"));
    }
    Ok(Json(json!({ "deleted": true })))
}

async fn health(State(state): State<AppState>) -> impl IntoResponse {
    match state.database.health_check().await {
        Ok(()) => (
            StatusCode::OK,
            Json(json!({
                "status": "ok",
                "database": "up",
                "schema_version": schema_version(),
            })),
        ),
        Err(error) => {
            // /health is unauthenticated; log the cause instead of returning
            // database/driver details to the caller.
            event!(Level::ERROR, error = %format!("{error:#}"), "database health check failed");
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({
                    "status": "error",
                    "database": "down",
                    "message": "database unavailable",
                    "schema_version": schema_version(),
                })),
            )
        }
    }
}

#[derive(Debug, Deserialize)]
struct SummaryQuery {
    /// Dashboard time range in days (24h/7d/30d).
    days: Option<i64>,
    /// Optional single-site filter.
    website_id: Option<String>,
    /// Only count requests matched to a configured site.
    only_sites: Option<bool>,
}

/// Shared pagination/sorting query parameters for list endpoints.
#[derive(Debug, Deserialize, Default)]
struct PageQuery {
    page: Option<i64>,
    page_size: Option<i64>,
    sort: Option<String>,
    order: Option<String>,
}

/// Return (page, page_size, offset). A page_size of zero means "all rows"
/// for backwards compatibility with callers that never paginate.
fn page_window(page: Option<i64>, page_size: Option<i64>) -> (i64, i64, i64) {
    let page = page.unwrap_or(1).max(1);
    let page_size = page_size.unwrap_or(0).clamp(0, 500);
    let offset = if page_size == 0 {
        0
    } else {
        page.saturating_sub(1).saturating_mul(page_size)
    };
    (page, page_size, offset)
}

fn list_limit(page_size: i64) -> i64 {
    if page_size == 0 { i64::MAX } else { page_size }
}

/// Build a safe ORDER BY clause from a whitelist of (client key, SQL column)
/// pairs. Unknown keys fall back to `default_column`.
fn order_clause(
    sort: Option<&str>,
    order: Option<&str>,
    allowed: &[(&str, &str)],
    default_column: &str,
) -> String {
    let column = sort
        .and_then(|key| {
            allowed
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, column)| *column)
        })
        .unwrap_or(default_column);
    let direction = if order.is_some_and(|value| value.eq_ignore_ascii_case("asc")) {
        "ASC"
    } else {
        "DESC"
    };
    format!("{column} {direction}")
}
/// Clamp a client-supplied offset to the valid UTC-14..UTC+14 range.
fn normalize_tz_offset(offset: Option<i64>) -> i32 {
    offset.unwrap_or(0).clamp(-14 * 60, 14 * 60) as i32
}

fn normalize_days(days: Option<i64>) -> i32 {
    days.unwrap_or(1).clamp(1, 30) as i32
}

/// Accept 1/0/true/false (and common on/off spellings) for optional boolean
/// query flags; serde_urlencoded only understands "true"/"false" by default.
fn deserialize_optional_bool<'de, D>(deserializer: D) -> Result<Option<bool>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = Option::<String>::deserialize(deserializer)?;
    match raw
        .as_deref()
        .map(str::trim)
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        None | Some("") => Ok(None),
        Some("1" | "true" | "yes" | "on") => Ok(Some(true)),
        Some("0" | "false" | "no" | "off") => Ok(Some(false)),
        Some(other) => Err(serde::de::Error::custom(format!(
            "invalid boolean value: {other}"
        ))),
    }
}

/// Trim optional query values and treat blank strings as absent.
fn trimmed(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

/// Validate an RFC 3339 query bound and return a canonical timestamp string.
/// The frontend converts datetime-local inputs to ISO (UTC) before sending.
fn parse_time_filter(raw: Option<&str>, label: &str) -> Result<Option<String>, ApiError> {
    let Some(value) = trimmed(raw) else {
        return Ok(None);
    };
    match jiff::Timestamp::from_str(value) {
        Ok(timestamp) => Ok(Some(timestamp.to_string())),
        Err(_) => Err(bad_request(format!(
            "invalid {label} time; use an RFC 3339 timestamp"
        ))),
    }
}

async fn summary(
    State(state): State<AppState>,
    Query(query): Query<SummaryQuery>,
) -> Result<Json<Value>, ApiError> {
    let days = normalize_days(query.days);
    let website_id = query.website_id.as_deref();
    let only_sites = query.only_sites.unwrap_or(false);
    let counts = sqlx::query(
        "SELECT
            (SELECT count(*) FROM websites) AS websites,
            (SELECT count(*) FROM certificates) AS certificates,
            (SELECT count(*) FROM gateways_online) AS gateways_online,
            (SELECT count(*) FROM gateways) AS gateways_total",
    )
    .fetch_one(state.database.pool())
    .await
    .map_err(internal)?;

    // The dashboard range is a rolling window (24h/7d/30d), not a calendar
    // day. Raw logs are used so the same window can also be filtered by site.
    let totals = sqlx::query(
        "WITH bounds AS (
            SELECT now() - make_interval(days => $1) AS start_at,
                   now() AS end_at
         )
         SELECT
            (SELECT count(*) FROM access_request_logs r, bounds b
              WHERE r.requested_at >= b.start_at
                AND r.requested_at < b.end_at
                AND ($2::text IS NULL OR r.website_id = $2)
                AND (NOT $3::boolean OR r.website_id IS NOT NULL)) AS requests,
            (SELECT count(*) FROM access_response_logs s, bounds b
              WHERE s.responsed_at >= b.start_at
                AND s.responsed_at < b.end_at
                AND ($2::text IS NULL OR s.website_id = $2)
                AND (NOT $3::boolean OR s.website_id IS NOT NULL)) AS responses,
            (SELECT count(*) FROM access_response_logs s, bounds b
              WHERE s.responsed_at >= b.start_at
                AND s.responsed_at < b.end_at
                AND s.status::int BETWEEN 400 AND 499
                AND ($2::text IS NULL OR s.website_id = $2)
                AND (NOT $3::boolean OR s.website_id IS NOT NULL)) AS e4xx,
            (SELECT count(*) FROM access_response_logs s, bounds b
              WHERE s.responsed_at >= b.start_at
                AND s.responsed_at < b.end_at
                AND s.status::int BETWEEN 500 AND 599
                AND ($2::text IS NULL OR s.website_id = $2)
                AND (NOT $3::boolean OR s.website_id IS NOT NULL)) AS e5xx,
            (SELECT count(*) FROM access_response_logs s, bounds b
              WHERE s.responsed_at >= b.start_at
                AND s.responsed_at < b.end_at
                AND s.status::int IN (502, 504)
                AND ($2::text IS NULL OR s.website_id = $2)
                AND (NOT $3::boolean OR s.website_id IS NOT NULL)) AS backend_errors,
            (SELECT count(DISTINCT r.remote_addr)
               FROM access_request_logs r, bounds b
              WHERE r.requested_at >= b.start_at
                AND r.requested_at < b.end_at
                AND ($2::text IS NULL OR r.website_id = $2)
                AND (NOT $3::boolean OR r.website_id IS NOT NULL)) AS unique_ips,
            (SELECT count(DISTINCT (r.remote_addr, COALESCE(r.headers->>'user-agent', '')))
               FROM access_request_logs r, bounds b
              WHERE r.requested_at >= b.start_at
                AND r.requested_at < b.end_at
                AND ($2::text IS NULL OR r.website_id = $2)
                AND (NOT $3::boolean OR r.website_id IS NOT NULL)) AS uv,
            (SELECT COALESCE(sum(r.body_length::numeric), 0)::text
               FROM access_request_logs r, bounds b
              WHERE r.requested_at >= b.start_at
                AND r.requested_at < b.end_at
                AND ($2::text IS NULL OR r.website_id = $2)
                AND (NOT $3::boolean OR r.website_id IS NOT NULL)) AS request_size,
            (SELECT COALESCE(sum(COALESCE(s.body_length, 0::bigint::uint8)::numeric), 0)::text
               FROM access_response_logs s, bounds b
              WHERE s.responsed_at >= b.start_at
                AND s.responsed_at < b.end_at
                AND ($2::text IS NULL OR s.website_id = $2)
                AND (NOT $3::boolean OR s.website_id IS NOT NULL)) AS response_size",
    )
    .bind(days)
    .bind(website_id)
    .bind(only_sites)
    .fetch_one(state.database.pool())
    .await
    .map_err(internal)?;

    // Unique IPs per bucket: hourly for 24h, daily for 7d/30d.
    let ip_traffic = sqlx::query(
        "WITH points AS (
            SELECT date_bin(
                       CASE WHEN $1 <= 1 THEN interval '1 hour' ELSE interval '1 day' END,
                       requested_at,
                       TIMESTAMPTZ 'epoch'
                   ) AS bucket,
                   count(DISTINCT remote_addr)::bigint AS ips
              FROM access_request_logs
             WHERE requested_at >= now() - make_interval(days => $1)
               AND ($2::text IS NULL OR website_id = $2)
               AND (NOT $3::boolean OR website_id IS NOT NULL)
             GROUP BY 1
         )
         SELECT to_char(bucket, 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS bucket, ips
           FROM points
          ORDER BY bucket",
    )
    .bind(days)
    .bind(website_id)
    .bind(only_sites)
    .fetch_all(state.database.pool())
    .await
    .map_err(internal)?;

    let ip_traffic: Vec<Value> = ip_traffic
        .into_iter()
        .filter_map(|row| {
            let bucket: String = row.try_get("bucket").ok()?;
            let ips: i64 = row.try_get("ips").ok()?;
            Some(json!({ "bucket": bucket, "ips": ips }))
        })
        .collect();

    Ok(Json(json!({
        "websites": counts.try_get::<i64, _>("websites").map_err(internal)?,
        "certificates": counts.try_get::<i64, _>("certificates").map_err(internal)?,
        "gateways_online": counts.try_get::<i64, _>("gateways_online").map_err(internal)?,
        "gateways_total": counts.try_get::<i64, _>("gateways_total").map_err(internal)?,
        "requests_today": totals.try_get::<i64, _>("requests").map_err(internal)?,
        "responses_today": totals.try_get::<i64, _>("responses").map_err(internal)?,
        "e4xx_today": totals.try_get::<i64, _>("e4xx").map_err(internal)?,
        "e5xx_today": totals.try_get::<i64, _>("e5xx").map_err(internal)?,
        "backend_errors_today": totals.try_get::<i64, _>("backend_errors").map_err(internal)?,
        "uv_today": totals.try_get::<i64, _>("uv").map_err(internal)?,
        "unique_ips_today": totals.try_get::<i64, _>("unique_ips").map_err(internal)?,
        "requests_size_today": totals.try_get::<String, _>("request_size").map_err(internal)?,
        "response_size_today": totals.try_get::<String, _>("response_size").map_err(internal)?,
        "ip_traffic": ip_traffic,
        "retention_days": state.raw_retention_days,
    })))
}

/// Lightweight live QPS endpoint, polled separately from the dashboard
/// summary. Returns only aggregate counts for the last five minutes.
async fn qps(
    State(state): State<AppState>,
    Query(query): Query<SummaryQuery>,
) -> Result<Json<Value>, ApiError> {
    let website_id = query.website_id.as_deref();
    let only_sites = query.only_sites.unwrap_or(false);
    let clock = sqlx::query(
        "SELECT to_char(now() AT TIME ZONE 'UTC',
                        'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS current_time",
    )
    .fetch_one(state.database.pool())
    .await
    .map_err(internal)?;
    let current_time: String = clock.try_get("current_time").map_err(internal)?;

    let rows = sqlx::query(
        "WITH points AS (
            SELECT date_bin('5 seconds', requested_at, TIMESTAMPTZ 'epoch') AS bucket,
                   count(*)::float8 AS requests
              FROM access_request_logs
             WHERE requested_at >= now() - interval '5 minutes'
               AND ($1::text IS NULL OR website_id = $1)
               AND (NOT $2::boolean OR website_id IS NOT NULL)
             GROUP BY 1
         )
         SELECT to_char(bucket, 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS bucket,
                round((requests / 5.0)::numeric, 3)::float8 AS qps
           FROM points
          ORDER BY bucket",
    )
    .bind(website_id)
    .bind(only_sites)
    .fetch_all(state.database.pool())
    .await
    .map_err(internal)?;

    let series: Vec<Value> = rows
        .into_iter()
        .filter_map(|row| {
            let bucket: String = row.try_get("bucket").ok()?;
            let qps: f64 = row.try_get("qps").ok()?;
            Some(json!({ "bucket": bucket, "qps": qps }))
        })
        .collect();

    Ok(Json(json!({
        "current_time": current_time,
        "series": series,
    })))
}

#[derive(Debug, Deserialize)]
struct WebsiteQuery {
    tz_offset_minutes: Option<i64>,
    page: Option<i64>,
    page_size: Option<i64>,
    sort: Option<String>,
    order: Option<String>,
}

/// Single website configuration for the standalone console page. The list
/// endpoint stays the source of the traffic counters; this one returns only the
/// persisted configuration so a direct page load is cheap.
/// The OpenAPI document is protected by the normal auth middleware; it is
/// embedded at compile time so the API contract cannot drift from the binary.
async fn openapi() -> Result<Json<Value>, ApiError> {
    serde_json::from_str(include_str!("../openapi.json"))
        .map(Json)
        .map_err(internal)
}

async fn website(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    match websites::get(&state.database, &id)
        .await
        .map_err(internal)?
    {
        Some(site) => Ok(Json(serde_json::to_value(site).map_err(internal)?)),
        None => Err(not_found("website")),
    }
}

async fn websites(
    State(state): State<AppState>,
    Query(query): Query<WebsiteQuery>,
) -> Result<Json<Value>, ApiError> {
    let tz_offset = normalize_tz_offset(query.tz_offset_minutes);
    let (page, page_size, offset) = page_window(query.page, query.page_size);
    let order = order_clause(
        query.sort.as_deref(),
        query.order.as_deref(),
        &[
            ("updated_at", "w.updated_at"),
            ("created_at", "w.created_at"),
            ("name", "w.name"),
            ("today_requests", "today_requests"),
            ("today_traffic", "today_traffic"),
        ],
        "w.updated_at",
    );
    let sql = format!(
        "WITH bounds AS (
            SELECT date_trunc('day', now() + make_interval(mins => $1))
                   - make_interval(mins => $1) AS start_at
         ),
         site_stats AS (
            SELECT website_id,
                   sum(requests)::bigint AS requests,
                   sum(bytes)::numeric AS bytes
              FROM (
                SELECT r.website_id, 1::bigint AS requests,
                       r.body_length::numeric AS bytes
                   FROM access_request_logs r, bounds b
                  WHERE r.requested_at >= b.start_at
                    AND r.requested_at < b.start_at + interval '1 day'
                    AND r.website_id IS NOT NULL
                 UNION ALL
                 SELECT s.website_id, 0::bigint,
                        COALESCE(s.body_length, 0::bigint::uint8)::numeric
                   FROM access_response_logs s, bounds b
                  WHERE s.responsed_at >= b.start_at
                    AND s.responsed_at < b.start_at + interval '1 day'
                    AND s.website_id IS NOT NULL
               ) events
              GROUP BY website_id
          )
          SELECT w.id, w.name, w.hosts,
                 ARRAY(SELECT p::int FROM unnest(w.ports) AS p)::int[] AS ports,
                 w.backends::text AS backends,
                 w.config::text AS config,
                 to_char(w.created_at, 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS created_at,
                 to_char(w.updated_at, 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS updated_at,
                 COALESCE(st.requests, 0) AS today_requests,
                 COALESCE(st.bytes, 0)::text AS today_traffic
            FROM websites w
            LEFT JOIN site_stats st ON st.website_id = w.id
           ORDER BY {order}
           LIMIT $2 OFFSET $3"
    );

    let rows = sqlx::query(&sql)
        .bind(tz_offset)
        .bind(list_limit(page_size))
        .bind(offset)
        .fetch_all(state.database.pool())
        .await
        .map_err(internal)?;

    let items: Vec<Value> = rows
        .into_iter()
        .map(|row| {
            Ok(json!({
                "id": row.try_get::<String, _>("id").map_err(internal)?,
                "name": row.try_get::<Option<String>, _>("name").map_err(internal)?,
                "hosts": row.try_get::<Vec<String>, _>("hosts").map_err(internal)?,
                "ports": row.try_get::<Vec<i32>, _>("ports").map_err(internal)?,
                "backends": parse_json(&row.try_get::<String, _>("backends").map_err(internal)?),
                "config": parse_json(&row.try_get::<String, _>("config").map_err(internal)?),
                "created_at": row.try_get::<String, _>("created_at").map_err(internal)?,
                "updated_at": row.try_get::<String, _>("updated_at").map_err(internal)?,
                "today_requests": row.try_get::<i64, _>("today_requests").map_err(internal)?,
                "today_traffic": row.try_get::<String, _>("today_traffic").map_err(internal)?,
            }))
        })
        .collect::<Result<Vec<_>, ApiError>>()?;

    let total: i64 = sqlx::query_scalar("SELECT count(*)::bigint FROM websites")
        .fetch_one(state.database.pool())
        .await
        .map_err(internal)?;

    Ok(Json(json!({
        "items": items,
        "total": total,
        "page": page,
        "page_size": page_size,
    })))
}
async fn certificates(
    State(state): State<AppState>,
    Query(query): Query<PageQuery>,
) -> Result<Json<Value>, ApiError> {
    let (page, page_size, offset) = page_window(query.page, query.page_size);
    let order = order_clause(
        query.sort.as_deref(),
        query.order.as_deref(),
        &[
            ("expires_at", "expires_at"),
            ("created_at", "created_at"),
            ("name", "name"),
        ],
        "expires_at",
    );
    let sql = format!(
        "SELECT id, name, hostnames, email, dns_provider_id, auto_renew, dns_zone, last_error,
                CASE
                    WHEN fullchain IS NULL THEN 'pending'
                    WHEN expires_at IS NOT NULL AND expires_at < now() THEN 'expired'
                    WHEN expires_at IS NOT NULL AND expires_at < now() + interval '30 days' THEN 'expiring'
                    ELSE 'valid'
                END AS status,
                to_char(signing_started_at, 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS signing_started_at,
                issuance_stage,
                to_char(issuance_stage_at, 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS issuance_stage_at,
                to_char(expires_at, 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS expires_at,
                to_char(created_at, 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS created_at
           FROM certificates
          ORDER BY {order}
          LIMIT $1 OFFSET $2"
    );
    let rows = sqlx::query(&sql)
        .bind(list_limit(page_size))
        .bind(offset)
        .fetch_all(state.database.pool())
        .await
        .map_err(internal)?;

    let items: Vec<Value> = rows
        .into_iter()
        .map(|row| {
            Ok(json!({
                "id": row.try_get::<String, _>("id").map_err(internal)?,
                "name": row.try_get::<Option<String>, _>("name").map_err(internal)?,
                "hostnames": row.try_get::<Vec<String>, _>("hostnames").map_err(internal)?,
                "email": row.try_get::<Option<String>, _>("email").map_err(internal)?,
                "dns_provider_id": row.try_get::<Option<String>, _>("dns_provider_id").map_err(internal)?,
                "auto_renew": row.try_get::<bool, _>("auto_renew").map_err(internal)?,
                "dns_zone": row.try_get::<Option<String>, _>("dns_zone").map_err(internal)?,
                "last_error": row.try_get::<Option<String>, _>("last_error").map_err(internal)?,
                "status": row.try_get::<String, _>("status").map_err(internal)?,
                "signing_started_at": row.try_get::<Option<String>, _>("signing_started_at").map_err(internal)?,
                "issuance_stage": row.try_get::<Option<String>, _>("issuance_stage").map_err(internal)?,
                "issuance_stage_at": row.try_get::<Option<String>, _>("issuance_stage_at").map_err(internal)?,
                "expires_at": row.try_get::<Option<String>, _>("expires_at").map_err(internal)?,
                "created_at": row.try_get::<String, _>("created_at").map_err(internal)?,
            }))
        })
        .collect::<Result<Vec<_>, ApiError>>()?;

    let total: i64 = sqlx::query_scalar("SELECT count(*)::bigint FROM certificates")
        .fetch_one(state.database.pool())
        .await
        .map_err(internal)?;

    Ok(Json(json!({
        "items": items,
        "total": total,
        "page": page,
        "page_size": page_size,
    })))
}

#[derive(Debug, Deserialize)]
struct UploadCertificateRequest {
    name: Option<String>,
    hostnames: Option<Vec<String>>,
    fullchain: String,
    private_key: String,
    email: Option<String>,
}

async fn create_certificate(
    State(state): State<AppState>,
    Json(payload): Json<UploadCertificateRequest>,
) -> Result<Json<Value>, ApiError> {
    let uploaded = certificate::upload_certificate(
        &state.database,
        payload.name,
        payload.hostnames,
        payload.fullchain,
        payload.private_key,
        payload.email,
    )
    .await
    .map_err(certificate_error)?;

    Ok(Json(json!({
        "id": uploaded.id,
        "hostnames": uploaded.hostnames,
        "expires_at": uploaded.expires_at,
        "status": "valid",
    })))
}

#[derive(Debug, Deserialize)]
struct IssueCertificateRequest {
    name: Option<String>,
    hostnames: Vec<String>,
    email: Option<String>,
    dns_provider_id: Option<String>,
    dns_zone: Option<String>,
}

async fn issue_certificate(
    State(state): State<AppState>,
    Json(payload): Json<IssueCertificateRequest>,
) -> Result<Json<Value>, ApiError> {
    let id = certificate::create_pending(
        &state.database,
        payload.name,
        payload.hostnames,
        payload.email,
        payload.dns_provider_id,
        payload.dns_zone,
    )
    .await
    .map_err(certificate_error)?;

    certificate::trigger(state.database.clone(), id.clone());
    Ok(Json(json!({ "id": id, "status": "queued" })))
}

async fn reissue_certificate(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    certificate::mark_for_issue(&state.database, &id)
        .await
        .map_err(certificate_error)?;
    certificate::trigger(state.database.clone(), id.clone());
    Ok(Json(json!({ "id": id, "status": "queued" })))
}

async fn delete_certificate(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    match certificate::delete_certificate(&state.database, &id)
        .await
        .map_err(certificate_error)?
    {
        true => Ok(Json(json!({ "deleted": true }))),
        false => Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "certificate not found" })),
        )),
    }
}

async fn dns_providers(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let providers = certificate::list_dns_providers(&state.database)
        .await
        .map_err(certificate_error)?;
    let items: Vec<Value> = providers
        .into_iter()
        .map(|provider| {
            json!({
                "id": provider.id,
                "name": provider.name,
                "domains": provider.domains,
                "kind": provider.kind,
                "from_env": provider.from_env,
            })
        })
        .collect();
    Ok(Json(json!({ "items": items })))
}

#[derive(Debug, Deserialize)]
struct CreateDnsProviderRequest {
    name: Option<String>,
    domains: Vec<String>,
    kind: Option<String>,
    #[serde(default)]
    from_env: bool,
    secret_id: Option<String>,
    secret_key: Option<String>,
}

async fn create_dns_provider(
    State(state): State<AppState>,
    Json(payload): Json<CreateDnsProviderRequest>,
) -> Result<Json<Value>, ApiError> {
    let id = certificate::create_dns_provider(
        &state.database,
        payload.name,
        payload.domains,
        payload.kind,
        payload.from_env,
        payload.secret_id,
        payload.secret_key,
    )
    .await
    .map_err(certificate_error)?;
    Ok(Json(json!({ "id": id })))
}

async fn delete_dns_provider(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    match certificate::delete_dns_provider(&state.database, &id)
        .await
        .map_err(certificate_error)?
    {
        true => Ok(Json(json!({ "deleted": true }))),
        false => Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "DNS provider not found" })),
        )),
    }
}

/// Country-level access distribution for the geographic map. GeoIP is
/// optional; when `GEOIP_MMDB` is not set the response is explicit about it.
async fn geo(
    State(state): State<AppState>,
    Query(query): Query<SummaryQuery>,
) -> Result<Json<Value>, ApiError> {
    // The map supports the dashboard's 24h/7d/30d range and site scope.
    // Historical coverage is bounded by the configured raw-log retention.
    let days = normalize_days(query.days);
    let website_id = query.website_id.as_deref();
    let only_sites = query.only_sites.unwrap_or(false);
    let geo_status = crate::geoip::status();
    let configured = geo_status.configured;
    let mut countries: std::collections::BTreeMap<String, i64> = std::collections::BTreeMap::new();
    let mut provinces: std::collections::BTreeMap<String, i64> = std::collections::BTreeMap::new();
    let mut unknown = 0_i64;

    if configured {
        let rows = sqlx::query(
            "SELECT remote_addr::text AS remote_addr,
                    count(*)::bigint AS requests
               FROM access_request_logs
              WHERE requested_at >= now() - make_interval(days => $1)
                AND ($2::text IS NULL OR website_id = $2)
                AND (NOT $3::boolean OR website_id IS NOT NULL)
              GROUP BY remote_addr",
        )
        .bind(days)
        .bind(website_id)
        .bind(only_sites)
        .fetch_all(state.database.pool())
        .await
        .map_err(internal)?;

        for row in rows {
            let address: String = row.try_get("remote_addr").map_err(internal)?;
            let count: i64 = row.try_get("requests").map_err(internal)?;
            match address.parse::<std::net::IpAddr>() {
                Ok(ip) => match crate::geoip::lookup_region(ip) {
                    Some(region) => {
                        *countries.entry(region.country).or_insert(0) += count;
                        if let Some(province) = region.province {
                            *provinces.entry(province).or_insert(0) += count;
                        }
                    }
                    None => unknown += count,
                },
                Err(_) => unknown += count,
            }
        }
    }

    let nodes = sqlx::query(
        "SELECT id, name, country, city, status,
                (status = 'online' AND last_seen_at >= now() - interval '30 seconds') AS online
           FROM gateways
          ORDER BY last_seen_at DESC NULLS LAST",
    )
    .fetch_all(state.database.pool())
    .await
    .map_err(internal)?;

    let nodes: Vec<Value> = nodes
        .into_iter()
        .map(|row| {
            Ok(json!({
                "id": row.try_get::<String, _>("id").map_err(internal)?,
                "name": row.try_get::<Option<String>, _>("name").map_err(internal)?,
                "country": row.try_get::<Option<String>, _>("country").map_err(internal)?,
                "city": row.try_get::<Option<String>, _>("city").map_err(internal)?,
                "status": row.try_get::<String, _>("status").map_err(internal)?,
                "online": row.try_get::<bool, _>("online").map_err(internal)?,
            }))
        })
        .collect::<Result<Vec<_>, ApiError>>()?;

    Ok(Json(json!({
        "configured": configured,
        "source": geo_status.source,
        "database_date": geo_status.database_date,
        "databases": {
            "mmdb": geo_status.mmdb,
            "xdb_v4": geo_status.xdb_v4,
            "xdb_v6": geo_status.xdb_v6,
        },
        "days": days,
        "retention_days": state.raw_retention_days,
        "countries": countries,
        "provinces": provinces,
        "unknown": unknown,
        "nodes": nodes,
    })))
}

#[derive(Debug, Deserialize)]
struct GatewayQuery {
    page: Option<i64>,
    page_size: Option<i64>,
    sort: Option<String>,
    order: Option<String>,
    /// Only include nodes with a heartbeat inside this many days. Defaults to
    /// 7; 0 disables the filter so the panel can show the whole history.
    active_days: Option<i64>,
}

async fn gateways(
    State(state): State<AppState>,
    Query(query): Query<GatewayQuery>,
) -> Result<Json<Value>, ApiError> {
    let (page, page_size, offset) = page_window(query.page, query.page_size);
    // int4: the parameter is inferred as integer by make_interval(days => $1).
    let active_days = query.active_days.unwrap_or(7).clamp(0, 3650) as i32;
    let order = order_clause(
        query.sort.as_deref(),
        query.order.as_deref(),
        &[
            ("last_seen_at", "last_seen_at"),
            ("started_at", "started_at"),
            ("name", "name"),
            ("status", "status"),
        ],
        "last_seen_at",
    );
    let sql = format!(
        "SELECT id, name, country, city, version, status,
                to_char(last_seen_at, 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS last_seen_at,
                to_char(started_at, 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS started_at,
                (status = 'online' AND last_seen_at >= now() - interval '30 seconds') AS online
           FROM gateways
          WHERE $1 = 0 OR last_seen_at >= now() - make_interval(days => $1)
          ORDER BY {order}
          LIMIT $2 OFFSET $3"
    );
    let rows = sqlx::query(&sql)
        .bind(active_days)
        .bind(list_limit(page_size))
        .bind(offset)
        .fetch_all(state.database.pool())
        .await
        .map_err(internal)?;

    let items: Vec<Value> = rows
        .into_iter()
        .map(|row| {
            Ok(json!({
                "id": row.try_get::<String, _>("id").map_err(internal)?,
                "name": row.try_get::<Option<String>, _>("name").map_err(internal)?,
                "country": row.try_get::<Option<String>, _>("country").map_err(internal)?,
                "city": row.try_get::<Option<String>, _>("city").map_err(internal)?,
                "version": row.try_get::<Option<String>, _>("version").map_err(internal)?,
                "status": row.try_get::<String, _>("status").map_err(internal)?,
                "last_seen_at": row.try_get::<Option<String>, _>("last_seen_at").map_err(internal)?,
                "started_at": row.try_get::<Option<String>, _>("started_at").map_err(internal)?,
                "online": row.try_get::<bool, _>("online").map_err(internal)?,
            }))
        })
        .collect::<Result<Vec<_>, ApiError>>()?;

    let total: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint
           FROM gateways
          WHERE $1 = 0 OR last_seen_at >= now() - make_interval(days => $1)",
    )
    .bind(active_days)
    .fetch_one(state.database.pool())
    .await
    .map_err(internal)?;

    Ok(Json(json!({
        "items": items,
        "total": total,
        "page": page,
        "page_size": page_size,
        "active_days": active_days,
    })))
}

#[derive(Debug, Deserialize)]
struct LogQuery {
    limit: Option<i64>,
    page: Option<i64>,
    sort: Option<String>,
    order: Option<String>,
    /// Exact response status code.
    status: Option<i32>,
    /// Case-insensitive exact Host match.
    host: Option<String>,
    /// Exact client address.
    remote_addr: Option<String>,
    /// Case-insensitive substring match on the request path.
    path: Option<String>,
    website_id: Option<String>,
    /// true/1: requests whose Host matched no site (website_id IS NULL).
    #[serde(default, deserialize_with = "deserialize_optional_bool")]
    invalid_host: Option<bool>,
    /// Request header name; keeps rows where the JSONB object has that key.
    header: Option<String>,
    /// true: only WAF-rejected rows; false: only rows without a WAF marker.
    #[serde(default, deserialize_with = "deserialize_optional_bool")]
    blocked: Option<bool>,
    /// WAF reason filter: ip, ua or cc (implies a WAF-rejected row).
    waf: Option<String>,
    /// RFC 3339 lower/upper bounds on requested_at.
    from: Option<String>,
    to: Option<String>,
}

async fn logs(
    State(state): State<AppState>,
    Query(query): Query<LogQuery>,
) -> Result<Json<Value>, ApiError> {
    let page_size = query.limit.unwrap_or(50).clamp(1, 500);
    let (page, _, offset) = page_window(query.page, Some(page_size));
    let order = order_clause(
        query.sort.as_deref(),
        query.order.as_deref(),
        &[
            ("requested_at", "r.requested_at"),
            ("status", "s.status"),
            ("host", "r.host"),
            ("remote_addr", "r.remote_addr"),
        ],
        "r.requested_at",
    );
    let from = parse_time_filter(query.from.as_deref(), "from")?;
    let to = parse_time_filter(query.to.as_deref(), "to")?;

    // count(*) OVER () gives the filtered total in the same scan, so the
    // response stays one round-trip even with the optional filters.
    let mut sql = QueryBuilder::<Postgres>::new(
        "SELECT r.id, r.host, r.method, r.path, r.remote_addr, r.http_version,
                r.website_id,
                r.headers::text AS request_headers,
                r.body_length::text AS request_size,
                to_char(r.requested_at, 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS requested_at,
                s.status::int AS status,
                s.headers::text AS response_headers,
                s.headers->>'x-webgateway-waf' AS waf_reason,
                s.body_length::text AS response_size,
                count(*) OVER () AS total_count
           FROM access_request_logs r
           LEFT JOIN access_response_logs s ON s.id = r.id
          WHERE TRUE",
    );

    if let Some(status) = query.status {
        // Drive the filter from the response (status, responsed_at) index and
        // then look requests up by id. A plain "s.status = $n" join makes the
        // planner scan every request partition and probe responses instead,
        // which is orders of magnitude slower on a large log table.
        sql.push(" AND r.id = ANY (ARRAY(SELECT id FROM access_response_logs WHERE status = (")
            .push_bind(status)
            .push("::int)::uint2))");
    }
    if let Some(host) = trimmed(query.host.as_deref()) {
        sql.push(" AND lower(r.host) = lower(")
            .push_bind(host)
            .push(")");
    }
    if let Some(remote_addr) = trimmed(query.remote_addr.as_deref()) {
        sql.push(" AND r.remote_addr = ")
            .push_bind(remote_addr.to_string());
    }
    if let Some(path) = trimmed(query.path.as_deref()) {
        sql.push(" AND r.path ILIKE ")
            .push_bind(format!("%{path}%"));
    }
    if let Some(website_id) = trimmed(query.website_id.as_deref()) {
        sql.push(" AND r.website_id = ")
            .push_bind(website_id.to_string());
    }
    match query.invalid_host {
        Some(true) => {
            sql.push(" AND r.website_id IS NULL");
        }
        Some(false) => {
            sql.push(" AND r.website_id IS NOT NULL");
        }
        None => {}
    }
    if let Some(header) = trimmed(query.header.as_deref()) {
        sql.push(" AND r.headers ? ")
            .push_bind(header.to_ascii_lowercase());
    }
    if let Some(reason) = trimmed(query.waf.as_deref()) {
        if !matches!(reason, "ip" | "ua" | "cc") {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "waf must be ip, ua or cc" })),
            ));
        }
        sql.push(" AND s.headers->>'x-webgateway-waf' = ")
            .push_bind(reason.to_string());
    }
    match query.blocked {
        Some(true) => {
            sql.push(" AND s.headers ? 'x-webgateway-waf'");
        }
        Some(false) => {
            sql.push(" AND NOT (s.headers ? 'x-webgateway-waf')");
        }
        None => {}
    }
    if let Some(from) = from {
        sql.push(" AND r.requested_at >= ")
            .push_bind(from)
            .push("::timestamptz");
    }
    if let Some(to) = to {
        sql.push(" AND r.requested_at <= ")
            .push_bind(to)
            .push("::timestamptz");
    }
    sql.push(" ORDER BY ").push(order);
    sql.push(" LIMIT ").push_bind(page_size);
    sql.push(" OFFSET ").push_bind(offset);

    let rows = sql
        .build()
        .fetch_all(state.database.pool())
        .await
        .map_err(internal)?;

    let mut total = 0_i64;
    let mut items = Vec::with_capacity(rows.len());
    for row in rows {
        total = row.try_get("total_count").map_err(internal)?;
        let remote_addr: String = row.try_get("remote_addr").map_err(internal)?;
        let geo = remote_addr
            .parse::<std::net::IpAddr>()
            .ok()
            .and_then(crate::geoip::lookup_region)
            .map(|region| {
                json!({
                    "country": region.country,
                    "country_name": region.country_name,
                    "province": region.province,
                    "city": region.city,
                    "isp": region.isp,
                })
            });
        items.push(json!({
            "id": row.try_get::<String, _>("id").map_err(internal)?,
            "host": row.try_get::<String, _>("host").map_err(internal)?,
            "method": row.try_get::<String, _>("method").map_err(internal)?,
            "path": row.try_get::<String, _>("path").map_err(internal)?,
            "remote_addr": remote_addr,
            "geo": geo,
            "waf_reason": row.try_get::<Option<String>, _>("waf_reason").map_err(internal)?,
            "http_version": row.try_get::<String, _>("http_version").map_err(internal)?,
            "website_id": row.try_get::<Option<String>, _>("website_id").map_err(internal)?,
            "request_headers": row
                .try_get::<Option<String>, _>("request_headers")
                .map_err(internal)?
                .map(|raw| parse_json(&raw))
                .unwrap_or(Value::Null),
            "response_headers": row
                .try_get::<Option<String>, _>("response_headers")
                .map_err(internal)?
                .map(|raw| parse_json(&raw))
                .unwrap_or(Value::Null),
            "request_size": row.try_get::<String, _>("request_size").map_err(internal)?,
            "response_size": row.try_get::<Option<String>, _>("response_size").map_err(internal)?,
            "requested_at": row.try_get::<String, _>("requested_at").map_err(internal)?,
            "status": row.try_get::<Option<i32>, _>("status").map_err(internal)?,
        }));
    }

    let geo_status = crate::geoip::status();
    Ok(Json(json!({
        "items": items,
        "total": total,
        "page": page,
        "page_size": page_size,
        "geo_configured": geo_status.configured,
        "geo_source": geo_status.source,
        "geo_database_date": geo_status.database_date,
    })))
}

#[derive(Debug, Deserialize)]
struct WafSummaryQuery {
    days: Option<i64>,
}

/// WAF/CC rejection counts per reason and per site for the requested window.
/// Driven by the X-WebGateway-WAF response marker written by the gateway.
async fn waf_summary(
    State(state): State<AppState>,
    Query(query): Query<WafSummaryQuery>,
) -> Result<Json<Value>, ApiError> {
    let days = normalize_days(query.days);
    let rows = sqlx::query(
        "SELECT r.website_id,
                s.headers->>'x-webgateway-waf' AS reason,
                count(*)::bigint AS count
           FROM access_request_logs r
           JOIN access_response_logs s ON s.id = r.id
          WHERE r.requested_at >= now() - make_interval(days => $1)
            AND s.responsed_at >= now() - make_interval(days => $1)
            AND r.website_id IS NOT NULL
            AND EXISTS (SELECT 1 FROM websites w WHERE w.id = r.website_id)
            AND s.headers ? 'x-webgateway-waf'
          GROUP BY 1, 2",
    )
    .bind(days)
    .fetch_all(state.database.pool())
    .await
    .map_err(internal)?;

    let mut totals = [0_i64; 3];
    let mut sites: std::collections::BTreeMap<String, [i64; 3]> = std::collections::BTreeMap::new();
    for row in rows {
        let website_id: String = row.try_get("website_id").map_err(internal)?;
        let reason: Option<String> = row.try_get("reason").map_err(internal)?;
        let count: i64 = row.try_get("count").map_err(internal)?;
        let index = match reason.as_deref() {
            Some("ip") => 0,
            Some("ua") => 1,
            Some("cc") => 2,
            _ => continue,
        };
        totals[index] = totals[index].saturating_add(count);
        let entry = sites.entry(website_id).or_insert([0; 3]);
        entry[index] = entry[index].saturating_add(count);
    }

    let totals_json = json!({
        "ip": totals[0],
        "ua": totals[1],
        "cc": totals[2],
        "total": totals.iter().sum::<i64>(),
    });
    let mut sites_json = serde_json::Map::new();
    for (id, counts) in sites {
        sites_json.insert(
            id,
            json!({
                "ip": counts[0],
                "ua": counts[1],
                "cc": counts[2],
                "total": counts.iter().sum::<i64>(),
            }),
        );
    }

    Ok(Json(json!({
        "days": days,
        "totals": totals_json,
        "sites": sites_json,
    })))
}

#[derive(Debug, Deserialize)]
struct AcmeProxyRequest {
    url: Option<String>,
}

async fn get_acme_proxy(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let sealed: Option<String> = sqlx::query_scalar(
        "SELECT value ->> 'url' FROM configurations WHERE key = 'acme_http_proxy'",
    )
    .fetch_optional(state.database.pool())
    .await
    .map_err(internal)?;
    let url = match sealed {
        Some(value) => Some(shared::crypto::open(&value).map_err(internal)?),
        None => None,
    };
    Ok(Json(json!({ "url": url })))
}

async fn put_acme_proxy(
    State(state): State<AppState>,
    Json(payload): Json<AcmeProxyRequest>,
) -> Result<Json<Value>, ApiError> {
    let url = payload
        .url
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    if let Some(value) = &url {
        let parsed = url::Url::parse(value).map_err(bad_request)?;
        if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
            return Err(bad_request("proxy URL must be http(s) with a host"));
        }
    }
    match &url {
        Some(value) => {
            let sealed = shared::crypto::seal(value).map_err(internal)?;
            sqlx::query(
                "INSERT INTO configurations (key, value)
                 VALUES ('acme_http_proxy', jsonb_build_object('url', $1::text))
                 ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value",
            )
            .bind(&sealed)
            .execute(state.database.pool())
            .await
            .map_err(internal)?;
        }
        None => {
            sqlx::query("DELETE FROM configurations WHERE key = 'acme_http_proxy'")
                .execute(state.database.pool())
                .await
                .map_err(internal)?;
        }
    }
    Ok(Json(json!({ "url": url })))
}

fn parse_json(raw: &str) -> Value {
    serde_json::from_str(raw).unwrap_or(Value::Null)
}

fn not_found(resource: &str) -> ApiError {
    (
        StatusCode::NOT_FOUND,
        Json(json!({ "error": format!("{resource} not found") })),
    )
}

fn bad_request(message: impl std::fmt::Display) -> ApiError {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({ "error": message.to_string() })),
    )
}

/// Validation failures keep their message (they are actionable for the
/// caller); database failures are logged and redacted.
fn auth_error(error: anyhow::Error) -> ApiError {
    if contains_sqlx(&error) {
        return internal(format!("{error:#}"));
    }
    bad_request(error.to_string())
}

/// ACME and certificate validation errors are returned to the operator, but
/// database failures are redacted like every other internal error.
fn certificate_error(error: anyhow::Error) -> ApiError {
    if contains_sqlx(&error) {
        return internal(format!("{error:#}"));
    }
    event!(Level::WARN, error = %format!("{error:#}"), "certificate API request failed");
    (
        StatusCode::BAD_REQUEST,
        Json(json!({ "error": error.to_string() })),
    )
}

type ApiError = (StatusCode, Json<Value>);

/// Log the full error, then return a generic response plus a correlation id.
fn internal(error: impl std::fmt::Display) -> ApiError {
    crate::metrics::record_api_error();
    let error_id = error_id();
    event!(
        Level::ERROR,
        error = %error,
        error_id = %error_id,
        "dashboard request failed"
    );
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({
            "error": "internal server error",
            "error_id": error_id,
        })),
    )
}

fn contains_sqlx(error: &anyhow::Error) -> bool {
    error
        .chain()
        .any(|cause| cause.downcast_ref::<sqlx::Error>().is_some())
}

fn error_id() -> String {
    let mut bytes = [0u8; 8];
    if getrandom::fill(&mut bytes).is_err() {
        return "unknown".to_string();
    }
    data_encoding::HEXLOWER.encode(&bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paginates_and_builds_safe_order_clauses() {
        assert_eq!(page_window(None, None), (1, 0, 0));
        assert_eq!(page_window(Some(0), Some(50)), (1, 50, 0));
        assert_eq!(page_window(Some(3), Some(50)), (3, 50, 100));
        assert_eq!(page_window(Some(2), Some(0)), (2, 0, 0));
        assert_eq!(page_window(Some(2), Some(999)), (2, 500, 500));

        let allowed = [("name", "w.name"), ("updated_at", "w.updated_at")];
        assert_eq!(
            order_clause(None, None, &allowed, "w.updated_at"),
            "w.updated_at DESC"
        );
        assert_eq!(
            order_clause(Some("name"), Some("asc"), &allowed, "w.updated_at"),
            "w.name ASC"
        );
        assert_eq!(
            order_clause(Some("name; drop table"), None, &allowed, "w.updated_at"),
            "w.updated_at DESC"
        );
    }

    #[test]
    fn compares_tokens_in_constant_time() {
        assert!(constant_time_eq(b"secret", b"secret"));
        assert!(!constant_time_eq(b"secret", b"secreT"));
        assert!(!constant_time_eq(b"secret", b"secret-longer"));
        assert!(constant_time_eq(b"", b""));
    }

    #[test]
    fn matches_any_rotating_service_token() {
        let tokens = vec!["old-token".to_string(), "new-token".to_string()];
        assert!(is_service_token(&tokens, "old-token"));
        assert!(is_service_token(&tokens, "new-token"));
        assert!(!is_service_token(&tokens, "other"));
        assert!(!is_service_token(&[], "old-token"));
    }

    #[test]
    fn reads_the_session_cookie() {
        let mut headers = HeaderMap::new();
        assert_eq!(session_token(&headers), None);
        headers.insert(
            header::COOKIE,
            HeaderValue::from_static("theme=dark; wg_session=abc.def.ghi"),
        );
        assert_eq!(session_token(&headers), Some("abc.def.ghi"));
        headers.insert(header::COOKIE, HeaderValue::from_static("theme=dark"));
        assert_eq!(session_token(&headers), None);
    }

    #[test]
    fn builds_secure_session_cookies_only_over_tls() {
        let cookie = session_cookie("jwt", 600, false);
        assert!(cookie.starts_with("wg_session=jwt;"));
        assert!(cookie.contains("Path=/"));
        assert!(cookie.contains("HttpOnly"));
        assert!(cookie.contains("SameSite=Strict"));
        assert!(cookie.contains("Max-Age=600"));
        assert!(!cookie.contains("Secure"));
        assert!(session_cookie("jwt", 600, true).ends_with("; Secure"));

        let cleared = cleared_session_cookie(true);
        assert!(cleared.contains("Max-Age=0"));
        assert!(cleared.ends_with("; Secure"));
    }

    #[test]
    fn detects_https_behind_a_proxy() {
        let mut headers = HeaderMap::new();
        assert!(!is_https(&headers));
        headers.insert("x-forwarded-proto", HeaderValue::from_static("https"));
        assert!(is_https(&headers));
        headers.insert("x-forwarded-proto", HeaderValue::from_static("http"));
        assert!(!is_https(&headers));
    }

    #[test]
    fn openapi_document_covers_the_console_api() {
        let document: Value =
            serde_json::from_str(include_str!("../openapi.json")).expect("OpenAPI JSON must parse");
        assert_eq!(document["openapi"], "3.1.0");
        assert_eq!(
            document["components"]["securitySchemes"]["cookieAuth"]["name"],
            "wg_session"
        );
        assert!(document["paths"]["/api/websites/{id}"]["get"].is_object());
        assert!(document["paths"]["/api/websites/{id}/assets/{path}"]["put"].is_object());
        for path in ["move", "copy", "delete"] {
            assert!(
                document["paths"][format!("/api/websites/{{id}}/assets/{path}")]["post"]
                    .is_object(),
                "missing asset {path} endpoint"
            );
        }
        assert!(document["paths"]["/api/openapi.json"]["get"].is_object());
        assert!(document["paths"]["/api/waf/summary"]["get"].is_object());
        assert!(document["components"]["schemas"]["WafSummary"].is_object());
        // Access-log geolocation is part of the contract, not an opaque object.
        for name in [
            "GeoLocation",
            "AccessLog",
            "AccessLogPage",
            "GeoNode",
            "GeoSummary",
        ] {
            assert!(
                document["components"]["schemas"][name].is_object(),
                "missing schema {name}"
            );
        }
        assert_eq!(
            document["paths"]["/api/logs"]["get"]["responses"]["200"]["content"]["application/json"]
                ["schema"]["$ref"],
            "#/components/schemas/AccessLogPage"
        );
        assert_eq!(
            document["paths"]["/api/geo"]["get"]["responses"]["200"]["content"]["application/json"]
                ["schema"]["$ref"],
            "#/components/schemas/GeoSummary"
        );
    }

    #[test]
    fn adds_hardening_headers() {
        let mut headers = HeaderMap::new();
        apply_security_headers(&mut headers, true, "/api/summary");
        assert_eq!(
            headers.get(header::X_CONTENT_TYPE_OPTIONS).unwrap(),
            "nosniff"
        );
        assert_eq!(
            headers.get(header::CONTENT_SECURITY_POLICY).unwrap(),
            API_CSP
        );
        assert!(headers.get(header::STRICT_TRANSPORT_SECURITY).is_some());
        assert_eq!(headers.get(header::CACHE_CONTROL).unwrap(), "no-store");

        let mut plain = HeaderMap::new();
        apply_security_headers(&mut plain, false, "/api/summary");
        assert!(plain.get(header::STRICT_TRANSPORT_SECURITY).is_none());
    }

    #[test]
    fn html_gets_the_panel_csp_and_keeps_its_cache_policy() {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/html; charset=utf-8"),
        );
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        apply_security_headers(&mut headers, false, "/");
        assert_eq!(
            headers.get(header::CONTENT_SECURITY_POLICY).unwrap(),
            PANEL_CSP
        );
        assert!(PANEL_CSP.contains("script-src 'self'"));
        assert_eq!(headers.get(header::CACHE_CONTROL).unwrap(), "no-store");

        let mut asset = HeaderMap::new();
        asset.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/javascript; charset=utf-8"),
        );
        asset.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("public, max-age=31536000, immutable"),
        );
        apply_security_headers(&mut asset, false, "/assets/app.js");
        assert_eq!(
            asset.get(header::CACHE_CONTROL).unwrap(),
            "public, max-age=31536000, immutable"
        );
    }

    #[test]
    fn pdf_site_assets_may_be_framed_same_origin() {
        let mut pdf = HeaderMap::new();
        pdf.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/pdf"),
        );
        apply_security_headers(&mut pdf, false, "/api/websites/site-1/assets/docs/a.pdf");
        assert_eq!(pdf.get(header::X_FRAME_OPTIONS).unwrap(), "SAMEORIGIN");
        assert_eq!(
            pdf.get(header::CONTENT_SECURITY_POLICY).unwrap(),
            ASSET_PDF_CSP
        );

        // Uploaded HTML is still never frameable from the console.
        let mut html = HeaderMap::new();
        html.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/html; charset=utf-8"),
        );
        apply_security_headers(&mut html, false, "/api/websites/site-1/assets/a.html");
        assert_eq!(html.get(header::X_FRAME_OPTIONS).unwrap(), "DENY");
        assert_eq!(html.get(header::CONTENT_SECURITY_POLICY).unwrap(), API_CSP);
    }

    #[test]
    fn rejects_static_path_traversal() {
        let root = FsPath::new("/srv/panel");
        assert_eq!(
            safe_join(root, "assets/app.js"),
            Some(PathBuf::from("/srv/panel/assets/app.js"))
        );
        assert_eq!(safe_join(root, "/"), None);
        assert_eq!(safe_join(root, ".."), None);
        assert_eq!(safe_join(root, "assets/../../etc/passwd"), None);
        assert_eq!(safe_join(root, "assets\\windows.js"), None);
    }

    #[test]
    fn maps_static_content_types() {
        assert_eq!(
            content_type(FsPath::new("index.html")),
            "text/html; charset=utf-8"
        );
        assert_eq!(
            content_type(FsPath::new("app.js")),
            "text/javascript; charset=utf-8"
        );
        assert_eq!(content_type(FsPath::new("logo.svg")), "image/svg+xml");
        assert_eq!(content_type(FsPath::new("font.woff2")), "font/woff2");
        assert_eq!(
            content_type(FsPath::new("blob.bin")),
            "application/octet-stream"
        );
    }

    #[test]
    fn clamps_timezone_offsets() {
        assert_eq!(normalize_tz_offset(None), 0);
        assert_eq!(normalize_tz_offset(Some(480)), 480);
        assert_eq!(normalize_tz_offset(Some(-300)), -300);
        assert_eq!(normalize_tz_offset(Some(5000)), 840);
        assert_eq!(normalize_tz_offset(Some(-5000)), -840);
    }

    #[test]
    fn validates_log_time_filters() {
        assert_eq!(parse_time_filter(None, "from").unwrap(), None);
        assert_eq!(parse_time_filter(Some("   "), "from").unwrap(), None);
        let parsed = parse_time_filter(Some("2026-12-04T10:00:00Z"), "from").unwrap();
        assert!(parsed.is_some());
        assert!(parse_time_filter(Some("not-a-time"), "from").is_err());
    }

    #[test]
    fn redacts_internal_errors() {
        let (status, body) = internal(sqlx::Error::RowNotFound);
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        let text = body.0.to_string();
        assert!(text.contains("internal server error"));
        assert!(text.contains("error_id"));
        assert!(!text.contains("RowNotFound"));
    }

    #[test]
    fn keeps_validation_errors_but_redacts_database_errors() {
        let (status, body) = auth_error(anyhow::anyhow!("username already exists"));
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(body.0.to_string().contains("username already exists"));

        let database =
            anyhow::Error::from(sqlx::Error::RowNotFound).context("failed to load the user");
        let (status, body) = auth_error(database);
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert!(!body.0.to_string().contains("failed to load"));
    }

    /// Build the real router once so axum rejects conflicting routes at test
    /// time. Requires only a reachable database, no schema.
    #[tokio::test]
    async fn builds_the_router_with_version_history_routes() -> anyhow::Result<()> {
        let Some(url) = std::env::var("DATABASE_URL")
            .ok()
            .filter(|url| !url.trim().is_empty())
        else {
            eprintln!("skipping router construction test: DATABASE_URL is not set");
            return Ok(());
        };
        let database = Database::connect(&shared::database::DatabaseConfig {
            url,
            ..Default::default()
        })
        .await?;
        let _router = router(
            database.clone(),
            vec!["service-token".to_string()],
            600,
            7,
            None,
        );
        database.pool().close().await;
        Ok(())
    }
}
