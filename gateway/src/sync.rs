//! Load websites and certificates from PostgreSQL and track a change watermark.

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::Context;
use bytes::Bytes;
use sha2::{Digest, Sha256};
use tracing::{Level, event};
use url::Url;

use crate::cache::CacheConfig;
use crate::health::HealthCheckConfig;
use crate::state::{
    AppState, Asset, Backend, CertStore, ClientIpMode, ConnectConfig, MatchRules, ProxyHeaders,
    RewriteRule, RewriteRuleConfig, Routing, Site, StaticConfig, UpstreamTlsProfile,
};
use shared::database::Database;

#[derive(Debug, sqlx::FromRow)]
struct WebsiteRow {
    id: String,
    name: Option<String>,
    hosts: Vec<String>,
    /// Per-site revision; asset changes bump websites.updated_at too.
    updated_at: String,
    ports: Vec<i32>,
    backends: String,
    config: String,
}

#[derive(Debug, sqlx::FromRow)]
struct AssetRow {
    website_id: String,
    path: String,
    content: Vec<u8>,
    content_type: String,
    etag: String,
}

#[derive(Debug, serde::Deserialize)]
struct BackendRow {
    url: String,
    #[serde(default)]
    match_path: Option<String>,
    #[serde(default, rename = "match")]
    rules: MatchRules,
    #[serde(default = "default_weight")]
    weight: u32,
    #[serde(default)]
    priority: u32,
}

fn default_weight() -> u32 {
    1
}

#[derive(Debug, serde::Deserialize, Default)]
struct WebsiteConfigRow {
    #[serde(default)]
    headers: Option<HeaderConfigRow>,
    #[serde(default)]
    get_request_ip: ClientIpMode,
    #[serde(default)]
    cache: CacheConfig,
    #[serde(default)]
    health_check: HealthCheckConfig,
    #[serde(default)]
    upstream_tls: Option<SiteUpstreamTlsRow>,
    #[serde(default)]
    connect: Option<ConnectConfig>,
    #[serde(default)]
    error_pages: HashMap<String, String>,
    #[serde(default)]
    r#static: StaticConfig,
    #[serde(default)]
    rewrites: Vec<RewriteRuleConfig>,
    #[serde(default)]
    waf: Option<crate::waf::WafConfig>,
}

#[derive(Debug, serde::Deserialize, Default)]
struct SiteUpstreamTlsRow {
    #[serde(default)]
    ca_file: Option<String>,
    #[serde(default)]
    insecure: Option<bool>,
    #[serde(default)]
    native_roots: Option<bool>,
}

#[derive(Debug, serde::Deserialize, Default)]
struct HeaderConfigRow {
    #[serde(default)]
    set: HashMap<String, String>,
    #[serde(default)]
    remove: Vec<String>,
}

#[derive(Debug, sqlx::FromRow)]
struct CertificateRow {
    id: String,
    hostnames: Vec<String>,
    fullchain: String,
    private_key: String,
}

/// Lightweight fingerprint used to decide whether a full reload is needed.
///
/// Counts catch inserts and deletes; MAX(updated_at) catches updates. Comparing
/// both avoids polling the full configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Watermark {
    websites_count: i64,
    websites_updated: String,
    certificates_count: i64,
    certificates_updated: String,
}

pub async fn current_watermark(database: &Database) -> anyhow::Result<Watermark> {
    let row: (i64, String, i64, String) = sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM websites),
                (SELECT COALESCE(MAX(updated_at)::text, '') FROM websites),
                (SELECT COUNT(*) FROM certificates),
                (SELECT COALESCE(MAX(updated_at)::text, '') FROM certificates)",
    )
    .fetch_one(database.pool())
    .await
    .context("failed to read the configuration watermark")?;

    Ok(Watermark {
        websites_count: row.0,
        websites_updated: row.1,
        certificates_count: row.2,
        certificates_updated: row.3,
    })
}

