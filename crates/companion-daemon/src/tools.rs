use crate::config::AppConfig;
use crate::security::{
    AuditEntry, PermissionLevel, check_path_allowed, expand_user_path, is_app_blacklisted,
    record_audit,
};
use crate::shell_bridge::ShellBridge;
use chrono::{DateTime, Utc};
use quick_xml::Reader;
use quick_xml::events::Event;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::process::Command;
use url::Url;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolSpec {
    pub name: String,
    pub level: PermissionLevel,
    pub description: String,
    pub parameters: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolResult {
    pub tool: String,
    pub level: PermissionLevel,
    pub success: bool,
    pub summary: String,
    pub data: Value,
}

pub fn list_tool_specs() -> Vec<ToolSpec> {
    vec![
        ToolSpec {
            name: "os_system_info".into(),
            level: PermissionLevel::L0,
            description: "Inspect the real Linux/GNOME working environment: OS/distro, kernel, GNOME Shell version, Wayland/X11 session, CPU, RAM, disk usage, user home, and XDG folders.".into(),
            parameters: json!({
                "type": "object",
                "properties": {},
                "required": []
            }),
        },
        ToolSpec {
            name: "os_list_windows".into(),
            level: PermissionLevel::L0,
            description: "Inspect currently open windows, the focused window, and active workspaces via the GNOME Shell extension bridge (excluding blacklisted sensitive apps).".into(),
            parameters: json!({
                "type": "object",
                "properties": {},
                "required": []
            }),
        },
        ToolSpec {
            name: "os_list_apps".into(),
            level: PermissionLevel::L0,
            description: "List installed desktop applications discovered from system, user, and Flatpak .desktop files. Optionally filter by keyword or category.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "Optional case-insensitive filter matching app name, comment, id, or category."
                    },
                    "limit": {
                        "type": "integer",
                        "description": "Maximum number of apps to return (default 40, max 150)."
                    }
                },
                "required": []
            }),
        },
        ToolSpec {
            name: "fs_list_dir".into(),
            level: PermissionLevel::L0,
            description: "List files and folders inside a directory (defaults to user home `~`). Sensitive credential folders are blocked.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "Directory path to list, e.g. `~`, `~/Documents`, or an absolute path."
                    },
                    "include_hidden": {
                        "type": "boolean",
                        "description": "Whether to include dotfiles (default false)."
                    },
                    "limit": {
                        "type": "integer",
                        "description": "Maximum entries to return (default 80, max 200)."
                    }
                },
                "required": []
            }),
        },
        ToolSpec {
            name: "fs_recent_files".into(),
            level: PermissionLevel::L0,
            description: "Read GNOME's recently used files (~/.local/share/recently-used.xbel), sorted by most recent.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "Optional substring filter on filename, path, or MIME type."
                    },
                    "limit": {
                        "type": "integer",
                        "description": "Maximum number of recent files to return (default 20, max 60)."
                    }
                },
                "required": []
            }),
        },
        ToolSpec {
            name: "fs_search_files".into(),
            level: PermissionLevel::L0,
            description: "Search local indexed files by filename or keyword via GNOME TinySPARQL (Tracker3 / localsearch).".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "Search keyword (filename or document term)."
                    },
                    "limit": {
                        "type": "integer",
                        "description": "Maximum results (default 20, max 50)."
                    }
                },
                "required": ["query"]
            }),
        },
        ToolSpec {
            name: "fs_read_file".into(),
            level: PermissionLevel::L1,
            description: "Read a UTF-8 text file (capped at 24 KiB by default, max 64 KiB). Sensitive files (.env, keys, ~/.ssh, etc.) are blocked.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "File path to read (supports `~`)."
                    },
                    "max_bytes": {
                        "type": "integer",
                        "description": "Maximum bytes to read (default 24576, hard cap 65536)."
                    }
                },
                "required": ["path"]
            }),
        },
        ToolSpec {
            name: "os_check_local_llms".into(),
            level: PermissionLevel::L0,
            description: "Check whether local LLM servers (Ollama on :11434, llama.cpp on :8080) are currently running and list their available models.".into(),
            parameters: json!({
                "type": "object",
                "properties": {},
                "required": []
            }),
        },
    ]
}

