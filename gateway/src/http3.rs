//! HTTP/3 (QUIC) listener.
//!
//! Request bodies stream from the client to the upstream while responses stream
//! back, so large uploads and downloads stay O(chunk) in memory.

use std::{
    net::{IpAddr, SocketAddr},
    pin::Pin,
    sync::Arc,
    task::{Context as TaskContext, Poll},
};

use anyhow::Context;
use bytes::{Buf, Bytes};
use http::StatusCode;
use http_body::{Body, Frame};
use http_body_util::BodyExt;
use tokio::task::JoinHandle;
use tracing::{Level, event};

use crate::{
    listeners::{ConnectionLimiter, Inflight},
    proxy::{self, H3Request},
    state::{AppState, BoxError},
    tls,
};

/// Handles for the HTTP/3 listener so shutdown can close the endpoints, drain
/// in-flight requests and then stop the accept loops.
pub struct Http3 {
    tasks: Vec<JoinHandle<()>>,
    endpoints: Vec<quinn::Endpoint>,
}

impl Http3 {
    /// Stop accepting new QUIC connections while accepted streams keep draining.
    pub fn stop_accepting(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }

    /// Close the endpoints after the drain window; sends CONNECTION_CLOSE.
    pub fn close(&self) {
        for endpoint in &self.endpoints {
            endpoint.close(0u32.into(), b"shutdown");
        }
    }

    /// Abort the accept loops after the drain window elapsed.
    pub fn abort(self) {
        for task in self.tasks {
            task.abort();
        }
    }
}

pub fn spawn(
    bind: IpAddr,
    ports: &[u16],
    state: Arc<AppState>,
    inflight: Inflight,
    connection_limit: Arc<ConnectionLimiter>,
    max_concurrent_streams: u32,
) -> anyhow::Result<Http3> {
    let mut tasks = Vec::new();
    let mut endpoints = Vec::new();

    for &port in ports {
        let mut config = tls::quic_server_config(state.certs.clone())?;
        let mut transport = quinn::TransportConfig::default();
        transport.max_concurrent_bidi_streams(max_concurrent_streams.max(1).into());
        config.transport_config(Arc::new(transport));

        let addr = SocketAddr::new(bind, port);
        let endpoint = quinn::Endpoint::server(config, addr)
            .with_context(|| format!("failed to bind HTTP/3 listener on {addr}"))?;
        event!(
            Level::INFO,
            port,
            max_concurrent_streams,
            "HTTP/3 listener started"
        );

        let state = state.clone();
        let inflight = inflight.clone();
        let accept_endpoint = endpoint.clone();
        let connection_limit = connection_limit.clone();
        tasks.push(tokio::spawn(async move {
            accept_loop(accept_endpoint, state, inflight, connection_limit).await;
        }));
        endpoints.push(endpoint);
    }

    Ok(Http3 { tasks, endpoints })
}

async fn accept_loop(
    endpoint: quinn::Endpoint,
    state: Arc<AppState>,
    inflight: Inflight,
    connection_limit: Arc<ConnectionLimiter>,
) {
    while let Some(incoming) = endpoint.accept().await {
        let permit = match connection_limit.try_acquire() {
            Some(permit) => permit,
            None => {
                event!(
                    Level::WARN,
                    "HTTP/3 connection limit reached; dropping new connection"
                );
                drop(incoming);
                continue;
            }
        };
        let state = state.clone();
        let inflight = inflight.clone();
        tokio::spawn(async move {
            let _permit = permit;
            match incoming.await {
                Ok(connection) => {
                    if let Err(error) = serve_connection(connection, state, inflight).await {
                        event!(Level::DEBUG, %error, "HTTP/3 connection closed");
                    }
                }
                Err(error) => event!(Level::DEBUG, %error, "HTTP/3 handshake failed"),
            }
        });
    }
}