/// Reload the full configuration and swap it into the running state.
pub async fn sync_once(
    database: &Database,
    state: &AppState,
    config_ports: &[u16],
) -> anyhow::Result<(BTreeSet<u16>, Watermark)> {
    let default_cert = state.current_default_cert();

    let websites = sqlx::query_as::<_, WebsiteRow>(
        "SELECT id, name, hosts,
                updated_at::text AS updated_at,
                ARRAY(SELECT x::int FROM unnest(ports) AS x)::int[] AS ports,
                backends::text AS backends,
                config::text AS config
           FROM websites",
    )
    .fetch_all(database.pool())
    .await
    .context("failed to load websites")?;

    let asset_rows = sqlx::query_as::<_, AssetRow>(
        "SELECT website_id, path, content, content_type, etag FROM website_assets",
    )
    .fetch_all(database.pool())
    .await
    .context("failed to load website assets")?;
    let mut assets_by_site: HashMap<String, HashMap<String, Arc<Asset>>> = HashMap::new();
    for row in asset_rows {
        assets_by_site.entry(row.website_id).or_default().insert(
            row.path,
            Arc::new(Asset {
                content: Bytes::from(row.content),
                content_type: row.content_type,
                etag: row.etag,
            }),
        );
    }

    let mut sites = Vec::new();
    let mut active_site_ids = HashSet::new();
    let mut database_ports = BTreeSet::new();

    for row in websites {
        let specs: Vec<BackendRow> = match serde_json::from_str(&row.backends) {
            Ok(specs) => specs,
            Err(error) => {
                event!(Level::WARN, website = %row.id, %error, "ignoring website with invalid backends");
                continue;
            }
        };

        let config: WebsiteConfigRow = match serde_json::from_str(&row.config) {
            Ok(config) => config,
            Err(error) => {
                event!(Level::WARN, website = %row.id, %error, "invalid website config; using defaults");
                WebsiteConfigRow::default()
            }
        };
        let headers = match config.headers {
            Some(headers) => ProxyHeaders::from_config(headers.set, headers.remove),
            None => ProxyHeaders::defaults(),
        };
        let health_check = match config.health_check.sanitized() {
            Ok(health_check) => health_check,
            Err(error) => {
                event!(
                    Level::WARN,
                    website = %row.id,
                    %error,
                    "invalid health_check config; disabling health checks"
                );
                HealthCheckConfig::default()
            }
        };
        let upstream_tls = config.upstream_tls.map(|value| UpstreamTlsProfile {
            ca_file: value.ca_file.map(PathBuf::from),
            insecure: value.insecure.unwrap_or(false),
            native_roots: value
                .native_roots
                .unwrap_or(state.upstream_tls().native_roots),
        });

        let mut backends = Vec::new();
        for spec in specs {
            match Url::parse(&spec.url) {
                Ok(url) if matches!(url.scheme(), "http" | "https") => {
                    if url.host_str().is_none() {
                        event!(Level::WARN, website = %row.id, url = %spec.url, "ignoring backend without a host");
                        continue;
                    }
                    backends.push(Backend {
                        url,
                        match_path: spec.match_path,
                        rules: spec.rules,
                        weight: spec.weight.max(1),
                        priority: spec.priority,
                    });
                }
                Ok(url) => {
                    event!(
                        Level::WARN,
                        website = %row.id,
                        url = %url,
                        "ignoring backend with an unsupported scheme (expected http or https)"
                    );
                }
                Err(error) => {
                    event!(Level::WARN, website = %row.id, url = %spec.url, %error, "ignoring invalid backend url");
                }
            }
        }

        let mut rewrites = Vec::new();
        for spec in config.rewrites {
            match RewriteRule::parse(spec) {
                Ok(rule) => rewrites.push(rule),
                Err(error) => event!(
                    Level::WARN,
                    website = %row.id,
                    %error,
                    "ignoring invalid rewrite rule"
                ),
            }
        }

        let ports: Vec<u16> = row
            .ports
            .iter()
            .filter_map(|port| u16::try_from(*port).ok())
            .collect();
        database_ports.extend(ports.iter().copied());

        let mut error_pages = HashMap::new();
        for (status, path) in config.error_pages {
            let Ok(code) = status.parse::<u16>() else {
                event!(
                    Level::WARN,
                    website = %row.id,
                    status = %status,
                    "ignoring non-numeric error page status"
                );
                continue;
            };
            if !(400..=599).contains(&code) || !path.starts_with('/') {
                event!(
                    Level::WARN,
                    website = %row.id,
                    status = code,
                    path = %path,
                    "ignoring invalid error page mapping"
                );
                continue;
            }
            error_pages.insert(code, path);
        }

        let mut site = Site::new(
            row.id,
            row.name,
            row.hosts,
            ports,
            backends,
            headers,
            config.get_request_ip,
            config.cache,
            health_check,
            upstream_tls,
            config.connect,
        );
        site.updated_at = row.updated_at;
        site.rewrites = rewrites;
        site.waf = config.waf.and_then(crate::waf::Waf::parse);
        site.error_pages = error_pages;
        site.assets = assets_by_site.remove(&site.id).unwrap_or_default();
        site.static_config = config.r#static.sanitized();
        if let Some(static_dir) = state.static_dir() {
            match mirror_site_assets(static_dir, &site.id, &site.assets) {
                Ok(published) => site.published_dir = published,
                Err(error) => event!(
                    Level::WARN,
                    website = %site.id,
                    error = %format!("{error:#}"),
                    "failed to mirror website assets to disk; keeping the in-memory copy"
                ),
            }
        }
        let site = Arc::new(site);
        active_site_ids.insert(site.id.clone());
        event!(
            Level::DEBUG,
            website = %site.id,
            name = ?site.name,
            hosts = ?site.hosts,
            ports = ?site.ports,
            "loaded website"
        );
        sites.push(site);
    }

    let routing = Arc::new(Routing::build(sites));
    if let Some(static_dir) = state.static_dir() {
        gc_orphan_site_dirs(static_dir, &active_site_ids);
    }

    let certificates = sqlx::query_as::<_, CertificateRow>(
        "SELECT id, hostnames, fullchain, private_key
           FROM certificates
          WHERE fullchain IS NOT NULL
            AND private_key IS NOT NULL
            AND (expires_at IS NULL OR expires_at > now())",
    )
    .fetch_all(database.pool())
    .await
    .context("failed to load certificates")?;

    let mut entries = Vec::new();
    for row in certificates {
        let private_key = match shared::crypto::open(&row.private_key) {
            Ok(private_key) => private_key,
            Err(error) => {
                event!(
                    Level::WARN,
                    certificate = %row.id,
                    error = %format!("{error:#}"),
                    "cannot decrypt the certificate key; ignoring certificate"
                );
                continue;
            }
        };
        match crate::tls::certified_key_from_pem(&row.fullchain, &private_key) {
            Ok(key) => entries.push((row.hostnames, key)),
            Err(error) => {
                event!(Level::WARN, certificate = %row.id, %error, "ignoring unusable certificate");
            }
        }
    }
    let certificates = Arc::new(CertStore::build(entries, default_cert));

    let mut desired_ports: BTreeSet<u16> = config_ports.iter().copied().collect();
    desired_ports.extend(database_ports.iter().copied());

    let host_count = routing.host_count();
    let certificate_host_count = certificates.hostname_count();
    state.apply_config(routing, certificates);

    let watermark = current_watermark(database).await?;

    event!(
        Level::INFO,
        website_hosts = host_count,
        certificate_hosts = certificate_host_count,
        ports = ?desired_ports,
        "gateway configuration synced"
    );

    Ok((desired_ports, watermark))
}

