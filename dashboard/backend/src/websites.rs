//! Website (site) create/update/delete for the dashboard API.
//!
//! The gateway reads the same table through LISTEN/NOTIFY; validation here is
//! deliberately conservative so a bad row cannot take a listener down.
//!
//! Every mutation also stores a complete snapshot in website_versions (U-05) in
//! the same transaction, which is what rollback restores from. Snapshots are
//! never trusted from the client: rollback reloads the stored snapshot and runs
//! it through the same validation/update path as a normal edit.

use std::collections::HashMap;

use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use shared::database::Database;
use sqlx::{PgConnection, Row};
use url::Url;

use crate::auth;

/// How many snapshots are kept per website. Older rows are pruned whenever a
/// new version is recorded.
const MAX_VERSIONS_PER_WEBSITE: i64 = 50;

#[derive(Debug, Clone, Deserialize)]
pub struct WebsiteInput {
    #[serde(default)]
    pub name: Option<String>,
    pub hosts: Vec<String>,
    #[serde(default)]
    pub ports: Vec<u16>,
    pub backends: Value,
    #[serde(default = "empty_object")]
    pub config: Value,
}

fn empty_object() -> Value {
    Value::Object(serde_json::Map::new())
}

/// A complete website record in the shape GET /api/websites returns, minus the
/// per-request traffic counters (those are not configuration).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WebsiteSnapshot {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub hosts: Vec<String>,
    #[serde(default)]
    pub ports: Vec<i32>,
    #[serde(default)]
    pub backends: Value,
    #[serde(default)]
    pub config: Value,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

