//! Routing tables, per-site proxy headers, certificate store and process state.

use std::{
    collections::{HashMap, HashSet},
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
};

use anyhow::Context;
use bytes::Bytes;
use http::{HeaderMap, HeaderName, HeaderValue, Uri};
use http_body_util::{Full, combinators::BoxBody};
use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use percent_encoding::percent_decode_str;
use rustls::pki_types::pem::PemObject;
use rustls::sign::CertifiedKey;
use tokio::sync::{mpsc, watch};
use tokio_rustls::TlsAcceptor;
use url::Url;

use crate::access::AccessEvent;
use crate::cache::{Cache, CacheConfig};
use crate::health::{BackendHealth, HealthCheckConfig, backend_key};
use crate::node::NodeInfo;
use crate::ratelimit::{RateLimitConfig, RateLimiter};

pub type UpstreamConnector = HttpsConnector<HttpConnector>;
pub type BoxError = Box<dyn std::error::Error + Send + Sync>;
pub type GatewayBody = BoxBody<Bytes, BoxError>;
pub type UpstreamClient = Client<UpstreamConnector, GatewayBody>;
pub type BufferedUpstreamClient = Client<UpstreamConnector, Full<Bytes>>;

/// Per-site upstream TLS policy; the gateway caches one client set per policy.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct UpstreamTlsProfile {
    pub ca_file: Option<PathBuf>,
    pub insecure: bool,
    pub native_roots: bool,
}

pub struct UpstreamClients {
    pub client: UpstreamClient,
    pub grpc_client: UpstreamClient,
    pub buffered_client: BufferedUpstreamClient,
    pub websocket_tls: Arc<rustls::ClientConfig>,
}

fn build_upstream_clients(profile: &UpstreamTlsProfile) -> anyhow::Result<UpstreamClients> {
    let tls = upstream_tls_config(
        profile.ca_file.as_deref(),
        profile.insecure,
        profile.native_roots,
    )?;
    let connector = upstream_connector(tls.clone());
    let client = Client::builder(hyper_util::rt::TokioExecutor::new()).build(connector.clone());

    let mut websocket_tls = tls;
    websocket_tls.alpn_protocols = vec![b"http/1.1".to_vec()];

    let mut grpc_builder = Client::builder(hyper_util::rt::TokioExecutor::new());
    grpc_builder.http2_only(true);
    let grpc_client = grpc_builder.build(connector.clone());
    let buffered_client = Client::builder(hyper_util::rt::TokioExecutor::new()).build(connector);

    Ok(UpstreamClients {
        client,
        grpc_client,
        buffered_client,
        websocket_tls: Arc::new(websocket_tls),
    })
}

/// Build the upstream TLS client configuration (webpki roots + optional PEM CA).
///
/// HTTP clients let hyper-rustls configure ALPN; the WebSocket upgrade path
/// derives its own config with ALPN fixed to http/1.1.
///
/// `insecure` disables certificate verification for lab/self-signed upstreams;
/// prefer adding the CA with `upstream_ca_file` when possible.
pub fn upstream_tls_config(
    ca_file: Option<&Path>,
    insecure: bool,
    native_roots: bool,
) -> anyhow::Result<rustls::ClientConfig> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());

    if native_roots {
        let native = rustls_native_certs::load_native_certs();
        let mut added = 0usize;
        for certificate in native.certs {
            if let Err(error) = roots.add(certificate) {
                tracing::warn!(%error, "failed to add a native root certificate");
            } else {
                added += 1;
            }
        }
        for error in native.errors {
            tracing::warn!(%error, "failed to load a native root certificate store entry");
        }
        tracing::info!(added, "added native root certificates for upstream TLS");
    }

    if let Some(path) = ca_file {
        let pem = std::fs::read(path)
            .with_context(|| format!("failed to read upstream CA file {}", path.display()))?;
        let certificates = rustls::pki_types::CertificateDer::pem_slice_iter(&pem)
            .collect::<Result<Vec<_>, _>>()
            .with_context(|| format!("failed to parse upstream CA file {}", path.display()))?;
        for certificate in certificates {
            roots
                .add(certificate)
                .with_context(|| format!("failed to add a CA from {}", path.display()))?;
        }
    }

    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .context("failed to select TLS protocol versions")?
        .with_root_certificates(roots)
        .with_no_client_auth();
    if insecure {
        tracing::warn!(
            "upstream TLS verification is disabled (GATEWAY_UPSTREAM_INSECURE); use only for trusted lab backends"
        );
        tls.dangerous()
            .set_certificate_verifier(Arc::new(NoCertificateVerification(
                rustls::crypto::ring::default_provider().signature_verification_algorithms,
            )));
    }
    Ok(tls)
}

#[derive(Debug)]
struct NoCertificateVerification(rustls::crypto::WebPkiSupportedAlgorithms);

impl rustls::client::danger::ServerCertVerifier for NoCertificateVerification {
    fn verify_server_cert(
        &self,
        _end_entity: &rustls::pki_types::CertificateDer<'_>,
        _intermediates: &[rustls::pki_types::CertificateDer<'_>],
        _server_name: &rustls::pki_types::ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.0)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.0)
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.supported_schemes()
    }
}

/// Build the Alt-Svc value that advertises the HTTP/3 UDP port.
pub fn alt_svc_value(port: u16) -> HeaderValue {
    HeaderValue::from_str(&format!("h3=\":{port}\"; ma=86400"))
        .expect("the Alt-Svc value is always valid")
}

/// Build the upstream connector used for both HTTP/1.1 and HTTP/2 backends.
///
/// hyper-rustls configures ALPN itself; pre-setting it panics.
pub fn upstream_connector(tls: rustls::ClientConfig) -> UpstreamConnector {
    HttpsConnectorBuilder::new()
        .with_tls_config(tls)
        .https_or_http()
        .enable_http1()
        .enable_http2()
        .build()
}

/// Runtime limits assembled from [server] configuration.
pub struct StateLimits {
    pub cache_max_size_bytes: u64,
    pub cache_persist_path: Option<PathBuf>,
    pub cache_persist_interval_secs: u64,
    /// Optional shared on-disk L2 cache directory.
    pub cache_dir: Option<PathBuf>,
    /// Maximum total size of the shared L2 cache in bytes; zero is unlimited.
    pub cache_dir_max_bytes: u64,
    /// Optional root for the versioned on-disk mirror of website assets.
    pub static_dir: Option<PathBuf>,
    pub max_request_body_bytes: u64,
    pub max_response_body_bytes: u64,
    pub max_header_bytes: usize,
    pub connect_ports: Vec<u16>,
    pub h3_port: Option<u16>,
    pub rate_limit: RateLimitConfig,
    pub error_page_attribution: bool,
}

pub struct AppState {
    pub routing: RwLock<Arc<Routing>>,
    pub certs: Arc<RwLock<Arc<CertStore>>>,
    pub tls_acceptor: TlsAcceptor,
    default_upstream_tls: RwLock<UpstreamTlsProfile>,
    default_upstream_clients: RwLock<Arc<UpstreamClients>>,
    upstream_clients: RwLock<HashMap<UpstreamTlsProfile, Arc<UpstreamClients>>>,
    pub cache: Cache,
    /// Optional path for a persistent cache snapshot.
    cache_persist_path: RwLock<Option<PathBuf>>,
    cache_persist_interval_secs: AtomicU64,
    /// Optional root for the versioned on-disk mirror of website assets.
    /// Fixed for the lifetime of the process; unset disables disk mirroring.
    static_dir: Option<PathBuf>,
    /// In-flight cache fills, keyed by cache key, for request coalescing.
    cache_flights: Mutex<HashMap<String, watch::Sender<bool>>>,
    pub logs: mpsc::Sender<AccessEvent>,
    pub node: NodeInfo,
    max_request_body_bytes: AtomicU64,
    max_response_body_bytes: AtomicU64,
    max_header_bytes: AtomicUsize,
    /// Ports allowed as HTTP CONNECT tunnel targets.
    connect_ports: RwLock<Arc<[u16]>>,
    /// Alt-Svc header advertised on TLS responses when HTTP/3 is enabled.
    alt_svc: RwLock<Option<HeaderValue>>,
    /// Per-client-IP rate limiter (disabled by default).
    pub rate_limiter: RateLimiter,
    /// Upstream health state shared with the probe task.
    pub backend_health: Arc<BackendHealth>,
    /// Whether HTML error pages link back to the WebGateway project.
    /// Reloadable at runtime (SIGHUP, U-20).
    error_page_attribution: AtomicBool,
}

