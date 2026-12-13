//! WebGateway data plane node.
//!
//! The gateway waits for the master to initialize the database schema, marks
//! itself online, then serves HTTP/HTTPS traffic from the websites it loads.

mod access;
mod cache;
mod config;
mod error_page;
mod health;
mod http3;
mod listeners;
mod metrics;
mod node;
mod notify;
mod proxy;
mod proxy_protocol;
mod ratelimit;
mod state;
mod sync;
mod tls;
mod upgrade;
mod waf;

use std::{
    collections::BTreeSet,
    net::IpAddr,
    path::PathBuf,
    sync::{Arc, RwLock},
    time::Duration,
};

use anyhow::Context;
use shared::database::wait_for_master_schema;
use tokio::{sync::mpsc, task::JoinHandle};
use tracing::{Level, event};

use crate::{
    config::Config,
    http3::Http3,
    listeners::Listeners,
    node::NodeInfo,
    notify::ConfigEvent,
    state::{AppState, CertStore, StateLimits, UpstreamTlsProfile},
    tls::default_certified_key,
};

#[tokio::main]
async fn main() {
    shared::logger::init("gateway=info,shared=info");

    if let Err(error) = run().await {
        event!(Level::ERROR, %error, "gateway stopped with an error");
        std::process::exit(1);
    }
}

