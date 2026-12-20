#!/usr/bin/env bash
set -euo pipefail
exec bash "$(dirname "${BASH_SOURCE[0]}")/stack.sh" api ApiTests.test_auth ApiTests.test_lifecycle
