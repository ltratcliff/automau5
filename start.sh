#!/usr/bin/env bash
# Run automau5.
#   ./start.sh            launch the desktop app (Tauri dev mode)
#   ./start.sh cli ARGS   run the `am` CLI with ARGS (e.g. ./start.sh cli --help)
set -euo pipefail

cd "$(dirname "$(readlink -f "$0")")"

# On NixOS, re-run inside the repo's nix-shell so the native libs are found.
if [[ -z "${IN_NIX_SHELL:-}" ]] && command -v nix-shell >/dev/null && [[ -f shell.nix ]]; then
    exec nix-shell --run "$(printf '%q ' "$0" "$@")"
fi

if [[ "${1:-}" == "cli" ]]; then
    shift
    exec cargo run --release --bin am -- "$@"
fi

cd app
[[ -d node_modules ]] || npm install
exec npm run tauri dev
