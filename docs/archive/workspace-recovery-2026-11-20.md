# WebGateway v2 — Workspace Recovery

> **Archived on 2026-12-02.** This is a historical snapshot from 2026-11-20.
> Branch names, commits, service state and test counts below are outdated.
> For the current state use [../issue-tracker.md](../issue-tracker.md),
> [../../CHANGELOG.md](../../CHANGELOG.md) and the source tree.

Snapshot: 2026-11-20 (UTC)
Workspace: /develop/rust/webgateway_v2

This document is the operational hand-off after a context reset. Read AGENT.md,
RECOVER.md and the latest file in .agents/ first, then use this page to restore
the environment without repeating earlier trial-and-error.

---

## 0. One-minute status

- Current branch: feat/connect-alt-svc
- Current commit: f6fe9a4 (feat(gateway): audit CONNECT and advertise HTTP/3 via Alt-Svc)
- Latest CI: success — https://github.com/TTBNetwork/webgateway/actions/runs/44674117764
- Local tests: gateway 37, dashboard 10, shared 14 unit + 3 integration
- Database: beta DB schema v6, test data emptied (users/websites/certificates/gateways/logs/stats = 0)
- Services: none running; test ports 13000/18080/18081/18443/24444 are free
- Working tree: user changes exist — AGENT.md modified, RECOVER.md untracked
- Default GitHub branch master is an old prototype commit (7ee8c9a); the Rust
  workspace is based on v2 (c34922e). Do not treat master as the current trunk.

---

## 1. Read first (in order)

1. AGENT.md — project rules. The latest uncommitted addition mentions:
   - DNSPod/Tencent credentials at .secrets/dnsprovider
   - GitHub token at .secrets/github_token (full permissions; PR/Issue allowed)
2. RECOVER.md — the user's short recovery note.
3. .agents/summary-context-*.md — latest summaries; start with the newest file.
4. ../issue-tracker.md — canonical backlog, severity and known limitations.
5. ../../CHANGELOG.md — chronological implementation record.
6. database.md, gateway.md, certificates.md, e2e-realtime.md — subsystem details.

Do not read the contents of .secrets, and never print, commit or upload them.

---

## 2. Git state and branch topology

- Remote: git@github.com:TTBNetwork/webgateway.git
- Current branch: feat/connect-alt-svc (tracks origin/feat/connect-alt-svc)
- Current HEAD: f6fe9a4
- Remote refs: 25 (including origin/master fetched locally)
- Rust base: origin/v2 = c34922e "chore: initialize v2 workspace and frontend scaffold"
- Default branch: master = 7ee8c9a "feat: add v2 partition table activation script and mock API"
- v2 is an ancestor of the current branch; all current work is stacked on top of v2.
- No merged trunk/PR stack: this is B-21 and the largest delivery risk.

Recent commits, newest first:

| Commit | Content |
|---|---|
| f6fe9a4 | CONNECT audit + port allowlist; HTTP/3 Alt-Svc |
| c335ce8 | request/response/connection limits; cache pre-check |
| 8f5f419 | TOTP replay/rate limit; graceful shutdown; access-log flush |
| 57c04e8 | docs: correct test counts |
| 2f20e41 | site/user CRUD; RBAC; JWT revocation |
| 0b7a82d | certificate docs / ACME vendor patches |
| 788678d | certificate panel forms |
| 105b1ca | certificate upload and ACME issuance |
| 1e7d348 | realtime E2E summary |
| 09d84cf | wss backends and WebSocket base paths |
| 0e0f889 | stats backfill and weekly partition maintenance |
| 38f941e | Nezha gRPC + MCSManager WebSocket E2E |

There are older stacked branches (database, gateway core/routing/proxy/notify/cache/
access-logs/upgrades/http3, upstream-tls, dashboard auth/panel, stats, certificates,
RBAC, reliability, limits). Do not assume a branch is merged just because its CI is green.

Working-tree warning:

- AGENT.md has uncommitted user edits (the two secret-related lines above).
- RECOVER.md is untracked and belongs to the user.
- Do not commit or revert these files without asking the user.
- This RECOVER-WORKSPACE.md file is also created untracked.

---

## 3. Environment and toolchain

- Rust: 1.100.0 (cargo 1.100.0)
- Node: v24.21.0
- pnpm: 12.14.0
- Build target: target/debug
- Rust workspace crates: crates/shared, dashboard/backend, gateway
- Vendored dependency: vendor/acmex (patched; see certificates.md)
- Frontend: dashboard/frontend (Vue 3 + Vite)

