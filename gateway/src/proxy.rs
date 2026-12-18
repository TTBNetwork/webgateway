//! HTTP reverse proxy.

use std::{
    collections::HashMap,
    convert::Infallible,
    net::{IpAddr, SocketAddr},
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    task::{Context as TaskContext, Poll},
    time::Duration,
};

use anyhow::Context;
use bytes::Bytes;
use http::{
    HeaderMap, HeaderName, HeaderValue, Request, Response, StatusCode, Uri, Version, header,
};
use http_body::{Body, Frame, SizeHint};
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Incoming;
use percent_encoding::percent_decode_str;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tracing::{Level, event};

use crate::access;
use crate::cache::{CacheConfig, CachedResponse};
use crate::error_page::Presentation;
use crate::state::{
    AppState, Asset, Backend, BoxError, CacheFlightGuard, GatewayBody, MatchContext, Site,
};

pub type ProxyBody = GatewayBody;

/// An HTTP/3 request whose body may still be streaming from the client.
pub struct H3Request {
    pub method: http::Method,
    pub uri: Uri,
    pub version: Version,
    pub headers: HeaderMap,
    pub body: GatewayBody,
    pub peer: SocketAddr,
}

const RATE_LIMIT_BODY: &str = "Too Many Requests";

const HOP_BY_HOP: &[&str] = &[
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];

pub async fn handle(
    state: Arc<AppState>,
    request: Request<Incoming>,
    peer: SocketAddr,
    scheme: &'static str,
    proxy_source: Option<SocketAddr>,
) -> Response<ProxyBody> {
    crate::metrics::record_request();
    let _inflight = crate::metrics::InFlightGuard::new();
    let error_presentation = Presentation::from_headers(request.headers());
    if request.method() == http::Method::CONNECT {
        return crate::upgrade::handle_connect(state, request, peer, proxy_source).await;
    }
    if crate::upgrade::is_websocket(&request) {
        return crate::upgrade::handle_websocket(state, request, peer, scheme, proxy_source).await;
    }

    let raw_host = request_host(&request);
    let path = request
        .uri()
        .path_and_query()
        .map(|value| value.as_str().to_string())
        .unwrap_or_else(|| "/".to_string());
    let method_label = request.method().as_str().to_string();
    let user_agent = request
        .headers()
        .get(header::USER_AGENT)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let grpc = is_grpc(request.headers());
    let request_version = request.version();
    let mut request_log = crate::access::RequestLog {
        id: crate::access::next_id(),
        host: raw_host.clone(),
        method: method_label.clone(),
        path: path.clone(),
        headers: crate::access::headers_json(request.headers()),
        http_version: crate::access::version_label(request_version),
        remote_addr: peer.ip().to_string(),
        body_length: crate::access::content_length(request.headers()),
        website_id: None,
    };

    let Some(site) = state
        .routing
        .read()
        .expect("routing lock poisoned")
        .lookup(&raw_host)
    else {
        log_event(
            &state,
            &request_log,
            StatusCode::NOT_FOUND,
            &HeaderMap::new(),
            Some(9),
            request_version,
        );
        return text_response(
            StatusCode::NOT_FOUND,
            "Not Found",
            &state,
            error_presentation,
        );
    };

    let client_ip = site
        .client_ip
        .resolve(peer, proxy_source, request.headers());
    request_log.remote_addr = client_ip.to_string();
    request_log.website_id = Some(site.id.clone());

    if let Some(response) = waf_response(
        &state,
        &site,
        &request_log,
        client_ip,
        user_agent.as_deref(),
        request_version,
        error_presentation,
    ) {
        return response;
    }

    if let Some(response) = rate_limit_response(
        &state,
        &request_log,
        client_ip,
        request_version,
        error_presentation,
    ) {
        return response;
    }

    if let Some(length) = request
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())
        && length > state.max_request_body_bytes()
    {
        event!(
            Level::WARN,
            length,
            limit = state.max_request_body_bytes(),
            "request body exceeds the configured limit"
        );
        log_event(
            &state,
            &request_log,
            StatusCode::PAYLOAD_TOO_LARGE,
            &HeaderMap::new(),
            Some(15),
            request_version,
        );
        return text_response(
            StatusCode::PAYLOAD_TOO_LARGE,
            "Payload Too Large",
            &state,
            error_presentation,
        );
    }

    // Explicit rewrites take precedence over static assets; otherwise a
    // request that matches a backend rule is routed upstream instead of being
    // masked by the SPA index.
    let rewritten_uri = site.rewrite_uri(request.method().as_str(), request.uri());
    let effective_uri = rewritten_uri
        .clone()
        .unwrap_or_else(|| request.uri().clone());
    let effective_path = effective_uri.path().to_string();
    let effective_query = effective_uri.query().map(str::to_string);
    let backend_context = crate::state::MatchContext {
        path: &effective_path,
        query: effective_query.as_deref(),
        method: &method_label,
        user_agent: user_agent.as_deref(),
    };
    let backend_route =
        rewritten_uri.is_some() || site.has_explicit_backend_route(&backend_context);

    if rewritten_uri.is_none()
        && let Some(response) =
            static_response(&state, &site, &request_log, &request, backend_route).await
    {
        return response;
    }

    let cache_lookup_key = cache_key_for(&raw_host, request.uri());
    let cache_lookup = cache_lookup_allowed(&site.cache, request.method(), request.headers());
    // Only GET responses are stored; HEAD requests are answered from them.
    let request_cacheable = cache_lookup && request.method() == http::Method::GET;
    let cache_request_headers = request.headers().clone();

    if cache_lookup && let Some(cached) = state.cache.get(&cache_lookup_key, &cache_request_headers)
    {
        if cached.stale {
            spawn_cache_refresh(
                state.clone(),
                site.clone(),
                raw_host.clone(),
                request.uri().clone(),
                cache_request_headers.clone(),
                cache_lookup_key.clone(),
                scheme,
                client_ip,
            );
        }
        return cache_hit_response(
            &state,
            &request_log,
            cached.response,
            request.headers(),
            request_version,
            method_label == "HEAD",
        );
    }

    // Coalesce concurrent misses for the same cache key. A follower waits for
    // the leader to fill the cache, then re-checks it; if the leader failed it
    // proceeds upstream normally.
    let mut cache_flight_guard = None;
    if cache_lookup {
        let (mut flight, leader) = state.begin_cache_flight(&cache_lookup_key);
        if leader {
            cache_flight_guard = Some(CacheFlightGuard::new(
                state.clone(),
                cache_lookup_key.clone(),
            ));
        } else if tokio::time::timeout(Duration::from_secs(5), flight.changed())
            .await
            .is_ok()
            && let Some(cached) = state.cache.get(&cache_lookup_key, &cache_request_headers)
        {
            if cached.stale {
                spawn_cache_refresh(
                    state.clone(),
                    site.clone(),
                    raw_host.clone(),
                    request.uri().clone(),
                    cache_request_headers.clone(),
                    cache_lookup_key.clone(),
                    scheme,
                    client_ip,
                );
            }
            return cache_hit_response(
                &state,
                &request_log,
                cached.response,
                request.headers(),
                request_version,
                method_label == "HEAD",
            );
        }
    }
    let _cache_flight_guard = cache_flight_guard;

    let Some(backend) = site.next_backend(&backend_context, Some(&state.backend_health)) else {
        log_event(
            &state,
            &request_log,
            StatusCode::BAD_GATEWAY,
            &HeaderMap::new(),
            Some(11),
            request_version,
        );
        return text_response(
            StatusCode::BAD_GATEWAY,
            "Bad Gateway",
            &state,
            error_presentation,
        );
    };

    let upstream_uri = match build_upstream_uri(backend, &effective_uri) {
        Ok(uri) => uri,
        Err(error) => {
            event!(Level::ERROR, %error, "failed to build the upstream uri");
            log_event(
                &state,
                &request_log,
                StatusCode::BAD_GATEWAY,
                &HeaderMap::new(),
                Some(11),
                request_version,
            );
            return text_response(
                StatusCode::BAD_GATEWAY,
                "Bad Gateway",
                &state,
                error_presentation,
            );
        }
    };

    let mut headers = request.headers().clone();
    remove_hop_by_hop(&mut headers);
    if grpc {
        // gRPC requires TE: trailers, but TE is on the hop-by-hop list.
        headers.insert(header::TE, HeaderValue::from_static("trailers"));
    }

    // Keep the original Host unless the site proxy headers override it.
    if !raw_host.is_empty()
        && let Ok(value) = HeaderValue::from_str(&raw_host)
    {
        headers.insert(header::HOST, value);
    }
    site.headers
        .apply(&mut headers, &raw_host, scheme, client_ip);

    let method = request.method().clone();
    let body_limit = usize::try_from(state.max_request_body_bytes()).unwrap_or(usize::MAX);
    // Count bytes as the upstream consumes them; the access-log row keeps the
    // larger of the declared Content-Length and the actual count.
    let request_bytes = Arc::new(AtomicU64::new(0));
    let body = CountingBody {
        inner: Limited::new(request.into_body(), body_limit).boxed(),
        bytes: request_bytes.clone(),
    }
    .boxed();

    let mut upstream_request = match Request::builder()
        .method(method)
        .uri(upstream_uri)
        .version(if grpc {
            Version::HTTP_2
        } else {
            Version::HTTP_11
        })
        .body(body)
    {
        Ok(request) => request,
        Err(error) => {
            event!(Level::ERROR, %error, "failed to build the upstream request");
            log_event(
                &state,
                &request_log,
                StatusCode::BAD_GATEWAY,
                &HeaderMap::new(),
                Some(11),
                request_version,
            );
            return text_response(
                StatusCode::BAD_GATEWAY,
                "Bad Gateway",
                &state,
                error_presentation,
            );
        }
    };
    *upstream_request.headers_mut() = headers;
    let upstream_clients = state.clients_for(&site);

    let upstream_response = if grpc {
        // gRPC streams can be long-lived; do not apply the HTTP timeout here.
        match upstream_clients.grpc_client.request(upstream_request).await {
            Ok(response) => {
                crate::health::record_passive(&state, &site, backend, true);
                response
            }
            Err(error) => {
                crate::health::record_passive(&state, &site, backend, false);
                event!(Level::WARN, %error, "gRPC upstream request failed");
                log_event(
                    &state,
                    &request_log,
                    StatusCode::BAD_GATEWAY,
                    &HeaderMap::new(),
                    Some(11),
                    request_version,
                );
                return text_response(
                    StatusCode::BAD_GATEWAY,
                    "Bad Gateway",
                    &state,
                    error_presentation,
                );
            }
        }
    } else {
        match tokio::time::timeout(
            Duration::from_secs(60),
            upstream_clients.client.request(upstream_request),
        )
        .await
        {
            Ok(Ok(response)) => {
                crate::health::record_passive(&state, &site, backend, true);
                response
            }
            Ok(Err(error)) => {
                crate::health::record_passive(&state, &site, backend, false);
                event!(Level::WARN, %error, "upstream request failed");
                log_event(
                    &state,
                    &request_log,
                    StatusCode::BAD_GATEWAY,
                    &HeaderMap::new(),
                    Some(11),
                    request_version,
                );
                return text_response(
                    StatusCode::BAD_GATEWAY,
                    "Bad Gateway",
                    &state,
                    error_presentation,
                );
            }
            Err(_) => {
                crate::health::record_passive(&state, &site, backend, false);
                event!(Level::WARN, "upstream request timed out");
                log_event(
                    &state,
                    &request_log,
                    StatusCode::GATEWAY_TIMEOUT,
                    &HeaderMap::new(),
                    Some(15),
                    request_version,
                );
                return text_response(
                    StatusCode::GATEWAY_TIMEOUT,
                    "Gateway Timeout",
                    &state,
                    error_presentation,
                );
            }
        }
    };

    let status = upstream_response.status();
    let version = upstream_response.version();
    let mut response_headers = upstream_response.headers().clone();
    remove_hop_by_hop(&mut response_headers);
    strip_internal_headers(&mut response_headers);
    response_headers.insert(header::SERVER, HeaderValue::from_static("WebGateway"));
    if let Ok(value) = HeaderValue::from_str(&state.node.header_label()) {
        response_headers.insert(HeaderName::from_static("x-webgateway-node"), value);
    }

    // Only buffer responses whose declared size fits the cache and the global
    // response limit. Chunked (unknown-length) responses stream uncached, which
    // also fixes the previous "collect first, check later" behaviour.
    let declared_length = response_headers
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok());
    let response_limit = site
        .cache
        .max_entry_size
        .min(state.max_response_body_bytes());
    let cacheable = request_cacheable
        && status == StatusCode::OK
        && response_cacheable(&response_headers, &site.cache)
        && declared_length.is_some_and(|length| length <= response_limit);

    if cacheable {
        let limit = usize::try_from(response_limit).unwrap_or(usize::MAX);
        let bytes = match Limited::new(upstream_response.into_body(), limit)
            .collect()
            .await
        {
            Ok(body) => body.to_bytes(),
            Err(error) => {
                event!(Level::WARN, %error, "failed to read the cacheable upstream body");
                log_event(
                    &state,
                    &request_log,
                    StatusCode::BAD_GATEWAY,
                    &HeaderMap::new(),
                    Some(11),
                    request_version,
                );
                return text_response(
                    StatusCode::BAD_GATEWAY,
                    "Bad Gateway",
                    &state,
                    error_presentation,
                );
            }
        };

        if bytes.len() as u64 <= response_limit {
            let etag = response_headers
                .get(header::ETAG)
                .and_then(|value| value.to_str().ok())
                .map(str::to_string)
                .unwrap_or_else(|| weak_etag(&bytes));
            if let Ok(value) = HeaderValue::from_str(&etag) {
                response_headers.insert(header::ETAG, value);
            }

            state.cache.insert(
                cache_lookup_key,
                CachedResponse {
                    status,
                    headers: response_headers.clone(),
                    body: bytes.clone(),
                    etag: Some(etag),
                },
                cache_ttl(&site.cache, &response_headers),
                Duration::from_secs(site.cache.stale_while_revalidate_secs),
                &cache_request_headers,
            );
        }

        response_headers.insert(cache_header(), HeaderValue::from_static("MISS"));
        request_log.body_length = request_log
            .body_length
            .max(request_bytes.load(Ordering::Relaxed));
        log_event(
            &state,
            &request_log,
            status,
            &response_headers,
            Some(bytes.len() as u64),
            version,
        );
        return full_response(status, version, response_headers, bytes);
    }

    // Count bytes while streaming and only write the access row when the body
    // ends (or the client disconnects). Chunked responses then have a real size
    // instead of NULL, and the log is not emitted before the transfer ends.
    let body = upstream_response
        .into_body()
        .map_err(|error| -> BoxError { Box::new(error) })
        .boxed();
    let body = logged_stream_body(
        state.clone(),
        request_log,
        request_bytes.clone(),
        status,
        response_headers.clone(),
        version,
        body,
    );

    let mut response = Response::new(body);
    *response.status_mut() = status;
    *response.version_mut() = version;
    *response.headers_mut() = response_headers;
    response
}