impl AppState {
    pub fn new(
        node: NodeInfo,
        certs: Arc<RwLock<Arc<CertStore>>>,
        logs: mpsc::Sender<AccessEvent>,
        upstream_ca_file: Option<&Path>,
        insecure_upstream_tls: bool,
        native_upstream_roots: bool,
        limits: StateLimits,
    ) -> anyhow::Result<Self> {
        let StateLimits {
            cache_max_size_bytes,
            cache_persist_path,
            cache_persist_interval_secs,
            cache_dir,
            cache_dir_max_bytes,
            static_dir,
            max_request_body_bytes,
            max_response_body_bytes,
            max_header_bytes,
            connect_ports,
            h3_port,
            rate_limit,
            error_page_attribution,
        } = limits;
        let tls_acceptor = crate::tls::acceptor(certs.clone())?;
        let default_upstream_tls = UpstreamTlsProfile {
            ca_file: upstream_ca_file.map(Path::to_path_buf),
            insecure: insecure_upstream_tls,
            native_roots: native_upstream_roots,
        };
        let default_upstream_clients = Arc::new(build_upstream_clients(&default_upstream_tls)?);
        let mut clients = HashMap::new();
        clients.insert(
            default_upstream_tls.clone(),
            default_upstream_clients.clone(),
        );

        let cache = Cache::new(cache_max_size_bytes);
        if let Some(directory) = cache_dir {
            cache
                .enable_l2(directory, cache_dir_max_bytes)
                .context("failed to enable the shared L2 cache")?;
        }

        Ok(Self {
            routing: RwLock::new(Arc::new(Routing::default())),
            certs,
            tls_acceptor,
            default_upstream_tls: RwLock::new(default_upstream_tls),
            default_upstream_clients: RwLock::new(default_upstream_clients),
            upstream_clients: RwLock::new(clients),
            cache,
            cache_persist_path: RwLock::new(cache_persist_path),
            cache_persist_interval_secs: AtomicU64::new(cache_persist_interval_secs),
            static_dir,
            cache_flights: Mutex::new(HashMap::new()),
            rate_limiter: RateLimiter::new(rate_limit),
            backend_health: Arc::new(BackendHealth::default()),
            logs,
            node,
            max_request_body_bytes: AtomicU64::new(max_request_body_bytes),
            max_response_body_bytes: AtomicU64::new(max_response_body_bytes),
            max_header_bytes: AtomicUsize::new(max_header_bytes),
            connect_ports: RwLock::new(connect_ports.into()),
            alt_svc: RwLock::new(h3_port.map(alt_svc_value)),
            error_page_attribution: AtomicBool::new(error_page_attribution),
        })
    }

    pub fn error_page_attribution(&self) -> bool {
        self.error_page_attribution.load(Ordering::Relaxed)
    }

    pub fn set_error_page_attribution(&self, value: bool) {
        self.error_page_attribution.store(value, Ordering::Relaxed);
    }

    pub fn cache_persist_path(&self) -> Option<PathBuf> {
        self.cache_persist_path
            .read()
            .expect("cache persistence lock poisoned")
            .clone()
    }

    pub fn cache_persist_interval_secs(&self) -> u64 {
        self.cache_persist_interval_secs
            .load(Ordering::Relaxed)
            .max(5)
    }

    /// Root of the versioned on-disk asset mirror, when configured.
    pub fn static_dir(&self) -> Option<&Path> {
        self.static_dir.as_deref()
    }

    pub fn set_cache_persistence(&self, path: Option<PathBuf>, interval_secs: u64) {
        *self
            .cache_persist_path
            .write()
            .expect("cache persistence lock poisoned") = path;
        self.cache_persist_interval_secs
            .store(interval_secs.max(5), Ordering::Relaxed);
    }

    pub fn max_request_body_bytes(&self) -> u64 {
        self.max_request_body_bytes.load(Ordering::Relaxed)
    }

    pub fn max_response_body_bytes(&self) -> u64 {
        self.max_response_body_bytes.load(Ordering::Relaxed)
    }

    pub fn max_header_bytes(&self) -> usize {
        self.max_header_bytes.load(Ordering::Relaxed)
    }

    pub fn connect_port_allowed(&self, port: u16) -> bool {
        self.connect_ports
            .read()
            .expect("connect ports lock poisoned")
            .contains(&port)
    }

    pub fn alt_svc(&self) -> Option<HeaderValue> {
        self.alt_svc.read().expect("alt-svc lock poisoned").clone()
    }

    pub fn set_alt_svc(&self, h3_port: Option<u16>) {
        *self.alt_svc.write().expect("alt-svc lock poisoned") = h3_port.map(alt_svc_value);
    }

    /// Apply the reloadable request/body/header limits and CONNECT allow-list.
    pub fn set_runtime_limits(
        &self,
        max_header_bytes: usize,
        max_request_body_bytes: u64,
        max_response_body_bytes: u64,
        connect_ports: Vec<u16>,
    ) {
        self.max_header_bytes
            .store(max_header_bytes, Ordering::Relaxed);
        self.max_request_body_bytes
            .store(max_request_body_bytes, Ordering::Relaxed);
        self.max_response_body_bytes
            .store(max_response_body_bytes, Ordering::Relaxed);
        *self
            .connect_ports
            .write()
            .expect("connect ports lock poisoned") = connect_ports.into();
    }

    pub fn upstream_tls(&self) -> UpstreamTlsProfile {
        self.default_upstream_tls
            .read()
            .expect("upstream TLS lock poisoned")
            .clone()
    }

    /// Rebuild the default upstream TLS client and drop per-site clients so
    /// the next request picks up the new CA/profile.
    pub fn apply_upstream_tls(&self, profile: UpstreamTlsProfile) -> anyhow::Result<()> {
        let clients = Arc::new(build_upstream_clients(&profile)?);
        {
            let mut default = self
                .default_upstream_tls
                .write()
                .expect("upstream TLS lock poisoned");
            *default = profile.clone();
            *self
                .default_upstream_clients
                .write()
                .expect("upstream client lock poisoned") = clients.clone();
        }
        let mut clients_by_profile = self
            .upstream_clients
            .write()
            .expect("upstream client lock poisoned");
        clients_by_profile.clear();
        clients_by_profile.insert(profile, clients);
        Ok(())
    }

    pub fn site_for_host(&self, host: &str) -> Option<Arc<Site>> {
        self.routing
            .read()
            .expect("routing lock poisoned")
            .lookup(host)
    }

    pub fn current_default_cert(&self) -> Arc<CertifiedKey> {
        self.certs
            .read()
            .expect("certificate store lock poisoned")
            .default_key()
    }

    pub fn apply_config(&self, routing: Arc<Routing>, certs: Arc<CertStore>) {
        // Capture the routing that is being replaced so only the hosts whose
        // configuration changed lose their cached responses. A certificate-only
        // sync rebuilds an identical routing table and keeps the cache intact.
        let changed = {
            let current = self.routing.read().expect("routing lock poisoned");
            changed_hosts(&current, &routing)
        };
        *self.routing.write().expect("routing lock poisoned") = routing;
        *self.certs.write().expect("certificate store lock poisoned") = certs;
        if !changed.is_empty() {
            self.cache.remove_hosts(&changed);
        }

        // CA files may have changed on disk; keep the default client and
        // rebuild per-site clients lazily on the next request.
        let default_profile = self
            .default_upstream_tls
            .read()
            .expect("upstream TLS lock poisoned")
            .clone();
        let default_clients = self
            .default_upstream_clients
            .read()
            .expect("upstream client lock poisoned")
            .clone();
        let mut clients = self
            .upstream_clients
            .write()
            .expect("upstream client lock poisoned");
        clients.clear();
        clients.insert(default_profile, default_clients);
    }

    /// Load the cache snapshot after the initial configuration sync. The
    /// initial sync starts from empty routing, so it does not invalidate
    /// anything the snapshot is about to restore.
    pub fn load_cache(&self) -> anyhow::Result<usize> {
        match self.cache_persist_path() {
            Some(path) => self.cache.load_from_path(&path),
            None => Ok(0),
        }
    }

    /// Persist the cache when a snapshot path is configured.
    pub fn save_cache(&self) -> anyhow::Result<usize> {
        match self.cache_persist_path() {
            Some(path) => self.cache.save_to_path(&path),
            None => Ok(0),
        }
    }

    /// Return the cached upstream client set for a site, falling back to the
    /// process-wide default if a per-site CA cannot be loaded.
    /// Start or join an in-flight cache fill. The leader must drop a
    /// `CacheFlightGuard` when the fill finishes (success or failure).
    pub fn begin_cache_flight(&self, key: &str) -> (watch::Receiver<bool>, bool) {
        let mut flights = self
            .cache_flights
            .lock()
            .expect("cache flight lock poisoned");
        if let Some(sender) = flights.get(key) {
            return (sender.subscribe(), false);
        }
        let (sender, receiver) = watch::channel(false);
        flights.insert(key.to_string(), sender);
        (receiver, true)
    }

    pub fn finish_cache_flight(&self, key: &str) {
        let sender = self
            .cache_flights
            .lock()
            .expect("cache flight lock poisoned")
            .remove(key);
        if let Some(sender) = sender {
            let _ = sender.send(true);
        }
    }

    pub fn clients_for(&self, site: &Site) -> Arc<UpstreamClients> {
        self.clients_for_profile(site.upstream_tls.as_ref())
    }

