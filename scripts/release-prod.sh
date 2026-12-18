#!/usr/bin/env bash
# Release a WebGateway version and roll it out to the Docker production host.
#
# It intentionally builds the runtime image on the production host from the
# GitHub Release archive, because registry access from production can be
# unreliable and the release asset is the same input used by CI.
#
# Usage:
#   scripts/release-prod.sh 0.1.0-preview.11
#   scripts/release-prod.sh v0.1.0-preview.11 --yes
#   scripts/release-prod.sh 0.1.0-preview.11 --release-only
#   scripts/release-prod.sh 0.1.0-preview.11 --deploy-only
#
# Environment:
#   PROD_HOST=root@10.240.0.1
#   PROD_DIR=/opt/webgateway
#   SSH_KEY=$HOME/.ssh/id_personal
#   SSH_OPTS=
#   BASE_IMAGE=ghcr.milu.moe/ttbnetwork/webgateway/dashboard-backend:latest
#   CA_IMAGE=ghcr.1ms.run/ttbnetwork/webgateway:sha-ee1d81e
#   GITHUB_TOKEN=... (optional; falls back to .secrets/github_token)
#
# Requirements: git, curl, python3, ssh, scp, sha256sum, tar, gzip.
# Production: docker, docker compose, the base/CA images, and
# /opt/webgateway/hot-update-gateway-docker.sh.
set -Eeuo pipefail

ROOT_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
cd "$ROOT_DIR"

REPO=${REPO:-TTBNetwork/webgateway}
PROD_HOST=${PROD_HOST:-root@10.240.0.1}
PROD_DIR=${PROD_DIR:-/opt/webgateway}
SSH_KEY=${SSH_KEY:-$HOME/.ssh/id_personal}
SSH_OPTS=${SSH_OPTS:-}
BASE_IMAGE=${BASE_IMAGE:-ghcr.milu.moe/ttbnetwork/webgateway/dashboard-backend:latest}
CA_IMAGE=${CA_IMAGE:-ghcr.1ms.run/ttbnetwork/webgateway:sha-ee1d81e}
RELEASE_TIMEOUT=${RELEASE_TIMEOUT:-1200}
GITHUB_TOKEN=${GITHUB_TOKEN:-}
RELEASE_ASSET=${RELEASE_ASSET:-}

VERSION=""
RELEASE_ONLY=0
DEPLOY_ONLY=0
DRY_RUN=0
ASSUME_YES=0
TAG=""
IMAGE=""
TARGET=""
SSH_ARGS=()
ASSET=""
ASSET_DIR=""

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

log() { printf '%s[release]%s %s\n' "$C_BLUE" "$C_RESET" "$*"; }
warn() { printf '%s[release]%s %s\n' "$C_YELLOW" "$C_RESET" "$*" >&2; }
die() { printf '%s[release]%s %s\n' "$C_RED" "$C_RESET" "$*" >&2; exit 1; }

usage() {
  cat <<'USAGE'
Usage: scripts/release-prod.sh <version> [options]

Release tag v<version>, wait for the Release workflow, then deploy to prod.

Options:
  --release-only       create/push the tag and stop after the release exists
  --deploy-only        skip tagging; deploy an existing release
  --host USER@HOST     production SSH target (default root@10.240.0.1)
  --ssh-key PATH       SSH private key (default $HOME/.ssh/id_personal)
  --remote-dir PATH    production install directory (default /opt/webgateway)
  --base-image IMAGE   Docker runtime base image on production
  --ca-image IMAGE     image containing /etc/ssl/certs/ca-certificates.crt
  --timeout SECONDS    release workflow timeout (default 1200)
  --asset PATH         use a locally built release archive instead of downloading
  --dry-run            validate and print the plan without changing anything
  --yes, -y            do not ask for confirmation
  -h, --help           show this help

Environment overrides: REPO, PROD_HOST, PROD_DIR, SSH_KEY, SSH_OPTS,
BASE_IMAGE, CA_IMAGE, RELEASE_TIMEOUT, GITHUB_TOKEN, RELEASE_ASSET.

Examples:
  scripts/release-prod.sh 0.1.0-preview.11
  scripts/release-prod.sh v0.1.0-preview.11 --yes
  scripts/release-prod.sh 0.1.0-preview.11 --release-only
  scripts/release-prod.sh 0.1.0-preview.11 --deploy-only
USAGE
}