pub async fn handle_h3(
    state: Arc<AppState>,
    request: H3Request,
    scheme: &'static str,
) -> Response<GatewayBody> {
    let H3Request {
        method,
        uri,
        version,
        headers,
        body,
        peer,
    } = request;

    let error_presentation = Presentation::from_headers(&headers);
    let raw_host = parts_host(&headers, &uri);
    let path = uri
        .path_and_query()
        .map(|value| value.as_str().to_string())
        .unwrap_or_else(|| "/".to_string());
    let user_agent = headers
        .get(header::USER_AGENT)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let grpc = is_grpc(&headers);
    let declared_body_length = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(0);
    let mut request_log = access::RequestLog {
        id: access::next_id(),
        host: raw_host.clone(),
        method: method.as_str().to_string(),
        path: path.clone(),
        headers: access::headers_json(&headers),
        http_version: access::version_label(version),
        remote_addr: peer.ip().to_string(),
        body_length: declared_body_length,
        website_id: None,
    };

    let Some(site) = state
        .routing
        .read()
        .expect("routing lock poisoned")
        .lookup(&raw_host)
    else {
        return h3_error(
            &state,
            &request_log,
            StatusCode::NOT_FOUND,
            "Not Found",
            version,
            error_presentation,
        );
    };

    let client_ip = site.client_ip.resolve(peer, None, &headers);
    request_log.remote_addr = client_ip.to_string();
    request_log.website_id = Some(site.id.clone());

    if let Some(response) = h3_waf_response(
        &state,
        &site,
        &request_log,
        client_ip,
        user_agent.as_deref(),
        version,
        error_presentation,
    ) {
        return response;
    }

    if let Some(response) =
        h3_rate_limit_response(&state, &request_log, client_ip, version, error_presentation)
    {
        return response;
    }

    // Match the HTTP/1.1/HTTP/2 path: a declared body over the limit is
    // rejected before the cache or the upstream, and the 413 is logged with
    // the resolved site.
    if let Some(length) = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())
        && length > state.max_request_body_bytes()
    {
        event!(
            Level::WARN,
            length,
            limit = state.max_request_body_bytes(),
            "request body exceeds the configured limit"
        );
        return h3_error(
            &state,
            &request_log,
            StatusCode::PAYLOAD_TOO_LARGE,
            "Payload Too Large",
            version,
            error_presentation,
        );
    }

    let rewritten_uri = site.rewrite_uri(method.as_str(), &uri);
    let effective_uri = rewritten_uri.clone().unwrap_or_else(|| uri.clone());
    let effective_path = effective_uri.path().to_string();
    let effective_query = effective_uri.query().map(str::to_string);
    let backend_context = MatchContext {
        path: &effective_path,
        query: effective_query.as_deref(),
        method: method.as_str(),
        user_agent: user_agent.as_deref(),
    };
    let backend_route =
        rewritten_uri.is_some() || site.has_explicit_backend_route(&backend_context);

    if rewritten_uri.is_none()
        && let Some(response) = static_response_parts(
            &state,
            &site,
            &request_log,
            &method,
            &uri,
            &headers,
            version,
            backend_route,
        )
        .await
    {
        return response;
    }

    // HTTP/3 uses the same cache as HTTP/1.1 and HTTP/2. The request body may
    // still be streaming from the client; cache hits can answer without
    // consuming it, while cache fills are bounded by the response limit.
    let cache_key = cache_key_for(&raw_host, &uri);
    let cache_lookup = cache_lookup_allowed(&site.cache, &method, &headers);
    let request_cacheable = cache_lookup && method == http::Method::GET;
    let cache_request_headers = headers.clone();

    if cache_lookup && let Some(cached) = state.cache.get(&cache_key, &cache_request_headers) {
        if cached.stale {
            spawn_cache_refresh(
                state.clone(),
                site.clone(),
                raw_host.clone(),
                uri.clone(),
                cache_request_headers.clone(),
                cache_key.clone(),
                scheme,
                client_ip,
            );
        }
        return cache_hit_response(
            &state,
            &request_log,
            cached.response,
            &cache_request_headers,
            version,
            method == http::Method::HEAD,
        );
    }

    let mut cache_flight_guard = None;
    if cache_lookup {
        let (mut flight, leader) = state.begin_cache_flight(&cache_key);
        if leader {
            cache_flight_guard = Some(CacheFlightGuard::new(state.clone(), cache_key.clone()));
        } else if tokio::time::timeout(Duration::from_secs(5), flight.changed())
            .await
            .is_ok()
            && let Some(cached) = state.cache.get(&cache_key, &cache_request_headers)
        {
            if cached.stale {
                spawn_cache_refresh(
                    state.clone(),
                    site.clone(),
                    raw_host.clone(),
                    uri.clone(),
                    cache_request_headers.clone(),
                    cache_key.clone(),
                    scheme,
                    client_ip,
                );
            }
            return cache_hit_response(
                &state,
                &request_log,
                cached.response,
                &cache_request_headers,
                version,
                method == http::Method::HEAD,
            );
        }
    }
    let _cache_flight_guard = cache_flight_guard;

    let Some(backend) = site
        .next_backend(&backend_context, Some(&state.backend_health))
        .cloned()
    else {
        return h3_error(
            &state,
            &request_log,
            StatusCode::BAD_GATEWAY,
            "Bad Gateway",
            version,
            error_presentation,
        );
    };

    let upstream_uri = match build_upstream_uri(&backend, &effective_uri) {
        Ok(uri) => uri,
        Err(error) => {
            event!(Level::ERROR, %error, "failed to build the HTTP/3 upstream uri");
            return h3_error(
                &state,
                &request_log,
                StatusCode::BAD_GATEWAY,
                "Bad Gateway",
                version,
                error_presentation,
            );
        }
    };

    let mut upstream_headers = headers;
    remove_hop_by_hop(&mut upstream_headers);
    if grpc {
        upstream_headers.insert(header::TE, HeaderValue::from_static("trailers"));
    }
    if !raw_host.is_empty()
        && let Ok(value) = HeaderValue::from_str(&raw_host)
    {
        upstream_headers.insert(header::HOST, value);
    }
    site.headers
        .apply(&mut upstream_headers, &raw_host, scheme, client_ip);

    // Count request-body bytes as the upstream client consumes them; HTTP/3
    // bodies arrive from the client stream and are no longer pre-buffered.
    let request_bytes = Arc::new(AtomicU64::new(0));
    let body = CountingBody {
        inner: body,
        bytes: request_bytes.clone(),
    }
    .boxed();

    let mut upstream_request = match Request::builder()
        .method(method)
        .uri(upstream_uri)
        .version(if grpc {
            Version::HTTP_2
        } else {
            Version::HTTP_11
        })
        .body(body)
    {
        Ok(request) => request,
        Err(error) => {
            event!(Level::ERROR, %error, "failed to build the HTTP/3 upstream request");
            return h3_error(
                &state,
                &request_log,
                StatusCode::BAD_GATEWAY,
                "Bad Gateway",
                version,
                error_presentation,
            );
        }
    };
    *upstream_request.headers_mut() = upstream_headers;
    let upstream_clients = state.clients_for(&site);

    let upstream_response = if grpc {
        // gRPC streams are long-lived; do not apply the HTTP timeout here.
        match upstream_clients.grpc_client.request(upstream_request).await {
            Ok(response) => {
                crate::health::record_passive(&state, &site, &backend, true);
                response
            }
            Err(error) => {
                crate::health::record_passive(&state, &site, &backend, false);
                event!(Level::WARN, %error, "HTTP/3 gRPC upstream request failed");
                return h3_error(
                    &state,
                    &request_log,
                    StatusCode::BAD_GATEWAY,
                    "Bad Gateway",
                    version,
                    error_presentation,
                );
            }
        }
    } else {
        match tokio::time::timeout(
            Duration::from_secs(60),
            upstream_clients.client.request(upstream_request),
        )
        .await
        {
            Ok(Ok(response)) => {
                crate::health::record_passive(&state, &site, &backend, true);
                response
            }
            Ok(Err(error)) => {
                crate::health::record_passive(&state, &site, &backend, false);
                event!(Level::WARN, %error, "HTTP/3 upstream request failed");
                return h3_error(
                    &state,
                    &request_log,
                    StatusCode::BAD_GATEWAY,
                    "Bad Gateway",
                    version,
                    error_presentation,
                );
            }
            Err(_) => {
                crate::health::record_passive(&state, &site, &backend, false);
                event!(Level::WARN, "HTTP/3 upstream request timed out");
                return h3_error(
                    &state,
                    &request_log,
                    StatusCode::GATEWAY_TIMEOUT,
                    "Gateway Timeout",
                    version,
                    error_presentation,
                );
            }
        }
    };

    let upstream_response = upstream_response.map(|body| {
        body.map_err(|error| -> BoxError { Box::new(error) })
            .boxed()
    });
    let status = upstream_response.status();
    let mut response_headers = upstream_response.headers().clone();
    remove_hop_by_hop(&mut response_headers);
    strip_internal_headers(&mut response_headers);
    response_headers.insert(header::SERVER, HeaderValue::from_static("WebGateway"));
    if let Ok(value) = HeaderValue::from_str(&state.node.header_label()) {
        response_headers.insert(HeaderName::from_static("x-webgateway-node"), value);
    }

    // Cache only bounded responses with a declared length, matching the
    // HTTP/1.1 and HTTP/2 paths. Uncached responses keep streaming.
    let declared_length = response_headers
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok());
    let response_limit = site
        .cache
        .max_entry_size
        .min(state.max_response_body_bytes());
    let cacheable = request_cacheable
        && status == StatusCode::OK
        && response_cacheable(&response_headers, &site.cache)
        && declared_length.is_some_and(|length| length <= response_limit);

    if cacheable {
        // The upstream declared a Content-Length within response_limit, so
        // collecting the body is bounded; no extra Limited wrapper is needed
        // (and Limited<GatewayBody> cannot be used with the boxed error type).
        let bytes = match upstream_response.into_body().collect().await {
            Ok(body) => body.to_bytes(),
            Err(error) => {
                event!(
                    Level::WARN,
                    %error,
                    "failed to read the cacheable HTTP/3 upstream body"
                );
                return h3_error(
                    &state,
                    &request_log,
                    StatusCode::BAD_GATEWAY,
                    "Bad Gateway",
                    version,
                    error_presentation,
                );
            }
        };

        if bytes.len() as u64 <= response_limit {
            let etag = response_headers
                .get(header::ETAG)
                .and_then(|value| value.to_str().ok())
                .map(str::to_string)
                .unwrap_or_else(|| weak_etag(&bytes));
            if let Ok(value) = HeaderValue::from_str(&etag) {
                response_headers.insert(header::ETAG, value);
            }

            state.cache.insert(
                cache_key,
                CachedResponse {
                    status,
                    headers: response_headers.clone(),
                    body: bytes.clone(),
                    etag: Some(etag),
                },
                cache_ttl(&site.cache, &response_headers),
                Duration::from_secs(site.cache.stale_while_revalidate_secs),
                &cache_request_headers,
            );
        }

        response_headers.insert(cache_header(), HeaderValue::from_static("MISS"));
        request_log.body_length = request_log
            .body_length
            .max(request_bytes.load(Ordering::Relaxed));
        log_event(
            &state,
            &request_log,
            status,
            &response_headers,
            Some(bytes.len() as u64),
            version,
        );
        return full_response(status, version, response_headers, bytes);
    }

    // Stream the upstream body; HTTP/3 no longer buffers the full response.
    let body = logged_stream_body(
        state.clone(),
        request_log,
        request_bytes,
        status,
        response_headers.clone(),
        version,
        upstream_response.into_body(),
    );
    let mut response = Response::new(body);
    *response.status_mut() = status;
    *response.version_mut() = version;
    *response.headers_mut() = response_headers;
    response
}