/// One asset that can be represented safely below the mirror root.
struct MirrorAsset<'a> {
    /// Original database path; part of the version digest.
    path: &'a str,
    /// Sanitized path relative to the version directory.
    relative: PathBuf,
    asset: &'a Asset,
}

/// Directory and file modes for everything written below [server].static_dir.
#[cfg(unix)]
const MIRROR_DIR_MODE: u32 = 0o700;
#[cfg(unix)]
const MIRROR_FILE_MODE: u32 = 0o600;

/// Return the mirrorable assets of a site, sorted by database path.
///
/// Paths that could escape the mirror root are skipped with a warning. They are
/// also excluded from the version digest so that a version directory always
/// describes exactly the files that were published.
fn mirrorable_assets(assets: &HashMap<String, Arc<Asset>>) -> Vec<MirrorAsset<'_>> {
    let mut entries = Vec::with_capacity(assets.len());
    for (path, asset) in assets {
        match sanitized_asset_path(path) {
            Some(relative) => entries.push(MirrorAsset {
                path,
                relative,
                asset,
            }),
            None => event!(
                Level::WARN,
                path = %path,
                "skipping asset path that is not safe below the static mirror root"
            ),
        }
    }
    entries.sort_by(|left, right| left.path.cmp(right.path));

    // Distinct database paths can normalize to the same file (for example
    // "/a" and "a"); keep the first match deterministically instead of failing.
    let mut seen = HashSet::with_capacity(entries.len());
    entries.retain(|entry| {
        if seen.insert(entry.relative.clone()) {
            true
        } else {
            event!(
                Level::WARN,
                path = %entry.path,
                target = %entry.relative.display(),
                "skipping asset whose path collides with another asset in the static mirror"
            );
            false
        }
    });
    entries
}

