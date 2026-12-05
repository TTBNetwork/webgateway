//! Node identity and gateway registration (online / heartbeat / offline).

use std::{
    path::Path,
    sync::{Arc, Mutex, RwLock},
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::Context;
use machine_id::MachineId;
use shared::database::Database;
use tracing::{Level, event};

use crate::config::NodeConfig;

/// Mutable display identity. SIGHUP can change the name/location (U-20).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct NodeIdentity {
    name: Option<String>,
    country: Option<String>,
    city: Option<String>,
    address: Option<String>,
}

impl NodeIdentity {
    fn from_config(config: &NodeConfig) -> Self {
        Self {
            name: config.name.clone(),
            country: config.country.clone(),
            city: config.city.clone(),
            address: config.address.clone(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct NodeInfo {
    /// Mutable so SIGHUP can apply a new machine id (U-20).
    machine_id: Arc<RwLock<String>>,
    identity: Arc<RwLock<NodeIdentity>>,
    pub version: &'static str,
    /// The database `started_at` value written by this process. A hot-update
    /// successor overwrites it, so the old process must not mark the new
    /// process offline when it drains.
    started_at: Arc<Mutex<Option<String>>>,
}

fn resolve_machine_id(
    explicit: Option<&str>,
    file: Option<&Path>,
    fallback: impl FnOnce() -> String,
) -> String {
    if let Some(value) = explicit.map(str::trim).filter(|value| !value.is_empty()) {
        return value.to_string();
    }
    if let Some(path) = file {
        match std::fs::read_to_string(path) {
            Ok(value) if !value.trim().is_empty() => return value.trim().to_string(),
            Ok(_) => event!(
                Level::WARN,
                path = %path.display(),
                "gateway machine-id file is empty; falling back to the container machine id"
            ),
            Err(error) => event!(
                Level::WARN,
                path = %path.display(),
                %error,
                "cannot read the gateway machine-id file; falling back to the container machine id"
            ),
        }
    }
    fallback()
}

impl NodeInfo {
    pub fn new(config: &NodeConfig) -> Self {
        Self {
            machine_id: Arc::new(RwLock::new(resolve_machine_id(
                config.machine_id.as_deref(),
                config.machine_id_file.as_deref().map(Path::new),
                || MachineId::get().to_string(),
            ))),
            identity: Arc::new(RwLock::new(NodeIdentity::from_config(config))),
            version: env!("CARGO_PKG_VERSION"),
            started_at: Arc::new(Mutex::new(None)),
        }
    }

    pub fn machine_id(&self) -> String {
        self.machine_id
            .read()
            .expect("node machine id lock poisoned")
            .clone()
    }

    /// Replace the machine id. Returns true when the value changed.
    fn replace_machine_id(&self, next: String) -> bool {
        let mut machine_id = self
            .machine_id
            .write()
            .expect("node machine id lock poisoned");
        if *machine_id == next {
            return false;
        }
        *machine_id = next;
        true
    }

    /// Apply a reloaded node config. A changed machine id marks the old row
    /// offline and registers the new one; otherwise only the display columns
    /// are refreshed. Returns true when the machine id changed.
    pub async fn reload(&self, config: &NodeConfig, database: &Database) -> anyhow::Result<bool> {
        let next_id = resolve_machine_id(
            config.machine_id.as_deref(),
            config.machine_id_file.as_deref().map(Path::new),
            || MachineId::get().to_string(),
        );
        if next_id == self.machine_id() {
            if self.update_identity(config) {
                self.sync_identity(database).await?;
            }
            return Ok(false);
        }
        // Mark the old machine-id row offline before switching identity; if
        // this fails the in-memory id stays unchanged and the next SIGHUP can
        // retry.
        self.mark_offline(database).await?;
        self.replace_machine_id(next_id);
        self.update_identity(config);
        self.register_online(database).await?;
        Ok(true)
    }

    /// Replace the display identity. Returns true when something changed.
    pub fn update_identity(&self, config: &NodeConfig) -> bool {
        let next = NodeIdentity::from_config(config);
        let mut identity = self.identity.write().expect("node identity lock poisoned");
        if *identity == next {
            return false;
        }
        *identity = next;
        true
    }

    fn identity(&self) -> NodeIdentity {
        self.identity
            .read()
            .expect("node identity lock poisoned")
            .clone()
    }

    pub fn label(&self) -> String {
        let identity = self.identity();
        match (&identity.country, &identity.city) {
            (Some(country), Some(city)) if !country.is_empty() && !city.is_empty() => {
                format!("{country}-{city}")
            }
            _ => identity
                .name
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| self.machine_id()),
        }
    }

    /// HTTP header value: "<country-city>-<hash>" where the hash mixes the
    /// location and the machine id, e.g. "cn-shanghai-1f3c9a...".
    pub fn header_label(&self) -> String {
        let location = self.location_label();
        let hash = fnv1a64(format!("{location}{}", self.machine_id()).as_bytes());
        format!("{location}-{hash:016x}")
    }

    fn location_label(&self) -> String {
        let identity = self.identity();
        let raw = match (&identity.country, &identity.city) {
            (Some(country), Some(city)) if !country.is_empty() && !city.is_empty() => {
                format!("{country}-{city}")
            }
            _ => identity
                .name
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| "node".to_string()),
        };

        let sanitized: String = raw
            .chars()
            .filter(|character| character.is_ascii_alphanumeric() || *character == '-')
            .collect::<String>()
            .to_ascii_lowercase();
        let sanitized = sanitized.trim_matches('-');
        if sanitized.is_empty() {
            "node".to_string()
        } else {
            sanitized.to_string()
        }
    }

    pub async fn register_online(&self, database: &Database) -> anyhow::Result<()> {
        let identity = self.identity();
        let machine_id = self.machine_id();
        let started_at: String = sqlx::query_scalar(
            "INSERT INTO gateways (id, machine_id, name, country, city, address, version, status, last_seen_at, started_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7, 'online', now(), now())
             ON CONFLICT (machine_id) DO UPDATE SET
                 name = EXCLUDED.name,
                 country = EXCLUDED.country,
                 city = EXCLUDED.city,
                 address = EXCLUDED.address,
                 version = EXCLUDED.version,
                 status = 'online',
                 last_seen_at = now(),
                 started_at = now(),
                 stopped_at = NULL
             RETURNING started_at::text",
        )
        .bind(generate_id())
        .bind(&machine_id)
        .bind(identity.name.as_deref())
        .bind(identity.country.as_deref())
        .bind(identity.city.as_deref())
        .bind(identity.address.as_deref())
        .bind(self.version)
        .fetch_one(database.pool())
        .await
        .context("failed to register this gateway in PostgreSQL")?;
        *self
            .started_at
            .lock()
            .expect("node start-time lock poisoned") = Some(started_at);

        event!(
            Level::INFO,
            machine_id = %machine_id,
            node = %self.label(),
            version = self.version,
            "gateway marked online"
        );
        Ok(())
    }

    /// Refresh the display identity in the gateways row after SIGHUP without
    /// touching started_at/status.
    pub async fn sync_identity(&self, database: &Database) -> anyhow::Result<()> {
        let identity = self.identity();
        let machine_id = self.machine_id();
        sqlx::query(
            "UPDATE gateways
                SET name = $2, country = $3, city = $4, address = $5
              WHERE machine_id = $1",
        )
        .bind(&machine_id)
        .bind(identity.name.as_deref())
        .bind(identity.country.as_deref())
        .bind(identity.city.as_deref())
        .bind(identity.address.as_deref())
        .execute(database.pool())
        .await
        .context("failed to sync the gateway identity")?;
        Ok(())
    }

    pub async fn heartbeat(&self, database: &Database) -> anyhow::Result<()> {
        let machine_id = self.machine_id();
        sqlx::query("UPDATE gateways SET last_seen_at = now() WHERE machine_id = $1")
            .bind(&machine_id)
            .execute(database.pool())
            .await
            .context("failed to update the gateway heartbeat")?;
        Ok(())
    }

    pub async fn mark_offline(&self, database: &Database) -> anyhow::Result<()> {
        let machine_id = self.machine_id();
        let started_at = self
            .started_at
            .lock()
            .expect("node start-time lock poisoned")
            .clone();
        let updated = if let Some(started_at) = started_at {
            // A hot-update successor overwrites started_at. In that case this
            // process is draining while the successor is already online, so it
            // must not flip the shared gateway row to offline.
            sqlx::query(
                "UPDATE gateways SET status = 'offline', stopped_at = now(), last_seen_at = now()
                  WHERE machine_id = $1 AND started_at::text = $2",
            )
            .bind(&machine_id)
            .bind(started_at)
            .execute(database.pool())
            .await
            .context("failed to mark the gateway offline")?
            .rows_affected()
        } else {
            sqlx::query(
                "UPDATE gateways SET status = 'offline', stopped_at = now(), last_seen_at = now()
                  WHERE machine_id = $1",
            )
            .bind(&machine_id)
            .execute(database.pool())
            .await
            .context("failed to mark the gateway offline")?
            .rows_affected()
        };

        if updated == 0 {
            event!(
                Level::INFO,
                machine_id = %machine_id,
                "gateway superseded by a newer instance; leaving it online"
            );
        } else {
            event!(Level::INFO, machine_id = %machine_id, "gateway marked offline");
        }
        Ok(())
    }
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;

    let mut hash = OFFSET;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(PRIME);
    }
    hash
}

fn generate_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!("{nanos:016x}{:08x}", std::process::id())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node() -> NodeInfo {
        NodeInfo {
            machine_id: Arc::new(RwLock::new("machine-1".to_string())),
            identity: Arc::new(RwLock::new(NodeIdentity {
                name: Some("edge".to_string()),
                country: Some("CN".to_string()),
                city: Some("Shanghai".to_string()),
                address: None,
            })),
            version: "0.1.0",
            started_at: Arc::new(Mutex::new(None)),
        }
    }

