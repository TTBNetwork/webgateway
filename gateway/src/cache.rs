//! In-memory HTTP cache for cacheable GET responses.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::Context;
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use bytes::Bytes;
use http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::metrics;

const PERSIST_VERSION: u32 = 1;

#[derive(Debug, Clone, serde::Deserialize)]
pub struct CacheConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_ttl", rename = "ttl")]
    pub ttl_secs: u64,
    #[serde(default)]
    pub content_types: Vec<String>,
    #[serde(default = "default_max_entry")]
    pub max_entry_size: u64,
    /// How long an expired entry may still be served while a background
    /// revalidation runs. Zero disables stale-while-revalidate.
    #[serde(default, rename = "stale_while_revalidate")]
    pub stale_while_revalidate_secs: u64,
}

impl Default for CacheConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            ttl_secs: default_ttl(),
            content_types: Vec::new(),
            max_entry_size: default_max_entry(),
            stale_while_revalidate_secs: 0,
        }
    }
}

impl CacheConfig {
    /// Empty list means every content type is cacheable.
    pub fn allows_content_type(&self, content_type: Option<&str>) -> bool {
        if self.content_types.is_empty() {
            return true;
        }
        let Some(content_type) = content_type else {
            return false;
        };
        let content_type = content_type
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();

        self.content_types.iter().any(|allowed| {
            let allowed = allowed.trim().to_ascii_lowercase();
            if allowed.ends_with('/') {
                content_type.starts_with(&allowed)
            } else {
                content_type == allowed
            }
        })
    }
}

fn default_ttl() -> u64 {
    60
}

fn default_max_entry() -> u64 {
    1024 * 1024
}

#[derive(Debug, Clone)]
pub struct CachedResponse {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Bytes,
    pub etag: Option<String>,
}

/// A cache hit plus whether it is past its fresh TTL but inside the configured
/// stale-while-revalidate window.
#[derive(Debug, Clone)]
pub struct CacheLookup {
    pub response: CachedResponse,
    pub stale: bool,
}

#[derive(Serialize, Deserialize)]
struct PersistedCache {
    version: u32,
    entries: Vec<PersistedEntry>,
}

#[derive(Clone, Serialize, Deserialize)]
struct PersistedEntry {
    key: String,
    status: u16,
    /// Header name plus base64-encoded value bytes.
    headers: Vec<(String, String)>,
    /// Base64-encoded body.
    body: String,
    etag: Option<String>,
    stored_unix: u64,
    expires_unix: u64,
    stale_expires_unix: u64,
    /// Vary header name plus base64-encoded request header values.
    vary: Vec<(String, Vec<String>)>,
}

/// Header values covered by a response's `Vary` list.
#[derive(Debug, Clone, PartialEq, Eq)]
struct VaryKey(Vec<(HeaderName, Vec<HeaderValue>)>);

impl VaryKey {
    /// None when the response must not be cached (`Vary: *`).
    fn from_response(response_headers: &HeaderMap, request_headers: &HeaderMap) -> Option<Self> {
        let mut names = Vec::new();
        for value in response_headers.get_all(header::VARY) {
            let Ok(value) = value.to_str() else {
                continue;
            };
            for name in value.split(',') {
                let name = name.trim();
                if name.is_empty() {
                    continue;
                }
                if name == "*" {
                    return None;
                }
                if let Ok(name) = HeaderName::from_bytes(name.to_ascii_lowercase().as_bytes())
                    && !names.contains(&name)
                {
                    names.push(name);
                }
            }
        }

        let mut fields = Vec::with_capacity(names.len());
        for name in names {
            let values: Vec<HeaderValue> = request_headers.get_all(&name).iter().cloned().collect();
            fields.push((name, values));
        }
        Some(Self(fields))
    }

    fn matches(&self, request_headers: &HeaderMap) -> bool {
        self.0.iter().all(|(name, expected)| {
            let actual: Vec<HeaderValue> = request_headers.get_all(name).iter().cloned().collect();
            &actual == expected
        })
    }
}

struct Entry {
    response: CachedResponse,
    stored: Instant,
    expires: Instant,
    stale_expires: Instant,
    size: u64,
    vary: VaryKey,
    token: u64,
}

struct Inner {
    entries: HashMap<String, Vec<Entry>>,
    order: VecDeque<(String, u64)>,
    size: u64,
    next_token: u64,
}

/// Per-instance bookkeeping for the shared invalidation tombstones.
#[derive(Default)]
struct InvalidationState {
    /// Newest tombstone timestamp already observed (or published) per host.
    seen: HashMap<String, u64>,
    /// Logical clock guaranteeing strictly increasing publish timestamps.
    clock: u64,
}

pub struct Cache {
    inner: RwLock<Inner>,
    /// Reloadable at runtime via SIGHUP (U-20).
    max_size: AtomicU64,
    /// Optional shared on-disk L2 cache (U-23).
    l2: RwLock<Option<Arc<L2Cache>>>,
    /// Last tombstone timestamp seen per host, used by the poller.
    invalidations: Mutex<InvalidationState>,
}

impl Cache {
    pub fn new(max_size: u64) -> Self {
        Self {
            inner: RwLock::new(Inner {
                entries: HashMap::new(),
                order: VecDeque::new(),
                size: 0,
                next_token: 0,
            }),
            max_size: AtomicU64::new(max_size),
            l2: RwLock::new(None),
            invalidations: Mutex::new(InvalidationState::default()),
        }
    }

    /// The shared L2 cache, if enabled. The read lock is released before the
    /// caller does any filesystem work.
    fn l2(&self) -> Option<Arc<L2Cache>> {
        self.l2.read().expect("cache L2 lock poisoned").clone()
    }

    /// Enable the shared on-disk L2 cache. The directory can be on a shared
    /// volume so multiple gateway instances see each other's entries.
    ///
    /// `max_bytes` caps the total size of the L2 files; zero means unlimited.
    pub fn enable_l2(&self, root: PathBuf, max_bytes: u64) -> anyhow::Result<()> {
        fs::create_dir_all(&root)
            .with_context(|| format!("failed to create the L2 cache root {}", root.display()))?;
        let invalidations = root.join(INVALIDATIONS_DIR);
        fs::create_dir_all(&invalidations).with_context(|| {
            format!(
                "failed to create the L2 invalidation directory {}",
                invalidations.display()
            )
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).with_context(|| {
                format!("failed to restrict the L2 cache root {}", root.display())
            })?;
            fs::set_permissions(&invalidations, fs::Permissions::from_mode(0o700)).with_context(
                || {
                    format!(
                        "failed to restrict the L2 invalidation directory {}",
                        invalidations.display()
                    )
                },
            )?;
        }
        *self.l2.write().expect("cache L2 lock poisoned") = Some(Arc::new(L2Cache {
            root,
            max_bytes: AtomicU64::new(max_bytes),
        }));
        Ok(())
    }

    /// Update the L2 capacity limit (SIGHUP reload). The cap is enforced by the
    /// next L2 store, so this does not touch the filesystem here.
    pub fn set_l2_max_bytes(&self, max_bytes: u64) {
        if let Some(l2) = self.l2() {
            l2.max_bytes.store(max_bytes, Ordering::Relaxed);
        }
    }

