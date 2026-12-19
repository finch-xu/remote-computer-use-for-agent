pub mod config;
mod identity;
mod logs;
pub mod mcp;
pub mod mdns;

use anyhow::Result;
use axum::extract::ws::{Message, WebSocket};
use axum::extract::{Path as AxumPath, Query, Request, State, WebSocketUpgrade};
use axum::http::{header, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use chrono::Utc;
use mdns::LanDiscovery;
use parking_lot::{Mutex, RwLock};
use rcua_gui::GuiEngine;
use rcua_platform::{
    check_permissions_full, detect_displays, detect_lan_addresses, detect_script_runtimes,
    detect_toolchains, run_cua_doctor, supports_permission_grant, trigger_permission_grant,
    KeepAwakeGuard,
};
use rcua_policy::PolicyEngine;
use rcua_process::ProcessManager;
use rcua_protocol::{
    generate_auth_token, AppLaunchRequest, AppLaunchResult, CrashSummaryResponse, DiscoveredPeer,
    FsEntry, GuiActAndObserveRequest, GuiObserveRequest, GuiWaitRequest, MonitorWsMessage,
    NodeConfig, NodeInfo, PeerConfig, ProcessExecRequest, ProcessStartRequest, RuntimeControlState,
    ScriptRunRequest, ScriptRunResult, SyncApplyRequest, SyncPlanRequest, ToolchainInfo,
    WebActAndObserveRequest, WebCloseRequest, WebInspectRequest, WebObserveRequest, WebOpenRequest,
};
use rcua_web::WebEngine;
use rust_embed::Embed;
use serde::Deserialize;
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::broadcast;
use tower_http::cors::{Any, CorsLayer};

#[derive(Embed)]
#[folder = "../../web/dist"]
struct WebAssets;

const HOST_PROBE_CACHE_TTL: Duration = Duration::from_secs(60);

struct CachedHostProbes {
    refreshed_at: Instant,
    toolchains: Vec<ToolchainInfo>,
    script_runtimes: Vec<ToolchainInfo>,
}

#[derive(Clone)]
pub struct AppState {
    clients: identity::Clients,
    logs: logs::Logs,
    pub config: Arc<RwLock<NodeConfig>>,
    pub config_path: Arc<PathBuf>,
    pub policy: Arc<PolicyEngine>,
    pub processes: ProcessManager,
    pub gui: GuiEngine,
    pub web: WebEngine,
    pub discovery: LanDiscovery,
    pub events_tx: broadcast::Sender<MonitorWsMessage>,
    keep_awake: Arc<RwLock<Option<KeepAwakeGuard>>>,
    probe_cache: Arc<Mutex<Option<CachedHostProbes>>>,
}

impl AppState {
    pub fn from_config(cfg: NodeConfig, config_path: PathBuf) -> Self {
        let policy = Arc::new(PolicyEngine::new(cfg.policy.clone()));
        let processes = ProcessManager::new(Arc::clone(&policy));
        let gui = GuiEngine::new(
            Arc::clone(&policy),
            processes.clone(),
            cfg.cua_driver_path.as_deref(),
        );
        gui.configure(cfg.performance);
        let web = WebEngine::new(
            Arc::clone(&policy),
            processes.clone(),
            cfg.agent_browser_path.as_deref(),
        );
        web.configure(cfg.performance);
        let discovery = LanDiscovery::start(&cfg.node_name, cfg.listen_port);
        let (events_tx, _) = broadcast::channel(128);
        let keep_awake = if cfg.keep_awake_on_session {
            Some(KeepAwakeGuard::start())
        } else {
            None
        };

        Self {
            clients: Default::default(),
            logs: logs::Logs::open(
                &config_path.with_extension("requests.sqlite3"),
                events_tx.clone(),
            ),
            config: Arc::new(RwLock::new(cfg)),
            config_path: Arc::new(config_path),
            policy,
            processes,
            gui,
            web,
            discovery,
            events_tx,
            keep_awake: Arc::new(RwLock::new(keep_awake)),
            probe_cache: Arc::new(Mutex::new(None)),
        }
    }

    pub fn list_peers(&self) -> (Vec<PeerConfig>, Vec<DiscoveredPeer>) {
        let configured = self.config.read().peers.clone();
        let discovered = self.discovery.list_discovered(&configured);
        (configured, discovered)
    }

    pub fn build_crash_summary(&self, proc_id: &str) -> Result<CrashSummaryResponse> {
        let logs_resp = self.processes.logs(proc_id, Some(0), 200, None)?;
        let recent_stderr: Vec<String> = logs_resp
            .lines
            .into_iter()
            .filter(|l| l.stream == "stderr")
            .rev()
            .take(40)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .map(|l| l.text)
            .collect();
        let (frames_captured, flight_record_mime, flight_record_b64) =
            self.gui.build_flight_record_filmstrip();

        if let Some(data) = &flight_record_b64 {
            logs::image(data);
        }
        Ok(CrashSummaryResponse {
            proc_id: proc_id.to_string(),
            running: logs_resp.running,
            exit_code: logs_resp.exit_code,
            panic_summary: logs_resp.panic_summary,
            recent_stderr,
            frames_captured,
            flight_record_mime,
            flight_record_b64,
        })
    }

    fn get_cached_host_probes(&self) -> (Vec<ToolchainInfo>, Vec<ToolchainInfo>) {
        let mut guard = self.probe_cache.lock();
        if let Some(cached) = guard.as_ref() {
            if cached.refreshed_at.elapsed() < HOST_PROBE_CACHE_TTL {
                return (cached.toolchains.clone(), cached.script_runtimes.clone());
            }
        }
        let toolchains = detect_toolchains();
        let script_runtimes = detect_script_runtimes();
        *guard = Some(CachedHostProbes {
            refreshed_at: Instant::now(),
            toolchains: toolchains.clone(),
            script_runtimes: script_runtimes.clone(),
        });
        (toolchains, script_runtimes)
    }

    pub fn collect_node_info(&self) -> NodeInfo {
        let cfg = self.config.read().clone();
        if self.gui.driver_name().contains("not found") {
            self.gui.reload(cfg.cua_driver_path.as_deref());
        }
        if self.web.driver_name().contains("not found") {
            self.web.reload(cfg.agent_browser_path.as_deref());
        }
        let (toolchains, script_runtimes) = self.get_cached_host_probes();
        NodeInfo {
            node_name: cfg.node_name,
            version: env!("CARGO_PKG_VERSION").to_string(),
            os: std::env::consts::OS.to_string(),
            arch: std::env::consts::ARCH.to_string(),
            lan_addresses: detect_lan_addresses(),
            listen_port: cfg.listen_port,
            control_state: self.policy.control_state(),
            active_gui_driver: self.gui.driver_name(),
            active_web_driver: self.web.driver_name(),
            displays: detect_displays(),
            toolchains,
            script_runtimes,
            allowed_roots: cfg.policy.allowed_roots,
            permissions: check_permissions_full(
                cfg.cua_driver_path.as_deref(),
                cfg.agent_browser_path.as_deref(),
            ),
        }
    }

    pub async fn collect_node_info_async(&self) -> NodeInfo {
        let state = self.clone();
        tokio::task::spawn_blocking(move || state.collect_node_info())
            .await
            .unwrap_or_else(|_| self.collect_node_info())
    }

    pub fn update_config(&self, mut next: NodeConfig) -> Result<NodeConfig> {
        let mut current = self.config.write();
        if next.auth_token.trim().is_empty() {
            next.auth_token = current.auth_token.clone();
        }
        anyhow::ensure!(next.performance.valid(), "Invalid performance settings");
        next.client_keys = if next.auth_token == current.auth_token {
            current.client_keys.clone()
        } else {
            Default::default()
        };
        config::save_config(&next, &self.config_path)?;
        self.gui.configure(next.performance);
        self.web.configure(next.performance);
        self.policy.update_policy(next.policy.clone());
        if current.cua_driver_path != next.cua_driver_path {
            self.gui.reload(next.cua_driver_path.as_deref());
        }
        if current.agent_browser_path != next.agent_browser_path {
            self.web.reload(next.agent_browser_path.as_deref());
        }
        {
            let mut ka = self.keep_awake.write();
            if next.keep_awake_on_session && ka.is_none() {
                *ka = Some(KeepAwakeGuard::start());
            } else if !next.keep_awake_on_session {
                *ka = None;
            }
        }
        *current = next.clone();
        Ok(next)
    }

    pub fn set_control_state(&self, state: RuntimeControlState) -> usize {
        self.policy.set_control_state(state);
        self.logs.control(state);
        if state != RuntimeControlState::Running {
            self.gui.clear_preview();
        }
        let killed = if state == RuntimeControlState::Killed {
            let web = self.web.clone();
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn(async move {
                    web.kill_all().await;
                });
            }
            self.processes.kill_all()
        } else {
            0
        };
        let _ = self.events_tx.send(MonitorWsMessage::StateChanged {
            control_state: state,
        });
        killed
    }

    pub async fn run_script(&self, req: ScriptRunRequest) -> Result<ScriptRunResult> {
        let cfg = self.config.read().clone();
        let local_api = format!("http://127.0.0.1:{}", cfg.listen_port);
        let token = identity::ACCESS
            .try_with(|(_, token)| token.clone())
            .unwrap_or(cfg.auth_token);
        self.processes
            .run_script(req, &local_api, Some(&token))
            .await
    }

    pub async fn launch_app(&self, req: AppLaunchRequest) -> Result<AppLaunchResult> {
        let app = self.processes.launch_app(&req).await?;
        let wait_ms = req.wait_for_window_ms.min(10_000);
        if wait_ms > 0 {
            tokio::time::sleep(Duration::from_millis(wait_ms)).await;
        }
        let windows = self
            .gui
            .list_windows(Some(&app.proc_id))
            .await
            .unwrap_or_default();
        let obs = self
            .gui
            .observe(GuiObserveRequest {
                app_id: Some(app.proc_id.clone()),
                window_id: windows.first().map(|w| w.window_id.clone()),
                include_screenshot: true,
                include_a11y: false,
                coordinate_grid: false,
                max_width: None,
                image: req.image,
                since: None,
                a11y_query: None,
                a11y_max_elements: None,
                a11y_max_depth: None,
                a11y_tree_format: None,
            })
            .await
            .ok();

        Ok(AppLaunchResult {
            app,
            windows,
            image_info: obs.as_ref().and_then(|o| o.image_info.clone()),
            initial_screenshot_b64: obs.and_then(|o| o.screenshot_b64),
        })
    }

    pub fn handle_workspace_fs(
        &self,
        action: &str,
        raw_path: &str,
        content: Option<&str>,
    ) -> Result<Value> {
        match action {
            "list" => {
                let dir = self.policy.validate_path(raw_path, false)?;
                let mut entries = Vec::new();
                for ent in std::fs::read_dir(&dir)? {
                    let ent = ent?;
                    let meta = ent.metadata()?;
                    entries.push(FsEntry {
                        name: ent.file_name().to_string_lossy().to_string(),
                        path: ent.path().to_string_lossy().to_string(),
                        is_dir: meta.is_dir(),
                        size: meta.len(),
                    });
                }
                entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then(a.name.cmp(&b.name)));
                Ok(json!({ "path": dir.to_string_lossy(), "entries": entries }))
            }
            "read" => {
                let file = self.policy.validate_path(raw_path, false)?;
                let text = std::fs::read_to_string(&file)?;
                let capped = if text.len() > 128_000 {
                    format!(
                        "{}...[truncated]",
                        &text[..text.floor_char_boundary(128_000)]
                    )
                } else {
                    text
                };
                Ok(json!({ "path": file.to_string_lossy(), "content": capped }))
            }
            "write" => {
                let file = self.policy.validate_path(raw_path, true)?;
                if let Some(parent) = file.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                let data = content.unwrap_or_default();
                std::fs::write(&file, data)?;
                Ok(json!({ "path": file.to_string_lossy(), "bytes_written": data.len() }))
            }
            "mkdir" => {
                let dir = self.policy.validate_path(raw_path, true)?;
                std::fs::create_dir_all(&dir)?;
                Ok(json!({ "path": dir.to_string_lossy(), "created": true }))
            }
            other => Err(anyhow::anyhow!("unsupported workspace_fs action: {other}")),
        }
    }
}

