#!/usr/bin/env bash
# Build WebGateway release artifacts OUTSIDE Docker and compress them into a
# runtime-only image input:
#
#   release/webgateway-linux-amd64.tar.gz
#     VERSION
#     entrypoint.sh
#     bin/{dashboard,gateway,webgateway-mnt,gateway-supervisor}
#     panel/...
#
# The Dockerfile only ADDs this archive; it never runs cargo, pnpm or node.
#
# Usage:
#   ./scripts/package-release.sh                 # build + package
#   ./scripts/package-release.sh --no-build      # reuse target/release + dist
#   ./scripts/package-release.sh --version 0.1.0-preview.2
#
# Requirements: bash, cargo, pnpm, node, tar, gzip, sha256sum.
set -Eeuo pipefail

ROOT_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
cd "$ROOT_DIR"

BUILD=1
VERSION=""
ARCH=amd64
OUTPUT_DIR="$ROOT_DIR/release"

usage() {
  cat <<'USAGE'
Usage: scripts/package-release.sh [options]

  --no-build          reuse target/release and dashboard/frontend/dist
  --version VALUE     version recorded in the archive (default: git describe)
  --arch NAME         artifact architecture (only amd64 is supported)
  -h, --help          show this help
USAGE
}

die() { printf '[package] ERROR: %s\n' "$*" >&2; exit 1; }
log() { printf '[package] %s\n' "$*"; }

while (($#)); do
  case "$1" in
    --no-build) BUILD=0 ;;
    --version)
      [[ $# -ge 2 ]] || die "--version needs a value"
      VERSION=$2
      shift
      ;;
    --arch)
      [[ $# -ge 2 ]] || die "--arch needs a value"
      ARCH=$2
      shift
      ;;
    -h|--help) usage; exit 0 ;;
    *) die "unknown option: $1 (see --help)" ;;
  esac
  shift
done

[[ "$ARCH" == "amd64" ]] || die "only amd64 artifacts are currently supported (got: $ARCH)"
command -v tar >/dev/null 2>&1 || die "missing tar"
command -v gzip >/dev/null 2>&1 || die "missing gzip"
command -v sha256sum >/dev/null 2>&1 || die "missing sha256sum"

if (( BUILD == 1 )); then
  command -v cargo >/dev/null 2>&1 || die "missing cargo"
  command -v pnpm >/dev/null 2>&1 || die "missing pnpm"
  log "building release binaries (dashboard, gateway, webgateway-mnt)"
  cargo build --release --locked -p dashboard -p gateway -p webgateway-mnt
  if [[ ! -x dashboard/frontend/node_modules/.bin/vite ]]; then
    log "installing frontend dependencies"
    ( cd dashboard/frontend && pnpm install --frozen-lockfile )
  fi
  log "building panel"
  ( cd dashboard/frontend && pnpm run build )
fi

[[ -x target/release/dashboard ]] || die "missing target/release/dashboard"
[[ -x target/release/gateway ]] || die "missing target/release/gateway"
[[ -x target/release/webgateway-mnt ]] || die "missing target/release/webgateway-mnt"
[[ -f dashboard/frontend/dist/index.html ]] || die "missing dashboard/frontend/dist/index.html"
[[ -f docker/entrypoint.sh ]] || die "missing docker/entrypoint.sh"
[[ -f scripts/gateway-supervisor.sh ]] || die "missing scripts/gateway-supervisor.sh"

if [[ -z "$VERSION" ]]; then
  VERSION=$(git describe --tags --always --dirty 2>/dev/null || echo dev)
fi

mkdir -p "$ROOT_DIR/.work/tmp" "$OUTPUT_DIR"
STAGING=$(mktemp -d "$ROOT_DIR/.work/tmp/package.XXXXXX")
cleanup() { rm -rf -- "$STAGING"; }
trap cleanup EXIT

install -d "$STAGING/bin" "$STAGING/panel"
install -m 0755 target/release/dashboard "$STAGING/bin/dashboard"
install -m 0755 target/release/gateway "$STAGING/bin/gateway"
install -m 0755 target/release/webgateway-mnt "$STAGING/bin/webgateway-mnt"
install -m 0755 scripts/gateway-supervisor.sh "$STAGING/bin/gateway-supervisor"
cp -a dashboard/frontend/dist/. "$STAGING/panel/"
install -m 0755 docker/entrypoint.sh "$STAGING/entrypoint.sh"
printf '%s\n' "$VERSION" >"$STAGING/VERSION"

TAR="$OUTPUT_DIR/webgateway-linux-${ARCH}.tar.gz"
rm -f -- "$TAR" "$TAR.sha256"
# Deterministic archive: stable order/mtime/owner, no gzip timestamp.
tar --sort=name \
    --mtime="@${SOURCE_DATE_EPOCH:-0}" \
    --owner=0 --group=0 --numeric-owner \
    -C "$STAGING" -cf - . | gzip -n >"$TAR"
( cd "$OUTPUT_DIR" && sha256sum "$(basename "$TAR")" >"$(basename "$TAR").sha256" )

size=$(stat -c %s "$TAR")
log "wrote $TAR ($((size / 1024 / 1024)) MiB)"
log "version: $VERSION"
log "sha256:  $(cut -d' ' -f1 "$TAR.sha256")"
