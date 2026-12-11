#!/usr/bin/env bash
# Download, verify and atomically install the optional GeoIP databases.
#
# Sources:
#   * DB-IP Country/City Lite (MMDB, CC BY 4.0, monthly):
#     https://download.db-ip.com/free/
#   * ip2region xdb v4/v6 (Apache-2.0/MIT):
#     https://github.com/lionsoul2014/ip2region
#
# The files are large and are NOT committed to the repository. Point the
# dashboard at the resulting directory with GEOIP_MMDB, IP2REGION_XDB and
# IP2REGION_XDB_V6 (production: /opt/webgateway/data/geoip mounted at
# /opt/webgateway/assets/ipdb).
#
# Usage:
#   scripts/update-geoip.sh                 # update MMDB + xdb v4/v6
#   scripts/update-geoip.sh --mmdb-only
#   scripts/update-geoip.sh --xdb-only
#   scripts/update-geoip.sh --check         # verify existing files only
#
# Environment:
#   GEOIP_DIR     target directory (default: <repo>/data/geoip)
#   MMDB_VARIANT  country (default, ~9 MB) or city (~125 MB)
#   MMDB_ARCHIVE  install an already downloaded .mmdb.gz instead of fetching
#   MMDB_MONTH    version label for MMDB_ARCHIVE (e.g. 2026-12)
#   CURL          curl binary (default: curl)

set -Eeuo pipefail

ROOT_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
TARGET_DIR=${GEOIP_DIR:-"$ROOT_DIR/data/geoip"}
CURL=${CURL:-curl}

DBIP_BASE=https://download.db-ip.com/free
XDB_BASE=https://raw.githubusercontent.com/lionsoul2014/ip2region/master/data
XDB_REPO=https://github.com/lionsoul2014/ip2region.git
# country: ~9 MB uncompressed and enough for the dashboard's non-China country
# lookup; city: ~125 MB and only adds city fields that the UI deliberately
# ignores outside China. Override with MMDB_VARIANT=city.
MMDB_VARIANT=${MMDB_VARIANT:-country}
case "$MMDB_VARIANT" in
  city|country) ;;
  *) printf 'MMDB_VARIANT must be city or country\n' >&2; exit 2 ;;
esac
MMDB_NAME="dbip-$MMDB_VARIANT-lite.mmdb"

DO_MMDB=1
DO_XDB=1
CHECK_ONLY=0

usage() {
  sed -n '2,30p' "${BASH_SOURCE[0]}" | sed 's/^# {0,1}//'
}

log() { printf '[geoip] %s\n' "$*"; }
warn() { printf '[geoip] warning: %s\n' "$*" >&2; }
die() { printf '[geoip] error: %s\n' "$*" >&2; exit 1; }

while (($#)); do
  case "$1" in
    --mmdb-only) DO_XDB=0 ;;
    --xdb-only) DO_MMDB=0 ;;
    --check) CHECK_ONLY=1 ;;
    -h|--help) usage; exit 0 ;;
    *) die "unknown argument: $1 (use --help)" ;;
  esac
  shift
done

mkdir -p "$TARGET_DIR"
WORK_DIR=$(mktemp -d "${TMPDIR:-/tmp}/webgateway-geoip.XXXXXX")
trap 'rm -rf -- "$WORK_DIR"' EXIT

sha256() { sha256sum "$1" | awk '{print $1}'; }
file_size() { stat -c '%s' "$1" 2>/dev/null || stat -f '%z' "$1"; }

validate_mmdb() {
  local file=$1 size
  [ -s "$file" ] || return 1
  size=$(file_size "$file")
  # Real city databases are tens of megabytes; anything tiny is a truncated
  # download or an HTML error page.
  [ "$size" -gt 5000000 ] || return 1
  # A MaxMind DB always ends with the metadata marker near EOF.
  tail -c 1000000 "$file" | grep -aq 'MaxMind.com' || return 1
}

validate_xdb() {
  local file=$1 size version
  [ -s "$file" ] || return 1
  size=$(file_size "$file")
  [ "$size" -gt 1000000 ] || return 1
  version=$(python3 - "$file" <<'PY'
import struct
import sys
with open(sys.argv[1], 'rb') as handle:
    header = handle.read(2)
print(struct.unpack('<H', header)[0] if len(header) == 2 else -1)
PY
)
  case "$version" in
    2|3) return 0 ;;
    *) warn "unexpected xdb header version $version"; return 1 ;;
  esac
}

latest_mmdb_url() {
  local offset month url
  for offset in 0 1 2; do
    month=$(date -u -d "-$offset month" +%Y-%m)
    url="$DBIP_BASE/dbip-$MMDB_VARIANT-lite-$month.mmdb.gz"
    if "$CURL" -fsI --connect-timeout 20 --max-time 40 "$url" >/dev/null; then
      printf '%s\n' "$url"
      return 0
    fi
  done
  return 1
}

record() {
  local name=$1 source=$2 version=$3
  printf '%s\t%s\t%s\n' "$name" "$source" "$version" >> "$WORK_DIR/records.tsv"
}