pub fn build_router(state: AppState) -> Router {
    let protected = Router::new()
        .route("/mcp", post(mcp::handle_mcp_post))
        .route("/api/node/info", get(api_node_info))
        .route("/api/config", get(api_get_config).put(api_put_config))
        .route(
            "/api/config/client-keys",
            post(identity::issue).delete(identity::revoke),
        )
        .route("/api/config/rotate-token", post(api_rotate_token))
        .route("/api/permissions", get(api_permissions))
        .route("/api/permissions/grant", post(api_permissions_grant))
        .route("/api/permissions/doctor", post(api_permissions_doctor))
        .route("/api/peers", get(api_list_peers).post(api_upsert_peer))
        .route("/api/peers/{id}", delete(api_delete_peer))
        .route("/api/peers/probe", post(api_probe_peer))
        .route("/api/control/pause", post(api_control_pause))
        .route("/api/control/resume", post(api_control_resume))
        .route("/api/control/kill", post(api_control_kill))
        .route(
            "/api/requests",
            get(logs::list).delete(logs::clear).put(logs::limits),
        )
        .route("/api/audit", get(api_audit))
        .route("/api/fs/browse", get(api_fs_browse))
        .route("/api/sync/plan", post(api_sync_plan))
        .route("/api/sync/apply", post(api_sync_apply))
        .route("/api/processes", get(api_list_processes))
        .route("/api/processes/exec", post(api_process_exec))
        .route("/api/processes/start", post(api_process_start))
        .route("/api/processes/{id}/logs", get(api_process_logs))
        .route("/api/processes/{id}/stop", post(api_process_stop))
        .route("/api/scripts/run", post(api_script_run))
        .route("/api/apps/launch", post(api_app_launch))
        .route("/api/apps/windows", get(api_app_windows))
        .route("/api/gui/observe", post(api_gui_observe))
        .route("/api/gui/act", post(api_gui_act))
        .route("/api/gui/wait", post(api_gui_wait))
        .route("/api/web/open", post(api_web_open))
        .route("/api/web/observe", post(api_web_observe))
        .route("/api/web/act", post(api_web_act))
        .route("/api/web/inspect", post(api_web_inspect))
        .route("/api/web/close", post(api_web_close))
        .route("/api/debug/crash/{id}", get(api_crash_summary))
        .route("/ws/monitor", get(ws_monitor))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            auth_middleware,
        ));

    Router::new()
        .route("/api/health", get(api_health))
        .merge(protected)
        .fallback(serve_embedded_web)
        .layer(
            CorsLayer::new()
                .allow_origin(Any)
                .allow_methods(Any)
                .allow_headers(Any)
                .expose_headers([
                    header::HeaderName::from_static("mcp-session-id"),
                    header::HeaderName::from_static("x-rcua-trace"),
                ]),
        )
        .with_state(state)
}

