use serde_json::{Value, json};
use zbus::{Connection, proxy};

#[proxy(
    interface = "org.gnome.Companion.Shell",
    default_service = "org.gnome.Companion.Shell",
    default_path = "/org/gnome/Companion/Shell"
)]
trait CompanionShell {
    fn get_open_windows(&self) -> zbus::Result<String>;
    fn get_active_window(&self) -> zbus::Result<String>;
    fn get_workspaces(&self) -> zbus::Result<String>;
    fn set_status(&self, status: &str) -> zbus::Result<bool>;
    fn set_blacklist(&self, apps: Vec<String>) -> zbus::Result<bool>;
}

pub struct ShellBridge {
    conn: Option<Connection>,
}

impl ShellBridge {
    pub async fn connect() -> Self {
        let conn = Connection::session().await.ok();
        Self { conn }
    }

    async fn proxy(&self) -> Option<CompanionShellProxy<'_>> {
        let conn = self.conn.as_ref()?;
        CompanionShellProxy::new(conn).await.ok()
    }

    pub async fn is_connected(&self) -> bool {
        let Some(proxy) = self.proxy().await else {
            return false;
        };
        proxy.get_workspaces().await.is_ok()
    }

    pub async fn get_open_windows(&self) -> Option<Value> {
        let proxy = self.proxy().await?;
        let raw = proxy.get_open_windows().await.ok()?;
        serde_json::from_str(&raw).ok()
    }

    pub async fn get_active_window(&self) -> Option<Value> {
        let proxy = self.proxy().await?;
        let raw = proxy.get_active_window().await.ok()?;
        serde_json::from_str(&raw).ok()
    }

    pub async fn get_workspaces(&self) -> Option<Value> {
        let proxy = self.proxy().await?;
        let raw = proxy.get_workspaces().await.ok()?;
        serde_json::from_str(&raw).ok()
    }

    pub async fn set_status(&self, status: &str) {
        if let Some(proxy) = self.proxy().await {
            let _ = proxy.set_status(status).await;
        }
    }

    pub async fn sync_blacklist(&self, apps: &[String]) {
        if let Some(proxy) = self.proxy().await {
            let _ = proxy.set_blacklist(apps.to_vec()).await;
        }
    }

    pub async fn snapshot(&self) -> Value {
        let windows = self.get_open_windows().await;
        let active = self.get_active_window().await;
        let workspaces = self.get_workspaces().await;
        if let Some(w) = windows {
            json!({
                "extension_connected": true,
                "active_window": active,
                "workspaces": workspaces,
                "windows": w,
            })
        } else {
            json!({
                "extension_connected": false,
            })
        }
    }
}