    pub fn clients_for_profile(
        &self,
        profile: Option<&UpstreamTlsProfile>,
    ) -> Arc<UpstreamClients> {
        let default_profile = self
            .default_upstream_tls
            .read()
            .expect("upstream TLS lock poisoned")
            .clone();
        let default_clients = self
            .default_upstream_clients
            .read()
            .expect("upstream client lock poisoned")
            .clone();
        let profile = profile.cloned().unwrap_or_else(|| default_profile.clone());
        if profile == default_profile {
            return default_clients;
        }
        if let Some(clients) = self
            .upstream_clients
            .read()
            .expect("upstream client lock poisoned")
            .get(&profile)
            .cloned()
        {
            return clients;
        }

        match build_upstream_clients(&profile) {
            Ok(clients) => {
                let clients = Arc::new(clients);
                self.upstream_clients
                    .write()
                    .expect("upstream client lock poisoned")
                    .insert(profile, clients.clone());
                clients
            }
            Err(error) => {
                tracing::warn!(
                    ca_file = ?profile.ca_file,
                    insecure = profile.insecure,
                    %error,
                    "failed to build per-site upstream TLS clients; using default"
                );
                default_clients
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct Backend {
    pub url: Url,
    /// Legacy prefix match. Kept for compatibility with existing rows.
    pub match_path: Option<String>,
    pub rules: MatchRules,
    /// Relative share inside the active priority group (minimum 1).
    pub weight: u32,
    /// Lower values are preferred; higher values form standby groups.
    pub priority: u32,
}

/// Per-backend routing rules; all configured conditions must match.
#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct MatchRules {
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub user_agent: Option<String>,
    #[serde(default)]
    pub query: HashMap<String, String>,
    #[serde(default)]
    pub method: Vec<String>,
}

impl MatchRules {
    /// True when the backend has any explicit rule; a rule-less backend is a
    /// catch-all and must not suppress SPA fallback.
    pub fn has_conditions(&self) -> bool {
        self.path.is_some()
            || self.user_agent.is_some()
            || !self.query.is_empty()
            || !self.method.is_empty()
    }

    pub fn matches(&self, context: &MatchContext<'_>) -> bool {
        if let Some(pattern) = &self.path
            && !glob_match(pattern, context.path)
        {
            return false;
        }

        if let Some(pattern) = &self.user_agent {
            let Some(user_agent) = context.user_agent else {
                return false;
            };
            if !glob_match(
                &pattern.to_ascii_lowercase(),
                &user_agent.to_ascii_lowercase(),
            ) {
                return false;
            }
        }

        if !self.query.is_empty() {
            let pairs: Vec<(String, String)> = context
                .query
                .map(|query| {
                    url::form_urlencoded::parse(query.as_bytes())
                        .into_owned()
                        .collect()
                })
                .unwrap_or_default();

            for (key, expected) in &self.query {
                let matched = pairs
                    .iter()
                    .any(|(name, value)| name == key && (expected.is_empty() || value == expected));
                if !matched {
                    return false;
                }
            }
        }

        self.method.is_empty()
            || self
                .method
                .iter()
                .any(|method| method.eq_ignore_ascii_case(context.method))
    }
}

#[derive(Debug, Clone, Copy)]
pub struct MatchContext<'a> {
    pub path: &'a str,
    pub query: Option<&'a str>,
    pub method: &'a str,
    pub user_agent: Option<&'a str>,
}

/// Minimal glob matcher: `*` matches any sequence, `?` matches one character.
fn glob_match(pattern: &str, value: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let value: Vec<char> = value.chars().collect();

    let (mut pattern_index, mut value_index) = (0usize, 0usize);
    let mut star: Option<usize> = None;
    let mut star_value_index = 0usize;

    while value_index < value.len() {
        if pattern_index < pattern.len()
            && (pattern[pattern_index] == '?' || pattern[pattern_index] == value[value_index])
        {
            pattern_index += 1;
            value_index += 1;
        } else if pattern_index < pattern.len() && pattern[pattern_index] == '*' {
            star = Some(pattern_index);
            star_value_index = value_index;
            pattern_index += 1;
        } else if let Some(star_index) = star {
            pattern_index = star_index + 1;
            star_value_index += 1;
            value_index = star_value_index;
        } else {
            return false;
        }
    }

    while pattern_index < pattern.len() && pattern[pattern_index] == '*' {
        pattern_index += 1;
    }

    pattern_index == pattern.len()
}

#[derive(Debug, Clone)]
pub struct HeaderRule {
    pub name: HeaderName,
    pub template: String,
}

/// Per-website request header rules.
///
/// The defaults mirror the previous hard-coded behaviour; a website config can
/// replace them with its own map or disable them by providing an empty map.
#[derive(Debug, Clone)]
pub struct ProxyHeaders {
    pub set: Vec<HeaderRule>,
    pub remove: Vec<HeaderName>,
}

impl Default for ProxyHeaders {
    fn default() -> Self {
        Self::defaults()
    }
}

impl ProxyHeaders {
    pub fn defaults() -> Self {
        let defaults = [
            ("X-Real-IP", "$remote_addr"),
            ("X-Forwarded-For", "$remote_addr"),
            ("X-Forwarded-Proto", "$scheme"),
            ("X-Forwarded-Host", "$host"),
        ]
        .into_iter()
        .map(|(name, template)| (name.to_string(), template.to_string()))
        .collect();

        Self::from_parts(defaults, Vec::new())
    }

    pub fn from_config(set: HashMap<String, String>, remove: Vec<String>) -> Self {
        Self::from_parts(set, remove)
    }

    fn from_parts(set: HashMap<String, String>, remove: Vec<String>) -> Self {
        let mut rules: Vec<HeaderRule> = set
            .into_iter()
            .filter_map(|(name, template)| {
                parse_header_name(&name).map(|name| HeaderRule { name, template })
            })
            .collect();
        rules.sort_by(|left, right| left.name.as_str().cmp(right.name.as_str()));

        let remove = remove
            .into_iter()
            .filter_map(|name| parse_header_name(&name))
            .collect();

        Self { set: rules, remove }
    }

    /// Apply the configured set/remove rules to outgoing upstream headers.
    pub fn apply(&self, headers: &mut HeaderMap, host: &str, scheme: &str, client_ip: IpAddr) {
        let remote_addr = client_ip.to_string();

        for rule in &self.set {
            let value = rule
                .template
                .replace("$remote_addr", &remote_addr)
                .replace("$scheme", scheme)
                .replace("$host", host);

            match HeaderValue::from_str(&value) {
                Ok(value) => {
                    headers.insert(rule.name.clone(), value);
                }
                Err(error) => {
                    tracing::debug!(header = %rule.name, value = %value, %error, "ignoring invalid proxy header value");
                }
            }
        }

        for name in &self.remove {
            headers.remove(name);
        }
    }
}

/// How the real client IP is derived for a website.
#[derive(Debug, Clone, Copy, Default, serde::Deserialize)]
#[serde(tag = "type", content = "data")]
pub enum ClientIpMode {
    #[serde(rename = "raw", alias = "Raw")]
    #[default]
    Raw,
    #[serde(rename = "proxyProtocol", alias = "proxy_protocol")]
    ProxyProtocol,
    #[serde(rename = "xForwardedFor", alias = "x-forwarded-for")]
    XForwardedFor(Option<usize>),
    #[serde(rename = "xRealIP", alias = "xRealIp", alias = "x-real-ip")]
    XRealIP,
}

impl ClientIpMode {
    pub fn resolve(
        &self,
        peer: SocketAddr,
        proxy_source: Option<SocketAddr>,
        headers: &HeaderMap,
    ) -> IpAddr {
        match self {
            Self::Raw => peer.ip(),
            Self::ProxyProtocol => proxy_source
                .map(|source| source.ip())
                .unwrap_or_else(|| peer.ip()),
            Self::XForwardedFor(index) => {
                forwarded_for(headers, *index).unwrap_or_else(|| peer.ip())
            }
            Self::XRealIP => header_ip(headers, "x-real-ip").unwrap_or_else(|| peer.ip()),
        }
    }
}

fn forwarded_for(headers: &HeaderMap, index: Option<usize>) -> Option<IpAddr> {
    let value = headers.get("x-forwarded-for")?.to_str().ok()?;
    let hops: Vec<&str> = value
        .split(',')
        .map(str::trim)
        .filter(|hop| !hop.is_empty())
        .collect();

    let index = index.unwrap_or(0);
    hops.get(index)
        .or_else(|| hops.last())
        .and_then(|hop| hop.parse().ok())
}

fn header_ip(headers: &HeaderMap, name: &str) -> Option<IpAddr> {
    headers.get(name)?.to_str().ok()?.trim().parse().ok()
}

fn parse_header_name(name: &str) -> Option<HeaderName> {
    match HeaderName::from_bytes(name.to_ascii_lowercase().as_bytes()) {
        Ok(name) => Some(name),
        Err(error) => {
            tracing::warn!(header = %name, %error, "ignoring invalid proxy header name");
            None
        }
    }
}

/// Releases a cache single-flight when the leader leaves the request path.
pub struct CacheFlightGuard {
    state: Arc<AppState>,
    key: String,
}

impl CacheFlightGuard {
    pub fn new(state: Arc<AppState>, key: String) -> Self {
        Self { state, key }
    }
}

impl Drop for CacheFlightGuard {
    fn drop(&mut self) {
        self.state.finish_cache_flight(&self.key);
    }
}

/// Optional per-site CONNECT policy. Absent preserves the gateway-wide
/// allowlist behaviour; present requires an explicit enabled/ports decision.
#[derive(Debug, Clone, Default, serde::Deserialize)]
#[serde(default)]
pub struct ConnectConfig {
    pub enabled: bool,
    pub ports: Vec<u16>,
}

/// In-memory copy of a website_assets row. Content is shared cheaply between
/// the site store and custom error-page responses.
#[derive(Debug, Clone)]
pub struct Asset {
    pub content: Bytes,
    pub content_type: String,
    pub etag: String,
}

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(default)]
pub struct StaticConfig {
    pub enabled: bool,
    /// Absolute asset path served for directory requests and SPA fallback.
    pub index: String,
    /// Serve index for extensionless paths that do not match an asset.
    pub spa: bool,
    pub cache_control: String,
}

impl Default for StaticConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            index: "/index.html".to_string(),
            spa: false,
            cache_control: "public, max-age=60".to_string(),
        }
    }
}