pub async fn start_server(state: AppState) -> Result<(SocketAddr, tokio::task::JoinHandle<()>)> {
    let (host, port) = {
        let cfg = state.config.read();
        (cfg.listen_host.clone(), cfg.listen_port)
    };
    let bind_addr = format!("{host}:{port}");
    let listener = tokio::net::TcpListener::bind(&bind_addr).await?;
    let local_addr = listener.local_addr()?;
    let router = build_router(state);

    let handle = tokio::spawn(async move {
        if let Err(err) = axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        {
            tracing::error!("rcua HTTP server error: {err}");
        }
    });

    Ok((local_addr, handle))
}

async fn auth_middleware(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    let expected = state.config.read().auth_token.clone();

    let header_ok = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(|tok| tok == expected)
        .unwrap_or(false);

    let query_ok = req
        .uri()
        .query()
        .map(|q| {
            q.split('&').any(|pair| {
                pair.strip_prefix("token=")
                    .map(|tok| tok == expected)
                    .unwrap_or(false)
            })
        })
        .unwrap_or(false);

    if header_ok || query_ok {
        Ok(logs::track(req, next, &state).await)
    } else {
        let route = req
            .extensions()
            .get::<axum::extract::MatchedPath>()
            .map(|p| p.as_str())
            .unwrap_or("");
        if !matches!(route, "/mcp" | "/api/node/info" | "/api/scripts/run")
            && ![
                "/api/gui/",
                "/api/web/",
                "/api/apps/",
                "/api/processes/",
                "/api/sync/",
                "/api/debug/",
                "/api/fs/",
            ]
            .iter()
            .any(|prefix| route.starts_with(prefix))
        {
            return Err(StatusCode::UNAUTHORIZED);
        }
        let token = req
            .headers()
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok()?.strip_prefix("Bearer "))
            .ok_or(StatusCode::UNAUTHORIZED)?
            .to_owned();
        let hash = identity::digest(&expected, &token);
        let name = state
            .config
            .read()
            .client_keys
            .iter()
            .find(|(_, d)| **d == hash)
            .map(|(name, _)| name.clone())
            .ok_or(StatusCode::UNAUTHORIZED)?;
        Ok(identity::ACCESS
            .scope((name, token), logs::track(req, next, &state))
            .await)
    }
}