async fn serve_connection(
    connection: quinn::Connection,
    state: Arc<AppState>,
    inflight: Inflight,
) -> anyhow::Result<()> {
    let peer = connection.remote_address();
    let mut h3 = h3::server::Connection::new(h3_quinn::Connection::new(connection))
        .await
        .context("HTTP/3 handshake failed")?;

    loop {
        let resolver = match h3.accept().await.context("HTTP/3 accept failed")? {
            Some(resolver) => resolver,
            None => return Ok(()),
        };

        // Each request stream is independent; serve them concurrently so one
        // slow upstream does not block the other multiplexed streams.
        let state = state.clone();
        let inflight = inflight.clone();
        tokio::spawn(async move {
            if let Err(error) = handle_request(resolver, state, peer, inflight).await {
                event!(Level::DEBUG, %error, "HTTP/3 request failed");
            }
        });
    }
}

type H3Stream = h3::server::RequestStream<h3_quinn::BidiStream<Bytes>, Bytes>;

async fn reject(
    stream: &mut H3Stream,
    status: StatusCode,
    message: &'static str,
) -> anyhow::Result<()> {
    let body = Bytes::from_static(message.as_bytes());
    let response = http::Response::builder()
        .status(status)
        .header(http::header::CONTENT_TYPE, "text/plain; charset=utf-8")
        .header(http::header::CONTENT_LENGTH, body.len().to_string())
        .body(())
        .context("failed to build the HTTP/3 error response")?;
    stream
        .send_response(response)
        .await
        .context("failed to send the HTTP/3 error response")?;
    stream
        .send_data(body)
        .await
        .context("failed to send the HTTP/3 error body")?;
    stream
        .finish()
        .await
        .context("failed to finish the HTTP/3 error response")?;
    Ok(())
}

/// Bridges the HTTP/3 receive half into a streaming request body. The body is
/// consumed by the upstream HTTP client; if the client sends more than the
/// configured limit the stream errors and the proxy returns 502 (matching the
/// chunked-request behaviour of the HTTP/1.1 and HTTP/2 paths).
struct H3RequestBody {
    stream: h3::server::RequestStream<h3_quinn::RecvStream, Bytes>,
    limit: u64,
    seen: u64,
    data_done: bool,
    done: bool,
}

impl H3RequestBody {
    fn new(stream: h3::server::RequestStream<h3_quinn::RecvStream, Bytes>, limit: u64) -> Self {
        Self {
            stream,
            limit,
            seen: 0,
            data_done: false,
            done: false,
        }
    }
}

impl Body for H3RequestBody {
    type Data = Bytes;
    type Error = BoxError;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        let this = self.get_mut();
        if this.done {
            return Poll::Ready(None);
        }

        loop {
            if this.data_done {
                // Forward request trailers (for example gRPC metadata) as a
                // trailing HEADERS frame before ending the body.
                return match this.stream.poll_recv_trailers(cx) {
                    Poll::Ready(Ok(Some(trailers))) => {
                        this.done = true;
                        Poll::Ready(Some(Ok(Frame::trailers(trailers))))
                    }
                    Poll::Ready(Ok(None)) => {
                        this.done = true;
                        Poll::Ready(None)
                    }
                    Poll::Ready(Err(error)) => {
                        this.done = true;
                        Poll::Ready(Some(Err(Box::new(error))))
                    }
                    Poll::Pending => Poll::Pending,
                };
            }

            match this.stream.poll_recv_data(cx) {
                Poll::Ready(Ok(Some(mut chunk))) => {
                    let length = chunk.remaining();
                    if this.seen.saturating_add(length as u64) > this.limit {
                        this.done = true;
                        event!(
                            Level::WARN,
                            limit = this.limit,
                            "rejecting streamed HTTP/3 request body over the limit"
                        );
                        return Poll::Ready(Some(Err(Box::new(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            "HTTP/3 request body exceeds the configured limit",
                        )))));
                    }
                    this.seen += length as u64;
                    return Poll::Ready(Some(Ok(Frame::data(chunk.copy_to_bytes(length)))));
                }
                Poll::Ready(Ok(None)) => {
                    this.data_done = true;
                }
                Poll::Ready(Err(error)) => {
                    this.done = true;
                    return Poll::Ready(Some(Err(Box::new(error))));
                }
                Poll::Pending => return Poll::Pending,
            }
        }
    }
}