pub fn tool_level(name: &str) -> PermissionLevel {
    list_tool_specs()
        .into_iter()
        .find(|t| t.name == name)
        .map(|t| t.level)
        .unwrap_or(PermissionLevel::L4)
}

pub async fn execute_tool(
    name: &str,
    args: &Value,
    cfg: &AppConfig,
    shell: &ShellBridge,
) -> ToolResult {
    let level = tool_level(name);
    let result = match name {
        "os_system_info" => tool_os_system_info().await,
        "os_list_windows" => tool_os_list_windows(cfg, shell).await,
        "os_list_apps" => tool_os_list_apps(args, cfg),
        "fs_list_dir" => tool_fs_list_dir(args),
        "fs_recent_files" => tool_fs_recent_files(args),
        "fs_search_files" => tool_fs_search_files(args).await,
        "fs_read_file" => tool_fs_read_file(args),
        "os_check_local_llms" => tool_os_check_local_llms().await,
        other => ToolResult {
            tool: other.to_string(),
            level: PermissionLevel::L4,
            success: false,
            summary: format!("Outil inconnu ou interdit (L4) : {other}"),
            data: json!({ "error": format!("Unknown or disallowed tool: {other}") }),
        },
    };

    record_audit(&AuditEntry {
        timestamp: Utc::now(),
        tool: name.to_string(),
        level,
        decision: if result.success {
            "allowed_auto".to_string()
        } else {
            "denied_or_failed".to_string()
        },
        args: args.clone(),
        summary: result.summary.clone(),
    });

    result
}

pub async fn run_full_environment_audit(cfg: &AppConfig, shell: &ShellBridge) -> Value {
    let sys = execute_tool("os_system_info", &json!({}), cfg, shell).await;
    let wins = execute_tool("os_list_windows", &json!({}), cfg, shell).await;
    let apps = execute_tool("os_list_apps", &json!({"limit": 30}), cfg, shell).await;
    let recent = execute_tool("fs_recent_files", &json!({"limit": 12}), cfg, shell).await;
    let home = execute_tool("fs_list_dir", &json!({"path": "~", "limit": 30}), cfg, shell).await;
    let llms = execute_tool("os_check_local_llms", &json!({}), cfg, shell).await;

    json!({
        "generated_at": Utc::now().to_rfc3339(),
        "system": sys.data,
        "windows": wins.data,
        "apps": apps.data,
        "recent_files": recent.data,
        "home_dir": home.data,
        "local_llms": llms.data,
    })
}

