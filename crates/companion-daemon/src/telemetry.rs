use crate::config::{AppConfig, ProviderKind};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsageRecord {
    pub timestamp: DateTime<Utc>,
    pub provider: String,
    pub model: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cached_tokens: u64,
    pub cost_usd: f64,
}

#[derive(Debug, Clone, Default)]
pub struct SessionTelemetry {
    pub calls: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cached_tokens: u64,
    pub cost_usd: f64,
    pub last_context_tokens: u64,
}

impl SessionTelemetry {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn record(&mut self, rec: &UsageRecord) {
        self.calls += 1;
        self.input_tokens += rec.input_tokens;
        self.output_tokens += rec.output_tokens;
        self.cached_tokens += rec.cached_tokens;
        self.cost_usd += rec.cost_usd;
        if rec.input_tokens > 0 {
            self.last_context_tokens = rec.input_tokens + rec.output_tokens;
        }
    }
}

pub fn usage_log_path() -> PathBuf {
    dirs::state_dir()
        .or_else(dirs::data_local_dir)
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join("gnome-companion")
        .join("usage.jsonl")
}

pub fn append_usage_record(record: &UsageRecord) {
    let path = usage_log_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&path) {
        if let Ok(line) = serde_json::to_string(record) {
            let _ = writeln!(file, "{line}");
        }
    }
}

pub fn load_usage_records(since: DateTime<Utc>) -> Vec<UsageRecord> {
    let path = usage_log_path();
    let Ok(file) = fs::File::open(path) else {
        return Vec::new();
    };
    let reader = BufReader::new(file);
    reader
        .lines()
        .map_while(Result::ok)
        .filter_map(|line| serde_json::from_str::<UsageRecord>(&line).ok())
        .filter(|r| r.timestamp >= since)
        .collect()
}

/// Estimates USD cost from token counts for common BYOK models (per 1M tokens).
/// Local models (Ollama) always cost 0.0 USD.
pub fn estimate_cost_usd(
    provider: &ProviderKind,
    model: &str,
    input_tokens: u64,
    output_tokens: u64,
    cached_tokens: u64,
) -> f64 {
    if matches!(provider, ProviderKind::Ollama) {
        return 0.0;
    }

    let m = model.to_ascii_lowercase();
    // (input $/1M, output $/1M, cached_input $/1M)
    let (in_rate, out_rate, cache_rate) = if m.contains("gemini-2.5-pro") || m.contains("gemini-1.5-pro") {
        (1.25, 10.00, 0.3125)
    } else if m.contains("gemini-2.5-flash") || m.contains("gemini-2.0-flash") || m.contains("gemini") {
        (0.15, 0.60, 0.0375)
    } else if m.contains("gpt-4o-mini") || m.contains("gpt-4.1-mini") {
        (0.15, 0.60, 0.075)
    } else if m.contains("gpt-4o") || m.contains("gpt-4.1") {
        (2.50, 10.00, 1.25)
    } else if m.contains("o3-mini") || m.contains("o4-mini") {
        (1.10, 4.40, 0.55)
    } else if m.contains("claude") && m.contains("haiku") {
        (0.80, 4.00, 0.08)
    } else if m.contains("claude") && m.contains("opus") {
        (15.00, 75.00, 1.50)
    } else if m.contains("claude") {
        (3.00, 15.00, 0.30)
    } else {
        // Generic conservative fallback for unknown custom cloud endpoints
        (0.50, 1.50, 0.125)
    };

    let cached = cached_tokens.min(input_tokens);
    let billable_input = input_tokens.saturating_sub(cached);
    let cost = (billable_input as f64 / 1_000_000.0) * in_rate
        + (cached as f64 / 1_000_000.0) * cache_rate
        + (output_tokens as f64 / 1_000_000.0) * out_rate;
    (cost * 1_000_000.0).round() / 1_000_000.0
}