fn request_log_for(request: &http::Request<()>, peer: SocketAddr) -> crate::access::RequestLog {
    let host = request
        .headers()
        .get(http::header::HOST)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string)
        .or_else(|| {
            request
                .uri()
                .authority()
                .map(|authority| authority.as_str().to_string())
        })
        .unwrap_or_default();
    let path = request
        .uri()
        .path_and_query()
        .map(|value| value.as_str().to_string())
        .unwrap_or_else(|| "/".to_string());
    let body_length = request
        .headers()
        .get(http::header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(0);

    crate::access::RequestLog {
        id: crate::access::next_id(),
        host,
        method: request.method().as_str().to_string(),
        path,
        headers: crate::access::headers_json(request.headers()),
        http_version: crate::access::version_label(request.version()),
        remote_addr: peer.ip().to_string(),
        body_length,
        website_id: None,
    }
}

async fn handle_request(
    resolver: h3::server::RequestResolver<h3_quinn::Connection, Bytes>,
    state: Arc<AppState>,
    peer: SocketAddr,
    inflight: Inflight,
) -> anyhow::Result<()> {
    crate::metrics::record_http3_request();
    let _metrics_inflight = crate::metrics::InFlightGuard::new();
    // Shared with the TCP listeners so SIGTERM drains HTTP/3 requests too.
    let _drain_guard = inflight.enter();
    let (request, mut stream) = resolver
        .resolve_request()
        .await
        .context("HTTP/3 request failed")?;

    let header_bytes: usize = request
        .headers()
        .iter()
        .map(|(name, value)| name.as_str().len() + value.as_bytes().len() + 32)
        .sum();
    if header_bytes > state.max_header_bytes() {
        event!(
            Level::WARN,
            header_bytes,
            limit = state.max_header_bytes(),
            "rejecting oversized HTTP/3 request headers"
        );
        const MESSAGE: &str = "Request Header Fields Too Large";
        let request_log = request_log_for(&request, peer);
        proxy::log_event(
            &state,
            &request_log,
            StatusCode::REQUEST_HEADER_FIELDS_TOO_LARGE,
            &http::HeaderMap::new(),
            Some(MESSAGE.len() as u64),
            request.version(),
        );
        reject(
            &mut stream,
            StatusCode::REQUEST_HEADER_FIELDS_TOO_LARGE,
            MESSAGE,
        )
        .await?;
        return Ok(());
    }

    let host = proxy::parts_host(request.headers(), request.uri());
    let method = request.method().clone();
    let (parts, _) = request.into_parts();
    // Split the stream before reading the body: the receive half feeds the
    // upstream request body while the send half writes the response.
    let (mut send_stream, recv_stream) = stream.split();
    let body = H3RequestBody::new(recv_stream, state.max_request_body_bytes()).boxed();
    let h3_request = H3Request {
        method: parts.method,
        uri: parts.uri,
        version: parts.version,
        headers: parts.headers,
        body,
        peer,
    };
    let response = proxy::handle_h3(state.clone(), h3_request, "https").await;
    let response = proxy::custom_error_response(&state, &host, &method, response);
    let (response_parts, response_body) = response.into_parts();
    let response = http::Response::from_parts(response_parts, ());

    send_stream
        .send_response(response)
        .await
        .context("failed to send the HTTP/3 response headers")?;

    // Stream the upstream body instead of collecting it: HTTP/3 downloads of
    // any size stay O(chunk) in memory.
    let mut response_body = response_body;
    while let Some(frame) = response_body
        .frame()
        .await
        .transpose()
        .map_err(|error| anyhow::anyhow!("HTTP/3 upstream body failed: {error}"))?
    {
        if let Some(data) = frame.data_ref()
            && !data.is_empty()
        {
            send_stream
                .send_data(data.clone())
                .await
                .context("failed to send the HTTP/3 response body")?;
        }
        if let Some(trailers) = frame.trailers_ref() {
            send_stream
                .send_trailers(trailers.clone())
                .await
                .context("failed to send the HTTP/3 response trailers")?;
        }
    }
    send_stream
        .finish()
        .await
        .context("failed to finish the HTTP/3 response")?;

    Ok(())
}