/// Wrap a fully buffered body in the boxed body type used by the proxy.
pub(crate) fn full_gateway_body(bytes: Bytes) -> GatewayBody {
    Full::new(bytes)
        .map_err(|never: Infallible| -> BoxError { match never {} })
        .boxed()
}

pub(crate) fn parts_host(headers: &HeaderMap, uri: &Uri) -> String {
    headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string)
        .or_else(|| {
            uri.authority()
                .map(|authority| authority.as_str().to_string())
        })
        .unwrap_or_default()
}

/// Replace a response body with the site's configured custom error page.
/// When the status is not configured (or the asset is missing), the original
/// built-in error response is kept.
pub(crate) fn custom_error_response(
    state: &AppState,
    host: &str,
    method: &http::Method,
    response: Response<GatewayBody>,
) -> Response<GatewayBody> {
    let Some(site) = state.site_for_host(host) else {
        return response;
    };
    let Some(asset) = site.error_asset(response.status().as_u16()) else {
        return response;
    };
    let Ok(content_type) = HeaderValue::from_str(&asset.content_type) else {
        return response;
    };
    let Ok(etag) = HeaderValue::from_str(&format!("\"{}\"", asset.etag)) else {
        return response;
    };

    let (mut parts, _) = response.into_parts();
    parts.headers.insert(header::CONTENT_TYPE, content_type);
    parts.headers.insert(header::ETAG, etag);
    parts.headers.remove(header::CONTENT_LENGTH);
    parts.headers.remove(header::CONTENT_ENCODING);
    parts.headers.remove(header::TRANSFER_ENCODING);
    parts.headers.remove(header::CONTENT_RANGE);
    if let Ok(length) = HeaderValue::from_str(&asset.content.len().to_string()) {
        parts.headers.insert(header::CONTENT_LENGTH, length);
    }
    let body = if method == http::Method::HEAD {
        full_gateway_body(Bytes::new())
    } else {
        full_gateway_body(asset.content.clone())
    };
    Response::from_parts(parts, body)
}

const RANGE_NOT_SATISFIABLE_BODY: &str = "Range Not Satisfiable";

/// A single HTTP byte range resolved against the selected representation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RangeRequest {
    /// No `Range` header, or `If-Range` no longer matches: send the full body.
    None,
    /// An inclusive range that fits the representation.
    Satisfiable { start: u64, end: u64 },
    /// Malformed, multi-part, or unsatisfiable: send 416.
    Invalid,
}

/// Content coding of a precompressed site asset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ContentCoding {
    Br,
    Gzip,
}

impl ContentCoding {
    fn suffix(self) -> &'static str {
        match self {
            Self::Br => ".br",
            Self::Gzip => ".gz",
        }
    }

    fn token(self) -> &'static str {
        match self {
            Self::Br => "br",
            Self::Gzip => "gzip",
        }
    }
}

/// The representation chosen for a static request.
struct StaticSelection {
    asset: Arc<Asset>,
    /// Database path of the selected representation (identity or .br/.gz).
    path: String,
    content_type: String,
    content_encoding: Option<&'static str>,
    precompressed: bool,
}

impl StaticSelection {
    fn identity(asset: Arc<Asset>, path: String) -> Self {
        Self {
            content_type: asset.content_type.clone(),
            asset,
            path,
            content_encoding: None,
            precompressed: false,
        }
    }
}

/// Accept-Encoding qualities in thousandths. None means the coding was not
/// mentioned, so a wildcard (or rejection) decides.
#[derive(Debug, Clone, Copy, Default)]
struct AcceptedEncodings {
    br: Option<u16>,
    gzip: Option<u16>,
    any: Option<u16>,
}

