#!/usr/bin/env bash
# WebGateway deployment helper for the systemd host 192.168.2.8.
#
# Builds the release binaries and the panel locally, backs up the target,
# installs both with atomic swaps, restarts dashboard -> gateway, verifies the
# services and rolls back automatically if the post-install checks fail.
#
# Usage:
#   scripts/deploy-remote.sh                    # build + deploy panel and binaries
#   scripts/deploy-remote.sh --panel-only       # frontend only (no restart, no downtime)
#   scripts/deploy-remote.sh --binaries-only    # dashboard/gateway binaries only
#   scripts/deploy-remote.sh --no-build         # reuse target/release + frontend/dist
#   scripts/deploy-remote.sh --tests            # run Rust tests before deploying
#   scripts/deploy-remote.sh --dry-run          # print the plan and exit
#   scripts/deploy-remote.sh --status           # show the target state
#   scripts/deploy-remote.sh --rollback [TS]    # restore a backup (default: latest)
#
# Config (environment overrides):
#   TARGET_HOST=192.168.2.8   TARGET_USER=root
#   SSH_KEY=$HOME/.ssh/id_personal
#   SSH_OPTS=                 extra ssh options, e.g. "-o ProxyJump=..."
#   REMOTE_ROOT=/opt/webgateway
#   REMOTE_ETC=/etc/webgateway
#   REMOTE_PANEL_DIR=$REMOTE_ROOT/panel
#   REMOTE_BIN_DIR=$REMOTE_ROOT/bin
#   DASHBOARD_SERVICE=webgateway-dashboard
#   GATEWAY_SERVICE=webgateway-gateway
#
# Requirements: bash, cargo, pnpm, node, ssh, rsync, tar, sha256sum.
# Remote: systemd units above, wget, python3, tar, install.

set -Eeuo pipefail

ROOT_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
cd "$ROOT_DIR"
mkdir -p "$ROOT_DIR/.work/tmp"

TARGET_HOST=${TARGET_HOST:-192.168.2.8}
TARGET_USER=${TARGET_USER:-root}
SSH_KEY=${SSH_KEY:-$HOME/.ssh/id_personal}
SSH_OPTS=${SSH_OPTS:-}
REMOTE_ROOT=${REMOTE_ROOT:-/opt/webgateway}
REMOTE_ETC=${REMOTE_ETC:-/etc/webgateway}
REMOTE_PANEL_DIR=${REMOTE_PANEL_DIR:-$REMOTE_ROOT/panel}
REMOTE_BIN_DIR=${REMOTE_BIN_DIR:-$REMOTE_ROOT/bin}
DASHBOARD_SERVICE=${DASHBOARD_SERVICE:-webgateway-dashboard}
GATEWAY_SERVICE=${GATEWAY_SERVICE:-webgateway-gateway}

ACTION=deploy
BUILD=1
TESTS=0
PANEL=1
BINS=1
RESTART=1
RESTART_SET=0
DRY_RUN=0
KEEP=0
ROLLBACK_TS=""
STAGE=""
REMOTE_STAGE=""
REMOTE_STAGE_CREATED=0
REMOTE_SCRIPT=""
MNT_ARTIFACT=0
ASSET=""
SSH_ARGS=()
TARGET=""

if [[ -t 1 ]]; then
  C_RESET=$'\033[0m'
  C_BLUE=$'\033[1;34m'
  C_YELLOW=$'\033[1;33m'
  C_RED=$'\033[1;31m'
else
  C_RESET=""
  C_BLUE=""
  C_YELLOW=""
  C_RED=""
fi

log() { printf '%s[deploy]%s %s\n' "$C_BLUE" "$C_RESET" "$*"; }
warn() { printf '%s[warn]%s %s\n' "$C_YELLOW" "$C_RESET" "$*" >&2; }
die() { printf '%s[error]%s %s\n' "$C_RED" "$C_RESET" "$*" >&2; exit 1; }

usage() {
  cat <<'USAGE'
Usage: scripts/deploy-remote.sh [options]

  --no-build        reuse target/release and dashboard/frontend/dist
  --tests           run Rust tests before deploying
  --panel-only      deploy only the panel (no service restart by default)
  --binaries-only   deploy only the dashboard/gateway binaries
  --restart         force a restart even with --panel-only
  --no-restart      swap files without restarting services
  --dry-run         print the plan and exit without changing anything
  --keep            keep local/remote staging directories
  --status          show target service, health and backup state
  --rollback [TS]   restore a backup; TS defaults to the latest backup
  -h, --help        show this help

Environment overrides:
  TARGET_HOST, TARGET_USER, SSH_KEY, SSH_OPTS, REMOTE_ROOT, REMOTE_ETC,
  REMOTE_PANEL_DIR, REMOTE_BIN_DIR, DASHBOARD_SERVICE, GATEWAY_SERVICE.

Examples:
  scripts/deploy-remote.sh
  scripts/deploy-remote.sh --no-build --panel-only
  SSH_OPTS="-o ProxyJump=bastion" scripts/deploy-remote.sh --dry-run
  scripts/deploy-remote.sh --rollback 20261129T170327Z
USAGE
}