async fn run_cmd_capture(program: &str, args: &[&str]) -> Option<String> {
    let out = tokio::time::timeout(
        Duration::from_secs(3),
        Command::new(program)
            .args(args)
            .env("PAGER", "cat")
            .env("LC_ALL", "C")
            .output(),
    )
    .await
    .ok()?
    .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

async fn tool_os_system_info() -> ToolResult {
    let os_release = parse_os_release();
    let kernel = run_cmd_capture("uname", &["-r"]).await.unwrap_or_default();
    let arch = run_cmd_capture("uname", &["-m"]).await.unwrap_or_default();
    let gnome_version = run_cmd_capture("gnome-shell", &["--version"])
        .await
        .unwrap_or_else(|| "inconnu".to_string());
    let hostname = fs::read_to_string("/etc/hostname")
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|_| env::var("HOSTNAME").unwrap_or_else(|_| "localhost".into()));

    let (cpu_model, cpu_cores) = parse_cpu_info();
    let (mem_total_gib, mem_avail_gib) = parse_mem_info();
    let disk_home = parse_disk_usage(dirs::home_dir().as_deref().unwrap_or(Path::new("/"))).await;

    let home = dirs::home_dir().map(|p| p.display().to_string());
    let xdg_dirs = json!({
        "desktop": dirs::desktop_dir().map(|p| p.display().to_string()),
        "documents": dirs::document_dir().map(|p| p.display().to_string()),
        "downloads": dirs::download_dir().map(|p| p.display().to_string()),
        "pictures": dirs::picture_dir().map(|p| p.display().to_string()),
        "music": dirs::audio_dir().map(|p| p.display().to_string()),
        "videos": dirs::video_dir().map(|p| p.display().to_string()),
    });

    let distro = os_release
        .get("PRETTY_NAME")
        .cloned()
        .unwrap_or_else(|| "Linux".to_string());
    let desktop = env::var("XDG_CURRENT_DESKTOP").unwrap_or_else(|_| "unknown".into());
    let session = env::var("XDG_SESSION_TYPE").unwrap_or_else(|_| "unknown".into());

    let data = json!({
        "distro": distro,
        "kernel": kernel,
        "arch": arch,
        "hostname": hostname,
        "user": env::var("USER").unwrap_or_else(|_| "unknown".into()),
        "home": home,
        "desktop": desktop,
        "session_type": session,
        "gnome_shell": gnome_version,
        "cpu": {
            "model": cpu_model,
            "logical_cores": cpu_cores,
        },
        "memory": {
            "total_gib": mem_total_gib,
            "available_gib": mem_avail_gib,
        },
        "disk_home": disk_home,
        "xdg_dirs": xdg_dirs,
    });

    let summary = format!(
        "{distro} ({gnome_version}, {session}) — {cpu_cores} cœurs, {mem_avail_gib:.1}/{mem_total_gib:.1} GiB RAM libre"
    );

    ToolResult {
        tool: "os_system_info".into(),
        level: PermissionLevel::L0,
        success: true,
        summary,
        data,
    }
}

fn parse_os_release() -> HashMap<String, String> {
    let mut map = HashMap::new();
    if let Ok(raw) = fs::read_to_string("/etc/os-release") {
        for line in raw.lines() {
            if let Some((k, v)) = line.split_once('=') {
                map.insert(k.trim().to_string(), v.trim().trim_matches('"').to_string());
            }
        }
    }
    map
}

fn parse_cpu_info() -> (String, usize) {
    let raw = fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
    let mut model = String::from("Inconnu");
    let mut cores = 0usize;
    for line in raw.lines() {
        if line.starts_with("processor") {
            cores += 1;
        } else if model == "Inconnu" && line.starts_with("model name") {
            if let Some((_, v)) = line.split_once(':') {
                model = v.trim().to_string();
            }
        }
    }
    (model, cores)
}

fn parse_mem_info() -> (f64, f64) {
    let raw = fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let mut total_kb = 0f64;
    let mut avail_kb = 0f64;
    for line in raw.lines() {
        if line.starts_with("MemTotal:") {
            total_kb = line
                .split_whitespace()
                .nth(1)
                .and_then(|v| v.parse::<f64>().ok())
                .unwrap_or(0.0);
        } else if line.starts_with("MemAvailable:") {
            avail_kb = line
                .split_whitespace()
                .nth(1)
                .and_then(|v| v.parse::<f64>().ok())
                .unwrap_or(0.0);
        }
    }
    let kib_to_gib = 1024.0 * 1024.0;
    (
        (total_kb / kib_to_gib * 10.0).round() / 10.0,
        (avail_kb / kib_to_gib * 10.0).round() / 10.0,
    )
}

async fn parse_disk_usage(path: &Path) -> Value {
    let path_str = path.to_string_lossy().to_string();
    if let Some(out) = run_cmd_capture("df", &["-hP", &path_str]).await {
        if let Some(line) = out.lines().nth(1) {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() >= 6 {
                return json!({
                    "filesystem": parts[0],
                    "size": parts[1],
                    "used": parts[2],
                    "available": parts[3],
                    "use_percent": parts[4],
                    "mount": parts[5],
                });
            }
        }
    }
    json!(null)
}