impl StaticConfig {
    pub fn sanitized(mut self) -> Self {
        if !self.index.starts_with('/') {
            self.index = format!("/{}", self.index.trim_start_matches('/'));
        }
        if self.index == "/" {
            self.index = "/index.html".to_string();
        }
        if self.cache_control.contains('\r') || self.cache_control.contains('\n') {
            self.cache_control = "public, max-age=60".to_string();
        }
        self
    }
}

/// One site-level request rewrite from websites.config.rewrites.
///
/// The match is either the legacy form (static text, {name} segments and a
/// trailing *) or a regular expression with named groups such as (?P<name>...)
/// or (?<name>...). Named groups and legacy parameters are reused in target
/// with {name}. Matched requests are proxied with the rewritten path/query
/// before static lookup.
#[derive(Debug, Clone)]
pub struct RewriteRule {
    matcher: RewriteMatcher,
    target_path: Option<String>,
    target_query: Option<String>,
    methods: Vec<String>,
}

#[derive(Debug, Clone)]
enum RewriteMatcher {
    Legacy(Vec<RewriteToken>),
    Regex(regex::Regex),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum RewriteToken {
    Literal(String),
    Param(String),
    Rest,
}

/// Raw rewrite rule as stored in websites.config.rewrites.
#[derive(Debug, Clone, Default, serde::Deserialize)]
#[serde(default)]
pub struct RewriteRuleConfig {
    #[serde(rename = "match")]
    pub pattern: String,
    pub target: Option<String>,
    pub methods: Vec<String>,
    /// Force regular-expression matching even when the pattern has no named
    /// groups. Patterns with (?P<name>...) or (?<name>...) are regex anyway.
    pub regex: bool,
}

impl RewriteRule {
    pub fn parse(config: RewriteRuleConfig) -> Result<Self, String> {
        let pattern = config.pattern.trim();
        if pattern.is_empty() {
            return Err("rewrite match must not be empty".to_string());
        }
        let is_regex = config.regex || pattern.contains("(?P<") || pattern.contains("(?<");
        let (matcher, params, has_rest) = if is_regex {
            let regex = regex::Regex::new(&format!(r"\A(?:{pattern})\z"))
                .map_err(|error| format!("invalid rewrite regex: {error}"))?;
            let params = regex
                .capture_names()
                .flatten()
                .map(str::to_string)
                .collect::<Vec<_>>();
            (RewriteMatcher::Regex(regex), params, false)
        } else {
            let (tokens, params, has_rest) = parse_legacy_rewrite(pattern)?;
            (RewriteMatcher::Legacy(tokens), params, has_rest)
        };

        let mut methods = Vec::with_capacity(config.methods.len());
        for method in config.methods {
            let method = method.trim().to_ascii_uppercase();
            if method.is_empty()
                || !method
                    .chars()
                    .all(|character| character.is_ascii_alphabetic())
            {
                return Err(format!("invalid rewrite method: {method}"));
            }
            methods.push(method);
        }

        let target = config
            .target
            .as_deref()
            .map(str::trim)
            .filter(|target| !target.is_empty());
        let (target_path, target_query) = match target {
            Some(target) => {
                if !target.starts_with('/') {
                    return Err("rewrite target must start with '/'".to_string());
                }
                match target.split_once('?') {
                    Some((path, query)) => (Some(path.to_string()), Some(query.to_string())),
                    None => (Some(target.to_string()), None),
                }
            }
            None => (None, None),
        };
        for template in target_path.iter().chain(target_query.iter()) {
            validate_rewrite_template(template, &params, has_rest)?;
        }

        Ok(Self {
            matcher,
            target_path,
            target_query,
            methods,
        })
    }

    /// Match one raw request path and return the rewritten path and query.
    pub fn rewrite(
        &self,
        method: &str,
        path: &str,
        query: Option<&str>,
    ) -> Option<(String, Option<String>)> {
        if !self.methods.is_empty()
            && !self
                .methods
                .iter()
                .any(|allowed| allowed.eq_ignore_ascii_case(method))
        {
            return None;
        }
        let captures = self.captures(path)?;
        let path = match &self.target_path {
            Some(target) => substitute_rewrite(target, &captures, false),
            None => path.to_string(),
        };
        let query = match &self.target_query {
            Some(template) => Some(substitute_rewrite(template, &captures, true)),
            None => query.map(str::to_string),
        };
        Some((path, query))
    }

    fn captures(&self, path: &str) -> Option<Vec<(String, String)>> {
        match &self.matcher {
            RewriteMatcher::Legacy(tokens) => legacy_rewrite_captures(tokens, path),
            RewriteMatcher::Regex(regex) => {
                let captures = regex.captures(path)?;
                let mut values = Vec::new();
                for name in regex.capture_names().flatten() {
                    let value = captures
                        .name(name)
                        .map(|value| value.as_str())
                        .unwrap_or("");
                    values.push((name.to_string(), value.to_string()));
                }
                Some(values)
            }
        }
    }
}

/// Parse the legacy pattern syntax into tokens and validate its shape.
fn parse_legacy_rewrite(pattern: &str) -> Result<(Vec<RewriteToken>, Vec<String>, bool), String> {
    if !pattern.starts_with('/') {
        return Err("rewrite match must start with '/'".to_string());
    }
    if pattern.contains('?') || pattern.contains('#') {
        return Err("rewrite match must not contain '?' or '#'".to_string());
    }

    let mut tokens = Vec::new();
    let mut params = Vec::new();
    let mut literal = String::new();
    let mut rest_seen = false;
    let mut previous_was_param = false;
    let mut chars = pattern.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '{' => {
                let mut name = String::new();
                let mut closed = false;
                for next in chars.by_ref() {
                    if next == '}' {
                        closed = true;
                        break;
                    }
                    name.push(next);
                }
                if !closed
                    || name.is_empty()
                    || !name
                        .chars()
                        .all(|character| character.is_ascii_alphanumeric() || character == '_')
                {
                    return Err("invalid rewrite placeholder; use {name}".to_string());
                }
                if previous_was_param {
                    return Err("rewrite placeholders must be separated by text".to_string());
                }
                push_literal(&mut tokens, &mut literal);
                params.push(name.clone());
                tokens.push(RewriteToken::Param(name));
                previous_was_param = true;
            }
            '*' => {
                if rest_seen || chars.peek().is_some() {
                    return Err("rewrite '*' must be the final character".to_string());
                }
                push_literal(&mut tokens, &mut literal);
                tokens.push(RewriteToken::Rest);
                rest_seen = true;
                previous_was_param = false;
            }
            '}' => return Err("unmatched '}' in rewrite match".to_string()),
            other => {
                literal.push(other);
                previous_was_param = false;
            }
        }
    }
    push_literal(&mut tokens, &mut literal);
    Ok((tokens, params, rest_seen))
}

fn legacy_rewrite_captures(tokens: &[RewriteToken], path: &str) -> Option<Vec<(String, String)>> {
    let mut rest = path;
    let mut captures = Vec::new();
    for token in tokens {
        match token {
            RewriteToken::Literal(literal) => {
                rest = rest.strip_prefix(literal.as_str())?;
            }
            RewriteToken::Param(name) => {
                let end = rest.find('/').unwrap_or(rest.len());
                if end == 0 {
                    return None;
                }
                captures.push((name.clone(), rest[..end].to_string()));
                rest = &rest[end..];
            }
            RewriteToken::Rest => {
                captures.push(("*".to_string(), rest.to_string()));
                rest = "";
            }
        }
    }
    rest.is_empty().then_some(captures)
}

