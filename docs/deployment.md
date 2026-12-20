# Council of Claws: Deployment & Portability

The platform is designed to support two distinct handoff modes:

- `repo-first`: clone the repo and start clean state on the next machine.
- `resume-state`: transfer a private snapshot of the databases and runtime files.

## Prerequisites

### Minimal
- Docker with Docker Compose v2 (`docker compose`)
- `curl`
- `python3`
- `git`

### Bootstrap/build tools
- `make`
- Node.js 24 and `npm`
- Rust + `cargo`

### Optional
- `CLOUDFLARED_TOKEN` in `.env` when using the optional tunnel profile
- AI provider keys in `.env` for whichever models OpenClaw should use
- `TELEGRAM_BOT_TOKEN` and `TELEGRAM_ALLOWED_USER_IDS` in `.env` when using the Telegram plugin

## Deployment Steps

1. **Environment Setup:**
   Generate a private `.env` with credentials for PostgreSQL, the operator, OpenClaw and all six agents.
   ```bash
   make setup-env
   ```
   Add your provider keys. The generated `COUNCIL_UID` and `COUNCIL_GID` let the backend and gateway write to shared host directories. Use the UID and GID of the user who owns those directories.
   Set `CLOUDFLARED_TOKEN` too if this machine should expose the optional tunnel profile.

2. **Preflight:**
   Verify Docker access, `.env`, writable data directories, and local ports:
   ```bash
   make preflight
   ```

   For a new-machine deploy, fail hard on placeholder secrets and unpinned images:
   ```bash
   make preflight-deploy
   ```

3. **Choose Image Source:**
   For remote GHCR deploys, set these in `.env` to the tags published by CI:
   - `BACKEND_IMAGE`
   - `DASHBOARD_IMAGE`
   - `GATEWAY_IMAGE`

   Example:
   - `ghcr.io/<owner>/council-of-claws-backend:main`
   - `ghcr.io/<owner>/council-of-claws-dashboard:main`
   - `ghcr.io/<owner>/council-of-claws-gateway:main`

   Then pull them explicitly:
   ```bash
   make compose-pull
   ```

   The workflow publishes to GHCR using the repository `GITHUB_TOKEN`. If the package visibility is private, the target machine must authenticate to GHCR before pulling.

   Optional GitHub Actions notifications:
   - `TELEGRAM_BOT_TOKEN` secret
   - `TELEGRAM_CHAT_ID` secret

   When both are configured, the workflow posts a Telegram summary covering checks, image build decisions, and image publish results.

4. **Start the Stack:**
   Fresh machine or first bring-up:
   ```bash
   make launch
   ```

   Fresh machine with the optional tunnel profile:
   ```bash
   make launch-tunnel
   ```

   Direct build/start without the bootstrap wrapper:
   ```bash
   make compose-up-build
   ```

   After the first build, subsequent starts normally use:
   ```bash
   make compose-up
   ```

   Start the optional Cloudflare tunnel profile only when you actually need remote ingress:
   ```bash
   make compose-up-build-tunnel
   ```
   `make launch-tunnel` and `make compose-up-build-tunnel` both read `.env`; `launch-tunnel` adds setup, preflight, and post-start verification.

5. **Verify:**
   Check the dashboard at `http://127.0.0.1:3000`.
   Sign in to `http://127.0.0.1:3000` as `operator` with the password from `OPERATOR_TOKEN`. Use `make gateway-url` to print the dashboard link to OpenClaw. Enter `OPENCLAW_GATEWAY_TOKEN` in the Control UI when prompted.
   Then run:
   ```bash
   make post-start-verify
   ```
   This verifies the dashboard and backend health payloads, checks the OpenClaw `/healthz` endpoint, and runs `coc-tool health`.

## Runtime State

The runtime state lives under `data/`:
- `data/postgres`: Database records (Missions, Tasks, Agents).
- `data/redis`: Real-time state and streams.
- `data/obsidian`: Narrative Markdown memory.
- `data/openclaw`: Orchestrator internal state.