/// Version digest: SHA-256 over the sorted (path, etag) pairs.
///
/// Fields are length-prefixed so that distinct pairs cannot produce the same
/// byte stream (for example "ab" + "c" versus "a" + "bc").
fn asset_version(assets: &[MirrorAsset<'_>]) -> String {
    let mut sorted: Vec<(&str, &str)> = assets
        .iter()
        .map(|entry| (entry.path, entry.asset.etag.as_str()))
        .collect();
    sorted.sort_unstable();

    let mut hasher = Sha256::new();
    for (path, etag) in sorted {
        hash_field(&mut hasher, path.as_bytes());
        hash_field(&mut hasher, etag.as_bytes());
    }
    format!("{:x}", hasher.finalize())
}

fn hash_field(hasher: &mut Sha256, bytes: &[u8]) {
    hasher.update((bytes.len() as u64).to_le_bytes());
    hasher.update(bytes);
}

/// Normalize a database asset path into a relative path below a version dir.
///
/// Leading slash characters are dropped because asset paths are
/// absolute-looking. Anything containing "..", empty segments, backslashes,
/// NUL or a drive-like colon is rejected rather than normalized.
fn sanitized_asset_path(path: &str) -> Option<PathBuf> {
    let relative = path.trim_start_matches('/');
    if relative.is_empty() || relative.contains('\0') || relative.contains('\\') {
        return None;
    }

    let mut sanitized = PathBuf::new();
    for component in relative.split('/') {
        if component.is_empty() || component == "." || component == ".." || component.contains(':')
        {
            return None;
        }
        sanitized.push(component);
    }
    Some(sanitized)
}

/// A website id becomes a single path component; reject anything that is not.
fn sanitized_website_component(website_id: &str) -> Option<&str> {
    if website_id.is_empty()
        || website_id == "."
        || website_id == ".."
        || website_id
            .chars()
            .any(|character| matches!(character, '/' | '\\' | '\0' | ':'))
    {
        return None;
    }
    Some(website_id)
}

/// SHA-256 hex digests are the only directory names the mirror owns.
fn is_version_name(name: &str) -> bool {
    name.len() == 64
        && name
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// Create a directory and any missing parents with mode 0700.
fn create_dir_all_mode(path: &Path) -> io::Result<()> {
    let mut missing = Vec::new();
    let mut current = path;
    while !current.exists() {
        missing.push(current.to_path_buf());
        match current.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => current = parent,
            _ => break,
        }
    }

    for directory in missing.iter().rev() {
        match fs::create_dir(directory) {
            Ok(()) => set_directory_mode(directory)?,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

#[cfg(unix)]
fn set_directory_mode(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    fs::set_permissions(path, fs::Permissions::from_mode(MIRROR_DIR_MODE))
}

#[cfg(not(unix))]
fn set_directory_mode(_path: &Path) -> io::Result<()> {
    Ok(())
}

/// Write one asset file, creating it owner-only so content is never exposed
/// with the process umask before being restricted.
fn write_asset_file(path: &Path, content: &[u8]) -> io::Result<()> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;

        options.mode(MIRROR_FILE_MODE);
    }
    let mut file = options.open(path)?;
    file.write_all(content)?;
    // Flush before the directory rename publishes the version.
    file.sync_all()
}

fn write_assets(directory: &Path, assets: &[MirrorAsset<'_>]) -> anyhow::Result<()> {
    for entry in assets {
        let target = directory.join(&entry.relative);
        if let Some(parent) = target.parent() {
            create_dir_all_mode(parent).with_context(|| {
                format!("failed to create asset directory {}", parent.display())
            })?;
        }
        write_asset_file(&target, &entry.asset.content)
            .with_context(|| format!("failed to write asset {}", target.display()))?;
    }
    Ok(())
}

/// Ensure a path is an existing real directory (not a symlink).
fn ensure_directory(path: &Path) -> anyhow::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_dir() => Ok(()),
        Ok(_) => anyhow::bail!("{} exists and is not a directory", path.display()),
        Err(error) => Err(error).with_context(|| format!("failed to inspect {}", path.display())),
    }
}

/// Report whether a version directory already exists and is a real directory.
fn version_exists(version_dir: &Path) -> anyhow::Result<bool> {
    match fs::symlink_metadata(version_dir) {
        Ok(metadata) if metadata.file_type().is_dir() => Ok(true),
        Ok(_) => anyhow::bail!(
            "{} exists and is not a directory; refusing to publish over it",
            version_dir.display()
        ),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => {
            Err(error).with_context(|| format!("failed to inspect {}", version_dir.display()))
        }
    }
}

/// Assemble a version directory in a sibling temporary directory, then rename
/// it into place. Renaming keeps readers from observing a partial version.
fn publish_version(
    site_dir: &Path,
    version: &str,
    assets: &[MirrorAsset<'_>],
) -> anyhow::Result<()> {
    let version_dir = site_dir.join(version);
    let temporary = site_dir.join(format!(".tmp-{version}-{}", std::process::id()));

    match fs::remove_dir_all(&temporary) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(error)
                .with_context(|| format!("failed to clear stale {}", temporary.display()));
        }
    }

    create_dir_all_mode(&temporary)
        .with_context(|| format!("failed to create {}", temporary.display()))?;
    if let Err(error) = write_assets(&temporary, assets) {
        let _ = fs::remove_dir_all(&temporary);
        return Err(error);
    }

    match fs::rename(&temporary, &version_dir) {
        Ok(()) => Ok(()),
        Err(error) => {
            // Another publisher may have produced the same immutable version
            // while this process was writing; its copy is equivalent.
            if version_dir.is_dir() {
                let _ = fs::remove_dir_all(&temporary);
                Ok(())
            } else {
                let _ = fs::remove_dir_all(&temporary);
                Err(error).with_context(|| {
                    format!(
                        "failed to publish version directory {}",
                        version_dir.display()
                    )
                })
            }
        }
    }
}

