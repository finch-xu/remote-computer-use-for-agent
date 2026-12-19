use anyhow::{anyhow, Result};
use base64::Engine;
use parking_lot::RwLock;
use rcua_platform::resolve_agent_browser_binary;
use rcua_policy::PolicyEngine;
use rcua_process::ProcessManager;
use rcua_protocol::{
    ImageInfo, ImageOptions, Performance, WebActAndObserveRequest, WebActAndObserveResult,
    WebAction, WebCloseRequest, WebInspectKind, WebInspectRequest, WebObserveRequest,
    WebObserveResult, WebOpenRequest,
};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout};
use tokio::sync::Mutex as AsyncMutex;

const AB_MCP_TOOLS: &str = "core,network,state,debug,tabs";
const AB_CALL_TIMEOUT: Duration = Duration::from_secs(45);
const AB_CLOSE_TIMEOUT: Duration = Duration::from_secs(3);
const DEFAULT_WEB_SESSION: &str = "rcua-default";
const MAX_SNAPSHOT_BYTES: usize = 32_000;
const MAX_DIAG_ITEMS: usize = 25;

struct AgentBrowserSession {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl AgentBrowserSession {
    async fn spawn_and_initialize(binary: &PathBuf, next_id: &AtomicU64) -> Result<Self> {
        let mut cmd = tokio::process::Command::new(binary);
        cmd.args(["mcp", "--tools", AB_MCP_TOOLS])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(windows)]
        {
            cmd.creation_flags(rcua_platform::CREATE_NO_WINDOW);
        }

        let mut child = cmd.spawn().map_err(|e| {
            anyhow!(
                "failed to spawn agent-browser mcp ({}): {e}",
                binary.display()
            )
        })?;

        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| anyhow!("failed to capture agent-browser stdin"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| anyhow!("failed to capture agent-browser stdout"))?;
        if let Some(stderr) = child.stderr.take() {
            tokio::spawn(async move {
                let mut lines = BufReader::new(stderr).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    tracing::debug!(target: "agent_browser", "{line}");
                }
            });
        }

        let mut session = Self {
            child,
            stdin,
            stdout: BufReader::new(stdout),
        };

        let init_id = next_id.fetch_add(1, Ordering::Relaxed);
        let init_req = json!({
            "jsonrpc": "2.0",
            "id": init_id,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {
                    "name": "rcua",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }
        });
        session.send_json(&init_req).await?;
        let init_resp = session.read_response_for_id(init_id).await?;
        if let Some(err) = init_resp.get("error") {
            return Err(anyhow!("agent-browser MCP initialize failed: {err}"));
        }

        session
            .send_json(&json!({
                "jsonrpc": "2.0",
                "method": "notifications/initialized",
                "params": {}
            }))
            .await?;

        // Warm tool listing so any incompatible binary surfaces cleanly.
        let list_id = next_id.fetch_add(1, Ordering::Relaxed);
        session
            .send_json(&json!({
                "jsonrpc": "2.0",
                "id": list_id,
                "method": "tools/list",
                "params": {}
            }))
            .await?;
        let _ = session.read_response_for_id(list_id).await?;

        tracing::info!(
            "Initialized persistent agent-browser MCP sidecar: {} (--tools {AB_MCP_TOOLS})",
            binary.display()
        );
        Ok(session)
    }

    async fn send_json(&mut self, msg: &Value) -> Result<()> {
        let mut line = serde_json::to_string(msg)?;
        line.push('\n');
        self.stdin
            .write_all(line.as_bytes())
            .await
            .map_err(|e| anyhow!("failed writing to agent-browser stdin: {e}"))?;
        self.stdin
            .flush()
            .await
            .map_err(|e| anyhow!("failed flushing agent-browser stdin: {e}"))?;
        Ok(())
    }

    async fn read_response_for_id(&mut self, expected_id: u64) -> Result<Value> {
        let mut line = String::new();
        loop {
            line.clear();
            let n = self
                .stdout
                .read_line(&mut line)
                .await
                .map_err(|e| anyhow!("failed reading from agent-browser stdout: {e}"))?;
            if n == 0 {
                let status = self.child.try_wait().ok().flatten();
                return Err(anyhow!(
                    "agent-browser MCP sidecar closed stdout unexpectedly (status: {status:?})"
                ));
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let val: Value = match serde_json::from_str(trimmed) {
                Ok(v) => v,
                Err(err) => {
                    tracing::debug!("ignoring non-JSON line from agent-browser stdout: {err}");
                    continue;
                }
            };
            if val.get("id").and_then(Value::as_u64) == Some(expected_id) {
                return Ok(val);
            }
        }
    }

    async fn shutdown(&mut self) {
        let _ = self.child.kill().await;
    }
}

struct AgentBrowserMcpClient {
    binary: PathBuf,
    next_id: AtomicU64,
    session: AsyncMutex<Option<AgentBrowserSession>>,
    active_sessions: RwLock<HashSet<String>>,
}

impl AgentBrowserMcpClient {
    fn new(binary: PathBuf) -> Self {
        Self {
            binary,
            next_id: AtomicU64::new(1),
            session: AsyncMutex::new(None),
            active_sessions: RwLock::new(HashSet::new()),
        }
    }

    fn track_session(&self, session: &str) {
        self.active_sessions.write().insert(session.to_string());
    }

