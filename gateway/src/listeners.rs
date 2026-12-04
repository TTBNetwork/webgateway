//! Dynamic port listeners (HTTP and TLS).

use std::{
    collections::{BTreeSet, HashMap},
    convert::Infallible,
    net::{IpAddr, SocketAddr},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use anyhow::Context;
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo};
use tokio::{
    net::{TcpListener, TcpSocket, TcpStream},
    sync::watch,
    task::JoinHandle,
};
use tracing::{Level, event};

use crate::metrics;
use crate::proxy;
use crate::proxy_protocol;
use crate::state::AppState;

/// Tracks connections and requests currently being served so shutdown can
/// drain them. HTTP/3 requests share the same counter via inflight().
#[derive(Clone, Default)]
pub(crate) struct Inflight {
    count: Arc<AtomicUsize>,
}

pub(crate) struct InflightGuard {
    inflight: Inflight,
}

impl Inflight {
    pub(crate) fn enter(&self) -> InflightGuard {
        self.count.fetch_add(1, Ordering::SeqCst);
        metrics::connection_started();
        InflightGuard {
            inflight: self.clone(),
        }
    }

    pub(crate) async fn wait_idle(&self, limit: Duration) -> bool {
        let deadline = tokio::time::Instant::now() + limit;
        loop {
            if self.count.load(Ordering::SeqCst) == 0 {
                return true;
            }
            if tokio::time::Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

impl Drop for InflightGuard {
    fn drop(&mut self) {
        self.inflight.count.fetch_sub(1, Ordering::SeqCst);
        metrics::connection_finished();
    }
}

/// Dynamic connection cap shared by the TCP and HTTP/3 listeners. Lowering
/// the limit does not drop established connections; new connections wait until
/// the active count falls below the new cap.
pub(crate) struct ConnectionLimiter {
    active: AtomicUsize,
    max: AtomicUsize,
}

pub(crate) struct ConnectionPermit {
    limiter: Arc<ConnectionLimiter>,
}

impl ConnectionLimiter {
    fn new(max: usize) -> Arc<Self> {
        Arc::new(Self {
            active: AtomicUsize::new(0),
            max: AtomicUsize::new(max.max(1)),
        })
    }

    pub(crate) fn set_max(&self, max: usize) {
        self.max.store(max.max(1), Ordering::Relaxed);
    }

    pub(crate) fn try_acquire(self: &Arc<Self>) -> Option<ConnectionPermit> {
        loop {
            let active = self.active.load(Ordering::Relaxed);
            if active >= self.max.load(Ordering::Relaxed) {
                return None;
            }
            if self
                .active
                .compare_exchange(active, active + 1, Ordering::AcqRel, Ordering::Relaxed)
                .is_ok()
            {
                return Some(ConnectionPermit {
                    limiter: self.clone(),
                });
            }
        }
    }
}

impl Drop for ConnectionPermit {
    fn drop(&mut self) {
        self.limiter.active.fetch_sub(1, Ordering::AcqRel);
    }
}

pub struct Listeners {
    bind: IpAddr,
    tasks: HashMap<u16, JoinHandle<()>>,
    shutdown: watch::Sender<bool>,
    inflight: Inflight,
    connections: Arc<ConnectionLimiter>,
}

impl Listeners {
    pub fn new(bind: IpAddr, max_connections: usize) -> Self {
        let (shutdown, _) = watch::channel(false);
        Self {
            bind,
            tasks: HashMap::new(),
            shutdown,
            inflight: Inflight::default(),
            connections: ConnectionLimiter::new(max_connections),
        }
    }

    pub(crate) fn connection_limiter(&self) -> Arc<ConnectionLimiter> {
        self.connections.clone()
    }

    pub(crate) fn set_max_connections(&self, max: usize) {
        self.connections.set_max(max);
    }

    pub fn reconcile(&mut self, ports: &BTreeSet<u16>, state: Arc<AppState>) -> anyhow::Result<()> {
        let finished: Vec<u16> = self
            .tasks
            .iter()
            .filter(|(_, handle)| handle.is_finished())
            .map(|(port, _)| *port)
            .collect();
        for port in finished {
            self.tasks.remove(&port);
        }

        for port in ports {
            if self.tasks.contains_key(port) {
                continue;
            }

            let state = state.clone();
            let port = *port;
            // Bind synchronously so a hot-update child can fail before it
            // advertises readiness. SO_REUSEPORT lets the new process share
            // the listening socket with the old one.
            let listener = match bind_tcp_listener(self.bind, port) {
                Ok(listener) => listener,
                Err(error) => {
                    if hot_update_mode() {
                        return Err(error);
                    }
                    event!(Level::ERROR, port, %error, "listener stopped");
                    continue;
                }
            };
            self.spawn_listener(listener, port, state);
        }

        let stale: Vec<u16> = self
            .tasks
            .keys()
            .filter(|port| !ports.contains(port))
            .copied()
            .collect();
        for port in stale {
            if let Some(handle) = self.tasks.remove(&port) {
                handle.abort();
                event!(Level::INFO, port, "listener removed");
            }
        }
        Ok(())
    }

    fn spawn_listener(&mut self, listener: TcpListener, port: u16, state: Arc<AppState>) {
        let shutdown = self.shutdown.subscribe();
        let inflight = self.inflight.clone();
        let connections = self.connections.clone();
        let handle = tokio::spawn(async move {
            if let Err(error) =
                serve_listener(listener, port, state, shutdown, inflight, connections).await
            {
                event!(Level::ERROR, port, %error, "listener stopped");
            }
        });
        self.tasks.insert(port, handle);
    }

    /// Move every TCP listener to a new bind address. All requested sockets are
    /// bound first (SO_REUSEPORT), so a failure leaves the old listeners in
    /// place. Established connections keep running on the old sockets.
    pub async fn rebind(
        &mut self,
        bind: IpAddr,
        ports: &BTreeSet<u16>,
        state: Arc<AppState>,
    ) -> anyhow::Result<()> {
        if bind == self.bind {
            return self.reconcile(ports, state);
        }

        // Existing sockets may overlap the new bind (for example moving from
        // 0.0.0.0 to a specific address), so stop the old accept loops first
        // and only then bind the new address. Established connections keep
        // running on their old sockets.
        let old_bind = self.bind;
        let old_ports: BTreeSet<u16> = self.tasks.keys().copied().collect();
        let _ = self.shutdown.send(true);
        for (_, handle) in self.tasks.drain() {
            let _ = handle.await;
        }
        let (shutdown, _) = watch::channel(false);
        self.shutdown = shutdown;

        let prepared = match prepare_listeners(bind, ports) {
            Ok(prepared) => prepared,
            Err(error) => {
                self.restore(old_bind, &old_ports, state);
                return Err(error);
            }
        };
        self.bind = bind;
        for (port, listener) in prepared {
            self.spawn_listener(listener, port, state.clone());
        }
        Ok(())
    }

    fn restore(&mut self, bind: IpAddr, ports: &BTreeSet<u16>, state: Arc<AppState>) {
        self.bind = bind;
        match prepare_listeners(bind, ports) {
            Ok(prepared) => {
                for (port, listener) in prepared {
                    self.spawn_listener(listener, port, state.clone());
                }
            }
            Err(error) => event!(
                Level::ERROR,
                %error,
                "failed to restore the previous listeners after a bind change"
            ),
        }
    }

    /// Clone of the in-flight counter, shared with the HTTP/3 listener.
    pub(crate) fn inflight(&self) -> Inflight {
        self.inflight.clone()
    }

    /// Stop accepting new connections, wait for in-flight requests, and report
    /// whether the drain finished within the limit.
    pub async fn shutdown(&mut self, drain_limit: Duration) -> bool {
        let _ = self.shutdown.send(true);
        for (_, handle) in self.tasks.drain() {
            let _ = handle.await;
        }
        self.inflight.wait_idle(drain_limit).await
    }
}

fn prepare_listeners(
    bind: IpAddr,
    ports: &BTreeSet<u16>,
) -> anyhow::Result<Vec<(u16, TcpListener)>> {
    let mut prepared = Vec::with_capacity(ports.len());
    for port in ports {
        prepared.push((*port, bind_tcp_listener(bind, *port)?));
    }
    Ok(prepared)
}

pub(crate) fn bind_tcp_listener(bind: IpAddr, port: u16) -> anyhow::Result<TcpListener> {
    let socket = if bind.is_ipv4() {
        TcpSocket::new_v4()
    } else {
        TcpSocket::new_v6()
    }
    .with_context(|| format!("failed to create a socket for port {port}"))?;
    socket
        .set_reuseaddr(true)
        .with_context(|| format!("failed to enable SO_REUSEADDR on port {port}"))?;
    #[cfg(target_family = "unix")]
    socket
        .set_reuseport(true)
        .with_context(|| format!("failed to enable SO_REUSEPORT on port {port}"))?;
    socket
        .bind(SocketAddr::new(bind, port))
        .with_context(|| format!("failed to bind port {port}"))?;
    socket
        .listen(1024)
        .with_context(|| format!("failed to listen on port {port}"))
}

fn hot_update_mode() -> bool {
    std::env::var("GATEWAY_HOT_UPDATE").is_ok_and(|value| value == "1")
}

async fn serve_listener(
    listener: TcpListener,
    port: u16,
    state: Arc<AppState>,
    mut shutdown: watch::Receiver<bool>,
    inflight: Inflight,
    connections: Arc<ConnectionLimiter>,
) -> anyhow::Result<()> {
    event!(Level::INFO, port, "gateway listener started");

    loop {
        let (stream, peer) = tokio::select! {
            _ = shutdown.changed() => {
                event!(Level::INFO, port, "listener stopped accepting connections");
                return Ok(());
            }
            accepted = listener.accept() => match accepted {
                Ok(connection) => connection,
                Err(error) => {
                    event!(Level::WARN, port, %error, "accept failed");
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                }
            }
        };

        let permit = match connections.try_acquire() {
            Some(permit) => permit,
            None => {
                event!(
                    Level::WARN,
                    port,
                    "connection limit reached; dropping new connection"
                );
                drop(stream);
                continue;
            }
        };

        let state = state.clone();
        let max_header_bytes = state.max_header_bytes();
        let guard = inflight.enter();
        tokio::spawn(async move {
            let _permit = permit;
            let _guard = guard;
            if let Err(error) = handle_connection(state, stream, peer, max_header_bytes).await {
                event!(Level::DEBUG, %peer, %error, "connection closed with an error");
            }
        });
    }
}

async fn handle_connection(
    state: Arc<AppState>,
    mut stream: TcpStream,
    peer: SocketAddr,
    max_header_bytes: usize,
) -> anyhow::Result<()> {
    let proxy = proxy_protocol::read_header(&mut stream)
        .await
        .context("failed to read the PROXY protocol header")?;
    if proxy.present {
        event!(Level::DEBUG, source = ?proxy.source, "PROXY protocol header received");
    }

    let mut first_byte = [0u8; 1];
    let read = stream.peek(&mut first_byte).await?;
    if read == 0 {
        return Ok(());
    }

    if first_byte[0] == 0x16 {
        let stream = state
            .tls_acceptor
            .accept(stream)
            .await
            .context("TLS handshake failed")?;
        serve(state, stream, peer, "https", proxy.source, max_header_bytes).await
    } else {
        serve(state, stream, peer, "http", proxy.source, max_header_bytes).await
    }
}

async fn serve<S>(
    state: Arc<AppState>,
    io: S,
    peer: SocketAddr,
    scheme: &'static str,
    proxy_source: Option<SocketAddr>,
    max_header_bytes: usize,
) -> anyhow::Result<()>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let alt_svc = state.alt_svc();
    let service = service_fn(move |request| {
        let state = state.clone();
        let alt_svc = alt_svc.clone();
        async move {
            let host = proxy::parts_host(request.headers(), request.uri());
            let method = request.method().clone();
            let mut response =
                proxy::handle(state.clone(), request, peer, scheme, proxy_source).await;
            response = proxy::custom_error_response(&state, &host, &method, response);
            // Only advertise h3 over TLS; HTTP/3 requires TLS 1.3.
            if scheme == "https"
                && let Some(value) = alt_svc
            {
                response
                    .headers_mut()
                    .insert(http::HeaderName::from_static("alt-svc"), value);
            }
            Ok::<_, Infallible>(response)
        }
    });

    let mut builder = hyper_util::server::conn::auto::Builder::new(TokioExecutor::new());
    builder.http1().max_buf_size(max_header_bytes);
    builder
        .http2()
        .max_header_list_size(u32::try_from(max_header_bytes).unwrap_or(u32::MAX));
    builder
        .serve_connection_with_upgrades(TokioIo::new(io), service)
        .await
        .map_err(|error| anyhow::anyhow!("HTTP connection failed: {error}"))?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn inflight_wait_tracks_open_connections() {
        let inflight = Inflight::default();
        let guard = inflight.enter();
        assert!(
            !inflight.wait_idle(Duration::from_millis(30)).await,
            "a live connection must prevent the drain from completing"
        );
        drop(guard);
        assert!(
            inflight.wait_idle(Duration::from_secs(1)).await,
            "the drain must complete after the last connection closes"
        );
    }

    #[test]
    fn connection_limit_can_shrink_and_grow() {
        let limiter = ConnectionLimiter::new(1);
        let first = limiter.try_acquire().expect("first connection");
        assert!(limiter.try_acquire().is_none());

        limiter.set_max(2);
        let second = limiter.try_acquire().expect("second connection");
        limiter.set_max(1);
        assert!(limiter.try_acquire().is_none());

        drop(first);
        assert!(limiter.try_acquire().is_none());
        drop(second);
        let third = limiter.try_acquire().expect("freed slot");
        drop(third);
    }
}
