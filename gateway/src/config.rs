//! Gateway configuration: config.toml plus environment overrides.
//!
//! GATEWAY_ENV_FILE may point at a KEY=VALUE file (the same file systemd loads
//! through EnvironmentFile). Values from that file override the process
//! environment, so SIGHUP can pick up edits without a service restart (U-20).

use std::{collections::HashMap, io};

use anyhow::{Context, bail};
use serde::Deserialize;
use shared::database::DatabaseConfig;
use tracing::{Level, event};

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
    /// Explicit machine id. Falls back to machine_id_file, then the host id.
    pub machine_id: Option<String>,
    /// File containing the machine id (one line).
    pub machine_id_file: Option<String>,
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
    /// Optional JSON-lines access log file (U-22).
    pub access_log_file: Option<String>,
    /// Rotate the access log before it grows past this size; zero disables it.
    pub access_log_max_bytes: u64,
    /// Number of rotated access log files to keep.
    pub access_log_keep_files: usize,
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
            access_log_file: None,
            access_log_max_bytes: 64 * 1024 * 1024,
            access_log_keep_files: 5,
        }
    }
}

impl Config {
    pub fn load() -> anyhow::Result<Self> {
        let env = env_overrides();
        let mut config: Config = match std::fs::read_to_string("config.toml") {
            Ok(raw) => toml::from_str(&raw).context("failed to parse config.toml")?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Config::default(),
            Err(error) => return Err(error).context("failed to read config.toml"),
        };

        config.database.apply_env_values(&env);
        overlay_string(&env, "GATEWAY_NODE_NAME", &mut config.node.name);
        overlay_string(&env, "GATEWAY_NODE_COUNTRY", &mut config.node.country);
        overlay_string(&env, "GATEWAY_NODE_CITY", &mut config.node.city);
        overlay_string(&env, "GATEWAY_NODE_ADDRESS", &mut config.node.address);
        overlay_string(&env, "GATEWAY_MACHINE_ID", &mut config.node.machine_id);
        overlay_string(
            &env,
            "GATEWAY_MACHINE_ID_FILE",
            &mut config.node.machine_id_file,
        );
        overlay_string(
            &env,
            "GATEWAY_UPSTREAM_CA_FILE",
            &mut config.upstream_tls.ca_file,
        );
        if let Some(raw) = env.get("GATEWAY_UPSTREAM_INSECURE") {
            config.upstream_tls.insecure = matches!(
                raw.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            );
        }
        if let Some(raw) = env.get("GATEWAY_UPSTREAM_NATIVE_ROOTS") {
            config.upstream_tls.native_roots = matches!(
                raw.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            );
        }
        if let Some(bind) = env.get("GATEWAY_METRICS_BIND") {
            config.server.metrics_bind = bind.clone();
        }
        if let Some(raw) = env.get("GATEWAY_ERROR_PAGE_ATTRIBUTION") {
            config.server.error_page_attribution = !matches!(
                raw.trim().to_ascii_lowercase().as_str(),
                "0" | "false" | "no" | "off"
            );
        }
        if let Some(raw) = env.get("GATEWAY_METRICS_PORT") {
            let port: u16 = raw
                .trim()
                .parse()
                .with_context(|| "GATEWAY_METRICS_PORT is not a valid port")?;
            config.server.metrics_port = Some(port);
        }
        if let Some(raw) = env.get("GATEWAY_RATE_LIMIT_RPS") {
            let requests_per_second: f64 = raw
                .trim()
                .parse()
                .with_context(|| "GATEWAY_RATE_LIMIT_RPS is not a number")?;
            config.server.rate_limit.requests_per_second = requests_per_second;
            config.server.rate_limit.enabled = requests_per_second > 0.0;
        }
        if let Some(raw) = env.get("GATEWAY_RATE_LIMIT_BURST") {
            config.server.rate_limit.burst = raw
                .trim()
                .parse()
                .with_context(|| "GATEWAY_RATE_LIMIT_BURST is not a number")?;
        }
        if let Some(raw) = env.get("GATEWAY_RATE_LIMIT_MAX_TRACKED") {
            config.server.rate_limit.max_tracked_ips = raw
                .trim()
                .parse()
                .with_context(|| "GATEWAY_RATE_LIMIT_MAX_TRACKED is not a number")?;
        }
        config.server.rate_limit = config.server.rate_limit.clone().sanitized()?;

        if let Some(bind) = env.get("GATEWAY_BIND") {
            config.server.bind = bind.clone();
        }
        if let Some(raw) = env.get("GATEWAY_PORTS") {
            let ports: Vec<u16> = raw
                .split(',')
                .filter_map(|item| item.trim().parse().ok())
                .collect();
            if !ports.is_empty() {
                config.server.ports = ports;
            }
        }
        if let Some(raw) = env.get("GATEWAY_HTTP3_PORTS") {
            config.server.http3_ports = raw
                .split(',')
                .filter_map(|item| item.trim().parse().ok())
                .collect();
        }
        if let Some(raw) = env.get("GATEWAY_HTTP3_MAX_CONCURRENT_STREAMS")
            && let Ok(value) = raw.trim().parse::<u32>()
            && value > 0
        {
            config.server.http3_max_concurrent_streams = value;
        }
        if let Some(raw) = env.get("GATEWAY_CACHE_MAX_SIZE")
            && let Ok(bytes) = raw.parse::<u64>()
            && bytes > 0
        {
            config.server.cache_max_size_bytes = bytes;
        }
        if let Some(path) = env.get("GATEWAY_CACHE_PERSIST")
            && !path.trim().is_empty()
        {
            config.server.cache_persist_path = Some(path.clone());
        }
        if let Some(path) = env.get("GATEWAY_CACHE_DIR") {
            // An empty value explicitly disables the shared L2 cache.
            config.server.cache_dir = Some(path.trim().to_string()).filter(|path| !path.is_empty());
        }
        // Zero means unlimited and must be accepted, unlike the L1 limit.
        overlay_u64(
            &env,
            "GATEWAY_CACHE_DIR_MAX_BYTES",
            &mut config.server.cache_dir_max_bytes,
        );
        if let Some(path) = env.get("GATEWAY_STATIC_DIR") {
            // An empty value explicitly disables the disk mirror.
            config.server.static_dir =
                Some(path.trim().to_string()).filter(|path| !path.is_empty());
        }
        if let Some(raw) = env.get("GATEWAY_CACHE_PERSIST_INTERVAL")
            && let Ok(secs) = raw.trim().parse::<u64>()
        {
            config.server.cache_persist_interval_secs = secs.max(5);
        }
        overlay_usize(
            &env,
            "GATEWAY_MAX_CONNECTIONS",
            &mut config.server.max_connections,
        );
        overlay_usize(
            &env,
            "GATEWAY_MAX_HEADER_BYTES",
            &mut config.server.max_header_bytes,
        );
        overlay_u64(
            &env,
            "GATEWAY_MAX_REQUEST_BODY",
            &mut config.server.max_request_body_bytes,
        );
        overlay_u64(
            &env,
            "GATEWAY_MAX_RESPONSE_BODY",
            &mut config.server.max_response_body_bytes,
        );
        if let Some(raw) = env.get("GATEWAY_CONNECT_PORTS") {
            config.server.connect_ports = raw
                .split(',')
                .filter_map(|item| item.trim().parse().ok())
                .collect();
        }

        // Optional JSON-lines access log file (U-22).
        if let Some(path) = env.get("GATEWAY_ACCESS_LOG_FILE") {
            config.server.access_log_file =
                Some(path.trim().to_string()).filter(|path| !path.is_empty());
        }
        overlay_u64(
            &env,
            "GATEWAY_ACCESS_LOG_MAX_BYTES",
            &mut config.server.access_log_max_bytes,
        );
        overlay_usize(
            &env,
            "GATEWAY_ACCESS_LOG_KEEP",
            &mut config.server.access_log_keep_files,
        );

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
        config.server.access_log_keep_files = config.server.access_log_keep_files.clamp(1, 100);
        config.server.access_log_file = config
            .server
            .access_log_file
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

/// Process environment with an optional GATEWAY_ENV_FILE layered on top. The
/// file wins so SIGHUP observes edits even though the process environment
/// itself cannot change without a restart.
fn env_overrides() -> HashMap<String, String> {
    let mut values: HashMap<String, String> = std::env::vars().collect();
    let path = values
        .get("GATEWAY_ENV_FILE")
        .map(|path| path.trim().to_string())
        .filter(|path| !path.is_empty());
    let Some(path) = path else {
        return values;
    };
    match std::fs::read_to_string(&path) {
        Ok(raw) => {
            let merged = merge_env_file(&mut values, &raw);
            event!(
                Level::DEBUG,
                path,
                merged,
                "merged the gateway env file overrides"
            );
        }
        Err(error) => event!(
            Level::WARN,
            path,
            %error,
            "failed to read GATEWAY_ENV_FILE; using the process environment"
        ),
    }
    values
}

/// Parse KEY=VALUE lines (systemd EnvironmentFile syntax: comments, blank
/// lines, optional "export " and simple quotes). Returns the merged count.
fn merge_env_file(values: &mut HashMap<String, String>, raw: &str) -> usize {
    let mut merged = 0;
    for line in raw.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line);
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if key.is_empty()
            || !key
                .chars()
                .all(|character| character.is_ascii_alphanumeric() || character == '_')
        {
            continue;
        }
        values.insert(key.to_string(), unquote(value.trim()));
        merged += 1;
    }
    merged
}