async fn api_health(State(state): State<AppState>) -> Json<Value> {
    let cfg = state.config.read();
    Json(json!({
        "status": "ok",
        "node_name": cfg.node_name,
        "version": env!("CARGO_PKG_VERSION"),
        "control_state": state.policy.control_state(),
    }))
}

async fn api_node_info(State(state): State<AppState>) -> Json<NodeInfo> {
    Json(state.collect_node_info_async().await)
}

async fn api_get_config(State(state): State<AppState>) -> Json<NodeConfig> {
    Json(state.config.read().clone())
}

async fn api_put_config(
    State(state): State<AppState>,
    Json(next): Json<NodeConfig>,
) -> Result<Json<NodeConfig>, (StatusCode, String)> {
    state
        .update_config(next)
        .map(Json)
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))
}

async fn api_rotate_token(
    State(state): State<AppState>,
) -> Result<Json<Value>, (StatusCode, String)> {
    let mut cfg = state.config.read().clone();
    cfg.auth_token = generate_auth_token();
    let updated = state
        .update_config(cfg)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(json!({ "auth_token": updated.auth_token })))
}

async fn api_permissions(State(state): State<AppState>) -> Json<Value> {
    let (cua_path, ab_path) = {
        let cfg = state.config.read();
        (cfg.cua_driver_path.clone(), cfg.agent_browser_path.clone())
    };
    if state.gui.driver_name().contains("not found") {
        state.gui.reload(cua_path.as_deref());
    }
    if state.web.driver_name().contains("not found") {
        state.web.reload(ab_path.as_deref());
    }
    let report = tokio::task::spawn_blocking(move || {
        check_permissions_full(cua_path.as_deref(), ab_path.as_deref())
    })
    .await
    .unwrap_or_else(|_| check_permissions_full(None, None));
    Json(json!(report))
}