async fn tool_os_list_windows(cfg: &AppConfig, shell: &ShellBridge) -> ToolResult {
    let snap = shell.snapshot().await;
    if snap
        .get("extension_connected")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        // Double-filter blacklist on daemon side as defense in depth
        let raw_windows = snap
            .get("windows")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut filtered = Vec::new();
        let mut redacted_count = 0usize;
        for w in raw_windows {
            let wm = w.get("wm_class").and_then(Value::as_str).unwrap_or("");
            let app_id = w.get("app_id").and_then(Value::as_str).unwrap_or("");
            let title = w.get("title").and_then(Value::as_str).unwrap_or("");
            if is_app_blacklisted(wm, &cfg.blacklist)
                || is_app_blacklisted(app_id, &cfg.blacklist)
                || is_app_blacklisted(title, &cfg.blacklist)
            {
                redacted_count += 1;
                continue;
            }
            filtered.push(w);
        }

        let summary = format!(
            "{} fenêtre(s) ouverte(s) via l'extension GNOME Shell ({} masquée(s) par blacklist)",
            filtered.len(),
            redacted_count
        );
        return ToolResult {
            tool: "os_list_windows".into(),
            level: PermissionLevel::L0,
            success: true,
            summary,
            data: json!({
                "extension_connected": true,
                "active_window": snap.get("active_window").cloned().unwrap_or(Value::Null),
                "workspaces": snap.get("workspaces").cloned().unwrap_or(Value::Null),
                "windows": filtered,
                "redacted_count": redacted_count,
            }),
        };
    }

    // Fallback when extension is not enabled yet: report clearly + sample user GUI/app processes
    let user = env::var("USER").unwrap_or_default();
    let ps_out = run_cmd_capture("ps", &["-u", &user, "-o", "comm="])
        .await
        .unwrap_or_default();
    let mut running_procs: Vec<String> = ps_out
        .lines()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && !is_app_blacklisted(s, &cfg.blacklist))
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    running_procs.sort();

    ToolResult {
        tool: "os_list_windows".into(),
        level: PermissionLevel::L0,
        success: true,
        summary: format!(
            "Extension GNOME Shell non connectée — fallback sur {} processus utilisateur actifs",
            running_procs.len()
        ),
        data: json!({
            "extension_connected": false,
            "note": "L'extension GNOME Shell (org.gnome.Companion.Shell) n'est pas encore activée. Les titres de fenêtres Wayland exacts seront disponibles une fois l'extension activée.",
            "running_user_processes": running_procs,
        }),
    }
}

#[derive(Debug, Clone, Serialize)]
struct DesktopApp {
    id: String,
    name: String,
    comment: String,
    categories: Vec<String>,
    source: String,
}

fn tool_os_list_apps(args: &Value, cfg: &AppConfig) -> ToolResult {
    let query = args
        .get("query")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(40)
        .clamp(1, 150) as usize;

    let mut dirs_to_scan: Vec<(PathBuf, &str)> = vec![
        (PathBuf::from("/usr/share/applications"), "system"),
        (
            PathBuf::from("/var/lib/flatpak/exports/share/applications"),
            "flatpak_system",
        ),
    ];
    if let Some(data_local) = dirs::data_local_dir() {
        dirs_to_scan.push((data_local.join("applications"), "user"));
        dirs_to_scan.push((
            data_local.join("flatpak/exports/share/applications"),
            "flatpak_user",
        ));
    }

    let mut by_id: BTreeMap<String, DesktopApp> = BTreeMap::new();
    for (dir, source) in dirs_to_scan {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("desktop") {
                continue;
            }
            if let Some(app) = parse_desktop_file(&path, source) {
                if is_app_blacklisted(&app.id, &cfg.blacklist)
                    || is_app_blacklisted(&app.name, &cfg.blacklist)
                {
                    continue;
                }
                by_id.insert(app.id.clone(), app);
            }
        }
    }

    let total_installed = by_id.len();
    let mut apps: Vec<DesktopApp> = by_id
        .into_values()
        .filter(|app| {
            if query.is_empty() {
                return true;
            }
            app.name.to_ascii_lowercase().contains(&query)
                || app.id.to_ascii_lowercase().contains(&query)
                || app.comment.to_ascii_lowercase().contains(&query)
                || app
                    .categories
                    .iter()
                    .any(|c| c.to_ascii_lowercase().contains(&query))
        })
        .collect();
    apps.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));

    let matched = apps.len();
    apps.truncate(limit);

    let summary = if query.is_empty() {
        format!(
            "{} application(s) retournée(s) sur {} installées (.desktop / Flatpak)",
            apps.len(),
            total_installed
        )
    } else {
        format!(
            "{} correspondance(s) pour « {query} » (sur {} apps installées)",
            matched, total_installed
        )
    };

    ToolResult {
        tool: "os_list_apps".into(),
        level: PermissionLevel::L0,
        success: true,
        summary,
        data: json!({
            "total_installed": total_installed,
            "matched": matched,
            "returned": apps.len(),
            "apps": apps,
        }),
    }
}