    /// Replace the capacity at runtime and evict LRU entries immediately.
    pub fn set_max_size(&self, max_size: u64) {
        self.max_size.store(max_size, Ordering::Relaxed);
        let mut guard = self.inner.write().expect("cache lock poisoned");
        let inner = &mut *guard;
        while inner.size > max_size {
            let Some((old_key, token)) = inner.order.pop_front() else {
                break;
            };
            let mut remove_key = false;
            if let Some(variants) = inner.entries.get_mut(&old_key) {
                if let Some(position) = variants.iter().position(|entry| entry.token == token) {
                    let removed = variants.remove(position);
                    inner.size = inner.size.saturating_sub(removed.size);
                    metrics::cache_eviction();
                }
                remove_key = variants.is_empty();
            }
            if remove_key {
                inner.entries.remove(&old_key);
            }
        }
    }

    pub fn get(&self, key: &str, request_headers: &HeaderMap) -> Option<CacheLookup> {
        self.get_at(key, request_headers, Instant::now())
    }

    pub fn get_at(
        &self,
        key: &str,
        request_headers: &HeaderMap,
        now: Instant,
    ) -> Option<CacheLookup> {
        if let Some(lookup) = self.get_at_l1(key, request_headers, now) {
            return Some(lookup);
        }
        if self.load_l2(key, request_headers) {
            metrics::cache_l2_hit();
            return self.get_at_l1(key, request_headers, now);
        }
        None
    }

    fn get_at_l1(
        &self,
        key: &str,
        request_headers: &HeaderMap,
        now: Instant,
    ) -> Option<CacheLookup> {
        let mut guard = self.inner.write().expect("cache lock poisoned");
        let inner = &mut *guard;
        let mut expired = 0u64;
        let mut expired_bytes = 0u64;
        let mut empty = false;
        let mut hit = None;
        {
            let Some(variants) = inner.entries.get_mut(key) else {
                metrics::cache_miss();
                return None;
            };
            // Keep entries inside the stale-while-revalidate window; drop them
            // once even the stale window has passed.
            variants.retain(|entry| {
                if entry.stale_expires <= now {
                    expired += 1;
                    expired_bytes = expired_bytes.saturating_add(entry.size);
                    false
                } else {
                    true
                }
            });
            if variants.is_empty() {
                empty = true;
            } else if let Some(entry) = variants
                .iter()
                .find(|entry| entry.vary.matches(request_headers))
            {
                hit = Some((
                    entry.response.clone(),
                    entry.stored,
                    entry.token,
                    entry.expires <= now,
                ));
            }
        }

        if expired > 0 {
            inner.size = inner.size.saturating_sub(expired_bytes);
            let live: std::collections::HashSet<u64> = inner
                .entries
                .values()
                .flat_map(|variants| variants.iter().map(|entry| entry.token))
                .collect();
            inner.order.retain(|(_, token)| live.contains(token));
            for _ in 0..expired {
                metrics::cache_expired();
            }
        }
        if empty {
            inner.entries.remove(key);
            metrics::cache_miss();
            return None;
        }
        let Some((response, stored, token, stale)) = hit else {
            metrics::cache_miss();
            return None;
        };
        if stale {
            metrics::cache_stale_hit();
        } else {
            metrics::cache_hit();
        }

        if let Some(position) = inner.order.iter().position(|(_, item)| *item == token) {
            inner.order.remove(position);
        }
        inner.order.push_back((key.to_string(), token));

        let age = now.saturating_duration_since(stored).as_secs();
        let mut response = response;
        if let Ok(value) = HeaderValue::from_str(&age.to_string()) {
            response.headers.insert(header::AGE, value);
        }
        Some(CacheLookup { response, stale })
    }

    pub fn insert(
        &self,
        key: String,
        response: CachedResponse,
        ttl: Duration,
        stale_for: Duration,
        request_headers: &HeaderMap,
    ) {
        let size = response.body.len() as u64;
        if ttl.is_zero() || size > self.max_size.load(Ordering::Relaxed) {
            metrics::cache_rejected();
            return;
        }
        let Some(vary) = VaryKey::from_response(&response.headers, request_headers) else {
            metrics::cache_rejected();
            return;
        };

        let now = Instant::now();
        let mut guard = self.inner.write().expect("cache lock poisoned");
        let inner = &mut *guard;

        // Replace the entry for this variant when it already exists.
        let mut empty_key = false;
        if let Some(variants) = inner.entries.get_mut(&key) {
            if let Some(position) = variants.iter().position(|entry| entry.vary == vary) {
                let previous = variants.remove(position);
                inner.size = inner.size.saturating_sub(previous.size);
                if let Some(order_position) = inner
                    .order
                    .iter()
                    .position(|(_, item)| *item == previous.token)
                {
                    inner.order.remove(order_position);
                }
            }
            empty_key = variants.is_empty();
        }
        if empty_key {
            inner.entries.remove(&key);
        }

        while inner.size.saturating_add(size) > self.max_size.load(Ordering::Relaxed) {
            let Some((old_key, token)) = inner.order.pop_front() else {
                break;
            };
            let mut remove_key = false;
            if let Some(variants) = inner.entries.get_mut(&old_key) {
                if let Some(position) = variants.iter().position(|entry| entry.token == token) {
                    let removed = variants.remove(position);
                    inner.size = inner.size.saturating_sub(removed.size);
                    metrics::cache_eviction();
                }
                remove_key = variants.is_empty();
            }
            if remove_key {
                inner.entries.remove(&old_key);
            }
        }

        let token = inner.next_token;
        inner.next_token = inner.next_token.wrapping_add(1);
        inner.size = inner.size.saturating_add(size);
        inner.order.push_back((key.clone(), token));
        inner.entries.entry(key.clone()).or_default().push(Entry {
            response,
            stored: now,
            expires: now + ttl,
            stale_expires: now + ttl + stale_for,
            size,
            vary,
            token,
        });
        drop(guard);
        metrics::cache_store();
        self.store_l2(&key);
    }

    /// Drop the whole cache. Configuration reloads use [Cache::remove_hosts]
    /// instead; this remains for a full reset.
    #[allow(dead_code)]
    pub fn clear(&self) {
        let mut guard = self.inner.write().expect("cache lock poisoned");
        let inner = &mut *guard;
        inner.entries.clear();
        inner.order.clear();
        inner.size = 0;
        drop(guard);
        metrics::cache_clear();
        if let Some(l2) = self.l2() {
            l2.clear();
        }
    }

    /// Drop every cached response whose key host belongs to `hosts`.
    ///
    /// Cache keys are `"lowercased-host|path?query"` (see
    /// `proxy::cache_key_for`). Only the optional port is stripped from the
    /// key host; a bracketed IPv6 literal keeps its colons and loses only the
    /// brackets, so `[::1]:8080` matches the host `::1`.
    ///
    /// Exact hosts match case-insensitively and ignore a trailing dot. A
    /// wildcard target such as `*.example.com` removes every cached host below
    /// that suffix; this may over-invalidate an exact host owned by another
    /// site, but avoids leaving stale wildcard-site entries behind.
    pub fn remove_hosts(&self, hosts: &HashSet<String>) {
        if hosts.is_empty() {
            return;
        }
        let normalized = normalized_hosts(hosts);
        if normalized.is_empty() {
            return;
        }
        let (targets, wildcard_suffixes) = host_selector(&normalized);

        self.invalidate_local(&targets, &wildcard_suffixes);
        if let Some(l2) = self.l2() {
            l2.remove_hosts(&normalized);
        }
        self.publish_invalidations(&normalized);
    }