    #[test]
    fn label_prefers_country_city() {
        assert_eq!(node().label(), "CN-Shanghai");
    }

    #[test]
    fn header_label_contains_location_and_hash() {
        let node = node();
        let label = node.header_label();
        assert!(label.starts_with("cn-shanghai-"));
        assert_eq!(label.len(), "cn-shanghai-".len() + 16);
        assert_eq!(label, node.header_label());
    }

    #[test]
    fn header_label_hashes_the_machine_id() {
        let first = node().header_label();
        let other = node();
        assert!(other.replace_machine_id("machine-2".to_string()));
        assert_ne!(first, other.header_label());
    }

    #[test]
    fn machine_id_can_be_replaced_at_runtime() {
        let node = node();
        assert_eq!(node.machine_id(), "machine-1");
        assert!(node.replace_machine_id("machine-2".to_string()));
        assert_eq!(node.machine_id(), "machine-2");
        assert!(!node.replace_machine_id("machine-2".to_string()));
    }

    #[test]
    fn header_label_falls_back_to_node_for_non_ascii_location() {
        let node = node();
        node.update_identity(&NodeConfig {
            country: Some("CN".to_string()),
            city: Some("上海".to_string()),
            ..NodeConfig::default()
        });
        assert!(node.header_label().starts_with("cn-"));
    }