async fn run() -> anyhow::Result<()> {
    // Certificate private keys may be encrypted at rest by the dashboard.
    shared::crypto::init_from_env()?;
    let mut config = Config::load()?;

    // The gateway never migrates: it waits until the master publishes the schema version.
    let database = wait_for_master_schema(&config.database).await?;

    let node = NodeInfo::new(&config.node);
    node.register_online(&database).await?;

    event!(
        Level::INFO,
        machine_id = %node.machine_id(),
        node = %node.label(),
        version = node.version,
        "gateway starting"
    );

    let default_cert =
        default_certified_key().context("failed to build the default TLS certificate")?;
    let certs = Arc::new(RwLock::new(Arc::new(CertStore::build(
        Vec::new(),
        default_cert,
    ))));
    let access_file = config.server.access_log_file.as_deref().map(|path| {
        access::AccessFileConfig::new(
            path,
            config.server.access_log_max_bytes,
            config.server.access_log_keep_files,
        )
    });
    let (log_sender, log_writer) = access::spawn(database.clone(), access_file);
    let upstream_ca_file = config
        .upstream_tls
        .ca_file
        .as_deref()
        .map(std::path::Path::new);
    let state = Arc::new(AppState::new(
        node.clone(),
        certs,
        log_sender,
        upstream_ca_file,
        config.upstream_tls.insecure,
        config.upstream_tls.native_roots,
        StateLimits {
            cache_max_size_bytes: config.server.cache_max_size_bytes,
            cache_persist_path: config.server.cache_persist_path.clone().map(PathBuf::from),
            cache_persist_interval_secs: config.server.cache_persist_interval_secs,
            cache_dir: config.server.cache_dir.clone().map(PathBuf::from),
            cache_dir_max_bytes: config.server.cache_dir_max_bytes,
            static_dir: config.server.static_dir.clone().map(PathBuf::from),
            max_request_body_bytes: config.server.max_request_body_bytes,
            max_response_body_bytes: config.server.max_response_body_bytes,
            max_header_bytes: config.server.max_header_bytes,
            connect_ports: config.server.connect_ports.clone(),
            h3_port: config.server.http3_ports.first().copied(),
            rate_limit: config.server.rate_limit.clone(),
            error_page_attribution: config.server.error_page_attribution,
        },
    )?);

    let cache_persist_task = {
        let state = state.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(state.cache_persist_interval_secs())).await;
                let Some(path) = state.cache_persist_path() else {
                    continue;
                };
                match state.cache.save_to_path(&path) {
                    Ok(entries) => event!(
                        Level::DEBUG,
                        path = %path.display(),
                        entries,
                        "persistent cache snapshot written"
                    ),
                    Err(error) => event!(
                        Level::WARN,
                        path = %path.display(),
                        %error,
                        "failed to write the persistent cache snapshot"
                    ),
                }
            }
        })
    };

    // Share host invalidations with the other gateway instances using the same
    // L2 root. Applying a tombstone is local-only, so this cannot loop. The
    // task is aborted during shutdown; failures are logged once until a poll
    // succeeds again.
    let cache_invalidation_task = {
        let state = state.clone();
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(5));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            let mut warned = false;
            loop {
                interval.tick().await;
                match state.cache.poll_shared_invalidations() {
                    Ok(0) => warned = false,
                    Ok(applied) => {
                        warned = false;
                        event!(Level::DEBUG, applied, "applied shared cache invalidations");
                    }
                    Err(error) => {
                        if warned {
                            event!(Level::DEBUG, %error, "shared cache invalidation poll failed");
                        } else {
                            warned = true;
                            event!(Level::WARN, %error, "shared cache invalidation poll failed");
                        }
                    }
                }
            }
        })
    };

    let mut bind: IpAddr = config
        .server
        .bind
        .parse()
        .with_context(|| format!("invalid [server].bind address: {}", config.server.bind))?;
    let health_task = health::spawn(state.clone(), database.clone());
    let mut metrics_task = match config.server.metrics_port {
        Some(port) => {
            let metrics_bind: IpAddr = config.server.metrics_bind.parse().with_context(|| {
                format!(
                    "invalid [server].metrics_bind address: {}",
                    config.server.metrics_bind
                )
            })?;
            Some(metrics::spawn(metrics_bind, port, state.clone()).await?)
        }
        None => None,
    };
    let mut listeners = Listeners::new(bind, config.server.max_connections);

    let initial_sync = sync::sync_once(&database, &state, &config.server.ports).await;
    metrics::record_sync_result(initial_sync.is_ok());
    let (mut ports, mut watermark) = initial_sync.context("initial configuration sync failed")?;
    // Restore after the initial sync, because applying the configuration clears
    // the in-memory cache.
    match state.load_cache() {
        Ok(0) => {}
        Ok(restored) => event!(
            Level::INFO,
            restored,
            "loaded the persistent cache snapshot"
        ),
        Err(error) => event!(
            Level::WARN,
            %error,
            "failed to load the persistent cache snapshot"
        ),
    }
    listeners.reconcile(&ports, state.clone())?;

    let mut http3 = if config.server.http3_ports.is_empty() {
        None
    } else {
        Some(http3::spawn(
            bind,
            &config.server.http3_ports,
            state.clone(),
            listeners.inflight(),
            listeners.connection_limiter(),
            config.server.http3_max_concurrent_streams,
        )?)
    };

    // The supervisor uses this marker to decide when a hot-update child is
    // ready to take over. It is written only after every configured TCP and
    // HTTP/3 listener has bound successfully and the initial sync completed.
    if let Some(path) = std::env::var_os("GATEWAY_READY_FILE") {
        let path = std::path::PathBuf::from(path);
        match std::fs::write(&path, format!("{}\n", std::process::id())) {
            Ok(()) => event!(Level::INFO, path = %path.display(), "gateway ready marker written"),
            Err(error) => event!(
                Level::WARN,
                path = %path.display(),
                %error,
                "failed to write the gateway ready marker"
            ),
        }
    }

    let heartbeat = spawn_heartbeat(database.clone(), node.clone());
    let (event_tx, mut event_rx) = mpsc::channel(8);
    let notification_task = tokio::spawn(notify::listen(database.clone(), event_tx));
    // SIGHUP re-reads config.toml and applies the subset that can change at
    // runtime; environment-file changes still need a service restart (U-20).
    let mut hangup = hangup_signal()?;

    loop {
        tokio::select! {
            _ = shutdown_signal() => {
                event!(Level::INFO, "shutdown signal received");
                break;
            }
            _ = wait_hangup(&mut hangup) => {
                reload_config(
                    &state,
                    &mut config,
                    &mut bind,
                    &mut listeners,
                    &mut http3,
                    &mut metrics_task,
                    &mut ports,
                    &node,
                    &database,
                    &log_writer,
                )
                .await;
            }
            Some(event) = event_rx.recv() => {
                // Coalesce notifications that arrived while the last sync ran.
                let mut force = event == ConfigEvent::Changed;
                while let Ok(next) = event_rx.try_recv() {
                    force |= next == ConfigEvent::Changed;
                }

                let should_sync = if force {
                    true
                } else {
                    match sync::current_watermark(&database).await {
                        Ok(current) if current == watermark => {
                            event!(Level::DEBUG, "gateway configuration is up to date");
                            false
                        }
                        Ok(_) => true,
                        Err(error) => {
                            event!(Level::WARN, %error, "failed to read the configuration watermark");
                            false
                        }
                    }
                };

                if should_sync {
                    match sync::sync_once(&database, &state, &config.server.ports).await {
                        Ok((next_ports, next_watermark)) => {
                            metrics::record_sync_result(true);
                            ports = next_ports;
                            watermark = next_watermark;
                            if let Err(error) = listeners.reconcile(&ports, state.clone()) {
                                event!(
                                    Level::WARN,
                                    %error,
                                    "listener reconciliation failed; keeping the existing listeners"
                                );
                            }
                        }
                        Err(error) => {
                            metrics::record_sync_result(false);
                            event!(Level::WARN, %error, "configuration sync failed; keeping the previous configuration");
                        }
                    }
                }
            }
        }
    }

    // Stop accepting new TCP and QUIC connections, drain in-flight HTTP/TCP and
    // HTTP/3 requests (they share the in-flight counter), then flush logs before
    // marking the node offline.
    notification_task.abort();
    // Stop accepting new QUIC connections but keep existing streams alive so
    // they can finish inside the drain window.
    if let Some(http3) = http3.as_mut() {
        http3.stop_accepting();
    }
    let drain_secs = std::env::var("GATEWAY_DRAIN_TIMEOUT_SECS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(10)
        .clamp(1, 3600);
    let drained = listeners.shutdown(Duration::from_secs(drain_secs)).await;
    if !drained {
        event!(
            Level::WARN,
            "timed out draining in-flight connections; continuing shutdown"
        );
    }
    if let Some(http3) = http3 {
        http3.close();
        http3.abort();
    }
    health_task.abort();
    if let Some(task) = metrics_task {
        task.abort();
    }
    log_writer.shutdown().await;
    heartbeat.abort();
    cache_persist_task.abort();
    cache_invalidation_task.abort();
    match state.save_cache() {
        Ok(entries) => event!(
            Level::INFO,
            entries,
            "persistent cache snapshot saved during shutdown"
        ),
        Err(error) => event!(Level::WARN, %error, "failed to save the persistent cache snapshot"),
    }
    node.mark_offline(&database).await?;
    database.pool().close().await;

    Ok(())
}