#[derive(Deserialize)]
struct GrantQuery {
    permission_id: Option<String>,
}

async fn api_permissions_grant(
    State(state): State<AppState>,
    Json(body): Json<GrantQuery>,
) -> Result<Json<Value>, (StatusCode, String)> {
    let cua_path = state.config.read().cua_driver_path.clone();
    let id = body.permission_id.as_deref().unwrap_or("accessibility");
    let msg = trigger_permission_grant(id, cua_path.as_deref()).map_err(|err| {
        let status = if supports_permission_grant(id) {
            StatusCode::INTERNAL_SERVER_ERROR
        } else {
            StatusCode::BAD_REQUEST
        };
        (status, err.to_string())
    })?;
    Ok(Json(json!({ "message": msg })))
}

async fn api_permissions_doctor(State(state): State<AppState>) -> Json<Value> {
    let cua_path = state.config.read().cua_driver_path.clone();
    let report = tokio::task::spawn_blocking(move || run_cua_doctor(cua_path.as_deref()))
        .await
        .unwrap_or_else(|e| format!("doctor task failed: {e}"));
    Json(json!({ "output": report }))
}

async fn api_list_peers(State(state): State<AppState>) -> Json<Value> {
    let (configured, discovered) = state.list_peers();
    Json(json!({
        "configured": configured,
        "discovered": discovered
    }))
}

async fn api_upsert_peer(
    State(state): State<AppState>,
    Json(mut peer): Json<PeerConfig>,
) -> Result<Json<PeerConfig>, (StatusCode, String)> {
    if peer.id.trim().is_empty() {
        peer.id = format!("peer_{}", &uuid::Uuid::new_v4().to_string()[..8]);
    }
    let mut cfg = state.config.read().clone();
    if let Some(existing) = cfg.peers.iter_mut().find(|p| p.id == peer.id) {
        *existing = peer.clone();
    } else {
        cfg.peers.push(peer.clone());
    }
    state
        .update_config(cfg)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(peer))
}

async fn api_delete_peer(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, (StatusCode, String)> {
    let mut cfg = state.config.read().clone();
    let before = cfg.peers.len();
    cfg.peers.retain(|p| p.id != id);
    state
        .update_config(cfg)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(
        json!({ "deleted": before != state.config.read().peers.len() }),
    ))
}

#[derive(Deserialize)]
struct ProbePeerRequest {
    url: String,
    token: String,
}

async fn api_probe_peer(
    Json(req): Json<ProbePeerRequest>,
) -> Result<Json<Value>, (StatusCode, String)> {
    let url = format!("{}/api/node/info", req.url.trim_end_matches('/'));
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let resp = client
        .get(&url)
        .bearer_auth(&req.token)
        .send()
        .await
        .map_err(|e| (StatusCode::BAD_GATEWAY, e.to_string()))?;
    if !resp.status().is_success() {
        return Err((
            StatusCode::BAD_GATEWAY,
            format!("Peer responded with HTTP {}", resp.status()),
        ));
    }
    let info: Value = resp
        .json()
        .await
        .map_err(|e| (StatusCode::BAD_GATEWAY, e.to_string()))?;
    Ok(Json(info))
}

async fn api_control_pause(State(state): State<AppState>) -> Json<Value> {
    state.set_control_state(RuntimeControlState::Paused);
    Json(json!({ "control_state": RuntimeControlState::Paused }))
}

async fn api_control_resume(State(state): State<AppState>) -> Json<Value> {
    state.set_control_state(RuntimeControlState::Running);
    Json(json!({ "control_state": RuntimeControlState::Running }))
}

