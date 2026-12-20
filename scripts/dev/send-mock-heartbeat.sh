#!/usr/bin/env bash
# Sends a mock heartbeat to the backend to verify Live Telemetry in the dashboard.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/../.."
env_file="${ENV_FILE:-.env}"
port="$(sed -n 's/^BACKEND_PORT=//p' "$env_file" | tail -n1)"
BACKEND_URL="http://127.0.0.1:${port:-8080}"
AGENT_ID="director"
AGENT_TOKEN="$(sed -n 's/^AGENT_TOKENS=//p' "$env_file" | tr ',' '\n' | sed -n 's/^director=//p' | tail -n1)"
: "${AGENT_TOKEN:?Set a director token in AGENT_TOKENS}"

echo "Sending heartbeat for agent '$AGENT_ID' to $BACKEND_URL..."

printf 'Authorization: Bearer %s\n' "$AGENT_TOKEN" | \
curl -fsS --max-time 10 "$BACKEND_URL/api/agents/heartbeat" \
  -H "Content-Type: application/json" \
  -H "x-agent-id: $AGENT_ID" \
  -H @- \
  -d '{
    "status": "working",
    "current_task_id": "mock-task-123"
  }'

echo -e "\nHeartbeat sent! Check the 'Intelligence' page in the dashboard."
