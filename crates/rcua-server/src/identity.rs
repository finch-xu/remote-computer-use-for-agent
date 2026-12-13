use super::*;
use axum::http::HeaderMap;
use rcua_protocol::RequestEntry;
use std::collections::HashMap;

#[derive(Clone, Default)]
pub struct Clients(Arc<Mutex<HashMap<String, Client>>>);
struct Client {
    id: String,
    name: String,
    version: Option<String>,
    last: Instant,
}

// Persist only bounded labels, never a complete user agent or a session credential.
pub fn label(s: &str) -> Option<String> {
    let s = s.trim();
    (!s.is_empty()
        && !s.starts_with("rcua_")
        && s.len() <= 64
        && s.chars().all(|c| c.is_alphanumeric() || " ._-".contains(c)))
    .then(|| s.to_string())
}
impl Clients {
    pub fn register(&self, info: &Value) -> Option<String> {
        let name = label(info["name"].as_str()?)?;
        let mut clients = self.0.lock();
        clients.retain(|_, c| c.last.elapsed() < Duration::from_secs(86400));
        if clients.len() >= 1024 {
            let oldest = clients
                .iter()
                .min_by_key(|(_, c)| c.last)
                .unwrap()
                .0
                .clone();
            clients.remove(&oldest);
        }
        let key = uuid::Uuid::new_v4().to_string();
        clients.insert(
            key.clone(),
            Client {
                id: uuid::Uuid::new_v4().to_string(),
                name,
                version: info["version"].as_str().and_then(label),
                last: Instant::now(),
            },
        );
        Some(key)
    }
    pub fn identify(&self, h: &HeaderMap, e: &mut RequestEntry) {
        let header = |name: &str| h.get(name).and_then(|v| v.to_str().ok());
        if e.source == "MCP" {
            if let Some(key) = header("mcp-session-id") {
                if let Some(c) = self
                    .0
                    .lock()
                    .get_mut(key)
                    .filter(|c| c.last.elapsed() < Duration::from_secs(86400))
                {
                    c.last = Instant::now();
                    e.client_name = Some(c.name.clone());
                    e.client_version = c.version.clone();
                    e.client_id = Some(c.id.clone());
                    return;
                }
            }
        }
        e.client_version = header("x-rcua-client-version").and_then(label);
        e.client_id = header("x-rcua-client-name").and_then(label);
        e.client_name = header("x-rcua-client").and_then(label).or_else(|| {
            let agent = header("user-agent")?.to_ascii_lowercase();
            [
                "Codex",
                "Claude Code",
                "Claude-Code",
                "Cursor",
                "Antigravity",
                "curl",
                "python-urllib",
            ]
            .iter()
            .find(|name| agent.contains(&name.to_ascii_lowercase()))
            .map(|name| name.replace("Claude-Code", "Claude Code"))
        });
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn separate_clients_and_no_session_secret() {
        let clients = Clients::default();
        for name in ["Codex", "Cursor"] {
            let key = clients
                .register(&json!({"name":name,"version":"1.2"}))
                .unwrap();
            let mut headers = HeaderMap::new();
            headers.insert("mcp-session-id", key.parse().unwrap());
            let mut entry = RequestEntry {
                source: "MCP".into(),
                ..Default::default()
            };
            clients.identify(&headers, &mut entry);
            assert_eq!(entry.client_name.as_deref(), Some(name));
            assert!(!serde_json::to_string(&entry).unwrap().contains(&key));
        }
        assert!(label("/private/path").is_none());
        assert!(label(&generate_auth_token()).is_none());
    }
}

tokio::task_local! {pub static ACCESS:(String,String);}

pub fn digest(secret: &str, token: &str) -> String {
    blake3::keyed_hash(blake3::hash(secret.as_bytes()).as_bytes(), token.as_bytes())
        .to_hex()
        .to_string()
}
pub async fn issue(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, StatusCode> {
    let name = body["name"]
        .as_str()
        .and_then(label)
        .ok_or(StatusCode::BAD_REQUEST)?;
    let mut guard = state.config.write();
    let mut cfg = guard.clone();
    if cfg.client_keys.len() >= 128 || cfg.client_keys.contains_key(&name) {
        return Err(StatusCode::CONFLICT);
    }
    let token = generate_auth_token();
    cfg.client_keys
        .insert(name, digest(&cfg.auth_token, &token));
    config::save_config(&cfg, &state.config_path).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    *guard = cfg;
    Ok(Json(json!({"token":token})))
}
pub async fn revoke(
    State(state): State<AppState>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, StatusCode> {
    let mut guard = state.config.write();
    let mut cfg = guard.clone();
    cfg.client_keys
        .remove(body["name"].as_str().ok_or(StatusCode::BAD_REQUEST)?);
    config::save_config(&cfg, &state.config_path).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    *guard = cfg;
    Ok(Json(json!({})))
}
