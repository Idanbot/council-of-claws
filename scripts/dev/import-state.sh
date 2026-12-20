#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."
umask 077
archive="${1:?Usage: import-state.sh snapshot.tar.gz}"
root="$(realpath -m "${COUNCIL_DATA_DIR:-$PWD/data}")"
env_file="${ENV_FILE:-.env}"
[[ -f "$archive" && -f "$env_file" ]] || { echo "Missing snapshot or environment file" >&2; exit 1; }
mkdir -p "$root"
if [[ -n "$(find "$root" -mindepth 1 -maxdepth 1 ! -name .gitkeep -print -quit)" ]]; then
  echo "Restore requires an empty data directory. Preserve existing data before importing." >&2
  exit 1
fi

# Build a fresh database in a private Compose project. Publish only after both restores succeed.
stage="$(mktemp -d "$(dirname "$root")/restore-XXXXXXXX")"
export COUNCIL_DATA_DIR="$stage/data"
compose=(docker compose --project-name "coc-restore-$$" --env-file "$env_file" -f infra/compose/docker-compose.yml)
cleanup() {
  "${compose[@]}" down >/dev/null
  # A failed database import may leave files owned by the container user.
  if [[ -d "$stage/data/postgres" || -d "$stage/data/redis" ]]; then
    echo "Incomplete restore kept at $stage" >&2
  else
    rm -rf -- "$stage"
  fi
}
trap cleanup EXIT
python3 - "$archive" "$stage" <<'PY'
from pathlib import Path
import sys, tarfile

stage = Path(sys.argv[2])
with tarfile.open(sys.argv[1]) as archive:
    for entry in archive:
        if entry.name in ("postgres.dump", "dump.rdb") and entry.isfile():
            destination = stage
        elif entry.name == "." or entry.name.startswith("./"):
            if set(Path(entry.name).parts[:1]) & {"postgres", "redis"}:
                raise SystemExit("Raw database directories are not supported")
            destination = stage / "data"
        else:
            raise SystemExit("Unsupported snapshot format")
        archive.extract(entry, destination, filter="data")
for name in ("postgres.dump", "dump.rdb"):
    if not (stage / name).is_file():
        raise SystemExit(f"Missing {name} in snapshot")
PY
bash scripts/dev/prepare-data-dirs.sh
"${compose[@]}" up -d --wait --wait-timeout 90 postgres
"${compose[@]}" exec -T postgres sh -ec 'pg_restore --exit-on-error --single-transaction --no-owner --no-acl -U "$POSTGRES_USER" -d "$POSTGRES_DB"' < "$stage/postgres.dump"

# Turn the snapshot into Redis 8's append-only format before normal startup.
"${compose[@]}" run --rm --no-deps -T redis sh -ec '
  cat > /data/dump.rdb
  redis-check-rdb /data/dump.rdb >/dev/null
  redis-server --dir /data --port 0 --unixsocket /tmp/restore.sock --appendonly no &
  server=$!
  cli() { redis-cli -s /tmp/restore.sock "$@"; }
  for i in $(seq 1 120); do
    kill -0 "$server"
    if cli ping 2>/dev/null | grep -q PONG; then break; fi
    sleep 1
  done
  test "$(cli config set appendonly yes)" = OK
  for i in $(seq 1 120); do
    if cli info persistence | grep -q "aof_rewrite_in_progress:0"; then break; fi
    sleep 1
  done
  cli info persistence | grep -q "aof_rewrite_in_progress:0"
  cli info persistence | grep -q "aof_last_bgrewrite_status:ok"
  cli shutdown nosave
  wait "$server"
' < "$stage/dump.rdb"
"${compose[@]}" down
# Rename the whole tree on the same filesystem. Database subdirectories are
# owned by service accounts and must never be moved one at a time.
python3 - "$stage/data" "$root" <<'PYTHON'
import os
import sys
from pathlib import Path

source, target = map(Path, sys.argv[1:])
marker = target / ".gitkeep"
if marker.exists():
    os.replace(marker, source / ".gitkeep")
try:
    os.replace(source, target)
except OSError:
    if (source / ".gitkeep").exists():
        os.replace(source / ".gitkeep", marker)
    raise
PYTHON
echo "Restored data to $root. Start services with make compose-up."