    fn untrack_session(&self, session: &str) {
        self.active_sessions.write().remove(session);
    }

    fn tracked_sessions(&self) -> Vec<String> {
        self.active_sessions.read().iter().cloned().collect()
    }

    async fn call_tool(&self, tool: &str, arguments: Value) -> Result<Value> {
        self.call_tool_with_timeout(tool, arguments, AB_CALL_TIMEOUT)
            .await
    }

    async fn call_tool_with_timeout(
        &self,
        tool: &str,
        arguments: Value,
        timeout: Duration,
    ) -> Result<Value> {
        let mut guard = self.session.lock().await;

        for attempt in 0..2 {
            if guard.is_none() {
                let spawned = tokio::time::timeout(
                    timeout,
                    AgentBrowserSession::spawn_and_initialize(&self.binary, &self.next_id),
                )
                .await
                .map_err(|_| anyhow!("timed out starting agent-browser mcp sidecar"))??;
                *guard = Some(spawned);
            }

            let req_id = self.next_id.fetch_add(1, Ordering::Relaxed);
            let req = json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "method": "tools/call",
                "params": {
                    "name": tool,
                    "arguments": arguments
                }
            });

            let proc_session = guard.as_mut().expect("session initialized");
            let call_res = tokio::time::timeout(timeout, async {
                proc_session.send_json(&req).await?;
                proc_session.read_response_for_id(req_id).await
            })
            .await;

            match call_res {
                Ok(Ok(mut resp)) => {
                    if let Some(err) = resp.get("error") {
                        return Err(anyhow!("agent-browser MCP error calling '{tool}': {err}"));
                    }
                    let result = resp.get_mut("result").map(Value::take).unwrap_or_default();
                    if result.get("isError").and_then(Value::as_bool) == Some(true) {
                        let msg =
                            extract_text_content(&result).unwrap_or_else(|| result.to_string());
                        return Err(anyhow!("agent-browser '{tool}' failed: {msg}"));
                    }
                    return Ok(result);
                }
                Ok(Err(err)) => {
                    if let Some(mut dead) = guard.take() {
                        dead.shutdown().await;
                    }
                    if attempt == 0 {
                        tracing::warn!(
                            "agent-browser MCP transport error on '{tool}', respawning sidecar once: {err}"
                        );
                        continue;
                    }
                    return Err(err);
                }
                Err(_) => {
                    if let Some(mut hung) = guard.take() {
                        hung.shutdown().await;
                    }
                    return Err(anyhow!(
                        "agent-browser '{tool}' timed out after {}s",
                        timeout.as_secs()
                    ));
                }
            }
        }

        Err(anyhow!("agent-browser '{tool}' failed after respawn retry"))
    }

    async fn shutdown_all(&self) {
        let sessions = self.tracked_sessions();
        for s in &sessions {
            let _ = self
                .call_tool_with_timeout(
                    "agent_browser_close",
                    json!({ "session": s }),
                    AB_CLOSE_TIMEOUT,
                )
                .await;
            self.untrack_session(s);
        }
        let mut guard = self.session.lock().await;
        if let Some(mut proc_session) = guard.take() {
            proc_session.shutdown().await;
        }
    }
}

/// High-level Web & CDP automation engine backed by `vercel-labs/agent-browser` (`mcp` stdio sidecar).
#[derive(Clone)]
pub struct WebEngine {
    policy: Arc<PolicyEngine>,
    processes: ProcessManager,
    performance: Arc<RwLock<Performance>>,
    client: Arc<RwLock<Option<Arc<AgentBrowserMcpClient>>>>,
    unavailable_reason: Arc<RwLock<String>>,
}

impl WebEngine {
    pub fn new(
        policy: Arc<PolicyEngine>,
        processes: ProcessManager,
        configured_path: Option<&str>,
    ) -> Self {
        let (client, reason) = build_client(configured_path);
        Self {
            policy,
            processes,
            performance: Default::default(),
            client: Arc::new(RwLock::new(client)),
            unavailable_reason: Arc::new(RwLock::new(reason)),
        }
    }

    pub fn configure(&self, perf: Performance) {
        if perf.valid() {
            *self.performance.write() = perf;
        }
    }

    pub fn reload(&self, configured_path: Option<&str>) {
        let (next, reason) = build_client(configured_path);
        let old = self.client.write().replace_opt(next);
        *self.unavailable_reason.write() = reason;
        if let Some(old_client) = old {
            tokio::spawn(async move {
                old_client.shutdown_all().await;
            });
        }
    }

    pub fn driver_name(&self) -> String {
        if self.client.read().is_some() {
            "agent-browser (cdp)".to_string()
        } else {
            "agent-browser (not found)".to_string()
        }
    }

    pub async fn kill_all(&self) {
        let active = self.client.read().clone();
        if let Some(client) = active {
            client.shutdown_all().await;
        }
    }

    fn require_client(&self) -> Result<Arc<AgentBrowserMcpClient>> {
        self.client.read().clone().ok_or_else(|| {
            let reason = self.unavailable_reason.read().clone();
            anyhow!("agent-browser unavailable: {reason}")
        })
    }

