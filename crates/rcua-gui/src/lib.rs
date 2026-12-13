mod imaging;
use anyhow::{anyhow, Result};
use async_trait::async_trait;
use base64::Engine;
use image::{imageops::FilterType, DynamicImage, ImageFormat, Rgba, RgbaImage};
pub use imaging::measure;
use imaging::{phase, Plan};
use parking_lot::RwLock;
use rcua_platform::resolve_cua_driver_binary;
use rcua_policy::PolicyEngine;
use rcua_process::ProcessManager;
use rcua_protocol::Performance;
use rcua_protocol::{
    GuiActAndObserveRequest, GuiActAndObserveResult, GuiAction, GuiObserveRequest,
    GuiObserveResult, GuiWaitCondition, GuiWaitRequest, GuiWaitResult, WindowBounds, WindowInfo,
};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::io::Cursor;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout};
use tokio::sync::Mutex as AsyncMutex;

const FLIGHT_RECORDER_MAX_FRAMES: usize = 6;
const CUA_SESSION_NAME: &str = "rcua";
const CUA_MCP_CALL_TIMEOUT: Duration = Duration::from_secs(30);
const A11Y_TREE_MAX_BYTES: usize = 12_000;

pub struct RawObservation {
    pub image: Option<RgbaImage>,
    pub a11y_tree: Option<String>,
    pub window: Option<WindowInfo>,
}

#[async_trait]
pub trait GuiDriver: Send + Sync {
    fn name(&self) -> &str;
    async fn list_windows(&self, filter_pid: Option<u32>) -> Result<Vec<WindowInfo>>;
    async fn observe_raw(
        &self,
        window: Option<&WindowInfo>,
        include_screenshot: bool,
        include_a11y: bool,
        max_dimension: u32,
    ) -> Result<RawObservation>;
    async fn capture_rgba(
        &self,
        window: Option<&WindowInfo>,
        max_dimension: u32,
    ) -> Result<(RgbaImage, Option<WindowInfo>)>;
    async fn preview_image(
        &self,
        window: Option<&WindowInfo>,
        size: u32,
        quality: u8,
    ) -> Result<(String, String, u32, u32)> {
        let (img, _) = self.capture_rgba(window, size).await?;
        tokio::task::spawn_blocking(move || encode_jpeg_preview(img, size, quality)).await?
    }
    async fn accessibility_tree(&self, window: Option<&WindowInfo>) -> Result<Option<String>>;
    async fn perform_action(
        &self,
        action: &GuiAction,
        window: Option<&WindowInfo>,
    ) -> Result<Option<(i32, i32)>>;
}

/// Placeholder driver used when `cua-driver` binary is not installed/bundled.
/// Never falls back to physical mouse-stealing input (`enigo`); always surfaces an actionable error.
pub struct UnavailableCuaDriver {
    reason: String,
}

impl UnavailableCuaDriver {
    pub fn new(configured_path: Option<&str>) -> Self {
        let detail = match configured_path.map(str::trim).filter(|s| !s.is_empty()) {
            Some(path) => format!(
                "Configured cua-driver binary was not found at '{path}'. Verify the path in Host Permissions or leave it empty to auto-detect the bundled sidecar."
            ),
            None => {
                #[cfg(windows)]
                {
                    "cua-driver.exe was not found next to rcua.exe, in %LOCALAPPDATA%\\Programs\\Cua\\cua-driver\\bin, or in PATH. Reinstall the full rcua Windows bundle or install cua-driver via `irm https://cua.ai/driver/install.ps1 | iex`.".to_string()
                }
                #[cfg(not(windows))]
                {
                    "cua-driver binary was not found next to rcua or in PATH. Install cua-driver via `/bin/bash -c \"$(curl -fsSL https://cua.ai/driver/install.sh)\"` or set its path in Host Permissions.".to_string()
                }
            }
        };
        Self { reason: detail }
    }

    fn err(&self) -> anyhow::Error {
        anyhow!(
            "cua-driver unavailable (background CUA mode only): {}",
            self.reason
        )
    }
}

#[async_trait]
impl GuiDriver for UnavailableCuaDriver {
    fn name(&self) -> &str {
        "cua-driver (not found)"
    }

    async fn list_windows(&self, _filter_pid: Option<u32>) -> Result<Vec<WindowInfo>> {
        Err(self.err())
    }

    async fn observe_raw(
        &self,
        _window: Option<&WindowInfo>,
        _include_screenshot: bool,
        _include_a11y: bool,
        _max_dimension: u32,
    ) -> Result<RawObservation> {
        Err(self.err())
    }

    async fn capture_rgba(
        &self,
        _window: Option<&WindowInfo>,
        _max_dimension: u32,
    ) -> Result<(RgbaImage, Option<WindowInfo>)> {
        Err(self.err())
    }

    async fn accessibility_tree(&self, _window: Option<&WindowInfo>) -> Result<Option<String>> {
        Err(self.err())
    }

    async fn perform_action(
        &self,
        _action: &GuiAction,
        _window: Option<&WindowInfo>,
    ) -> Result<Option<(i32, i32)>> {
        Err(self.err())
    }
}

struct CuaMcpSession {
    tools: Value,
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl CuaMcpSession {
    async fn spawn_and_initialize(binary: &PathBuf, next_id: &AtomicU64) -> Result<Self> {
        let mut cmd = tokio::process::Command::new(binary);
        cmd.arg("mcp")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(windows)]
        {
            cmd.creation_flags(rcua_platform::CREATE_NO_WINDOW);
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| anyhow!("failed to spawn cua-driver mcp ({}): {e}", binary.display()))?;

        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| anyhow!("failed to capture cua-driver stdin"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| anyhow!("failed to capture cua-driver stdout"))?;
        if let Some(stderr) = child.stderr.take() {
            tokio::spawn(async move {
                let mut lines = BufReader::new(stderr).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    tracing::debug!(target: "cua_driver", "{line}");
                }
            });
        }

        let mut session = Self {
            tools: Value::Null,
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
            return Err(anyhow!("cua-driver MCP initialize failed: {err}"));
        }

