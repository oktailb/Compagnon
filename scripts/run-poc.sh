#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

if [[ ! -x "$ROOT_DIR/target/debug/gnome-companion-daemon" && ! -x "$ROOT_DIR/target/release/gnome-companion-daemon" ]]; then
  echo "Compilation du daemon Rust..."
  cargo build --bin gnome-companion-daemon
fi

exec python3 "$ROOT_DIR/ui/gnome-companion-ui.py" "$@"
