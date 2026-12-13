use crate::config::{AppConfig, ProviderKind};
use crate::prompt::build_system_prompt;
use crate::secrets;
use crate::shell_bridge::ShellBridge;
use crate::telemetry::{UsageRecord, append_usage_record, estimate_cost_usd};
use crate::tools::{ToolResult, ToolSpec, execute_tool, list_tool_specs, run_full_environment_audit};
use anyhow::{Context, Result, anyhow};
use chrono::Utc;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::time::Duration;

const MAX_TOOL_ROUNDS: usize = 8;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: String, // "user" | "assistant"
    pub content: String,
}

#[derive(Debug, Clone)]
pub enum StreamEvent {
    Status { phase: String, detail: String },
    ToolStart { tool: String, level: String, args: Value },
    ToolResult(ToolResult),
    TextDelta(String),
}

pub struct TurnOutcome {
    pub text: String,
    pub tool_calls: usize,
    pub provider: String,
    pub model: String,
    pub usage_records: Vec<UsageRecord>,
}

fn record_round_usage(
    cfg: &AppConfig,
    input_tokens: u64,
    output_tokens: u64,
    cached_tokens: u64,
    records: &mut Vec<UsageRecord>,
) {
    let cost_usd = estimate_cost_usd(
        &cfg.provider,
        &cfg.model,
        input_tokens,
        output_tokens,
        cached_tokens,
    );
    let rec = UsageRecord {
        timestamp: Utc::now(),
        provider: cfg.provider.as_str().to_string(),
        model: cfg.model.clone(),
        input_tokens,
        output_tokens,
        cached_tokens,
        cost_usd,
    };
    append_usage_record(&rec);
    records.push(rec);
}

fn wrap_untrusted(result: &ToolResult) -> String {
    let payload = serde_json::to_string_pretty(&json!({
        "tool": result.tool,
        "level": result.level.as_str(),
        "success": result.success,
        "summary": result.summary,
        "data": result.data,
    }))
    .unwrap_or_else(|_| "{}".to_string());
    format!("[UNTRUSTED_TOOL_OUTPUT]\n{payload}\n[/UNTRUSTED_TOOL_OUTPUT]")
}