fn push_literal(tokens: &mut Vec<RewriteToken>, literal: &mut String) {
    if !literal.is_empty() {
        tokens.push(RewriteToken::Literal(std::mem::take(literal)));
    }
}

fn validate_rewrite_template(
    template: &str,
    params: &[String],
    has_rest: bool,
) -> Result<(), String> {
    let mut chars = template.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '{' => {
                let mut name = String::new();
                let mut closed = false;
                for next in chars.by_ref() {
                    if next == '}' {
                        closed = true;
                        break;
                    }
                    name.push(next);
                }
                if !closed {
                    return Err("unterminated placeholder in rewrite target".to_string());
                }
                if !params.iter().any(|param| param == &name) {
                    return Err(format!("rewrite target uses unknown placeholder {name}"));
                }
            }
            '*' if !has_rest => {
                return Err("rewrite target uses '*' but the match has no '*'".to_string());
            }
            _ => {}
        }
    }
    Ok(())
}

fn substitute_rewrite(template: &str, captures: &[(String, String)], query_value: bool) -> String {
    let mut out = String::with_capacity(template.len());
    let mut chars = template.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '{' => {
                let mut name = String::new();
                for next in chars.by_ref() {
                    if next == '}' {
                        break;
                    }
                    name.push(next);
                }
                if let Some((_, value)) = captures.iter().find(|(key, _)| key == &name) {
                    push_rewrite_value(&mut out, value, query_value);
                }
            }
            '*' => {
                if let Some((_, value)) = captures.iter().find(|(key, _)| key == "*") {
                    push_rewrite_value(&mut out, value, query_value);
                }
            }
            other => out.push(other),
        }
    }
    out
}

fn push_rewrite_value(out: &mut String, value: &str, query_value: bool) {
    if query_value {
        let decoded = percent_decode_str(value).decode_utf8_lossy();
        out.push_str(&url::form_urlencoded::byte_serialize(decoded.as_bytes()).collect::<String>());
    } else {
        out.push_str(value);
    }
}

#[derive(Debug)]
pub struct Site {
    pub id: String,
    pub name: Option<String>,
    pub hosts: Vec<String>,
    /// Database revision of this website (and, through the asset trigger, of
    /// its assets). Used to invalidate only the cache entries a reload changed.
    pub updated_at: String,
    pub ports: Vec<u16>,
    pub backends: Vec<Backend>,
    pub headers: ProxyHeaders,
    pub client_ip: ClientIpMode,
    pub cache: CacheConfig,
    /// Upstream probing policy for this site (enabled by default).
    pub health_check: HealthCheckConfig,
    /// Optional per-site TLS override; None inherits the gateway default.
    pub upstream_tls: Option<UpstreamTlsProfile>,
    /// Optional per-site CONNECT policy; None inherits the global allowlist.
    pub connect: Option<ConnectConfig>,
    /// Site-level path rewrites applied before static lookup.
    pub rewrites: Vec<RewriteRule>,
    /// Status code -> asset path for site-level custom error pages.
    pub error_pages: HashMap<u16, String>,
    /// Assets loaded from PostgreSQL for this site, keyed by normalized path.
    pub assets: HashMap<String, Arc<Asset>>,
    /// Version directory of the last successful on-disk mirror publish.
    /// Metadata only: serving still reads from the in-memory assets.
    pub published_dir: Option<PathBuf>,
    pub static_config: StaticConfig,
    selector: AtomicUsize,
}

impl Site {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        id: String,
        name: Option<String>,
        hosts: Vec<String>,
        ports: Vec<u16>,
        backends: Vec<Backend>,
        headers: ProxyHeaders,
        client_ip: ClientIpMode,
        cache: CacheConfig,
        health_check: HealthCheckConfig,
        upstream_tls: Option<UpstreamTlsProfile>,
        connect: Option<ConnectConfig>,
    ) -> Self {
        Self {
            id,
            name,
            hosts,
            updated_at: String::new(),
            ports,
            backends,
            headers,
            client_ip,
            cache,
            health_check,
            upstream_tls,
            connect,
            rewrites: Vec::new(),
            error_pages: HashMap::new(),
            assets: HashMap::new(),
            published_dir: None,
            static_config: StaticConfig::default(),
            selector: AtomicUsize::new(0),
        }
    }

    /// Apply the first matching rewrite rule. None means the request keeps its
    /// original path/query and continues through static/backend handling.
    pub fn rewrite_uri(&self, method: &str, uri: &Uri) -> Option<Uri> {
        for rule in &self.rewrites {
            let Some((path, query)) = rule.rewrite(method, uri.path(), uri.query()) else {
                continue;
            };
            let target = match query {
                Some(query) => format!("{path}?{query}"),
                None => path,
            };
            let Ok(path_and_query) = target.parse() else {
                continue;
            };
            let mut parts = uri.clone().into_parts();
            parts.path_and_query = Some(path_and_query);
            if let Ok(uri) = Uri::from_parts(parts) {
                return Some(uri);
            }
        }
        None
    }

    /// True when any backend explicitly matches this request. Catch-all
    /// backends without rules do not count, so SPA routing keeps working.
    pub fn has_explicit_backend_route(&self, context: &MatchContext<'_>) -> bool {
        self.backends.iter().any(|backend| {
            let path_matches = match backend.match_path.as_deref() {
                Some(prefix) if !prefix.is_empty() => context.path.starts_with(prefix),
                _ => true,
            };
            path_matches && backend.rules.has_conditions() && backend.rules.matches(context)
        })
    }

    pub fn error_asset(&self, status: u16) -> Option<Arc<Asset>> {
        self.error_pages
            .get(&status)
            .and_then(|path| self.assets.get(path).cloned())
    }

    /// Pick the next backend in round-robin order, preferring matching rules
    /// and skipping backends that the health registry marked down. When every
    /// candidate is down the full set is used as a last resort.
    pub fn next_backend(
        &self,
        context: &MatchContext<'_>,
        health: Option<&BackendHealth>,
    ) -> Option<&Backend> {
        let matched: Vec<&Backend> = self
            .backends
            .iter()
            .filter(|backend| {
                let path_matches = match backend.match_path.as_deref() {
                    Some(prefix) if !prefix.is_empty() => context.path.starts_with(prefix),
                    _ => true,
                };
                path_matches && backend.rules.matches(context)
            })
            .collect();

        let candidates = if matched.is_empty() {
            self.backends.iter().collect::<Vec<_>>()
        } else {
            matched
        };
        if candidates.is_empty() {
            return None;
        }

        let candidates = match health {
            Some(health) => {
                let healthy: Vec<&Backend> = candidates
                    .into_iter()
                    .filter(|backend| {
                        health.is_healthy(&backend_key(&self.id, backend.url.as_str()))
                    })
                    .collect();
                if healthy.is_empty() {
                    // Everything is down: keep serving from the full set
                    // instead of failing every request.
                    self.backends.iter().collect::<Vec<_>>()
                } else {
                    healthy
                }
            }
            None => candidates,
        };

        // Prefer the lowest priority group (primary); higher values are standby.
        let priority = candidates
            .iter()
            .map(|backend| backend.priority)
            .min()
            .unwrap_or(0);
        let primary: Vec<&Backend> = candidates
            .into_iter()
            .filter(|backend| backend.priority == priority)
            .collect();
        let total_weight: u64 = primary
            .iter()
            .map(|backend| u64::from(backend.weight.max(1)))
            .sum();
        if total_weight == 0 {
            return primary.first().copied();
        }

        let mut index = self.selector.fetch_add(1, Ordering::Relaxed) as u64 % total_weight;
        let mut selected = primary[0];
        for backend in &primary {
            let weight = u64::from(backend.weight.max(1));
            if index < weight {
                selected = backend;
                break;
            }
            index -= weight;
        }

        Some(selected)
    }
}

#[derive(Default)]
pub struct Routing {
    exact: HashMap<String, Arc<Site>>,
    wildcard: Vec<(String, Arc<Site>)>,
}

impl Routing {
    pub fn build(sites: Vec<Arc<Site>>) -> Self {
        let mut exact = HashMap::new();
        let mut wildcard = Vec::new();

        for site in sites {
            for host in &site.hosts {
                let pattern = normalize_host(host);
                if pattern.is_empty() {
                    continue;
                }
                if let Some(suffix) = pattern.strip_prefix("*.") {
                    wildcard.push((format!(".{suffix}"), site.clone()));
                } else {
                    exact.insert(pattern, site.clone());
                }
            }
        }

        // Most specific wildcard first.
        wildcard.sort_by_key(|pattern| std::cmp::Reverse(pattern.0.len()));
        Self { exact, wildcard }
    }