        // Send standard MCP initialized notification (no response expected).
        let notif = json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized",
            "params": {}
        });
        session.send_json(&notif).await?;
        let id = next_id.fetch_add(1, Ordering::Relaxed);
        session
            .send_json(&json!({"jsonrpc":"2.0","id":id,"method":"tools/list","params":{}}))
            .await?;
        let mut response = session.read_response_for_id(id).await?;
        session.tools = response
            .pointer_mut("/result/tools")
            .map(Value::take)
            .unwrap_or_default();
        tracing::info!(
            "Initialized persistent cua-driver MCP sidecar: {}",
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
            .map_err(|e| anyhow!("failed writing to cua-driver stdin: {e}"))?;
        self.stdin
            .flush()
            .await
            .map_err(|e| anyhow!("failed flushing cua-driver stdin: {e}"))?;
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
                .map_err(|e| anyhow!("failed reading from cua-driver stdout: {e}"))?;
            if n == 0 {
                let status = self.child.try_wait().ok().flatten();
                return Err(anyhow!(
                    "cua-driver MCP sidecar closed stdout unexpectedly (status: {status:?})"
                ));
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let val: Value = match serde_json::from_str(trimmed) {
                Ok(v) => v,
                Err(err) => {
                    tracing::debug!("ignoring non-JSON line from cua-driver stdout: {err}");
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

/// Persistent stdio JSON-RPC 2.0 client talking to `cua-driver mcp`.
/// Keeping a single child process alive preserves `element_token` snapshots, session state,
/// and the background agent cursor overlay while avoiding per-call process spawn overhead.
struct CuaMcpClient {
    preview: bool,
    binary: PathBuf,
    next_id: AtomicU64,
    session: AsyncMutex<Option<CuaMcpSession>>,
}

impl CuaMcpClient {
    fn new(binary: PathBuf) -> Self {
        Self {
            binary,
            preview: false,
            next_id: AtomicU64::new(1),
            session: AsyncMutex::new(None),
        }
    }

    async fn call_tool(&self, tool: &str, arguments: Value) -> Result<Value> {
        let mut guard = self.session.lock().await;

        for attempt in 0..2 {
            if guard.is_none() {
                let spawned = tokio::time::timeout(
                    CUA_MCP_CALL_TIMEOUT,
                    CuaMcpSession::spawn_and_initialize(&self.binary, &self.next_id),
                )
                .await
                .map_err(|_| anyhow!("timed out starting cua-driver mcp sidecar"))??;
                *guard = Some(spawned);
            }

            let mut arguments = arguments.clone();
            if self.preview && arguments.get("session").is_some() {
                arguments["session"] = json!("rcua-preview");
            }
            if matches!(tool, "get_window_state" | "get_desktop_state") {
                let schema = guard
                    .as_ref()
                    .unwrap()
                    .tools
                    .as_array()
                    .and_then(|list| list.iter().find(|v| v["name"] == tool))
                    .and_then(|v| v.pointer("/inputSchema/properties"));
                let supports = |key: &str| schema.is_some_and(|s| s.get(key).is_some());
                if !supports("include_screenshot") {
                    arguments
                        .as_object_mut()
                        .unwrap()
                        .remove("include_screenshot");
                }
                if tool == "get_window_state"
                    && arguments["include_accessibility_tree"] == true
                    && supports("since")
                {
                    if let Ok(value) = imaging::SINCE.try_with(Clone::clone) {
                        arguments["since"] = json!(value);
                    }
                }
                if !(supports("screenshot_format") && supports("screenshot_quality")) {
                    let args = arguments.as_object_mut().unwrap();
                    args.remove("screenshot_format");
                    args.remove("screenshot_quality");
                }
                if self.preview
                    && arguments["include_accessibility_tree"] == false
                    && supports("display_only")
                {
                    arguments["display_only"] = json!(true);
                }
                if arguments["include_screenshot"] != false {
                    imaging::captured();
                }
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

            let session = guard.as_mut().expect("session initialized");
            let call_res = tokio::time::timeout(CUA_MCP_CALL_TIMEOUT, async {
                session.send_json(&req).await?;
                session.read_response_for_id(req_id).await
            })
            .await;

            match call_res {
                Ok(Ok(mut resp)) => {
                    if let Some(err) = resp.get("error") {
                        return Err(anyhow!("cua-driver MCP error calling '{tool}': {err}"));
                    }
                    let result = resp.get_mut("result").map(Value::take).unwrap_or_default();
                    if !self.preview
                        && matches!(tool, "get_desktop_state" | "get_window_state")
                        && arguments["include_screenshot"] != false
                    {
                        let meta = &result["structuredContent"];
                        let dims = meta["screenshot_original_width"]
                            .as_u64()
                            .zip(meta["screenshot_original_height"].as_u64());
                        let _ = imaging::NATIVE
                            .try_with(|cell| cell.set(dims.map(|(w, h)| (w as u32, h as u32))));
                    }
                    if result.get("isError").and_then(Value::as_bool) == Some(true) {
                        let msg =
                            extract_text_content(&result).unwrap_or_else(|| result.to_string());
                        return Err(anyhow!("cua-driver '{tool}' failed: {msg}"));
                    }
                    return Ok(result);
                }
                Ok(Err(err)) => {
                    if let Some(mut dead) = guard.take() {
                        dead.shutdown().await;
                    }
                    if attempt == 0 {
                        tracing::warn!(
                            "cua-driver MCP transport error on '{tool}', respawning sidecar once: {err}"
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
                        "cua-driver '{tool}' timed out after {}s",
                        CUA_MCP_CALL_TIMEOUT.as_secs()
                    ));
                }
            }
        }

        Err(anyhow!("cua-driver '{tool}' failed after respawn retry"))
    }
}

/// Pure `cua-driver` GUI backend speaking MCP over stdio.
/// All window listing, observation (screenshot + accessibility tree), and background input
/// actions route exclusively through `trycua/cua`'s MIT-licensed `cua-driver` without stealing
/// the physical mouse cursor.
pub struct CuaDriverAdapter {
    client: CuaMcpClient,
    policy: Arc<PolicyEngine>,
    display_name: String,
}

impl CuaDriverAdapter {
    pub fn new(binary: PathBuf, policy: Arc<PolicyEngine>) -> Self {
        let display_name = "cua-driver (background)".to_string();
        Self {
            client: CuaMcpClient::new(binary),
            policy,
            display_name,
        }
    }

    /// Persist the current policy-derived bounded capability manifest for inspection/auditing.
    pub fn write_capability_manifest(&self) -> Result<PathBuf> {
        let yaml = self.policy.generate_cua_capability_manifest();
        let path = std::env::temp_dir().join("rcua-cua-capability-manifest.yaml");
        std::fs::write(&path, yaml)?;
        Ok(path)
    }

    async fn call_observe_raw(
        &self,
        window: Option<&WindowInfo>,
        include_screenshot: bool,
        include_a11y: bool,
        max_dimension: u32,
    ) -> Result<RawObservation> {
        if !include_screenshot && !include_a11y {
            return Ok(RawObservation {
                image: None,
                a11y_tree: None,
                window: window.cloned(),
            });
        }
        if let Some(win) = window {
            let wid = parse_window_id(&win.window_id)?;
            let mut args = json!({
                "session": CUA_SESSION_NAME,
                "pid": win.pid,
                "window_id": wid,
                "include_accessibility_tree": include_a11y,
                "include_screenshot":include_screenshot,
            });
            args["max_image_dimension"] = json!(max_dimension);
            let result = self.client.call_tool("get_window_state", args).await?;
            let image = if include_screenshot {
                extract_image_rgba(&result)?
            } else {
                None
            };
            let a11y_tree = if include_a11y {
                extract_text_content(&result).map(|t| truncate_utf8(&t, A11Y_TREE_MAX_BYTES))
            } else {
                None
            };
            return Ok(RawObservation {
                image,
                a11y_tree,
                window: Some(win.clone()),
            });
        }

        let image = if include_screenshot {
            let mut args = json!({
                "session": CUA_SESSION_NAME,
            });
            args["max_image_dimension"] = json!(max_dimension);
            let result = self.client.call_tool("get_desktop_state", args).await?;
            extract_image_rgba(&result)?
        } else {
            None
        };

        Ok(RawObservation {
            image,
            a11y_tree: None,
            window: None,
        })
    }
}

#[async_trait]
impl GuiDriver for CuaDriverAdapter {
    fn name(&self) -> &str {
        &self.display_name
    }

    async fn list_windows(&self, filter_pid: Option<u32>) -> Result<Vec<WindowInfo>> {
        let mut args = json!({});
        if let Some(pid) = filter_pid {
            args["pid"] = json!(pid);
        }
        let result = self.client.call_tool("list_windows", args).await?;
        let records = result
            .get("structuredContent")
            .and_then(|s| s.get("windows"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();

        let max_z = records
            .iter()
            .filter_map(|r| r.get("z_index").and_then(Value::as_i64))
            .max();

        let mut out = Vec::with_capacity(records.len());
        for r in records {
            let wid = match r.get("window_id") {
                Some(Value::Number(n)) => n.to_string(),
                Some(Value::String(s)) => s.clone(),
                _ => continue,
            };
            let pid = r.get("pid").and_then(Value::as_u64).unwrap_or(0) as u32;
            let bounds = r.get("bounds");
            let x = bounds
                .and_then(|b| b.get("x"))
                .and_then(Value::as_f64)
                .unwrap_or(0.0)
                .round() as i32;
            let y = bounds
                .and_then(|b| b.get("y"))
                .and_then(Value::as_f64)
                .unwrap_or(0.0)
                .round() as i32;
            let width = bounds
                .and_then(|b| b.get("width"))
                .and_then(Value::as_f64)
                .unwrap_or(0.0)
                .max(0.0)
                .round() as u32;
            let height = bounds
                .and_then(|b| b.get("height"))
                .and_then(Value::as_f64)
                .unwrap_or(0.0)
                .max(0.0)
                .round() as u32;
            if width < 20 || height < 20 {
                continue;
            }
            let z = r.get("z_index").and_then(Value::as_i64);
            let is_minimized = r
                .get("minimized")
                .and_then(Value::as_bool)
                .unwrap_or_else(|| {
                    !r.get("is_on_screen")
                        .and_then(Value::as_bool)
                        .unwrap_or(true)
                });

            out.push(WindowInfo {
                window_id: wid,
                pid,
                app_name: r
                    .get("app_name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                title: r
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                bounds: WindowBounds {
                    x,
                    y,
                    width,
                    height,
                    scale_factor: 1.0,
                },
                is_focused: max_z.is_some() && z == max_z && !is_minimized,
                is_minimized,
            });
        }
        Ok(out)
    }

    async fn observe_raw(
        &self,
        window: Option<&WindowInfo>,
        include_screenshot: bool,
        include_a11y: bool,
        max_dimension: u32,
    ) -> Result<RawObservation> {
        self.call_observe_raw(window, include_screenshot, include_a11y, max_dimension)
            .await
    }

    async fn capture_rgba(
        &self,
        window: Option<&WindowInfo>,
        max_dimension: u32,
    ) -> Result<(RgbaImage, Option<WindowInfo>)> {
        let obs = self
            .call_observe_raw(window, true, false, max_dimension)
            .await?;
        let img = obs
            .image
            .ok_or_else(|| anyhow!("cua-driver did not return an image frame"))?;
        Ok((img, obs.window))
    }

    async fn preview_image(
        &self,
        window: Option<&WindowInfo>,
        size: u32,
        quality: u8,
    ) -> Result<(String, String, u32, u32)> {
        let mut args = json!({"session":CUA_SESSION_NAME,"max_image_dimension":size,"screenshot_format":"jpeg","screenshot_quality":quality});
        let tool = if let Some(w) = window {
            args["pid"] = json!(w.pid);
            args["window_id"] = json!(parse_window_id(&w.window_id)?);
            args["include_accessibility_tree"] = json!(false);
            "get_window_state"
        } else {
            "get_desktop_state"
        };
        let result = self.client.call_tool(tool, args).await?;
        tokio::task::spawn_blocking(move || {
            let data = result["content"]
                .as_array()
                .and_then(|parts| parts.iter().find(|v| v["type"] == "image"))
                .and_then(|v| v["data"].as_str())
                .ok_or_else(|| anyhow!("Preview image missing"))?;
            let bytes = base64::engine::general_purpose::STANDARD.decode(data)?;
            let reader = image::ImageReader::new(Cursor::new(&bytes)).with_guessed_format()?;
            if reader.format() == Some(ImageFormat::Jpeg) {
                let (w, h) = reader.into_dimensions()?;
                if w.max(h) <= size {
                    return Ok(("image/jpeg".into(), data.into(), w, h));
                }
            }
            encode_jpeg_preview(image::load_from_memory(&bytes)?.to_rgba8(), size, quality)
        })
        .await?
    }
    async fn accessibility_tree(&self, window: Option<&WindowInfo>) -> Result<Option<String>> {
        if window.is_none() {
            return Ok(None);
        }
        let obs = self.call_observe_raw(window, false, true, 0).await?;
        Ok(obs.a11y_tree)
    }

    async fn perform_action(
        &self,
        action: &GuiAction,
        window: Option<&WindowInfo>,
    ) -> Result<Option<(i32, i32)>> {
        let _ = self.write_capability_manifest();

        match action {
            GuiAction::ClickA11y { a11y_id } => {
                let args = json!({
                    "session": CUA_SESSION_NAME,
                    "element_token": a11y_id,
                    "delivery_mode": "background"
                });
                self.client.call_tool("click", args).await?;
                Ok(None)
            }
            GuiAction::Click {
                x,
                y,
                button,
                double,
            } => {
                let btn = normalize_mouse_button(button);
                if let Some(win) = window {
                    let wid = parse_window_id(&win.window_id)?;
                    if *double && btn == "left" {
                        let args = json!({
                            "session": CUA_SESSION_NAME,
                            "pid": win.pid,
                            "window_id": wid,
                            "x": *x,
                            "y": *y,
                            "delivery_mode": "background"
                        });
                        self.client.call_tool("double_click", args).await?;
                    } else if btn == "right" && !*double {
                        let args = json!({
                            "session": CUA_SESSION_NAME,
                            "pid": win.pid,
                            "window_id": wid,
                            "x": *x,
                            "y": *y,
                            "delivery_mode": "background"
                        });
                        self.client.call_tool("right_click", args).await?;
                    } else {
                        let args = json!({
                            "session": CUA_SESSION_NAME,
                            "pid": win.pid,
                            "window_id": wid,
                            "x": *x,
                            "y": *y,
                            "button": btn,
                            "count": if *double { 2 } else { 1 },
                            "delivery_mode": "background"
                        });
                        self.client.call_tool("click", args).await?;
                    }
                    Ok(Some((win.bounds.x + *x, win.bounds.y + *y)))
                } else {
                    let args = json!({
                        "session": CUA_SESSION_NAME,
                        "scope": "desktop",
                        "x": *x,
                        "y": *y,
                        "button": btn,
                        "count": if *double { 2 } else { 1 }
                    });
                    self.client.call_tool("click", args).await?;
                    Ok(Some((*x, *y)))
                }
            }
            GuiAction::Move { x, y } => {
                // Always move only the synthetic agent cursor overlay (scope: "window") so we never steal the real mouse.
                let (sx, sy) = match window {
                    Some(win) => (win.bounds.x + *x, win.bounds.y + *y),
                    None => (*x, *y),
                };
                let args = json!({
                    "session": CUA_SESSION_NAME,
                    "scope": "window",
                    "x": sx,
                    "y": sy
                });
                self.client.call_tool("move_cursor", args).await?;
                Ok(Some((sx, sy)))
            }
            GuiAction::Drag {
                from_x,
                from_y,
                to_x,
                to_y,
            } => {
                if let Some(win) = window {
                    let wid = parse_window_id(&win.window_id)?;
                    let args = json!({
                        "session": CUA_SESSION_NAME,
                        "pid": win.pid,
                        "window_id": wid,
                        "from_x": *from_x,
                        "from_y": *from_y,
                        "to_x": *to_x,
                        "to_y": *to_y,
                        "delivery_mode": "background"
                    });
                    self.client.call_tool("drag", args).await?;
                    Ok(Some((win.bounds.x + *to_x, win.bounds.y + *to_y)))
                } else {
                    let args = json!({
                        "session": CUA_SESSION_NAME,
                        "scope": "desktop",
                        "from_x": *from_x,
                        "from_y": *from_y,
                        "to_x": *to_x,
                        "to_y": *to_y
                    });
                    self.client.call_tool("drag", args).await?;
                    Ok(Some((*to_x, *to_y)))
                }
            }
            GuiAction::TypeText { text } => {
                if let Some(win) = window {
                    let wid = parse_window_id(&win.window_id)?;
                    let args = json!({
                        "session": CUA_SESSION_NAME,
                        "pid": win.pid,
                        "window_id": wid,
                        "text": text,
                        "delivery_mode": "background"
                    });
                    self.client.call_tool("type_text", args).await?;
                } else {
                    let args = json!({
                        "session": CUA_SESSION_NAME,
                        "scope": "desktop",
                        "text": text
                    });
                    self.client.call_tool("type_text", args).await?;
                }
                Ok(None)
            }
            GuiAction::Hotkey { keys } => {
                let normalized: Vec<String> = keys
                    .iter()
                    .map(|k| normalize_cua_key(k))
                    .filter(|k| !k.is_empty())
                    .collect();
                if normalized.is_empty() {
                    return Err(anyhow!("no valid keys in hotkey: {keys:?}"));
                }
                if normalized.len() == 1 {
                    let key = &normalized[0];
                    let args = if let Some(win) = window {
                        let wid = parse_window_id(&win.window_id)?;
                        json!({
                            "session": CUA_SESSION_NAME,
                            "pid": win.pid,
                            "window_id": wid,
                            "key": key,
                            "delivery_mode": "background"
                        })
                    } else {
                        json!({
                            "session": CUA_SESSION_NAME,
                            "scope": "desktop",
                            "key": key
                        })
                    };
                    self.client.call_tool("press_key", args).await?;
                } else {
                    let args = if let Some(win) = window {
                        let wid = parse_window_id(&win.window_id)?;
                        json!({
                            "session": CUA_SESSION_NAME,
                            "pid": win.pid,
                            "window_id": wid,
                            "keys": normalized,
                            "delivery_mode": "background"
                        })
                    } else {
                        json!({
                            "session": CUA_SESSION_NAME,
                            "scope": "desktop",
                            "keys": normalized
                        })
                    };
                    self.client.call_tool("hotkey", args).await?;
                }
                Ok(None)
            }
            GuiAction::Scroll {
                x,
                y,
                delta_x,
                delta_y,
            } => {
                let mut steps: Vec<(&str, u32)> = Vec::new();
                if *delta_y != 0 {
                    let dir = if *delta_y > 0 { "down" } else { "up" };
                    steps.push((dir, delta_y.unsigned_abs().clamp(1, 50)));
                }
                if *delta_x != 0 {
                    let dir = if *delta_x > 0 { "right" } else { "left" };
                    steps.push((dir, delta_x.unsigned_abs().clamp(1, 50)));
                }
                for (direction, amount) in steps {
                    let args = if let Some(win) = window {
                        let wid = parse_window_id(&win.window_id)?;
                        json!({
                            "session": CUA_SESSION_NAME,
                            "pid": win.pid,
                            "window_id": wid,
                            "direction": direction,
                            "by": "line",
                            "amount": amount,
                            "delivery_mode": "background"
                        })
                    } else {
                        json!({
                            "session": CUA_SESSION_NAME,
                            "scope": "desktop",
                            "x": *x,
                            "y": *y,
                            "direction": direction,
                            "by": "line",
                            "amount": amount
                        })
                    };
                    self.client.call_tool("scroll", args).await?;
                }
                let pt = match window {
                    Some(win) => (win.bounds.x + *x, win.bounds.y + *y),
                    None => (*x, *y),
                };
                Ok(Some(pt))
            }
            GuiAction::WaitMs { .. } => Ok(None),
        }
    }
}

struct PreviewCache {
    key: (imaging::Target, u32, u8),
    at: Instant,
    encoded: (String, String, u32, u32),
}
#[derive(Clone)]
struct Followed {
    window: WindowInfo,
    at: Instant,
    point: Option<(i32, i32)>,
}

/// High-level GUI orchestrator combining PolicyEngine, ProcessManager, Flight Recorder,
/// and the hot-reloadable `cua-driver` background engine.
#[derive(Clone)]
pub struct GuiEngine {
    performance: Arc<RwLock<Performance>>,
    operation: Arc<AsyncMutex<()>>,
    frame: Arc<RwLock<Option<imaging::Frame>>>,
    cached_preview: Arc<RwLock<Option<PreviewCache>>>,
    policy: Arc<PolicyEngine>,
    processes: ProcessManager,
    driver: Arc<RwLock<Arc<dyn GuiDriver>>>,
    followed: Arc<RwLock<Option<Followed>>>,
    preview_driver: Arc<RwLock<Arc<dyn GuiDriver>>>,
    preview_lock: Arc<AsyncMutex<()>>,
    flight_frames: Arc<RwLock<VecDeque<RgbaImage>>>,
}

impl GuiEngine {
    pub fn new(
        policy: Arc<PolicyEngine>,
        processes: ProcessManager,
        configured_cua_path: Option<&str>,
    ) -> Self {
        let preview_driver = build_cua_driver(Arc::clone(&policy), configured_cua_path, true);
        let driver = build_cua_driver(Arc::clone(&policy), configured_cua_path, false);
        Self {
            policy,
            processes,
            performance: Default::default(),
            operation: Default::default(),
            frame: Default::default(),
            cached_preview: Default::default(),
            followed: Default::default(),
            preview_lock: Default::default(),
            preview_driver: Arc::new(RwLock::new(preview_driver)),
            driver: Arc::new(RwLock::new(driver)),
            flight_frames: Arc::new(RwLock::new(VecDeque::with_capacity(
                FLIGHT_RECORDER_MAX_FRAMES,
            ))),
        }
    }

    /// Hot-reload the `cua-driver` backend (for example after updating `cua_driver_path` or installing the binary).
    pub fn reload(&self, configured_cua_path: Option<&str>) {
        let next = build_cua_driver(Arc::clone(&self.policy), configured_cua_path, false);
        *self.driver.write() = next;
        *self.preview_driver.write() =
            build_cua_driver(self.policy.clone(), configured_cua_path, true);
        *self.frame.write() = None;
        self.clear_preview();
    }

    fn current_driver(&self) -> Arc<dyn GuiDriver> {
        Arc::clone(&self.driver.read())
    }

    fn record_flight_frame(&self, img: &RgbaImage) {
        let ratio = (480.0 / img.width() as f64)
            .min(300.0 / img.height() as f64)
            .min(1.0);
        let thumb = image::imageops::thumbnail(
            img,
            (img.width() as f64 * ratio).round().max(1.0) as u32,
            (img.height() as f64 * ratio).round().max(1.0) as u32,
        );
        let mut ring = self.flight_frames.write();
        if ring.len() >= FLIGHT_RECORDER_MAX_FRAMES {
            ring.pop_front();
        }
        ring.push_back(thumb);
    }

    /// Stitch recent flight-recorder keyframes into a compact contact-sheet JPEG filmstrip.
    pub fn build_flight_record_filmstrip(&self) -> (usize, Option<String>, Option<String>) {
        let frames: Vec<RgbaImage> = self.flight_frames.read().iter().cloned().collect();
        let count = frames.len();
        if count == 0 {
            return (0, None, None);
        }

        let cols = count.min(3) as u32;
        let rows = ((count as u32) + cols - 1) / cols;
        let cell_w = frames.iter().map(|f| f.width()).max().unwrap_or(480);
        let cell_h = frames.iter().map(|f| f.height()).max().unwrap_or(300);
        let pad = 6u32;
        let canvas_w = cols * cell_w + (cols + 1) * pad;
        let canvas_h = rows * cell_h + (rows + 1) * pad;

        let mut sheet = RgbaImage::from_pixel(canvas_w, canvas_h, Rgba([24, 24, 27, 255]));
        for (idx, frame) in frames.iter().enumerate() {
            let c = (idx as u32) % cols;
            let r = (idx as u32) / cols;
            let ox = pad + c * (cell_w + pad);
            let oy = pad + r * (cell_h + pad);
            image::imageops::overlay(&mut sheet, frame, ox as i64, oy as i64);
        }

        match encode_compact_image(&sheet, 1440) {
            Ok((mime, b64)) => (count, Some(mime), Some(b64)),
            Err(_) => (count, None, None),
        }
    }

    pub async fn wait_for(&self, req: GuiWaitRequest) -> Result<GuiWaitResult> {
        self.policy.ensure_active()?;
        let driver = self.preview_driver.read().clone();
        let started = Instant::now();
        let deadline = started + Duration::from_millis(req.timeout_ms.clamp(200, 30_000));
        let mut prev_img: Option<RgbaImage> = None;
        let mut stable_streak = 0u8;

        while Instant::now() < deadline {
            self.policy.ensure_active()?;
            let win = self
                .find_target_window(req.app_id.as_deref(), req.window_id.as_deref())
                .await?;
            if win.is_none() && (req.app_id.is_some() || req.window_id.is_some()) {
                tokio::time::sleep(Duration::from_millis(200)).await;
                continue;
            }
            self.follow(win.as_ref(), None);
            match req.condition {
                GuiWaitCondition::WindowReady => {
                    if let Some(w) = win {
                        return Ok(GuiWaitResult {
                            satisfied: true,
                            elapsed_ms: started.elapsed().as_millis() as u64,
                            detail: format!("Window '{}' (id={}) is ready", w.title, w.window_id),
                            window: Some(w),
                        });
                    }
                }
                GuiWaitCondition::VisualStable => {
                    if let Ok((img, resolved)) = driver.capture_rgba(win.as_ref(), 640).await {
                        if let Some(prev) = &prev_img {
                            if compute_visual_diff_ratio(prev, &img) < 0.001 {
                                stable_streak += 1;
                                if stable_streak >= 2 {
                                    self.record_flight_frame(&img);
                                    return Ok(GuiWaitResult {
                                        satisfied: true,
                                        elapsed_ms: started.elapsed().as_millis() as u64,
                                        detail: "UI visual state stabilized".into(),
                                        window: resolved.or(win),
                                    });
                                }
                            } else {
                                stable_streak = 0;
                            }
                        }
                        prev_img = Some(img);
                    }
                }
                GuiWaitCondition::TextPresent => {
                    let needle = req.text.as_deref().unwrap_or("").to_lowercase();
                    if let Ok(Some(tree)) = driver.accessibility_tree(win.as_ref()).await {
                        if !needle.is_empty() && tree.to_lowercase().contains(&needle) {
                            return Ok(GuiWaitResult {
                                satisfied: true,
                                elapsed_ms: started.elapsed().as_millis() as u64,
                                detail: format!("Found text '{needle}' in accessibility tree"),
                                window: win,
                            });
                        }
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }

        Ok(GuiWaitResult {
            satisfied: false,
            elapsed_ms: started.elapsed().as_millis() as u64,
            detail: format!("Timed out waiting for {:?}", req.condition),
            window: None,
        })
    }

    pub fn driver_name(&self) -> String {
        self.current_driver().name().to_string()
    }

    pub async fn list_windows(&self, app_id: Option<&str>) -> Result<Vec<WindowInfo>> {
        self.policy.ensure_active()?;
        let filter_pid = app_id
            .and_then(|id| self.processes.get_process(id))
            .map(|p| p.pid);
        self.current_driver().list_windows(filter_pid).await
    }

    pub async fn observe(&self, req: GuiObserveRequest) -> Result<GuiObserveResult> {
        let queued = Instant::now();
        let _lock = self.operation.lock().await;
        phase("queue", queued);
        self.policy.ensure_active()?;
        let driver = self.current_driver();
        let target_window = self
            .resolve_target_window(req.app_id.as_deref(), req.window_id.as_deref())
            .await?;

        let plan = Plan::new(*self.performance.read(), req.image, req.max_width)?;

        let start = Instant::now();
        if req.include_screenshot {
            *self.frame.write() = None;
        }
        let read = driver.observe_raw(
            target_window.as_ref(),
            req.include_screenshot,
            req.include_a11y,
            plan.capture_edge(),
        );
        let raw = match req.since {
            Some(since) => imaging::SINCE.scope(since, read).await?,
            None => read.await?,
        };
        phase("observe", start);
        let resolved_win = raw.window.or(target_window);
        self.follow(resolved_win.as_ref(), None);
        let (screenshot_mime, screenshot_b64, image_info) = self
            .output(raw.image, resolved_win.as_ref(), plan, req.coordinate_grid)
            .await?;
        let (app_alive, logs_delta, panic_summary) = match req.app_id.as_deref() {
            Some(id) => self.processes.take_observe_logs_delta(id),
            None => (None, Vec::new(), None),
        };

        Ok(GuiObserveResult {
            driver: driver.name().to_string(),
            app_alive,
            window: resolved_win,
            image_info,
            screenshot_mime,
            screenshot_b64,
            a11y_tree_compact: raw.a11y_tree,
            logs_delta,
            panic_summary,
        })
    }

    /// Execute one or more background GUI actions via `cua-driver`, wait for visual settling,
    /// compute visual diff ratio, and return a unified telemetry bundle.
    pub async fn act_and_observe(
        &self,
        mut req: GuiActAndObserveRequest,
    ) -> Result<GuiActAndObserveResult> {
        let queued = Instant::now();
        let _lock = self.operation.lock().await;
        phase("queue", queued);
        self.policy.ensure_active()?;
        let driver = self.current_driver();
        let target_window = self
            .resolve_target_window(req.app_id.as_deref(), req.window_id.as_deref())
            .await?;

        self.policy
            .validate_gui_window_scope(target_window.as_ref())?;

        let plan = Plan::new(*self.performance.read(), req.image, None)?;

        if req.frame_id.is_none()
            && self
                .frame
                .read()
                .as_ref()
                .is_some_and(|f| f.requires_id && f.target == imaging::key(target_window.as_ref()))
            && req.actions.iter().any(|a| {
                matches!(
                    a,
                    GuiAction::Click { .. }
                        | GuiAction::Move { .. }
                        | GuiAction::Drag { .. }
                        | GuiAction::Scroll { .. }
                )
            })
        {
            anyhow::bail!("Use frame_id for coordinates from a cropped or rescaled screenshot");
        }
        if let Some(id) = &req.frame_id {
            let frame = self.frame.read();
            let frame = frame
                .as_ref()
                .filter(|f| {
                    &f.info.frame_id == id && f.target == imaging::key(target_window.as_ref())
                })
                .ok_or_else(|| anyhow!("Stale screenshot. Observe again."))?;
            frame.map(&mut req.actions)?;
        }
        *self.frame.write() = None;
        self.follow(target_window.as_ref(), None);
        let start = Instant::now();
        let probe = self.preview_driver.read().clone();
        let edge = if req.include_screenshot {
            plan.capture_edge()
        } else {
            640
        };
        // 1. Capture pre-action baseline for visual diffing
        let before_img = probe
            .capture_rgba(target_window.as_ref(), edge)
            .await
            .ok()
            .map(|(img, _)| img);

        phase("baseline", start);
        let start = Instant::now();
        // 2. Execute action batch through cua-driver (background delivery)
        let mut last_highlight: Option<(i32, i32)> = None;
        for action in &req.actions {
            self.policy.ensure_active()?;
            if let GuiAction::WaitMs { ms } = action {
                tokio::time::sleep(Duration::from_millis((*ms).min(10_000))).await;
                continue;
            }
            if let Some(pt) = driver
                .perform_action(action, target_window.as_ref())
                .await?
            {
                last_highlight = Some(pt);
                self.follow(target_window.as_ref(), Some(pt));
            }
            tokio::time::sleep(Duration::from_millis(60)).await;
        }

        self.policy.record_audit(
            "gui_act",
            &format!("Executed {} CUA background action(s)", req.actions.len()),
            true,
            target_window.as_ref().map(|w| w.title.clone()),
            last_highlight,
        );

        phase("actions", start);
        let start = Instant::now();
        // 3. Visual settling detection
        let settle_deadline =
            Instant::now() + Duration::from_millis(req.settle_timeout_ms.clamp(100, 5000));
        let mut final_img: Option<RgbaImage> = None;
        let mut final_win = target_window.clone();

        tokio::time::sleep(Duration::from_millis(120)).await;
        loop {
            if Instant::now() >= settle_deadline && (final_img.is_some() || !req.include_screenshot)
            {
                break;
            }
            self.policy.ensure_active()?;
            if let Ok((img, win)) = (if req.include_screenshot {
                &driver
            } else {
                &probe
            })
            .capture_rgba(target_window.as_ref(), edge)
            .await
            {
                if let Some(prev) = &final_img {
                    if compute_visual_diff_ratio(prev, &img) < 0.001 {
                        final_img = Some(img);
                        if win.is_some() {
                            final_win = win;
                        }
                        break;
                    }
                }

                final_img = Some(img);
                if win.is_some() {
                    final_win = win;
                }
            }
            if Instant::now() >= settle_deadline {
                break;
            }
            tokio::time::sleep(Duration::from_millis(180)).await;
        }

        let visual_diff_ratio = match (&before_img, &final_img) {
            (Some(a), Some(b)) => compute_visual_diff_ratio(a, b),
            _ => 0.0,
        };
        let ui_changed = visual_diff_ratio > 0.002;

        phase("settle", start);
        let (screenshot_mime, screenshot_b64, image_info) = self
            .output(
                final_img.filter(|_| req.include_screenshot),
                final_win.as_ref(),
                plan,
                req.coordinate_grid,
            )
            .await?;
        let start = Instant::now();
        let a11y_tree_compact = if req.include_a11y {
            if final_win.is_some() {
                driver
                    .observe_raw(final_win.as_ref(), false, true, edge)
                    .await
                    .ok()
                    .and_then(|obs| obs.a11y_tree)
            } else {
                None
            }
        } else {
            None
        };

        if req.include_a11y {
            phase("a11y", start);
        }
        let (app_alive, logs_delta, panic_summary) = match req.app_id.as_deref() {
            Some(id) => self.processes.take_observe_logs_delta(id),
            None => (None, Vec::new(), None),
        };

        Ok(GuiActAndObserveResult {
            driver: driver.name().to_string(),
            actions_executed: req.actions.len(),
            app_alive,
            ui_changed,
            visual_diff_ratio,
            window: final_win,
            image_info,
            screenshot_mime,
            screenshot_b64,
            a11y_tree_compact,
            logs_delta,
            panic_summary,
        })
    }

    fn follow(&self, window: Option<&WindowInfo>, point: Option<(i32, i32)>) {
        *self.followed.write() = window.map(|w| Followed {
            window: w.clone(),
            at: Instant::now(),
            point: point.map(|(x, y)| (x - w.bounds.x, y - w.bounds.y)),
        });
    }
    pub fn clear_preview(&self) {
        *self.cached_preview.write() = None;
        self.follow(None, None)
    }
    pub async fn preview(
        &self,
        mode: &str,
        pid: u32,
        id: &str,
        size: u32,
    ) -> std::result::Result<rcua_protocol::MonitorWsMessage, &'static str> {
        use rcua_protocol::MonitorWsMessage;
        let _guard = self.preview_lock.lock().await;
        if self.operation.try_lock().is_err() {
            return Err("busy");
        }
        self.policy.ensure_active().map_err(|_| "paused")?;
        let driver = self.preview_driver.read().clone();
        let mut point = None;
        let mut generation = None;
        let target = match mode {
            "desktop" => None,
            "fixed" if pid != 0 && !id.is_empty() => Some((pid, id.to_string())),
            "follow" => {
                let snapshot = self.followed.read().clone().ok_or("waiting")?;
                if snapshot.at.elapsed() > Duration::from_secs(60) {
                    return Err("idle");
                }
                if snapshot.at.elapsed() < Duration::from_millis(1800) {
                    point = snapshot.point
                }
                generation = Some(snapshot.at);
                Some((snapshot.window.pid, snapshot.window.window_id))
            }
            _ => return Err("waiting"),
        };
        let window = if let Some((pid, id)) = target {
            let w = driver
                .list_windows(Some(pid))
                .await
                .map_err(|_| "unavailable")?
                .into_iter()
                .find(|w| w.pid == pid && w.window_id == id)
                .ok_or("closed")?;
            if w.is_minimized {
                return Err("minimized");
            }
            Some(w)
        } else {
            None
        };
        let allowed = || {
            self.policy.ensure_active().is_ok()
                && (self.policy.get_policy().gui_scope == rcua_protocol::GuiScopeMode::FullDesktop
                    || window
                        .as_ref()
                        .is_some_and(|w| self.policy.managed_pids().contains(&w.pid)))
        };
        if !allowed() {
            return Err("restricted");
        }
        let quality = self.performance.read().preview_quality;
        let key = (imaging::key(window.as_ref()), size, quality);
        let cached = self
            .cached_preview
            .read()
            .as_ref()
            .filter(|c| c.key == key && c.at.elapsed() < Duration::from_millis(450))
            .map(|c| c.encoded.clone());
        let (mime, data_b64, width, height) = if let Some(frame) = cached {
            frame
        } else {
            let frame = driver
                .preview_image(window.as_ref(), size, quality)
                .await
                .map_err(|_| "unavailable")?;
            if allowed() && Arc::ptr_eq(&driver, &self.preview_driver.read()) {
                *self.cached_preview.write() = Some(PreviewCache {
                    key,
                    at: Instant::now(),
                    encoded: frame.clone(),
                });
            }
            frame
        };
        if !allowed() || !Arc::ptr_eq(&driver, &self.preview_driver.read()) {
            return Err("restricted");
        }
        if generation.is_some() && self.followed.read().as_ref().map(|s| s.at) != generation {
            return Err("waiting");
        }
        Ok(MonitorWsMessage::Frame {
            window,
            timestamp: chrono::Utc::now(),
            mime,
            data_b64,
            width,
            height,
            highlight_point: point,
        })
    }

    async fn resolve_target_window(
        &self,
        app_id: Option<&str>,
        window_id: Option<&str>,
    ) -> Result<Option<WindowInfo>> {
        let found = self.find_target_window(app_id, window_id).await?;
        if found.is_none() && (app_id.is_some() || window_id.is_some()) {
            self.clear_preview();
            anyhow::bail!("target window is unavailable")
        }
        Ok(found)
    }

    async fn find_target_window(
        &self,
        app_id: Option<&str>,
        window_id: Option<&str>,
    ) -> Result<Option<WindowInfo>> {
        if app_id.is_none() && window_id.is_none() {
            return Ok(None);
        }
        let pid = match app_id {
            Some(id) => Some(
                self.processes
                    .get_process(id)
                    .filter(|p| p.running)
                    .ok_or_else(|| anyhow!("application is unavailable"))?
                    .pid,
            ),
            None => None,
        };
        let windows = self.current_driver().list_windows(pid).await?;
        let found = windows.into_iter().find(|w| {
            pid.is_none_or(|p| p == w.pid)
                && window_id.map_or(!w.is_minimized, |id| id == w.window_id)
        });
        Ok(found)
    }
}

fn build_cua_driver(
    policy: Arc<PolicyEngine>,
    configured_cua_path: Option<&str>,
    preview: bool,
) -> Arc<dyn GuiDriver> {
    if let Some(bin) = resolve_cua_driver_binary(configured_cua_path) {
        tracing::info!("Using cua-driver binary: {}", bin.display());
        {
            let mut adapter = CuaDriverAdapter::new(bin, policy);
            adapter.client.preview = preview;
            Arc::new(adapter)
        }
    } else {
        tracing::warn!(
            "cua-driver binary not found (configured={:?}); GUI control is disabled until cua-driver is available",
            configured_cua_path
        );
        Arc::new(UnavailableCuaDriver::new(configured_cua_path))
    }
}

fn parse_window_id(raw: &str) -> Result<u64> {
    raw.trim()
        .parse::<u64>()
        .map_err(|_| anyhow!("invalid numeric window_id for cua-driver: '{raw}'"))
}

fn normalize_mouse_button(raw: &str) -> &'static str {
    match raw.trim().to_lowercase().as_str() {
        "right" => "right",
        "middle" => "middle",
        _ => "left",
    }
}

fn normalize_cua_key(raw: &str) -> String {
    match raw.trim().to_lowercase().as_str() {
        "enter" => "return".into(),
        "esc" => "escape".into(),
        "control" => "ctrl".into(),
        "option" => "alt".into(),
        "del" => "delete".into(),
        "meta" | "super" | "windows" => {
            #[cfg(target_os = "macos")]
            {
                "cmd".into()
            }
            #[cfg(not(target_os = "macos"))]
            {
                "win".into()
            }
        }
        other => other.to_string(),
    }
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

fn extract_image_rgba(result: &Value) -> Result<Option<RgbaImage>> {
    let Some(content) = result.get("content").and_then(Value::as_array) else {
        return Ok(None);
    };
    let Some(b64) = content
        .iter()
        .filter(|c| c.get("type").and_then(Value::as_str) == Some("image"))
        .find_map(|c| c.get("data").and_then(Value::as_str))
    else {
        return Ok(None);
    };
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64)
        .map_err(|e| anyhow!("failed decoding base64 image from cua-driver: {e}"))?;
    let img = image::load_from_memory(&bytes)
        .map_err(|e| anyhow!("failed decoding PNG/JPEG image from cua-driver: {e}"))?
        .to_rgba8();
    Ok(Some(img))
}

fn truncate_utf8(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...[truncated]", &s[..end])
}

/// Fast sampled pixel diff ratio (0.0 .. 1.0) between two RGBA screenshots.
pub fn compute_visual_diff_ratio(a: &RgbaImage, b: &RgbaImage) -> f32 {
    if a.dimensions() != b.dimensions() {
        return 1.0;
    }
    let (w, h) = a.dimensions();
    if w == 0 || h == 0 {
        return 0.0;
    }
    let step = 4usize;
    let mut changed = 0usize;
    let mut sampled = 0usize;
    for y in (0..h as usize).step_by(step) {
        for x in (0..w as usize).step_by(step) {
            let pa = a.get_pixel(x as u32, y as u32).0;
            let pb = b.get_pixel(x as u32, y as u32).0;
            let diff = (pa[0] as i32 - pb[0] as i32).abs()
                + (pa[1] as i32 - pb[1] as i32).abs()
                + (pa[2] as i32 - pb[2] as i32).abs();
            if diff > 24 {
                changed += 1;
            }
            sampled += 1;
        }
    }
    if sampled == 0 {
        0.0
    } else {
        changed as f32 / sampled as f32
    }
}

/// Overlay a subtle 100px logical grid to help VLM agents click custom-rendered GPUI/Go GUIs accurately.
fn draw_coordinate_grid(img: &mut RgbaImage, scale_factor: f32) {
    let (w, h) = img.dimensions();
    let step = (100.0 * scale_factor.max(1.0)) as u32;
    if step == 0 {
        return;
    }
    let grid_color = Rgba([255, 64, 64, 140]);
    for x in (step..w).step_by(step as usize) {
        for y in (0..h).step_by(2) {
            blend_pixel(img, x, y, grid_color);
        }
    }
    for y in (step..h).step_by(step as usize) {
        for x in (0..w).step_by(2) {
            blend_pixel(img, x, y, grid_color);
        }
    }
}

fn blend_pixel(img: &mut RgbaImage, x: u32, y: u32, overlay: Rgba<u8>) {
    let p = img.get_pixel_mut(x, y);
    let a = overlay.0[3] as f32 / 255.0;
    for c in 0..3 {
        p.0[c] = ((p.0[c] as f32 * (1.0 - a)) + (overlay.0[c] as f32 * a)) as u8;
    }
}

fn encode_compact_image(img: &RgbaImage, max_width: u32) -> Result<(String, String)> {
    let dyn_img = DynamicImage::ImageRgba8(img.clone());
    let resized = if img.width() > max_width && max_width > 0 {
        dyn_img.resize(max_width, u32::MAX, FilterType::Triangle)
    } else {
        dyn_img
    };
    let mut buf = Cursor::new(Vec::new());
    resized
        .to_rgb8()
        .write_to(&mut buf, ImageFormat::Jpeg)
        .map_err(|e| anyhow!("jpeg encode failed: {e}"))?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(buf.into_inner());
    Ok(("image/jpeg".to_string(), b64))
}

fn encode_jpeg_preview(
    img: RgbaImage,
    max_width: u32,
    quality: u8,
) -> Result<(String, String, u32, u32)> {
    let mut out = DynamicImage::ImageRgba8(img);
    if out.width().max(out.height()) > max_width {
        out = out.resize(max_width, max_width, FilterType::Triangle);
    }
    let (w, h) = (out.width(), out.height());
    let mut buf = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, quality)
        .encode_image(&out.to_rgb8())?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(buf);
    Ok(("image/jpeg".to_string(), b64, w, h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visual_diff_detects_changes_accurately() {
        let a = RgbaImage::from_pixel(100, 100, Rgba([20, 20, 20, 255]));
        let mut b = a.clone();
        assert_eq!(compute_visual_diff_ratio(&a, &b), 0.0);

        for y in 0..50 {
            for x in 0..100 {
                b.put_pixel(x, y, Rgba([240, 240, 240, 255]));
            }
        }
        let ratio = compute_visual_diff_ratio(&a, &b);
        assert!(ratio > 0.45 && ratio < 0.55);
    }

    #[test]
    fn truncate_utf8_handles_multibyte_boundaries() {
        let text = "你好世界rcua后台模式";
        let cut = truncate_utf8(text, 5);
        assert!(cut.starts_with("你"));
        assert!(cut.ends_with("...[truncated]"));
    }

    #[test]
    fn normalize_keys_maps_common_aliases() {
        assert_eq!(normalize_cua_key("Enter"), "return");
        assert_eq!(normalize_cua_key("ESC"), "escape");
        assert_eq!(normalize_cua_key("Control"), "ctrl");
        assert_eq!(normalize_cua_key("Option"), "alt");
        assert_eq!(normalize_cua_key("Del"), "delete");
    }

    #[tokio::test]
    async fn unavailable_cua_driver_errors_without_fallback() {
        let driver = UnavailableCuaDriver::new(Some("/nonexistent/cua-driver"));
        assert_eq!(driver.name(), "cua-driver (not found)");
        let err = driver.list_windows(None).await.unwrap_err().to_string();
        assert!(err.contains("cua-driver unavailable"));
        assert!(err.contains("/nonexistent/cua-driver"));
    }

    #[test]
    fn extract_text_and_image_from_cua_mcp_result() {
        let mut png_bytes = Cursor::new(Vec::new());
        let img = RgbaImage::from_pixel(4, 3, Rgba([10, 20, 30, 255]));
        DynamicImage::ImageRgba8(img)
            .write_to(&mut png_bytes, ImageFormat::Png)
            .unwrap();
        let b64 = base64::engine::general_purpose::STANDARD.encode(png_bytes.into_inner());
        let result = json!({
            "content": [
                { "type": "text", "text": "[1] Button \"OK\" (s00000001:1)" },
                { "type": "image", "data": b64, "mimeType": "image/png" }
            ]
        });

        let text = extract_text_content(&result).unwrap();
        assert!(text.contains("s00000001:1"));

        let decoded = extract_image_rgba(&result).unwrap().unwrap();
        assert_eq!(decoded.dimensions(), (4, 3));
    }
}

#[cfg(test)]
mod preview_tests {
    use super::*;
    use rcua_protocol::{MonitorWsMessage, RuntimeControlState};
    struct Fake;
    #[async_trait]
    impl GuiDriver for Fake {
        fn name(&self) -> &str {
            "mock"
        }
        async fn list_windows(&self, _: Option<u32>) -> Result<Vec<WindowInfo>> {
            Ok((1..=3)
                .map(|id| WindowInfo {
                    pid: id,
                    window_id: id.to_string(),
                    title: String::new(),
                    app_name: String::new(),
                    bounds: WindowBounds {
                        x: 50,
                        y: 60,
                        width: 300,
                        height: 200,
                        scale_factor: 1.0,
                    },
                    is_focused: id == 1,
                    is_minimized: id == 3,
                })
                .collect())
        }
        async fn capture_rgba(
            &self,
            w: Option<&WindowInfo>,
            _: u32,
        ) -> Result<(RgbaImage, Option<WindowInfo>)> {
            assert!(w.is_some(), "unexpected desktop fallback");
            Ok((RgbaImage::new(32, 32), w.cloned()))
        }
        async fn observe_raw(
            &self,
            _: Option<&WindowInfo>,
            _: bool,
            _: bool,
            _: u32,
        ) -> Result<RawObservation> {
            unreachable!()
        }
        async fn accessibility_tree(&self, _: Option<&WindowInfo>) -> Result<Option<String>> {
            unreachable!()
        }
        async fn perform_action(
            &self,
            _: &GuiAction,
            _: Option<&WindowInfo>,
        ) -> Result<Option<(i32, i32)>> {
            unreachable!()
        }
    }
    #[tokio::test]
    async fn follows_background_window_and_fails_closed() {
        let policy = Arc::new(PolicyEngine::new(Default::default()));
        let gui = GuiEngine::new(policy.clone(), ProcessManager::new(policy.clone()), None);
        *gui.preview_driver.write() = Arc::new(Fake);
        *gui.driver.write() = Arc::new(Fake);
        assert_eq!(
            gui.preview("follow", 0, "", 960).await.unwrap_err(),
            "waiting"
        );
        assert_eq!(
            gui.preview("desktop", 0, "", 960).await.unwrap_err(),
            "restricted"
        );
        let windows = Fake.list_windows(None).await.unwrap();
        gui.follow(Some(&windows[1]), Some((80, 100)));
        assert_eq!(
            gui.preview("follow", 0, "", 960).await.unwrap_err(),
            "restricted"
        );
        policy.register_managed_pid(2);
        let frame = gui.preview("follow", 0, "", 960).await.unwrap();
        assert!(
            matches!(frame,MonitorWsMessage::Frame{window:Some(w),highlight_point:Some((30,40)),..} if w.pid==2)
        );
        assert_eq!(
            gui.preview("fixed", 1, "2", 960).await.unwrap_err(),
            "closed"
        );
        assert_eq!(
            gui.preview("fixed", 3, "3", 960).await.unwrap_err(),
            "minimized"
        );
        gui.followed.write().as_mut().unwrap().at -= Duration::from_secs(61);
        assert_eq!(gui.preview("follow", 0, "", 960).await.unwrap_err(), "idle");
        assert!(gui.resolve_target_window(None, Some("99")).await.is_err());
        assert_eq!(
            gui.preview("follow", 0, "", 960).await.unwrap_err(),
            "waiting"
        );
        policy.set_control_state(RuntimeControlState::Paused);
        assert_eq!(
            gui.preview("fixed", 2, "2", 960).await.unwrap_err(),
            "paused"
        );
    }
}
