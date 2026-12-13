use anyhow::Result;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum PermissionLevel {
    L0,
    L1,
    L2,
    L3,
    L4,
}

impl PermissionLevel {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::L0 => "L0",
            Self::L1 => "L1",
            Self::L2 => "L2",
            Self::L3 => "L3",
            Self::L4 => "L4",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditEntry {
    pub timestamp: DateTime<Utc>,
    pub tool: String,
    pub level: PermissionLevel,
    pub decision: String,
    pub args: Value,
    pub summary: String,
}

pub fn audit_log_path() -> PathBuf {
    dirs::state_dir()
        .or_else(dirs::data_local_dir)
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join("gnome-companion")
        .join("audit.jsonl")
}

pub fn record_audit(entry: &AuditEntry) {
    let path = audit_log_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&path) {
        if let Ok(line) = serde_json::to_string(entry) {
            let _ = writeln!(file, "{line}");
        }
    }
}

pub fn read_recent_audit(limit: usize) -> Result<Vec<AuditEntry>> {
    let path = audit_log_path();
    if !path.exists() {
        return Ok(Vec::new());
    }
    let file = fs::File::open(path)?;
    let reader = BufReader::new(file);
    let mut entries: Vec<AuditEntry> = reader
        .lines()
        .map_while(Result::ok)
        .filter_map(|line| serde_json::from_str::<AuditEntry>(&line).ok())
        .collect();
    if entries.len() > limit {
        let start = entries.len() - limit;
        entries = entries.split_off(start);
    }
    Ok(entries)
}

/// Returns true if an application ID, WM class, or title matches the sensitive-app blacklist.
pub fn is_app_blacklisted(identifier: &str, blacklist: &[String]) -> bool {
    let lower = identifier.to_ascii_lowercase();
    blacklist
        .iter()
        .any(|item| !item.trim().is_empty() && lower.contains(&item.trim().to_ascii_lowercase()))
}

/// Expands `~` and `~/...` to the real user home directory.
pub fn expand_user_path(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "~" {
        return dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"));
    }
    if let Some(rest) = trimmed.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest);
        }
    }
    PathBuf::from(trimmed)
}

/// Blocks reading or listing high-sensitivity credential directories/files by construction.
pub fn check_path_allowed(path: &Path) -> Result<(), String> {
    let normalized = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let home = dirs::home_dir();

    let blocked_system_prefixes = [
        "/etc/shadow",
        "/etc/gshadow",
        "/etc/sudoers",
        "/root",
        "/proc/kcore",
    ];
    let norm_str = normalized.to_string_lossy();
    for prefix in blocked_system_prefixes {
        if norm_str == prefix || norm_str.starts_with(&format!("{prefix}/")) {
            return Err(format!(
                "Accès refusé par sécurité (L4/protection secrets) : {norm_str}"
            ));
        }
    }

    if let Some(home_dir) = home {
        let blocked_home_rel = [
            ".ssh",
            ".gnupg",
            ".aws",
            ".kube",
            ".netrc",
            ".password-store",
            ".local/share/keyrings",
            ".config/gcloud",
            ".config/gh/hosts.yml",
            ".config/Bitwarden",
            ".config/keepassxc",
        ];
        for rel in blocked_home_rel {
            let blocked = home_dir.join(rel);
            if normalized == blocked || normalized.starts_with(&blocked) {
                return Err(format!(
                    "Accès refusé par sécurité (dossier/fichier sensible) : {}",
                    blocked.display()
                ));
            }
        }
    }

    // Prevent sneaky traversal into `.env` secrets inside arbitrary dirs if reading files directly
    if let Some(Component::Normal(name)) = normalized.components().next_back() {
        let name_str = name.to_string_lossy().to_ascii_lowercase();
        if name_str == ".env" || name_str.ends_with(".pem") || name_str.ends_with(".key") || name_str == "id_rsa" || name_str == "id_ed25519" {
            return Err(format!(
                "Accès refusé par sécurité (fichier de secrets potentiel) : {name_str}"
            ));
        }
    }

    Ok(())
}