Required shell setup:

~~~bash
export CARGO_HOME=/develop/rust/webgateway_v2/.tools/cargo
export RUSTUP_HOME=/develop/rust/webgateway_v2/.tools/rustup
export PATH=/develop/rust/webgateway_v2/.tools/rustup/toolchains/stable-x86_64-unknown-linux-gnu/bin:$PATH

export NPM_CONFIG_CACHE=/develop/rust/webgateway_v2/.tools/npm-cache
~~~

Local helpers (ignored, not part of the repo):

- .tools/pq.py — PostgreSQL query helper; contains the beta DB URL. Use it but do
  not print the file or its credentials.
- .tools/tmp/ — prior probe scripts, certs, test JSON, cleanup SQL. Safe to delete
  when no tests are running.
- .tools/venv, .tools/pgsql, .tools/cargo, .tools/rustup, .tools/pnpm-* — cached tools.

Database (beta):

~~~text
host: 192.168.2.254:7777
database: webgateway_beta_v2
user: webgateway
password: stored in local .tools/pq.py / environment; not repeated here
~~~

Use:

~~~bash
export DATABASE_URL='postgres://webgateway:<password>@192.168.2.254:7777/webgateway_beta_v2'
~~~

If .tools/pq.py is unavailable, ask the user for the beta DB password; do not guess,
reuse a production password or commit it.

Current DB state at snapshot:

~~~text
schema = 6
users = 0
websites = 0
certificates = 0
gateways = 0
access logs and stats = 0
~~~

The schema was migrated by the dashboard; the gateway only waits for the master schema.

---

## 4. What has been implemented

Gateway:

- HTTP/1.1, HTTP/2 and HTTP/3 listeners; TLS/SNI certificate store; PROXY protocol.
- Routing by host, path, UA, query, method; weights and priority groups.
- Reverse proxy with WebSocket, gRPC and HTTP CONNECT.
- Cache (h1/h2), ETag/304 partly; response limits and chunked handling.
- Access logs to PostgreSQL; stats rollup is done by the dashboard/shared task.
- Notify-driven live config/certificate reload.
- Graceful shutdown: stop accept, drain HTTP/TCP up to 10s, flush access logs, mark offline.
- Limits: connections, headers, request/response bodies; CONNECT port allowlist.
- HTTP/3 Alt-Svc on TLS h1/h2 when http3_ports is configured.

Dashboard:

- TOTP login + per-user JWT; admin/user/view RBAC; token_version revocation.
- Site CRUD, user CRUD, gateway metadata update/delete, DNS provider management.
- Certificate upload and ACME issuance (ZeroSSL EAB path, Let's Encrypt fallback),
  renewal scheduler, DNSPod DNS-01.
- Panel pages: login, dashboard, sites, certificates, gateways, logs, users, settings.
- Stats scheduler, backfill, partitions, schema verification.

Database:

- Schema v6 (migration 0005 token_version, 0006 last_totp_step).
- Notify triggers on configuration/certificate tables.
- Stats partitions, watermark and rollup maintenance.

Certificates:

- Vendored acmex fixes documented in certificates.md.
- Real Let's Encrypt DNS-01 issuance was verified; ZeroSSL live EAB is still untested.
- Test domain constraints: atxa.top and prefixes such as {service}-test.atxa.top.

---

## 5. Restore the workspace

### 5.1 Check state

~~~bash
cd /develop/rust/webgateway_v2
git status --short --branch
git log --oneline -5
~~~

If HEAD is not feat/connect-alt-svc:

~~~bash
git checkout feat/connect-alt-svc
~~~

Do not switch to master for development.

### 5.2 Build

~~~bash
export CARGO_HOME=/develop/rust/webgateway_v2/.tools/cargo
export RUSTUP_HOME=/develop/rust/webgateway_v2/.tools/rustup
export PATH=/develop/rust/webgateway_v2/.tools/rustup/toolchains/stable-x86_64-unknown-linux-gnu/bin:$PATH

cargo build -p dashboard -p gateway
~~~

The first build can take a few minutes because vendor/acmex and quinn/h3 are compiled.

### 5.3 Start the dashboard

On an empty users table the dashboard creates a default admin. The TOTP secret is
printed once to the logs (or comes from DASHBOARD_ADMIN_TOTP_SECRET); save it.

~~~bash
export DATABASE_URL='postgres://webgateway:<password>@192.168.2.254:7777/webgateway_beta_v2'
export DASHBOARD_API_PORT=3000
export DASHBOARD_API_TOKEN='<local-service-token>'
export DASHBOARD_ADMIN_TOTP_SECRET='<base32-secret-or-leave-unset>'
export RUST_LOG='dashboard=info,shared=info'

./target/debug/dashboard
~~~

Notes:

- DASHBOARD_API_TOKEN is a service token that behaves as admin. Use a local value;
  do not reuse a production token.
- The dashboard binds 0.0.0.0:<port> (default 3000). The test setup used
  DASHBOARD_API_PORT=13000 when 3000 was unsuitable.
- The Vite dev proxy expects 127.0.0.1:3000. If you change the dashboard port,
  update dashboard/frontend/vite.config.ts as well.
- ACME/DNSPod work needs the local secrets wrapper:
  scripts/run-dashboard.sh sources scripts/source-dnsprovider.sh and then execs the
  dashboard. Use it instead of exporting values by hand.

Check:

~~~bash
curl -s http://127.0.0.1:3000/health
ss -lntp | grep 3000
~~~

### 5.4 Start a gateway

The gateway must not migrate; start the dashboard first and wait for schema v6.

~~~bash
export DATABASE_URL='postgres://webgateway:<password>@192.168.2.254:7777/webgateway_beta_v2'
export GATEWAY_PORTS=18080
export GATEWAY_NODE_NAME=recover-local
export GATEWAY_NODE_COUNTRY=CN
export GATEWAY_NODE_CITY=Shanghai
export GATEWAY_CONNECT_PORTS=18443
export RUST_LOG='gateway=info,shared=info'

./target/debug/gateway
~~~

Notes:

- GATEWAY_PORTS is a comma-separated TCP list. Ports 80/443 need root; use test ports.
- GATEWAY_CONNECT_PORTS is a port allowlist; default is 443,80. Empty list denies all.
- HTTP/3 needs GATEWAY_HTTP3_PORTS=... (UDP) and a reachable TLS certificate.
- A second gateway on the same host will conflict on machine_id/listening ports;
  use a distinct GATEWAY_NODE_NAME only if the machine_id is also distinct.

### 5.5 Start the panel in dev mode

~~~bash
cd /develop/rust/webgateway_v2/dashboard/frontend
export NPM_CONFIG_CACHE=/develop/rust/webgateway_v2/.tools/npm-cache
pnpm dev
~~~

node_modules is already present. If pnpm complains about a read-only /root cache,
the NPM_CONFIG_CACHE above is the fix; avoid deleting node_modules unless needed.

### 5.6 Stop safely

- Send SIGTERM to the gateway and let it drain (up to 10s); do not SIGKILL unless
  the process is stuck. It flushes access logs and marks the node offline.
- Send SIGTERM to the dashboard.
- Confirm with ss that the test ports are free.

~~~bash
kill -TERM <gateway_pid>
kill -TERM <dashboard_pid>
ss -lntp | grep -E '3000|18080|18443' || echo free
~~~

---

## 6. Tests and CI

~~~bash
# Rust
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
DATABASE_URL='postgres://webgateway:<password>@192.168.2.254:7777/webgateway_beta_v2' \
  cargo test --workspace

# Frontend
cd dashboard/frontend
pnpm run format:check
pnpm run lint:check
pnpm run type-check
pnpm run build
~~~

Current local counts (with beta DB available):

- gateway: 37 tests
- dashboard: 10 tests
- shared: 14 unit + 3 integration (2 database_init, 1 stats_rollup)
- frontend: format/lint/type-check/build pass on the latest UI changes

CI caveat:

- GitHub Actions runs fmt/clippy/unit tests/frontend build, but it does NOT run the
  real PostgreSQL/notify/stats E2E (U-31). A green CI does not prove DB behavior.
- Latest branch CI: https://github.com/TTBNetwork/webgateway/actions/runs/44674117764
- Push to the current branch; do not push test data or secrets.

---

## 7. Behavior changes and gotchas

- CONNECT is now restricted to [server].connect_ports (default 443,80). Existing
  tunnels to other ports need explicit configuration; empty list denies all.
- HTTP cache requires a parseable Content-Length <= min(cache.max_entry_size,
  max_response_body_bytes). Chunked/unknown-length responses stream uncached.
- Request bodies over max_request_body_bytes get 413 when Content-Length is known;
  chunked bodies are cut by Limited and can surface as 502/connection errors.
- HTTP/3 is still buffered, has no cache, no streaming and is not drained on shutdown.
- Alt-Svc is emitted only on TLS h1/h2 responses; h3 and plain HTTP do not add it.
- JWT logout/revoke bumps users.token_version; all sessions for that user are invalidated.
- TOTP last_totp_step is per user; a code can be used only once per step.
- Login limiter is in-process (5 failures / 5 min / 5 min lock); multi-instance
  deployments do not share counters.
- The panel "today" is still UTC-day based (B-14).
- The dashboard creates the default admin on an empty DB; the TOTP secret must be
  captured immediately.
- All server/database timestamps are UTC. Logs should stay English (no Chinese).

---

## 8. Secrets and safety

- .secrets/ is gitignored. Expected files per AGENT.md:
  - .secrets/dnsprovider — DNSPod/Tencent credentials, NAME = value format with spaces.
  - .secrets/github_token — GitHub token with broad permissions.
- At snapshot time the .secrets directory was empty. If secrets are missing, ask the
  user to restore them; do not invent or copy values from logs.
- Use scripts/source-dnsprovider.sh to load DNSPod values; it does not print them.
- Never cat/print/commit tokens, TOTP secrets, JWT secrets, certificate keys or ACME
  account keys. Do not paste them into issues/PRs either.
- Test only atxa.top and {service}-test.atxa.top; do not modify unrelated domains.
- Before any cleanup or delete, verify the target database and paths. The beta DB is
  safe to clean, production is not.

---

## 9. Open issues and next priorities

Canonical detail: ../issue-tracker.md. Summary:

| Priority | Item | Notes |
|---|---|---|
| P0 process | B-21 branch stack | 25 remote refs; no merged trunk/PR; merge before more features |
| P1 security | B-15/B-16/B-30/B-31 | JWT in localStorage, no CSP, plaintext secrets, static service token, no refresh/API keys |
| P1 gateway | B-04 / P-01 | h3 cache/streaming/drain; h3 connection/header limits not counted |
| P1 data | B-08/B-09/B-14 | stats total_ips/sizes, retention, UTC day, cache single-flight/HEAD/304/Vary |
| P1 certs | P-13 | ZeroSSL EAB untested, wildcard untested, one DNS provider/zone, plaintext keys |
| P2 | B-06/B-10/B-17/B-18/B-19/B-20 | log spill/metrics, upstream TLS roots, pagination, hardcoded version, upgrade bytes, ETag |
| P3 | U-31/U-32/U-34 | CI E2E, cargo audit, PostgreSQL 18 beta/uint128 compatibility |

Already fixed/verified: B-01, B-02, B-03, B-05, B-07, B-11 (global),
B-12, B-29, B-30 core (JWT revocation/RBAC). B-06 is partial.

Recommended next order:

1. B-21 — establish a merged trunk (v2 or a new main), run a full DB E2E after merging.
2. Security batch — CSP/HttpOnly-or-short-token, secret encryption, refresh token /
   per-user API key, service-token rotation, API error redaction.
3. Then either h3 cache/streaming/drain (B-04) or stats/cache accuracy (B-08/B-09/B-14).

Ask the user before merging, force-pushing, rewriting history or deleting branches.

---

## 10. Quick recovery checklist

1. cd /develop/rust/webgateway_v2
2. git status --short --branch; confirm HEAD feat/connect-alt-svc and inspect
   uncommitted AGENT.md / RECOVER.md before touching them.
3. Export CARGO_HOME/RUSTUP_HOME/PATH and NPM_CONFIG_CACHE.
4. export DATABASE_URL with the beta DB (password from local secrets, not this file).
5. python3 .tools/pq.py "SELECT version FROM schema_state" -> expect 6.
6. cargo build -p dashboard -p gateway.
7. Start dashboard; capture the one-time admin TOTP secret.
8. Start gateway with test ports; check /health and /api/summary.
9. Start pnpm dev in dashboard/frontend; open the Vite URL.
10. Run cargo fmt/clippy/tests and frontend checks before making changes.
11. Keep .secrets out of git; clean test data and stop processes when done.
12. If continuing work, read ../issue-tracker.md and pick the next priority; commit on a new branch.