while (($#)); do
  case "$1" in
    --release-only) RELEASE_ONLY=1 ;;
    --deploy-only) DEPLOY_ONLY=1 ;;
    --host)
      [[ $# -ge 2 ]] || die "--host needs a value"
      PROD_HOST=$2
      shift
      ;;
    --ssh-key)
      [[ $# -ge 2 ]] || die "--ssh-key needs a value"
      SSH_KEY=$2
      shift
      ;;
    --remote-dir)
      [[ $# -ge 2 ]] || die "--remote-dir needs a value"
      PROD_DIR=$2
      shift
      ;;
    --base-image)
      [[ $# -ge 2 ]] || die "--base-image needs a value"
      BASE_IMAGE=$2
      shift
      ;;
    --ca-image)
      [[ $# -ge 2 ]] || die "--ca-image needs a value"
      CA_IMAGE=$2
      shift
      ;;
    --timeout)
      [[ $# -ge 2 ]] || die "--timeout needs a value"
      RELEASE_TIMEOUT=$2
      shift
      ;;
    --asset)
      [[ $# -ge 2 ]] || die "--asset needs a value"
      RELEASE_ASSET=$2
      shift
      ;;
    --dry-run) DRY_RUN=1 ;;
    --yes|-y) ASSUME_YES=1 ;;
    -h|--help) usage; exit 0 ;;
    -*)
      die "unknown option: $1 (see --help)"
      ;;
    *)
      [[ -z "$VERSION" ]] || die "version was provided twice"
      VERSION=$1
      ;;
  esac
  shift
done

[[ -n "$VERSION" ]] || { usage; exit 1; }
[[ "$RELEASE_ONLY" == 0 || "$DEPLOY_ONLY" == 0 ]] || die "--release-only and --deploy-only are mutually exclusive"
[[ "$RELEASE_TIMEOUT" =~ ^[0-9]+$ ]] || die "--timeout must be an integer"
[[ "$RELEASE_TIMEOUT" -ge 60 ]] || die "--timeout must be at least 60 seconds"

VERSION=${VERSION#v}
[[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z][0-9A-Za-z.-]*)?$ ]] \
  || die "invalid version: $VERSION (expected e.g. 0.1.0-preview.11)"
TAG="v$VERSION"
IMAGE="webgateway:$VERSION-release"

[[ "$PROD_HOST" =~ ^[A-Za-z0-9._-]+@[A-Za-z0-9._:-]+$ ]] \
  || die "invalid --host: $PROD_HOST (expected USER@HOST)"
[[ "$PROD_DIR" =~ ^/[A-Za-z0-9._/-]+$ ]] || die "invalid --remote-dir: $PROD_DIR"
[[ "$PROD_DIR" != "/" ]] || die "refusing to use / as --remote-dir"
[[ "/$PROD_DIR/" != *"/../"* ]] || die "refusing to use .. in --remote-dir"
[[ "$BASE_IMAGE" =~ ^[A-Za-z0-9._/@:-]+$ ]] || die "invalid --base-image"
[[ "$CA_IMAGE" =~ ^[A-Za-z0-9._/@:-]+$ ]] || die "invalid --ca-image"
[[ "$SSH_KEY" != *" "* ]] || die "SSH_KEY must not contain spaces"

for tool in git curl python3 tar gzip sha256sum; do
  command -v "$tool" >/dev/null 2>&1 || die "missing required command: $tool"
done

if [[ -z "$GITHUB_TOKEN" && -f "$ROOT_DIR/.secrets/github_token" ]]; then
  GITHUB_TOKEN=$(python3 - "$ROOT_DIR/.secrets/github_token" <<'PY'
import json
import re
import sys

text = open(sys.argv[1], encoding="utf-8").read()
try:
    value = json.loads(text)
    if isinstance(value, dict):
        value = value.get("token") or value.get("access_token") or ""
    if isinstance(value, str) and value.strip():
        print(value.strip())
        raise SystemExit
except Exception:
    pass
match = re.search(r'"([^"]+)"', text)
print(match.group(1) if match else text.strip())
PY
)
  [[ -n "$GITHUB_TOKEN" ]] || warn "could not read .secrets/github_token; using unauthenticated GitHub API"
fi

if ((DEPLOY_ONLY == 0)); then
  [[ -z "$(git status --porcelain --untracked-files=no)" ]] || die "tracked files have uncommitted changes; commit/stash them before releasing"
  [[ "$(git branch --show-current)" == "master" ]] || die "release from master (current: $(git branch --show-current))"
  git fetch --tags origin
  [[ "$(git rev-parse HEAD)" == "$(git rev-parse origin/master)" ]] \
    || die "HEAD differs from origin/master; push or pull first"
  if git rev-parse -q --verify "refs/tags/$TAG" >/dev/null; then
    die "local tag already exists: $TAG"
  fi
  if git ls-remote --tags origin "refs/tags/$TAG" | grep -q .; then
    die "remote tag already exists: $TAG"
  fi
fi

if ((DEPLOY_ONLY == 0)); then
  log "will create $TAG at $(git rev-parse --short HEAD)"
else
  log "will deploy existing $TAG without creating a tag"
fi
log "version: $VERSION"
log "image:   $IMAGE"
log "target:  $PROD_HOST:$PROD_DIR"
log "backup:  $PROD_DIR/backup/release-$VERSION-<UTC timestamp>"

if ((DRY_RUN == 1)); then
  log "dry-run: no tag, download, or remote change was made"
  exit 0
fi

if ((ASSUME_YES == 0)); then
  if [[ ! -t 0 ]]; then
    die "non-interactive shell; pass --yes to confirm"
  fi
  read -r -p "Release $TAG and update $PROD_HOST? [y/N] " answer
  [[ "$answer" =~ ^[Yy]$ ]] || die "aborted"
fi

github_api() {
  local path=$1
  local args=(-fsSL --retry 3 --retry-delay 2 --connect-timeout 10 --max-time 30)
  if [[ -n "$GITHUB_TOKEN" ]]; then
    args+=(-H "Authorization: Bearer $GITHUB_TOKEN")
  fi
  curl "${args[@]}" "https://api.github.com/repos/$REPO/$path"
}

wait_for_release() {
  local deadline=$((SECONDS + RELEASE_TIMEOUT))
  local body run_id state
  log "waiting for Release workflow of $TAG"
  while ((SECONDS < deadline)); do
    if ! body=$(github_api "actions/runs?per_page=50"); then
      warn "GitHub API request failed; retrying"
      sleep 10
      continue
    fi
    run_id=$(printf '%s' "$body" | python3 -c '
import json
import sys

tag = sys.argv[1]
data = json.load(sys.stdin)
runs = [
    run for run in data.get("workflow_runs", [])
    if run.get("name") == "Release" and run.get("head_branch") == tag
]
runs.sort(key=lambda run: run.get("created_at", ""), reverse=True)
print(runs[0].get("id", "") if runs else "")
' "$TAG")
    if [[ -n "$run_id" ]]; then
      state=$(github_api "actions/runs/$run_id" | python3 -c '
import json
import sys

run = json.load(sys.stdin)
print(run.get("status", "unknown"), run.get("conclusion") or "")
')
      log "release run $run_id: $state"
      case "$state" in
        "completed success") return 0 ;;
        "completed failure"|"completed cancelled"|"completed timed_out"|"completed action_required")
          die "release workflow failed: https://github.com/$REPO/actions/runs/$run_id"
          ;;
      esac
    fi
    sleep 15
  done
  die "timed out waiting for Release workflow of $TAG"
}

download_release_asset() {
  ASSET_DIR="$ROOT_DIR/.work/releases/$TAG"
  rm -rf -- "$ASSET_DIR"
  mkdir -p "$ASSET_DIR"
  if [[ -n "$RELEASE_ASSET" ]]; then
    # GitHub release assets can be unreachable from some hosts; the archive
    # built locally from the same commit is an equivalent deploy input.
    [[ -f "$RELEASE_ASSET" ]] || die "release asset not found: $RELEASE_ASSET"
    log "using local release asset $RELEASE_ASSET"
    cp -f -- "$RELEASE_ASSET" "$ASSET_DIR/webgateway-linux-amd64.tar.gz"
    if [[ -f "$RELEASE_ASSET.sha256" ]]; then
      cp -f -- "$RELEASE_ASSET.sha256" "$ASSET_DIR/webgateway-linux-amd64.tar.gz.sha256"
      (cd "$ASSET_DIR" && sha256sum -c webgateway-linux-amd64.tar.gz.sha256)
    fi
  else
    log "downloading release assets for $TAG"
    local base="https://github.com/$REPO/releases/download/$TAG"
    curl -fsSL --retry 3 --retry-delay 2 -o "$ASSET_DIR/webgateway-linux-amd64.tar.gz" \
      "$base/webgateway-linux-amd64.tar.gz"
    curl -fsSL --retry 3 --retry-delay 2 -o "$ASSET_DIR/webgateway-linux-amd64.tar.gz.sha256" \
      "$base/webgateway-linux-amd64.tar.gz.sha256"
    (cd "$ASSET_DIR" && sha256sum -c webgateway-linux-amd64.tar.gz.sha256)
  fi
  local archived
  archived=$(tar -xOf "$ASSET_DIR/webgateway-linux-amd64.tar.gz" ./VERSION)
  [[ "$archived" == "$VERSION" ]] \
    || die "release archive VERSION is '$archived', expected '$VERSION'"
  ASSET="$ASSET_DIR/webgateway-linux-amd64.tar.gz"
}

prepare_ssh() {
  command -v ssh >/dev/null 2>&1 || die "missing required command: ssh"
  command -v scp >/dev/null 2>&1 || die "missing required command: scp"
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
  TARGET=$PROD_HOST
  ssh "${SSH_ARGS[@]}" "$TARGET" true >/dev/null 2>&1 \
    || die "cannot ssh to $TARGET"
}

deploy_release() {
  prepare_ssh
  local remote_asset="$PROD_DIR/build-prod/webgateway-linux-amd64.tar.gz"
  local q_version q_image q_base q_ca q_root remote_env
  q_version=$(printf '%q' "$VERSION")
  q_image=$(printf '%q' "$IMAGE")
  q_base=$(printf '%q' "$BASE_IMAGE")
  q_ca=$(printf '%q' "$CA_IMAGE")
  q_root=$(printf '%q' "$PROD_DIR")
  remote_env="VERSION=$q_version IMAGE=$q_image BASE_IMAGE=$q_base CA_IMAGE=$q_ca REMOTE_ROOT=$q_root"

  log "uploading release archive"
  ssh "${SSH_ARGS[@]}" "$TARGET" "mkdir -p $(printf '%q' "$PROD_DIR/build-prod")"
  scp -q "${SSH_ARGS[@]}" "$ASSET" "$TARGET:$remote_asset"

  log "building image and updating production"
  ssh "${SSH_ARGS[@]}" "$TARGET" "env $remote_env bash -s" <<'REMOTE_DEPLOY'
set -Eeuo pipefail

VERSION=${VERSION:?}
IMAGE=${IMAGE:?}
BASE_IMAGE=${BASE_IMAGE:?}
CA_IMAGE=${CA_IMAGE:?}
ROOT=${REMOTE_ROOT:?}
BUILD="$ROOT/build-prod"
BACKUP=""

log() { printf '[prod] %s\n' "$*"; }
die() {
  printf '[prod] ERROR: %s\n' "$*" >&2
  if [[ -n "$BACKUP" ]]; then
    printf '[prod] backup: %s\n' "$BACKUP" >&2
  fi
  exit 1
}

cd "$ROOT"
[[ -f docker-compose.yml && -f .env ]] || die "missing docker-compose.yml or .env in $ROOT"
[[ -f "$BUILD/webgateway-linux-amd64.tar.gz" ]] || die "release archive was not uploaded"
docker image inspect "$BASE_IMAGE" >/dev/null 2>&1 \
  || die "base image is missing on prod: $BASE_IMAGE"
docker image inspect "$CA_IMAGE" >/dev/null 2>&1 \
  || die "CA image is missing on prod: $CA_IMAGE"

TS=$(date -u +%Y%m%dT%H%M%SZ)
BACKUP="$ROOT/backup/release-$VERSION-$TS"
mkdir -p "$BACKUP"
chmod 700 "$BACKUP"
cp -a docker-compose.yml .env "$BACKUP/"
chmod 600 "$BACKUP/.env"
docker compose exec -T postgres sh -c \
  'pg_dump -U "$POSTGRES_USER" -d "$POSTGRES_DB" -Fc --no-owner --no-privileges' \
  < /dev/null > "$BACKUP/db.dump"
(cd "$BACKUP" && sha256sum docker-compose.yml .env db.dump > SHA256SUMS)
log "backup written to $BACKUP"

cat > "$BUILD/Dockerfile.release" <<DOCKER
FROM $BASE_IMAGE

USER root
COPY --from=$CA_IMAGE /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-certificates.crt
RUN rm -rf /app/bin /app/panel /app/entrypoint.sh /app/VERSION
ADD webgateway-linux-amd64.tar.gz /app/
RUN chmod 0755 /app/bin/dashboard /app/bin/gateway /app/bin/webgateway-mnt /app/bin/gateway-supervisor /app/entrypoint.sh \
 && mkdir -p /run/webgateway \
 && chown 10001:10001 /run/webgateway

LABEL org.opencontainers.image.title="WebGateway" \
      org.opencontainers.image.version="$VERSION"

ENV DASHBOARD_STATIC_DIR=/app/panel \
    MNT_SOCKET=/run/webgateway/mnt.sock

USER 10001:10001
STOPSIGNAL SIGTERM
ENTRYPOINT ["/app/entrypoint.sh"]
CMD ["dashboard"]
DOCKER

log "building $IMAGE"
docker build --no-cache -f "$BUILD/Dockerfile.release" -t "$IMAGE" "$BUILD" < /dev/null
archived=$(docker run --rm --entrypoint cat "$IMAGE" /app/VERSION)
[[ "$archived" == "$VERSION" ]] || die "image VERSION is '$archived', expected '$VERSION'"

IMAGE="$IMAGE" python3 - <<'PY'
import os
import stat
from pathlib import Path

path = Path(".env")
lines = path.read_text(encoding="utf-8").splitlines()
lines = [line for line in lines if not line.startswith("WEBGATEWAY_IMAGE=")]
lines.append("WEBGATEWAY_IMAGE=" + os.environ["IMAGE"])
tmp = path.with_name(".env.release.tmp")
tmp.write_text("\n".join(lines) + "\n", encoding="utf-8")
os.chmod(tmp, stat.S_IRUSR | stat.S_IWUSR)
os.replace(tmp, path)
PY

log "recreating dashboard"
docker compose up -d dashboard mnt-init < /dev/null
cid=""
status="missing"
for _ in $(seq 1 90); do
  cid=$(docker compose ps -q dashboard 2>/dev/null || true)
  if [[ -n "$cid" ]]; then
    status=$(docker inspect -f '{{if .State.Health}}{{.State.Health.Status}}{{else}}{{.State.Status}}{{end}}' "$cid" 2>/dev/null || echo missing)
  fi
  [[ "$status" == "healthy" ]] && break
  sleep 2
done
if [[ "$status" != "healthy" ]]; then
  docker compose logs --tail=80 dashboard >&2 || true
  die "dashboard did not become healthy (status=$status)"
fi
curl -fsS --max-time 10 http://127.0.0.1:3000/health >/dev/null \
  || die "dashboard health endpoint is not responding"
log "dashboard is healthy"

gateway_cid=$(docker compose ps -q gateway)
[[ -n "$gateway_cid" ]] || die "gateway container is not running"
container_id=$(docker create "$IMAGE")
docker cp "$container_id":/app/bin/gateway "$BUILD/gateway.new"
docker rm "$container_id" >/dev/null
chmod 0755 "$BUILD/gateway.new"
[[ -x "$ROOT/hot-update-gateway-docker.sh" ]] \
  || die "missing $ROOT/hot-update-gateway-docker.sh"
log "hot-updating gateway"
"$ROOT/hot-update-gateway-docker.sh" "$BUILD/gateway.new"

sleep 1
gateway_cid=$(docker compose ps -q gateway)
gateway_status=$(docker inspect -f '{{if .State.Health}}{{.State.Health.Status}}{{else}}{{.State.Status}}{{end}}' "$gateway_cid" 2>/dev/null || echo missing)
log "gateway status: $gateway_status"
log "image: $IMAGE"
log "backup: $BACKUP"
REMOTE_DEPLOY
}

if ((DEPLOY_ONLY == 0)); then
  log "creating and pushing $TAG"
  git tag -a "$TAG" -m "WebGateway $TAG"
  git push origin "$TAG"
  wait_for_release
else
  log "deploy-only: skipping tag creation"
fi

download_release_asset

if ((RELEASE_ONLY == 1)); then
  log "release $TAG is available"
  log "asset: $ASSET"
  exit 0
fi

deploy_release
log "release and production update complete: $TAG"