cleanup() {
  local rc=$?
  trap - EXIT
  if (( KEEP == 0 )); then
    if [[ -n "$STAGE" && -d "$STAGE" ]]; then
      rm -rf -- "$STAGE"
    fi
    if [[ -n "$REMOTE_SCRIPT" && -f "$REMOTE_SCRIPT" ]]; then
      rm -f -- "$REMOTE_SCRIPT"
    fi
    if (( REMOTE_STAGE_CREATED == 1 )) && [[ -n "$REMOTE_STAGE" ]] && (( ${#SSH_ARGS[@]} > 0 )); then
      ssh "${SSH_ARGS[@]}" "$TARGET" "rm -rf $(printf %q "$REMOTE_STAGE")" >/dev/null 2>&1 || true
    fi
  fi
  exit "$rc"
}
trap cleanup EXIT

require_cmd() {
  command -v "$1" >/dev/null 2>&1 || die "missing required command: $1"
}

validate_config() {
  [[ "$TARGET_HOST" =~ ^[A-Za-z0-9._:-]+$ ]] || die "invalid TARGET_HOST: $TARGET_HOST"
  [[ "$TARGET_USER" =~ ^[A-Za-z0-9._-]+$ ]] || die "invalid TARGET_USER: $TARGET_USER"
  [[ "$REMOTE_ROOT" =~ ^/[A-Za-z0-9._/-]+$ ]] || die "invalid REMOTE_ROOT: $REMOTE_ROOT"
  [[ "$REMOTE_ETC" =~ ^/[A-Za-z0-9._/-]+$ ]] || die "invalid REMOTE_ETC: $REMOTE_ETC"
  [[ "$REMOTE_PANEL_DIR" =~ ^/[A-Za-z0-9._/-]+$ ]] || die "invalid REMOTE_PANEL_DIR: $REMOTE_PANEL_DIR"
  [[ "$REMOTE_BIN_DIR" =~ ^/[A-Za-z0-9._/-]+$ ]] || die "invalid REMOTE_BIN_DIR: $REMOTE_BIN_DIR"
  [[ "$DASHBOARD_SERVICE" =~ ^[A-Za-z0-9_.@-]+$ ]] || die "invalid DASHBOARD_SERVICE"
  [[ "$GATEWAY_SERVICE" =~ ^[A-Za-z0-9_.@-]+$ ]] || die "invalid GATEWAY_SERVICE"
  [[ "$SSH_KEY" != *" "* ]] || die "SSH_KEY must not contain spaces"
  [[ "$REMOTE_PANEL_DIR" != "/" && "$REMOTE_BIN_DIR" != "/" ]] || die "refusing to use / as a deploy directory"
}

prepare_ssh() {
  SSH_ARGS=(
    -o BatchMode=yes
    -o ConnectTimeout=10
    -o ServerAliveInterval=15
    -o StrictHostKeyChecking=accept-new
  )
  if [[ -n "$SSH_KEY" ]]; then
    [[ -f "$SSH_KEY" ]] || die "SSH key not found: $SSH_KEY"
    SSH_ARGS+=(-i "$SSH_KEY")
  fi
  if [[ -n "$SSH_OPTS" ]]; then
    read -r -a extra_ssh <<<"$SSH_OPTS"
    SSH_ARGS+=("${extra_ssh[@]}")
  fi
  TARGET="${TARGET_USER}@${TARGET_HOST}"
  RSYNC_RSH="ssh ${SSH_ARGS[*]}"
}

ssh_run() {
  ssh "${SSH_ARGS[@]}" "$TARGET" "$@"
}

write_remote_script() {
  REMOTE_SCRIPT="$ROOT_DIR/.work/tmp/remote-install.$$.sh"
  mkdir -p "$ROOT_DIR/.work/tmp"
  cat >"$REMOTE_SCRIPT" <<'REMOTE_DEPLOY_SCRIPT'
#!/usr/bin/env bash
set -Eeuo pipefail

MODE=${MODE:-deploy}
ROOT=${ROOT:-/opt/webgateway}
ETC=${ETC:-/etc/webgateway}
PANEL_DIR=${PANEL_DIR:-$ROOT/panel}
BIN_DIR=${BIN_DIR:-$ROOT/bin}
DASH=${DASH:-webgateway-dashboard}
GW=${GW:-webgateway-gateway}
TS=${TS:-}
PANEL=${PANEL:-0}
BINS=${BINS:-0}
RESTART=${RESTART:-1}
ASSET=${ASSET:-}
STAGE=${STAGE:-}
COMMIT=${COMMIT:-unknown}
SINCE=${SINCE:-}
PORT=${PORT:-}
SWAPPED=0
ROLLING_BACK=0

log() { printf '[remote] %s\n' "$*"; }
warn() { printf '[remote] WARN: %s\n' "$*" >&2; }
die() {
  printf '[remote] ERROR: %s\n' "$*" >&2
  if [[ "$MODE" == deploy && "$SWAPPED" == 1 && "$ROLLING_BACK" == 0 ]]; then
    rollback_and_exit 1
  fi
  exit 1
}

rollback_and_exit() {
  local rc=${1:-1}
  trap - ERR
  set +e
  ROLLING_BACK=1
  printf '[remote] rolling back to backup %s\n' "$TS" >&2
  do_rollback
  exit "$rc"
}

on_err() {
  local rc=$?
  trap - ERR
  set +e
  if [[ "$MODE" == deploy && "$SWAPPED" == 1 && "$ROLLING_BACK" == 0 ]]; then
    ROLLING_BACK=1
    printf '[remote] command failed (exit %s); rolling back to %s\n' "$rc" "$TS" >&2
    do_rollback
  fi
  exit "$rc"
}
trap on_err ERR

resolve_port() {
  if [[ -z "$PORT" ]]; then
    PORT=$(sed -n 's/^DASHBOARD_API_PORT=//p' "$ETC/dashboard.env" 2>/dev/null | tail -n1)
  fi
  PORT=${PORT:-3000}
}

health_ok() {
  local body
  body=$(wget -qO- --timeout=2 "http://127.0.0.1:${PORT}/health" 2>/dev/null || true)
  printf '%s' "$body" | grep -q '"status":"ok"'
}

wait_health() {
  local timeout=${1:-45} deadline
  deadline=$((SECONDS + timeout))
  while (( SECONDS < deadline )); do
    if health_ok; then return 0; fi
    if ! systemctl is-active --quiet "$DASH"; then
      systemctl status "$DASH" --no-pager -l 2>&1 | tail -20 >&2 || true
      return 1
    fi
    sleep 1
  done
  return 1
}

gateway_ports() {
  local ports
  ports=$(sed -n 's/^GATEWAY_PORTS=//p' "$ETC/gateway.env" 2>/dev/null | tail -n1)
  printf '%s' "${ports:-80,443}"
}

wait_gateway() {
  local timeout=${1:-30} deadline ports
  ports=$(gateway_ports)
  deadline=$((SECONDS + timeout))
  while (( SECONDS < deadline )); do
    if ! systemctl is-active --quiet "$GW"; then return 1; fi
    if GW_PORTS="$ports" python3 - <<'PY'
import os, socket, sys
ports = [int(p) for p in os.environ["GW_PORTS"].split(",") if p.strip()]
for port in ports:
    sock = socket.socket()
    sock.settimeout(1)
    try:
        sock.connect(("127.0.0.1", port))
    except OSError:
        sys.exit(1)
    finally:
        sock.close()
PY
    then
      return 0
    fi
    sleep 1
  done
  return 1
}

verify_panel() {
  [[ -n "$ASSET" ]] || die "panel asset name is empty"
  grep -qF "$ASSET" "$PANEL_DIR/index.html" || die "panel index does not reference $ASSET"
  local body
  body=$(wget -qO- --timeout=3 "http://127.0.0.1:${PORT}/" 2>/dev/null || true)
  printf '%s' "$body" | grep -qF "$ASSET" || die "served panel does not reference $ASSET"
  log "panel verified: $ASSET"
}

verify_gateway() {
  local ports
  ports=$(gateway_ports)
  GW_PORTS="$ports" python3 - <<'PY'
import http.client, os, ssl, sys
ports = [int(p) for p in os.environ["GW_PORTS"].split(",") if p.strip()]
for port in ports:
    try:
        if port == 443:
            ctx = ssl._create_unverified_context()
            conn = http.client.HTTPSConnection("127.0.0.1", port, timeout=4, context=ctx)
        else:
            conn = http.client.HTTPConnection("127.0.0.1", port, timeout=4)
        conn.request("GET", "/", headers={"Host": "deploy.invalid"})
        response = conn.getresponse()
        response.read(64)
        print(f"[remote] gateway port {port}: HTTP {response.status}")
        if response.status >= 500:
            sys.exit(1)
    except Exception as exc:
        print(f"[remote] gateway port {port}: {exc}", file=sys.stderr)
        sys.exit(1)
PY
}

check_env() {
  [[ -f "$ETC/dashboard.env" ]] || die "missing $ETC/dashboard.env"
  [[ -f "$ETC/gateway.env" ]] || die "missing $ETC/gateway.env"
  local k1 k2 h1 h2 static
  k1=$(sed -n 's/^SECRET_ENCRYPTION_KEY=//p' "$ETC/dashboard.env" | tail -n1)
  k2=$(sed -n 's/^SECRET_ENCRYPTION_KEY=//p' "$ETC/gateway.env" | tail -n1)
  [[ -n "$k1" ]] || die "SECRET_ENCRYPTION_KEY is missing from dashboard.env"
  [[ -n "$k2" ]] || die "SECRET_ENCRYPTION_KEY is missing from gateway.env"
  h1=$(printf '%s' "$k1" | sha256sum | cut -d' ' -f1)
  h2=$(printf '%s' "$k2" | sha256sum | cut -d' ' -f1)
  [[ "$h1" == "$h2" ]] || die "SECRET_ENCRYPTION_KEY differs between dashboard.env and gateway.env"
  static=$(sed -n 's/^DASHBOARD_STATIC_DIR=//p' "$ETC/dashboard.env" | tail -n1)
  if [[ -n "$static" && "$static" != "$PANEL_DIR" ]]; then
    die "DASHBOARD_STATIC_DIR=$static does not match PANEL_DIR=$PANEL_DIR (set REMOTE_PANEL_DIR)"
  fi
  if [[ -z "$static" ]]; then
    warn "DASHBOARD_STATIC_DIR is empty; make sure another web server serves $PANEL_DIR"
  fi
}

precheck() {
  [[ -d "$ROOT" ]] || die "remote root does not exist: $ROOT"
  [[ -d "$BIN_DIR" ]] || die "remote bin dir does not exist: $BIN_DIR"
  systemctl cat "$DASH" >/dev/null 2>&1 || die "missing systemd unit: $DASH"
  systemctl cat "$GW" >/dev/null 2>&1 || die "missing systemd unit: $GW"
  command -v python3 >/dev/null 2>&1 || die "python3 is required on the target"
  command -v wget >/dev/null 2>&1 || die "wget is required on the target"
  command -v tar >/dev/null 2>&1 || die "tar is required on the target"
  check_env
  resolve_port
}

backup() {
  local b
  BK="$ROOT/backup/$TS"
  mkdir -p "$BK" || die "cannot create backup dir $BK"
  if [[ "$BINS" == 1 ]]; then
    for b in dashboard gateway webgateway-mnt gateway-supervisor; do
      if [[ -f "$BIN_DIR/$b" ]]; then
        cp -a "$BIN_DIR/$b" "$BK/$b" || die "failed to back up $b"
      fi
    done
  fi
  if [[ "$PANEL" == 1 && -d "$PANEL_DIR" ]]; then
    tar -C "$(dirname "$PANEL_DIR")" -czf "$BK/panel.tar.gz" "$(basename "$PANEL_DIR")" \
      || die "failed to back up the panel"
  fi
  cp -a "$ETC/dashboard.env" "$BK/dashboard.env" || die "failed to back up dashboard.env"
  cp -a "$ETC/gateway.env" "$BK/gateway.env" || die "failed to back up gateway.env"
  chmod 600 "$BK"/*.env
  (
    cd "$BK"
    sha256sum dashboard gateway webgateway-mnt gateway-supervisor panel.tar.gz dashboard.env gateway.env \
      2>/dev/null >SHA256SUMS || true
  )
  printf '%s\n' "$TS" >"$ROOT/backup/LAST"
  log "backup written to $BK"
}

install_panel() {
  local group
  [[ -f "$STAGE/panel.tar.gz" ]] || die "staged panel.tar.gz is missing"
  group=$(stat -c %G "$PANEL_DIR" 2>/dev/null || echo root)
  rm -rf "$PANEL_DIR.new"
  mkdir -p "$PANEL_DIR.new"
  tar -C "$PANEL_DIR.new" -xzf "$STAGE/panel.tar.gz" || die "failed to extract the panel"
  chown -R "root:$group" "$PANEL_DIR.new" || die "failed to set panel ownership"
  find "$PANEL_DIR.new" -type d -exec chmod 755 {} + || die "failed to set panel directory modes"
  find "$PANEL_DIR.new" -type f -exec chmod 644 {} + || die "failed to set panel file modes"
  rm -rf "$PANEL_DIR.old-$TS"
  if [[ -e "$PANEL_DIR" ]]; then
    mv "$PANEL_DIR" "$PANEL_DIR.old-$TS" || die "failed to move the old panel"
  fi
  mv "$PANEL_DIR.new" "$PANEL_DIR" || die "failed to install the new panel"
  log "panel installed"
}

install_bins() {
  local b src group
  for b in dashboard gateway; do
    src="$STAGE/$b"
    [[ -f "$src" ]] || die "staged $b is missing"
    group=$(stat -c %G "$BIN_DIR/$b" 2>/dev/null || echo root)
    install -m 0755 -o root -g "$group" "$src" "$BIN_DIR/$b.new" || die "failed to install $b"
    mv "$BIN_DIR/$b.new" "$BIN_DIR/$b" || die "failed to activate $b"
  done
  if [[ -f "$STAGE/webgateway-mnt" ]]; then
    group=$(stat -c %G "$BIN_DIR/webgateway-mnt" 2>/dev/null || echo root)
    install -m 0755 -o root -g "$group" "$STAGE/webgateway-mnt" "$BIN_DIR/webgateway-mnt.new" \
      || die "failed to install webgateway-mnt"
    mv "$BIN_DIR/webgateway-mnt.new" "$BIN_DIR/webgateway-mnt" \
      || die "failed to activate webgateway-mnt"
  fi
  if [[ -f "$STAGE/gateway-supervisor" ]]; then
    group=$(stat -c %G "$BIN_DIR/gateway-supervisor" 2>/dev/null \
      || stat -c %G "$BIN_DIR/gateway" 2>/dev/null || echo root)
    install -m 0755 -o root -g "$group" "$STAGE/gateway-supervisor" "$BIN_DIR/gateway-supervisor.new" \
      || die "failed to install gateway-supervisor"
    mv "$BIN_DIR/gateway-supervisor.new" "$BIN_DIR/gateway-supervisor" \
      || die "failed to activate gateway-supervisor"
  fi
  log "binaries installed"
}

restart_services() {
  systemctl restart "$DASH" || die "failed to restart $DASH"
  wait_health 45 || die "$DASH did not become healthy"
  if [[ "$BINS" == 1 ]]; then
    local reload
    reload=$(systemctl show "$GW" -p ExecReload --value 2>/dev/null || true)
    if [[ -n "$reload" ]]; then
      log "reloading $GW (gateway hot update)"
      systemctl reload "$GW" || {
        warn "reload failed; falling back to a full restart"
        systemctl restart "$GW" || die "failed to restart $GW"
      }
    else
      log "$GW has no ExecReload; restarting it"
      systemctl restart "$GW" || die "failed to restart $GW"
    fi
    wait_gateway 30 || die "$GW did not start listening"
  fi
  log "services updated"
}

do_rollback() {
  local bk="$ROOT/backup/$TS" has_bins=0 has_panel=0 b group parent name
  [[ -d "$bk" ]] || die "backup not found: $bk"
  [[ -f "$bk/panel.tar.gz" ]] && has_panel=1
  if [[ -f "$bk/dashboard" || -f "$bk/gateway" ]]; then
    has_bins=1
  fi
  if (( has_bins == 0 && has_panel == 0 )); then
    die "backup $bk contains no deployable artifacts"
  fi
  if (( has_bins == 1 )); then
    systemctl stop "$GW" 2>/dev/null || true
    systemctl stop "$DASH" 2>/dev/null || true
  fi
  if (( has_panel == 1 )); then
    parent=$(dirname "$PANEL_DIR")
    name=$(basename "$PANEL_DIR")
    group=$(stat -c %G "$PANEL_DIR" 2>/dev/null || echo root)
    rm -rf "$PANEL_DIR"
    tar -C "$parent" -xzf "$bk/panel.tar.gz" || die "failed to restore the panel"
    chown -R "root:$group" "$PANEL_DIR" || die "failed to restore panel ownership"
    find "$PANEL_DIR" -type d -exec chmod 755 {} + || true
    find "$PANEL_DIR" -type f -exec chmod 644 {} + || true
  fi
  for b in dashboard gateway webgateway-mnt gateway-supervisor; do
    if [[ -f "$bk/$b" ]]; then
      group=$(stat -c %G "$BIN_DIR/$b" 2>/dev/null || echo root)
      install -m 0755 -o root -g "$group" "$bk/$b" "$BIN_DIR/$b" \
        || die "failed to restore $b"
    fi
  done
  if (( has_bins == 1 )); then
    systemctl start "$DASH" || die "failed to start $DASH"
    wait_health 45 || die "$DASH is not healthy after rollback"
    systemctl start "$GW" || die "failed to start $GW"
    wait_gateway 30 || die "$GW is not listening after rollback"
  else
    wait_health 20 || die "$DASH is not healthy after panel rollback"
  fi
  log "rollback complete (backup $TS)"
}

verify() {
  health_ok || die "health endpoint is not ok"
  if [[ "$PANEL" == 1 ]]; then verify_panel; fi
  if [[ "$BINS" == 1 ]]; then verify_gateway; fi
  systemctl is-active --quiet "$DASH" || die "$DASH is not active"
  systemctl is-active --quiet "$GW" || die "$GW is not active"
  if [[ -n "$SINCE" ]]; then
    local errors
    errors=$(journalctl -u "$DASH" -u "$GW" --since "@$SINCE" --no-pager 2>/dev/null \
      | grep -E ' ERROR |panicked' || true)
    if [[ -n "$errors" ]]; then
      warn "new ERROR/panic lines in the journal (not fatal):"
      printf '%s\n' "$errors" >&2
    fi
  fi
  log "verification passed"
}

do_deploy() {
  [[ -n "$TS" ]] || die "TS is required"
  log "deploying commit $COMMIT (panel=$PANEL binaries=$BINS restart=$RESTART)"
  precheck
  backup
  # From here on any failure (panel/binaries/restart/verify) must roll back.
  SWAPPED=1
  if [[ "$PANEL" == 1 ]]; then install_panel; fi
  if [[ "$BINS" == 1 ]]; then install_bins; fi
  if [[ "$RESTART" == 1 ]]; then restart_services; fi
  verify
  log "deployment complete; backup: $ROOT/backup/$TS"
}

case "$MODE" in
  deploy) do_deploy ;;
  rollback)
    [[ -n "$TS" ]] || die "TS is required for rollback"
    precheck
    do_rollback
    ;;
  *) die "unknown mode: $MODE" ;;
esac
REMOTE_DEPLOY_SCRIPT
  chmod 0700 "$REMOTE_SCRIPT"
}

build_artifacts() {
  if (( BINS == 1 )); then
    require_cmd cargo
    log "building Rust release binaries (dashboard, gateway, webgateway-mnt)"
    cargo build --release --locked -p dashboard -p gateway -p webgateway-mnt
  fi
  if (( PANEL == 1 )); then
    require_cmd pnpm
    if [[ ! -x dashboard/frontend/node_modules/.bin/vite ]]; then
      log "installing frontend dependencies"
      ( cd dashboard/frontend && pnpm install --frozen-lockfile )
    fi
    log "building panel"
    ( cd dashboard/frontend && pnpm run build )
  fi
}

run_tests() {
  require_cmd cargo
  log "running Rust tests"
  cargo test --release --locked -p shared -p dashboard -p gateway
}

check_artifacts() {
  if (( BINS == 1 )); then
    [[ -x target/release/dashboard ]] || die "missing target/release/dashboard (run without --no-build)"
    [[ -x target/release/gateway ]] || die "missing target/release/gateway (run without --no-build)"
    [[ -f scripts/gateway-supervisor.sh ]] || die "missing scripts/gateway-supervisor.sh"
    if [[ -x target/release/webgateway-mnt ]]; then
      MNT_ARTIFACT=1
    fi
  fi
  if (( PANEL == 1 )); then
    [[ -f dashboard/frontend/dist/index.html ]] || die "missing dashboard/frontend/dist (run without --no-build)"
    ASSET=$(grep -oE 'assets/index-[A-Za-z0-9_-]+\.js' dashboard/frontend/dist/index.html | head -n1 || true)
    [[ -n "$ASSET" ]] || die "cannot find a hashed JS asset in dashboard/frontend/dist/index.html"
  fi
}

stage_artifacts() {
  local timestamp=$1
  local -a files=()
  STAGE=$(mktemp -d "$ROOT_DIR/.work/tmp/deploy.XXXXXX")
  if (( PANEL == 1 )); then
    tar -C dashboard/frontend/dist -czf "$STAGE/panel.tar.gz" .
    files+=(panel.tar.gz)
  fi
  if (( BINS == 1 )); then
    cp target/release/dashboard "$STAGE/dashboard"
    cp target/release/gateway "$STAGE/gateway"
    cp scripts/gateway-supervisor.sh "$STAGE/gateway-supervisor"
    files+=(dashboard gateway gateway-supervisor)
    if (( MNT_ARTIFACT == 1 )); then
      cp target/release/webgateway-mnt "$STAGE/webgateway-mnt"
      files+=(webgateway-mnt)
    fi
  fi
  ( cd "$STAGE" && sha256sum "${files[@]}" >SHA256SUMS )
  log "staged artifacts for $timestamp"
}

preflight_remote() {
  log "checking target $TARGET"
  ssh_run "test -d '$REMOTE_ROOT' && test -d '$REMOTE_BIN_DIR' && systemctl cat '$DASHBOARD_SERVICE' >/dev/null 2>&1 && systemctl cat '$GATEWAY_SERVICE' >/dev/null 2>&1 && command -v python3 >/dev/null 2>&1 && command -v wget >/dev/null 2>&1 && command -v tar >/dev/null 2>&1" \
    || die "remote preflight failed (dirs, units, python3, wget, tar)"
  local avail
  avail=$(ssh_run "df -Pk '$REMOTE_ROOT' | awk 'NR==2 {print \$4}'")
  [[ "$avail" =~ ^[0-9]+$ ]] || die "cannot read free space on target"
  if (( avail < 150000 )); then
    die "target has only ${avail} KiB free under $REMOTE_ROOT; need at least 150 MiB"
  fi
  log "target has $(( avail / 1024 )) MiB free"
}

upload_artifacts() {
  REMOTE_STAGE="/tmp/webgateway-deploy-${TS}-$$"
  log "uploading artifacts to $TARGET:$REMOTE_STAGE"
  ssh_run "rm -rf $(printf %q "$REMOTE_STAGE") && mkdir -m 700 -p $(printf %q "$REMOTE_STAGE")" \
    || die "cannot create remote staging directory"
  REMOTE_STAGE_CREATED=1
  rsync -a -e "$RSYNC_RSH" "$STAGE"/ "$TARGET:$REMOTE_STAGE/" \
    || die "rsync failed"
  ssh_run "cd $(printf %q "$REMOTE_STAGE") && sha256sum -c SHA256SUMS" \
    || die "artifact checksum verification failed"
}

remote_cmd_prefix() {
  local mode=$1
  local -a assignments=(
    "MODE=$mode"
    "ROOT=$REMOTE_ROOT"
    "ETC=$REMOTE_ETC"
    "PANEL_DIR=$REMOTE_PANEL_DIR"
    "BIN_DIR=$REMOTE_BIN_DIR"
    "DASH=$DASHBOARD_SERVICE"
    "GW=$GATEWAY_SERVICE"
    "TS=$TS"
  )
  if [[ "$mode" == deploy ]]; then
    assignments+=(
      "PANEL=$PANEL"
      "BINS=$BINS"
      "RESTART=$RESTART"
      "ASSET=$ASSET"
      "STAGE=$REMOTE_STAGE"
      "COMMIT=$GIT_COMMIT"
      "SINCE=$SINCE"
    )
  fi
  local item prefix=""
  for item in "${assignments[@]}"; do
    prefix+="$(printf '%q' "$item") "
  done
  printf '%s' "$prefix"
}

run_remote_installer() {
  local mode=$1 prefix
  prefix=$(remote_cmd_prefix "$mode")
  log "running remote installer ($mode)"
  ssh "${SSH_ARGS[@]}" "$TARGET" "${prefix}bash -s" <"$REMOTE_SCRIPT"
}

print_plan() {
  local what="" restart=""
  log "target:        $TARGET"
  log "root:          $REMOTE_ROOT"
  log "panel:         $REMOTE_PANEL_DIR"
  log "binaries:      $REMOTE_BIN_DIR"
  log "components:    panel=$PANEL binaries=$BINS restart=$RESTART"
  log "build:         $BUILD tests: $TESTS"
  log "commit:        $GIT_COMMIT$([[ "$GIT_DIRTY" == 1 ]] && printf ' (dirty)')"
  if (( BUILD == 1 )); then
    if (( BINS == 1 )); then what="release binaries"; fi
    if (( PANEL == 1 )); then
      if [[ -n "$what" ]]; then what+=" and the panel"; else what="the panel"; fi
    fi
    log "would build $what"
  else
    log "would reuse existing target/release and frontend/dist artifacts"
  fi
  if (( RESTART == 1 )); then
    restart="dashboard"
    if (( BINS == 1 )); then restart+=" then gateway (reload when ExecReload is set)"; fi
    log "would back up to $REMOTE_ROOT/backup/$TS and update $restart after swapping files"
  else
    log "would back up to $REMOTE_ROOT/backup/$TS and swap files without restarting services"
  fi
  log "dry run: no build, upload, or restart performed"
}

print_status() {
  local prefix
  prefix=$(printf 'ROOT=%q ETC=%q PANEL_DIR=%q BIN_DIR=%q DASH=%q GW=%q ' \
    "$REMOTE_ROOT" "$REMOTE_ETC" "$REMOTE_PANEL_DIR" "$REMOTE_BIN_DIR" "$DASHBOARD_SERVICE" "$GATEWAY_SERVICE")
  ssh "${SSH_ARGS[@]}" "$TARGET" "${prefix}bash -s" <<'STATUS_SCRIPT'
set -euo pipefail
echo "host: $(hostname) ($(date -u +%Y-%m-%dT%H:%M:%SZ))"
echo "dashboard: $(systemctl is-active "$DASH" 2>/dev/null || true)"
echo "gateway:   $(systemctl is-active "$GW" 2>/dev/null || true)"
port=$(sed -n 's/^DASHBOARD_API_PORT=//p' "$ETC/dashboard.env" 2>/dev/null | tail -n1 || true)
port=${port:-3000}
if wget -qO- --timeout=3 "http://127.0.0.1:${port}/health" 2>/dev/null; then
  echo
else
  echo "health: unavailable"
fi
echo "panel asset: $(grep -oE 'assets/index-[A-Za-z0-9_-]+\.(js|css)' "$PANEL_DIR/index.html" | head -n1 || echo missing)"
sha256sum "$BIN_DIR/dashboard" "$BIN_DIR/gateway" "$BIN_DIR/gateway-supervisor" 2>/dev/null || true
echo "last backup: $(cat "$ROOT/backup/LAST" 2>/dev/null || echo none)"
ls -1 "$ROOT/backup" 2>/dev/null | tail -n5 || true
STATUS_SCRIPT
}

main() {
  while (($#)); do
    case "$1" in
      --no-build) BUILD=0 ;;
      --tests) TESTS=1 ;;
      --panel-only) PANEL=1; BINS=0 ;;
      --binaries-only) BINS=1; PANEL=0 ;;
      --no-restart) RESTART=0; RESTART_SET=1 ;;
      --restart) RESTART=1; RESTART_SET=1 ;;
      --dry-run) DRY_RUN=1 ;;
      --keep) KEEP=1 ;;
      --status) ACTION=status ;;
      --rollback)
        ACTION=rollback
        if (($# >= 2)) && [[ "$2" != -* ]]; then
          ROLLBACK_TS=$2
          shift
        fi
        ;;
      -h|--help) usage; exit 0 ;;
      *) die "unknown option: $1 (see --help)" ;;
    esac
    shift
  done

  if (( PANEL == 1 && BINS == 0 && RESTART_SET == 0 )); then
    RESTART=0
  fi
  validate_config
  prepare_ssh

  if [[ "$ACTION" != status ]]; then
    if command -v flock >/dev/null 2>&1; then
      exec 9>"$ROOT_DIR/.work/.compose.lock"
      flock -n 9 || die "another deployment is already running (lock: $ROOT_DIR/.work/.compose.lock)"
    fi
  fi

  if [[ "$ACTION" == status ]]; then
    print_status
    exit 0
  fi

  TS=$(date -u +%Y%m%dT%H%M%SZ)
  SINCE=$(date -u +%s)
  GIT_COMMIT=$(git rev-parse --short HEAD 2>/dev/null || echo unknown)
  GIT_DIRTY=0
  if [[ -n "$(git status --porcelain --untracked-files=no 2>/dev/null || true)" ]]; then
    GIT_DIRTY=1
  fi

  if [[ "$ACTION" == rollback ]]; then
    if [[ -z "$ROLLBACK_TS" ]]; then
      ROLLBACK_TS=$(ssh_run "ls -1 '$REMOTE_ROOT/backup' 2>/dev/null | grep -E '^[0-9]{8}T[0-9]{6}Z$' | sort | tail -n1" || true)
      [[ -n "$ROLLBACK_TS" ]] || die "no timestamped backup found under $REMOTE_ROOT/backup"
    fi
    [[ "$ROLLBACK_TS" =~ ^[0-9]{8}T[0-9]{6}Z$ ]] || die "invalid backup timestamp: $ROLLBACK_TS"
    TS=$ROLLBACK_TS
    if (( DRY_RUN == 1 )); then
      log "would roll back $TARGET to $REMOTE_ROOT/backup/$TS"
      exit 0
    fi
    write_remote_script
    warn "rolling back $TARGET to backup $TS (services will restart)"
    run_remote_installer rollback
    log "rollback finished"
    exit 0
  fi

  if (( BUILD == 1 )); then
    require_cmd cargo
    require_cmd pnpm
    require_cmd node
  fi
  require_cmd ssh
  require_cmd rsync
  require_cmd tar
  require_cmd sha256sum
  require_cmd git

  if [[ "$GIT_DIRTY" == 1 ]]; then
    warn "working tree has uncommitted tracked changes; deploying $GIT_COMMIT + working tree"
  fi

  if (( DRY_RUN == 1 )); then
    if (( BUILD == 0 )); then
      check_artifacts
    fi
    print_plan
    exit 0
  fi

  preflight_remote

  if (( BUILD == 1 )); then
    build_artifacts
  fi
  if (( TESTS == 1 )); then
    run_tests
  fi
  check_artifacts
  stage_artifacts "$TS"
  upload_artifacts
  write_remote_script
  if ! run_remote_installer deploy; then
    warn "deployment failed (post-swap failures are rolled back automatically)"
    if ssh_run "test -d $(printf %q "$REMOTE_ROOT/backup/$TS")" 2>/dev/null; then
      warn "backup on target: $REMOTE_ROOT/backup/$TS"
    else
      warn "no backup was created; the target was not modified"
    fi
    exit 1
  fi
  log "deployed $TS to $TARGET"
}

main "$@"
