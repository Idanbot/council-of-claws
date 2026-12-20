#!/usr/bin/env bash
# Use a unique project, test credentials, loopback ports and disposable storage.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."
mkdir -p tmp
export COUNCIL_DATA_DIR
COUNCIL_DATA_DIR="$(mktemp -d "$PWD/tmp/smoke-XXXXXXXX")"
export COUNCIL_UID="$(id -u)" COUNCIL_GID="$(id -g)"
export BUILDX_BUILDER="${BUILDX_BUILDER:-default}"
export BACKEND_PORT=0 GATEWAY_PORT=0 DASHBOARD_PORT=0
export BACKEND_IMAGE=council/backend:smoke GATEWAY_IMAGE=council/gateway:smoke
export POSTGRES_DB=council POSTGRES_USER=council POSTGRES_PASSWORD=test-db
export DATABASE_URL=postgresql://council:test-db@postgres:5432/council
export OPENCLAW_DATABASE_URL="$DATABASE_URL"
export OPERATOR_TOKEN=test-operator OPENCLAW_GATEWAY_TOKEN=test-gateway-credential
export AGENT_TOKENS=director=test-director,junior-engineer=test-junior-engineer,intern=test-intern,contractor=test-contractor,architect=test-architect,senior-engineer=test-senior-engineer
export OBSIDIAN_VAULT_NAME='Test & Notes'
export CORS_ORIGINS=http://localhost:3000
export TELEGRAM_BOT_TOKEN= TELEGRAM_ALLOWED_USER_IDS= TELEGRAM_CHAT_ID=
export OPENAI_API_KEY= ANTHROPIC_API_KEY= GEMINI_API_KEY= GROQ_API_KEY=
export TOGETHER_API_KEY= MISTRAL_API_KEY= EXA_API_KEY=
export COPILOT_GITHUB_TOKEN= GH_TOKEN= GITHUB_TOKEN=

compose=(docker compose --project-name "coc-smoke-$$" --env-file .env.example
  -f infra/compose/docker-compose.yml -f scripts/smoke/docker-compose.internal-api-smoke.override.yml)
cleanup() {
  if (( $? != 0 )); then
    "${compose[@]}" logs --tail=50 || true
  fi
  "${compose[@]}" down -v --remove-orphans
  rm -rf -- "$COUNCIL_DATA_DIR"
}
trap cleanup EXIT
bash scripts/dev/prepare-data-dirs.sh

case "$1" in
  compose)
    "${compose[@]}" up -d --wait --wait-timeout 90 postgres redis
    ;;
  gateway)
    "${compose[@]}" up -d --build --wait --wait-timeout 210 redis postgres gateway
    runtime_config="$COUNCIL_DATA_DIR/openclaw/config/openclaw.json5"
    for id in contractor director architect senior-engineer junior-engineer intern; do
      grep -Eq "\"?id\"?: *\"$id\"" "$runtime_config"
    done
    gateway_logs="$("${compose[@]}" logs --tail=200 gateway)"
    if grep -Eq 'Config invalid|EROFS|/workspace/gateway-config' <<<"$gateway_logs"; then
      echo "Gateway failed to load its configuration" >&2
      exit 1
    fi
    ;;
  api)
    cp apps/gateway/config/openclaw.json5 "$COUNCIL_DATA_DIR/openclaw/config/"
    "${compose[@]}" up -d --build --wait --wait-timeout 120 redis postgres backend
    export SMOKE_URL="http://$("${compose[@]}" port backend 8080)"
    export SMOKE_VAULT="$COUNCIL_DATA_DIR/obsidian"
    shift
    python3 scripts/smoke/api_tests.py -v "$@"
    ;;
  *) exit 2 ;;
esac
