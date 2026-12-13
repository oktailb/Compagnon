use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    OpenAi,
    Anthropic,
    Gemini,
    Ollama,
    CustomOpenAi,
}

impl ProviderKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::OpenAi => "open_ai",
            Self::Anthropic => "anthropic",
            Self::Gemini => "gemini",
            Self::Ollama => "ollama",
            Self::CustomOpenAi => "custom_open_ai",
        }
    }

    pub fn display_name(&self) -> &'static str {
        match self {
            Self::OpenAi => "OpenAI",
            Self::Anthropic => "Anthropic",
            Self::Gemini => "Google Gemini",
            Self::Ollama => "Ollama (local)",
            Self::CustomOpenAi => "API Custom OpenAI",
        }
    }

    pub fn billing_badge(&self) -> &'static str {
        match self {
            Self::Ollama => "LOCAL",
            _ => "BYOK API",
        }
    }

    pub fn requires_api_key(&self) -> bool {
        !matches!(self, Self::Ollama)
    }

    pub fn default_base_url(&self) -> &'static str {
        match self {
            Self::OpenAi => "https://api.openai.com/v1",
            Self::Anthropic => "https://api.anthropic.com/v1",
            Self::Gemini => "https://generativelanguage.googleapis.com/v1beta",
            Self::Ollama => "http://127.0.0.1:11434/v1",
            Self::CustomOpenAi => "http://127.0.0.1:8080/v1",
        }
    }

    pub fn default_model(&self) -> &'static str {
        match self {
            Self::OpenAi => "gpt-4o-mini",
            Self::Anthropic => "claude-3-5-sonnet-latest",
            Self::Gemini => "gemini-2.5-flash",
            Self::Ollama => "llama3.1",
            Self::CustomOpenAi => "local-model",
        }
    }

    pub fn env_var_name(&self) -> Option<&'static str> {
        match self {
            Self::OpenAi => Some("OPENAI_API_KEY"),
            Self::Anthropic => Some("ANTHROPIC_API_KEY"),
            Self::Gemini => Some("GEMINI_API_KEY"),
            Self::Ollama => None,
            Self::CustomOpenAi => Some("COMPANION_CUSTOM_API_KEY"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    pub provider: ProviderKind,
    pub model: String,
    pub base_url: String,
    #[serde(default = "default_autonomy_mode")]
    pub autonomy_mode: String,
    #[serde(default = "default_blacklist")]
    pub blacklist: Vec<String>,
    #[serde(default)]
    pub system_prompt_extra: String,
    #[serde(default)]
    pub weekly_budget_usd: Option<f64>,
    #[serde(default)]
    pub session_budget_usd: Option<f64>,
    #[serde(default)]
    pub quota_rpd: Option<u64>,
    #[serde(default = "default_context_threshold")]
    pub context_threshold_tokens: u64,
}

fn default_context_threshold() -> u64 {
    200_000
}

fn default_autonomy_mode() -> String {
    "strict_collaborative_read_only_poc".to_string()
}

pub fn default_blacklist() -> Vec<String> {
    vec![
        "keepassxc".into(),
        "bitwarden".into(),
        "1password".into(),
        "seahorse".into(),
        "org.gnome.seahorse".into(),
        "gcr-prompter".into(),
        "polkit-gnome-authentication-agent".into(),
        "enpass".into(),
        "pass".into(),
    ]
}

impl Default for AppConfig {
    fn default() -> Self {
        let provider = ProviderKind::Gemini;
        Self {
            model: provider.default_model().to_string(),
            base_url: provider.default_base_url().to_string(),
            provider,
            autonomy_mode: default_autonomy_mode(),
            blacklist: default_blacklist(),
            system_prompt_extra: String::new(),
            weekly_budget_usd: None,
            session_budget_usd: None,
            quota_rpd: None,
            context_threshold_tokens: default_context_threshold(),
        }
    }
}

impl AppConfig {
    pub fn config_dir() -> PathBuf {
        dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("gnome-companion")
    }

    pub fn config_path() -> PathBuf {
        Self::config_dir().join("config.toml")
    }

    pub fn load() -> Self {
        let path = Self::config_path();
        if !path.exists() {
            let cfg = Self::default();
            let _ = cfg.save();
            return cfg;
        }
        match fs::read_to_string(&path) {
            Ok(raw) => toml::from_str::<Self>(&raw).unwrap_or_default(),
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self) -> Result<()> {
        let dir = Self::config_dir();
        fs::create_dir_all(&dir).with_context(|| format!("create config dir {}", dir.display()))?;
        let serialized = toml::to_string_pretty(self)?;
        fs::write(Self::config_path(), serialized)?;
        Ok(())
    }

    pub fn effective_base_url(&self) -> &str {
        if self.base_url.trim().is_empty() {
            self.provider.default_base_url()
        } else {
            self.base_url.trim().trim_end_matches('/')
        }
    }
}