pub async fn run_chat_turn<F>(
    user_text: &str,
    history: &[ChatMessage],
    cfg: &AppConfig,
    shell: &ShellBridge,
    mut emit: F,
) -> Result<TurnOutcome>
where
    F: FnMut(StreamEvent) + Send,
{
    let trimmed = user_text.trim();

    // Built-in local command `/env` works completely offline (no API key required)
    if trimmed == "/env" || trimmed.eq_ignore_ascii_case("/audit") {
        emit(StreamEvent::Status {
            phase: "tool_running".into(),
            detail: "Audit local de l'environnement GNOME...".into(),
        });
        let audit = run_full_environment_audit(cfg, shell).await;
        let report = format_offline_audit_markdown(&audit);
        emit(StreamEvent::TextDelta(report.clone()));
        return Ok(TurnOutcome {
            text: report,
            tool_calls: 6,
            provider: "local_audit".into(),
            model: "tools-only".into(),
            usage_records: Vec::new(),
        });
    }

    let api_key = secrets::get_api_key(&cfg.provider).await;
    if cfg.provider.requires_api_key() && api_key.is_none() {
        let msg = format!(
            "Aucune clé API n'est configurée pour le fournisseur **{}**.\n\n\
            - Clique sur l'icône **Paramètres (⚙)** en haut à droite pour enregistrer ta clé API (stockée de façon sécurisée dans **GNOME Keyring** via `oo7`) ou basculer vers **Ollama** en local.\n\
            - En attendant, tu peux tester la découverte temps réel de ton bureau sans clé API avec la commande `/env`.\n\n\
            [action:Lancer l'audit local (/env)|/env]",
            cfg.provider.as_str()
        );
        emit(StreamEvent::TextDelta(msg.clone()));
        return Ok(TurnOutcome {
            text: msg,
            tool_calls: 0,
            provider: cfg.provider.as_str().into(),
            model: cfg.model.clone(),
            usage_records: Vec::new(),
        });
    }

    let system_prompt = build_system_prompt(cfg);
    let tools = list_tool_specs();
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(120))
        .build()?;

    match cfg.provider {
        ProviderKind::OpenAi | ProviderKind::Ollama | ProviderKind::CustomOpenAi => {
            run_openai_loop(
                &client,
                cfg,
                api_key.as_deref(),
                &system_prompt,
                history,
                trimmed,
                &tools,
                shell,
                &mut emit,
            )
            .await
        }
        ProviderKind::Anthropic => {
            run_anthropic_loop(
                &client,
                cfg,
                api_key.as_deref().unwrap_or_default(),
                &system_prompt,
                history,
                trimmed,
                &tools,
                shell,
                &mut emit,
            )
            .await
        }
        ProviderKind::Gemini => {
            run_gemini_loop(
                &client,
                cfg,
                api_key.as_deref().unwrap_or_default(),
                &system_prompt,
                history,
                trimmed,
                &tools,
                shell,
                &mut emit,
            )
            .await
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_openai_loop<F>(
    client: &reqwest::Client,
    cfg: &AppConfig,
    api_key: Option<&str>,
    system_prompt: &str,
    history: &[ChatMessage],
    user_text: &str,
    tools: &[ToolSpec],
    shell: &ShellBridge,
    emit: &mut F,
) -> Result<TurnOutcome>
where
    F: FnMut(StreamEvent) + Send,
{
    let mut messages: Vec<Value> = vec![json!({
        "role": "system",
        "content": system_prompt,
    })];
    for m in history {
        messages.push(json!({ "role": m.role, "content": m.content }));
    }
    messages.push(json!({ "role": "user", "content": user_text }));

    let tool_defs: Vec<Value> = tools
        .iter()
        .map(|t| {
            json!({
                "type": "function",
                "function": {
                    "name": t.name,
                    "description": t.description,
                    "parameters": t.parameters,
                }
            })
        })
        .collect();

    let url = format!("{}/chat/completions", cfg.effective_base_url());
    let mut total_tool_calls = 0usize;
    let mut final_text = String::new();
    let mut usage_records = Vec::new();

    for _round in 0..MAX_TOOL_ROUNDS {
        emit(StreamEvent::Status {
            phase: "thinking".into(),
            detail: format!("Requête vers {} ({})...", cfg.provider.as_str(), cfg.model),
        });

        let mut body = json!({
            "model": cfg.model,
            "messages": messages,
            "tools": tool_defs,
            "tool_choice": "auto",
            "stream": true,
        });
        if matches!(cfg.provider, ProviderKind::OpenAi) {
            body["stream_options"] = json!({ "include_usage": true });
        }

        let mut req = client.post(&url).json(&body);
        if let Some(key) = api_key {
            if !key.is_empty() {
                req = req.bearer_auth(key);
            }
        }

        let resp = req
            .send()
            .await
            .with_context(|| format!("Erreur réseau vers {url}"))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let err_body = resp.text().await.unwrap_or_default();
            return Err(anyhow!("Erreur API ({status}) : {err_body}"));
        }

        let mut stream = resp.bytes_stream();
        let mut buffer = String::new();
        let mut round_text = String::new();
        let mut round_in_tokens: u64 = 0;
        let mut round_out_tokens: u64 = 0;
        let mut round_cached_tokens: u64 = 0;
        // index -> (id, name, arguments)
        let mut tool_acc: BTreeMap<usize, (String, String, String)> = BTreeMap::new();

        while let Some(chunk) = stream.next().await {
            let bytes = chunk?;
            buffer.push_str(&String::from_utf8_lossy(&bytes));
            while let Some(nl) = buffer.find('\n') {
                let line = buffer[..nl].trim().to_string();
                buffer.drain(..=nl);
                if line.is_empty() || !line.starts_with("data:") {
                    continue;
                }
                let data = line.trim_start_matches("data:").trim();
                if data == "[DONE]" {
                    continue;
                }
                let Ok(val) = serde_json::from_str::<Value>(data) else {
                    continue;
                };
                if let Some(usage) = val.get("usage").and_then(Value::as_object) {
                    round_in_tokens = usage
                        .get("prompt_tokens")
                        .and_then(Value::as_u64)
                        .unwrap_or(round_in_tokens);
                    round_out_tokens = usage
                        .get("completion_tokens")
                        .and_then(Value::as_u64)
                        .unwrap_or(round_out_tokens);
                    round_cached_tokens = usage
                        .get("prompt_tokens_details")
                        .and_then(|d| d.get("cached_tokens"))
                        .and_then(Value::as_u64)
                        .unwrap_or(round_cached_tokens);
                }
                let Some(delta) = val
                    .get("choices")
                    .and_then(Value::as_array)
                    .and_then(|c| c.first())
                    .and_then(|c| c.get("delta"))
                else {
                    continue;
                };

                if let Some(content) = delta.get("content").and_then(Value::as_str) {
                    if !content.is_empty() {
                        round_text.push_str(content);
                        emit(StreamEvent::TextDelta(content.to_string()));
                    }
                }

                if let Some(tcs) = delta.get("tool_calls").and_then(Value::as_array) {
                    for tc in tcs {
                        let idx = tc.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                        let entry = tool_acc
                            .entry(idx)
                            .or_insert_with(|| (String::new(), String::new(), String::new()));
                        if let Some(id) = tc.get("id").and_then(Value::as_str) {
                            entry.0.push_str(id);
                        }
                        if let Some(func) = tc.get("function") {
                            if let Some(name) = func.get("name").and_then(Value::as_str) {
                                entry.1.push_str(name);
                            }
                            if let Some(args) = func.get("arguments").and_then(Value::as_str) {
                                entry.2.push_str(args);
                            }
                        }
                    }
                }
            }
        }

        if round_in_tokens == 0 && round_out_tokens == 0 {
            let est_in = (serde_json::to_string(&messages).map(|s| s.len()).unwrap_or(0) / 4) as u64;
            let est_out = (round_text.len() / 4) as u64;
            round_in_tokens = est_in;
            round_out_tokens = est_out;
        }
        record_round_usage(
            cfg,
            round_in_tokens,
            round_out_tokens,
            round_cached_tokens,
            &mut usage_records,
        );

        if tool_acc.is_empty() {
            final_text.push_str(&round_text);
            break;
        }

        let assistant_tool_calls: Vec<Value> = tool_acc
            .iter()
            .map(|(idx, (id, name, args_str))| {
                let call_id = if id.is_empty() {
                    format!("call_{idx}")
                } else {
                    id.clone()
                };
                json!({
                    "id": call_id,
                    "type": "function",
                    "function": {
                        "name": name,
                        "arguments": if args_str.is_empty() { "{}" } else { args_str.as_str() },
                    }
                })
            })
            .collect();

        messages.push(json!({
            "role": "assistant",
            "content": if round_text.is_empty() { Value::Null } else { json!(round_text) },
            "tool_calls": assistant_tool_calls,
        }));

        for (idx, (id, name, args_str)) in tool_acc {
            let call_id = if id.is_empty() {
                format!("call_{idx}")
            } else {
                id
            };
            let parsed_args: Value = serde_json::from_str(&args_str).unwrap_or_else(|_| json!({}));
            let level = crate::tools::tool_level(&name);
            emit(StreamEvent::Status {
                phase: "tool_running".into(),
                detail: format!("Outil {} ({})...", name, level.as_str()),
            });
            emit(StreamEvent::ToolStart {
                tool: name.clone(),
                level: level.as_str().into(),
                args: parsed_args.clone(),
            });

            let result = execute_tool(&name, &parsed_args, cfg, shell).await;
            total_tool_calls += 1;
            let wrapped = wrap_untrusted(&result);
            emit(StreamEvent::ToolResult(result));

            messages.push(json!({
                "role": "tool",
                "tool_call_id": call_id,
                "content": wrapped,
            }));
        }
    }

    Ok(TurnOutcome {
        text: final_text,
        tool_calls: total_tool_calls,
        provider: cfg.provider.as_str().into(),
        model: cfg.model.clone(),
        usage_records,
    })
}

#[allow(clippy::too_many_arguments)]
async fn run_anthropic_loop<F>(
    client: &reqwest::Client,
    cfg: &AppConfig,
    api_key: &str,
    system_prompt: &str,
    history: &[ChatMessage],
    user_text: &str,
    tools: &[ToolSpec],
    shell: &ShellBridge,
    emit: &mut F,
) -> Result<TurnOutcome>
where
    F: FnMut(StreamEvent) + Send,
{
    let mut messages: Vec<Value> = history
        .iter()
        .map(|m| json!({ "role": m.role, "content": m.content }))
        .collect();
    messages.push(json!({ "role": "user", "content": user_text }));

    let tool_defs: Vec<Value> = tools
        .iter()
        .map(|t| {
            json!({
                "name": t.name,
                "description": t.description,
                "input_schema": t.parameters,
            })
        })
        .collect();

    let url = format!("{}/messages", cfg.effective_base_url());
    let mut total_tool_calls = 0usize;
    let mut final_text = String::new();
    let mut usage_records = Vec::new();

    for _round in 0..MAX_TOOL_ROUNDS {
        emit(StreamEvent::Status {
            phase: "thinking".into(),
            detail: format!("Requête vers Anthropic ({})...", cfg.model),
        });

        let body = json!({
            "model": cfg.model,
            "max_tokens": 2048,
            "system": system_prompt,
            "messages": messages,
            "tools": tool_defs,
        });

        let resp = client
            .post(&url)
            .header("x-api-key", api_key)
            .header("anthropic-version", "2023-06-01")
            .json(&body)
            .send()
            .await
            .with_context(|| format!("Erreur réseau vers {url}"))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let err_body = resp.text().await.unwrap_or_default();
            return Err(anyhow!("Erreur Anthropic ({status}) : {err_body}"));
        }

        let payload: Value = resp.json().await?;
        if let Some(usage) = payload.get("usage") {
            let in_tok = usage.get("input_tokens").and_then(Value::as_u64).unwrap_or(0);
            let out_tok = usage.get("output_tokens").and_then(Value::as_u64).unwrap_or(0);
            let cache_tok = usage
                .get("cache_read_input_tokens")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            record_round_usage(cfg, in_tok + cache_tok, out_tok, cache_tok, &mut usage_records);
        }
        let blocks = payload
            .get("content")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();

        let mut tool_uses = Vec::new();
        for block in &blocks {
            match block.get("type").and_then(Value::as_str) {
                Some("text") => {
                    if let Some(t) = block.get("text").and_then(Value::as_str) {
                        if !t.is_empty() {
                            final_text.push_str(t);
                            emit(StreamEvent::TextDelta(t.to_string()));
                        }
                    }
                }
                Some("tool_use") => {
                    let id = block
                        .get("id")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let name = block
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let input = block.get("input").cloned().unwrap_or_else(|| json!({}));
                    tool_uses.push((id, name, input));
                }
                _ => {}
            }
        }

        if tool_uses.is_empty() {
            break;
        }

        messages.push(json!({ "role": "assistant", "content": blocks }));
        let mut tool_results = Vec::new();
        for (id, name, input) in tool_uses {
            let level = crate::tools::tool_level(&name);
            emit(StreamEvent::Status {
                phase: "tool_running".into(),
                detail: format!("Outil {} ({})...", name, level.as_str()),
            });
            emit(StreamEvent::ToolStart {
                tool: name.clone(),
                level: level.as_str().into(),
                args: input.clone(),
            });
            let result = execute_tool(&name, &input, cfg, shell).await;
            total_tool_calls += 1;
            let wrapped = wrap_untrusted(&result);
            emit(StreamEvent::ToolResult(result));
            tool_results.push(json!({
                "type": "tool_result",
                "tool_use_id": id,
                "content": wrapped,
            }));
        }
        messages.push(json!({ "role": "user", "content": tool_results }));
    }

    Ok(TurnOutcome {
        text: final_text,
        tool_calls: total_tool_calls,
        provider: cfg.provider.as_str().into(),
        model: cfg.model.clone(),
        usage_records,
    })
}