    /// Drop matching L1 entries without publishing shared tombstones. Remote
    /// invalidation and local [`Cache::remove_hosts`] both use this helper.
    fn invalidate_local(&self, targets: &HashSet<String>, wildcard_suffixes: &[String]) {
        let mut guard = self.inner.write().expect("cache lock poisoned");
        let inner = &mut *guard;

        let mut removed_keys = HashSet::new();
        let mut removed_entries = 0u64;
        for (key, variants) in &inner.entries {
            let host = cache_key_host(key)
                .trim_end_matches('.')
                .to_ascii_lowercase();
            if targets.contains(&host)
                || wildcard_suffixes
                    .iter()
                    .any(|suffix| host.ends_with(suffix))
            {
                removed_keys.insert(key.clone());
                removed_entries = removed_entries.saturating_add(variants.len() as u64);
            }
        }
        if !removed_keys.is_empty() {
            for key in &removed_keys {
                if let Some(variants) = inner.entries.remove(key) {
                    for entry in variants {
                        inner.size = inner.size.saturating_sub(entry.size);
                    }
                }
            }
            inner
                .order
                .retain(|(key, _)| !removed_keys.contains(key.as_str()));
            for _ in 0..removed_entries {
                metrics::cache_eviction();
            }
        }
    }

    /// Publish one tombstone per normalized host so other instances sharing the
    /// same L2 root can drop their L1 copies. Never called for remote
    /// tombstones, which keeps instances from re-publishing each other's work.
    fn publish_invalidations(&self, hosts: &HashSet<String>) {
        let Some(l2) = self.l2() else {
            return;
        };
        let mut hosts: Vec<&String> = hosts.iter().collect();
        hosts.sort();

        let mut published = Vec::with_capacity(hosts.len());
        {
            let mut state = self
                .invalidations
                .lock()
                .expect("cache invalidation lock poisoned");
            for host in hosts {
                let at = unix_now_nanos().max(state.clock.saturating_add(1));
                state.clock = at;
                state.seen.insert(host.clone(), at);
                published.push((host.clone(), at));
            }
        }

        for (host, at) in published {
            if let Err(error) = l2.publish_invalidation(&host, at) {
                event_l2_error(&error, "invalidation publish");
            }
        }
    }

    /// Apply tombstones published by other gateway instances sharing the L2
    /// root. Returns the number of newly applied host invalidations.
    pub fn poll_shared_invalidations(&self) -> anyhow::Result<usize> {
        let Some(l2) = self.l2() else {
            return Ok(0);
        };
        let tombstones = l2.read_invalidations()?;
        if tombstones.is_empty() {
            return Ok(0);
        }

        let mut apply = Vec::new();
        {
            let mut state = self
                .invalidations
                .lock()
                .expect("cache invalidation lock poisoned");
            for (host, at) in tombstones {
                let seen = state.seen.get(&host).copied().unwrap_or(0);
                if at > seen {
                    state.seen.insert(host.clone(), at);
                    apply.push(host);
                }
            }
        }
        if apply.is_empty() {
            return Ok(0);
        }

        let hosts: HashSet<String> = apply.iter().cloned().collect();
        let (targets, wildcard_suffixes) = host_selector(&hosts);
        // Local-only invalidation: applying a remote tombstone must not
        // publish a new one.
        self.invalidate_local(&targets, &wildcard_suffixes);
        l2.remove_hosts(&hosts);
        for _ in 0..apply.len() {
            metrics::cache_l2_remote_invalidation();
        }
        Ok(apply.len())
    }

    fn snapshot_key(&self, key: &str) -> Vec<PersistedEntry> {
        let inner = self.inner.read().expect("cache lock poisoned");
        let now = Instant::now();
        let now_unix = unix_now();
        inner
            .entries
            .get(key)
            .map(|variants| {
                variants
                    .iter()
                    .map(|entry| persisted_entry(key, entry, now, now_unix))
                    .collect()
            })
            .unwrap_or_default()
    }

    fn store_l2(&self, key: &str) {
        let Some(l2) = self.l2() else {
            return;
        };
        let entries = self.snapshot_key(key);
        if entries.is_empty() {
            return;
        }
        let count = entries.len() as u64;
        if let Err(error) = l2.store(key, &entries) {
            event_l2_error(&error, "store");
            return;
        }
        metrics::cache_l2_store(count);
    }

    fn load_l2(&self, key: &str, _request_headers: &HeaderMap) -> bool {
        let Some(l2) = self.l2() else {
            return false;
        };
        let entries = match l2.load(key) {
            Ok(entries) => entries,
            Err(error) => {
                event_l2_error(&error, "load");
                return false;
            }
        };
        if entries.is_empty() {
            return false;
        }
        // Restoring inserts every variant; get_at_l1 then applies Vary and
        // freshness for the incoming request.
        self.restore(PersistedCache {
            version: PERSIST_VERSION,
            entries,
        }) > 0
    }

    /// Occupancy snapshot used by the metrics endpoint.
    pub fn stats(&self) -> CacheStats {
        let inner = self.inner.read().expect("cache lock poisoned");
        CacheStats {
            entries: inner.entries.values().map(Vec::len).sum(),
            bytes: inner.size,
            max_bytes: self.max_size.load(Ordering::Relaxed),
        }
    }