impl AcceptedEncodings {
    fn parse(headers: &HeaderMap) -> Self {
        let mut accepted = Self::default();
        for value in headers.get_all(header::ACCEPT_ENCODING) {
            let Ok(value) = value.to_str() else {
                continue;
            };
            for item in value.split(',') {
                let mut parts = item.split(';');
                let name = parts.next().unwrap_or_default().trim();
                if name.is_empty() {
                    continue;
                }
                // A missing q parameter means the default quality (1).
                let quality = parts
                    .filter_map(|parameter| {
                        let (key, value) = parameter.split_once('=')?;
                        key.trim()
                            .eq_ignore_ascii_case("q")
                            .then(|| parse_quality(value.trim()))
                    })
                    .next()
                    .unwrap_or(1000);
                if name.eq_ignore_ascii_case("br") {
                    accepted.br = Some(quality);
                } else if name.eq_ignore_ascii_case("gzip") {
                    accepted.gzip = Some(quality);
                } else if name == "*" {
                    accepted.any = Some(quality);
                }
            }
        }
        accepted
    }

    fn allows(self, coding: ContentCoding) -> bool {
        let explicit = match coding {
            ContentCoding::Br => self.br,
            ContentCoding::Gzip => self.gzip,
        };
        explicit.or(self.any).unwrap_or(0) > 0
    }
}

/// Parse a `qvalue` into thousandths; malformed values are treated as
/// unacceptable rather than silently enabling a coding.
fn parse_quality(raw: &str) -> u16 {
    raw.parse::<f64>()
        .ok()
        .map(|value| (value.clamp(0.0, 1.0) * 1000.0).round() as u16)
        .unwrap_or(0)
}

/// Select the identity asset or, when the client accepts it, a precompressed
/// sibling. Brotli is preferred over gzip. A path that already names a
/// compressed asset is served verbatim without an extra `Content-Encoding`.
fn select_static_asset(
    assets: &HashMap<String, Arc<Asset>>,
    path: &str,
    headers: &HeaderMap,
) -> Option<StaticSelection> {
    if path.ends_with(".br") || path.ends_with(".gz") {
        return assets
            .get(path)
            .cloned()
            .map(|asset| StaticSelection::identity(asset, path.to_string()));
    }

    let accepted = AcceptedEncodings::parse(headers);
    for coding in [ContentCoding::Br, ContentCoding::Gzip] {
        if !accepted.allows(coding) {
            continue;
        }
        let variant_path = format!("{path}{}", coding.suffix());
        if let Some(asset) = assets.get(&variant_path).cloned() {
            // The variant is the same media type as the identity asset.
            let content_type = assets.get(path).map_or_else(
                || asset.content_type.clone(),
                |original| original.content_type.clone(),
            );
            return Some(StaticSelection {
                asset,
                path: variant_path,
                content_type,
                content_encoding: Some(coding.token()),
                precompressed: true,
            });
        }
    }

    assets
        .get(path)
        .cloned()
        .map(|asset| StaticSelection::identity(asset, path.to_string()))
}

/// Parse a single `Range` header value. Multi-range requests are rejected as
/// invalid because only one part can be represented by a 206 response.
fn parse_range(value: &str, total: u64) -> RangeRequest {
    let value = value.trim();
    let Some((unit, spec)) = value.split_once('=') else {
        return RangeRequest::Invalid;
    };
    if !unit.trim().eq_ignore_ascii_case("bytes") || spec.contains(',') {
        return RangeRequest::Invalid;
    }
    let Some((start_raw, end_raw)) = spec.trim().split_once('-') else {
        return RangeRequest::Invalid;
    };
    let start_raw = start_raw.trim();
    let end_raw = end_raw.trim();

    if start_raw.is_empty() {
        // Suffix form: the last N bytes.
        let Some(suffix) = parse_decimal(end_raw) else {
            return RangeRequest::Invalid;
        };
        if suffix == 0 || total == 0 {
            return RangeRequest::Invalid;
        }
        let length = suffix.min(total);
        return RangeRequest::Satisfiable {
            start: total - length,
            end: total - 1,
        };
    }

    let Some(start) = parse_decimal(start_raw) else {
        return RangeRequest::Invalid;
    };
    if total == 0 || start >= total {
        return RangeRequest::Invalid;
    }
    let end = if end_raw.is_empty() {
        total - 1
    } else {
        let Some(end) = parse_decimal(end_raw) else {
            return RangeRequest::Invalid;
        };
        if end < start {
            return RangeRequest::Invalid;
        }
        end.min(total - 1)
    };
    RangeRequest::Satisfiable { start, end }
}

fn parse_decimal(raw: &str) -> Option<u64> {
    if raw.is_empty() || !raw.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    raw.parse().ok()
}

/// Evaluate `Range` and its `If-Range` precondition for the selected ETag.
fn requested_range(headers: &HeaderMap, etag: &str, total: u64) -> RangeRequest {
    let mut values = headers.get_all(header::RANGE).iter();
    let Some(first) = values.next() else {
        return RangeRequest::None;
    };
    let multiple = values.next().is_some();
    if !if_range_matches(headers, etag) {
        return RangeRequest::None;
    }
    if multiple {
        return RangeRequest::Invalid;
    }
    let Ok(value) = first.to_str() else {
        return RangeRequest::Invalid;
    };
    parse_range(value, total)
}

/// `If-Range` only enables the range when it names the current strong ETag.
/// Date validators are ignored because static assets carry no Last-Modified.
fn if_range_matches(headers: &HeaderMap, etag: &str) -> bool {
    match headers.get(header::IF_RANGE) {
        None => true,
        Some(value) => value
            .to_str()
            .ok()
            .is_some_and(|value| value.trim() == etag),
    }
}

fn if_none_match_matches(headers: &HeaderMap, etag: &str) -> bool {
    headers
        .get(header::IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            value
                .split(',')
                .any(|candidate| candidate.trim() == etag || candidate.trim() == "*")
        })
}

/// Serve a site asset for GET/HEAD when [static] is enabled. Returns None for
/// other methods so proxies with a backend can still handle them.
async fn static_response(
    state: &AppState,
    site: &Site,
    request_log: &access::RequestLog,
    request: &Request<Incoming>,
    backend_route: bool,
) -> Option<Response<GatewayBody>> {
    static_response_parts(
        state,
        site,
        request_log,
        request.method(),
        request.uri(),
        request.headers(),
        request.version(),
        backend_route,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn static_response_parts(
    state: &AppState,
    site: &Site,
    request_log: &access::RequestLog,
    method: &http::Method,
    uri: &Uri,
    request_headers: &HeaderMap,
    version: Version,
    backend_route: bool,
) -> Option<Response<GatewayBody>> {
    let config = &site.static_config;
    if !config.enabled {
        return None;
    }
    if method != http::Method::GET && method != http::Method::HEAD {
        // A static-only site has no upstream to fall back to.
        if site.backends.is_empty() {
            return Some(static_error(
                state,
                request_log,
                request_headers,
                version,
                StatusCode::METHOD_NOT_ALLOWED,
            ));
        }
        return None;
    }

    let decoded = percent_decode_str(uri.path()).decode_utf8_lossy();
    let Some(mut asset_path) = normalize_static_path(&decoded) else {
        return Some(static_error(
            state,
            request_log,
            request_headers,
            version,
            StatusCode::NOT_FOUND,
        ));
    };
    if asset_path == "/" || asset_path.ends_with('/') {
        asset_path.push_str(config.index.trim_start_matches('/'));
    }

    // A matching precompressed sibling counts as the asset existing, so a
    // deployment that stores only .br/.gz files still serves them.
    let selection =
        if let Some(selection) = select_static_asset(&site.assets, &asset_path, request_headers) {
            selection
        } else if backend_route {
            // The path matches a configured backend rule: proxy it instead of
            // masking the route with the SPA index.
            return None;
        } else if config.spa && !has_extension(&asset_path) {
            match select_static_asset(&site.assets, &config.index, request_headers) {
                Some(selection) => selection,
                None => {
                    return Some(static_error(
                        state,
                        request_log,
                        request_headers,
                        version,
                        StatusCode::NOT_FOUND,
                    ));
                }
            }
        } else {
            return Some(static_error(
                state,
                request_log,
                request_headers,
                version,
                StatusCode::NOT_FOUND,
            ));
        };

    let asset = &selection.asset;
    let etag = format!("\"{}\"", asset.etag);
    let total = asset.content.len() as u64;
    let is_head = method == http::Method::HEAD;

    let mut headers = HeaderMap::new();
    if let Ok(value) = HeaderValue::from_str(&selection.content_type) {
        headers.insert(header::CONTENT_TYPE, value);
    }
    if let Ok(value) = HeaderValue::from_str(&etag) {
        headers.insert(header::ETAG, value);
    }
    if !config.cache_control.trim().is_empty()
        && let Ok(value) = HeaderValue::from_str(&config.cache_control)
    {
        headers.insert(header::CACHE_CONTROL, value);
    }
    if let Some(coding) = selection.content_encoding {
        headers.insert(header::CONTENT_ENCODING, HeaderValue::from_static(coding));
        headers.insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    }
    headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));

    // The validator wins over Range, as required for conditional requests.
    if if_none_match_matches(request_headers, &etag) {
        crate::metrics::static_not_modified();
        if selection.precompressed {
            crate::metrics::static_precompressed();
        }
        let mut response = Response::new(full_gateway_body(Bytes::new()));
        *response.status_mut() = StatusCode::NOT_MODIFIED;
        *response.headers_mut() = headers;
        log_event(
            state,
            request_log,
            StatusCode::NOT_MODIFIED,
            response.headers(),
            Some(0),
            version,
        );
        return Some(response);
    }

    match requested_range(request_headers, &etag, total) {
        RangeRequest::None => {
            crate::metrics::static_hit();
            if selection.precompressed {
                crate::metrics::static_precompressed();
            }
            if let Ok(value) = HeaderValue::from_str(&total.to_string()) {
                headers.insert(header::CONTENT_LENGTH, value);
            }
            let body = if is_head {
                full_gateway_body(Bytes::new())
            } else {
                let bytes = static_file_body(site, &selection, None)
                    .await
                    .filter(|bytes| bytes.len() == asset.content.len())
                    .unwrap_or_else(|| asset.content.clone());
                full_gateway_body(bytes)
            };
            let mut response = Response::new(body);
            *response.status_mut() = StatusCode::OK;
            *response.headers_mut() = headers;
            log_event(
                state,
                request_log,
                StatusCode::OK,
                response.headers(),
                Some(if is_head { 0 } else { total }),
                version,
            );
            Some(response)
        }
        RangeRequest::Satisfiable { start, end } => {
            crate::metrics::static_range();
            if selection.precompressed {
                crate::metrics::static_precompressed();
            }
            let length = end - start + 1;
            if let Ok(value) = HeaderValue::from_str(&format!("bytes {start}-{end}/{total}")) {
                headers.insert(header::CONTENT_RANGE, value);
            }
            if let Ok(value) = HeaderValue::from_str(&length.to_string()) {
                headers.insert(header::CONTENT_LENGTH, value);
            }
            let body = if is_head {
                full_gateway_body(Bytes::new())
            } else {
                // The parser clamps the range to the representation length.
                let bytes = static_file_body(site, &selection, Some((start, end)))
                    .await
                    .filter(|bytes| bytes.len() as u64 == length)
                    .unwrap_or_else(|| asset.content.slice(start as usize..end as usize + 1));
                full_gateway_body(bytes)
            };
            let mut response = Response::new(body);
            *response.status_mut() = StatusCode::PARTIAL_CONTENT;
            *response.headers_mut() = headers;
            log_event(
                state,
                request_log,
                StatusCode::PARTIAL_CONTENT,
                response.headers(),
                Some(if is_head { 0 } else { length }),
                version,
            );
            Some(response)
        }
        RangeRequest::Invalid => {
            let body = Bytes::from_static(RANGE_NOT_SATISFIABLE_BODY.as_bytes());
            // The error body is not compressed, even when the selected
            // representation is.
            headers.remove(header::CONTENT_ENCODING);
            headers.insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/plain; charset=utf-8"),
            );
            if let Ok(value) = HeaderValue::from_str(&format!("bytes */{total}")) {
                headers.insert(header::CONTENT_RANGE, value);
            }
            if let Ok(value) = HeaderValue::from_str(&body.len().to_string()) {
                headers.insert(header::CONTENT_LENGTH, value);
            }
            let length = body.len() as u64;
            let mut response = Response::new(if is_head {
                full_gateway_body(Bytes::new())
            } else {
                full_gateway_body(body)
            });
            *response.status_mut() = StatusCode::RANGE_NOT_SATISFIABLE;
            *response.headers_mut() = headers;
            log_event(
                state,
                request_log,
                StatusCode::RANGE_NOT_SATISFIABLE,
                response.headers(),
                Some(if is_head { 0 } else { length }),
                version,
            );
            Some(response)
        }
    }
}

