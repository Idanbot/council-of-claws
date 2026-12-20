#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/../.."
root="${COUNCIL_DATA_DIR:-data}"
umask 027
for dir in "$root" "$root"/{openclaw,openclaw/config,obsidian,workspace,logs,postgres,redis}; do
  if [[ ! -d "$dir" ]]; then
    mkdir -p "$dir"
  fi
  # PostgreSQL and Redis can take ownership on first boot.
  if [[ -O "$dir" ]]; then
    chmod 0750 "$dir"
  fi
done