    /// Write the live cache to a JSON file (body and header values are
    /// base64-encoded). Returns the number of entries written.
    pub fn save_to_path(&self, path: &Path) -> anyhow::Result<usize> {
        let snapshot = self.snapshot();
        let count = snapshot.entries.len();
        let data = serde_json::to_vec(&snapshot).context("failed to serialize the cache")?;
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent).context("failed to create the cache directory")?;
        }
        let temporary = path.with_extension("tmp");
        fs::write(&temporary, data).context("failed to write the cache snapshot")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&temporary, fs::Permissions::from_mode(0o600))
                .context("failed to restrict cache snapshot permissions")?;
        }
        #[cfg(windows)]
        {
            let _ = fs::remove_file(path);
        }
        fs::rename(&temporary, path).context("failed to replace the cache snapshot")?;
        Ok(count)
    }

    /// Load a snapshot written by save_to_path. Missing files are treated as
    /// an empty cache; entries past the stale window are discarded.
    pub fn load_from_path(&self, path: &Path) -> anyhow::Result<usize> {
        let data = match fs::read(path) {
            Ok(data) => data,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
            Err(error) => return Err(error).context("failed to read the cache snapshot"),
        };
        let persisted: PersistedCache =
            serde_json::from_slice(&data).context("failed to parse the cache snapshot")?;
        if persisted.version != PERSIST_VERSION {
            anyhow::bail!(
                "unsupported cache snapshot version {} (expected {})",
                persisted.version,
                PERSIST_VERSION
            );
        }
        Ok(self.restore(persisted))
    }

    fn snapshot(&self) -> PersistedCache {
        let inner = self.inner.read().expect("cache lock poisoned");
        let now = Instant::now();
        let now_unix = unix_now();
        let mut entries = Vec::new();
        for (key, token) in &inner.order {
            let Some(entry) = inner
                .entries
                .get(key)
                .and_then(|variants| variants.iter().find(|entry| entry.token == *token))
            else {
                continue;
            };
            let stored_unix = now_unix.saturating_sub(now.duration_since(entry.stored).as_secs());
            let fresh_for = entry.expires.duration_since(entry.stored).as_secs();
            let stale_for = entry.stale_expires.duration_since(entry.stored).as_secs();
            entries.push(PersistedEntry {
                key: key.clone(),
                status: entry.response.status.as_u16(),
                headers: entry
                    .response
                    .headers
                    .iter()
                    .map(|(name, value)| {
                        (name.as_str().to_string(), BASE64.encode(value.as_bytes()))
                    })
                    .collect(),
                body: BASE64.encode(&entry.response.body),
                etag: entry.response.etag.clone(),
                stored_unix,
                expires_unix: stored_unix.saturating_add(fresh_for),
                stale_expires_unix: stored_unix.saturating_add(stale_for),
                vary: entry
                    .vary
                    .0
                    .iter()
                    .map(|(name, values)| {
                        (
                            name.as_str().to_string(),
                            values
                                .iter()
                                .map(|value| BASE64.encode(value.as_bytes()))
                                .collect(),
                        )
                    })
                    .collect(),
            });
        }
        PersistedCache {
            version: PERSIST_VERSION,
            entries,
        }
    }

    fn restore(&self, persisted: PersistedCache) -> usize {
        let now = Instant::now();
        let now_unix = unix_now();
        let mut guard = self.inner.write().expect("cache lock poisoned");
        let inner = &mut *guard;
        let mut restored = 0usize;

        for entry in persisted.entries {
            let stale_left = entry.stale_expires_unix.saturating_sub(now_unix);
            if stale_left == 0 {
                continue;
            }
            let Some(response) = decode_response(&entry) else {
                continue;
            };
            let Some(vary) = decode_vary(&entry) else {
                continue;
            };
            let size = response.body.len() as u64;
            if size > self.max_size.load(Ordering::Relaxed) {
                metrics::cache_rejected();
                continue;
            }

            while inner.size.saturating_add(size) > self.max_size.load(Ordering::Relaxed) {
                let Some((old_key, token)) = inner.order.pop_front() else {
                    break;
                };
                let mut remove_key = false;
                if let Some(variants) = inner.entries.get_mut(&old_key) {
                    if let Some(position) = variants.iter().position(|entry| entry.token == token) {
                        let removed = variants.remove(position);
                        inner.size = inner.size.saturating_sub(removed.size);
                        metrics::cache_eviction();
                    }
                    remove_key = variants.is_empty();
                }
                if remove_key {
                    inner.entries.remove(&old_key);
                }
            }

            let age = now_unix.saturating_sub(entry.stored_unix);
            let stored = now.checked_sub(Duration::from_secs(age)).unwrap_or(now);
            let fresh_left = entry.expires_unix.saturating_sub(now_unix);
            let token = inner.next_token;
            inner.next_token = inner.next_token.wrapping_add(1);
            inner.size = inner.size.saturating_add(size);
            inner.order.push_back((entry.key.clone(), token));
            inner.entries.entry(entry.key).or_default().push(Entry {
                response,
                stored,
                expires: now + Duration::from_secs(fresh_left),
                stale_expires: now + Duration::from_secs(stale_left),
                size,
                vary,
                token,
            });
            restored += 1;
        }
        restored
    }
}

fn persisted_entry(key: &str, entry: &Entry, now: Instant, now_unix: u64) -> PersistedEntry {
    let stored_unix = now_unix.saturating_sub(now.duration_since(entry.stored).as_secs());
    let fresh_for = entry.expires.duration_since(entry.stored).as_secs();
    let stale_for = entry.stale_expires.duration_since(entry.stored).as_secs();
    PersistedEntry {
        key: key.to_string(),
        status: entry.response.status.as_u16(),
        headers: entry
            .response
            .headers
            .iter()
            .map(|(name, value)| (name.as_str().to_string(), BASE64.encode(value.as_bytes())))
            .collect(),
        body: BASE64.encode(&entry.response.body),
        etag: entry.response.etag.clone(),
        stored_unix,
        expires_unix: stored_unix.saturating_add(fresh_for),
        stale_expires_unix: stored_unix.saturating_add(stale_for),
        vary: entry
            .vary
            .0
            .iter()
            .map(|(name, values)| {
                (
                    name.as_str().to_string(),
                    values
                        .iter()
                        .map(|value| BASE64.encode(value.as_bytes()))
                        .collect(),
                )
            })
            .collect(),
    }
}

/// One variant in the shared L2 cache. The file name is a hash of the Vary
/// key, so concurrent gateways never overwrite a different variant.
#[derive(Serialize, Deserialize)]
struct L2Entry {
    version: u32,
    entry: PersistedEntry,
}

const L2_VERSION: u32 = 1;
/// Subdirectory holding the cross-instance invalidation tombstones. It is not
/// an L2 entry and must never be scanned, counted, or deleted by the L2 code.
const INVALIDATIONS_DIR: &str = ".invalidations";

/// A host invalidation shared through the L2 root.
#[derive(Serialize, Deserialize)]
struct InvalidationTombstone {
    host: String,
    /// Unix nanoseconds; strictly increasing per publishing cache.
    at: u64,
}

struct L2Cache {
    root: PathBuf,
    /// Total size cap in bytes; zero disables enforcement.
    max_bytes: AtomicU64,
}

impl L2Cache {
    fn key_dir(&self, key: &str) -> PathBuf {
        self.root.join(sha256_hex(key.as_bytes()))
    }

