#!/usr/bin/env bash
# Hot-update the gateway binary inside a running Docker container.
#
# The gateway container must run gateway-supervisor as PID 1 (the current
# Docker entrypoint does this) and mount a writable host directory at
# /app/update. The update is a host-side atomic rename plus
# `docker kill --signal=USR2`; the container is never recreated.
#
# Usage:
#   scripts/hot-update-gateway-docker.sh <new-gateway-binary> [container]
#   scripts/hot-update-gateway-docker.sh --rollback [container]
#
# If container is omitted, the first running container with the Compose label
# com.docker.compose.service=gateway is used. The host binary directory is
# discovered from the container's /app/update bind mount.
set -Eeuo pipefail

DOCKER=${DOCKER:-docker}
WAIT_TIMEOUT=${HOT_UPDATE_WAIT_SECONDS:-30}
ROLLBACK=0
NEW_BIN=""
CONTAINER=""

usage() {
    cat <<'USAGE'
Usage: scripts/hot-update-gateway-docker.sh [options] [new-gateway-binary] [container]

  --rollback       restore gateway.previous and trigger another USR2
  --container ID   container ID/name (default: running Compose gateway service)
  -h, --help       show this help

Environment:
  DOCKER                     docker command (default: docker)
  HOT_UPDATE_WAIT_SECONDS    seconds to wait for the supervisor (default: 30)
USAGE
}

die() {
    printf '[docker-hot-update] ERROR: %s\n' "$*" >&2
    exit 1
}
log() {
    printf '[docker-hot-update] %s\n' "$*" >&2
}

while (($#)); do
    case "$1" in
        --rollback) ROLLBACK=1 ;;
        --container)
            [[ $# -ge 2 ]] || die "--container needs a value"
            CONTAINER=$2
            shift
            ;;
        -h|--help) usage; exit 0 ;;
        --*) die "unknown option: $1" ;;
        *)
            if [[ -z "$NEW_BIN" && "$ROLLBACK" == 0 ]]; then
                NEW_BIN=$1
            elif [[ -z "$CONTAINER" ]]; then
                CONTAINER=$1
            else
                die "unexpected argument: $1"
            fi
            ;;
    esac
    shift
done

if (( ROLLBACK == 0 )) && [[ -z "$NEW_BIN" ]]; then
    usage >&2
    exit 2
fi
command -v "$DOCKER" >/dev/null 2>&1 || die "docker command not found: $DOCKER"
if (( ROLLBACK == 0 )); then
    [[ -f "$NEW_BIN" ]] || die "new gateway binary not found: $NEW_BIN"
fi

if [[ -z "$CONTAINER" ]]; then
    CONTAINER=$("$DOCKER" ps --filter 'label=com.docker.compose.service=gateway' --format '{{.ID}}' | head -n1)
fi
[[ -n "$CONTAINER" ]] || die "cannot find a running gateway container; pass one explicitly"

running=$("$DOCKER" inspect -f '{{.State.Running}}' "$CONTAINER" 2>/dev/null || true)
[[ "$running" == "true" ]] || die "container $CONTAINER is not running"

host_pid=$("$DOCKER" inspect -f '{{.State.Pid}}' "$CONTAINER" 2>/dev/null || true)
[[ -n "$host_pid" && "$host_pid" != "0" ]] || die "cannot read container PID"
pid1=$(ps -p "$host_pid" -o args= 2>/dev/null || true)
if [[ "$pid1" != *gateway-supervisor* ]]; then
    die "container PID 1 is '$pid1', not gateway-supervisor; recreate the container once with the current image/compose before hot-updating"
fi

bin_dir=$("$DOCKER" inspect -f '{{range .Mounts}}{{if eq .Destination "/app/update"}}{{.Source}}{{end}}{{end}}' "$CONTAINER")
[[ -n "$bin_dir" ]] || die "container has no /app/update mount; add GATEWAY_BIN_DIR volume to the gateway service and recreate it once"
[[ -d "$bin_dir" ]] || die "host mount directory does not exist: $bin_dir"

staged="$bin_dir/.gateway.new.$$"
previous="$bin_dir/gateway.previous"
cleanup() { rm -f "$staged"; }
trap cleanup EXIT

restore_previous() {
    if [[ -f "$previous" ]]; then
        cp -a "$previous" "$staged"
        mv "$staged" "$bin_dir/gateway"
        log "restored gateway.previous"
    fi
}

if (( ROLLBACK == 1 )); then
    [[ -f "$previous" ]] || die "no gateway.previous in $bin_dir"
    log "rolling back to $previous"
    cp -a "$previous" "$staged"
else
    log "staging $NEW_BIN"
    install -m 0755 "$NEW_BIN" "$staged"
    if [[ -f "$bin_dir/gateway" ]]; then
        cp -a "$bin_dir/gateway" "$previous"
        log "saved current binary as gateway.previous"
    fi
fi
mv "$staged" "$bin_dir/gateway"

"$DOCKER" exec "$CONTAINER" test -x /app/update/gateway \
    || die "container cannot see an executable /app/update/gateway"

since=$(date -u +%Y-%m-%dT%H:%M:%SZ)
log "sending USR2 to $CONTAINER"
"$DOCKER" kill --signal=USR2 "$CONTAINER" >/dev/null \
    || { restore_previous; die "failed to signal the container"; }

deadline=$((SECONDS + WAIT_TIMEOUT))
while (( SECONDS < deadline )); do
    logs=$("$DOCKER" logs --since "$since" "$CONTAINER" 2>&1 || true)
    if grep -q 'hot update complete' <<<"$logs"; then
        log "hot update complete; new gateway is serving"
        exit 0
    fi
    if grep -q 'is ready; draining old' <<<"$logs"; then
        log "new gateway is serving; old process is draining in the background"
        exit 0
    fi
    if grep -q 'did not become ready' <<<"$logs"; then
        restore_previous
        die "new gateway did not become ready; old process is still serving (see docker logs $CONTAINER)"
    fi
    sleep 1
done

restore_previous
die "timed out waiting for 'hot update complete'; old process should still be serving (see docker logs $CONTAINER)"