fn spawn_heartbeat(database: shared::database::Database, node: NodeInfo) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(10));
        interval.tick().await;
        loop {
            interval.tick().await;
            if let Err(error) = node.heartbeat(&database).await {
                event!(Level::WARN, %error, "gateway heartbeat failed");
            }
        }
    })
}

#[cfg(unix)]
type HangupSignal = tokio::signal::unix::Signal;
#[cfg(not(unix))]
type HangupSignal = ();

#[cfg(unix)]
fn hangup_signal() -> anyhow::Result<HangupSignal> {
    tokio::signal::unix::signal(tokio::signal::unix::SignalKind::hangup())
        .context("failed to install the SIGHUP handler")
}

#[cfg(not(unix))]
fn hangup_signal() -> anyhow::Result<HangupSignal> {
    Ok(())
}

async fn wait_hangup(signal: &mut HangupSignal) {
    #[cfg(unix)]
    {
        signal.recv().await;
    }
    #[cfg(not(unix))]
    {
        let _ = signal;
        std::future::pending::<()>().await;
    }
}

#[allow(clippy::too_many_arguments)]
async fn reload_config(
    state: &Arc<AppState>,
    config: &mut Config,
    bind: &mut IpAddr,
    listeners: &mut Listeners,
    http3: &mut Option<Http3>,
    metrics_task: &mut Option<JoinHandle<()>>,
    ports: &mut BTreeSet<u16>,
    node: &NodeInfo,
    database: &shared::database::Database,
    access_writer: &access::AccessWriter,
) {
    let next = match Config::load() {
        Ok(config) => config,
        Err(error) => {
            event!(
                Level::WARN,
                %error,
                "failed to reload config.toml; keeping the current configuration"
            );
            return;
        }
    };
    let next_bind = match next.server.bind.parse::<IpAddr>() {
        Ok(bind) => bind,
        Err(error) => {
            event!(
                Level::WARN,
                %error,
                bind = %next.server.bind,
                "invalid [server].bind in the reloaded configuration; keeping the current bind"
            );
            return;
        }
    };
    // Keep ports contributed by websites while replacing the configured set.
    let old_config_ports: BTreeSet<u16> = config.server.ports.iter().copied().collect();
    let website_ports: BTreeSet<u16> = ports.difference(&old_config_ports).copied().collect();
    let next_ports: BTreeSet<u16> = next
        .server
        .ports
        .iter()
        .copied()
        .chain(website_ports)
        .collect();

    // Display identity and machine id are reloadable (U-20): a changed machine
    // id re-registers the gateway row instead of requiring a restart.
    match node.reload(&next.node, database).await {
        Ok(true) => event!(
            Level::INFO,
            machine_id = %node.machine_id(),
            "gateway machine id changed; old row marked offline and new row registered"
        ),
        Ok(false) => {}
        Err(error) => event!(Level::WARN, %error, "failed to apply the reloaded gateway identity"),
    }

    let next_access_file = next.server.access_log_file.as_deref().map(|path| {
        access::AccessFileConfig::new(
            path,
            next.server.access_log_max_bytes,
            next.server.access_log_keep_files,
        )
    });
    access_writer.configure_file(next_access_file);

    state.set_error_page_attribution(next.server.error_page_attribution);
    state.cache.set_max_size(next.server.cache_max_size_bytes);
    state
        .cache
        .set_l2_max_bytes(next.server.cache_dir_max_bytes);
    state.set_runtime_limits(
        next.server.max_header_bytes,
        next.server.max_request_body_bytes,
        next.server.max_response_body_bytes,
        next.server.connect_ports.clone(),
    );
    state.rate_limiter.update(next.server.rate_limit.clone());
    listeners.set_max_connections(next.server.max_connections);

    let profile = UpstreamTlsProfile {
        ca_file: next.upstream_tls.ca_file.as_deref().map(PathBuf::from),
        insecure: next.upstream_tls.insecure,
        native_roots: next.upstream_tls.native_roots,
    };
    if let Err(error) = state.apply_upstream_tls(profile) {
        event!(
            Level::WARN,
            %error,
            "failed to rebuild upstream TLS clients; keeping the previous default profile"
        );
    }

    let bind_changed = next_bind != *bind;
    let listener_result = if bind_changed {
        listeners
            .rebind(next_bind, &next_ports, state.clone())
            .await
    } else {
        listeners.reconcile(&next_ports, state.clone())
    };
    let listeners_ok = match listener_result {
        Ok(()) => {
            *bind = next_bind;
            *ports = next_ports;
            config.server.bind = next.server.bind.clone();
            config.server.ports = next.server.ports.clone();
            true
        }
        Err(error) => {
            event!(
                Level::WARN,
                %error,
                "listener reload failed; keeping the existing TCP bind/ports"
            );
            false
        }
    };

    let h3_changed = next.server.http3_ports != config.server.http3_ports
        || next.server.http3_max_concurrent_streams != config.server.http3_max_concurrent_streams
        || (bind_changed && listeners_ok);
    if h3_changed {
        if let Some(mut old) = http3.take() {
            old.stop_accepting();
            old.close();
            old.abort();
        }
        if next.server.http3_ports.is_empty() {
            state.set_alt_svc(None);
            config.server.http3_ports.clear();
        } else {
            match http3::spawn(
                *bind,
                &next.server.http3_ports,
                state.clone(),
                listeners.inflight(),
                listeners.connection_limiter(),
                next.server.http3_max_concurrent_streams,
            ) {
                Ok(server) => {
                    state.set_alt_svc(next.server.http3_ports.first().copied());
                    *http3 = Some(server);
                    config.server.http3_ports = next.server.http3_ports.clone();
                    config.server.http3_max_concurrent_streams =
                        next.server.http3_max_concurrent_streams;
                }
                Err(error) => {
                    state.set_alt_svc(None);
                    config.server.http3_ports.clear();
                    event!(
                        Level::WARN,
                        %error,
                        "failed to restart the HTTP/3 listener; HTTP/3 is disabled until the next successful reload"
                    );
                }
            }
        }
    }

    let metrics_changed = next.server.metrics_port != config.server.metrics_port
        || next.server.metrics_bind != config.server.metrics_bind;
    if metrics_changed {
        if let Some(port) = next.server.metrics_port {
            match next.server.metrics_bind.parse::<IpAddr>() {
                Ok(metrics_bind) => {
                    if let Some(task) = metrics_task.take() {
                        task.abort();
                    }
                    match metrics::spawn(metrics_bind, port, state.clone()).await {
                        Ok(task) => {
                            *metrics_task = Some(task);
                            config.server.metrics_port = Some(port);
                            config.server.metrics_bind = next.server.metrics_bind.clone();
                        }
                        Err(error) => {
                            event!(Level::WARN, %error, "failed to restart the metrics listener");
                        }
                    }
                }
                Err(error) => event!(
                    Level::WARN,
                    %error,
                    bind = %next.server.metrics_bind,
                    "invalid [server].metrics_bind; keeping the current metrics listener"
                ),
            }
        } else {
            if let Some(task) = metrics_task.take() {
                task.abort();
            }
            config.server.metrics_port = None;
            config.server.metrics_bind = next.server.metrics_bind.clone();
        }
    }

    state.set_cache_persistence(
        next.server.cache_persist_path.as_ref().map(PathBuf::from),
        next.server.cache_persist_interval_secs,
    );
    config.server.cache_persist_path = next.server.cache_persist_path.clone();
    config.server.cache_persist_interval_secs = next.server.cache_persist_interval_secs;
    config.server.cache_dir_max_bytes = next.server.cache_dir_max_bytes;
    config.server.access_log_file = next.server.access_log_file.clone();
    config.server.access_log_max_bytes = next.server.access_log_max_bytes;
    config.server.access_log_keep_files = next.server.access_log_keep_files;

    event!(
        Level::INFO,
        bind = %*bind,
        ports = ?config.server.ports,
        max_connections = next.server.max_connections,
        max_header_bytes = next.server.max_header_bytes,
        max_request_body_bytes = next.server.max_request_body_bytes,
        max_response_body_bytes = next.server.max_response_body_bytes,
        rate_limit_enabled = next.server.rate_limit.enabled,
        http3_ports = ?config.server.http3_ports,
        metrics_port = ?config.server.metrics_port,
        error_page_attribution = next.server.error_page_attribution,
        cache_max_size_bytes = next.server.cache_max_size_bytes,
        access_log_file = ?config.server.access_log_file,
        "gateway configuration reloaded (SIGHUP)"
    );
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};

        let mut terminate =
            signal(SignalKind::terminate()).expect("failed to install the SIGTERM handler");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = terminate.recv() => {}
        }
    }

    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}
