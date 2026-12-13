# GNOME Companion (POC)

Compagnon IA natif, **local-first** et **strictement collaboratif** pour GNOME / Wayland.

Voir [ROADMAP.md](ROADMAP.md) pour le cahier des charges complet et l'analyse technique.

## Architecture du POC

- **`crates/companion-daemon`** (`gnome-companion-daemon`) — Daemon Rust léger (`~18 Mo` RSS au repos) exposé sur le Session Bus D-Bus (`org.gnome.Companion.Daemon`).
  - **BYOK** : Google Gemini, OpenAI, Anthropic (Claude), Ollama local et API compatibles OpenAI (`llama.cpp`, OpenRouter, vLLM…).
  - **Secrets** : stockage des clés API dans **GNOME Keyring** via `oo7` (jamais en clair dans la config).
  - **Outils L0/L1 (lecture seule)** : `os_system_info`, `os_list_windows`, `os_list_apps`, `fs_list_dir`, `fs_recent_files`, `fs_search_files` (TinySPARQL), `fs_read_file`, `os_check_local_llms`.
  - **Sécurité & Audit** : blocage des dossiers/fichiers sensibles (`~/.ssh`, `~/.gnupg`, `.env`, etc.), blacklist d'apps sensibles, marquage `[UNTRUSTED_TOOL_OUTPUT]` et journal `~/.local/state/gnome-companion/audit.jsonl`.
- **`ui/gnome-companion-ui.py`** — Interface de chat native **GTK4 / Libadwaita** communiquant uniquement en D-Bus avec le daemon (streaming, cartes dépliables des appels d'outils, puces d'actions rapides `[action:Label|Prompt]`, préférences BYOK et lecteur du journal d'audit).
- **`extension/gnome-companion@gallustech.dev`** — Extension GNOME Shell (46–51) exposant le pont D-Bus `org.gnome.Companion.Shell` (fenêtres ouvertes, fenêtre active, espaces de travail, filtrage blacklist) et l'indicateur Top Bar.

## Démarrage rapide

```bash
# 1. Lancer directement le POC (compile si besoin, démarre le daemon et ouvre le chat GTK4)
./scripts/run-poc.sh
```

Dans l'interface :
- Cliquez sur **⚡ Audit local instantané (sans clé API)** ou tapez `/env` pour tester immédiatement la découverte de votre bureau.
- Cliquez sur **⚙ (Paramètres)** pour choisir votre fournisseur LLM et enregistrer votre clé API dans GNOME Keyring (ou sélectionner Ollama en local).

### Commandes CLI utiles (daemon)

```bash
# Audit L0 complet en terminal
./target/debug/gnome-companion-daemon audit

# Appeler un outil individuellement
./target/debug/gnome-companion-daemon tool os_system_info '{}'
./target/debug/gnome-companion-daemon tool os_list_apps '{"query":"gimp"}'
./target/debug/gnome-companion-daemon tool fs_search_files '{"query":"pdf"}'
```

### Installation locale (systemd + extension GNOME Shell)

```bash
./scripts/install-local.sh
systemctl --user daemon-reload
systemctl --user enable --now gnome-companion-daemon.service
# Puis (après reconnexion de session Wayland si l'extension vient d'être ajoutée) :
gnome-extensions enable gnome-companion@gallustech.dev
```