fn parse_desktop_file(path: &Path, source: &str) -> Option<DesktopApp> {
    let raw = fs::read_to_string(path).ok()?;
    let mut in_entry = false;
    let mut entry_type = String::new();
    let mut name = String::new();
    let mut name_fr = String::new();
    let mut comment = String::new();
    let mut comment_fr = String::new();
    let mut categories = Vec::new();
    let mut no_display = false;
    let mut hidden = false;

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_entry = trimmed == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        let Some((k, v)) = trimmed.split_once('=') else {
            continue;
        };
        let k = k.trim();
        let v = v.trim();
        match k {
            "Type" => entry_type = v.to_string(),
            "Name" => name = v.to_string(),
            "Name[fr]" => name_fr = v.to_string(),
            "Comment" => comment = v.to_string(),
            "Comment[fr]" => comment_fr = v.to_string(),
            "Categories" => {
                categories = v
                    .split(';')
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                    .collect();
            }
            "NoDisplay" => no_display = v.eq_ignore_ascii_case("true"),
            "Hidden" => hidden = v.eq_ignore_ascii_case("true"),
            _ => {}
        }
    }

    if entry_type != "Application" || no_display || hidden || name.is_empty() {
        return None;
    }

    let id = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(&name)
        .to_string();

    Some(DesktopApp {
        id,
        name: if !name_fr.is_empty() { name_fr } else { name },
        comment: if !comment_fr.is_empty() {
            comment_fr
        } else {
            comment
        },
        categories,
        source: source.to_string(),
    })
}

fn tool_fs_list_dir(args: &Value) -> ToolResult {
    let raw_path = args.get("path").and_then(Value::as_str).unwrap_or("~");
    let include_hidden = args
        .get("include_hidden")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(80)
        .clamp(1, 200) as usize;

    let path = expand_user_path(raw_path);
    if let Err(msg) = check_path_allowed(&path) {
        return ToolResult {
            tool: "fs_list_dir".into(),
            level: PermissionLevel::L0,
            success: false,
            summary: msg.clone(),
            data: json!({ "error": msg }),
        };
    }

    let read_dir = match fs::read_dir(&path) {
        Ok(rd) => rd,
        Err(e) => {
            return ToolResult {
                tool: "fs_list_dir".into(),
                level: PermissionLevel::L0,
                success: false,
                summary: format!("Impossible de lire {} : {e}", path.display()),
                data: json!({ "error": e.to_string(), "path": path.display().to_string() }),
            };
        }
    };

    let mut entries = Vec::new();
    for entry in read_dir.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !include_hidden && name.starts_with('.') {
            continue;
        }
        let full = entry.path();
        if check_path_allowed(&full).is_err() {
            continue;
        }
        let meta = entry.metadata().ok();
        let kind = match &meta {
            Some(m) if m.is_dir() => "dir",
            Some(m) if m.is_symlink() => "symlink",
            _ => "file",
        };
        let size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
        let modified = meta
            .as_ref()
            .and_then(|m| m.modified().ok())
            .map(|t| DateTime::<Utc>::from(t).to_rfc3339());
        entries.push(json!({
            "name": name,
            "kind": kind,
            "size_bytes": size,
            "modified": modified,
        }));
    }

    entries.sort_by(|a, b| {
        let ka = a.get("kind").and_then(Value::as_str).unwrap_or("");
        let kb = b.get("kind").and_then(Value::as_str).unwrap_or("");
        let na = a.get("name").and_then(Value::as_str).unwrap_or("");
        let nb = b.get("name").and_then(Value::as_str).unwrap_or("");
        (ka != "dir")
            .cmp(&(kb != "dir"))
            .then_with(|| na.to_lowercase().cmp(&nb.to_lowercase()))
    });

    let total = entries.len();
    entries.truncate(limit);

    ToolResult {
        tool: "fs_list_dir".into(),
        level: PermissionLevel::L0,
        success: true,
        summary: format!(
            "{} : {} élément(s) ({} affiché(s))",
            path.display(),
            total,
            entries.len()
        ),
        data: json!({
            "path": path.display().to_string(),
            "total": total,
            "entries": entries,
        }),
    }
}