    pub async fn open(&self, req: WebOpenRequest) -> Result<WebObserveResult> {
        let web_policy = self.policy.validate_web_enabled()?;
        let client = self.require_client()?;
        let session = normalize_session(req.session.as_deref())?;

        let has_attach = req.app_id.as_deref().is_some_and(|s| !s.trim().is_empty())
            || req
                .cdp_target
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty());

        if has_attach {
            let (target, parsed_port, is_managed) =
                self.resolve_cdp_target(req.app_id.as_deref(), req.cdp_target.as_deref())?;
            self.policy
                .validate_web_cdp_attach(parsed_port, is_managed, &target)?;
            client.track_session(&session);
            client
                .call_tool(
                    "agent_browser_connect",
                    json!({
                        "session": session,
                        "target": target,
                    }),
                )
                .await?;
            if let Some(url) = req.url.as_deref().filter(|s| !s.trim().is_empty()) {
                self.policy.validate_web_url(url)?;
                client
                    .call_tool(
                        "agent_browser_open",
                        json!({
                            "session": session,
                            "url": url,
                        }),
                    )
                    .await?;
            }
            self.policy.record_audit(
                "web_open",
                &format!("Attached web session '{session}' to CDP target"),
                true,
                Some(format!("target={target}")),
                None,
            );
        } else {
            let url = req
                .url
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| anyhow!("web_open requires 'url', 'app_id', or 'cdp_target'"))?;
            self.policy.validate_web_url(url)?;
            let headless = if !web_policy.allow_headed {
                true
            } else {
                req.headless.unwrap_or(true)
            };
            client.track_session(&session);
            let mut open_args = json!({
                "session": session,
                "url": url,
                "headless": headless,
            });
            if let Some([w, h]) = req.viewport {
                let _ = client
                    .call_tool(
                        "agent_browser_set_viewport",
                        json!({
                            "session": session,
                            "width": w.clamp(320, 4096),
                            "height": h.clamp(240, 4096),
                        }),
                    )
                    .await;
                open_args["viewport"] = json!({ "width": w, "height": h });
            }
            client
                .call_tool("agent_browser_open", json!({
                    "session": session,
                    "url": open_args["url"],
                    "headless": headless,
                }))
                .await?;
            self.policy.record_audit(
                "web_open",
                &format!("Opened web session '{session}' (headless={headless})"),
                true,
                None,
                None,
            );
        }

        self.observe(WebObserveRequest {
            session: Some(session),
            interactive: true,
            compact: false,
            delta: false,
            selector: None,
            depth: None,
            include_screenshot: req.include_screenshot,
            annotate: req.annotate,
            include_diagnostics: true,
            image: req.image,
        })
        .await
    }

    pub async fn observe(&self, req: WebObserveRequest) -> Result<WebObserveResult> {
        self.policy.validate_web_enabled()?;
        let client = self.require_client()?;
        let session = normalize_session(req.session.as_deref())?;
        client.track_session(&session);

        let url = client
            .call_tool("agent_browser_get_url", json!({ "session": session }))
            .await
            .ok()
            .and_then(|v| extract_string_field(&v, &["url", "data"]));
        let title = client
            .call_tool("agent_browser_get_title", json!({ "session": session }))
            .await
            .ok()
            .and_then(|v| extract_string_field(&v, &["title", "data"]));

        let mut snap_args = json!({
            "session": session,
            "interactive": req.interactive,
            "compact": req.compact,
            "delta": req.delta,
        });
        if let Some(sel) = req.selector.as_deref().filter(|s| !s.trim().is_empty()) {
            snap_args["selector"] = json!(sel);
        }
        if let Some(depth) = req.depth {
            snap_args["depth"] = json!(depth);
        }
        let snapshot = client
            .call_tool("agent_browser_snapshot", snap_args)
            .await
            .ok()
            .and_then(|v| extract_text_content(&v))
            .map(|t| truncate_utf8(&t, MAX_SNAPSHOT_BYTES));

        let (console_errors, failed_requests) = if req.include_diagnostics {
            let errs = collect_console_errors(&client, &session).await;
            let net = collect_failed_requests(&client, &session).await;
            (errs, net)
        } else {
            (Vec::new(), Vec::new())
        };

        let (screenshot_mime, screenshot_b64, image_info) = if req.include_screenshot {
            let perf = *self.performance.read();
            match capture_and_encode_screenshot(
                &client,
                &session,
                req.annotate,
                perf,
                req.image,
            )
            .await
            {
                Ok((mime, b64, info)) => (Some(mime), Some(b64), Some(info)),
                Err(err) => {
                    tracing::warn!("agent-browser screenshot capture failed: {err}");
                    (None, None, None)
                }
            }
        } else {
            (None, None, None)
        };

        Ok(WebObserveResult {
            driver: self.driver_name(),
            session,
            url,
            title,
            snapshot,
            console_errors,
            failed_requests,
            image_info,
            screenshot_mime,
            screenshot_b64,
        })
    }

    pub async fn act_and_observe(
        &self,
        req: WebActAndObserveRequest,
    ) -> Result<WebActAndObserveResult> {
        self.policy.validate_web_enabled()?;
        let client = self.require_client()?;
        let session = normalize_session(req.session.as_deref())?;
        client.track_session(&session);

        let mut last_action_output: Option<String> = None;
        for action in &req.actions {
            self.policy.ensure_active()?;
            if let Some(out) = self.exec_action(&client, &session, action).await? {
                last_action_output = Some(out);
            }
        }

        self.policy.record_audit(
            "web_act",
            &format!(
                "Executed {} web action(s) in session '{session}'",
                req.actions.len()
            ),
            true,
            None,
            None,
        );

        let obs = if req.include_snapshot || req.include_screenshot || req.include_diagnostics {
            let mut result = self
                .observe(WebObserveRequest {
                    session: Some(session.clone()),
                    interactive: true,
                    compact: false,
                    delta: req.delta,
                    selector: None,
                    depth: None,
                    include_screenshot: req.include_screenshot,
                    annotate: req.annotate,
                    include_diagnostics: req.include_diagnostics,
                    image: req.image,
                })
                .await?;
            if !req.include_snapshot {
                result.snapshot = None;
            }
            Some(result)
        } else {
            None
        };

        Ok(WebActAndObserveResult {
            driver: self.driver_name(),
            session,
            actions_executed: req.actions.len(),
            last_action_output,
            url: obs.as_ref().and_then(|o| o.url.clone()),
            title: obs.as_ref().and_then(|o| o.title.clone()),
            snapshot: obs.as_ref().and_then(|o| o.snapshot.clone()),
            console_errors: obs
                .as_ref()
                .map(|o| o.console_errors.clone())
                .unwrap_or_default(),
            failed_requests: obs
                .as_ref()
                .map(|o| o.failed_requests.clone())
                .unwrap_or_default(),
            image_info: obs.as_ref().and_then(|o| o.image_info.clone()),
            screenshot_mime: obs.as_ref().and_then(|o| o.screenshot_mime.clone()),
            screenshot_b64: obs.as_ref().and_then(|o| o.screenshot_b64.clone()),
        })
    }

    async fn exec_action(
        &self,
        client: &AgentBrowserMcpClient,
        session: &str,
        action: &WebAction,
    ) -> Result<Option<String>> {
        match action {
            WebAction::Open { url } => {
                self.policy.validate_web_url(url)?;
                client
                    .call_tool(
                        "agent_browser_open",
                        json!({ "session": session, "url": url }),
                    )
                    .await?;
                Ok(None)
            }
            WebAction::Click { selector, double } => {
                let tool = if *double {
                    "agent_browser_dblclick"
                } else {
                    "agent_browser_click"
                };
                client
                    .call_tool(tool, json!({ "session": session, "selector": selector }))
                    .await?;
                Ok(None)
            }
            WebAction::Fill { selector, text } => {
                client
                    .call_tool(
                        "agent_browser_fill",
                        json!({ "session": session, "selector": selector, "text": text }),
                    )
                    .await?;
                Ok(None)
            }
            WebAction::Type {
                selector,
                text,
                clear,
                delay_ms,
            } => {
                let mut args = json!({
                    "session": session,
                    "selector": selector,
                    "text": text,
                    "clear": clear,
                });
                if let Some(d) = delay_ms {
                    args["delayMs"] = json!(d);
                }
                client.call_tool("agent_browser_type", args).await?;
                Ok(None)
            }
            WebAction::Press { key } => {
                client
                    .call_tool(
                        "agent_browser_press",
                        json!({ "session": session, "key": key }),
                    )
                    .await?;
                Ok(None)
            }
            WebAction::Hover { selector } => {
                client
                    .call_tool(
                        "agent_browser_hover",
                        json!({ "session": session, "selector": selector }),
                    )
                    .await?;
                Ok(None)
            }
            WebAction::Select { selector, values } => {
                client
                    .call_tool(
                        "agent_browser_select",
                        json!({ "session": session, "selector": selector, "values": values }),
                    )
                    .await?;
                Ok(None)
            }
            WebAction::Check { selector, checked } => {
                let tool = if *checked {
                    "agent_browser_check"
                } else {
                    "agent_browser_uncheck"
                };
                client
                    .call_tool(tool, json!({ "session": session, "selector": selector }))
                    .await?;
                Ok(None)
            }
            WebAction::Scroll {
                selector,
                direction,
                amount,
            } => {
                if let Some(sel) = selector.as_deref().filter(|s| !s.trim().is_empty()) {
                    if direction.is_none() {
                        client
                            .call_tool(
                                "agent_browser_scroll_into_view",
                                json!({ "session": session, "selector": sel }),
                            )
                            .await?;
                        return Ok(None);
                    }
                }
                let mut args = json!({
                    "session": session,
                    "direction": direction.as_deref().unwrap_or("down"),
                });
                if let Some(px) = amount {
                    args["pixels"] = json!(px);
                }
                if let Some(sel) = selector.as_deref().filter(|s| !s.trim().is_empty()) {
                    args["selector"] = json!(sel);
                }
                client.call_tool("agent_browser_scroll", args).await?;
                Ok(None)
            }
            WebAction::WaitFor {
                selector,
                text,
                url,
                ms,
            } => {
                if let Some(sel) = selector.as_deref().filter(|s| !s.trim().is_empty()) {
                    client
                        .call_tool(
                            "agent_browser_wait_for_selector",
                            json!({ "session": session, "selector": sel }),
                        )
                        .await?;
                } else if let Some(t) = text.as_deref().filter(|s| !s.trim().is_empty()) {
                    client
                        .call_tool(
                            "agent_browser_wait_for_text",
                            json!({ "session": session, "text": t }),
                        )
                        .await?;
                } else if let Some(u) = url.as_deref().filter(|s| !s.trim().is_empty()) {
                    client
                        .call_tool(
                            "agent_browser_wait_for_url",
                            json!({ "session": session, "pattern": u }),
                        )
                        .await?;
                } else {
                    let wait = ms.unwrap_or(500).min(30_000);
                    client
                        .call_tool(
                            "agent_browser_wait_ms",
                            json!({ "session": session, "ms": wait }),
                        )
                        .await?;
                }
                Ok(None)
            }
            WebAction::Eval { script } => {
                let res = client
                    .call_tool(
                        "agent_browser_eval",
                        json!({ "session": session, "script": script }),
                    )
                    .await?;
                Ok(extract_text_content(&res))
            }
            WebAction::CookiesSet {
                name,
                value,
                url,
                domain,
            } => {
                let mut args = json!({
                    "session": session,
                    "name": name,
                    "value": value,
                });
                if let Some(u) = url {
                    args["url"] = json!(u);
                }
                if let Some(d) = domain {
                    args["domain"] = json!(d);
                }
                client.call_tool("agent_browser_cookies_set", args).await?;
                Ok(None)
            }
            WebAction::StorageSet {
                storage_type,
                key,
                value,
            } => {
                client
                    .call_tool(
                        "agent_browser_storage_set",
                        json!({
                            "session": session,
                            "storageType": storage_type,
                            "key": key,
                            "value": value,
                        }),
                    )
                    .await?;
                Ok(None)
            }
            WebAction::Dialog {
                accept,
                prompt_text,
            } => {
                if *accept {
                    let mut args = json!({ "session": session });
                    if let Some(pt) = prompt_text {
                        args["text"] = json!(pt);
                    }
                    client
                        .call_tool("agent_browser_dialog_accept", args)
                        .await?;
                } else {
                    client
                        .call_tool(
                            "agent_browser_dialog_dismiss",
                            json!({ "session": session }),
                        )
                        .await?;
                }
                Ok(None)
            }
            WebAction::Navigate { action } => {
                let tool = match action.trim().to_ascii_lowercase().as_str() {
                    "back" => "agent_browser_back",
                    "forward" => "agent_browser_forward",
                    "reload" | "refresh" => "agent_browser_reload",
                    other => return Err(anyhow!("unsupported navigate action: '{other}'")),
                };
                client.call_tool(tool, json!({ "session": session })).await?;
                Ok(None)
            }
            WebAction::TabSwitch { tab } => {
                client
                    .call_tool(
                        "agent_browser_tab_switch",
                        json!({ "session": session, "tab": tab }),
                    )
                    .await?;
                Ok(None)
            }
        }
    }

    pub async fn inspect(&self, req: WebInspectRequest) -> Result<Value> {
        self.policy.validate_web_enabled()?;
        let client = self.require_client()?;
        let session = normalize_session(req.session.as_deref())?;
        client.track_session(&session);

        let result = match req.kind {
            WebInspectKind::NetworkRequests => {
                let mut args = json!({ "session": session, "clear": req.clear });
                if let Some(f) = req.filter {
                    args["filter"] = json!(f);
                }
                if let Some(s) = req.status {
                    args["status"] = json!(s);
                }
                if let Some(m) = req.method {
                    args["method"] = json!(m);
                }
                client
                    .call_tool("agent_browser_network_requests", args)
                    .await?
            }
            WebInspectKind::NetworkRequest => {
                let request_id = req
                    .request_id
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .ok_or_else(|| anyhow!("network_request inspect requires 'request_id'"))?;
                client
                    .call_tool(
                        "agent_browser_network_request",
                        json!({ "session": session, "requestId": request_id }),
                    )
                    .await?
            }
            WebInspectKind::Console => {
                client
                    .call_tool(
                        "agent_browser_console",
                        json!({ "session": session, "clear": req.clear }),
                    )
                    .await?
            }
            WebInspectKind::Errors => {
                client
                    .call_tool(
                        "agent_browser_errors",
                        json!({ "session": session, "clear": req.clear }),
                    )
                    .await?
            }
            WebInspectKind::Cookies => {
                client
                    .call_tool("agent_browser_cookies_get", json!({ "session": session }))
                    .await?
            }
            WebInspectKind::Storage => {
                let mut args = json!({
                    "session": session,
                    "storageType": req.storage_type.as_deref().unwrap_or("local"),
                });
                if let Some(k) = req.key {
                    args["key"] = json!(k);
                }
                client.call_tool("agent_browser_storage_get", args).await?
            }
            WebInspectKind::Tabs => {
                client
                    .call_tool("agent_browser_tab_list", json!({ "session": session }))
                    .await?
            }
            WebInspectKind::Vitals => {
                client
                    .call_tool("agent_browser_vitals", json!({ "session": session }))
                    .await?
            }
            WebInspectKind::A11yAudit => {
                client
                    .call_tool("agent_browser_a11y", json!({ "session": session }))
                    .await?
            }
            WebInspectKind::Eval => {
                let script = req
                    .script
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .ok_or_else(|| anyhow!("eval inspect requires 'script'"))?;
                client
                    .call_tool(
                        "agent_browser_eval",
                        json!({ "session": session, "script": script }),
                    )
                    .await?
            }
        };

        Ok(json!({
            "driver": self.driver_name(),
            "session": session,
            "kind": req.kind,
            "data": extract_structured_or_text(&result),
        }))
    }

    pub async fn close(&self, req: WebCloseRequest) -> Result<Value> {
        self.policy.ensure_active()?;
        let client = self.require_client()?;
        let mut closed = Vec::new();
        if req.all {
            for s in client.tracked_sessions() {
                let _ = client
                    .call_tool_with_timeout(
                        "agent_browser_close",
                        json!({ "session": s }),
                        AB_CLOSE_TIMEOUT,
                    )
                    .await;
                client.untrack_session(&s);
                closed.push(s);
            }
        } else {
            let s = normalize_session(req.session.as_deref())?;
            let _ = client
                .call_tool_with_timeout(
                    "agent_browser_close",
                    json!({ "session": s }),
                    AB_CLOSE_TIMEOUT,
                )
                .await;
            client.untrack_session(&s);
            closed.push(s);
        }
        self.policy.record_audit(
            "web_close",
            &format!("Closed {} web session(s)", closed.len()),
            true,
            None,
            None,
        );
        Ok(json!({ "closed_sessions": closed }))
    }

    fn resolve_cdp_target(
        &self,
        app_id: Option<&str>,
        cdp_target: Option<&str>,
    ) -> Result<(String, Option<u16>, bool)> {
        if let Some(id) = app_id.map(str::trim).filter(|s| !s.is_empty()) {
            let proc_info = self
                .processes
                .get_process(id)
                .ok_or_else(|| anyhow!("unknown app_id: '{id}'"))?;
            let port = proc_info.cdp_port.ok_or_else(|| {
                anyhow!(
                    "app '{id}' was not launched with enable_cdp=true (no CDP port registered)"
                )
            })?;
            return Ok((port.to_string(), Some(port), true));
        }

        let raw = cdp_target
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow!("missing cdp_target"))?;
        let parsed_port = extract_port_from_cdp_target(raw);
        let is_managed = parsed_port.is_some_and(|p| {
            self.processes
                .list_processes()
                .iter()
                .any(|info| info.running && info.cdp_port == Some(p))
        });
        Ok((raw.to_string(), parsed_port, is_managed))
    }
}

