use crate::config::AppConfig;
use crate::llm::{ChatMessage, StreamEvent, run_chat_turn};
use crate::secrets;
use crate::security::read_recent_audit;
use crate::shell_bridge::ShellBridge;
use crate::telemetry::{SessionTelemetry, build_telemetry_snapshot};
use crate::tools::run_full_environment_audit;
use serde_json::json;
use std::sync::Arc;
use tokio::sync::Mutex;
use uuid::Uuid;
use zbus::object_server::SignalEmitter;
use zbus::{Connection, interface};

pub struct SharedState {
    pub config: AppConfig,
    pub history: Vec<ChatMessage>,
    pub shell: ShellBridge,
    pub telemetry: SessionTelemetry,
}

pub struct CompanionDaemon {
    pub state: Arc<Mutex<SharedState>>,
    pub conn: Connection,
}

#[interface(name = "org.gnome.Companion.Daemon")]
impl CompanionDaemon {
    async fn ping(&self) -> String {
        let state = self.state.lock().await;
        let ext_connected = state.shell.is_connected().await;
        let has_key = secrets::has_api_key(&state.config.provider).await;
        json!({
            "service": "org.gnome.Companion.Daemon",
            "version": env!("CARGO_PKG_VERSION"),
            "provider": state.config.provider.as_str(),
            "model": state.config.model,
            "has_api_key": has_key,
            "extension_connected": ext_connected,
        })
        .to_string()
    }

    async fn get_config(&self) -> String {
        let state = self.state.lock().await;
        let has_key = secrets::has_api_key(&state.config.provider).await;
        json!({
            "provider": state.config.provider,
            "model": state.config.model,
            "base_url": state.config.base_url,
            "effective_base_url": state.config.effective_base_url(),
            "autonomy_mode": state.config.autonomy_mode,
            "blacklist": state.config.blacklist,
            "system_prompt_extra": state.config.system_prompt_extra,
            "weekly_budget_usd": state.config.weekly_budget_usd,
            "session_budget_usd": state.config.session_budget_usd,
            "quota_rpd": state.config.quota_rpd,
            "context_threshold_tokens": state.config.context_threshold_tokens,
            "has_api_key": has_key,
        })
        .to_string()
    }

    async fn update_config(&self, config_json: String) -> String {
        let parsed: serde_json::Result<AppConfig> = serde_json::from_str(&config_json);
        match parsed {
            Ok(new_cfg) => {
                if let Err(e) = new_cfg.save() {
                    return json!({ "success": false, "error": e.to_string() }).to_string();
                }
                let mut state = self.state.lock().await;
                state.shell.sync_blacklist(&new_cfg.blacklist).await;
                state.config = new_cfg;
                json!({ "success": true }).to_string()
            }
            Err(e) => json!({ "success": false, "error": e.to_string() }).to_string(),
        }
    }

    async fn set_api_key(&self, provider: String, api_key: String) -> bool {
        secrets::store_api_key(&provider, &api_key).await.is_ok()
    }

    async fn clear_history(&self) -> bool {
        let mut state = self.state.lock().await;
        state.history.clear();
        state.telemetry.reset();
        true
    }

    async fn get_telemetry(&self) -> String {
        let state = self.state.lock().await;
        build_telemetry_snapshot(&state.config, &state.telemetry).to_string()
    }

    async fn run_environment_audit(&self) -> String {
        let state = self.state.lock().await;
        let audit = run_full_environment_audit(&state.config, &state.shell).await;
        audit.to_string()
    }

    async fn get_audit_log(&self, limit: u32) -> String {
        let entries = read_recent_audit(limit.clamp(1, 200) as usize).unwrap_or_default();
        serde_json::to_string(&entries).unwrap_or_else(|_| "[]".to_string())
    }

    async fn send_message(&self, user_text: String) -> String {
        let request_id = Uuid::new_v4().to_string();
        let req_id_clone = request_id.clone();
        let state_arc = Arc::clone(&self.state);
        let conn = self.conn.clone();

        tokio::spawn(async move {
            let emitter = match SignalEmitter::new(&conn, "/org/gnome/Companion/Daemon") {
                Ok(e) => e,
                Err(_) => return,
            };

            let (cfg, history_snapshot) = {
                let st = state_arc.lock().await;
                st.shell.set_status("thinking").await;
                (st.config.clone(), st.history.clone())
            };

            let shell = ShellBridge::connect().await;
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<StreamEvent>();

            let emitter_handle = {
                let req_id = req_id_clone.clone();
                let conn_inner = conn.clone();
                tokio::spawn(async move {
                    let Ok(em) = SignalEmitter::new(&conn_inner, "/org/gnome/Companion/Daemon")
                    else {
                        return;
                    };
                    while let Some(ev) = rx.recv().await {
                        let (etype, payload) = match ev {
                            StreamEvent::Status { phase, detail } => (
                                "status",
                                json!({ "phase": phase, "detail": detail }).to_string(),
                            ),
                            StreamEvent::ToolStart { tool, level, args } => (
                                "tool_start",
                                json!({ "tool": tool, "level": level, "args": args }).to_string(),
                            ),
                            StreamEvent::ToolResult(res) => (
                                "tool_result",
                                serde_json::to_string(&res).unwrap_or_else(|_| "{}".into()),
                            ),
                            StreamEvent::TextDelta(delta) => {
                                ("text_delta", json!({ "delta": delta }).to_string())
                            }
                        };
                        let _ = CompanionDaemon::chat_event(&em, &req_id, etype, &payload).await;
                    }
                })
            };

            let outcome = run_chat_turn(&user_text, &history_snapshot, &cfg, &shell, |ev| {
                let _ = tx.send(ev);
            })
            .await;

            drop(tx);
            let _ = emitter_handle.await;

            match outcome {
                Ok(done) => {
                    {
                        let mut st = state_arc.lock().await;
                        for rec in &done.usage_records {
                            st.telemetry.record(rec);
                        }
                        st.history.push(ChatMessage {
                            role: "user".into(),
                            content: user_text,
                        });
                        st.history.push(ChatMessage {
                            role: "assistant".into(),
                            content: done.text.clone(),
                        });
                        // Keep bounded session memory (last 24 turns)
                        if st.history.len() > 48 {
                            let drain_to = st.history.len() - 48;
                            st.history.drain(0..drain_to);
                        }
                        st.shell.set_status("idle").await;
                    }
                    let payload = json!({
                        "text": done.text,
                        "provider": done.provider,
                        "model": done.model,
                        "tool_calls": done.tool_calls,
                    })
                    .to_string();
                    let _ =
                        CompanionDaemon::chat_event(&emitter, &req_id_clone, "message_done", &payload)
                            .await;
                }
                Err(err) => {
                    {
                        let st = state_arc.lock().await;
                        st.shell.set_status("idle").await;
                    }
                    let payload = json!({ "message": err.to_string() }).to_string();
                    let _ =
                        CompanionDaemon::chat_event(&emitter, &req_id_clone, "error", &payload)
                            .await;
                }
            }
        });

        request_id
    }

    #[zbus(signal)]
    async fn chat_event(
        emitter: &SignalEmitter<'_>,
        request_id: &str,
        event_type: &str,
        payload_json: &str,
    ) -> zbus::Result<()>;
}
