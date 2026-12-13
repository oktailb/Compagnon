#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
EXT_UUID="gnome-companion@gallustech.dev"
EXT_DEST="$HOME/.local/share/gnome-shell/extensions/$EXT_UUID"
BIN_DIR="$HOME/.local/bin"

mkdir -p "$HOME/.local/share/gnome-shell/extensions" "$BIN_DIR" "$HOME/.config/systemd/user"

# Build release binary if absent
if [[ ! -x "$ROOT_DIR/target/release/gnome-companion-daemon" ]]; then
  echo "Compilation release de gnome-companion-daemon..."
  (cd "$ROOT_DIR" && cargo build --release --bin gnome-companion-daemon)
fi

ln -sfn "$ROOT_DIR/target/release/gnome-companion-daemon" "$BIN_DIR/gnome-companion-daemon"
ln -sfn "$ROOT_DIR/ui/gnome-companion-ui.py" "$BIN_DIR/gnome-companion-ui"
chmod +x "$ROOT_DIR/ui/gnome-companion-ui.py" "$ROOT_DIR/scripts/run-poc.sh"

ln -sfn "$ROOT_DIR/extension/$EXT_UUID" "$EXT_DEST"
cp "$ROOT_DIR/systemd/gnome-companion-daemon.service" "$HOME/.config/systemd/user/"

echo "Installation locale effectuée :"
echo "  - Daemon    : $BIN_DIR/gnome-companion-daemon"
echo "  - UI GTK4   : $BIN_DIR/gnome-companion-ui"
echo "  - Extension : $EXT_DEST"
echo ""
echo "Pour activer le service systemd :"
echo "  systemctl --user daemon-reload && systemctl --user enable --now gnome-companion-daemon.service"
echo ""
echo "Pour activer l'extension GNOME Shell (après reconnexion de session Wayland si nouvellement ajoutée) :"
echo "  gnome-extensions enable $EXT_UUID"