/// Read the selected representation from the versioned disk mirror when the
/// site was published there. Returns None when disk serving is disabled or the
/// file is missing/changed, so the in-memory asset remains a safe fallback.
async fn static_file_body(
    site: &Site,
    selection: &StaticSelection,
    range: Option<(u64, u64)>,
) -> Option<Bytes> {
    let base = site.published_dir.as_ref()?;
    let relative = selection.path.trim_start_matches('/');
    if relative.is_empty()
        || relative
            .split('/')
            .any(|segment| segment.is_empty() || segment == ".." || segment.contains('\\'))
    {
        return None;
    }
    let mut file = tokio::fs::File::open(base.join(relative)).await.ok()?;
    if let Some((start, end)) = range {
        let length = end.checked_sub(start)?.checked_add(1)?;
        let length = usize::try_from(length).ok()?;
        file.seek(std::io::SeekFrom::Start(start)).await.ok()?;
        let mut buffer = vec![0u8; length];
        file.read_exact(&mut buffer).await.ok()?;
        Some(Bytes::from(buffer))
    } else {
        let mut buffer = Vec::new();
        file.read_to_end(&mut buffer).await.ok()?;
        Some(Bytes::from(buffer))
    }
}

fn static_error(
    state: &AppState,
    request_log: &access::RequestLog,
    headers: &HeaderMap,
    version: Version,
    status: StatusCode,
) -> Response<GatewayBody> {
    if status == StatusCode::NOT_FOUND {
        crate::metrics::static_not_found();
    }
    let message = match status {
        StatusCode::NOT_FOUND => "Not Found",
        StatusCode::METHOD_NOT_ALLOWED => "Method Not Allowed",
        _ => "Error",
    };
    let presentation = Presentation::from_headers(headers);
    let response = text_response(status, message, state, presentation);
    log_event(
        state,
        request_log,
        status,
        response.headers(),
        Some(message.len() as u64),
        version,
    );
    response
}

fn normalize_static_path(raw: &str) -> Option<String> {
    let mut segments = Vec::new();
    for segment in raw.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." || segment.chars().any(char::is_control) {
            return None;
        }
        segments.push(segment);
    }
    let mut path = format!("/{}", segments.join("/"));
    if raw.ends_with('/') && !segments.is_empty() {
        path.push('/');
    }
    Some(path)
}

fn has_extension(path: &str) -> bool {
    path.rsplit('/')
        .next()
        .is_some_and(|name| name.contains('.'))
}

fn h3_error(
    state: &AppState,
    request: &access::RequestLog,
    status: StatusCode,
    message: &'static str,
    version: Version,
    presentation: Presentation,
) -> Response<GatewayBody> {
    log_event(
        state,
        request,
        status,
        &HeaderMap::new(),
        Some(message.len() as u64),
        version,
    );
    h3_text_response(state, status, message, version, presentation)
}

fn h3_text_response(
    state: &AppState,
    status: StatusCode,
    message: &'static str,
    version: Version,
    presentation: Presentation,
) -> Response<GatewayBody> {
    let node = state.node.header_label();
    let (content_type, body) = if presentation.html {
        (
            HeaderValue::from_static("text/html; charset=utf-8"),
            Bytes::from(crate::error_page::render(
                status,
                message,
                &node,
                presentation,
                state.error_page_attribution(),
            )),
        )
    } else {
        (
            HeaderValue::from_static("text/plain; charset=utf-8"),
            Bytes::from_static(message.as_bytes()),
        )
    };
    let mut response = Response::new(full_gateway_body(body));
    *response.status_mut() = status;
    *response.version_mut() = version;
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, content_type);
    insert_error_headers(headers, presentation);
    headers.insert(header::SERVER, HeaderValue::from_static("WebGateway"));
    if let Ok(value) = HeaderValue::from_str(&node) {
        headers.insert(HeaderName::from_static("x-webgateway-node"), value);
    }
    response
}

fn insert_error_headers(headers: &mut HeaderMap, presentation: Presentation) {
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
    if presentation.html {
        headers.insert(
            HeaderName::from_static("content-security-policy"),
            HeaderValue::from_static(
                "default-src 'none'; style-src 'unsafe-inline'; img-src data:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
            ),
        );
        headers.insert(
            HeaderName::from_static("referrer-policy"),
            HeaderValue::from_static("no-referrer"),
        );
        headers.insert(
            HeaderName::from_static("x-frame-options"),
            HeaderValue::from_static("DENY"),
        );
    }
}

fn cache_lookup_allowed(cache: &CacheConfig, method: &http::Method, headers: &HeaderMap) -> bool {
    (method == http::Method::GET || method == http::Method::HEAD)
        && cache.enabled
        && cache.ttl_secs > 0
        && !headers.contains_key(header::AUTHORIZATION)
        && !headers.contains_key(header::COOKIE)
        && headers
            .get(header::CACHE_CONTROL)
            .and_then(|value| value.to_str().ok())
            .is_none_or(|value| !value.to_ascii_lowercase().contains("no-cache"))
}

fn cache_key_for(host: &str, uri: &Uri) -> String {
    format!(
        "{}|{}",
        host.to_ascii_lowercase(),
        uri.path_and_query()
            .map(|value| value.as_str())
            .unwrap_or("/")
    )
}

fn cache_header() -> HeaderName {
    HeaderName::from_static("x-webgateway-cache")
}

/// Start a background stale-while-revalidate fill. Only one task per cache
/// key runs; failures leave the stale entry in place until it expires.
#[allow(clippy::too_many_arguments)]
fn spawn_cache_refresh(
    state: Arc<AppState>,
    site: Arc<Site>,
    raw_host: String,
    uri: Uri,
    request_headers: HeaderMap,
    cache_key: String,
    scheme: &'static str,
    client_ip: IpAddr,
) {
    tokio::spawn(async move {
        let (_flight, leader) = state.begin_cache_flight(&cache_key);
        if !leader {
            return;
        }
        let _guard = CacheFlightGuard::new(state.clone(), cache_key.clone());
        if let Err(error) = refresh_cache_entry(
            &state,
            &site,
            &raw_host,
            &uri,
            &request_headers,
            &cache_key,
            scheme,
            client_ip,
        )
        .await
        {
            event!(Level::DEBUG, %error, "stale cache revalidation failed");
        }
    });
}