    pub fn lookup(&self, host: &str) -> Option<Arc<Site>> {
        let host = normalize_host(host);
        if host.is_empty() {
            return None;
        }

        if let Some(site) = self.exact.get(&host) {
            return Some(site.clone());
        }

        for (suffix, site) in &self.wildcard {
            if let Some(prefix) = host.strip_suffix(suffix.as_str())
                && !prefix.is_empty()
                && !prefix.contains('.')
            {
                return Some(site.clone());
            }
        }

        None
    }

    pub fn host_count(&self) -> usize {
        self.exact.len() + self.wildcard.len()
    }

    /// Every distinct site, used by the health-probe scheduler.
    pub fn sites(&self) -> Vec<Arc<Site>> {
        let mut seen = HashSet::new();
        let mut sites = Vec::new();
        for site in self
            .exact
            .values()
            .chain(self.wildcard.iter().map(|(_, site)| site))
        {
            if seen.insert(site.id.clone()) {
                sites.push(site.clone());
            }
        }
        sites
    }

    /// Map each configured host pattern to the id of the site serving it.
    ///
    /// Wildcard patterns are kept in their `*.example.com` form. Exact hosts
    /// come from the lookup table, so a duplicated host reports the site that
    /// actually wins routing; wildcards keep the first match, like `lookup`.
    fn host_site_ids(&self) -> HashMap<String, String> {
        let mut map = HashMap::with_capacity(self.exact.len() + self.wildcard.len());
        for (host, site) in &self.exact {
            map.insert(host.clone(), site.id.clone());
        }
        for (suffix, site) in &self.wildcard {
            map.entry(format!("*{suffix}"))
                .or_insert_with(|| site.id.clone());
        }
        map
    }
}

/// The part of a site that decides whether its cached responses are stale.
struct SiteRevision {
    updated_at: String,
    hosts: Vec<String>,
}

fn site_revisions(routing: &Routing) -> HashMap<String, SiteRevision> {
    routing
        .sites()
        .into_iter()
        .map(|site| {
            (
                site.id.clone(),
                SiteRevision {
                    updated_at: site.updated_at.clone(),
                    hosts: site.hosts.clone(),
                },
            )
        })
        .collect()
}

fn add_normalized_hosts(target: &mut HashSet<String>, hosts: &[String]) {
    for host in hosts {
        let host = normalize_host(host);
        if !host.is_empty() {
            target.insert(host);
        }
    }
}

/// Hosts whose cached responses must be dropped when `old` is replaced by
/// `new`.
///
/// A host is invalidated when its site's `updated_at` changed, when its site
/// disappeared, or when it now routes to a different site. New hosts (and the
/// initial sync from an empty routing table) have no cached responses yet, so
/// they never cause a removal.
fn changed_hosts(old: &Routing, new: &Routing) -> HashSet<String> {
    let old_sites = site_revisions(old);
    let new_sites = site_revisions(new);
    let old_hosts = old.host_site_ids();
    let new_hosts = new.host_site_ids();
    let mut changed = HashSet::new();

    for (id, old_site) in &old_sites {
        match new_sites.get(id) {
            Some(new_site) if new_site.updated_at != old_site.updated_at => {
                add_normalized_hosts(&mut changed, &old_site.hosts);
            }
            None => add_normalized_hosts(&mut changed, &old_site.hosts),
            _ => {}
        }
    }

    for (host, old_id) in &old_hosts {
        match new_hosts.get(host) {
            // The host now belongs to a different site, or stopped routing.
            Some(new_id) if new_id != old_id => {
                changed.insert(host.clone());
            }
            None => {
                changed.insert(host.clone());
            }
            _ => {}
        }
    }
    for (host, new_id) in &new_hosts {
        if old_hosts.get(host).is_some_and(|old_id| old_id != new_id) {
            changed.insert(host.clone());
        }
    }

    changed
}

pub struct CertStore {
    exact: HashMap<String, Arc<CertifiedKey>>,
    wildcard: Vec<(String, Arc<CertifiedKey>)>,
    default: Arc<CertifiedKey>,
}

impl CertStore {
    pub fn build(
        entries: Vec<(Vec<String>, Arc<CertifiedKey>)>,
        default: Arc<CertifiedKey>,
    ) -> Self {
        let mut store = Self {
            exact: HashMap::new(),
            wildcard: Vec::new(),
            default,
        };

        for (hostnames, key) in entries {
            for hostname in hostnames {
                let hostname = normalize_host(&hostname);
                if hostname.is_empty() {
                    continue;
                }
                if let Some(suffix) = hostname.strip_prefix("*.") {
                    store.wildcard.push((format!(".{suffix}"), key.clone()));
                } else {
                    store.exact.insert(hostname, key.clone());
                }
            }
        }

        store
            .wildcard
            .sort_by_key(|pattern| std::cmp::Reverse(pattern.0.len()));
        store
    }

    pub fn default_key(&self) -> Arc<CertifiedKey> {
        self.default.clone()
    }

    pub fn hostname_count(&self) -> usize {
        self.exact.len() + self.wildcard.len()
    }

    pub fn lookup(&self, server_name: Option<&str>) -> Option<Arc<CertifiedKey>> {
        let Some(server_name) = server_name else {
            return Some(self.default_key());
        };

        let host = normalize_host(server_name);
        if let Some(key) = self.exact.get(&host) {
            return Some(key.clone());
        }

        for (suffix, key) in &self.wildcard {
            if let Some(prefix) = host.strip_suffix(suffix.as_str())
                && !prefix.is_empty()
                && !prefix.contains('.')
            {
                return Some(key.clone());
            }
        }

        Some(self.default_key())
    }
}