trait ReplaceOpt<T> {
    fn replace_opt(&mut self, next: Option<T>) -> Option<T>;
}

impl<T> ReplaceOpt<T> for Option<T> {
    fn replace_opt(&mut self, next: Option<T>) -> Option<T> {
        std::mem::replace(self, next)
    }
}

fn build_client(configured_path: Option<&str>) -> (Option<Arc<AgentBrowserMcpClient>>, String) {
    if let Some(bin) = resolve_agent_browser_binary(configured_path) {
        tracing::info!("Using agent-browser binary: {}", bin.display());
        (
            Some(Arc::new(AgentBrowserMcpClient::new(bin))),
            String::new(),
        )
    } else {
        let reason = match configured_path.map(str::trim).filter(|s| !s.is_empty()) {
            Some(path) => format!(
                "Configured agent-browser binary was not found at '{path}'. Verify the path in Host Permissions or leave it empty to auto-detect."
            ),
            None => {
                #[cfg(windows)]
                {
                    "agent-browser.exe was not found next to rcua.exe or in PATH. Install via `npm i -g agent-browser` or set its path in Host Permissions.".to_string()
                }
                #[cfg(not(windows))]
                {
                    "agent-browser binary was not found next to rcua or in PATH. Install via `npm i -g agent-browser` or `brew install agent-browser`, or set its path in Host Permissions.".to_string()
                }
            }
        };
        tracing::info!("agent-browser binary not found; Web/CDP testing disabled until installed");
        (None, reason)
    }
}

