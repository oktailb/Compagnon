# GNOME Companion — Spécification D-Bus (Phase 0 / POC)

## 1. Service Daemon (`org.gnome.Companion.Daemon`)

- **Bus :** Session Bus
- **Object Path :** `/org/gnome/Companion/Daemon`
- **Interface :** `org.gnome.Companion.Daemon`

### Méthodes
- `Ping() -> s` : renvoie la version et l'état du daemon (JSON).
- `GetConfig() -> s` : renvoie la configuration actuelle (JSON, **sans jamais exposer de clé API** — inclut seulement `has_api_key: bool`).
- `UpdateConfig(config_json: s) -> s` : met à jour la configuration non-secrète (`provider`, `model`, `base_url`, `blacklist`, `system_prompt_extra`).
- `SetApiKey(provider: s, api_key: s) -> b` : stocke la clé API dans GNOME Keyring via `oo7` (vide = suppression).
- `ClearHistory() -> b` : réinitialise l'historique de session en mémoire.
- `SendMessage(user_text: s) -> s` : lance un tour de conversation asynchrone et renvoie un `request_id` (UUID). Les événements arrivent via les signaux ci-dessous.
- `RunEnvironmentAudit() -> s` : exécute directement les outils L0 de découverte (système, fenêtres, apps, fichiers récents, répertoire courant) sans appel LLM et renvoie un rapport JSON structuré.
- `GetTelemetry() -> s` : renvoie les métriques de session, contexte restant, consommation 7 jours (avec taux de cache) et fenêtre glissante 5 heures (JSON).
- `GetAuditLog(limit: u) -> s` : lit les `limit` dernières entrées de `~/.local/state/gnome-companion/audit.jsonl`.

### Signaux
- `ChatEvent(request_id: s, event_type: s, payload_json: s)` :
  - `status` : `{"phase": "thinking" | "tool_running" | "streaming" | "idle", "detail": "..."}`
  - `tool_start` : `{"tool": "os_list_apps", "level": "L0", "args": {...}}`
  - `tool_result` : `{"tool": "os_list_apps", "level": "L0", "success": true, "summary": "...", "data": {...}}`
  - `text_delta` : `{"delta": "..."}`
  - `message_done` : `{"text": "...", "provider": "...", "model": "...", "tool_calls": N}`
  - `error` : `{"message": "..."}`

---

## 2. Pont Extension GNOME Shell (`org.gnome.Companion.Shell`)

- **Bus :** Session Bus
- **Object Path :** `/org/gnome/Companion/Shell`
- **Interface :** `org.gnome.Companion.Shell`

### Méthodes
- `GetOpenWindows() -> s` : renvoie la liste JSON des fenêtres ouvertes (hors applications blacklistées, qui sont masquées).
- `GetActiveWindow() -> s` : renvoie la fenêtre active JSON (ou `{"redacted": true}` si blacklistée).
- `GetWorkspaces() -> s` : renvoie les espaces de travail et l'espace actif.
- `SetStatus(status: s) -> b` : met à jour l'icône de la barre supérieure (`idle`, `thinking`, `acting`, `disconnected`).
- `SetBlacklist(apps: as) -> b` : met à jour la liste noire d'applications sensibles côté extension.