fn unquote(raw: &str) -> String {
    if let Some(inner) = raw
        .strip_prefix('"')
        .and_then(|value| value.strip_suffix('"'))
    {
        return inner.to_string();
    }
    if let Some(inner) = raw
        .strip_prefix('\u{27}')
        .and_then(|value| value.strip_suffix('\u{27}'))
    {
        return inner.to_string();
    }
    raw.to_string()
}

fn overlay_string(env: &HashMap<String, String>, key: &str, target: &mut Option<String>) {
    if let Some(value) = env.get(key) {
        *target = Some(value.clone());
    }
}

fn overlay_usize(env: &HashMap<String, String>, key: &str, target: &mut usize) {
    if let Some(raw) = env.get(key)
        && let Ok(value) = raw.trim().parse::<usize>()
    {
        *target = value;
    }
}

fn overlay_u64(env: &HashMap<String, String>, key: &str, target: &mut u64) {
    if let Some(raw) = env.get(key)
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

    #[test]
    fn access_log_file_is_disabled_by_default() {
        let config = ServerConfig::default();
        assert!(config.access_log_file.is_none());
        assert_eq!(config.access_log_max_bytes, 64 * 1024 * 1024);
        assert_eq!(config.access_log_keep_files, 5);
    }

    #[test]
    fn env_file_lines_override_process_values() {
        let mut values = HashMap::new();
        values.insert("KEEP".to_string(), "process".to_string());
        values.insert("OVERRIDE".to_string(), "process".to_string());
        let raw =
            "# comment\nexport OVERRIDE=\"file wins\"\nQUOTED='file value'\nEMPTY=\ninvalid line\n";
        assert_eq!(merge_env_file(&mut values, raw), 3);
        assert_eq!(values.get("KEEP").map(String::as_str), Some("process"));
        assert_eq!(
            values.get("OVERRIDE").map(String::as_str),
            Some("file wins")
        );
        assert_eq!(values.get("EMPTY").map(String::as_str), Some(""));
    }
}
