#!/usr/bin/env bash
# Supervise one gateway child and hot-swap it on SIGUSR2.
#
# Usage:
#   gateway-supervisor [path-to-gateway-binary]
#
# systemd:
#   ExecStart=/opt/webgateway/bin/gateway-supervisor /opt/webgateway/bin/gateway
#   ExecReload=/bin/kill -USR2 $MAINPID
#
# On SIGUSR2 the supervisor:
#   1. starts a new gateway with GATEWAY_HOT_UPDATE=1 and a ready-file,
#   2. waits until it has bound every listener and finished the initial sync,
#   3. sends SIGTERM to the old gateway and waits for its drain,
#   4. keeps the new process if it became ready; otherwise kills it and keeps
#      the old process running.
#
# The first switch from a gateway that does not use SO_REUSEPORT yet needs one
# cold restart. After that, TCP listeners can be shared by the old and new
# process. HTTP/3 (QUIC) sockets are not handed over; if GATEWAY_HTTP3_PORTS is
# set the supervisor refuses to hot-update rather than silently dropping QUIC
# connections.
set -Eeuo pipefail

BIN=${1:-${GATEWAY_BIN:-/opt/webgateway/bin/gateway}}
READY_TIMEOUT=${HOT_UPDATE_READY_TIMEOUT:-30}
DRAIN_TIMEOUT=${HOT_UPDATE_DRAIN_TIMEOUT:-360}
RESTART_DELAY=${GATEWAY_RESTART_DELAY:-3}

CHILD_PID=""
READY_FILE=""
STOPPING=0
UPDATING=0

log() { printf '[gateway-supervisor] %s\n' "$*" >&2; }

start_child() {
    local mode=$1
    local bin=$BIN
    # Docker mounts the replaceable binary at /app/update/gateway. Re-resolve
    # it on every start so a binary dropped into the mount is picked up by the
    # next hot update without recreating the container.
    if [[ -n "${GATEWAY_UPDATE_BIN:-}" && -x "${GATEWAY_UPDATE_BIN}" ]]; then
        bin=$GATEWAY_UPDATE_BIN
    fi
    local ready
    ready=$(mktemp "${TMPDIR:-/tmp}/wg-gateway-ready.XXXXXX")
    rm -f "$ready"
    READY_FILE=$ready
    GATEWAY_READY_FILE="$ready" \
        GATEWAY_HOT_UPDATE="$mode" \
        GATEWAY_DRAIN_TIMEOUT_SECS="${GATEWAY_DRAIN_TIMEOUT_SECS:-300}" \
        "$bin" &
    CHILD_PID=$!
    log "started pid=$CHILD_PID hot_update=$mode bin=$bin"
}

wait_ready() {
    local pid=$1
    local deadline=$((SECONDS + READY_TIMEOUT))
    while (( SECONDS < deadline )); do
        if ! kill -0 "$pid" 2>/dev/null; then
            return 1
        fi
        if [[ -s "$READY_FILE" ]]; then
            return 0
        fi
        sleep 0.2
    done
    return 1
}

hot_update() {
    if (( STOPPING )); then
        return 0
    fi
    if (( UPDATING )); then
        log "hot update already in progress"
        return 0
    fi
    if [[ -n "${GATEWAY_HTTP3_PORTS:-}" ]]; then
        log "GATEWAY_HTTP3_PORTS is set; refusing hot update (QUIC sockets are not handed over)"
        return 1
    fi

    UPDATING=1
    local old_pid=$CHILD_PID
    local old_ready=$READY_FILE
    log "hot update requested for pid=$old_pid"
    start_child 1
    local new_pid=$CHILD_PID

    if ! wait_ready "$new_pid"; then
        log "new pid=$new_pid did not become ready; keeping old pid=$old_pid"
        kill -TERM "$new_pid" 2>/dev/null || true
        wait "$new_pid" 2>/dev/null || true
        rm -f "$READY_FILE"
        CHILD_PID=$old_pid
        READY_FILE=$old_ready
        UPDATING=0
        return 1
    fi

    log "new pid=$new_pid is ready; draining old pid=$old_pid"
    kill -TERM "$old_pid" 2>/dev/null || true
    local deadline=$((SECONDS + DRAIN_TIMEOUT))
    while kill -0 "$old_pid" 2>/dev/null && (( SECONDS < deadline )); do
        sleep 0.2
    done
    if kill -0 "$old_pid" 2>/dev/null; then
        log "old pid=$old_pid did not drain in ${DRAIN_TIMEOUT}s; killing it"
        kill -KILL "$old_pid" 2>/dev/null || true
    fi
    wait "$old_pid" 2>/dev/null || true
    rm -f "$old_ready"
    log "hot update complete; serving pid=$new_pid"
    UPDATING=0
    return 0
}

stop() {
    STOPPING=1
    log "stopping"
    if [[ -n "$CHILD_PID" ]] && kill -0 "$CHILD_PID" 2>/dev/null; then
        kill -TERM "$CHILD_PID" 2>/dev/null || true
    fi
    wait "$CHILD_PID" 2>/dev/null || true
    rm -f "$READY_FILE"
    exit 0
}

trap 'hot_update || true' USR2
trap 'stop' TERM INT

start_child 0

while true; do
    waited=$CHILD_PID
    set +e
    wait "$waited"
    rc=$?
    set -e

    if (( STOPPING )); then
        break
    fi
    # A USR2 trap may have replaced the child while wait() was interrupted.
    if [[ "$waited" != "$CHILD_PID" ]]; then
        continue
    fi
    if kill -0 "$waited" 2>/dev/null; then
        # wait() was interrupted by a signal but the child is still alive.
        continue
    fi

    log "pid=$waited exited rc=$rc; restarting in ${RESTART_DELAY}s"
    rm -f "$READY_FILE"
    started=$CHILD_PID
    sleep "$RESTART_DELAY" & wait $! || true
    if [[ "$CHILD_PID" != "$started" ]]; then
        continue
    fi
    if (( STOPPING )); then
        break
    fi
    start_child 0
done