#[allow(clippy::too_many_arguments)]
async fn refresh_cache_entry(
    state: &AppState,
    site: &Site,
    raw_host: &str,
    uri: &Uri,
    request_headers: &HeaderMap,
    cache_key: &str,
    scheme: &'static str,
    client_ip: IpAddr,
) -> anyhow::Result<()> {
    let effective_uri = site.rewrite_uri("GET", uri).unwrap_or_else(|| uri.clone());
    let path = effective_uri
        .path_and_query()
        .map(|value| value.as_str().to_string())
        .unwrap_or_else(|| "/".to_string());
    let query = effective_uri.query().map(str::to_string);
    let user_agent = request_headers
        .get(header::USER_AGENT)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let context = MatchContext {
        path: &path,
        query: query.as_deref(),
        method: "GET",
        user_agent: user_agent.as_deref(),
    };
    let Some(backend) = site
        .next_backend(&context, Some(&state.backend_health))
        .cloned()
    else {
        anyhow::bail!("no backend available for cache revalidation");
    };
    let upstream_uri = build_upstream_uri(&backend, &effective_uri)?;

    let mut headers = request_headers.clone();
    remove_hop_by_hop(&mut headers);
    headers.remove(header::IF_NONE_MATCH);
    headers.remove(header::IF_MODIFIED_SINCE);
    if !raw_host.is_empty()
        && let Ok(value) = HeaderValue::from_str(raw_host)
    {
        headers.insert(header::HOST, value);
    }
    site.headers
        .apply(&mut headers, raw_host, scheme, client_ip);

    let body = Full::new(Bytes::new())
        .map_err(|never: Infallible| -> BoxError { match never {} })
        .boxed();
    let mut upstream_request = Request::builder()
        .method(http::Method::GET)
        .uri(upstream_uri)
        .version(Version::HTTP_11)
        .body(body)?;
    *upstream_request.headers_mut() = headers;

    let upstream_clients = state.clients_for(site);
    let upstream_response = match tokio::time::timeout(
        Duration::from_secs(60),
        upstream_clients.client.request(upstream_request),
    )
    .await
    {
        Ok(Ok(response)) => {
            crate::health::record_passive(state, site, &backend, true);
            response
        }
        Ok(Err(error)) => {
            crate::health::record_passive(state, site, &backend, false);
            return Err(error).context("cache revalidation request failed");
        }
        Err(_) => {
            crate::health::record_passive(state, site, &backend, false);
            anyhow::bail!("cache revalidation request timed out");
        }
    };

    let status = upstream_response.status();
    let mut response_headers = upstream_response.headers().clone();
    remove_hop_by_hop(&mut response_headers);
    strip_internal_headers(&mut response_headers);
    response_headers.insert(header::SERVER, HeaderValue::from_static("WebGateway"));
    if let Ok(value) = HeaderValue::from_str(&state.node.header_label()) {
        response_headers.insert(HeaderName::from_static("x-webgateway-node"), value);
    }

    let declared_length = response_headers
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok());
    let response_limit = site
        .cache
        .max_entry_size
        .min(state.max_response_body_bytes());
    if status != StatusCode::OK
        || !response_cacheable(&response_headers, &site.cache)
        || !declared_length.is_some_and(|length| length <= response_limit)
    {
        return Ok(());
    }

    let bytes = match upstream_response.into_body().collect().await {
        Ok(body) => body.to_bytes(),
        Err(error) => return Err(error).context("failed to read the revalidated body"),
    };
    if bytes.len() as u64 > response_limit {
        return Ok(());
    }
    let etag = response_headers
        .get(header::ETAG)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string)
        .unwrap_or_else(|| weak_etag(&bytes));
    if let Ok(value) = HeaderValue::from_str(&etag) {
        response_headers.insert(header::ETAG, value);
    }
    state.cache.insert(
        cache_key.to_string(),
        CachedResponse {
            status,
            headers: response_headers.clone(),
            body: bytes,
            etag: Some(etag),
        },
        cache_ttl(&site.cache, &response_headers),
        Duration::from_secs(site.cache.stale_while_revalidate_secs),
        request_headers,
    );
    Ok(())
}
fn cache_hit_response(
    state: &AppState,
    request: &crate::access::RequestLog,
    mut cached: CachedResponse,
    request_headers: &HeaderMap,
    version: Version,
    head: bool,
) -> Response<ProxyBody> {
    let not_modified = not_modified(request_headers, &cached.headers, cached.etag.as_deref());
    let status = if not_modified {
        StatusCode::NOT_MODIFIED
    } else {
        cached.status
    };

    if not_modified {
        cached.headers.remove(header::CONTENT_LENGTH);
        cached.headers.remove(header::CONTENT_TYPE);
        cached.body = Bytes::new();
    } else if head {
        // HEAD keeps the cached GET headers (including Content-Length) but
        // never sends a body.
        cached.body = Bytes::new();
    }

    cached
        .headers
        .insert(cache_header(), HeaderValue::from_static("HIT"));
    log_event(
        state,
        request,
        status,
        &cached.headers,
        Some(cached.body.len() as u64),
        version,
    );
    full_response(status, version, cached.headers, cached.body)
}

fn not_modified(
    request_headers: &HeaderMap,
    cached_headers: &HeaderMap,
    etag: Option<&str>,
) -> bool {
    // If-None-Match takes precedence over If-Modified-Since (RFC 9110).
    if request_headers.contains_key(header::IF_NONE_MATCH) {
        let candidates = request_headers
            .get_all(header::IF_NONE_MATCH)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .flat_map(|value| value.split(','))
            .map(str::trim);
        // "*" matches any existing representation, including one without an
        // ETag (for example a legacy cached entry).
        let mut star = false;
        let mut matched = false;
        for candidate in candidates {
            if candidate == "*" {
                star = true;
            } else if let Some(etag) = etag
                && candidate.trim_start_matches("W/") == etag.trim_start_matches("W/")
            {
                matched = true;
            }
        }
        return star || matched;
    }

    let Some(if_modified_since) = request_headers
        .get(header::IF_MODIFIED_SINCE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| httpdate::parse_http_date(value).ok())
    else {
        return false;
    };
    let Some(last_modified) = cached_headers
        .get(header::LAST_MODIFIED)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| httpdate::parse_http_date(value).ok())
    else {
        return false;
    };

    last_modified <= if_modified_since
}

fn response_cacheable(headers: &HeaderMap, config: &CacheConfig) -> bool {
    if headers.contains_key(header::SET_COOKIE) {
        return false;
    }

    if let Some(value) = headers
        .get(header::CACHE_CONTROL)
        .and_then(|value| value.to_str().ok())
    {
        let value = value.to_ascii_lowercase();
        if value.contains("no-store") || value.contains("private") || value.contains("no-cache") {
            return false;
        }
    }

    config.allows_content_type(
        headers
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok()),
    )
}

fn cache_ttl(config: &CacheConfig, headers: &HeaderMap) -> Duration {
    let mut ttl = config.ttl_secs;
    if let Some(value) = headers
        .get(header::CACHE_CONTROL)
        .and_then(|value| value.to_str().ok())
    {
        for directive in value.split(',') {
            let directive = directive.trim();
            let seconds = directive
                .strip_prefix("s-maxage=")
                .or_else(|| directive.strip_prefix("max-age="));
            if let Some(seconds) = seconds
                && let Ok(seconds) = seconds.parse::<u64>()
            {
                ttl = ttl.min(seconds);
            }
        }
    }
    Duration::from_secs(ttl)
}

fn weak_etag(body: &[u8]) -> String {
    use sha2::{Digest, Sha256};

    // SHA-256 truncated to 128 bits: stable across restarts, unlike
    // DefaultHasher, and not vulnerable to cheap collisions.
    let digest = Sha256::digest(body);
    let mut out = String::with_capacity(4 + 32);
    out.push_str("W/\"");
    for byte in &digest[..16] {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out.push('"');
    out
}

fn full_response(
    status: StatusCode,
    version: Version,
    headers: HeaderMap,
    body: Bytes,
) -> Response<ProxyBody> {
    let body = Full::new(body)
        .map_err(|never: Infallible| -> BoxError { match never {} })
        .boxed();

    let mut response = Response::new(body);
    *response.status_mut() = status;
    *response.version_mut() = version;
    *response.headers_mut() = headers;
    response
}

pub(crate) fn log_event(
    state: &AppState,
    request: &crate::access::RequestLog,
    status: StatusCode,
    headers: &HeaderMap,
    body_length: Option<u64>,
    version: http::Version,
) {
    let response = crate::access::ResponseLog {
        id: request.id.clone(),
        status: status.as_u16(),
        headers: crate::access::headers_json(headers),
        http_version: crate::access::version_label(version),
        body_length,
        website_id: request.website_id.clone(),
    };

    let event = crate::access::AccessEvent {
        request: request.clone(),
        response,
    };

    if let Err(error) = state.logs.try_send(event) {
        crate::access::record_dropped();
        tracing::debug!(%error, "dropping access log event");
    }
}

/// Counts request-body bytes while the upstream client consumes them. Chunked
/// requests have no Content-Length, so the access row is updated after the
/// body finishes (or the stream is dropped).
struct CountingBody {
    inner: GatewayBody,
    bytes: Arc<AtomicU64>,
}

impl Body for CountingBody {
    type Data = Bytes;
    type Error = BoxError;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        let this = self.get_mut();
        match Pin::new(&mut this.inner).poll_frame(cx) {
            Poll::Ready(Some(Ok(frame))) => {
                if let Some(data) = frame.data_ref() {
                    this.bytes.fetch_add(data.len() as u64, Ordering::Relaxed);
                }
                Poll::Ready(Some(Ok(frame)))
            }
            other => other,
        }
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}

/// Streams a response body while counting bytes, then writes one access-log row.
///
/// Logging on completion (instead of before streaming) records the real body
/// size for chunked responses. A client disconnect still logs the bytes read so
/// far via `Drop`.
struct LoggedBody {
    inner: Pin<Box<GatewayBody>>,
    state: Arc<AppState>,
    request: access::RequestLog,
    request_bytes: Arc<AtomicU64>,
    status: StatusCode,
    headers: HeaderMap,
    version: Version,
    bytes: u64,
    logged: bool,
}

impl LoggedBody {
    fn finish(&mut self) {
        if self.logged {
            return;
        }
        self.logged = true;
        self.request.body_length = self
            .request
            .body_length
            .max(self.request_bytes.load(Ordering::Relaxed));
        log_event(
            &self.state,
            &self.request,
            self.status,
            &self.headers,
            Some(self.bytes),
            self.version,
        );
    }
}

impl Body for LoggedBody {
    type Data = Bytes;
    type Error = BoxError;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        let this = self.get_mut();
        match this.inner.as_mut().poll_frame(cx) {
            Poll::Ready(Some(Ok(frame))) => {
                if let Some(data) = frame.data_ref() {
                    this.bytes = this.bytes.saturating_add(data.len() as u64);
                }
                if let Some(trailers) = frame.trailers_ref() {
                    // Preserve gRPC status for the access log; trailers are
                    // normally invisible once the body is forwarded.
                    if let Some(value) = trailers.get("grpc-status") {
                        this.headers
                            .insert(HeaderName::from_static("grpc-status"), value.clone());
                    }
                    if let Some(value) = trailers.get("grpc-message") {
                        this.headers
                            .insert(HeaderName::from_static("grpc-message"), value.clone());
                    }
                }
                Poll::Ready(Some(Ok(frame)))
            }
            Poll::Ready(Some(Err(error))) => {
                this.finish();
                Poll::Ready(Some(Err(error)))
            }
            Poll::Ready(None) => {
                this.finish();
                Poll::Ready(None)
            }
            Poll::Pending => Poll::Pending,
        }
    }

    fn is_end_stream(&self) -> bool {
        self.inner.as_ref().is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.as_ref().size_hint()
    }
}

