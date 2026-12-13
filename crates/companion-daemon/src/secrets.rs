use crate::config::ProviderKind;
use anyhow::Result;
use std::collections::HashMap;
use std::env;

const APP_ID: &str = "org.gnome.Companion";

fn attrs_for(provider: &str) -> HashMap<&'static str, String> {
    let mut map = HashMap::new();
    map.insert("application", APP_ID.to_string());
    map.insert("provider", provider.to_string());
    map
}

pub async fn store_api_key(provider: &str, api_key: &str) -> Result<()> {
    let keyring = oo7::Keyring::new().await?;
    let attrs = attrs_for(provider);
    if api_key.trim().is_empty() {
        let _ = keyring.delete(&attrs).await;
        return Ok(());
    }
    let label = format!("GNOME Companion API Key ({provider})");
    keyring
        .create_item(&label, &attrs, api_key.trim().as_bytes(), true)
        .await?;
    Ok(())
}

pub async fn get_api_key(provider: &ProviderKind) -> Option<String> {
    // 1. GNOME Keyring via oo7 (Secret Service)
    if let Ok(keyring) = oo7::Keyring::new().await {
        let attrs = attrs_for(provider.as_str());
        if let Ok(items) = keyring.search_items(&attrs).await {
            if let Some(item) = items.into_iter().next() {
                if let Ok(secret) = item.secret().await {
                    let s = String::from_utf8_lossy(secret.as_bytes()).trim().to_string();
                    if !s.is_empty() {
                        return Some(s);
                    }
                }
            }
        }
    }

    // 2. Fallback to environment variable (read-only, never written to disk)
    if let Some(var) = provider.env_var_name() {
        if let Ok(val) = env::var(var) {
            let trimmed = val.trim().to_string();
            if !trimmed.is_empty() {
                return Some(trimmed);
            }
        }
    }

    None
}

pub async fn has_api_key(provider: &ProviderKind) -> bool {
    get_api_key(provider).await.is_some()
}