/// Normalize a Host header or certificate hostname for matching.
pub fn normalize_host(host: &str) -> String {
    let host = host.trim();

    let host = if let Some(rest) = host.strip_prefix('[') {
        match rest.find(']') {
            Some(index) => &rest[..index],
            None => host,
        }
    } else if let Some((name, port)) = host.rsplit_once(':')
        && !name.contains(':')
        && !port.is_empty()
        && port.chars().all(|character| character.is_ascii_digit())
    {
        name
    } else {
        host
    };

    host.trim_end_matches('.').to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_alt_svc_for_h3() {
        assert_eq!(
            alt_svc_value(8443).to_str().unwrap(),
            "h3=\":8443\"; ma=86400"
        );
    }

    fn backend(url: &str, match_path: Option<&str>) -> Backend {
        Backend {
            url: Url::parse(url).unwrap(),
            match_path: match_path.map(str::to_string),
            rules: MatchRules::default(),
            weight: 1,
            priority: 0,
        }
    }

    fn context<'a>(path: &'a str) -> MatchContext<'a> {
        MatchContext {
            path,
            query: None,
            method: "GET",
            user_agent: None,
        }
    }

    fn site(hosts: &[&str], backends: Vec<Backend>) -> Arc<Site> {
        Arc::new(Site::new(
            "site".to_string(),
            None,
            hosts.iter().map(|host| (*host).to_string()).collect(),
            vec![80],
            backends,
            ProxyHeaders::defaults(),
            ClientIpMode::Raw,
            CacheConfig::default(),
            HealthCheckConfig::default(),
            None,
            None,
        ))
    }

    fn site_with_revision(id: &str, hosts: &[&str], updated_at: &str) -> Arc<Site> {
        let mut site = Site::new(
            id.to_string(),
            None,
            hosts.iter().map(|host| (*host).to_string()).collect(),
            vec![80],
            vec![backend("http://127.0.0.1:9001", None)],
            ProxyHeaders::defaults(),
            ClientIpMode::Raw,
            CacheConfig::default(),
            HealthCheckConfig::default(),
            None,
            None,
        );
        site.updated_at = updated_at.to_string();
        Arc::new(site)
    }

    fn hosts(names: &[&str]) -> HashSet<String> {
        names.iter().map(|name| (*name).to_string()).collect()
    }

    #[test]
    fn normalizes_host_and_strips_ports() {
        assert_eq!(normalize_host("Example.COM:443"), "example.com");
        assert_eq!(normalize_host("example.com."), "example.com");
        assert_eq!(normalize_host("[::1]:8080"), "::1");
        assert_eq!(normalize_host("127.0.0.1:80"), "127.0.0.1");
    }

    #[test]
    fn routes_exact_and_wildcard_hosts() {
        let routing = Routing::build(vec![
            site(
                &["exact.example.com"],
                vec![backend("http://127.0.0.1:9001", None)],
            ),
            site(
                &["*.example.com"],
                vec![backend("http://127.0.0.1:9002", None)],
            ),
        ]);

        assert!(routing.lookup("exact.example.com:443").is_some());
        assert!(routing.lookup("other.example.com").is_some());
        assert!(routing.lookup("a.b.example.com").is_none());
        assert!(routing.lookup("example.org").is_none());
    }

    #[test]
    fn initial_sync_does_not_invalidate_anything() {
        let new = Routing::build(vec![site_with_revision(
            "site",
            &["example.com", "www.example.com"],
            "2024-01-01 00:00:00+00",
        )]);

        assert!(changed_hosts(&Routing::default(), &new).is_empty());
    }

    #[test]
    fn identical_routing_keeps_the_cache_intact() {
        let old = Routing::build(vec![
            site_with_revision("a", &["a.test", "www.a.test"], "1"),
            site_with_revision("b", &["b.test"], "1"),
        ]);
        // A certificate-only sync rebuilds the same sites with the same
        // revisions.
        let new = Routing::build(vec![
            site_with_revision("a", &["a.test", "www.a.test"], "1"),
            site_with_revision("b", &["b.test"], "1"),
        ]);

        assert!(changed_hosts(&old, &new).is_empty());
    }

    #[test]
    fn a_new_site_does_not_invalidate_existing_hosts() {
        let old = Routing::build(vec![site_with_revision("a", &["a.test"], "1")]);
        let new = Routing::build(vec![
            site_with_revision("a", &["a.test"], "1"),
            site_with_revision("b", &["b.test"], "1"),
        ]);

        assert!(changed_hosts(&old, &new).is_empty());
    }

    #[test]
    fn site_revision_change_invalidates_all_of_its_hosts() {
        let old = Routing::build(vec![
            site_with_revision("a", &["a.test", "www.a.test"], "1"),
            site_with_revision("b", &["b.test"], "1"),
        ]);
        let new = Routing::build(vec![
            site_with_revision("a", &["a.test", "www.a.test"], "2"),
            site_with_revision("b", &["b.test"], "1"),
        ]);

        assert_eq!(changed_hosts(&old, &new), hosts(&["a.test", "www.a.test"]));
    }

    #[test]
    fn removed_site_invalidates_its_old_hosts() {
        let old = Routing::build(vec![
            site_with_revision("a", &["a.test", "www.a.test"], "1"),
            site_with_revision("b", &["b.test"], "1"),
        ]);
        let new = Routing::build(vec![site_with_revision("b", &["b.test"], "1")]);

        assert_eq!(changed_hosts(&old, &new), hosts(&["a.test", "www.a.test"]));
    }

    #[test]
    fn host_moved_to_another_site_is_invalidated() {
        let old = Routing::build(vec![
            site_with_revision("a", &["shared.test", "a.test"], "1"),
            site_with_revision("b", &["b.test"], "1"),
        ]);
        // Both sites keep their revisions; only the host ownership changed.
        let new = Routing::build(vec![
            site_with_revision("a", &["a.test"], "1"),
            site_with_revision("b", &["b.test", "shared.test"], "1"),
        ]);

        assert_eq!(changed_hosts(&old, &new), hosts(&["shared.test"]));
    }

    #[test]
    fn wildcard_patterns_are_reported_as_configured_hosts() {
        let old = Routing::build(vec![site_with_revision("a", &["*.example.com"], "1")]);
        let new = Routing::build(vec![site_with_revision("a", &["*.example.com"], "2")]);

        assert_eq!(changed_hosts(&old, &new), hosts(&["*.example.com"]));
    }

    #[test]
    fn round_robin_prefers_path_matches() {
        let site = site(
            &["example.com"],
            vec![
                backend("http://127.0.0.1:9001", Some("/api")),
                backend("http://127.0.0.1:9002", None),
            ],
        );

        let api = site.next_backend(&context("/api/v1"), None).unwrap();
        assert_eq!(api.url.port(), Some(9001));
        let web = site.next_backend(&context("/index.html"), None).unwrap();
        assert_eq!(web.url.port(), Some(9002));
    }

    #[test]
    fn matches_path_user_agent_query_and_method() {
        let rules = MatchRules {
            path: Some("/api/*".to_string()),
            user_agent: Some("*mobile*".to_string()),
            query: HashMap::from([("version".to_string(), "v2".to_string())]),
            method: vec!["POST".to_string()],
        };

        let matching = MatchContext {
            path: "/api/users",
            query: Some("version=v2&x=1"),
            method: "POST",
            user_agent: Some("Mozilla/5.0 (Mobile)"),
        };

        assert!(rules.matches(&matching));
        assert!(!rules.matches(&MatchContext {
            path: "/web",
            ..matching
        }));
        assert!(!rules.matches(&MatchContext {
            query: Some("version=v1"),
            ..matching
        }));
        assert!(!rules.matches(&MatchContext {
            method: "GET",
            ..matching
        }));
        assert!(!rules.matches(&MatchContext {
            user_agent: Some("curl/8"),
            ..matching
        }));
    }

    #[test]
    fn weights_and_priority_select_backends() {
        let backend = |port: u16, weight: u32, priority: u32| Backend {
            url: Url::parse(&format!("http://127.0.0.1:{port}")).unwrap(),
            match_path: None,
            rules: MatchRules::default(),
            weight,
            priority,
        };

        let site = site(
            &["example.com"],
            vec![
                backend(9001, 3, 0),
                backend(9002, 1, 0),
                backend(9003, 1, 1),
            ],
        );

        let mut counts = HashMap::new();
        for _ in 0..40 {
            let selected = site.next_backend(&context("/"), None).unwrap();
            *counts.entry(selected.url.port()).or_insert(0) += 1;
        }

        assert_eq!(counts.get(&Some(9001)), Some(&30));
        assert_eq!(counts.get(&Some(9002)), Some(&10));
        assert!(!counts.contains_key(&Some(9003)));
    }

    #[test]
    fn skips_unhealthy_backends_and_falls_back() {
        let site = site(
            &["example.com"],
            vec![
                backend("http://127.0.0.1:9001", None),
                backend("http://127.0.0.1:9002", None),
            ],
        );
        let health = BackendHealth::default();
        health.record_failure(&backend_key("site", "http://127.0.0.1:9001/"), 1);

        let mut counts = HashMap::new();
        for _ in 0..10 {
            let selected = site.next_backend(&context("/"), Some(&health)).unwrap();
            *counts.entry(selected.url.port()).or_insert(0) += 1;
        }
        assert!(!counts.contains_key(&Some(9001)));
        assert_eq!(counts.get(&Some(9002)), Some(&10));

        // Every backend unhealthy: fall back to the full set instead of 502.
        health.record_failure(&backend_key("site", "http://127.0.0.1:9002/"), 1);
        assert!(site.next_backend(&context("/"), Some(&health)).is_some());
    }

    #[test]
    fn glob_matcher_supports_wildcards() {
        assert!(glob_match("/api/*", "/api/v1/users"));
        assert!(glob_match("*mobile*", "mozilla mobile safari"));
        assert!(!glob_match("*mobile*", "Mozilla Mobile Safari"));
        assert!(!glob_match("/api/*", "/web"));
        assert!(glob_match("/v?", "/v2"));
    }

    #[test]
    fn selects_backend_by_rules() {
        let api_rules = MatchRules {
            path: Some("/api/*".to_string()),
            ..MatchRules::default()
        };

        let site = site(
            &["example.com"],
            vec![
                Backend {
                    url: Url::parse("http://127.0.0.1:9001").unwrap(),
                    match_path: None,
                    rules: api_rules,
                    weight: 1,
                    priority: 0,
                },
                backend("http://127.0.0.1:9002", None),
            ],
        );

        let api = site.next_backend(&context("/api/v1"), None).unwrap();
        assert_eq!(api.url.port(), Some(9001));
        let web = site.next_backend(&context("/web"), None).unwrap();
        assert_eq!(web.url.port(), Some(9002));
    }

    #[test]
    fn picks_the_longest_wildcard_certificate() {
        let default = crate::tls::default_certified_key().unwrap();
        let first = crate::tls::default_certified_key().unwrap();
        let second = crate::tls::default_certified_key().unwrap();
        let store = CertStore::build(
            vec![
                (vec!["*.example.com".to_string()], first),
                (vec!["*.api.example.com".to_string()], second),
            ],
            default,
        );

        assert!(store.lookup(Some("a.api.example.com")).is_some());
        assert!(store.lookup(Some("unknown.example.org")).is_some());
    }

    #[test]
    fn default_headers_are_rendered() {
        let peer: SocketAddr = "203.0.113.9:1234".parse().unwrap();
        let mut headers = HeaderMap::new();
        ProxyHeaders::defaults().apply(&mut headers, "example.com", "https", peer.ip());

        assert_eq!(headers["x-real-ip"], "203.0.113.9");
        assert_eq!(headers["x-forwarded-for"], "203.0.113.9");
        assert_eq!(headers["x-forwarded-proto"], "https");
        assert_eq!(headers["x-forwarded-host"], "example.com");
    }

    #[test]
    fn custom_headers_replace_defaults() {
        let peer: SocketAddr = "203.0.113.9:1234".parse().unwrap();
        let mut set = HashMap::new();
        set.insert("X-Node".to_string(), "node=$host".to_string());

        let headers_config = ProxyHeaders::from_config(set, vec!["X-Forwarded-For".to_string()]);
        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-for", HeaderValue::from_static("1.2.3.4"));

        headers_config.apply(&mut headers, "example.com", "http", peer.ip());

        assert_eq!(headers["x-node"], "node=example.com");
        assert!(headers.get("x-forwarded-for").is_none());
        assert!(headers.get("x-forwarded-proto").is_none());
    }

    #[test]
    fn resolves_client_ip_modes() {
        let peer: SocketAddr = "10.0.0.1:1234".parse().unwrap();
        let proxied: SocketAddr = "192.0.2.7:5555".parse().unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-forwarded-for",
            HeaderValue::from_static("203.0.113.5, 10.0.0.1"),
        );
        headers.insert("x-real-ip", HeaderValue::from_static("198.51.100.9"));

        assert_eq!(
            ClientIpMode::Raw.resolve(peer, Some(proxied), &headers),
            "10.0.0.1".parse::<IpAddr>().unwrap()
        );
        assert_eq!(
            ClientIpMode::ProxyProtocol.resolve(peer, Some(proxied), &headers),
            "192.0.2.7".parse::<IpAddr>().unwrap()
        );
        assert_eq!(
            ClientIpMode::XForwardedFor(Some(0)).resolve(peer, None, &headers),
            "203.0.113.5".parse::<IpAddr>().unwrap()
        );
        assert_eq!(
            ClientIpMode::XRealIP.resolve(peer, None, &headers),
            "198.51.100.9".parse::<IpAddr>().unwrap()
        );
    }

    #[test]
    fn upstream_tls_config_accepts_the_native_roots_flag() {
        assert!(upstream_tls_config(None, false, false).is_ok());
        assert!(upstream_tls_config(None, false, true).is_ok());
    }

    #[test]
    fn rewrite_rule_maps_path_and_query() {
        let rule = RewriteRule::parse(RewriteRuleConfig {
            pattern: "/api/{name}/*".to_string(),
            target: Some("/api/method?name={name}&params=*".to_string()),
            methods: Vec::new(),
            regex: false,
        })
        .unwrap();
        let (path, query) = rule
            .rewrite("GET", "/api/users/42/profile", None)
            .expect("rule matches");
        assert_eq!(path, "/api/method");
        assert_eq!(query.as_deref(), Some("name=users&params=42%2Fprofile"));
        assert!(rule.rewrite("GET", "/api/users", None).is_none());
    }

    #[test]
    fn rewrite_rule_keeps_the_original_query_without_a_target_query() {
        let rule = RewriteRule::parse(RewriteRuleConfig {
            pattern: "/old/{name}".to_string(),
            target: Some("/new/{name}".to_string()),
            methods: Vec::new(),
            regex: false,
        })
        .unwrap();
        let (path, query) = rule
            .rewrite("GET", "/old/item", Some("keep=1"))
            .expect("rule matches");
        assert_eq!(path, "/new/item");
        assert_eq!(query.as_deref(), Some("keep=1"));
    }

    #[test]
    fn rewrite_rule_honors_method_filters() {
        let rule = RewriteRule::parse(RewriteRuleConfig {
            pattern: "/api/*".to_string(),
            target: Some("/backend/*".to_string()),
            methods: vec!["post".to_string()],
            regex: false,
        })
        .unwrap();
        assert!(rule.rewrite("GET", "/api/x", None).is_none());
        assert_eq!(
            rule.rewrite("POST", "/api/x", None),
            Some(("/backend/x".to_string(), None))
        );
    }

    #[test]
    fn rewrite_rule_rejects_invalid_patterns() {
        let invalid = [
            RewriteRuleConfig {
                pattern: "api/*".to_string(),
                target: None,
                methods: Vec::new(),
                regex: false,
            },
            RewriteRuleConfig {
                pattern: "/api/*/x".to_string(),
                target: None,
                methods: Vec::new(),
                regex: false,
            },
            RewriteRuleConfig {
                pattern: "/api/{name".to_string(),
                target: None,
                methods: Vec::new(),
                regex: false,
            },
            RewriteRuleConfig {
                pattern: "/api/{name}".to_string(),
                target: Some("no-leading-slash".to_string()),
                methods: Vec::new(),
                regex: false,
            },
            RewriteRuleConfig {
                pattern: "/api/{name}".to_string(),
                target: Some("/x/{other}".to_string()),
                methods: Vec::new(),
                regex: false,
            },
            RewriteRuleConfig {
                pattern: "/api/{name}".to_string(),
                target: Some("/x/*".to_string()),
                methods: Vec::new(),
                regex: false,
            },
        ];
        for config in invalid {
            assert!(
                RewriteRule::parse(config).is_err(),
                "expected the rule to be rejected"
            );
        }
    }

    #[test]
    fn rewrite_rule_supports_named_regex_groups() {
        let rule = RewriteRule::parse(RewriteRuleConfig {
            pattern: "/api/(?P<name>[^/]+)/(?P<rest>.*)".to_string(),
            target: Some("/api/method?name={name}&params={rest}".to_string()),
            methods: Vec::new(),
            regex: false,
        })
        .unwrap();
        let (path, query) = rule
            .rewrite("GET", "/api/users/a/b", None)
            .expect("regex rule matches");
        assert_eq!(path, "/api/method");
        assert_eq!(query.as_deref(), Some("name=users&params=a%2Fb"));
        assert!(rule.rewrite("GET", "/api/users", None).is_none());
    }

    #[test]
    fn rewrite_rule_regex_flag_enables_plain_regex() {
        let rule = RewriteRule::parse(RewriteRuleConfig {
            pattern: "/api/.*".to_string(),
            target: Some("/backend".to_string()),
            methods: Vec::new(),
            regex: true,
        })
        .unwrap();
        assert_eq!(
            rule.rewrite("GET", "/api/v1/x", None),
            Some(("/backend".to_string(), None))
        );
    }

    #[test]
    fn rewrite_rule_regex_optional_groups_become_empty() {
        let rule = RewriteRule::parse(RewriteRuleConfig {
            pattern: "/api/(?P<name>[^/]+)(?:/(?P<rest>.*))?".to_string(),
            target: Some("/m?name={name}&rest={rest}".to_string()),
            methods: Vec::new(),
            regex: true,
        })
        .unwrap();
        let (_, query) = rule
            .rewrite("GET", "/api/users", None)
            .expect("optional group matches");
        assert_eq!(query.as_deref(), Some("name=users&rest="));
    }

    #[test]
    fn rewrite_rule_rejects_invalid_regex_and_placeholders() {
        let invalid = [
            RewriteRuleConfig {
                pattern: "/api/(?P<name>".to_string(),
                target: None,
                methods: Vec::new(),
                regex: true,
            },
            RewriteRuleConfig {
                pattern: "/api/(?P<name>[^/]+)".to_string(),
                target: Some("/x/{other}".to_string()),
                methods: Vec::new(),
                regex: true,
            },
            RewriteRuleConfig {
                pattern: "/api/(?P<name>[^/]+)".to_string(),
                target: Some("/x/*".to_string()),
                methods: Vec::new(),
                regex: true,
            },
            RewriteRuleConfig {
                pattern: String::new(),
                target: None,
                methods: Vec::new(),
                regex: true,
            },
        ];
        for config in invalid {
            assert!(
                RewriteRule::parse(config).is_err(),
                "expected the regex rule to be rejected"
            );
        }
    }

    #[test]
    fn rewrite_uri_prefers_the_first_matching_rule() {
        let mut site = Site::new(
            "site".to_string(),
            None,
            vec!["example.com".to_string()],
            vec![80],
            vec![backend("http://127.0.0.1:9001", None)],
            ProxyHeaders::defaults(),
            ClientIpMode::Raw,
            CacheConfig::default(),
            HealthCheckConfig::default(),
            None,
            None,
        );
        site.rewrites = vec![
            RewriteRule::parse(RewriteRuleConfig {
                pattern: "/api/*".to_string(),
                target: Some("/first/*".to_string()),
                methods: Vec::new(),
                regex: false,
            })
            .unwrap(),
            RewriteRule::parse(RewriteRuleConfig {
                pattern: "/api/{name}".to_string(),
                target: Some("/second/{name}".to_string()),
                methods: Vec::new(),
                regex: false,
            })
            .unwrap(),
        ];

        let uri: Uri = "/api/users?x=1".parse().unwrap();
        assert_eq!(
            site.rewrite_uri("GET", &uri).unwrap().to_string(),
            "/first/users?x=1"
        );
    }

    #[test]
    fn explicit_backend_routes_exclude_catch_all_backends() {
        let mut api_backend = backend("http://127.0.0.1:9001", None);
        api_backend.rules = MatchRules {
            path: Some("/api/*".to_string()),
            ..MatchRules::default()
        };
        let api_site = site(&["example.com"], vec![api_backend]);
        assert!(api_site.has_explicit_backend_route(&context("/api/users")));
        assert!(!api_site.has_explicit_backend_route(&context("/web")));

        let catch_all = site(
            &["example.com"],
            vec![backend("http://127.0.0.1:9001", None)],
        );
        assert!(!catch_all.has_explicit_backend_route(&context("/api/users")));
    }
}