impl Drop for LoggedBody {
    fn drop(&mut self) {
        self.finish();
    }
}

fn logged_stream_body(
    state: Arc<AppState>,
    request: access::RequestLog,
    request_bytes: Arc<AtomicU64>,
    status: StatusCode,
    headers: HeaderMap,
    version: Version,
    body: GatewayBody,
) -> GatewayBody {
    LoggedBody {
        inner: Box::pin(body),
        state,
        request,
        request_bytes,
        status,
        headers,
        version,
        bytes: 0,
        logged: false,
    }
    .boxed()
}

fn is_grpc(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("application/grpc"))
}

pub(crate) fn request_host(request: &Request<Incoming>) -> String {
    request
        .headers()
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string)
        .or_else(|| {
            request
                .uri()
                .authority()
                .map(|authority| authority.as_str().to_string())
        })
        .unwrap_or_default()
}

pub(crate) fn build_upstream_uri(backend: &Backend, request_uri: &Uri) -> anyhow::Result<Uri> {
    let host = backend.url.host_str().context("backend url has no host")?;
    let host = if host.starts_with('[') {
        host.to_string()
    } else if host.contains(':') {
        format!("[{host}]")
    } else {
        host.to_string()
    };

    let authority = match backend.url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host,
    };

    let base = backend.url.path().trim_end_matches('/');
    let path_and_query = request_uri
        .path_and_query()
        .map(|value| value.as_str())
        .unwrap_or("/");

    let uri = format!(
        "{}://{}{}{}",
        backend.url.scheme(),
        authority,
        base,
        path_and_query
    );
    uri.parse()
        .with_context(|| format!("invalid upstream uri: {uri}"))
}

fn remove_hop_by_hop(headers: &mut HeaderMap) {
    for name in HOP_BY_HOP {
        headers.remove(*name);
    }
}

/// The WAF marker is generated by the gateway for local rejections. Strip any
/// upstream-supplied copy so a backend cannot forge a block in the access log
/// or make `/api/waf/summary` count normal responses.
pub(crate) fn strip_internal_headers(headers: &mut HeaderMap) {
    headers.remove("x-webgateway-waf");
}

/// Shared decision + access log for a rejected request. Returns the number of
/// seconds to advertise in Retry-After, or None when the request may proceed.
fn rate_limit_decision(
    state: &AppState,
    request_log: &crate::access::RequestLog,
    client_ip: IpAddr,
    version: Version,
) -> Option<u64> {
    let decision = state.rate_limiter.check(client_ip)?;
    if decision.allowed {
        return None;
    }
    crate::metrics::record_rate_limited();
    event!(
        Level::DEBUG,
        client = %client_ip,
        retry_after_secs = decision.retry_after_secs,
        "request rate limited"
    );
    let mut extra = HeaderMap::new();
    if let Ok(value) = HeaderValue::from_str(&decision.retry_after_secs.to_string()) {
        extra.insert(header::RETRY_AFTER, value);
    }
    log_event(
        state,
        request_log,
        StatusCode::TOO_MANY_REQUESTS,
        &extra,
        Some(RATE_LIMIT_BODY.len() as u64),
        version,
    );
    Some(decision.retry_after_secs)
}

fn retry_after_header(seconds: u64) -> Option<HeaderValue> {
    HeaderValue::from_str(&seconds.to_string()).ok()
}

/// Reject a request with 429 when the per-client-IP token bucket is empty.
/// Returns None when the request may proceed (including when limiting is off).
pub(crate) fn rate_limit_response(
    state: &AppState,
    request_log: &crate::access::RequestLog,
    client_ip: IpAddr,
    version: Version,
    presentation: Presentation,
) -> Option<Response<ProxyBody>> {
    let retry_after = rate_limit_decision(state, request_log, client_ip, version)?;
    let mut response = text_response(
        StatusCode::TOO_MANY_REQUESTS,
        RATE_LIMIT_BODY,
        state,
        presentation,
    );
    if let Some(value) = retry_after_header(retry_after) {
        response.headers_mut().insert(header::RETRY_AFTER, value);
    }
    Some(response)
}

/// HTTP/3 variant: rejections use a byte body instead of a stream.
fn h3_rate_limit_response(
    state: &AppState,
    request_log: &crate::access::RequestLog,
    client_ip: IpAddr,
    version: Version,
    presentation: Presentation,
) -> Option<Response<GatewayBody>> {
    let retry_after = rate_limit_decision(state, request_log, client_ip, version)?;
    let mut response = h3_text_response(
        state,
        StatusCode::TOO_MANY_REQUESTS,
        RATE_LIMIT_BODY,
        version,
        presentation,
    );
    if let Some(value) = retry_after_header(retry_after) {
        response.headers_mut().insert(header::RETRY_AFTER, value);
    }
    Some(response)
}

const WAF_FORBIDDEN_BODY: &str = "Forbidden";
const WAF_CC_BODY: &str = "Too Many Requests";

fn waf_headers(decision: &crate::waf::WafDecision) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(
        HeaderName::from_static("x-webgateway-waf"),
        HeaderValue::from_static(decision.reason),
    );
    if let Some(seconds) = decision.retry_after
        && let Ok(value) = HeaderValue::from_str(&seconds.to_string())
    {
        headers.insert(header::RETRY_AFTER, value);
    }
    headers
}

/// Evaluate site-level WAF/CC rules before rate limiting, static serving or the
/// upstream. The rejection is written as a normal access-log response with an
/// `X-WebGateway-WAF` marker so it can be audited from the log table.
pub(crate) fn waf_response(
    state: &AppState,
    site: &Site,
    request_log: &crate::access::RequestLog,
    client_ip: IpAddr,
    user_agent: Option<&str>,
    version: Version,
    presentation: Presentation,
) -> Option<Response<ProxyBody>> {
    let decision = site.waf.as_ref()?.check(client_ip, user_agent)?;
    crate::metrics::record_waf_blocked(decision.reason);
    let status = StatusCode::from_u16(decision.status).unwrap_or(StatusCode::FORBIDDEN);
    let extra = waf_headers(&decision);
    let body = if status == StatusCode::TOO_MANY_REQUESTS {
        WAF_CC_BODY
    } else {
        WAF_FORBIDDEN_BODY
    };
    event!(
        Level::DEBUG,
        client = %client_ip,
        reason = decision.reason,
        status = status.as_u16(),
        site = %site.id,
        "request blocked by site WAF"
    );
    log_event(
        state,
        request_log,
        status,
        &extra,
        Some(body.len() as u64),
        version,
    );
    let mut response = text_response(status, body, state, presentation);
    for (name, value) in extra.iter() {
        response.headers_mut().insert(name.clone(), value.clone());
    }
    Some(response)
}

/// HTTP/3 variant of `waf_response`.
fn h3_waf_response(
    state: &AppState,
    site: &Site,
    request_log: &crate::access::RequestLog,
    client_ip: IpAddr,
    user_agent: Option<&str>,
    version: Version,
    presentation: Presentation,
) -> Option<Response<GatewayBody>> {
    let decision = site.waf.as_ref()?.check(client_ip, user_agent)?;
    crate::metrics::record_waf_blocked(decision.reason);
    let status = StatusCode::from_u16(decision.status).unwrap_or(StatusCode::FORBIDDEN);
    let extra = waf_headers(&decision);
    let body = if status == StatusCode::TOO_MANY_REQUESTS {
        WAF_CC_BODY
    } else {
        WAF_FORBIDDEN_BODY
    };
    log_event(
        state,
        request_log,
        status,
        &extra,
        Some(body.len() as u64),
        version,
    );
    let mut response = h3_text_response(state, status, body, version, presentation);
    for (name, value) in extra.iter() {
        response.headers_mut().insert(name.clone(), value.clone());
    }
    Some(response)
}