async fn api_control_kill(State(state): State<AppState>) -> Json<Value> {
    let killed = state.set_control_state(RuntimeControlState::Killed);
    Json(json!({
        "control_state": RuntimeControlState::Killed,
        "processes_terminated": killed
    }))
}

async fn api_audit(State(state): State<AppState>) -> Json<Value> {
    Json(json!({ "events": state.policy.recent_audit_events(120) }))
}

#[derive(Deserialize)]
struct BrowseQuery {
    path: Option<String>,
}

/// Directory browser endpoint for the LAN Web UI so operators can pick folders remotely.
async fn api_fs_browse(Query(q): Query<BrowseQuery>) -> Result<Json<Value>, (StatusCode, String)> {
    let target = q
        .path
        .map(|p| rcua_policy::expand_tilde(&p))
        .unwrap_or_else(|| rcua_policy::expand_tilde("~"));
    let mut dirs = Vec::new();
    let rd = std::fs::read_dir(&target).map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    for ent in rd.flatten() {
        if let Ok(ft) = ent.file_type() {
            if ft.is_dir() {
                let name = ent.file_name().to_string_lossy().to_string();
                if !name.starts_with('.') {
                    dirs.push(FsEntry {
                        name,
                        path: ent.path().to_string_lossy().to_string(),
                        is_dir: true,
                        size: 0,
                    });
                }
            }
        }
    }
    dirs.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    let parent = target.parent().map(|p| p.to_string_lossy().to_string());
    Ok(Json(json!({
        "path": target.to_string_lossy(),
        "parent": parent,
        "directories": dirs
    })))
}

async fn api_sync_plan(
    State(state): State<AppState>,
    Json(req): Json<SyncPlanRequest>,
) -> Result<Json<Value>, (StatusCode, String)> {
    let res = rcua_sync::compute_sync_plan(&state.policy, &req)
        .map_err(|e| (StatusCode::FORBIDDEN, e.to_string()))?;
    Ok(Json(json!(res)))
}

async fn api_sync_apply(
    State(state): State<AppState>,
    Json(req): Json<SyncApplyRequest>,
) -> Result<Json<Value>, (StatusCode, String)> {
    let res = rcua_sync::apply_sync_batch(&state.policy, &req)
        .map_err(|e| (StatusCode::FORBIDDEN, e.to_string()))?;
    Ok(Json(json!(res)))
}

async fn api_list_processes(State(state): State<AppState>) -> Json<Value> {
    Json(json!({ "processes": state.processes.list_processes() }))
}

async fn api_process_exec(
    State(state): State<AppState>,
    Json(req): Json<ProcessExecRequest>,
) -> Result<Json<Value>, (StatusCode, String)> {
    let res = state
        .processes
        .exec(req)
        .await
        .map_err(|e| (StatusCode::FORBIDDEN, e.to_string()))?;
    logs::exit(res.exit_code, res.timed_out);
    Ok(Json(json!(res)))
}

async fn api_process_start(
    State(state): State<AppState>,
    Json(req): Json<ProcessStartRequest>,
) -> Result<Json<Value>, (StatusCode, String)> {
    let res = state
        .processes
        .start_background(req)
        .await
        .map_err(|e| (StatusCode::FORBIDDEN, e.to_string()))?;
    logs::update(|e| e.target = format!("PID {}", res.pid));
    Ok(Json(json!(res)))
}

#[derive(Deserialize)]
struct LogsQuery {
    cursor: Option<usize>,
    max_lines: Option<usize>,
    filter: Option<String>,
}

async fn api_process_logs(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<LogsQuery>,
) -> Result<Json<Value>, (StatusCode, String)> {
    let res = state
        .processes
        .logs(
            &id,
            q.cursor,
            q.max_lines.unwrap_or(120),
            q.filter.as_deref(),
        )
        .map_err(|e| (StatusCode::NOT_FOUND, e.to_string()))?;
    Ok(Json(json!(res)))
}