    fn store(&self, key: &str, entries: &[PersistedEntry]) -> anyhow::Result<()> {
        let directory = self.key_dir(key);
        fs::create_dir_all(&directory).context("failed to create an L2 key directory")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))
                .context("failed to restrict the L2 key directory")?;
        }
        for entry in entries {
            let name = format!("{}.json", vary_digest(&entry.vary));
            let data = serde_json::to_vec(&L2Entry {
                version: L2_VERSION,
                entry: entry.clone(),
            })
            .context("failed to serialize an L2 cache entry")?;
            write_private_atomic(&directory.join(name), &data)?;
        }
        // Best effort: a GC failure must never fail the request that stored
        // the entry.
        self.enforce_capacity();
        Ok(())
    }

    /// Delete the oldest L2 entry files until the directory fits the cap.
    ///
    /// The scan is deliberately simple (sum every JSON entry file) and runs
    /// after a store. Errors are logged and swallowed so request handling is
    /// never affected. The invalidation directory is never considered.
    fn enforce_capacity(&self) {
        let max_bytes = self.max_bytes.load(Ordering::Relaxed);
        if max_bytes == 0 {
            return;
        }
        let entries = match fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(error) => {
                tracing::debug!(
                    root = %self.root.display(),
                    %error,
                    "failed to scan the shared L2 cache for capacity enforcement"
                );
                return;
            }
        };

        let mut files: Vec<(SystemTime, PathBuf, u64)> = Vec::new();
        let mut total = 0u64;
        for item in entries.flatten() {
            let path = item.path();
            if item.file_name().to_str() == Some(INVALIDATIONS_DIR) {
                continue;
            }
            let Ok(file_type) = item.file_type() else {
                continue;
            };
            if !file_type.is_dir() {
                continue;
            }
            let Ok(children) = fs::read_dir(&path) else {
                continue;
            };
            for child in children.flatten() {
                let child_path = child.path();
                if child_path.extension().and_then(|value| value.to_str()) != Some("json") {
                    continue;
                }
                let Ok(metadata) = child.metadata() else {
                    continue;
                };
                if !metadata.is_file() {
                    continue;
                }
                total = total.saturating_add(metadata.len());
                let modified = metadata.modified().unwrap_or(UNIX_EPOCH);
                files.push((modified, child_path, metadata.len()));
            }
        }
        if total <= max_bytes {
            return;
        }

        files.sort_by(|left, right| left.0.cmp(&right.0).then_with(|| left.1.cmp(&right.1)));
        for (_, path, size) in files {
            if total <= max_bytes {
                break;
            }
            match fs::remove_file(&path) {
                Ok(()) => {
                    total = total.saturating_sub(size);
                    metrics::cache_l2_eviction();
                }
                Err(error) => {
                    tracing::debug!(
                        path = %path.display(),
                        %error,
                        "failed to evict an L2 cache file"
                    );
                }
            }
        }
    }

    fn invalidations_dir(&self) -> PathBuf {
        self.root.join(INVALIDATIONS_DIR)
    }

    /// Write a host tombstone atomically with private permissions.
    fn publish_invalidation(&self, host: &str, at: u64) -> anyhow::Result<()> {
        let directory = self.invalidations_dir();
        fs::create_dir_all(&directory).context("failed to create the L2 invalidation directory")?;
        let data = serde_json::to_vec(&InvalidationTombstone {
            host: host.to_string(),
            at,
        })
        .context("failed to serialize an L2 invalidation tombstone")?;
        write_private_atomic(&directory.join(sha256_hex(host.as_bytes())), &data)
    }

    /// Read all tombstones. Malformed or unknown files are ignored; a missing
    /// directory simply means nothing has been invalidated yet.
    fn read_invalidations(&self) -> anyhow::Result<Vec<(String, u64)>> {
        let directory = self.invalidations_dir();
        let entries = match fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => {
                return Err(error).context("failed to read the L2 invalidation directory");
            }
        };
        let mut tombstones = Vec::new();
        for item in entries.flatten() {
            let name = item.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if !is_sha256_hex(name) {
                continue;
            }
            let Ok(data) = fs::read(item.path()) else {
                continue;
            };
            let Ok(tombstone) = serde_json::from_slice::<InvalidationTombstone>(&data) else {
                continue;
            };
            if tombstone.host.is_empty()
                || tombstone.at == 0
                || sha256_hex(tombstone.host.as_bytes()) != name
            {
                continue;
            }
            tombstones.push((tombstone.host, tombstone.at));
        }
        Ok(tombstones)
    }

    fn load(&self, key: &str) -> anyhow::Result<Vec<PersistedEntry>> {
        let directory = self.key_dir(key);
        let entries = match fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error).context("failed to read the L2 key directory"),
        };
        let mut found = Vec::new();
        for item in entries.flatten() {
            if item.path().extension().and_then(|value| value.to_str()) != Some("json") {
                continue;
            }
            let data = match fs::read(item.path()) {
                Ok(data) => data,
                Err(_) => continue,
            };
            let Ok(entry) = serde_json::from_slice::<L2Entry>(&data) else {
                continue;
            };
            if entry.version == L2_VERSION && entry.entry.key == key {
                found.push(entry.entry);
            }
        }
        Ok(found)
    }

    fn remove_hosts(&self, hosts: &HashSet<String>) {
        let (targets, wildcard_suffixes) = host_selector(hosts);
        let entries = match fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(_) => return,
        };
        for item in entries.flatten() {
            let path = item.path();
            if item.file_name().to_str() == Some(INVALIDATIONS_DIR) {
                continue;
            }
            let Ok(file_type) = item.file_type() else {
                continue;
            };
            if !file_type.is_dir() {
                continue;
            }
            let Some(key) = first_l2_key(&path) else {
                continue;
            };
            if host_matches(&key, &targets, &wildcard_suffixes) {
                let _ = fs::remove_dir_all(&path);
            }
        }
    }

    fn clear(&self) {
        let entries = match fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(_) => return,
        };
        for item in entries.flatten() {
            if item.file_name().to_str() == Some(INVALIDATIONS_DIR) {
                continue;
            }
            let Ok(file_type) = item.file_type() else {
                continue;
            };
            if file_type.is_dir() {
                let _ = fs::remove_dir_all(item.path());
            } else {
                let _ = fs::remove_file(item.path());
            }
        }
    }
}

fn first_l2_key(directory: &Path) -> Option<String> {
    let entries = fs::read_dir(directory).ok()?;
    for item in entries.flatten() {
        if item.path().extension().and_then(|value| value.to_str()) != Some("json") {
            continue;
        }
        let data = fs::read(item.path()).ok()?;
        let entry = serde_json::from_slice::<L2Entry>(&data).ok()?;
        if entry.version == L2_VERSION {
            return Some(entry.entry.key);
        }
    }
    None
}

fn write_private_atomic(path: &Path, data: &[u8]) -> anyhow::Result<()> {
    let temporary = path.with_extension(format!(
        "tmp-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|value| value.as_nanos())
            .unwrap_or(0)
    ));
    fs::write(&temporary, data).context("failed to write the L2 cache entry")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&temporary, fs::Permissions::from_mode(0o600))
            .context("failed to restrict the L2 cache entry")?;
    }
    fs::rename(&temporary, path).context("failed to publish the L2 cache entry")?;
    Ok(())
}

fn sha256_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn vary_digest(vary: &[(String, Vec<String>)]) -> String {
    let mut hasher = Sha256::new();
    for (name, values) in vary {
        hasher.update(name.as_bytes());
        hasher.update([0]);
        for value in values {
            hasher.update(value.as_bytes());
            hasher.update([0]);
        }
        hasher.update([1]);
    }
    let digest = hasher.finalize();
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// Normalize one configured/invalidated host: strip the port and a trailing
/// dot, lowercase it, and keep a leading wildcard label as `*.suffix`.
fn normalized_host(host: &str) -> Option<String> {
    let host = strip_port(host.trim())
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if host.is_empty() {
        return None;
    }
    if let Some(suffix) = host.strip_prefix("*.") {
        if suffix.is_empty() {
            return None;
        }
        return Some(format!("*.{suffix}"));
    }
    Some(host)
}

fn normalized_hosts(hosts: &HashSet<String>) -> HashSet<String> {
    hosts
        .iter()
        .filter_map(|host| normalized_host(host))
        .collect()
}

fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn host_selector(hosts: &HashSet<String>) -> (HashSet<String>, Vec<String>) {
    let mut targets = HashSet::new();
    let mut wildcard_suffixes = Vec::new();
    for host in hosts {
        let host = strip_port(host.trim())
            .trim_end_matches('.')
            .to_ascii_lowercase();
        if let Some(suffix) = host.strip_prefix("*.") {
            if !suffix.is_empty() {
                wildcard_suffixes.push(format!(".{suffix}"));
            }
        } else if !host.is_empty() {
            targets.insert(host);
        }
    }
    (targets, wildcard_suffixes)
}

fn host_matches(key: &str, targets: &HashSet<String>, wildcard_suffixes: &[String]) -> bool {
    let host = cache_key_host(key)
        .trim_end_matches('.')
        .to_ascii_lowercase();
    targets.contains(&host)
        || wildcard_suffixes
            .iter()
            .any(|suffix| host.ends_with(suffix))
}

fn event_l2_error(error: &anyhow::Error, action: &str) {
    tracing::warn!(
        action,
        error = %format!("{error:#}"),
        "shared L2 cache operation failed"
    );
}

/// The host part of a `"host|path?query"` cache key, with any port removed.
fn cache_key_host(key: &str) -> &str {
    strip_port(key.split_once('|').map_or(key, |(host, _)| host))
}

/// Remove a trailing `:port` without mistaking IPv6 colons for a port.
fn strip_port(host: &str) -> &str {
    if let Some(rest) = host.strip_prefix('[') {
        return match rest.find(']') {
            Some(end) => &rest[..end],
            None => host,
        };
    }
    if let Some((name, port)) = host.rsplit_once(':')
        && !name.contains(':')
        && !port.is_empty()
        && port.bytes().all(|byte| byte.is_ascii_digit())
    {
        return name;
    }
    host
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

fn unix_now_nanos() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos().min(u64::MAX as u128) as u64)
        .unwrap_or(0)
}

