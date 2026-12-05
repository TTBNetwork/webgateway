//! Gateway configuration: config.toml plus environment overrides.

use std::io;

use anyhow::{Context, bail};
use serde::Deserialize;
use shared::database::DatabaseConfig;

use crate::ratelimit::RateLimitConfig;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Config {
    pub database: DatabaseConfig,
    pub node: NodeConfig,
    pub server: ServerConfig,
    pub upstream_tls: UpstreamTlsConfig,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct UpstreamTlsConfig {
    /// Extra PEM CA certificates trusted for https backends.
    pub ca_file: Option<String>,
    /// Disable upstream certificate verification (self-signed lab backends).
    pub insecure: bool,
    /// Also trust the operating system's native root store.
    pub native_roots: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct NodeConfig {
    pub name: Option<String>,
    pub country: Option<String>,
    pub city: Option<String>,
    pub address: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct ServerConfig {
    pub bind: String,
    pub ports: Vec<u16>,
    /// UDP ports for HTTP/3; empty disables the QUIC listener.
    pub http3_ports: Vec<u16>,
    /// Maximum concurrent bidirectional streams per HTTP/3 connection.
    pub http3_max_concurrent_streams: u32,
    /// Global in-memory cache limit in bytes.
    pub cache_max_size_bytes: u64,
    /// Optional path for a persistent cache snapshot.
    pub cache_persist_path: Option<String>,
    /// How often the persistent cache snapshot is refreshed.
    pub cache_persist_interval_secs: u64,
    /// Optional shared on-disk L2 cache directory; unset disables L2.
    pub cache_dir: Option<String>,
    /// Maximum total size of the shared L2 cache in bytes; zero is unlimited.
    pub cache_dir_max_bytes: u64,
    /// Optional root for the versioned on-disk mirror of website assets.
    /// Unset disables the disk mirror; assets are still served from memory.
    pub static_dir: Option<String>,
    /// Maximum concurrently served TCP connections across all listeners.
    pub max_connections: usize,
    /// Maximum HTTP/1 header buffer and HTTP/2 header-list size.
    pub max_header_bytes: usize,
    /// Maximum declared/streamed request body size.
    pub max_request_body_bytes: u64,
    /// Maximum response body buffered for caching or HTTP/3 delivery.
    pub max_response_body_bytes: u64,
    /// Ports allowed as HTTP CONNECT tunnel targets.
    pub connect_ports: Vec<u16>,
    /// Optional Prometheus metrics listener; disabled when absent.
    pub metrics_port: Option<u16>,
    /// Bind address for the metrics listener (loopback by default).
    pub metrics_bind: String,
    /// Per-client-IP token bucket; disabled unless configured.
    pub rate_limit: RateLimitConfig,
    /// Show the "Powered by WebGateway" GitHub link on HTML error pages.
    pub error_page_attribution: bool,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            bind: "0.0.0.0".to_string(),
            ports: vec![80, 443],
            http3_ports: Vec::new(),
            http3_max_concurrent_streams: 100,
            cache_max_size_bytes: 16 * 1024 * 1024,
            cache_persist_path: None,
            cache_persist_interval_secs: 60,
            cache_dir: None,
            cache_dir_max_bytes: 512 * 1024 * 1024,
            static_dir: None,
            max_connections: 4096,
            max_header_bytes: 32 * 1024,
            max_request_body_bytes: 64 * 1024 * 1024,
            max_response_body_bytes: 64 * 1024 * 1024,
            connect_ports: vec![443, 80],
            metrics_port: None,
            metrics_bind: "127.0.0.1".to_string(),
            rate_limit: RateLimitConfig::default(),
            error_page_attribution: true,
        }
    }
}

impl Config {
    pub fn load() -> anyhow::Result<Self> {
        let mut config: Config = match std::fs::read_to_string("config.toml") {
            Ok(raw) => toml::from_str(&raw).context("failed to parse config.toml")?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Config::default(),
            Err(error) => return Err(error).context("failed to read config.toml"),
        };

        config.database.apply_env_overrides();
        overlay_string("GATEWAY_NODE_NAME", &mut config.node.name);
        overlay_string("GATEWAY_NODE_COUNTRY", &mut config.node.country);
        overlay_string("GATEWAY_NODE_CITY", &mut config.node.city);
        overlay_string("GATEWAY_NODE_ADDRESS", &mut config.node.address);
        overlay_string("GATEWAY_UPSTREAM_CA_FILE", &mut config.upstream_tls.ca_file);
        if let Ok(raw) = std::env::var("GATEWAY_UPSTREAM_INSECURE") {
            config.upstream_tls.insecure = matches!(
                raw.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            );
        }
        if let Ok(raw) = std::env::var("GATEWAY_UPSTREAM_NATIVE_ROOTS") {
            config.upstream_tls.native_roots = matches!(
                raw.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            );
        }
        if let Ok(bind) = std::env::var("GATEWAY_METRICS_BIND") {
            config.server.metrics_bind = bind;
        }
        if let Ok(raw) = std::env::var("GATEWAY_ERROR_PAGE_ATTRIBUTION") {
            config.server.error_page_attribution = !matches!(
                raw.trim().to_ascii_lowercase().as_str(),
                "0" | "false" | "no" | "off"
            );
        }
        if let Ok(raw) = std::env::var("GATEWAY_METRICS_PORT") {
            let port: u16 = raw
                .trim()
                .parse()
                .with_context(|| "GATEWAY_METRICS_PORT is not a valid port")?;
            config.server.metrics_port = Some(port);
        }
        if let Ok(raw) = std::env::var("GATEWAY_RATE_LIMIT_RPS") {
            let requests_per_second: f64 = raw
                .trim()
                .parse()
                .with_context(|| "GATEWAY_RATE_LIMIT_RPS is not a number")?;
            config.server.rate_limit.requests_per_second = requests_per_second;
            config.server.rate_limit.enabled = requests_per_second > 0.0;
        }
        if let Ok(raw) = std::env::var("GATEWAY_RATE_LIMIT_BURST") {
            config.server.rate_limit.burst = raw
                .trim()
                .parse()
                .with_context(|| "GATEWAY_RATE_LIMIT_BURST is not a number")?;
        }
        if let Ok(raw) = std::env::var("GATEWAY_RATE_LIMIT_MAX_TRACKED") {
            config.server.rate_limit.max_tracked_ips = raw
                .trim()
                .parse()
                .with_context(|| "GATEWAY_RATE_LIMIT_MAX_TRACKED is not a number")?;
        }
        config.server.rate_limit = config.server.rate_limit.clone().sanitized()?;

        if let Ok(bind) = std::env::var("GATEWAY_BIND") {
            config.server.bind = bind;
        }
        if let Ok(raw) = std::env::var("GATEWAY_PORTS") {
            let ports: Vec<u16> = raw
                .split(',')
                .filter_map(|item| item.trim().parse().ok())
                .collect();
            if !ports.is_empty() {
                config.server.ports = ports;
            }
        }
        if let Ok(raw) = std::env::var("GATEWAY_HTTP3_PORTS") {
            config.server.http3_ports = raw
                .split(',')
                .filter_map(|item| item.trim().parse().ok())
                .collect();
        }
        if let Ok(raw) = std::env::var("GATEWAY_HTTP3_MAX_CONCURRENT_STREAMS")
            && let Ok(value) = raw.trim().parse::<u32>()
            && value > 0
        {
            config.server.http3_max_concurrent_streams = value;
        }
        if let Ok(raw) = std::env::var("GATEWAY_CACHE_MAX_SIZE")
            && let Ok(bytes) = raw.parse::<u64>()
            && bytes > 0
        {
            config.server.cache_max_size_bytes = bytes;
        }
        if let Ok(path) = std::env::var("GATEWAY_CACHE_PERSIST")
            && !path.trim().is_empty()
        {
            config.server.cache_persist_path = Some(path);
        }
        if let Ok(path) = std::env::var("GATEWAY_CACHE_DIR") {
            // An empty value explicitly disables the shared L2 cache.
            config.server.cache_dir = Some(path.trim().to_string()).filter(|path| !path.is_empty());
        }
        // Zero means unlimited and must be accepted, unlike the L1 limit.
        overlay_u64(
            "GATEWAY_CACHE_DIR_MAX_BYTES",
            &mut config.server.cache_dir_max_bytes,
        );
        if let Ok(path) = std::env::var("GATEWAY_STATIC_DIR") {
            // An empty value explicitly disables the disk mirror.
            config.server.static_dir =
                Some(path.trim().to_string()).filter(|path| !path.is_empty());
        }
        if let Ok(raw) = std::env::var("GATEWAY_CACHE_PERSIST_INTERVAL")
            && let Ok(secs) = raw.trim().parse::<u64>()
        {
            config.server.cache_persist_interval_secs = secs.max(5);
        }
        overlay_usize(
            "GATEWAY_MAX_CONNECTIONS",
            &mut config.server.max_connections,
        );
        overlay_usize(
            "GATEWAY_MAX_HEADER_BYTES",
            &mut config.server.max_header_bytes,
        );
        overlay_u64(
            "GATEWAY_MAX_REQUEST_BODY",
            &mut config.server.max_request_body_bytes,
        );
        overlay_u64(
            "GATEWAY_MAX_RESPONSE_BODY",
            &mut config.server.max_response_body_bytes,
        );
        if let Ok(raw) = std::env::var("GATEWAY_CONNECT_PORTS") {
            config.server.connect_ports = raw
                .split(',')
                .filter_map(|item| item.trim().parse().ok())
                .collect();
        }

        // Keep values in a range the server/builder can actually use.
        config.server.max_connections = config.server.max_connections.max(1);
        config.server.http3_max_concurrent_streams =
            config.server.http3_max_concurrent_streams.clamp(1, 1_000);
        config.server.max_header_bytes = config.server.max_header_bytes.max(8192);
        config.server.max_request_body_bytes = config.server.max_request_body_bytes.max(1024);
        config.server.max_response_body_bytes = config.server.max_response_body_bytes.max(1024);
        config.server.cache_persist_interval_secs =
            config.server.cache_persist_interval_secs.max(5);
        config.server.static_dir = config
            .server
            .static_dir
            .map(|path| path.trim().to_string())
            .filter(|path| !path.is_empty());

        if config.database.url.trim().is_empty() {
            bail!(
                "database url is not configured: set DATABASE_URL or [database].url in config.toml"
            );
        }

        Ok(config)
    }
}

fn overlay_string(key: &str, target: &mut Option<String>) {
    if let Ok(value) = std::env::var(key) {
        *target = Some(value);
    }
}

fn overlay_usize(key: &str, target: &mut usize) {
    if let Ok(raw) = std::env::var(key)
        && let Ok(value) = raw.trim().parse::<usize>()
    {
        *target = value;
    }
}

fn overlay_u64(key: &str, target: &mut u64) {
    if let Ok(raw) = std::env::var(key)
        && let Ok(value) = raw.trim().parse::<u64>()
    {
        *target = value;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_static_dir_from_the_server_table() {
        let config: Config =
            toml::from_str("[server]\nstatic_dir = \"/var/lib/webgateway/static\"\n").unwrap();
        assert_eq!(
            config.server.static_dir.as_deref(),
            Some("/var/lib/webgateway/static")
        );
    }

    #[test]
    fn static_dir_is_disabled_by_default() {
        let config = ServerConfig::default();
        assert!(config.static_dir.is_none());
    }

    #[test]
    fn l2_capacity_defaults_to_512_mib() {
        let config = ServerConfig::default();
        assert_eq!(config.cache_dir_max_bytes, 512 * 1024 * 1024);
    }

    #[test]
    fn parses_the_l2_capacity_limit() {
        let config: Config = toml::from_str("[server]\ncache_dir_max_bytes = 1048576\n").unwrap();
        assert_eq!(config.server.cache_dir_max_bytes, 1_048_576);
    }
}