/// Atomically point the site current symlink at the version directory.
#[cfg(unix)]
fn switch_current(site_dir: &Path, version: &str) -> anyhow::Result<()> {
    use std::os::unix::fs::symlink;

    let current = site_dir.join("current");
    match fs::symlink_metadata(&current) {
        Ok(metadata) if !metadata.file_type().is_symlink() => {
            anyhow::bail!(
                "{} exists and is not a symlink; refusing to replace it",
                current.display()
            );
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(error).with_context(|| format!("failed to inspect {}", current.display()));
        }
    }

    let temporary = site_dir.join(format!(".tmp-current-{}", std::process::id()));
    match fs::remove_file(&temporary) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(error)
                .with_context(|| format!("failed to remove stale {}", temporary.display()));
        }
    }

    // Relative target: the site directory can be moved as a whole.
    symlink(version, &temporary)
        .with_context(|| format!("failed to create temporary symlink {}", temporary.display()))?;
    if let Err(error) = fs::rename(&temporary, &current) {
        let _ = fs::remove_file(&temporary);
        return Err(error)
            .with_context(|| format!("failed to atomically switch {}", current.display()));
    }
    Ok(())
}

/// Directory symlinks need extra privileges on Windows; the version directory
/// remains the source of truth and Site::published_dir records it.
#[cfg(not(unix))]
fn switch_current(site_dir: &Path, version: &str) -> anyhow::Result<()> {
    event!(
        Level::DEBUG,
        site = %site_dir.display(),
        version = %version,
        "directory symlinks are unsupported on this platform; skipping the current pointer"
    );
    Ok(())
}