/// Load a single website configuration for the panel console page.
///
/// The list endpoint also returns live traffic counters; this endpoint only
/// exposes the persisted configuration and timestamps because the detail page
/// does not need per-request aggregates.
pub async fn get(database: &Database, id: &str) -> anyhow::Result<Option<WebsiteSnapshot>> {
    let row = sqlx::query(
        "SELECT id, name, hosts,
                ARRAY(SELECT p::int FROM unnest(ports) AS p)::int[] AS ports,
                backends::text AS backends,
                config::text AS config,
                to_char(created_at, 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS created_at,
                to_char(updated_at, 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS updated_at
           FROM websites
          WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(database.pool())
    .await?;

    row.map(|row| {
        Ok::<_, anyhow::Error>(WebsiteSnapshot {
            id: row.try_get("id")?,
            name: row.try_get("name")?,
            hosts: row.try_get("hosts")?,
            ports: row.try_get("ports")?,
            backends: serde_json::from_str(&row.try_get::<String, _>("backends")?)?,
            config: serde_json::from_str(&row.try_get::<String, _>("config")?)?,
            created_at: row.try_get("created_at")?,
            updated_at: row.try_get("updated_at")?,
        })
    })
    .transpose()
}

/// One row of the history list. The full snapshot stays in the database; the
/// list only exposes fields an operator needs to pick a version.
#[derive(Debug, Clone, Serialize)]
pub struct WebsiteVersion {
    pub id: String,
    pub action: String,
    pub created_by: Option<String>,
    pub created_by_username: Option<String>,
    pub created_at: String,
    pub name: Option<String>,
    pub hosts: Vec<String>,
    pub ports: Vec<i32>,
}

#[derive(Debug)]
pub enum RollbackOutcome {
    Applied(WebsiteSnapshot),
    WebsiteMissing,
    VersionMissing,
    InvalidSnapshot(String),
}

/// The created_by value recorded for a request. Service tokens have no users
/// row, so they are stored as NULL instead of a fake id.
pub fn actor_id(user: &auth::User) -> Option<&str> {
    (user.role != "service").then_some(user.id.as_str())
}

pub fn validate(input: &WebsiteInput) -> anyhow::Result<()> {
    if input.hosts.is_empty() {
        bail!("at least one host is required");
    }
    for host in &input.hosts {
        validate_host(host)?;
    }
    for port in &input.ports {
        if *port == 0 {
            bail!("port 0 is not allowed");
        }
    }
    if !input.config.is_object() {
        bail!("config must be a JSON object");
    }
    if !input.backends.is_array() {
        bail!("backends must be a JSON array");
    }
    let backends = input.backends.as_array().expect("checked above");
    if backends.is_empty() && !static_hosting_enabled(&input.config) {
        bail!("at least one backend is required unless static hosting is enabled");
    }
    for backend in backends {
        validate_backend(backend)?;
    }
    validate_rewrites(&input.config, !backends.is_empty())?;
    validate_headers(&input.config)?;
    validate_waf(&input.config)?;
    Ok(())
}

/// Validate the optional site-level WAF/CC pilot configuration. The gateway
/// skips invalid rules defensively, but the API boundary rejects them so a
/// console save can never persist a rule that silently does nothing.
fn validate_waf(config: &Value) -> anyhow::Result<()> {
    let Some(waf) = config.get("waf") else {
        return Ok(());
    };
    let waf = waf
        .as_object()
        .context("config.waf must be a JSON object")?;
    if let Some(enabled) = waf.get("enabled") {
        enabled
            .as_bool()
            .context("config.waf.enabled must be a boolean")?;
    }
    if let Some(ip) = waf.get("ip") {
        validate_waf_rules(ip, "config.waf.ip", true)?;
    }
    if let Some(ua) = waf.get("ua") {
        validate_waf_rules(ua, "config.waf.ua", false)?;
    }
    if let Some(cc) = waf.get("cc") {
        let cc = cc
            .as_object()
            .context("config.waf.cc must be a JSON object")?;
        let limit = cc
            .get("limit")
            .and_then(Value::as_u64)
            .context("config.waf.cc.limit must be an integer")?;
        if limit == 0 || limit > 1_000_000 {
            bail!("config.waf.cc.limit must be between 1 and 1000000");
        }
        if let Some(window) = cc.get("window_secs") {
            let window = window
                .as_u64()
                .context("config.waf.cc.window_secs must be an integer")?;
            if window == 0 || window > 3600 {
                bail!("config.waf.cc.window_secs must be between 1 and 3600");
            }
        }
        if let Some(status) = cc.get("status") {
            let status = status
                .as_u64()
                .context("config.waf.cc.status must be an integer")?;
            if status != 403 && status != 429 {
                bail!("config.waf.cc.status must be 403 or 429");
            }
        }
    }
    Ok(())
}

fn validate_waf_rules(value: &Value, field: &str, cidr: bool) -> anyhow::Result<()> {
    let object = value
        .as_object()
        .with_context(|| format!("{field} must be a JSON object"))?;
    if let Some(mode) = object.get("mode") {
        let mode = mode
            .as_str()
            .with_context(|| format!("{field}.mode must be deny or allow"))?;
        if mode != "deny" && mode != "allow" {
            bail!("{field}.mode must be deny or allow");
        }
    }
    let Some(rules) = object.get("rules") else {
        return Ok(());
    };
    let rules = rules
        .as_array()
        .with_context(|| format!("{field}.rules must be a JSON array"))?;
    if rules.len() > 100 {
        bail!("{field}.rules must contain at most 100 rules");
    }
    for rule in rules {
        let rule = rule
            .as_str()
            .with_context(|| format!("{field}.rules entries must be strings"))?;
        let trimmed = rule.trim();
        let max = if cidr { 64 } else { 256 };
        if trimmed.is_empty() || trimmed.chars().count() > max {
            bail!("{field}.rules contains an empty or overlong rule");
        }
        if cidr && !is_cidr(trimmed) {
            bail!("{field}.rules contains an invalid CIDR: {trimmed}");
        }
    }
    Ok(())
}

fn is_cidr(raw: &str) -> bool {
    let (address, prefix) = match raw.split_once('/') {
        Some((address, prefix)) => (address, Some(prefix)),
        None => (raw, None),
    };
    let Ok(address) = address.trim().parse::<std::net::IpAddr>() else {
        return false;
    };
    let max = if address.is_ipv4() { 32 } else { 128 };
    match prefix {
        None => true,
        Some(prefix) => prefix
            .trim()
            .parse::<u8>()
            .is_ok_and(|prefix| prefix <= max),
    }
}

/// Validate optional site-level path rewrites. The gateway applies the first
/// matching rule before static lookup; invalid rules would silently fall back
/// to SPA handling, so reject them at the API boundary instead.
fn validate_rewrites(config: &Value, has_backends: bool) -> anyhow::Result<()> {
    let Some(rewrites) = config.get("rewrites") else {
        return Ok(());
    };
    let rewrites = rewrites
        .as_array()
        .context("config.rewrites must be a JSON array")?;
    if !rewrites.is_empty() && !has_backends {
        bail!("rewrite rules require at least one backend");
    }
    for rule in rewrites {
        let rule_config: shared::rewrite::RewriteRuleConfig =
            serde_json::from_value(rule.clone()).context("invalid rewrite rule")?;
        if let Err(error) = shared::rewrite::RewriteRule::parse(rule_config) {
            bail!("invalid rewrite rule: {error}");
        }
    }
    Ok(())
}

/// Validate optional site-level request-header rules. The gateway ignores
/// invalid names/values at runtime; reject them at the API boundary so the
/// console cannot persist a configuration that silently does something else.
fn validate_headers(config: &Value) -> anyhow::Result<()> {
    let Some(headers) = config.get("headers") else {
        return Ok(());
    };
    let headers = headers
        .as_object()
        .context("config.headers must be a JSON object")?;

    let mut names: HashMap<String, &'static str> = HashMap::new();
    if let Some(set) = headers.get("set") {
        let set = set
            .as_object()
            .context("config.headers.set must be a JSON object")?;
        for (name, value) in set {
            validate_header_name(name)?;
            let value = value
                .as_str()
                .with_context(|| format!("config.headers.set.{name} must be a string"))?;
            if value.contains('\r') || value.contains('\n') {
                bail!("header value for {name} must not contain a newline");
            }
            let key = name.to_ascii_lowercase();
            if names.insert(key, "set").is_some() {
                bail!("duplicate request header: {name}");
            }
        }
    }
    if let Some(remove) = headers.get("remove") {
        let remove = remove
            .as_array()
            .context("config.headers.remove must be a JSON array")?;
        for value in remove {
            let name = value
                .as_str()
                .context("config.headers.remove entries must be strings")?;
            validate_header_name(name)?;
            let key = name.to_ascii_lowercase();
            if names.insert(key, "remove").is_some() {
                bail!("request header is listed more than once: {name}");
            }
        }
    }
    Ok(())
}

fn validate_header_name(name: &str) -> anyhow::Result<()> {
    let valid = !name.is_empty()
        && name.bytes().all(|byte| {
            byte.is_ascii_alphanumeric()
                || matches!(
                    byte,
                    b'!' | b'#'
                        | b'$'
                        | b'%'
                        | b'&'
                        | b'\''
                        | b'*'
                        | b'+'
                        | b'-'
                        | b'.'
                        | b'^'
                        | b'_'
                        | b'`'
                        | b'|'
                        | b'~'
                )
        });
    if !valid {
        bail!("invalid request header name: {name}");
    }
    Ok(())
}

/// A site may serve static assets only (no upstreams) when its config enables
/// static hosting: a `static` object with a boolean `enabled` set to true.
fn static_hosting_enabled(config: &Value) -> bool {
    config
        .as_object()
        .and_then(|config| config.get("static"))
        .and_then(Value::as_object)
        .and_then(|static_config| static_config.get("enabled"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

fn validate_host(host: &str) -> anyhow::Result<()> {
    let host = host.trim();
    if host.is_empty() {
        bail!("host must not be empty");
    }
    if host.contains('/') || host.contains(':') || host.contains(char::is_whitespace) {
        bail!("invalid host: {host}");
    }
    let host = host.trim_start_matches("*.");
    if host.is_empty() || host.starts_with('.') || host.ends_with('.') {
        bail!("invalid host: {host}");
    }
    Ok(())
}

fn validate_backend(backend: &Value) -> anyhow::Result<()> {
    let object = backend
        .as_object()
        .context("each backend must be a JSON object")?;
    let url = object
        .get("url")
        .and_then(Value::as_str)
        .context("each backend needs a string url")?;
    let parsed = Url::parse(url).with_context(|| format!("invalid backend url: {url}"))?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        bail!("backend url must be http(s) with a host: {url}");
    }
    if let Some(weight) = object.get("weight")
        && weight.as_u64().is_none_or(|weight| weight == 0)
    {
        bail!("backend weight must be a positive integer");
    }
    if let Some(priority) = object.get("priority")
        && priority.as_u64().is_none()
    {
        bail!("backend priority must be a non-negative integer");
    }
    if let Some(rules) = object.get("match") {
        let rules = rules
            .as_object()
            .context("backend match rules must be a JSON object")?;
        if let Some(path) = rules.get("path") {
            let path = path
                .as_str()
                .context("backend match.path must be a string")?;
            if !path.starts_with('/') {
                bail!("backend match.path must start with /");
            }
        }
        if let Some(user_agent) = rules.get("user_agent") {
            let user_agent = user_agent
                .as_str()
                .context("backend match.user_agent must be a string")?;
            if user_agent.is_empty() {
                bail!("backend match.user_agent must not be empty");
            }
        }
        if let Some(query) = rules.get("query") {
            let query = query
                .as_object()
                .context("backend match.query must be a JSON object")?;
            for (key, value) in query {
                if key.is_empty() {
                    bail!("backend match.query keys must not be empty");
                }
                if !value.is_string() {
                    bail!("backend match.query values must be strings");
                }
            }
        }
        if let Some(method) = rules.get("method") {
            let method = method
                .as_array()
                .context("backend match.method must be a JSON array")?;
            for value in method {
                let method = value
                    .as_str()
                    .context("backend match.method entries must be strings")?;
                if method.trim().is_empty() {
                    bail!("backend match.method entries must not be empty");
                }
            }
        }
    }
    if let Some(prefix) = object.get("match_path")
        && !prefix.is_null()
    {
        let prefix = prefix
            .as_str()
            .context("backend match_path must be a string")?;
        if prefix.is_empty() {
            bail!("backend match_path must not be empty");
        }
    }
    Ok(())
}

fn normalized_hosts(input: &WebsiteInput) -> Vec<String> {
    input
        .hosts
        .iter()
        .map(|host| host.trim().to_ascii_lowercase())
        .collect()
}

fn ports_as_i32(input: &WebsiteInput) -> Vec<i32> {
    let mut ports: Vec<i32> = input.ports.iter().map(|port| i32::from(*port)).collect();
    ports.sort_unstable();
    ports.dedup();
    ports
}

impl WebsiteSnapshot {
    /// Convert the persisted snapshot back into the normal update input so the
    /// shared validation rules apply to a rollback exactly like an edit.
    fn to_input(&self) -> anyhow::Result<WebsiteInput> {
        let mut ports = Vec::with_capacity(self.ports.len());
        for port in &self.ports {
            let port = u16::try_from(*port)
                .with_context(|| format!("invalid port in the website snapshot: {port}"))?;
            ports.push(port);
        }
        Ok(WebsiteInput {
            name: self.name.clone(),
            hosts: self.hosts.clone(),
            ports,
            backends: self.backends.clone(),
            config: self.config.clone(),
        })
    }
}

/// Snapshot + validation shared by rollback and the unit tests.
fn validated_input(snapshot: &WebsiteSnapshot) -> anyhow::Result<WebsiteInput> {
    let input = snapshot.to_input()?;
    validate(&input)?;
    Ok(input)
}

#[derive(sqlx::FromRow)]
struct SnapshotRow {
    id: String,
    name: Option<String>,
    hosts: Vec<String>,
    ports: Vec<i32>,
    backends: String,
    config: String,
    created_at: String,
    updated_at: String,
}

impl From<SnapshotRow> for WebsiteSnapshot {
    fn from(row: SnapshotRow) -> Self {
        Self {
            id: row.id,
            name: row.name,
            hosts: row.hosts,
            ports: row.ports,
            backends: parse_json(&row.backends),
            config: parse_json(&row.config),
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

#[derive(sqlx::FromRow)]
struct VersionRow {
    id: String,
    action: String,
    created_by: Option<String>,
    created_by_username: Option<String>,
    created_at: String,
    name: Option<String>,
    hosts: Vec<String>,
    ports: Vec<i32>,
    total_count: i64,
}

impl From<VersionRow> for WebsiteVersion {
    fn from(row: VersionRow) -> Self {
        Self {
            id: row.id,
            action: row.action,
            created_by: row.created_by,
            created_by_username: row.created_by_username,
            created_at: row.created_at,
            name: row.name,
            hosts: row.hosts,
            ports: row.ports,
        }
    }
}

fn parse_json(raw: &str) -> Value {
    serde_json::from_str(raw).unwrap_or(Value::Null)
}

/// Read one website in the same shape the panel uses. Runs inside a caller's
/// transaction so a mutation and its snapshot are consistent.
async fn load_snapshot(
    conn: &mut PgConnection,
    id: &str,
) -> anyhow::Result<Option<WebsiteSnapshot>> {
    let row = sqlx::query_as::<_, SnapshotRow>(
        r#"SELECT w.id,
                  w.name,
                  w.hosts,
                  ARRAY(SELECT p::int FROM unnest(w.ports) AS p)::int[] AS ports,
                  w.backends::text AS backends,
                  w.config::text AS config,
                  to_char(w.created_at, 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS created_at,
                  to_char(w.updated_at, 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS updated_at
             FROM websites w
            WHERE w.id = $1"#,
    )
    .bind(id)
    .fetch_optional(&mut *conn)
    .await
    .context("failed to read the website")?;
    Ok(row.map(WebsiteSnapshot::from))
}

async fn insert_website(
    conn: &mut PgConnection,
    id: &str,
    input: &WebsiteInput,
) -> anyhow::Result<()> {
    sqlx::query(
        "INSERT INTO websites (id, name, hosts, ports, backends, config)
         VALUES ($1, $2, $3, $4::int[]::uint2[], $5::jsonb, $6::jsonb)",
    )
    .bind(id)
    .bind(
        input
            .name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty()),
    )
    .bind(normalized_hosts(input))
    .bind(ports_as_i32(input))
    .bind(input.backends.to_string())
    .bind(input.config.to_string())
    .execute(&mut *conn)
    .await
    .context("failed to create the website")?;
    Ok(())
}

async fn apply_update(
    conn: &mut PgConnection,
    id: &str,
    input: &WebsiteInput,
) -> anyhow::Result<u64> {
    let result = sqlx::query(
        "UPDATE websites
            SET name = $2, hosts = $3, ports = $4::int[]::uint2[],
                backends = $5::jsonb, config = $6::jsonb
          WHERE id = $1",
    )
    .bind(id)
    .bind(
        input
            .name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty()),
    )
    .bind(normalized_hosts(input))
    .bind(ports_as_i32(input))
    .bind(input.backends.to_string())
    .bind(input.config.to_string())
    .execute(&mut *conn)
    .await
    .context("failed to update the website")?;
    Ok(result.rows_affected())
}

async fn record_version(
    conn: &mut PgConnection,
    website_id: &str,
    action: &str,
    created_by: Option<&str>,
    snapshot: &WebsiteSnapshot,
) -> anyhow::Result<()> {
    let id = auth::random_id()?;
    let snapshot =
        serde_json::to_string(snapshot).context("failed to serialize the website snapshot")?;
    sqlx::query(
        "INSERT INTO website_versions (id, website_id, snapshot, action, created_by)
         VALUES ($1, $2, $3::jsonb, $4, $5)",
    )
    .bind(&id)
    .bind(website_id)
    .bind(snapshot)
    .bind(action)
    .bind(created_by)
    .execute(&mut *conn)
    .await
    .context("failed to record the website version")?;
    Ok(())
}

/// Keep the newest MAX_VERSIONS_PER_WEBSITE rows for this website. Pruning in
/// the mutation transaction guarantees the cap also holds for rapid edits.
async fn prune_versions(conn: &mut PgConnection, website_id: &str) -> anyhow::Result<()> {
    sqlx::query(
        "DELETE FROM website_versions
          WHERE website_id = $1
            AND id IN (
                SELECT id
                  FROM website_versions
                 WHERE website_id = $1
                 ORDER BY created_at DESC, id DESC
                 OFFSET $2
            )",
    )
    .bind(website_id)
    .bind(MAX_VERSIONS_PER_WEBSITE)
    .execute(&mut *conn)
    .await
    .context("failed to prune old website versions")?;
    Ok(())
}

pub async fn create(
    database: &Database,
    input: WebsiteInput,
    created_by: Option<&str>,
) -> anyhow::Result<String> {
    validate(&input)?;
    let id = auth::random_id()?;
    let mut tx = database
        .pool()
        .begin()
        .await
        .context("failed to start the website transaction")?;
    insert_website(&mut tx, &id, &input).await?;
    let snapshot = load_snapshot(&mut tx, &id)
        .await?
        .context("the website disappeared while recording its first version")?;
    record_version(&mut tx, &id, "create", created_by, &snapshot).await?;
    prune_versions(&mut tx, &id).await?;
    tx.commit()
        .await
        .context("failed to commit the website transaction")?;
    Ok(id)
}

pub async fn update(
    database: &Database,
    id: &str,
    input: WebsiteInput,
    created_by: Option<&str>,
) -> anyhow::Result<bool> {
    validate(&input)?;
    let mut tx = database
        .pool()
        .begin()
        .await
        .context("failed to start the website transaction")?;
    if apply_update(&mut tx, id, &input).await? == 0 {
        tx.rollback()
            .await
            .context("failed to finish the website transaction")?;
        return Ok(false);
    }
    let snapshot = load_snapshot(&mut tx, id)
        .await?
        .context("the website disappeared while recording its version")?;
    record_version(&mut tx, id, "update", created_by, &snapshot).await?;
    prune_versions(&mut tx, id).await?;
    tx.commit()
        .await
        .context("failed to commit the website transaction")?;
    Ok(true)
}

pub async fn delete(
    database: &Database,
    id: &str,
    created_by: Option<&str>,
) -> anyhow::Result<bool> {
    let mut tx = database
        .pool()
        .begin()
        .await
        .context("failed to start the website transaction")?;
    // Lock the row first so the "before" snapshot matches the row that is
    // actually deleted even when an edit commits concurrently.
    let exists =
        sqlx::query_scalar::<_, String>("SELECT id FROM websites WHERE id = $1 FOR UPDATE")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await
            .context("failed to read the website")?;
    if exists.is_none() {
        tx.rollback()
            .await
            .context("failed to finish the website transaction")?;
        return Ok(false);
    }
    let snapshot = load_snapshot(&mut tx, id)
        .await?
        .context("the website disappeared before it could be deleted")?;
    let result = sqlx::query("DELETE FROM websites WHERE id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await
        .context("failed to delete the website")?;
    if result.rows_affected() == 0 {
        tx.rollback()
            .await
            .context("failed to finish the website transaction")?;
        return Ok(false);
    }
    // Snapshot before deletion: the row is gone, but the history keeps the
    // final configuration for inspection. It cannot be used to recreate a site.
    record_version(&mut tx, id, "delete", created_by, &snapshot).await?;
    prune_versions(&mut tx, id).await?;
    tx.commit()
        .await
        .context("failed to commit the website transaction")?;
    Ok(true)
}

/// Paginated history, newest first. A `page_size` of zero means "all rows" to
/// match the other list endpoints.
pub async fn list_versions(
    database: &Database,
    website_id: &str,
    page_size: i64,
    offset: i64,
) -> anyhow::Result<(Vec<WebsiteVersion>, i64)> {
    let limit = if page_size == 0 { i64::MAX } else { page_size };
    let rows = sqlx::query_as::<_, VersionRow>(
        r#"SELECT v.id,
                  v.action,
                  v.created_by,
                  u.username AS created_by_username,
                  to_char(v.created_at, 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS created_at,
                  v.snapshot ->> 'name' AS name,
                  ARRAY(SELECT jsonb_array_elements_text(v.snapshot -> 'hosts')) AS hosts,
                  ARRAY(SELECT (jsonb_array_elements_text(v.snapshot -> 'ports'))::int) AS ports,
                  count(*) OVER () AS total_count
             FROM website_versions v
             LEFT JOIN users u ON u.id = v.created_by
            WHERE v.website_id = $1
            ORDER BY v.created_at DESC, v.id DESC
            LIMIT $2 OFFSET $3"#,
    )
    .bind(website_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(database.pool())
    .await
    .context("failed to read the website versions")?;

    let total = rows.first().map(|row| row.total_count).unwrap_or(0);
    Ok((rows.into_iter().map(WebsiteVersion::from).collect(), total))
}

/// Restore a stored snapshot into an existing website.
///
/// The snapshot is loaded from website_versions inside the transaction (never
/// from the request body), revalidated with the normal website rules, applied
/// through the same UPDATE used by an edit, and recorded as a new "rollback"
/// version. The website row's updated_at trigger fires, so the gateway picks
/// the change up through its existing watermark.
pub async fn rollback(
    database: &Database,
    website_id: &str,
    version_id: &str,
    created_by: Option<&str>,
) -> anyhow::Result<RollbackOutcome> {
    let mut tx = database
        .pool()
        .begin()
        .await
        .context("failed to start the rollback transaction")?;

    // Lock the site row so a concurrent delete/update cannot interleave between
    // the existence check and the restore.
    let exists =
        sqlx::query_scalar::<_, String>("SELECT id FROM websites WHERE id = $1 FOR UPDATE")
            .bind(website_id)
            .fetch_optional(&mut *tx)
            .await
            .context("failed to read the website")?;
    if exists.is_none() {
        tx.rollback()
            .await
            .context("failed to finish the rollback transaction")?;
        return Ok(RollbackOutcome::WebsiteMissing);
    }

    let stored: Option<String> = sqlx::query_scalar(
        "SELECT snapshot::text
           FROM website_versions
          WHERE id = $1 AND website_id = $2",
    )
    .bind(version_id)
    .bind(website_id)
    .fetch_optional(&mut *tx)
    .await
    .context("failed to read the website version")?;
    let Some(stored) = stored else {
        tx.rollback()
            .await
            .context("failed to finish the rollback transaction")?;
        return Ok(RollbackOutcome::VersionMissing);
    };

    let snapshot: WebsiteSnapshot = match serde_json::from_str(&stored) {
        Ok(snapshot) => snapshot,
        Err(error) => {
            tx.rollback()
                .await
                .context("failed to finish the rollback transaction")?;
            return Ok(RollbackOutcome::InvalidSnapshot(format!(
                "stored website snapshot is invalid: {error}"
            )));
        }
    };
    let input = match validated_input(&snapshot) {
        Ok(input) => input,
        Err(error) => {
            tx.rollback()
                .await
                .context("failed to finish the rollback transaction")?;
            return Ok(RollbackOutcome::InvalidSnapshot(format!(
                "stored website snapshot cannot be restored: {error:#}"
            )));
        }
    };

    if apply_update(&mut tx, website_id, &input).await? == 0 {
        tx.rollback()
            .await
            .context("failed to finish the rollback transaction")?;
        return Ok(RollbackOutcome::WebsiteMissing);
    }
    let applied = load_snapshot(&mut tx, website_id)
        .await?
        .context("the website disappeared while rolling back")?;
    record_version(&mut tx, website_id, "rollback", created_by, &applied).await?;
    prune_versions(&mut tx, website_id).await?;
    tx.commit()
        .await
        .context("failed to commit the rollback transaction")?;
    Ok(RollbackOutcome::Applied(applied))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::str::FromStr;

    fn input(hosts: Vec<&str>, ports: Vec<u16>, backends: Value) -> WebsiteInput {
        WebsiteInput {
            name: None,
            hosts: hosts.into_iter().map(str::to_string).collect(),
            ports,
            backends,
            config: json!({}),
        }
    }

    #[test]
    fn accepts_a_minimal_site() {
        let site = input(
            vec!["example.com", "*.example.com"],
            vec![80, 443],
            json!([{ "url": "http://127.0.0.1:9000" }]),
        );
        assert!(validate(&site).is_ok());
    }

    #[test]
    fn accepts_backend_match_rules() {
        let site = input(
            vec!["example.com"],
            vec![80, 443],
            json!([{
                "url": "http://127.0.0.1:9000",
                "match": {
                    "path": "/api/*",
                    "user_agent": "*bot*",
                    "query": { "version": "v2", "debug": "" },
                    "method": ["GET", "POST"]
                }
            }]),
        );
        assert!(validate(&site).is_ok());
    }

    #[test]
    fn rejects_invalid_backend_match_rules() {
        for rules in [
            json!({ "path": "api/*" }),
            json!({ "user_agent": "" }),
            json!({ "query": { "version": 2 } }),
            json!({ "method": [""] }),
            json!({ "method": "GET" }),
            json!([]),
        ] {
            let site = input(
                vec!["example.com"],
                vec![],
                json!([{ "url": "http://127.0.0.1:9000", "match": rules }]),
            );
            assert!(
                validate(&site).is_err(),
                "invalid match rules were accepted"
            );
        }
    }

    #[test]
    fn rejects_bad_hosts_backends_and_ports() {
        assert!(validate(&input(vec![], vec![], json!([]))).is_err());
        assert!(
            validate(&input(
                vec!["http://example.com"],
                vec![],
                json!([{ "url": "http://127.0.0.1:9000" }])
            ))
            .is_err()
        );
        assert!(
            validate(&input(
                vec!["example.com"],
                vec![0],
                json!([{ "url": "http://127.0.0.1:9000" }])
            ))
            .is_err()
        );
        assert!(validate(&input(vec!["example.com"], vec![], json!([]))).is_err());
        assert!(
            validate(&input(
                vec!["example.com"],
                vec![],
                json!([{ "url": "ftp://example.com" }])
            ))
            .is_err()
        );
    }

    fn static_only_input(config: Value) -> WebsiteInput {
        let mut site = input(vec!["example.com"], vec![], json!([]));
        site.config = config;
        site
    }

    #[test]
    fn accepts_empty_backends_when_static_hosting_is_enabled() {
        let site = static_only_input(json!({ "static": { "enabled": true } }));
        assert!(validate(&site).is_ok());

        // Other config keys may sit next to the static block.
        let site = static_only_input(json!({
            "headers": { "x-frame-options": "DENY" },
            "static": { "enabled": true, "spa": true }
        }));
        assert!(validate(&site).is_ok());
    }

    #[test]
    fn rejects_empty_backends_when_static_hosting_is_disabled() {
        let error = validate(&static_only_input(
            json!({ "static": { "enabled": false } }),
        ))
        .expect_err("empty backends must be rejected");
        assert!(
            error
                .to_string()
                .contains("unless static hosting is enabled"),
            "unexpected error: {error}"
        );

        assert!(validate(&static_only_input(json!({}))).is_err());
        // A non-boolean or non-object static block does not count as enabled.
        assert!(
            validate(&static_only_input(
                json!({ "static": { "enabled": "true" } })
            ))
            .is_err()
        );
        assert!(validate(&static_only_input(json!({ "static": true }))).is_err());
    }

    #[test]
    fn rejects_non_object_config_even_when_backends_are_empty() {
        let error =
            validate(&static_only_input(json!(null))).expect_err("config must be an object");
        assert_eq!(error.to_string(), "config must be a JSON object");
    }

    #[test]
    fn still_validates_backends_when_present() {
        let mut site = input(vec!["example.com"], vec![], json!([{ "url": "not-a-url" }]));
        site.config = json!({ "static": { "enabled": true } });
        assert!(validate(&site).is_err());
    }

    #[test]
    fn validates_rewrite_rules() {
        let mut site = input(
            vec!["example.com"],
            vec![80],
            json!([{ "url": "http://127.0.0.1:9000" }]),
        );
        site.config = json!({
            "rewrites": [
                {
                    "match": "/api/{name}/*",
                    "target": "/api/method?name={name}&params=*",
                    "methods": ["GET", "POST"]
                }
            ]
        });
        assert!(validate(&site).is_ok());

        site.config = json!({ "rewrites": [{ "match": "api/*" }] });
        assert!(validate(&site).is_err());

        site.config = json!({
            "rewrites": [{ "match": "/api/{name}", "target": "/x/{other}" }]
        });
        assert!(validate(&site).is_err());

        site.config = json!({
            "rewrites": [{ "match": "/api/{name}", "target": "/x/*" }]
        });
        assert!(validate(&site).is_err());

        site.config = json!({ "rewrites": [{ "match": "/api/*", "methods": [1] }] });
        assert!(validate(&site).is_err());
    }

    #[test]
    fn validates_request_headers() {
        let mut site = input(
            vec!["example.com"],
            vec![80],
            json!([{ "url": "http://127.0.0.1:9000" }]),
        );
        site.config = json!({
            "headers": {
                "set": {
                    "X-Real-IP": "$remote_addr",
                    "X-Custom": "node=$host"
                },
                "remove": ["X-Internal"]
            }
        });
        assert!(validate(&site).is_ok());

        for config in [
            json!({ "headers": { "set": { "Bad Header": "v" } } }),
            json!({ "headers": { "set": { "X-Test": "line\nbreak" } } }),
            json!({ "headers": { "set": { "X-Test": "a", "x-test": "b" } } }),
            json!({ "headers": { "set": { "X-Test": "a" }, "remove": ["x-test"] } }),
            json!({ "headers": { "remove": ["X-Test", "x-test"] } }),
            json!({ "headers": { "set": [] } }),
            json!({ "headers": { "remove": "X-Test" } }),
            json!({ "headers": [] }),
        ] {
            site.config = config;
            assert!(validate(&site).is_err(), "invalid headers were accepted");
        }
    }

    #[test]
    fn validates_waf_rules() {
        let mut site = input(
            vec!["example.com"],
            vec![80],
            json!([{ "url": "http://127.0.0.1:9000" }]),
        );
        site.config = json!({
            "waf": {
                "enabled": true,
                "ip": { "mode": "deny", "rules": ["192.0.2.0/24", "2001:db8::/32", "203.0.113.7"] },
                "ua": { "mode": "deny", "rules": ["BadBot", "curl"] },
                "cc": { "limit": 60, "window_secs": 60, "status": 429 }
            }
        });
        assert!(validate(&site).is_ok());

        site.config = json!({
            "waf": {
                "enabled": true,
                "ip": { "mode": "allow", "rules": ["10.0.0.0/8"] },
                "cc": { "limit": 10, "window_secs": 1, "status": 403 }
            }
        });
        assert!(validate(&site).is_ok());

        for config in [
            json!({ "waf": [] }),
            json!({ "waf": { "enabled": "yes" } }),
            json!({ "waf": { "ip": { "mode": "block" } } }),
            json!({ "waf": { "ip": { "rules": ["192.0.2.0/33"] } } }),
            json!({ "waf": { "ip": { "rules": ["not-a-cidr"] } } }),
            json!({ "waf": { "ip": { "rules": [""] } } }),
            json!({ "waf": { "ip": { "rules": "192.0.2.1" } } }),
            json!({ "waf": { "ua": { "rules": [""] } } }),
            json!({ "waf": { "ua": { "rules": "curl" } } }),
            json!({ "waf": { "cc": { "limit": 0 } } }),
            json!({ "waf": { "cc": { "limit": 1000001 } } }),
            json!({ "waf": { "cc": { "limit": 10, "window_secs": 0 } } }),
            json!({ "waf": { "cc": { "limit": 10, "window_secs": 3601 } } }),
            json!({ "waf": { "cc": { "limit": 10, "status": 500 } } }),
            json!({ "waf": { "cc": { "limit": 10, "status": "429" } } }),
        ] {
            site.config = config;
            assert!(validate(&site).is_err(), "invalid WAF config was accepted");
        }
    }

    #[test]
    fn validates_regex_rewrite_rules() {
        let mut site = input(
            vec!["example.com"],
            vec![80],
            json!([{ "url": "http://127.0.0.1:9000" }]),
        );
        site.config = json!({
            "rewrites": [{
                "match": "/api/(?P<name>[^/]+)/(?P<rest>.*)",
                "target": "/api/method?name={name}&params={rest}"
            }]
        });
        assert!(validate(&site).is_ok());

        site.config = json!({
            "rewrites": [{ "regex": true, "match": "/api/.*", "target": "/backend" }]
        });
        assert!(validate(&site).is_ok());

        site.config = json!({
            "rewrites": [{ "match": "/api/(?P<name>", "regex": true }]
        });
        assert!(validate(&site).is_err());

        site.config = json!({
            "rewrites": [{ "match": "/api/(?P<name>[^/]+)", "target": "/x/{other}" }]
        });
        assert!(validate(&site).is_err());

        site.config = json!({
            "rewrites": [{ "match": "/api/(?P<name>[^/]+)", "target": "/x/*" }]
        });
        assert!(validate(&site).is_err());

        site.config = json!({
            "rewrites": [{ "match": "/api/.*", "regex": "yes" }]
        });
        assert!(validate(&site).is_err());
    }

    #[test]
    fn rewrite_rules_require_a_backend() {
        let site = static_only_input(json!({
            "static": { "enabled": true },
            "rewrites": [{ "match": "/api/*", "target": "/backend/*" }]
        }));
        let error = validate(&site).expect_err("rewrites without a backend must be rejected");
        assert!(error.to_string().contains("at least one backend"));
    }

    fn snapshot(
        hosts: Vec<&str>,
        ports: Vec<i32>,
        backends: Value,
        config: Value,
    ) -> WebsiteSnapshot {
        WebsiteSnapshot {
            id: "site-1".to_string(),
            name: Some("Example".to_string()),
            hosts: hosts.into_iter().map(str::to_string).collect(),
            ports,
            backends,
            config,
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-02T00:00:00Z".to_string(),
        }
    }

    #[test]
    fn snapshot_round_trips_in_the_panel_shape() {
        let original = snapshot(
            vec!["example.com", "*.example.com"],
            vec![80, 443],
            json!([{ "url": "http://127.0.0.1:9000", "weight": 2, "match": { "path": "/api" } }]),
            json!({ "static": { "enabled": true } }),
        );
        let raw = serde_json::to_string(&original).expect("snapshots must serialize");
        let restored: WebsiteSnapshot =
            serde_json::from_str(&raw).expect("snapshots must deserialize");

        assert_eq!(restored, original);
        assert_eq!(restored.id, "site-1");
        assert_eq!(restored.ports, vec![80, 443]);
        assert_eq!(restored.created_at, "2026-01-01T00:00:00Z");
        assert_eq!(restored.updated_at, "2026-01-02T00:00:00Z");

        let input = validated_input(&restored).expect("stored snapshot must validate");
        assert_eq!(input.hosts, vec!["example.com", "*.example.com"]);
        assert_eq!(input.ports, vec![80, 443]);
        assert_eq!(input.name.as_deref(), Some("Example"));
    }

    #[test]
    fn static_only_snapshots_remain_restorable() {
        let site = snapshot(
            vec!["static.example.com"],
            vec![443],
            json!([]),
            json!({ "static": { "enabled": true, "spa": true } }),
        );
        assert!(validated_input(&site).is_ok());
    }

    #[test]
    fn rollback_rejects_snapshots_that_no_longer_validate() {
        let bad = snapshot(
            vec!["http://example.com"],
            vec![],
            json!([{ "url": "http://127.0.0.1:9000" }]),
            json!({}),
        );
        assert!(validated_input(&bad).is_err(), "invalid hosts must fail");

        let bad = snapshot(
            vec!["example.com"],
            vec![],
            json!([]),
            json!({ "static": { "enabled": false } }),
        );
        assert!(validated_input(&bad).is_err(), "missing backends must fail");

        let bad = snapshot(
            vec!["example.com"],
            vec![],
            json!([{ "url": "ftp://example.com" }]),
            json!({}),
        );
        assert!(
            validated_input(&bad).is_err(),
            "non-http backends must fail"
        );

        let bad = snapshot(
            vec!["example.com"],
            vec![0],
            json!([{ "url": "http://127.0.0.1:9000" }]),
            json!({}),
        );
        assert!(validated_input(&bad).is_err(), "port 0 must fail");

        let bad = snapshot(
            vec!["example.com"],
            vec![70_000],
            json!([{ "url": "http://127.0.0.1:9000" }]),
            json!({}),
        );
        assert!(
            bad.to_input().is_err(),
            "out-of-range ports must not be coerced"
        );
    }

    #[test]
    fn partial_snapshots_fall_back_to_defaults() {
        let partial: WebsiteSnapshot = serde_json::from_str(
            r#"{"id":"site-1","hosts":["example.com"],"ports":[80],
                "backends":[{"url":"http://127.0.0.1:9000"}],
                "config":{"static":{"enabled":true}}}"#,
        )
        .expect("missing optional fields must be accepted");
        assert_eq!(partial.name, None);
        assert_eq!(partial.created_at, "");
        assert_eq!(partial.updated_at, "");
        assert!(validated_input(&partial).is_ok());
    }

    #[test]
    fn service_tokens_do_not_record_a_user_id() {
        let admin = auth::User {
            id: "admin-1".to_string(),
            username: "admin".to_string(),
            role: "admin".to_string(),
        };
        assert_eq!(actor_id(&admin), Some("admin-1"));

        let user = auth::User {
            id: "user-1".to_string(),
            username: "operator".to_string(),
            role: "user".to_string(),
        };
        assert_eq!(actor_id(&user), Some("user-1"));

        let service = auth::User {
            id: "service".to_string(),
            username: "service".to_string(),
            role: "service".to_string(),
        };
        assert_eq!(actor_id(&service), None);
    }

    #[tokio::test]
    async fn records_and_restores_versions_against_a_database() -> anyhow::Result<()> {
        let Some(base_url) = std::env::var("DATABASE_URL")
            .ok()
            .filter(|url| !url.trim().is_empty())
        else {
            eprintln!("skipping website version integration test: DATABASE_URL is not set");
            return Ok(());
        };

        let admin = admin_pool(&base_url).await?;
        let database_name = format!(
            "webgateway_versions_it_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_micros()
        );
        if let Err(error) = sqlx::query(&format!("CREATE DATABASE \"{database_name}\""))
            .execute(&admin)
            .await
        {
            eprintln!("skipping website version integration test: {error}");
            admin.close().await;
            return Ok(());
        }

        let config = shared::database::DatabaseConfig {
            url: replace_database(&base_url, &database_name),
            max_connections: 2,
            connect_timeout_secs: 5,
            init_lock_timeout_secs: 15,
            wait_timeout_secs: 2,
        };
        let database = Database::connect(&config).await?;
        let result = async {
            database.initialize_master(&config).await?;
            run_version_scenario(&database).await
        }
        .await;
        database.pool().close().await;

        sqlx::query(&format!(
            "DROP DATABASE IF EXISTS \"{database_name}\" WITH (FORCE)"
        ))
        .execute(&admin)
        .await
        .context("failed to drop the temporary test database")?;
        admin.close().await;
        result
    }

    async fn run_version_scenario(database: &Database) -> anyhow::Result<()> {
        let create_input = WebsiteInput {
            name: Some("V1".to_string()),
            hosts: vec!["v1.example.com".to_string()],
            ports: vec![80],
            backends: json!([{ "url": "http://127.0.0.1:9000" }]),
            config: json!({}),
        };
        let id = create(database, create_input, Some("user-1")).await?;

        // The console page loads one site through GET /api/websites/{id};
        // the query must return the same panel shape as the list endpoint.
        let loaded = get(database, &id)
            .await?
            .context("the created website must be loadable")?;
        assert_eq!(loaded.name.as_deref(), Some("V1"));
        assert_eq!(loaded.hosts, vec!["v1.example.com"]);
        assert_eq!(loaded.ports, vec![80]);
        assert_eq!(loaded.backends, json!([{ "url": "http://127.0.0.1:9000" }]));
        assert!(get(database, "missing-site").await?.is_none());

        let (items, total) = list_versions(database, &id, 0, 0).await?;
        assert_eq!(total, 1);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].action, "create");
        assert_eq!(items[0].name.as_deref(), Some("V1"));
        assert_eq!(items[0].hosts, vec!["v1.example.com"]);
        assert_eq!(items[0].ports, vec![80]);
        assert_eq!(items[0].created_by.as_deref(), Some("user-1"));
        assert!(items[0].created_by_username.is_none());
        assert!(!items[0].created_at.is_empty());
        let create_version = items[0].id.clone();

        let update_input = WebsiteInput {
            name: Some("V2".to_string()),
            hosts: vec!["v2.example.com".to_string()],
            ports: vec![443],
            backends: json!([]),
            config: json!({ "static": { "enabled": true } }),
        };
        assert!(update(database, &id, update_input, Some("user-1")).await?);

        let (items, total) = list_versions(database, &id, 0, 0).await?;
        assert_eq!(total, 2);
        assert_eq!(items[0].action, "update");
        assert_eq!(items[0].hosts, vec!["v2.example.com"]);
        assert_eq!(items[0].ports, vec![443]);
        let update_version = items[0].id.clone();
        // Newest first.
        assert_eq!(items[1].action, "create");

        let before_updated: String =
            sqlx::query_scalar("SELECT updated_at::text FROM websites WHERE id = $1")
                .bind(&id)
                .fetch_one(database.pool())
                .await?;

        match rollback(database, &id, &create_version, Some("user-2")).await? {
            RollbackOutcome::Applied(snapshot) => {
                assert_eq!(snapshot.name.as_deref(), Some("V1"));
                assert_eq!(snapshot.hosts, vec!["v1.example.com"]);
                assert_eq!(snapshot.ports, vec![80]);
                assert_eq!(snapshot.config, json!({}));
            }
            other => panic!("unexpected rollback outcome: {other:?}"),
        }

        let after_updated: String =
            sqlx::query_scalar("SELECT updated_at::text FROM websites WHERE id = $1")
                .bind(&id)
                .fetch_one(database.pool())
                .await?;
        assert_ne!(
            before_updated, after_updated,
            "rollback must bump websites.updated_at"
        );

        let (items, total) = list_versions(database, &id, 0, 0).await?;
        assert_eq!(total, 3);
        assert_eq!(items[0].action, "rollback");
        assert_eq!(items[0].created_by.as_deref(), Some("user-2"));
        assert_eq!(items[0].hosts, vec!["v1.example.com"]);

        // A version can only be restored through the website it belongs to.
        let other_input = WebsiteInput {
            name: Some("Other".to_string()),
            hosts: vec!["other.example.com".to_string()],
            ports: vec![8080],
            backends: json!([{ "url": "http://127.0.0.1:9001" }]),
            config: json!({}),
        };
        let other_id = create(database, other_input, None).await?;
        match rollback(database, &other_id, &update_version, Some("user-1")).await? {
            RollbackOutcome::VersionMissing => {}
            other => panic!("a version must not leak across websites: {other:?}"),
        }

        // The cap is enforced inside the same transaction as the insert.
        let snapshot = {
            let mut conn = database.pool().acquire().await?;
            load_snapshot(&mut conn, &other_id)
                .await?
                .context("the created website must be readable")?
        };
        let mut tx = database.pool().begin().await?;
        for _ in 0..60 {
            record_version(&mut tx, &other_id, "update", Some("user-1"), &snapshot).await?;
        }
        prune_versions(&mut tx, &other_id).await?;
        tx.commit().await?;
        let kept: i64 =
            sqlx::query_scalar("SELECT count(*) FROM website_versions WHERE website_id = $1")
                .bind(&other_id)
                .fetch_one(database.pool())
                .await?;
        assert_eq!(kept, MAX_VERSIONS_PER_WEBSITE);

        // Pagination orders by created_at DESC and reports the full total.
        let (page, total) = list_versions(database, &other_id, 10, 0).await?;
        assert_eq!(page.len(), 10);
        assert_eq!(total, MAX_VERSIONS_PER_WEBSITE);

        // Deleting keeps the final snapshot, but rollback refuses to recreate
        // the site.
        assert!(delete(database, &id, Some("user-1")).await?);
        let (items, total) = list_versions(database, &id, 0, 0).await?;
        assert_eq!(total, 4);
        assert_eq!(items[0].action, "delete");
        match rollback(database, &id, &create_version, Some("user-1")).await? {
            RollbackOutcome::WebsiteMissing => {}
            other => panic!("a deleted site must not be recreated: {other:?}"),
        }
        Ok(())
    }

    async fn admin_pool(url: &str) -> anyhow::Result<sqlx::PgPool> {
        let options = sqlx::postgres::PgConnectOptions::from_str(url)?.database("postgres");
        sqlx::postgres::PgPoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .context("failed to connect to the postgres maintenance database")
    }

    fn replace_database(url: &str, database: &str) -> String {
        let (base, query) = match url.split_once('?') {
            Some((base, query)) => (base, Some(query)),
            None => (url, None),
        };

        let scheme_end = base.find("://").map(|index| index + 3).unwrap_or(0);
        let path_start = base[scheme_end..].find('/').map(|index| scheme_end + index);

        let mut result = match path_start {
            Some(index) => base[..index].to_string(),
            None => base.to_string(),
        };
        result.push('/');
        result.push_str(database);
        if let Some(query) = query {
            result.push('?');
            result.push_str(query);
        }
        result
    }
}