async fn api_process_stop(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, (StatusCode, String)> {
    let res = state
        .processes
        .stop(&id)
        .map_err(|e| (StatusCode::NOT_FOUND, e.to_string()))?;
    Ok(Json(json!(res)))
}

async fn api_script_run(
    State(state): State<AppState>,
    Json(req): Json<ScriptRunRequest>,
) -> Result<Json<Value>, (StatusCode, String)> {
    let res = state
        .run_script(req)
        .await
        .map_err(|e| (StatusCode::FORBIDDEN, e.to_string()))?;
    logs::exit(res.exit_code, res.timed_out);
    Ok(Json(json!(res)))
}

async fn api_app_launch(
    State(state): State<AppState>,
    Json(req): Json<AppLaunchRequest>,
) -> Result<Json<Value>, (StatusCode, String)> {
    let res = state
        .launch_app(req)
        .await
        .map_err(|e| (StatusCode::FORBIDDEN, e.to_string()))?;
    logs::update(|e| e.target = format!("PID {}", res.app.pid));
    Ok(Json(json!(res)))
}

#[derive(Deserialize)]
struct AppWindowsQuery {
    app_id: Option<String>,
}

async fn api_app_windows(
    State(state): State<AppState>,
    Query(q): Query<AppWindowsQuery>,
) -> Result<Json<Value>, (StatusCode, String)> {
    let wins = state
        .gui
        .list_windows(q.app_id.as_deref())
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(json!({ "windows": wins })))
}

async fn api_gui_observe(
    State(state): State<AppState>,
    Json(req): Json<GuiObserveRequest>,
) -> Result<Json<Value>, (StatusCode, String)> {
    let res = state
        .gui
        .observe(req)
        .await
        .map_err(|e| (StatusCode::FORBIDDEN, e.to_string()))?;
    if let Some(w) = &res.window {
        logs::target(w)
    }
    Ok(Json(json!(res)))
}

async fn api_gui_act(
    State(state): State<AppState>,
    Json(req): Json<GuiActAndObserveRequest>,
) -> Result<Json<Value>, (StatusCode, String)> {
    logs::actions(&req);
    let res = state
        .gui
        .act_and_observe(req)
        .await
        .map_err(|e| (StatusCode::FORBIDDEN, e.to_string()))?;
    if let Some(w) = &res.window {
        logs::target(w)
    }
    Ok(Json(json!(res)))
}

async fn api_gui_wait(
    State(state): State<AppState>,
    Json(req): Json<GuiWaitRequest>,
) -> Result<Json<Value>, (StatusCode, String)> {
    let res = state
        .gui
        .wait_for(req)
        .await
        .map_err(|e| (StatusCode::FORBIDDEN, e.to_string()))?;
    if !res.satisfied {
        logs::exit(0, true)
    }
    if let Some(w) = &res.window {
        logs::target(w)
    }
    Ok(Json(json!(res)))
}

async fn api_web_open(
    State(state): State<AppState>,
    Json(req): Json<WebOpenRequest>,
) -> Result<Json<Value>, (StatusCode, String)> {
    let res = state
        .web
        .open(req)
        .await
        .map_err(|e| (StatusCode::FORBIDDEN, e.to_string()))?;
    logs::update(|e| e.target = format!("web:{}", res.session));
    if let Some(data) = &res.screenshot_b64 {
        logs::image(data);
    }
    Ok(Json(json!(res)))
}

async fn api_web_observe(
    State(state): State<AppState>,
    Json(req): Json<WebObserveRequest>,
) -> Result<Json<Value>, (StatusCode, String)> {
    let res = state
        .web
        .observe(req)
        .await
        .map_err(|e| (StatusCode::FORBIDDEN, e.to_string()))?;
    logs::update(|e| e.target = format!("web:{}", res.session));
    if let Some(data) = &res.screenshot_b64 {
        logs::image(data);
    }
    Ok(Json(json!(res)))
}

async fn api_web_act(
    State(state): State<AppState>,
    Json(req): Json<WebActAndObserveRequest>,
) -> Result<Json<Value>, (StatusCode, String)> {
    logs::web_actions(&req);
    let res = state
        .web
        .act_and_observe(req)
        .await
        .map_err(|e| (StatusCode::FORBIDDEN, e.to_string()))?;
    logs::update(|e| e.target = format!("web:{}", res.session));
    if let Some(data) = &res.screenshot_b64 {
        logs::image(data);
    }
    Ok(Json(json!(res)))
}

async fn api_web_inspect(
    State(state): State<AppState>,
    Json(req): Json<WebInspectRequest>,
) -> Result<Json<Value>, (StatusCode, String)> {
    let res = state
        .web
        .inspect(req)
        .await
        .map_err(|e| (StatusCode::FORBIDDEN, e.to_string()))?;
    Ok(Json(res))
}

async fn api_web_close(
    State(state): State<AppState>,
    Json(req): Json<WebCloseRequest>,
) -> Result<Json<Value>, (StatusCode, String)> {
    let res = state
        .web
        .close(req)
        .await
        .map_err(|e| (StatusCode::FORBIDDEN, e.to_string()))?;
    Ok(Json(res))
}