pub fn build_telemetry_snapshot(cfg: &AppConfig, session: &SessionTelemetry) -> Value {
    let now = Utc::now();
    let since_7d = now - Duration::days(7);
    let since_5h = now - Duration::hours(5);
    let since_24h = now - Duration::hours(24);

    let all_7d = load_usage_records(since_7d);
    let provider_id = cfg.provider.as_str();

    // Filter provider-specific records for the Provider card
    let prov_7d: Vec<&UsageRecord> = all_7d
        .iter()
        .filter(|r| r.provider == provider_id)
        .collect();

    let w7_reqs = prov_7d.len() as u64;
    let w7_input: u64 = prov_7d.iter().map(|r| r.input_tokens).sum();
    let w7_output: u64 = prov_7d.iter().map(|r| r.output_tokens).sum();
    let w7_cached: u64 = prov_7d.iter().map(|r| r.cached_tokens).sum();
    let w7_tokens = w7_input + w7_output;
    let w7_cost_raw: f64 = prov_7d.iter().map(|r| r.cost_usd).sum();
    let w7_cost: f64 = if w7_cost_raw <= 0.0 { 0.0 } else { w7_cost_raw };
    let w7_cache_pct: u64 = if w7_input > 0 {
        ((w7_cached as f64 / w7_input as f64) * 100.0).round() as u64
    } else {
        0
    };

    let prov_5h: Vec<&UsageRecord> = prov_7d
        .iter()
        .copied()
        .filter(|r| r.timestamp >= since_5h)
        .collect();
    let w5_reqs = prov_5h.len() as u64;
    let w5_tokens: u64 = prov_5h.iter().map(|r| r.input_tokens + r.output_tokens).sum();

    let w24_reqs = prov_7d
        .iter()
        .filter(|r| r.timestamp >= since_24h)
        .count() as u64;

    // Context window calculation
    let ctx_limit = cfg.context_threshold_tokens.max(8_000);
    let ctx_used = session.last_context_tokens;
    let ctx_remaining_pct = if ctx_used >= ctx_limit {
        0.0
    } else {
        ((ctx_limit - ctx_used) as f64 / ctx_limit as f64) * 100.0
    };

    // Session budget gauge
    let session_total_tokens = session.input_tokens + session.output_tokens;
    let session_budget_pct = cfg.session_budget_usd.and_then(|cap| {
        if cap > 0.0 {
            Some(((cap - session.cost_usd).max(0.0) / cap) * 100.0)
        } else {
            None
        }
    });

    // Weekly budget gauge
    let weekly_budget_pct = cfg.weekly_budget_usd.and_then(|cap| {
        if cap > 0.0 {
            Some(((cap - w7_cost).max(0.0) / cap) * 100.0)
        } else {
            None
        }
    });

    // 5-hour / RPD quota remaining gauge
    let window_5h_remaining_pct = if let Some(rpd) = cfg.quota_rpd {
        if rpd > 0 {
            let used = w24_reqs.min(rpd);
            ((rpd - used) as f64 / rpd as f64) * 100.0
        } else {
            100.0
        }
    } else {
        // Without a hard RPD cap, reflect soft utilization over a nominal 50 req / 5h scale
        let soft_cap = 50.0;
        ((soft_cap - (w5_reqs as f64).min(soft_cap)) / soft_cap) * 100.0
    };

    let has_any_limit = cfg.weekly_budget_usd.is_some()
        || cfg.session_budget_usd.is_some()
        || cfg.quota_rpd.is_some();

    json!({
        "provider": {
            "id": provider_id,
            "display_name": cfg.provider.display_name(),
            "model": cfg.model,
            "billing_badge": cfg.provider.billing_badge(),
            "is_local": matches!(cfg.provider, ProviderKind::Ollama),
        },
        "mode_badge": if has_any_limit { "Budget actif" } else { "Mode flex" },
        "has_limits": has_any_limit,
        "limits": {
            "weekly_budget_usd": cfg.weekly_budget_usd,
            "session_budget_usd": cfg.session_budget_usd,
            "quota_rpd": cfg.quota_rpd,
            "context_threshold_tokens": ctx_limit,
        },
        "session": {
            "context_used_tokens": ctx_used,
            "context_threshold_tokens": ctx_limit,
            "context_remaining_pct": (ctx_remaining_pct * 10.0).round() / 10.0,
            "calls": session.calls,
            "total_tokens": session_total_tokens,
            "cached_tokens": session.cached_tokens,
            "cost_usd": session.cost_usd,
            "budget_remaining_pct": session_budget_pct,
        },
        "weekly_7d": {
            "requests": w7_reqs,
            "total_tokens": w7_tokens,
            "input_tokens": w7_input,
            "output_tokens": w7_output,
            "cached_tokens": w7_cached,
            "cache_pct": w7_cache_pct,
            "cost_usd": w7_cost,
            "budget_remaining_pct": weekly_budget_pct,
        },
        "window_5h": {
            "requests": w5_reqs,
            "requests_24h": w24_reqs,
            "total_tokens": w5_tokens,
            "remaining_pct": (window_5h_remaining_pct * 10.0).round() / 10.0,
        }
    })
}