The repo source is separate from that runtime state. OpenClaw loads repo-managed config from `apps/gateway/config/openclaw.json5` and repo-local skills from `.agents/skills`, while its writable state continues to live in `data/openclaw`.

Additional runtime notes:
- PostgreSQL 18 is mounted at `data/postgres -> /var/lib/postgresql`, which matches the image's versioned storage layout.
- The gateway seeds `data/openclaw/config/openclaw.json5` from the repo bootstrap file on first boot only.
- After first boot, runtime edits to `data/openclaw/config/openclaw.json5` persist across restarts.
- To re-seed the gateway config from the repo bootstrap file, remove `data/openclaw/config/openclaw.json5` and restart the gateway.
- The gateway listens on `0.0.0.0` inside the container, while Compose publishes it on `127.0.0.1:${GATEWAY_PORT}` on the host. This is expected and compatible with the optional Cloudflare tunnel.

## Upgrading an existing install

`make setup-env` preserves existing files. Before recreating services, add a unique `OPERATOR_TOKEN` to `.env`. Generate it with `python3 -c 'import secrets; print(secrets.token_urlsafe(32))'` in a private terminal. Replace any placeholder gateway and agent credentials. `make generate-secrets-apply` rotates all three sets of tokens together. It preserves the database settings. Keep `.env` private with `chmod 600 .env`.

Check `COUNCIL_UID` and `COUNCIL_GID` against `id -u` and `id -g` on the destination. Ensure this account can write the OpenClaw, Obsidian, workspace, and log directories. PostgreSQL and Redis manage their own directory ownership. Back up your data before upgrading. Run `make compose-up-build` to recreate the services from source.

## Public routes

Route the dashboard through HTTPS. The dashboard requires HTTP Basic authentication except on `/health`. Its proxy authenticates admin and WebSocket requests to the backend. Keep the backend port on loopback.

For remote OpenClaw access, route a separate HTTPS hostname to the gateway and set `PUBLIC_GATEWAY_URL` and `PUBLIC_GATEWAY_ORIGIN` accordingly. The dashboard's `/gateway` link defaults to `http://127.0.0.1:${GATEWAY_PORT}/` on the browser's machine. Keep credentials out of URLs and approve new devices through OpenClaw.

## Repo-First Handoff

1. Clone the repository.
2. Copy your `.env` file.
3. Run `make preflight-deploy`.
4. Set `BACKEND_IMAGE`, `DASHBOARD_IMAGE`, and `GATEWAY_IMAGE` in `.env` to the GHCR tags you want to deploy.
5. Run `make compose-pull`.
6. Run `make compose-up`.
This path gives you the latest published images and a clean runtime state.

## Resume Existing State

The archive contains private runtime files and may include credentials. Protect it like `.env`. Each service exports a consistent database snapshot. To keep both databases and the filesystem in sync, pause application writers during export. Leave PostgreSQL and Redis running.

```bash
docker compose --env-file .env -f infra/compose/docker-compose.yml stop backend gateway
make state-export
docker compose --env-file .env -f infra/compose/docker-compose.yml start backend gateway
```

The archive under `tmp/` includes a PostgreSQL custom dump, a Redis RDB snapshot, and runtime files including SQLite write-ahead logs. The export skips raw database directories, logs and config backups. Transfer the archive and `.env` separately over a trusted channel.

On the destination, use a fresh checkout with an empty `data/` directory (a tracked `.gitkeep` is fine). Restore before starting the stack or running preflight. Use Python 3.12 or later and Docker Compose. Set the destination UID and GID in `.env`. Import only trusted archives produced by this version of `make state-export`. Older raw data archives require a new export from the original installation.

```bash
make state-import ARCHIVE=tmp/council-state-YYYYMMDDTHHMMSSZ.tar.gz
make preflight-deploy
make compose-up
make post-start-verify
```

The importer rebuilds PostgreSQL and Redis in a temporary Compose project and installs the restored directory after both succeed. Check a known task and its Obsidian note before retiring the old installation.
