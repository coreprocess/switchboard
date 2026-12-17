#!/usr/bin/env bash
# Runs the server on this machine with the settings in .env (git-ignored; README.md lists the variables).
set -euo pipefail
cd "$(dirname "$0")/.."
set -a
. ./.env
set +a
cd rs
exec cargo run -p switchboard-server