async fn api_crash_summary(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, (StatusCode, String)> {
    let res = state
        .build_crash_summary(&id)
        .map_err(|e| (StatusCode::NOT_FOUND, e.to_string()))?;
    Ok(Json(json!(res)))
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct PreviewQuery {
    mode: String,
    pid: u32,
    window: String,
    interval: u64,
    size: u32,
}

async fn ws_monitor(
    ws: WebSocketUpgrade,
    State(state): State<AppState>,
    Query(q): Query<PreviewQuery>,
) -> impl IntoResponse {
    ws.on_upgrade(move |socket| handle_monitor_ws(socket, state, q))
}

async fn handle_monitor_ws(mut socket: WebSocket, state: AppState, q: PreviewQuery) {
    let mut rx = state.events_tx.subscribe();
    let mut interval = tokio::time::interval(Duration::from_millis(match q.interval {
        500 | 2000 | 5000 => q.interval,
        _ => 1000,
    }));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mode = if q.mode.is_empty() { "follow" } else { &q.mode };
    let size = match q.size {
        640 | 1280 | 1600 => q.size,
        _ => 960,
    };
    let mut previous = None;
    let mut unchanged = 0_u32;
    let mut next_capture = Instant::now();
    // Keep receiving control events even when the driver is slow.
    let mut pending = None;
    loop {
        tokio::select! {
            _ = interval.tick(), if mode!="off" && pending.is_none() => {
                if Instant::now()<next_capture {continue;}
                pending=Some(Box::pin(state.gui.preview(mode,q.pid,&q.window,size)));
            }
            result=async {pending.as_mut().unwrap().await}, if pending.is_some()=>{
                pending=None;
                let msg=match result {
                    Ok(frame)=>frame,
                    Err("busy")=>continue,
                    Err(status)=>MonitorWsMessage::PreviewStatus{status:status.into()}
                };
                let cfg=state.config.read().performance;
                if let MonitorWsMessage::Frame{window,data_b64,highlight_point,..}=&msg {
                    let key=(serde_json::to_string(window).unwrap(),*highlight_point);
                    let duplicate=previous.as_ref().is_some_and(|(last,bytes):&(_,String)|last==&key && bytes==data_b64);
                    unchanged=if duplicate {unchanged.saturating_add(1)}else{0};
                    if cfg.adaptive_preview && unchanged>=3 {
                        next_capture=Instant::now()+Duration::from_millis(if unchanged>=6{4750}else{2750});
                    }
                    if duplicate && cfg.skip_duplicates {
                        if socket.send(Message::Ping(Default::default())).await.is_err(){break;}
                        continue;
                    }
                    previous=Some((key,data_b64.clone()));
                }else{previous=None;unchanged=0;}
                if socket.send(Message::Text(serde_json::to_string(&msg).unwrap().into())).await.is_err(){break}
            }
            event = rx.recv() => {
                let Ok(ev)=event else {break};
                if matches!(ev,MonitorWsMessage::StateChanged{..}){previous=None;}
                if matches!(ev,MonitorWsMessage::Request{ref item} if item.operation.starts_with("gui_")) || matches!(ev,MonitorWsMessage::StateChanged{..}) {next_capture=Instant::now();unchanged=0;}
                if let Ok(text) = serde_json::to_string(&ev) {
                    if socket.send(Message::Text(text.into())).await.is_err() {
                        break;
                    }
                }
            }
            msg = socket.recv() => {
                match msg {
                    Some(Ok(Message::Close(_))) | None => break,
                    _ => {}
                }
            }
        }
    }
}

async fn serve_embedded_web(req: Request) -> impl IntoResponse {
    let raw_path = req.uri().path().trim_start_matches('/');
    let lookup = if raw_path.is_empty() {
        "index.html"
    } else {
        raw_path
    };

    if let Some(file) = WebAssets::get(lookup) {
        return asset_response(lookup, file.data.into_owned());
    }
    if let Some(index) = WebAssets::get("index.html") {
        return asset_response("index.html", index.data.into_owned());
    }

    Html(
        r#"<!doctype html><html><body style="font-family:system-ui;padding:2rem">
        <h2>rcua Web Console not built yet</h2>
        <p>Run <code>pnpm --dir web install && pnpm --dir web build</code> and rebuild rcua.</p>
        </body></html>"#,
    )
    .into_response()
}

fn asset_response(path: &str, bytes: Vec<u8>) -> Response {
    let mime = match Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
    {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "application/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        "json" => "application/json",
        "woff2" => "font/woff2",
        _ => "application/octet-stream",
    };
    ([(header::CONTENT_TYPE, mime)], bytes).into_response()
}