#[derive(Debug, Clone, Serialize)]
struct RecentFileEntry {
    path: String,
    mime_type: String,
    modified: String,
    exists: bool,
    apps: Vec<String>,
}

fn tool_fs_recent_files(args: &Value) -> ToolResult {
    let query = args
        .get("query")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(20)
        .clamp(1, 60) as usize;

    let xbel_path = dirs::data_local_dir()
        .unwrap_or_else(|| expand_user_path("~/.local/share"))
        .join("recently-used.xbel");

    let raw = match fs::read_to_string(&xbel_path) {
        Ok(r) => r,
        Err(e) => {
            return ToolResult {
                tool: "fs_recent_files".into(),
                level: PermissionLevel::L0,
                success: false,
                summary: format!("Impossible de lire recently-used.xbel : {e}"),
                data: json!({ "error": e.to_string() }),
            };
        }
    };

    let mut reader = Reader::from_str(&raw);
    reader.config_mut().trim_text(true);
    let mut buf = Vec::new();
    let mut items: Vec<RecentFileEntry> = Vec::new();
    let mut current: Option<RecentFileEntry> = None;

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) | Ok(Event::Empty(ref e)) => {
                let tag = String::from_utf8_lossy(e.name().as_ref()).to_string();
                if tag == "bookmark" {
                    let mut href = String::new();
                    let mut modified = String::new();
                    for attr in e.attributes().flatten() {
                        let k = String::from_utf8_lossy(attr.key.as_ref());
                        let v = String::from_utf8_lossy(&attr.value);
                        if k == "href" {
                            href = v.to_string();
                        } else if k == "modified" || (k == "visited" && modified.is_empty()) {
                            modified = v.to_string();
                        }
                    }
                    if let Ok(url) = Url::parse(&href) {
                        if url.scheme() == "file" {
                            if let Ok(file_path) = url.to_file_path() {
                                let path_str = file_path.display().to_string();
                                // Skip FUSE/gvfs mounts and sensitive dotfiles purely lexically (no blocking I/O)
                                if !path_str.contains("/gvfs/")
                                    && !path_str.contains("/.ssh")
                                    && !path_str.contains("/.gnupg")
                                    && !path_str.contains("/.aws")
                                    && !path_str.contains("/.local/share/keyrings")
                                    && !path_str.ends_with("/.env")
                                {
                                    current = Some(RecentFileEntry {
                                        exists: true,
                                        path: path_str,
                                        mime_type: String::new(),
                                        modified,
                                        apps: Vec::new(),
                                    });
                                }
                            }
                        }
                    }
                } else if let Some(ref mut item) = current {
                    if tag.ends_with("mime-type") {
                        for attr in e.attributes().flatten() {
                            if attr.key.as_ref() == b"type" {
                                item.mime_type = String::from_utf8_lossy(&attr.value).to_string();
                            }
                        }
                    } else if tag.ends_with("application") {
                        for attr in e.attributes().flatten() {
                            if attr.key.as_ref() == b"name" {
                                let app = String::from_utf8_lossy(&attr.value).to_string();
                                if !item.apps.contains(&app) {
                                    item.apps.push(app);
                                }
                            }
                        }
                    }
                }
            }
            Ok(Event::End(ref e)) => {
                if e.name().as_ref() == b"bookmark" {
                    if let Some(item) = current.take() {
                        items.push(item);
                    }
                }
            }
            Ok(Event::Eof) => break,
            Err(_) => break,
            _ => {}
        }
        buf.clear();
    }

    items.sort_by(|a, b| b.modified.cmp(&a.modified));
    let mut filtered: Vec<RecentFileEntry> = items
        .into_iter()
        .filter(|item| {
            if query.is_empty() {
                return true;
            }
            item.path.to_ascii_lowercase().contains(&query)
                || item.mime_type.to_ascii_lowercase().contains(&query)
        })
        .take(limit)
        .collect();

    // Verify existence & security only on the small final slice
    let mut verified = Vec::with_capacity(filtered.len());
    for mut item in filtered.drain(..) {
        let p = Path::new(&item.path);
        if check_path_allowed(p).is_err() {
            continue;
        }
        item.exists = p.exists();
        verified.push(item);
    }
    let filtered = verified;

    ToolResult {
        tool: "fs_recent_files".into(),
        level: PermissionLevel::L0,
        success: true,
        summary: format!("{} fichier(s) récent(s) trouvé(s)", filtered.len()),
        data: json!({
            "count": filtered.len(),
            "files": filtered,
        }),
    }
}

