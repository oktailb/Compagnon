mod config;
mod dbus_service;
mod llm;
mod prompt;
mod secrets;
mod security;
mod shell_bridge;
mod telemetry;
mod tools;

use crate::config::AppConfig;
use crate::dbus_service::{CompanionDaemon, SharedState};
use crate::llm::{StreamEvent, format_offline_audit_markdown, run_chat_turn};
use crate::shell_bridge::ShellBridge;
use crate::telemetry::{SessionTelemetry, build_telemetry_snapshot};
use crate::tools::{execute_tool, run_full_environment_audit};
use anyhow::Result;
use serde_json::Value;
use std::env;
use std::io::{self, Write};
use std::sync::Arc;
use tokio::sync::Mutex;
use tracing::info;
use zbus::connection::Builder;

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "companion_daemon=info".into()),
        )
        .init();

    let args: Vec<String> = env::args().collect();
    let cmd = args.get(1).map(String::as_str).unwrap_or("serve");

    match cmd {
        "serve" => run_daemon().await,
        "telemetry" => {
            let cfg = AppConfig::load();
            let snap = build_telemetry_snapshot(&cfg, &SessionTelemetry::default());
            println!("{}", serde_json::to_string_pretty(&snap)?);
            Ok(())
        }
        "audit" => {
            let cfg = AppConfig::load();
            let shell = ShellBridge::connect().await;
            let audit = run_full_environment_audit(&cfg, &shell).await;
            if args.get(2).map(String::as_str) == Some("--json") {
                println!("{}", serde_json::to_string_pretty(&audit)?);
            } else {
                println!("{}", format_offline_audit_markdown(&audit));
            }
            Ok(())
        }
        "tool" => {
            let tool_name = args
                .get(2)
                .map(String::as_str)
                .unwrap_or("os_system_info");
            let tool_args: Value = args
                .get(3)
                .and_then(|s| serde_json::from_str(s).ok())
                .unwrap_or_else(|| serde_json::json!({}));
            let cfg = AppConfig::load();
            let shell = ShellBridge::connect().await;
            let res = execute_tool(tool_name, &tool_args, &cfg, &shell).await;
            println!("{}", serde_json::to_string_pretty(&res)?);
            Ok(())
        }
        "chat" => {
            let prompt = args[2..].join(" ");
            if prompt.trim().is_empty() {
                eprintln!("Usage: gnome-companion-daemon chat <message>");
                std::process::exit(1);
            }
            let cfg = AppConfig::load();
            let shell = ShellBridge::connect().await;
            let outcome = run_chat_turn(&prompt, &[], &cfg, &shell, |ev| match ev {
                StreamEvent::ToolStart { tool, level, .. } => {
                    eprintln!("[outil {level}] {tool}...");
                }
                StreamEvent::ToolResult(res) => {
                    eprintln!("[ok={}] {}", res.success, res.summary);
                }
                StreamEvent::TextDelta(delta) => {
                    print!("{delta}");
                    let _ = io::stdout().flush();
                }
                StreamEvent::Status { .. } => {}
            })
            .await?;
            if !outcome.text.ends_with('\n') {
                println!();
            }
            Ok(())
        }
        "--help" | "-h" | "help" => {
            println!(
                "gnome-companion-daemon {}\n\n\
                 Commandes :\n\
                 \x20 serve               Lance le daemon D-Bus (org.gnome.Companion.Daemon)\n\
                 \x20 audit [--json]      Exécute l'audit L0 complet de l'environnement\n\
                 \x20 tool <nom> [json]   Exécute un outil L0/L1 directement\n\
                 \x20 chat <message>      Envoie un message unique en CLI",
                env!("CARGO_PKG_VERSION")
            );
            Ok(())
        }
        other => {
            eprintln!("Commande inconnue : {other}. Utilise --help.");
            std::process::exit(1);
        }
    }
}

async fn run_daemon() -> Result<()> {
    let cfg = AppConfig::load();
    let shell = ShellBridge::connect().await;
    shell.sync_blacklist(&cfg.blacklist).await;
    shell.set_status("idle").await;

    let state = Arc::new(Mutex::new(SharedState {
        config: cfg,
        history: Vec::new(),
        shell,
        telemetry: SessionTelemetry::default(),
    }));

    let conn = Builder::session()?.name("org.gnome.Companion.Daemon")?.build().await?;
    let service = CompanionDaemon {
        state,
        conn: conn.clone(),
    };
    conn.object_server()
        .at("/org/gnome/Companion/Daemon", service)
        .await?;

    info!(
        "GNOME Companion daemon démarré sur org.gnome.Companion.Daemon (/org/gnome/Companion/Daemon)"
    );
    tokio::signal::ctrl_c().await?;
    info!("Arrêt propre du daemon GNOME Companion.");
    Ok(())
}