/// Remove superseded version directories and stale temporary entries.
///
/// Only names the mirror creates are touched: SHA-256 version directories and
/// .tmp-* scratch paths. The current symlink is left alone because it always
/// points at the version that was just published.
fn gc_site_versions(site_dir: &Path, current_version: &str) {
    let entries = match fs::read_dir(site_dir) {
        Ok(entries) => entries,
        Err(error) => {
            event!(
                Level::WARN,
                site = %site_dir.display(),
                %error,
                "failed to scan the static mirror for garbage collection"
            );
            return;
        }
    };

    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let file_type = match entry.file_type() {
            Ok(file_type) => file_type,
            Err(error) => {
                event!(
                    Level::WARN,
                    path = %entry.path().display(),
                    %error,
                    "failed to inspect a static mirror entry"
                );
                continue;
            }
        };

        let stale = name.starts_with(".tmp-")
            || (!file_type.is_symlink()
                && file_type.is_dir()
                && is_version_name(name)
                && name != current_version);
        if !stale {
            continue;
        }

        let result = if file_type.is_dir() {
            fs::remove_dir_all(entry.path())
        } else {
            fs::remove_file(entry.path())
        };
        if let Err(error) = result {
            event!(
                Level::WARN,
                path = %entry.path().display(),
                %error,
                "failed to remove a stale static mirror entry"
            );
        }
    }
}

/// Publish a site's in-memory assets into root/site_id/version/.
///
/// The version directory is assembled in a sibling temporary directory and
/// renamed into place, then the current symlink is switched atomically and
/// superseded versions are garbage collected. Returns the published version
/// directory, or None when the website id cannot be used as a path component.
/// Remove mirror directories for websites that no longer exist.
fn gc_orphan_site_dirs(root: &Path, active: &HashSet<String>) {
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) => {
            event!(
                Level::WARN,
                root = %root.display(),
                %error,
                "failed to scan the static mirror root for orphaned sites"
            );
            return;
        }
    };

    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if active.contains(name) {
            continue;
        }
        let file_type = match entry.file_type() {
            Ok(file_type) => file_type,
            Err(error) => {
                event!(
                    Level::WARN,
                    path = %entry.path().display(),
                    %error,
                    "failed to inspect an orphaned static mirror entry"
                );
                continue;
            }
        };
        if !file_type.is_dir() {
            continue;
        }
        if let Err(error) = fs::remove_dir_all(entry.path()) {
            event!(
                Level::WARN,
                path = %entry.path().display(),
                %error,
                "failed to remove an orphaned static mirror site"
            );
        } else {
            event!(
                Level::INFO,
                website = %name,
                "removed the static mirror of a deleted website"
            );
        }
    }
}