fn normalize_session(raw: Option<&str>) -> Result<String> {
    let name = raw
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_WEB_SESSION);
    if name.len() > 48
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(anyhow!(
            "invalid web session name '{name}': use 1..48 ASCII alphanumeric, '-', or '_' characters"
        ));
    }
    Ok(name.to_string())
}

fn extract_port_from_cdp_target(raw: &str) -> Option<u16> {
    if let Ok(port) = raw.parse::<u16>() {
        return Some(port);
    }
    let after_scheme = raw.split_once("://").map(|(_, rest)| rest).unwrap_or(raw);
    let authority = after_scheme.split('/').next().unwrap_or(after_scheme);
    let (_, port_str) = authority.rsplit_once(':')?;
    port_str.parse::<u16>().ok()
}

async fn collect_console_errors(client: &AgentBrowserMcpClient, session: &str) -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(val) = client
        .call_tool("agent_browser_errors", json!({ "session": session }))
        .await
    {
        push_error_lines(&val, &mut out, false);
    }
    if out.len() < MAX_DIAG_ITEMS {
        if let Ok(val) = client
            .call_tool("agent_browser_console", json!({ "session": session }))
            .await
        {
            push_error_lines(&val, &mut out, true);
        }
    }
    out.truncate(MAX_DIAG_ITEMS);
    out
}