fn decode_response(entry: &PersistedEntry) -> Option<CachedResponse> {
    let status = StatusCode::from_u16(entry.status).ok()?;
    let body = BASE64.decode(entry.body.as_bytes()).ok()?;
    let mut headers = HeaderMap::new();
    for (name, value) in &entry.headers {
        let name = HeaderName::from_bytes(name.as_bytes()).ok()?;
        let value = HeaderValue::from_bytes(&BASE64.decode(value.as_bytes()).ok()?).ok()?;
        headers.append(name, value);
    }
    Some(CachedResponse {
        status,
        headers,
        body: Bytes::from(body),
        etag: entry.etag.clone(),
    })
}

fn decode_vary(entry: &PersistedEntry) -> Option<VaryKey> {
    let mut fields = Vec::with_capacity(entry.vary.len());
    for (name, values) in &entry.vary {
        let name = HeaderName::from_bytes(name.as_bytes()).ok()?;
        let values = values
            .iter()
            .map(|value| HeaderValue::from_bytes(&BASE64.decode(value.as_bytes()).ok()?).ok())
            .collect::<Option<Vec<_>>>()?;
        fields.push((name, values));
    }
    Some(VaryKey(fields))
}

/// Cache occupancy reported as gauges.
pub struct CacheStats {
    pub entries: usize,
    pub bytes: u64,
    pub max_bytes: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn response(body: &'static [u8]) -> CachedResponse {
        CachedResponse {
            status: StatusCode::OK,
            headers: HeaderMap::new(),
            body: Bytes::from_static(body),
            etag: Some("\"v1\"".to_string()),
        }
    }