async fn tool_fs_search_files(args: &Value) -> ToolResult {
    let query = args
        .get("query")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    if query.is_empty() {
        return ToolResult {
            tool: "fs_search_files".into(),
            level: PermissionLevel::L0,
            success: false,
            summary: "Le paramètre `query` est requis.".into(),
            data: json!({ "error": "Missing query parameter" }),
        };
    }
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(20)
        .clamp(1, 50);

    // Escape SPARQL string literal strictly
    let escaped = query.replace('\\', "\\\\").replace('"', "\\\"");
    let sparql = format!(
        "SELECT ?url ?mime WHERE {{ \
            ?f a nfo:FileDataObject ; nie:url ?url . \
            OPTIONAL {{ ?f nie:mimeType ?mime }} . \
            FILTER(CONTAINS(LCASE(STR(?url)), LCASE(\"{escaped}\"))) \
        }} LIMIT {limit}"
    );

    let out = run_cmd_capture(
        "tinysparql",
        &[
            "query",
            "--dbus-service=org.freedesktop.Tracker3.Miner.Files",
            &sparql,
        ],
    )
    .await;

    let mut results = Vec::new();
    if let Some(raw) = out {
        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with("file://") {
                let mut parts = trimmed.splitn(2, ',');
                let url_str = parts.next().unwrap_or("").trim();
                let mime = parts.next().unwrap_or("").trim();
                if let Ok(url) = Url::parse(url_str) {
                    if let Ok(path) = url.to_file_path() {
                        if check_path_allowed(&path).is_ok() {
                            results.push(json!({
                                "path": path.display().to_string(),
                                "mime_type": if mime.is_empty() { Value::Null } else { json!(mime) },
                                "exists": path.exists(),
                            }));
                        }
                    }
                }
            }
        }
    }

    ToolResult {
        tool: "fs_search_files".into(),
        level: PermissionLevel::L0,
        success: true,
        summary: format!(
            "TinySPARQL : {} résultat(s) pour « {query} »",
            results.len()
        ),
        data: json!({
            "engine": "tinysparql",
            "query": query,
            "count": results.len(),
            "files": results,
        }),
    }
}