fn push_error_lines(val: &Value, out: &mut Vec<String>, filter_severity: bool) {
    let Some(text) = extract_text_content(val) else {
        return;
    };
    if let Ok(parsed) = serde_json::from_str::<Value>(&text) {
        let arr = parsed
            .as_array()
            .or_else(|| parsed.get("errors").and_then(Value::as_array))
            .or_else(|| parsed.get("messages").and_then(Value::as_array))
            .or_else(|| parsed.get("data").and_then(Value::as_array));
        if let Some(items) = arr {
            for item in items {
                let line = if let Some(s) = item.as_str() {
                    s.to_string()
                } else {
                    let level = item
                        .get("type")
                        .or_else(|| item.get("level"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    if filter_severity
                        && !matches!(level.to_ascii_lowercase().as_str(), "error" | "warn" | "warning")
                    {
                        continue;
                    }
                    let msg = item
                        .get("text")
                        .or_else(|| item.get("message"))
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    if msg.is_empty() {
                        continue;
                    }
                    if level.is_empty() {
                        msg.to_string()
                    } else {
                        format!("[{level}] {msg}")
                    }
                };
                if !line.trim().is_empty() && !out.contains(&line) {
                    out.push(truncate_utf8(&line, 400));
                }
            }
            return;
        }
    }
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("no errors") {
            continue;
        }
        if filter_severity {
            let lower = trimmed.to_ascii_lowercase();
            if !lower.contains("error") && !lower.contains("exception") && !lower.contains("failed")
            {
                continue;
            }
        }
        let s = truncate_utf8(trimmed, 400);
        if !out.contains(&s) {
            out.push(s);
        }
    }
}

async fn collect_failed_requests(client: &AgentBrowserMcpClient, session: &str) -> Vec<Value> {
    let Ok(val) = client
        .call_tool(
            "agent_browser_network_requests",
            json!({ "session": session }),
        )
        .await
    else {
        return Vec::new();
    };
    let parsed = extract_structured_or_text(&val);
    let items = parsed
        .as_array()
        .or_else(|| parsed.pointer("/data/requests").and_then(Value::as_array))
        .or_else(|| parsed.get("requests").and_then(Value::as_array))
        .or_else(|| parsed.get("data").and_then(Value::as_array));
    let mut failed = Vec::new();
    if let Some(list) = items {
        for req in list {
            let status = req
                .get("status")
                .or_else(|| req.get("statusCode"))
                .and_then(Value::as_u64);
            let is_failed = status.is_some_and(|s| s >= 400)
                || req.get("failed").and_then(Value::as_bool) == Some(true)
                || req.get("error").is_some_and(|e| !e.is_null());
            if is_failed {
                failed.push(json!({
                    "id": req.get("id").or_else(|| req.get("requestId")),
                    "method": req.get("method"),
                    "url": req.get("url"),
                    "status": status,
                    "error": req.get("error"),
                }));
                if failed.len() >= MAX_DIAG_ITEMS {
                    break;
                }
            }
        }
    }
    failed
}

async fn capture_and_encode_screenshot(
    client: &AgentBrowserMcpClient,
    session: &str,
    annotate: bool,
    perf: Performance,
    opts: ImageOptions,
) -> Result<(String, String, ImageInfo)> {
    let result = client
        .call_tool(
            "agent_browser_screenshot",
            json!({
                "session": session,
                "annotate": annotate,
                "format": "png",
            }),
        )
        .await?;

    let raw_bytes = if let Some(b64) = result
        .get("content")
        .and_then(Value::as_array)
        .and_then(|arr| {
            arr.iter()
                .filter(|c| c.get("type").and_then(Value::as_str) == Some("image"))
                .find_map(|c| c.get("data").and_then(Value::as_str))
        }) {
        base64::engine::general_purpose::STANDARD
            .decode(b64)
            .map_err(|e| anyhow!("failed decoding base64 screenshot from agent-browser: {e}"))?
    } else if let Some(path) = extract_string_field(&result, &["path", "file", "data"])
        .filter(|p| std::path::Path::new(p).is_file())
    {
        std::fs::read(&path)?
    } else {
        return Err(anyhow!("agent-browser screenshot did not return image data"));
    };

    tokio::task::spawn_blocking(move || rcua_gui::encode_image_with_plan(perf, opts, &raw_bytes))
        .await?
}

fn extract_text_content(result: &Value) -> Option<String> {
    let parts: Vec<&str> = result
        .get("content")
        .and_then(Value::as_array)?
        .iter()
        .filter(|c| c.get("type").and_then(Value::as_str) == Some("text"))
        .filter_map(|c| c.get("text").and_then(Value::as_str))
        .filter(|s| !s.trim().is_empty())
        .collect();
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("\n"))
    }
}