install_mmdb() {
  local url month target="$TARGET_DIR/$MMDB_NAME" gz
  if [ -n "${MMDB_ARCHIVE:-}" ]; then
    # Offline/slow-network path: install an archive downloaded elsewhere.
    gz=$MMDB_ARCHIVE
    [ -f "$gz" ] || die "MMDB_ARCHIVE does not exist: $gz"
    url="file://$gz"
    month=${MMDB_MONTH:-offline}
  else
    url=$(latest_mmdb_url) || die "no DB-IP City Lite archive reachable"
    month=$(basename "$url" .mmdb.gz | sed "s/^dbip-$MMDB_VARIANT-lite-//")
    gz="$WORK_DIR/dbip-city-lite.mmdb.gz"
    log "downloading $url"
    "$CURL" -fL --retry 3 --connect-timeout 20 -o "$gz" "$url" || die "MMDB download failed"
  fi
  gzip -t "$gz" || die "MMDB archive is corrupt"
  gzip -dc "$gz" > "$WORK_DIR/$MMDB_NAME"
  validate_mmdb "$WORK_DIR/$MMDB_NAME" || die "downloaded MMDB failed validation"
  chmod 0644 "$WORK_DIR/$MMDB_NAME"
  mv -f "$WORK_DIR/$MMDB_NAME" "$target"
  log "installed $(basename "$target") ($(file_size "$target") bytes, $month)"
  record "$MMDB_NAME" "$url" "$month"
}

install_xdb() {
  local name=$1 target="$TARGET_DIR/$1" version
  log "downloading $XDB_BASE/$name"
  "$CURL" -fL --retry 3 --connect-timeout 20 -o "$WORK_DIR/$name" "$XDB_BASE/$name" \
    || die "xdb download failed: $name"
  validate_xdb "$WORK_DIR/$name" || die "downloaded $name failed validation"
  chmod 0644 "$WORK_DIR/$name"
  mv -f "$WORK_DIR/$name" "$target"
  version=$(git ls-remote "$XDB_REPO" refs/heads/master 2>/dev/null | awk '{print $1}' | cut -c1-12)
  version=${version:-unknown}
  log "installed $name ($(file_size "$target") bytes, master $version)"
  record "$name" "$XDB_BASE/$name" "master@$version"
}

check_files() {
  local failed=0 path
  for path in "$TARGET_DIR/dbip-city-lite.mmdb" "$TARGET_DIR/dbip-country-lite.mmdb" "$TARGET_DIR/GeoLite2-City.mmdb"; do
    [ -f "$path" ] || continue
    if validate_mmdb "$path"; then
      log "ok: $path ($(file_size "$path") bytes, sha256 $(sha256 "$path"))"
    else
      warn "invalid MMDB: $path"; failed=1
    fi
  done
  for path in "$TARGET_DIR/ip2region_v4.xdb" "$TARGET_DIR/ip2region_v6.xdb"; do
    [ -f "$path" ] || continue
    if validate_xdb "$path"; then
      log "ok: $path ($(file_size "$path") bytes, sha256 $(sha256 "$path"))"
    else
      warn "invalid xdb: $path"; failed=1
    fi
  done
  return "$failed"
}

write_manifest() {
  local manifest="$TARGET_DIR/geoip-manifest.json"
  python3 - "$manifest" "$TARGET_DIR" "$WORK_DIR/records.tsv" <<'PY'
import datetime
import hashlib
import json
import os
import sys

manifest_path, target_dir, records_path = sys.argv[1:4]
entries = {}
if os.path.exists(manifest_path):
    try:
        with open(manifest_path, 'r', encoding='utf-8') as handle:
            entries = json.load(handle).get('files', {})
    except (OSError, ValueError):
        entries = {}

if os.path.exists(records_path):
    with open(records_path, 'r', encoding='utf-8') as handle:
        for line in handle:
            line = line.rstrip('\n')
            if not line:
                continue
            name, source, version = line.split('\t', 2)
            path = os.path.join(target_dir, name)
            if not os.path.isfile(path):
                continue
            digest = hashlib.sha256()
            with open(path, 'rb') as data:
                for chunk in iter(lambda: data.read(1024 * 1024), b''):
                    digest.update(chunk)
            entries[name] = {
                'file': name,
                'size': os.path.getsize(path),
                'sha256': digest.hexdigest(),
                'source': source,
                'version': version,
                'installed_at': datetime.datetime.now(datetime.timezone.utc)
                .replace(microsecond=0)
                .isoformat()
                .replace('+00:00', 'Z'),
            }

payload = {
    'generated_at': datetime.datetime.now(datetime.timezone.utc)
    .replace(microsecond=0)
    .isoformat()
    .replace('+00:00', 'Z'),
    'files': dict(sorted(entries.items())),
}
with open(manifest_path, 'w', encoding='utf-8') as handle:
    json.dump(payload, handle, ensure_ascii=False, indent=2, sort_keys=True)
    handle.write('\n')
print(manifest_path)
PY
  log "manifest: $TARGET_DIR/geoip-manifest.json"
}

if ((CHECK_ONLY == 1)); then
  check_files
  exit $?
fi

if ((CHECK_ONLY == 0)); then
  : > "$WORK_DIR/records.tsv"
  ((DO_MMDB == 1)) && install_mmdb
  if ((DO_XDB == 1)); then
    install_xdb ip2region_v4.xdb
    install_xdb ip2region_v6.xdb
  fi
  write_manifest
  log "done; restart the dashboard (or redeploy the image) to load the new data"
fi
