#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."
umask 077
mkdir -p tmp
archive="${1:-tmp/council-state-$(date -u +%Y%m%dT%H%M%SZ).tar.gz}"
[[ ! -e "$archive" ]] || { echo "Archive already exists" >&2; exit 1; }
root="${COUNCIL_DATA_DIR:-$PWD/data}"
compose=(docker compose --env-file "${ENV_FILE:-.env}" -f infra/compose/docker-compose.yml)
stage="$(mktemp -d)"
trap 'rm -rf -- "$stage"' EXIT

# Each service produces a consistent snapshot even while its files are changing.
# Pause application writers first for a common point in time across services.
"${compose[@]}" exec -T postgres sh -ec 'pg_dump -Fc --no-owner --no-acl -U "$POSTGRES_USER" "$POSTGRES_DB"' > "$stage/postgres.dump"
"${compose[@]}" exec -T redis sh -ec '
  snapshot="$(mktemp)"
  trap "rm -f -- $snapshot" EXIT
  redis-cli --rdb "$snapshot" >/dev/null
  redis-check-rdb "$snapshot" >/dev/null
  cat "$snapshot"
' > "$stage/dump.rdb"
test -s "$stage/postgres.dump" && test -s "$stage/dump.rdb" || exit 1

# Never walk live database directories. Keep SQLite WAL files with their databases.
tar -czf "$stage/snapshot.tar.gz" -C "$stage" postgres.dump dump.rdb \
  --exclude='./postgres' --exclude='./redis' --exclude='./logs' \
  --exclude='./openclaw/logs' --exclude='./openclaw/config/*.bak*' \
  --exclude='./openclaw/openclaw.json.bak*' --exclude='./openclaw/update-check.json' \
  -C "$root" .
mv "$stage/snapshot.tar.gz" "$archive"
echo "Private snapshot saved to $archive. Protect it like .env and transfer .env separately."