fn extract_structured_or_text(result: &Value) -> Value {
    if let Some(sc) = result.get("structuredContent").filter(|v| !v.is_null()) {
        return sc.clone();
    }
    if let Some(text) = extract_text_content(result) {
        if let Ok(parsed) = serde_json::from_str::<Value>(&text) {
            return parsed;
        }
        return Value::String(text);
    }
    Value::Null
}

fn extract_string_field(result: &Value, keys: &[&str]) -> Option<String> {
    if let Some(sc) = result.get("structuredContent") {
        for k in keys {
            if let Some(s) = sc.get(*k).and_then(Value::as_str) {
                return Some(s.to_string());
            }
        }
    }
    let text = extract_text_content(result)?;
    if let Ok(parsed) = serde_json::from_str::<Value>(&text) {
        for k in keys {
            if let Some(s) = parsed.get(*k).and_then(Value::as_str) {
                return Some(s.to_string());
            }
            if let Some(s) = parsed.pointer(&format!("/data/{k}")).and_then(Value::as_str) {
                return Some(s.to_string());
            }
        }
    }
    Some(text.trim().to_string())
}

fn truncate_utf8(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    if let Some(nl) = s[..end].rfind('\n') {
        if nl >= max_bytes / 2 {
            end = nl;
        }
    }
    format!("{}...[truncated]", &s[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_validation_and_cdp_port_parsing() {
        assert_eq!(normalize_session(None).unwrap(), DEFAULT_WEB_SESSION);
        assert_eq!(normalize_session(Some("e2e_run-1")).unwrap(), "e2e_run-1");
        assert!(normalize_session(Some("../bad")).is_err());
        assert_eq!(extract_port_from_cdp_target("9222"), Some(9222));
        assert_eq!(
            extract_port_from_cdp_target("http://127.0.0.1:9333/json"),
            Some(9333)
        );
        assert_eq!(
            extract_port_from_cdp_target("ws://localhost:9444/devtools/browser/abc"),
            Some(9444)
        );
    }

    #[test]
    fn parses_console_errors_and_failed_requests() {
        let mut errs = Vec::new();
        push_error_lines(
            &json!({
                "content": [{
                    "type": "text",
                    "text": r#"[{"level":"error","text":"Uncaught TypeError"},{"level":"log","text":"ok"}]"#
                }]
            }),
            &mut errs,
            true,
        );
        assert_eq!(errs, vec!["[error] Uncaught TypeError"]);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn mock_agent_browser_mcp_sidecar_roundtrip() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let script_path = dir.path().join("mock-agent-browser");
        let log_path = dir.path().join("args.log");
        let script = format!(
            r#"#!/usr/bin/env python3
import json, sys
with open({log:?}, "a") as f:
    f.write(" ".join(sys.argv[1:]) + "\n")
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    mid = msg.get("id")
    method = msg.get("method")
    if method == "initialize":
        resp = {{"jsonrpc":"2.0","id":mid,"result":{{"protocolVersion":"2025-06-18","capabilities":{{}},"serverInfo":{{"name":"mock-ab","version":"0.45.1"}}}}}}
    elif method == "tools/list":
        resp = {{"jsonrpc":"2.0","id":mid,"result":{{"tools":[]}}}}
    elif method == "tools/call":
        name = msg["params"]["name"]
        args = msg["params"]["arguments"]
        if name == "agent_browser_get_url":
            txt = "http://127.0.0.1:3000/"
        elif name == "agent_browser_get_title":
            txt = "Demo App"
        elif name == "agent_browser_snapshot":
            txt = '- button "Submit" [ref=e1]'
        elif name == "agent_browser_errors":
            txt = '[{{"level":"error","text":"Boom"}}]'
        elif name == "agent_browser_console":
            txt = '[]'
        elif name == "agent_browser_network_requests":
            txt = '[{{"id":"r1","method":"GET","url":"/api/fail","status":500}}]'
        elif name == "agent_browser_fill":
            assert args["selector"] == "@e1"
            txt = "filled"
        else:
            txt = "ok"
        resp = {{"jsonrpc":"2.0","id":mid,"result":{{"content":[{{"type":"text","text":txt}}]}}}}
    else:
        continue
    sys.stdout.write(json.dumps(resp) + "\n")
    sys.stdout.flush()
"#,
            log = log_path.to_string_lossy()
        );
        std::fs::write(&script_path, script).unwrap();
        let mut perms = std::fs::metadata(&script_path).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&script_path, perms).unwrap();

        if rcua_platform::find_in_path("python3").is_none() {
            return;
        }

        let policy = Arc::new(PolicyEngine::new(Default::default()));
        let procs = ProcessManager::new(policy.clone());
        let engine = WebEngine::new(policy, procs, Some(&script_path.to_string_lossy()));

        let opened = engine
            .open(WebOpenRequest {
                url: Some("http://127.0.0.1:3000/".into()),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(opened.url.as_deref(), Some("http://127.0.0.1:3000/"));
        assert_eq!(opened.title.as_deref(), Some("Demo App"));
        assert!(opened.snapshot.as_deref().unwrap().contains("ref=e1"));
        assert_eq!(opened.console_errors, vec!["[error] Boom"]);
        assert_eq!(opened.failed_requests.len(), 1);
        assert_eq!(opened.failed_requests[0]["status"], 500);

        let acted = engine
            .act_and_observe(WebActAndObserveRequest {
                session: None,
                actions: vec![WebAction::Fill {
                    selector: "@e1".into(),
                    text: "hello".into(),
                }],
                include_snapshot: true,
                delta: false,
                include_screenshot: false,
                annotate: false,
                include_diagnostics: true,
                image: ImageOptions::default(),
            })
            .await
            .unwrap();
        assert_eq!(acted.actions_executed, 1);

        let argv_log = std::fs::read_to_string(&log_path).unwrap();
        assert!(argv_log.contains("mcp --tools core,network,state,debug,tabs"));

        engine.kill_all().await;
    }
}
