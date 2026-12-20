#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

python3 - "${ENV_FILE:-.env}" "${1:-}" <<'PY'
import os
import secrets
import sys
import tempfile
from pathlib import Path

path = Path(sys.argv[1])
agents = ["director", "contractor", "architect", "senior-engineer", "junior-engineer", "intern"]
values = {
    "OPERATOR_TOKEN": secrets.token_urlsafe(32),
    "OPENCLAW_GATEWAY_TOKEN": secrets.token_urlsafe(32),
    "AGENT_TOKENS": ",".join(f"{a}={secrets.token_urlsafe(32)}" for a in agents),
}
if sys.argv[2] in ("--apply", "--setup"):
    if sys.argv[2] == "--setup":
        if path.exists():
            raise SystemExit(f"{path} already exists")
        template = Path(".env.example").read_text()
        values.update(COUNCIL_UID=str(os.getuid()), COUNCIL_GID=str(os.getgid()))
        template = template.replace("change-me", secrets.token_urlsafe(24))
    else:
        template = path.read_text()
    lines = [line for line in template.splitlines() if line.partition("=")[0] not in values]
    with tempfile.NamedTemporaryFile(mode="w", dir=path.parent, delete=False) as temp:
        temp.write("\n".join(lines) + "\n")
        for key, value in values.items():
            temp.write(f"{key}={value}\n")
    os.replace(temp.name, path)
    print(f"Updated {path} (mode 0600)")
else:
    for key, value in values.items():
        print(f"{key}={value}")
PY