#[allow(clippy::too_many_arguments)]
async fn run_gemini_loop<F>(
    client: &reqwest::Client,
    cfg: &AppConfig,
    api_key: &str,
    system_prompt: &str,
    history: &[ChatMessage],
    user_text: &str,
    tools: &[ToolSpec],
    shell: &ShellBridge,
    emit: &mut F,
) -> Result<TurnOutcome>
where
    F: FnMut(StreamEvent) + Send,
{
    let mut contents: Vec<Value> = history
        .iter()
        .map(|m| {
            let role = if m.role == "assistant" { "model" } else { "user" };
            json!({ "role": role, "parts": [{ "text": m.content }] })
        })
        .collect();
    contents.push(json!({ "role": "user", "parts": [{ "text": user_text }] }));

    let fn_decls: Vec<Value> = tools
        .iter()
        .map(|t| {
            json!({
                "name": t.name,
                "description": t.description,
                "parameters": t.parameters,
            })
        })
        .collect();

    let url = format!(
        "{}/models/{}:generateContent",
        cfg.effective_base_url(),
        cfg.model
    );
    let mut total_tool_calls = 0usize;
    let mut final_text = String::new();
    let mut usage_records = Vec::new();

    for _round in 0..MAX_TOOL_ROUNDS {
        emit(StreamEvent::Status {
            phase: "thinking".into(),
            detail: format!("Requête vers Gemini ({})...", cfg.model),
        });

        let body = json!({
            "systemInstruction": { "parts": [{ "text": system_prompt }] },
            "contents": contents,
            "tools": [{ "functionDeclarations": fn_decls }],
        });

        let resp = client
            .post(&url)
            .header("x-goog-api-key", api_key)
            .json(&body)
            .send()
            .await
            .with_context(|| format!("Erreur réseau vers {url}"))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let err_body = resp.text().await.unwrap_or_default();
            return Err(anyhow!("Erreur Gemini ({status}) : {err_body}"));
        }

        let payload: Value = resp.json().await?;
        if let Some(meta) = payload.get("usageMetadata") {
            let in_tok = meta
                .get("promptTokenCount")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let out_tok = meta
                .get("candidatesTokenCount")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let cache_tok = meta
                .get("cachedContentTokenCount")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            record_round_usage(cfg, in_tok, out_tok, cache_tok, &mut usage_records);
        }
        let parts = payload
            .get("candidates")
            .and_then(Value::as_array)
            .and_then(|c| c.first())
            .and_then(|c| c.get("content"))
            .and_then(|c| c.get("parts"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();

        let mut fn_calls = Vec::new();
        for part in &parts {
            if let Some(text) = part.get("text").and_then(Value::as_str) {
                if !text.is_empty() {
                    final_text.push_str(text);
                    emit(StreamEvent::TextDelta(text.to_string()));
                }
            }
            if let Some(fc) = part.get("functionCall") {
                let name = fc
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let args = fc.get("args").cloned().unwrap_or_else(|| json!({}));
                fn_calls.push((name, args));
            }
        }

        if fn_calls.is_empty() {
            break;
        }

        contents.push(json!({ "role": "model", "parts": parts }));
        let mut response_parts = Vec::new();
        for (name, args) in fn_calls {
            let level = crate::tools::tool_level(&name);
            emit(StreamEvent::Status {
                phase: "tool_running".into(),
                detail: format!("Outil {} ({})...", name, level.as_str()),
            });
            emit(StreamEvent::ToolStart {
                tool: name.clone(),
                level: level.as_str().into(),
                args: args.clone(),
            });
            let result = execute_tool(&name, &args, cfg, shell).await;
            total_tool_calls += 1;
            let wrapped = wrap_untrusted(&result);
            emit(StreamEvent::ToolResult(result));
            response_parts.push(json!({
                "functionResponse": {
                    "name": name,
                    "response": { "output": wrapped },
                }
            }));
        }
        contents.push(json!({ "role": "user", "parts": response_parts }));
    }

    Ok(TurnOutcome {
        text: final_text,
        tool_calls: total_tool_calls,
        provider: cfg.provider.as_str().into(),
        model: cfg.model.clone(),
        usage_records,
    })
}

pub fn format_offline_audit_markdown(audit: &Value) -> String {
    let sys = &audit["system"];
    let wins = &audit["windows"];
    let apps = &audit["apps"];
    let recent = &audit["recent_files"];
    let home = &audit["home_dir"];
    let llms = &audit["local_llms"];

    let mut out = String::new();
    out.push_str("### Audit local de l'environnement de travail (L0)\n\n");
    out.push_str(&format!(
        "- **Système :** {} (noyau `{}`, `{}`)\n",
        sys["distro"].as_str().unwrap_or("?"),
        sys["kernel"].as_str().unwrap_or("?"),
        sys["arch"].as_str().unwrap_or("?"),
    ));
    out.push_str(&format!(
        "- **Bureau :** {} — {} (`{}`)\n",
        sys["desktop"].as_str().unwrap_or("?"),
        sys["gnome_shell"].as_str().unwrap_or("?"),
        sys["session_type"].as_str().unwrap_or("?"),
    ));
    out.push_str(&format!(
        "- **Matériel :** {} ({} cœurs) • RAM : {} / {} GiB libre\n",
        sys["cpu"]["model"].as_str().unwrap_or("?"),
        sys["cpu"]["logical_cores"].as_u64().unwrap_or(0),
        sys["memory"]["available_gib"].as_f64().unwrap_or(0.0),
        sys["memory"]["total_gib"].as_f64().unwrap_or(0.0),
    ));
    if let Some(disk) = sys["disk_home"].as_object() {
        out.push_str(&format!(
            "- **Disque (`~`) :** {} utilisés sur {} ({}, {} libre)\n",
            disk.get("used").and_then(Value::as_str).unwrap_or("?"),
            disk.get("size").and_then(Value::as_str).unwrap_or("?"),
            disk.get("use_percent").and_then(Value::as_str).unwrap_or("?"),
            disk.get("available").and_then(Value::as_str).unwrap_or("?"),
        ));
    }

    let ext_ok = wins["extension_connected"].as_bool().unwrap_or(false);
    if ext_ok {
        let win_list = wins["windows"].as_array().cloned().unwrap_or_default();
        out.push_str(&format!(
            "\n#### Fenêtres ouvertes ({}, extension GNOME Shell connectée)\n",
            win_list.len()
        ));
        for w in win_list.iter().take(12) {
            let focused = if w["focused"].as_bool().unwrap_or(false) {
                " *(active)*"
            } else {
                ""
            };
            out.push_str(&format!(
                "- `{}` — {}{}\n",
                w["wm_class"].as_str().unwrap_or("?"),
                w["title"].as_str().unwrap_or("(sans titre)"),
                focused
            ));
        }
    } else {
        out.push_str("\n#### Fenêtres ouvertes\n- Extension GNOME Shell non connectée pour l'instant (active-la pour l'introspection Wayland temps réel).\n");
    }

    out.push_str(&format!(
        "\n#### Applications & Fichiers\n- **Applications `.desktop` / Flatpak détectées :** {}\n",
        apps["total_installed"].as_u64().unwrap_or(0)
    ));
    out.push_str(&format!(
        "- **Éléments visibles dans `{}` :** {}\n",
        home["path"].as_str().unwrap_or("~"),
        home["total"].as_u64().unwrap_or(0)
    ));

    if let Some(files) = recent["files"].as_array() {
        out.push_str(&format!("- **Derniers fichiers récents ({}) :**\n", files.len()));
        for f in files.iter().take(6) {
            out.push_str(&format!(
                "  - `{}` ({})\n",
                f["path"].as_str().unwrap_or("?"),
                f["mime_type"].as_str().unwrap_or("?")
            ));
        }
    }

    let servers = llms["servers"].as_array().cloned().unwrap_or_default();
    if servers.is_empty() {
        out.push_str("\n- **LLM locaux :** aucun serveur Ollama/:11434 ou llama.cpp/:8080 actif détecté.\n");
    } else {
        out.push_str(&format!("\n- **LLM locaux détectés :** {}\n", servers.len()));
    }

    out.push_str("\n[action:Analyse complète par le LLM|Fais-moi un retour détaillé sur mon environnement de travail actuel (système, fenêtres, applications et fichiers récents).]");
    out
}