fn mirror_site_assets(
    root: &Path,
    website_id: &str,
    assets: &HashMap<String, Arc<Asset>>,
) -> anyhow::Result<Option<PathBuf>> {
    let Some(website_component) = sanitized_website_component(website_id) else {
        event!(
            Level::WARN,
            website = %website_id,
            "cannot mirror website assets: the website id is not a safe path component"
        );
        return Ok(None);
    };

    let mirrored = mirrorable_assets(assets);
    let version = asset_version(&mirrored);
    let site_dir = root.join(website_component);
    create_dir_all_mode(&site_dir)
        .with_context(|| format!("failed to create {}", site_dir.display()))?;
    ensure_directory(&site_dir)?;

    let version_dir = site_dir.join(&version);
    if !version_exists(&version_dir)? {
        publish_version(&site_dir, &version, &mirrored)?;
    }

    switch_current(&site_dir, &version)?;
    gc_site_versions(&site_dir, &version);

    Ok(Some(version_dir))
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    fn asset(content: &'static [u8], etag: &str) -> Arc<Asset> {
        Arc::new(Asset {
            content: Bytes::from_static(content),
            content_type: "application/octet-stream".to_string(),
            etag: etag.to_string(),
        })
    }

    fn asset_map(entries: &[(&str, &'static [u8], &str)]) -> HashMap<String, Arc<Asset>> {
        entries
            .iter()
            .map(|(path, content, etag)| ((*path).to_string(), asset(content, etag)))
            .collect()
    }

    /// Scratch directory removed when the test ends (success or panic).
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system clock is before the UNIX epoch")
                .as_nanos();
            Self(std::env::temp_dir().join(format!(
                "webgateway-mirror-{label}-{}-{nanos}-{}",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::Relaxed)
            )))
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn version_hashes_sorted_path_etag_pairs() {
        let first = asset_map(&[
            ("/index.html", b"<html/>", "\"a\""),
            ("/app.css", b"body{}", "\"b\""),
        ]);
        let reordered = asset_map(&[
            ("/app.css", b"body{}", "\"b\""),
            ("/index.html", b"<html/>", "\"a\""),
        ]);
        assert_eq!(
            asset_version(&mirrorable_assets(&first)),
            "4f33e35ea21231af770413024f1154c7a35db44a5e2b9339952aa75f00557e39"
        );
        assert_eq!(
            asset_version(&mirrorable_assets(&first)),
            asset_version(&mirrorable_assets(&reordered))
        );

        let changed = asset_map(&[
            ("/index.html", b"<html/>", "\"c\""),
            ("/app.css", b"body{}", "\"b\""),
        ]);
        assert_ne!(
            asset_version(&mirrorable_assets(&first)),
            asset_version(&mirrorable_assets(&changed))
        );

        let empty: HashMap<String, Arc<Asset>> = HashMap::new();
        assert_eq!(
            asset_version(&mirrorable_assets(&empty)),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    #[test]
    fn version_ignores_assets_outside_the_mirror_root() {
        let with_unsafe = asset_map(&[
            ("/ok.txt", b"ok", "\"a\""),
            ("../escape.txt", b"nope", "\"b\""),
        ]);
        let safe = asset_map(&[("/ok.txt", b"ok", "\"a\"")]);

        assert_eq!(mirrorable_assets(&with_unsafe).len(), 1);
        assert_eq!(
            asset_version(&mirrorable_assets(&with_unsafe)),
            asset_version(&mirrorable_assets(&safe))
        );
    }

    #[test]
    fn sanitizes_asset_paths() {
        assert_eq!(
            sanitized_asset_path("/index.html"),
            Some(PathBuf::from("index.html"))
        );
        assert_eq!(
            sanitized_asset_path("assets/app.js"),
            Some(PathBuf::from("assets/app.js"))
        );
        assert_eq!(
            sanitized_asset_path("//assets/app.js"),
            Some(PathBuf::from("assets/app.js"))
        );

        for unsafe_path in [
            "",
            "/",
            "..",
            "../secret",
            "/a/../b",
            "a/./b",
            "a//b",
            "a\\b",
            "a\0b",
            "C:/windows",
            "/a:b",
        ] {
            assert_eq!(
                sanitized_asset_path(unsafe_path),
                None,
                "expected {unsafe_path:?} to be rejected"
            );
        }
    }

    #[test]
    fn sanitizes_website_ids() {
        assert_eq!(sanitized_website_component("site-1"), Some("site-1"));
        for unsafe_id in ["", ".", "..", "../site", "a/b", "a\\b", "a:b", "a\0b"] {
            assert_eq!(
                sanitized_website_component(unsafe_id),
                None,
                "expected {unsafe_id:?} to be rejected"
            );
        }
    }

    #[test]
    fn mirrors_assets_into_a_versioned_layout_and_garbage_collects() {
        let temp = TempDir::new("layout");
        let root = temp.path();
        let assets = asset_map(&[
            ("/index.html", b"<html/>", "\"v1\""),
            ("/assets/app.js", b"console.log(1)", "\"v2\""),
            ("../escape.txt", b"nope", "\"v3\""),
        ]);

        let published = mirror_site_assets(root, "site-1", &assets)
            .expect("the mirror should succeed")
            .expect("the website id is safe");
        let version = asset_version(&mirrorable_assets(&assets));
        assert_eq!(published, root.join("site-1").join(&version));

        assert_eq!(fs::read(published.join("index.html")).unwrap(), b"<html/>");
        assert_eq!(
            fs::read(published.join("assets/app.js")).unwrap(),
            b"console.log(1)"
        );
        assert!(!published.join("escape.txt").exists());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            assert_eq!(
                fs::read_link(root.join("site-1/current")).unwrap(),
                PathBuf::from(&version)
            );
            let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&published), 0o700);
            assert_eq!(mode(&published.join("assets")), 0o700);
            assert_eq!(mode(&published.join("index.html")), 0o600);
            assert_eq!(mode(&published.join("assets/app.js")), 0o600);
        }

        // Re-syncing the same content is a no-op and keeps the same version.
        let published_again = mirror_site_assets(root, "site-1", &assets)
            .unwrap()
            .unwrap();
        assert_eq!(published_again, published);

        // A changed asset set publishes a new version; GC removes the old
        // version directory and stale temporary directories.
        fs::create_dir_all(root.join("site-1").join("b".repeat(64))).unwrap();
        fs::create_dir_all(root.join("site-1/.tmp-stale-1")).unwrap();
        let updated = asset_map(&[("/index.html", b"<html>v2</html>", "\"v2\"")]);
        let second = mirror_site_assets(root, "site-1", &updated)
            .unwrap()
            .unwrap();

        assert_ne!(second, published);
        assert!(!published.exists());
        assert!(!root.join("site-1").join("b".repeat(64)).exists());
        assert!(!root.join("site-1/.tmp-stale-1").exists());
        assert_eq!(
            fs::read(second.join("index.html")).unwrap(),
            b"<html>v2</html>"
        );

        #[cfg(unix)]
        {
            assert_eq!(
                fs::read_link(root.join("site-1/current")).unwrap(),
                PathBuf::from(asset_version(&mirrorable_assets(&updated)))
            );
        }
    }

    #[test]
    fn keeps_an_existing_version_directory_untouched() {
        let temp = TempDir::new("existing");
        let assets = asset_map(&[("/index.html", b"one", "\"a\"")]);

        let published = mirror_site_assets(temp.path(), "site-1", &assets)
            .unwrap()
            .unwrap();
        fs::write(published.join("index.html"), b"tampered").unwrap();

        let again = mirror_site_assets(temp.path(), "site-1", &assets)
            .unwrap()
            .unwrap();
        assert_eq!(again, published);
        assert_eq!(fs::read(again.join("index.html")).unwrap(), b"tampered");
    }

    #[test]
    fn refuses_unsafe_website_ids() {
        let temp = TempDir::new("unsafe-id");
        let assets = asset_map(&[("/index.html", b"x", "\"a\"")]);

        assert_eq!(
            mirror_site_assets(temp.path(), "../escape", &assets).unwrap(),
            None
        );
        assert!(!temp.path().join("escape").exists());
    }
}