fn tool_fs_read_file(args: &Value) -> ToolResult {
    let raw_path = args.get("path").and_then(Value::as_str).unwrap_or("");
    if raw_path.trim().is_empty() {
        return ToolResult {
            tool: "fs_read_file".into(),
            level: PermissionLevel::L1,
            success: false,
            summary: "Paramètre `path` manquant.".into(),
            data: json!({ "error": "Missing path" }),
        };
    }
    let max_bytes = args
        .get("max_bytes")
        .and_then(Value::as_u64)
        .unwrap_or(24 * 1024)
        .clamp(256, 64 * 1024) as usize;

    let path = expand_user_path(raw_path);
    if let Err(msg) = check_path_allowed(&path) {
        return ToolResult {
            tool: "fs_read_file".into(),
            level: PermissionLevel::L1,
            success: false,
            summary: msg.clone(),
            data: json!({ "error": msg }),
        };
    }

    let bytes = match fs::read(&path) {
        Ok(b) => b,
        Err(e) => {
            return ToolResult {
                tool: "fs_read_file".into(),
                level: PermissionLevel::L1,
                success: false,
                summary: format!("Impossible de lire {} : {e}", path.display()),
                data: json!({ "error": e.to_string() }),
            };
        }
    };

    // Reject binary files heuristically (NUL byte in first 4 KiB)
    let probe_len = bytes.len().min(4096);
    if bytes[..probe_len].contains(&0) {
        return ToolResult {
            tool: "fs_read_file".into(),
            level: PermissionLevel::L1,
            success: false,
            summary: format!("Fichier binaire non lisible en texte : {}", path.display()),
            data: json!({ "error": "Binary file rejected", "size_bytes": bytes.len() }),
        };
    }

    let truncated = bytes.len() > max_bytes;
    let slice = if truncated {
        &bytes[..max_bytes]
    } else {
        &bytes[..]
    };
    let content = String::from_utf8_lossy(slice).to_string();

    ToolResult {
        tool: "fs_read_file".into(),
        level: PermissionLevel::L1,
        success: true,
        summary: format!(
            "Lu {} ({} octets{})",
            path.display(),
            slice.len(),
            if truncated { ", tronqué" } else { "" }
        ),
        data: json!({
            "path": path.display().to_string(),
            "total_bytes": bytes.len(),
            "truncated": truncated,
            "content": content,
        }),
    }
}

async fn tool_os_check_local_llms() -> ToolResult {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_millis(800))
        .build()
        .unwrap_or_default();

    let mut servers = Vec::new();

    if let Ok(resp) = client.get("http://127.0.0.1:11434/api/tags").send().await {
        if resp.status().is_success() {
            let body: Value = resp.json().await.unwrap_or(json!({}));
            let models: Vec<String> = body
                .get("models")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|m| m.get("name").and_then(Value::as_str).map(String::from))
                        .collect()
                })
                .unwrap_or_default();
            servers.push(json!({
                "engine": "ollama",
                "endpoint": "http://127.0.0.1:11434/v1",
                "reachable": true,
                "models": models,
            }));
        }
    }

    if let Ok(resp) = client.get("http://127.0.0.1:8080/v1/models").send().await {
        if resp.status().is_success() {
            let body: Value = resp.json().await.unwrap_or(json!({}));
            let models: Vec<String> = body
                .get("data")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|m| m.get("id").and_then(Value::as_str).map(String::from))
                        .collect()
                })
                .unwrap_or_default();
            servers.push(json!({
                "engine": "llama.cpp / openai-compatible",
                "endpoint": "http://127.0.0.1:8080/v1",
                "reachable": true,
                "models": models,
            }));
        }
    }

    let summary = if servers.is_empty() {
        "Aucun serveur LLM local actif détecté (Ollama :11434, llama.cpp :8080)".to_string()
    } else {
        format!("{} serveur(s) LLM local(aux) actif(s)", servers.len())
    };

    ToolResult {
        tool: "os_check_local_llms".into(),
        level: PermissionLevel::L0,
        success: true,
        summary,
        data: json!({
            "servers": servers,
        }),
    }
}
