# Council of Claws: Database Schema

## PostgreSQL tables

The backend applies the SQLx migrations in `apps/backend/migrations` at startup. The seed migration preserves existing data. Installations that applied the original seed migration keep its recorded checksum.

### `agents`
Durable identity and role definitions for autonomous entities.
- `id` (PK): Unique agent identifier (e.g., `director`).
- `display_name`: Human-readable name.
- `role`: Functional role.
- `enabled`: Boolean status.
- `scope_profile`: JSONB defining granular permissions (RBAC).
- `secret_hash`: Argon2 hash for API authentication.

### `tasks`
Atomic units of work.
- `id` (PK): Task identifier.
- `title`, `description`, `priority`, `status`.
- `owner_agent`: The agent currently assigned.
- `mission_id`: Link to parent mission.

### `missions`
High-level objectives encompassing multiple tasks.
- `id` (PK): Mission identifier.
- `root_task_id`: The primary task that initiated the mission.
- `status`: Active or Closed.

### `model_usage`

Each report records the agent, model, prompt and completion token counts, estimated cost, and optional `latency_ms` (BIGINT). Usage totals cover the full history. Provider analytics group the last 24 hours by the exact segment before the first slash in the model name.

### `audit_events`
Immutable trail of all system actions.
- `id` (PK): Event identifier.
- `request_id`: For cross-service traceability.
- `operation`: e.g., `task_create`.
- `allowed`: Boolean (RBAC result).
- `metadata`: JSONB contextual data.

### `council_runs` & `council_votes`
Logic for multi-agent consensus.
- `council_runs`: Records of formal agent deliberations.
- `council_votes`: Individual votes (`approve`, `reject`, `abstain`) by agents.

---

## Redis

- The `dash:agents:heartbeats` hash stores one heartbeat per agent. Reads use `AGENT_HEARTBEAT_TTL_SECS` to identify stale entries.
- `dash:openclaw:status` caches the configured roster and provider status.
- `dash:events:feed` holds the 25 most recent audit events.
- The `coc:events:audit` and `coc:events:heartbeat` streams each retain approximately 10,000 entries. PostgreSQL holds the durable audit trail.

The backend broadcasts WebSocket messages through an in-process Tokio channel.