    fn headers(pairs: &[(&'static str, &'static str)]) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for (name, value) in pairs {
            headers.append(*name, HeaderValue::from_static(value));
        }
        headers
    }

    #[test]
    fn entries_expire() {
        let cache = Cache::new(1024);
        let request = HeaderMap::new();
        cache.insert(
            "a".to_string(),
            response(b"hello"),
            Duration::from_secs(10),
            Duration::ZERO,
            &request,
        );
        let now = Instant::now();
        assert!(cache.get_at("a", &request, now).is_some());

        let later = now + Duration::from_secs(11);
        assert!(cache.get_at("a", &request, later).is_none());
        assert!(cache.get_at("a", &request, later).is_none());
    }

    #[test]
    fn evicts_the_oldest_entry() {
        let cache = Cache::new(10);
        let request = HeaderMap::new();
        cache.insert(
            "a".into(),
            response(b"12345"),
            Duration::from_secs(10),
            Duration::ZERO,
            &request,
        );
        cache.insert(
            "b".into(),
            response(b"1234"),
            Duration::from_secs(10),
            Duration::ZERO,
            &request,
        );
        assert!(cache.get("a", &request).is_some());

        // Touching "a" makes "b" the LRU entry; "c" evicts it.
        cache.insert(
            "c".into(),
            response(b"12345"),
            Duration::from_secs(10),
            Duration::ZERO,
            &request,
        );
        assert!(cache.get("b", &request).is_none());
        assert!(cache.get("a", &request).is_some());
        assert!(cache.get("c", &request).is_some());
    }

    #[test]
    fn shrinks_to_a_new_max_size() {
        let cache = Cache::new(20);
        let request = HeaderMap::new();
        for key in ["a", "b", "c"] {
            cache.insert(
                key.to_string(),
                response(b"12345"),
                Duration::from_secs(10),
                Duration::ZERO,
                &request,
            );
        }
        assert_eq!(cache.stats().bytes, 15);

        cache.set_max_size(10);
        let stats = cache.stats();
        assert_eq!(stats.max_bytes, 10);
        assert!(stats.bytes <= 10);
        assert!(cache.get("a", &request).is_none());
        assert!(cache.get("c", &request).is_some());
    }

    #[test]
    fn filters_content_types() {
        let config = CacheConfig {
            enabled: true,
            content_types: vec!["text/css".to_string(), "image/".to_string()],
            ..CacheConfig::default()
        };
        assert!(config.allows_content_type(Some("text/css; charset=utf-8")));
        assert!(config.allows_content_type(Some("image/png")));
        assert!(!config.allows_content_type(Some("text/html")));
        assert!(!config.allows_content_type(None));

        let all = CacheConfig {
            enabled: true,
            ..CacheConfig::default()
        };
        assert!(all.allows_content_type(None));
    }

    #[test]
    fn vari_are_stored_separately() {
        let cache = Cache::new(1024);
        let gzip = headers(&[("accept-encoding", "gzip")]);
        let brotli = headers(&[("accept-encoding", "br")]);
        let plain = HeaderMap::new();

        let mut gzip_body = response(b"gzip-body");
        gzip_body
            .headers
            .insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
        cache.insert(
            "k".into(),
            gzip_body,
            Duration::from_secs(10),
            Duration::ZERO,
            &gzip,
        );

        assert_eq!(cache.stats().entries, 1);
        assert!(cache.get("k", &gzip).is_some());
        assert!(cache.get("k", &brotli).is_none());
        assert!(cache.get("k", &plain).is_none());

        let mut brotli_body = response(b"br-body");
        brotli_body
            .headers
            .insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
        cache.insert(
            "k".into(),
            brotli_body,
            Duration::from_secs(10),
            Duration::ZERO,
            &brotli,
        );
        assert_eq!(cache.stats().entries, 2);
        assert_eq!(
            cache.get("k", &brotli).unwrap().response.body,
            Bytes::from_static(b"br-body")
        );
    }

    #[test]
    fn vary_star_is_not_cached() {
        let cache = Cache::new(1024);
        let mut star = response(b"body");
        star.headers
            .insert(header::VARY, HeaderValue::from_static("*"));
        cache.insert(
            "k".into(),
            star,
            Duration::from_secs(10),
            Duration::ZERO,
            &HeaderMap::new(),
        );
        assert_eq!(cache.stats().entries, 0);
        assert!(cache.get("k", &HeaderMap::new()).is_none());
    }

    #[test]
    fn stale_entries_are_served_until_the_stale_window_closes() {
        let cache = Cache::new(1024);
        let request = HeaderMap::new();
        let start = Instant::now();
        cache.insert(
            "a".into(),
            response(b"hello"),
            Duration::from_secs(10),
            Duration::from_secs(20),
            &request,
        );

        let fresh = cache
            .get_at("a", &request, start + Duration::from_secs(5))
            .unwrap();
        assert!(!fresh.stale);
        let stale = cache
            .get_at("a", &request, start + Duration::from_secs(11))
            .unwrap();
        assert!(stale.stale);
        assert_eq!(stale.response.body, Bytes::from_static(b"hello"));
        assert!(
            cache
                .get_at("a", &request, start + Duration::from_secs(31))
                .is_none()
        );
    }

    #[test]
    fn snapshot_round_trips_entries() {
        let cache = Cache::new(1024);
        let gzip = headers(&[("accept-encoding", "gzip")]);
        let mut body = response(b"persisted-body");
        body.headers
            .insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
        cache.insert(
            "k".into(),
            body,
            Duration::from_secs(60),
            Duration::from_secs(30),
            &gzip,
        );

        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("webgateway-cache-{unique}.json"));
        assert_eq!(cache.save_to_path(&path).unwrap(), 1);

        let restored = Cache::new(1024);
        assert_eq!(restored.load_from_path(&path).unwrap(), 1);
        let hit = restored.get("k", &gzip).unwrap();
        assert_eq!(hit.response.body, Bytes::from_static(b"persisted-body"));
        assert_eq!(hit.response.etag.as_deref(), Some("\"v1\""));
        assert!(restored.get("k", &HeaderMap::new()).is_none());

        let _ = fs::remove_file(path);
    }
    #[test]
    fn l2_cache_serves_cross_instance_entries_and_purges_hosts() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("webgateway-l2-{unique}"));

        let first = Cache::new(1024);
        first.enable_l2(root.clone(), 0).unwrap();
        insert_for_host(&first, "l2.example|/", b"cross-instance");

        // A separate Cache instance reads through the shared L2 directory.
        let second = Cache::new(1024);
        second.enable_l2(root.clone(), 0).unwrap();
        let hit = second
            .get("l2.example|/", &HeaderMap::new())
            .expect("shared L2 hit");
        assert_eq!(hit.response.body, Bytes::from_static(b"cross-instance"));

        // Removing the host in one instance removes the shared L2 entry too.
        first.remove_hosts(&HashSet::from(["l2.example".to_string()]));
        let third = Cache::new(1024);
        third.enable_l2(root.clone(), 0).unwrap();
        assert!(third.get("l2.example|/", &HeaderMap::new()).is_none());

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn shared_invalidation_tombstones_drop_remote_l1_entries() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("webgateway-l2-invalidate-{unique}"));

        let first = Cache::new(4096);
        let second = Cache::new(4096);
        first.enable_l2(root.clone(), 0).unwrap();
        second.enable_l2(root.clone(), 0).unwrap();

        insert_for_host(&first, "l2.example|/", b"cross-instance");
        insert_for_host(&first, "keep.example|/", b"keep");

        // Reading through L2 populates the second instance's L1.
        assert!(second.get("l2.example|/", &HeaderMap::new()).is_some());
        assert!(second.get("keep.example|/", &HeaderMap::new()).is_some());

        // The host is normalized (case, port and trailing dot) before publishing.
        first.remove_hosts(&HashSet::from(["L2.Example.:443".to_string()]));
        let tombstones = first.l2().unwrap().read_invalidations().unwrap();
        assert_eq!(tombstones.len(), 1);
        assert_eq!(tombstones[0].0, "l2.example");
        let first_at = tombstones[0].1;
        assert!(first_at > 0);

        // A repeated invalidation of the same host is strictly newer.
        first.remove_hosts(&HashSet::from(["l2.example".to_string()]));
        let tombstones = first.l2().unwrap().read_invalidations().unwrap();
        assert_eq!(tombstones.len(), 1);
        assert!(tombstones[0].1 > first_at);

        // The remote instance drops only the invalidated host from its L1.
        assert!(second.poll_shared_invalidations().unwrap() >= 1);
        assert!(second.get("l2.example|/", &HeaderMap::new()).is_none());
        assert!(second.get("keep.example|/", &HeaderMap::new()).is_some());

        // Applying a remote tombstone must not republish it.
        let before = invalidation_file_count(&root);
        assert_eq!(second.poll_shared_invalidations().unwrap(), 0);
        assert_eq!(invalidation_file_count(&root), before);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn shared_invalidation_wildcard_tombstone_matches_subdomains() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("webgateway-l2-wildcard-{unique}"));

        let first = Cache::new(4096);
        let second = Cache::new(4096);
        first.enable_l2(root.clone(), 0).unwrap();
        second.enable_l2(root.clone(), 0).unwrap();

        insert_for_host(&first, "sub.example.com|/", b"sub");
        insert_for_host(&first, "example.com|/", b"apex");
        assert!(second.get("sub.example.com|/", &HeaderMap::new()).is_some());
        assert!(second.get("example.com|/", &HeaderMap::new()).is_some());

        first.remove_hosts(&HashSet::from(["*.Example.COM.".to_string()]));
        let tombstones = first.l2().unwrap().read_invalidations().unwrap();
        assert_eq!(tombstones.len(), 1);
        assert_eq!(tombstones[0].0, "*.example.com");

        // The wildcard applies to subdomains only, on both instances.
        assert_eq!(second.poll_shared_invalidations().unwrap(), 1);
        assert!(second.get("sub.example.com|/", &HeaderMap::new()).is_none());
        assert!(second.get("example.com|/", &HeaderMap::new()).is_some());

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn l2_capacity_evicts_the_oldest_entries_and_keeps_tombstones() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("webgateway-l2-capacity-{unique}"));

        let cache = Cache::new(1 << 20);
        cache.enable_l2(root.clone(), 0).unwrap();

        // Tombstones live beside entries but must never be evicted.
        cache.remove_hosts(&HashSet::from(["cap.example".to_string()]));
        assert_eq!(invalidation_file_count(&root), 1);

        static BODY: [u8; 1024] = [7; 1024];
        insert_for_host(&cache, "cap-one.example|/", &BODY);
        let unit_size: u64 = l2_entry_files(&root)
            .iter()
            .map(|path| fs::metadata(path).unwrap().len())
            .sum();
        assert!(unit_size > 0);
        cache.set_l2_max_bytes(unit_size * 2 + unit_size / 2);

        std::thread::sleep(Duration::from_millis(20));
        insert_for_host(&cache, "cap-two.example|/", &BODY);
        std::thread::sleep(Duration::from_millis(20));
        insert_for_host(&cache, "cap-three.example|/", &BODY);

        let keys = l2_entry_keys(&root);
        assert_eq!(
            keys.len(),
            2,
            "one oldest entry should be evicted: {keys:?}"
        );
        assert!(!keys.iter().any(|key| key.starts_with("cap-one.example")));
        assert!(keys.iter().any(|key| key.starts_with("cap-two.example")));
        assert!(keys.iter().any(|key| key.starts_with("cap-three.example")));
        let total: u64 = l2_entry_files(&root)
            .iter()
            .map(|path| fs::metadata(path).unwrap().len())
            .sum();
        assert!(total <= unit_size * 2 + unit_size / 2);
        assert_eq!(invalidation_file_count(&root), 1);

        let _ = fs::remove_dir_all(root);
    }

    fn invalidation_file_count(root: &Path) -> usize {
        fs::read_dir(root.join(INVALIDATIONS_DIR))
            .map(|entries| entries.flatten().count())
            .unwrap_or(0)
    }

    fn l2_entry_files(root: &Path) -> Vec<PathBuf> {
        let mut files = Vec::new();
        let Ok(entries) = fs::read_dir(root) else {
            return files;
        };
        for item in entries.flatten() {
            if item.file_name().to_str() == Some(INVALIDATIONS_DIR) {
                continue;
            }
            if !item
                .file_type()
                .map(|file_type| file_type.is_dir())
                .unwrap_or(false)
            {
                continue;
            }
            let Ok(children) = fs::read_dir(item.path()) else {
                continue;
            };
            for child in children.flatten() {
                let path = child.path();
                if path.extension().and_then(|value| value.to_str()) == Some("json") {
                    files.push(path);
                }
            }
        }
        files
    }

    fn l2_entry_keys(root: &Path) -> Vec<String> {
        l2_entry_files(root)
            .into_iter()
            .filter_map(|path| {
                let data = fs::read(path).ok()?;
                let entry = serde_json::from_slice::<L2Entry>(&data).ok()?;
                Some(entry.entry.key)
            })
            .collect()
    }

    #[test]
    fn clear_removes_everything() {
        let cache = Cache::new(1024);
        cache.insert(
            "a".into(),
            response(b"body"),
            Duration::from_secs(10),
            Duration::ZERO,
            &HeaderMap::new(),
        );
        cache.clear();
        assert!(cache.get("a", &HeaderMap::new()).is_none());
        assert_eq!(cache.stats().entries, 0);
    }

    fn insert_for_host(cache: &Cache, key: &str, body: &'static [u8]) {
        cache.insert(
            key.to_string(),
            response(body),
            Duration::from_secs(60),
            Duration::ZERO,
            &HeaderMap::new(),
        );
    }

    /// Entries, LRU order and byte accounting must agree after a removal.
    fn assert_consistent(cache: &Cache) {
        let inner = cache.inner.read().expect("cache lock poisoned");
        let entries: usize = inner.entries.values().map(Vec::len).sum();
        assert_eq!(inner.order.len(), entries);
        let bytes: u64 = inner
            .entries
            .values()
            .flat_map(|variants| variants.iter().map(|entry| entry.size))
            .sum();
        assert_eq!(inner.size, bytes);
        for (key, token) in &inner.order {
            assert!(
                inner
                    .entries
                    .get(key)
                    .is_some_and(|variants| variants.iter().any(|entry| entry.token == *token)),
                "order contains a missing entry for {key}"
            );
        }
    }

    #[test]
    fn remove_hosts_drops_only_the_requested_host() {
        let cache = Cache::new(4096);
        insert_for_host(&cache, "example.com|/", b"one");
        insert_for_host(&cache, "example.com|/other", b"two");
        insert_for_host(&cache, "example.com:8080|/", b"three");
        insert_for_host(&cache, "sub.example.com|/", b"four");
        insert_for_host(&cache, "other.test|/", b"five");

        // The comparison is case-insensitive even if the source host is not
        // normalized; the port is ignored on both sides.
        cache.remove_hosts(&HashSet::from(["Example.COM".to_string()]));

        let request = HeaderMap::new();
        assert!(cache.get("example.com|/", &request).is_none());
        assert!(cache.get("example.com|/other", &request).is_none());
        assert!(cache.get("example.com:8080|/", &request).is_none());
        assert!(cache.get("sub.example.com|/", &request).is_some());
        assert!(cache.get("other.test|/", &request).is_some());

        let stats = cache.stats();
        assert_eq!(stats.entries, 2);
        assert_eq!(stats.bytes, 8);
        assert_consistent(&cache);
    }

    #[test]
    fn remove_hosts_keeps_ipv6_colons_intact() {
        let cache = Cache::new(4096);
        insert_for_host(&cache, "[2001:db8::1]:8443|/", b"v6");
        insert_for_host(&cache, "[2001:db8::1]|/other", b"v6b");
        insert_for_host(&cache, "2001:db8::2|/", b"other");

        cache.remove_hosts(&HashSet::from(["2001:db8::1".to_string()]));

        let request = HeaderMap::new();
        assert!(cache.get("[2001:db8::1]:8443|/", &request).is_none());
        assert!(cache.get("[2001:db8::1]|/other", &request).is_none());
        assert!(cache.get("2001:db8::2|/", &request).is_some());
        assert_eq!(cache.stats().entries, 1);
        assert_consistent(&cache);
    }

    #[test]
    fn remove_hosts_drops_every_vary_variant() {
        let cache = Cache::new(4096);
        let gzip = headers(&[("accept-encoding", "gzip")]);
        let brotli = headers(&[("accept-encoding", "br")]);
        let mut variant = response(b"1234");
        variant
            .headers
            .insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));

        cache.insert(
            "example.com|/".into(),
            variant.clone(),
            Duration::from_secs(60),
            Duration::ZERO,
            &gzip,
        );
        cache.insert(
            "example.com|/".into(),
            variant,
            Duration::from_secs(60),
            Duration::ZERO,
            &brotli,
        );
        insert_for_host(&cache, "other.test|/", b"12345");

        cache.remove_hosts(&HashSet::from(["example.com".to_string()]));

        assert_eq!(cache.stats().entries, 1);
        assert_eq!(cache.stats().bytes, 5);
        assert!(cache.get("example.com|/", &gzip).is_none());
        assert!(cache.get("example.com|/", &brotli).is_none());
        assert!(cache.get("other.test|/", &HeaderMap::new()).is_some());
        assert_consistent(&cache);
    }

    #[test]
    fn remove_hosts_keeps_the_lru_order_usable() {
        let cache = Cache::new(10);
        insert_for_host(&cache, "example.com|/", b"12345");
        insert_for_host(&cache, "other.test|/", b"1234");

        cache.remove_hosts(&HashSet::from(["example.com".to_string()]));
        assert_consistent(&cache);

        // The removed entry must not leave a stale LRU slot behind: the next
        // insert fits because only 4 bytes are still occupied.
        insert_for_host(&cache, "fresh.test|/", b"12345");
        assert_eq!(cache.stats().bytes, 9);
        assert_consistent(&cache);

        // The oldest surviving entry is still evicted first.
        insert_for_host(&cache, "extra.test|/", b"12");
        let request = HeaderMap::new();
        assert!(cache.get("other.test|/", &request).is_none());
        assert!(cache.get("fresh.test|/", &request).is_some());
        assert!(cache.get("extra.test|/", &request).is_some());
        assert_consistent(&cache);
    }

    #[test]
    fn remove_hosts_expands_wildcards_and_ignores_trailing_dots() {
        let cache = Cache::new(1024);
        insert_for_host(&cache, "sub.example.com|/", b"12345");
        insert_for_host(&cache, "other.example.com|/", b"1234");
        insert_for_host(&cache, "example.com|/", b"123");
        insert_for_host(&cache, "other.test|/", b"12");
        insert_for_host(&cache, "keep.test|/", b"1");

        cache.remove_hosts(&HashSet::from([
            "*.example.com".to_string(),
            "other.test.".to_string(),
        ]));

        let request = HeaderMap::new();
        assert!(cache.get("sub.example.com|/", &request).is_none());
        assert!(cache.get("other.example.com|/", &request).is_none());
        assert!(cache.get("other.test|/", &request).is_none());
        // The wildcard only covers subdomains, not the apex.
        assert!(cache.get("example.com|/", &request).is_some());
        assert!(cache.get("keep.test|/", &request).is_some());
        assert_consistent(&cache);
    }

    #[test]
    fn remove_hosts_with_no_hosts_is_a_noop() {
        let cache = Cache::new(1024);
        insert_for_host(&cache, "example.com|/", b"body");
        cache.remove_hosts(&HashSet::new());
        assert_eq!(cache.stats().entries, 1);
        assert_consistent(&cache);
    }
}