pub(crate) fn text_response(
    status: StatusCode,
    message: &'static str,
    state: &AppState,
    presentation: Presentation,
) -> Response<ProxyBody> {
    let node = state.node.header_label();
    let (content_type, body) = if presentation.html {
        (
            HeaderValue::from_static("text/html; charset=utf-8"),
            Bytes::from(crate::error_page::render(
                status,
                message,
                &node,
                presentation,
                state.error_page_attribution(),
            )),
        )
    } else {
        (
            HeaderValue::from_static("text/plain; charset=utf-8"),
            Bytes::from_static(message.as_bytes()),
        )
    };
    let body = Full::new(body)
        .map_err(|never: Infallible| -> BoxError { match never {} })
        .boxed();

    let mut response = Response::new(body);
    *response.status_mut() = status;
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, content_type);
    insert_error_headers(headers, presentation);
    headers.insert(header::SERVER, HeaderValue::from_static("WebGateway"));
    if let Ok(value) = HeaderValue::from_str(&node) {
        headers.insert(HeaderName::from_static("x-webgateway-node"), value);
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    fn backend(url: &str) -> Backend {
        Backend {
            url: url::Url::parse(url).unwrap(),
            match_path: None,
            rules: crate::state::MatchRules::default(),
            weight: 1,
            priority: 0,
        }
    }

    #[test]
    fn detects_grpc_requests_by_content_type() {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/grpc+proto"),
        );
        assert!(is_grpc(&headers));

        headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        assert!(!is_grpc(&headers));
    }

    #[test]
    fn joins_backend_base_path_and_request_path() {
        let uri: Uri = "/hello?x=1".parse().unwrap();
        assert_eq!(
            build_upstream_uri(&backend("http://127.0.0.1:9000/base"), &uri)
                .unwrap()
                .to_string(),
            "http://127.0.0.1:9000/base/hello?x=1"
        );
    }

    #[test]
    fn keeps_the_request_query_string() {
        let uri: Uri = "/?a=b&c=d".parse().unwrap();
        assert_eq!(
            build_upstream_uri(&backend("http://127.0.0.1:9000"), &uri)
                .unwrap()
                .to_string(),
            "http://127.0.0.1:9000/?a=b&c=d"
        );
    }

    #[test]
    fn ipv6_backends_are_bracketed() {
        let uri: Uri = "/x".parse().unwrap();
        assert_eq!(
            build_upstream_uri(&backend("http://[::1]:9000"), &uri)
                .unwrap()
                .to_string(),
            "http://[::1]:9000/x"
        );
    }

    #[test]
    fn weak_etags_are_stable_and_content_addressed() {
        let first = weak_etag(b"same body");
        assert_eq!(first, weak_etag(b"same body"));
        assert_ne!(first, weak_etag(b"other body"));
        assert!(first.starts_with("W/\""));
        assert!(first.ends_with('"'));
        assert_eq!(first.len(), 4 + 32);
    }

    #[test]
    fn respects_if_modified_since_and_etag_precedence() {
        let mut cached = HeaderMap::new();
        cached.insert(
            header::LAST_MODIFIED,
            HeaderValue::from_static("Wed, 21 Oct 2015 07:28:00 GMT"),
        );
        let mut request = HeaderMap::new();
        request.insert(
            header::IF_MODIFIED_SINCE,
            HeaderValue::from_static("Wed, 21 Oct 2015 07:28:00 GMT"),
        );
        assert!(not_modified(&request, &cached, None));

        request.insert(
            header::IF_MODIFIED_SINCE,
            HeaderValue::from_static("Tue, 20 Oct 2015 07:28:00 GMT"),
        );
        assert!(!not_modified(&request, &cached, None));

        request.insert(header::IF_NONE_MATCH, HeaderValue::from_static("\"other\""));
        assert!(!not_modified(&request, &cached, Some("\"cached\"")));

        // "*" matches an existing representation even without a known ETag.
        request.insert(header::IF_NONE_MATCH, HeaderValue::from_static("*"));
        assert!(not_modified(&request, &cached, None));

        // Weak comparison and multiple header lines are honoured.
        let mut request = HeaderMap::new();
        request.append(
            header::IF_NONE_MATCH,
            HeaderValue::from_static("\"unrelated\""),
        );
        request.append(
            header::IF_NONE_MATCH,
            HeaderValue::from_static("W/\"cached\""),
        );
        assert!(not_modified(&request, &cached, Some("\"cached\"")));
    }

    #[test]
    fn cache_lookup_skips_unsafe_methods_and_private_requests() {
        let cache = CacheConfig {
            enabled: true,
            ..CacheConfig::default()
        };
        assert!(cache_lookup_allowed(
            &cache,
            &http::Method::GET,
            &HeaderMap::new()
        ));
        assert!(cache_lookup_allowed(
            &cache,
            &http::Method::HEAD,
            &HeaderMap::new()
        ));
        assert!(!cache_lookup_allowed(
            &cache,
            &http::Method::POST,
            &HeaderMap::new()
        ));

        let mut request = HeaderMap::new();
        request.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("Bearer token"),
        );
        assert!(!cache_lookup_allowed(&cache, &http::Method::GET, &request));

        let mut request = HeaderMap::new();
        request.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        assert!(!cache_lookup_allowed(&cache, &http::Method::GET, &request));

        let disabled = CacheConfig::default();
        assert!(!cache_lookup_allowed(
            &disabled,
            &http::Method::GET,
            &HeaderMap::new()
        ));
    }

    #[test]
    fn static_paths_are_normalized_and_traversal_is_rejected() {
        assert_eq!(normalize_static_path("/").as_deref(), Some("/"));
        assert_eq!(normalize_static_path("/a//b/").as_deref(), Some("/a/b/"));
        assert_eq!(normalize_static_path("/a/./b").as_deref(), Some("/a/b"));
        assert_eq!(normalize_static_path("/a/../b"), None);
        assert!(has_extension("/index.html"));
        assert!(!has_extension("/spa/route"));
    }

    fn asset(content: &'static [u8], content_type: &str, etag: &str) -> Arc<Asset> {
        Arc::new(Asset {
            content: Bytes::from_static(content),
            content_type: content_type.to_string(),
            etag: etag.to_string(),
        })
    }

    fn static_assets() -> HashMap<String, Arc<Asset>> {
        let mut assets = HashMap::new();
        assets.insert(
            "/app.js".to_string(),
            asset(b"identity", "text/javascript", "plain"),
        );
        assets.insert(
            "/app.js.br".to_string(),
            asset(b"brotli", "application/octet-stream", "br"),
        );
        assets.insert(
            "/app.js.gz".to_string(),
            asset(b"gzip", "application/octet-stream", "gz"),
        );
        assets.insert(
            "/only.js.br".to_string(),
            asset(b"only-br", "application/octet-stream", "only-br"),
        );
        assets
    }

    fn encoding_headers(value: &'static str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(header::ACCEPT_ENCODING, HeaderValue::from_static(value));
        headers
    }

    #[test]
    fn parses_single_byte_ranges() {
        assert_eq!(
            parse_range("bytes=0-4", 10),
            RangeRequest::Satisfiable { start: 0, end: 4 }
        );
        assert_eq!(
            parse_range("bytes=5-", 10),
            RangeRequest::Satisfiable { start: 5, end: 9 }
        );
        assert_eq!(
            parse_range("bytes=-3", 10),
            RangeRequest::Satisfiable { start: 7, end: 9 }
        );
        assert_eq!(
            parse_range("bytes=-99", 10),
            RangeRequest::Satisfiable { start: 0, end: 9 }
        );
        assert_eq!(
            parse_range("bytes=0-99", 10),
            RangeRequest::Satisfiable { start: 0, end: 9 }
        );
        assert_eq!(
            parse_range("  BYTES = 2 - 3 ", 10),
            RangeRequest::Satisfiable { start: 2, end: 3 }
        );
        assert_eq!(
            parse_range("bytes=0-0", 1),
            RangeRequest::Satisfiable { start: 0, end: 0 }
        );

        // Unsatisfiable or malformed requests must become 416 responses.
        assert_eq!(parse_range("bytes=10-", 10), RangeRequest::Invalid);
        assert_eq!(parse_range("bytes=7-3", 10), RangeRequest::Invalid);
        assert_eq!(parse_range("bytes=-0", 10), RangeRequest::Invalid);
        assert_eq!(parse_range("bytes=-", 10), RangeRequest::Invalid);
        assert_eq!(parse_range("bytes=abc-def", 10), RangeRequest::Invalid);
        assert_eq!(parse_range("bytes=0-1,3-4", 10), RangeRequest::Invalid);
        assert_eq!(parse_range("items=0-1", 10), RangeRequest::Invalid);
        assert_eq!(parse_range("bytes=0-1", 0), RangeRequest::Invalid);
        assert_eq!(parse_range("bytes=0-", 0), RangeRequest::Invalid);
    }

    #[test]
    fn range_respects_if_range_and_rejects_repeated_headers() {
        let etag = "\"v1\"";
        let mut headers = HeaderMap::new();
        headers.insert(header::RANGE, HeaderValue::from_static("bytes=0-1"));
        assert_eq!(
            requested_range(&headers, etag, 8),
            RangeRequest::Satisfiable { start: 0, end: 1 }
        );

        headers.insert(header::IF_RANGE, HeaderValue::from_static("\"v2\""));
        assert_eq!(requested_range(&headers, etag, 8), RangeRequest::None);

        // Weak validators cannot be used with If-Range.
        headers.insert(header::IF_RANGE, HeaderValue::from_static("W/\"v1\""));
        assert_eq!(requested_range(&headers, etag, 8), RangeRequest::None);

        headers.insert(header::IF_RANGE, HeaderValue::from_static("\"v1\""));
        assert_eq!(
            requested_range(&headers, etag, 8),
            RangeRequest::Satisfiable { start: 0, end: 1 }
        );

        let mut repeated = HeaderMap::new();
        repeated.append(header::RANGE, HeaderValue::from_static("bytes=0-1"));
        repeated.append(header::RANGE, HeaderValue::from_static("bytes=2-3"));
        assert_eq!(requested_range(&repeated, etag, 8), RangeRequest::Invalid);
        assert_eq!(
            requested_range(&HeaderMap::new(), etag, 8),
            RangeRequest::None
        );
    }

    #[test]
    fn selects_brotli_then_gzip_precompressed_variants() {
        let assets = static_assets();
        let br = select_static_asset(&assets, "/app.js", &encoding_headers("gzip, br")).unwrap();
        assert_eq!(br.content_encoding, Some("br"));
        assert!(br.precompressed);
        assert_eq!(br.asset.etag, "br");
        assert_eq!(br.content_type, "text/javascript");

        let gzip =
            select_static_asset(&assets, "/app.js", &encoding_headers("br;q=0, gzip")).unwrap();
        assert_eq!(gzip.content_encoding, Some("gzip"));
        assert!(gzip.precompressed);
        assert_eq!(gzip.asset.etag, "gz");

        let identity = select_static_asset(&assets, "/app.js", &HeaderMap::new()).unwrap();
        assert_eq!(identity.content_encoding, None);
        assert!(!identity.precompressed);
        assert_eq!(identity.asset.etag, "plain");
        assert_eq!(identity.content_type, "text/javascript");

        // The wildcard applies when a coding is not named explicitly.
        let wildcard = select_static_asset(&assets, "/app.js", &encoding_headers("*")).unwrap();
        assert_eq!(wildcard.content_encoding, Some("br"));
    }

    #[test]
    fn serves_compressed_paths_verbatim_and_variant_only_assets() {
        let assets = static_assets();
        let direct = select_static_asset(&assets, "/app.js.br", &encoding_headers("br")).unwrap();
        assert_eq!(direct.content_encoding, None);
        assert!(!direct.precompressed);
        assert_eq!(direct.asset.etag, "br");

        let only = select_static_asset(&assets, "/only.js", &encoding_headers("br")).unwrap();
        assert_eq!(only.content_encoding, Some("br"));
        assert!(only.precompressed);
        assert_eq!(only.asset.etag, "only-br");
        // Falls back to the variant's content type without an identity asset.
        assert_eq!(only.content_type, "application/octet-stream");

        assert!(select_static_asset(&assets, "/only.js", &encoding_headers("gzip")).is_none());
    }

    #[test]
    fn strips_upstream_waf_marker() {
        let mut headers = HeaderMap::new();
        headers.insert("x-webgateway-waf", HeaderValue::from_static("ua"));
        headers.insert("x-other", HeaderValue::from_static("keep"));
        strip_internal_headers(&mut headers);
        assert!(!headers.contains_key("x-webgateway-waf"));
        assert_eq!(headers.get("x-other").unwrap().to_str().unwrap(), "keep");
    }
}