    #[test]
    fn identity_can_be_updated_at_runtime() {
        let node = node();
        assert_eq!(node.label(), "CN-Shanghai");
        assert!(node.update_identity(&NodeConfig {
            country: Some("US".to_string()),
            city: Some("New York".to_string()),
            ..NodeConfig::default()
        }));
        assert_eq!(node.label(), "US-New York");
        assert!(node.header_label().starts_with("us-newyork-"));
        assert!(!node.update_identity(&NodeConfig {
            country: Some("US".to_string()),
            city: Some("New York".to_string()),
            ..NodeConfig::default()
        }));
    }

    #[test]
    fn explicit_machine_id_wins() {
        let resolved = resolve_machine_id(Some("host-machine"), None, || "fallback".to_string());
        assert_eq!(resolved, "host-machine");
    }

    #[test]
    fn machine_id_file_is_trimmed() {
        let path = std::env::temp_dir().join(format!(
            "wg-machine-id-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        std::fs::write(&path, " host-machine\n").unwrap();
        let resolved = resolve_machine_id(None, Some(&path), || "fallback".to_string());
        let _ = std::fs::remove_file(&path);
        assert_eq!(resolved, "host-machine");
    }

    #[test]
    fn missing_machine_id_file_falls_back() {
        let path = std::env::temp_dir().join("wg-machine-id-does-not-exist");
        let resolved = resolve_machine_id(None, Some(&path), || "fallback".to_string());
        assert_eq!(resolved, "fallback");
    }
}
