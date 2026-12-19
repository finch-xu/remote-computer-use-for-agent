use crate::AppState;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::Json;
use rcua_protocol::{
    AppLaunchRequest, GuiActAndObserveRequest, GuiObserveRequest, GuiWaitRequest,
    ProcessExecRequest, ProcessStartRequest, ScriptRunRequest, WebActAndObserveRequest,
    WebCloseRequest, WebInspectRequest, WebObserveRequest, WebOpenRequest,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Debug, Deserialize)]
pub struct JsonRpcRequest {
    pub jsonrpc: String,
    #[serde(default)]
    pub id: Option<Value>,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

#[derive(Debug, Serialize)]
struct JsonRpcResponse {
    jsonrpc: &'static str,
    id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<JsonRpcError>,
}

#[derive(Debug, Serialize)]
struct JsonRpcError {
    code: i32,
    message: String,
}

pub async fn handle_mcp_post(
    State(state): State<AppState>,
    Json(req): Json<JsonRpcRequest>,
) -> impl IntoResponse {
    // Notifications have no `id` and expect 202 Accepted with empty body per MCP Streamable HTTP.
    let Some(id) = req.id else {
        return StatusCode::ACCEPTED.into_response();
    };

    let session = if req.method == "initialize" && state.config.read().performance.log_client {
        state.clients.register(&req.params["clientInfo"])
    } else {
        None
    };
    let response = match req.method.as_str() {
        "initialize" => ok(
            id,
            json!({
                "protocolVersion": "2025-03-26",
                "capabilities": {
                    "tools": { "listChanged": false }
                },
                "serverInfo": {
                    "name": "rcua",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }),
        ),
        "ping" => ok(id, json!({})),
        "tools/list" => ok(id, json!({ "tools": mcp_tool_definitions() })),
        "tools/call" => {
            let name = req
                .params
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            let mut args = req
                .params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));

            // Optional multi-node peer forwarding: pass `_peer` (peer id or name) to route to a LAN peer!
            let target_peer = args
                .as_object_mut()
                .and_then(|obj| obj.remove("_peer"))
                .and_then(|v| v.as_str().map(str::to_string));

            super::logs::update(|e| {
                e.operation = match name {
                    "node_info"
                    | "node_list_peers"
                    | "workspace_fs"
                    | "process_exec"
                    | "process_start"
                    | "process_logs"
                    | "process_stop"
                    | "script_run"
                    | "app_launch"
                    | "app_windows"
                    | "gui_observe"
                    | "gui_act_and_observe"
                    | "gui_wait"
                    | "web_open"
                    | "web_observe"
                    | "web_act_and_observe"
                    | "web_inspect"
                    | "web_close"
                    | "debug_crash_summary"
                    | "debug_cdp" => name,
                    _ => "unknown_tool",
                }
                .into();
                if target_peer.is_some() {
                    e.source = "Peer".into()
                }
            });
            if let Err(error) = state.policy.ensure_active() {
                ok(
                    id,
                    json!({"isError":true,"content":[{"type":"text","text":error.to_string()}]}),
                )
            } else if let Some(peer_key) = target_peer {
                match forward_tool_to_peer(&state, &peer_key, name, args).await {
                    Ok(tool_result) => ok(id, tool_result),
                    Err(err) => ok(
                        id,
                        json!({
                            "isError": true,
                            "content": [{ "type": "text", "text": err.to_string() }]
                        }),
                    ),
                }
            } else {
                match execute_tool(&state, name, args).await {
                    Ok(tool_result) => ok(id, tool_result),
                    Err(err) => ok(
                        id,
                        json!({
                            "isError": true,
                            "content": [{ "type": "text", "text": err.to_string() }]
                        }),
                    ),
                }
            }
        }
        other => err_resp(id, -32601, format!("Method not found: {other}")),
    };

    if response
        .result
        .as_ref()
        .and_then(|v| v["isError"].as_bool())
        == Some(true)
    {
        super::logs::update(|e| {
            e.status = "failed".into();
            e.reason = "tool_error".into()
        });
    }
    let mut response = Json(response).into_response();
    if let Some(key) = session {
        response
            .headers_mut()
            .insert("mcp-session-id", key.parse().unwrap());
    }
    response
}

fn ok(id: Value, result: Value) -> JsonRpcResponse {
    JsonRpcResponse {
        jsonrpc: "2.0",
        id,
        result: Some(result),
        error: None,
    }
}

fn err_resp(id: Value, code: i32, message: String) -> JsonRpcResponse {
    JsonRpcResponse {
        jsonrpc: "2.0",
        id,
        result: None,
        error: Some(JsonRpcError { code, message }),
    }
}

fn image_schema() -> Value {
    json!({"type":"object","properties":{
    "profile":{"enum":["auto","economy","hd","original"]},
    "max_dimension":{"type":"integer","minimum":1,"maximum":4096},
    "target_kib":{"type":"integer","minimum":16,"maximum":8192},
    "region":{"type":"array","items":{"type":"integer","minimum":0},"minItems":4,"maxItems":4,"description":"Crop native pixels [x,y,width,height]. Use image_info.frame_id for clicks on this crop."}
    }})
}
fn mcp_tool_definitions() -> Value {
    json!([
        {
            "name": "node_info",
            "description": "Inspect this remote desktop node: OS, displays/DPI, installed toolchains (cargo/go/node/tauri), script runtimes (uv/python/bun), allowed workspace directories, and OS permission status. Pass optional `_peer` to target another configured LAN node.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "_peer": { "type": "string", "description": "Optional configured LAN peer ID or name to forward this tool call to" }
                }
            }
        },
        {
            "name": "node_list_peers",
            "description": "List configured LAN peers and auto-discovered mDNS rcua nodes on the local network. Any tool can include `_peer` (peer id or name) in its arguments to execute on that peer.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "workspace_fs",
            "description": "Read, list, write, or create directories strictly inside authorized workspace directories.",
            "inputSchema": {
                "type": "object",
                "required": ["action", "path"],
                "properties": {
                    "action": { "type": "string", "enum": ["list", "read", "write", "mkdir"] },
                    "path": { "type": "string", "description": "Target path inside an allowed workspace root" },
                    "content": { "type": "string", "description": "UTF-8 file content when action is 'write'" }
                }
            }
        },
        {
            "name": "process_exec",
            "description": "Synchronously run a build, package, or test command (e.g. cargo build, npm run tauri build, go build) subject to host command policy.",
            "inputSchema": {
                "type": "object",
                "required": ["program", "cwd"],
                "properties": {
                    "program": { "type": "string" },
                    "args": { "type": "array", "items": { "type": "string" } },
                    "cwd": { "type": "string" },
                    "env": { "type": "object", "additionalProperties": { "type": "string" } },
                    "timeout_secs": { "type": "integer", "default": 300 }
                }
            }
        },
        {
            "name": "process_start",
            "description": "Start a long-running background process (e.g. cargo tauri dev, go run) and return its proc_id.",
            "inputSchema": {
                "type": "object",
                "required": ["program", "cwd"],
                "properties": {
                    "program": { "type": "string" },
                    "args": { "type": "array", "items": { "type": "string" } },
                    "cwd": { "type": "string" },
                    "env": { "type": "object", "additionalProperties": { "type": "string" } },
                    "label": { "type": "string" }
                }
            }
        },
        {
            "name": "process_logs",
            "description": "Read incremental stdout/stderr logs for a managed process or app using a cursor.",
            "inputSchema": {
                "type": "object",
                "required": ["proc_id"],
                "properties": {
                    "proc_id": { "type": "string" },
                    "cursor": { "type": "integer", "default": 0 },
                    "max_lines": { "type": "integer", "default": 120 },
                    "filter": { "type": "string", "description": "Optional regex filter" }
                }
            }
        },
        {
            "name": "process_stop",
            "description": "Terminate a managed process or launched GUI app and its child process tree.",
            "inputSchema": {
                "type": "object",
                "required": ["proc_id"],
                "properties": { "proc_id": { "type": "string" } }
            }
        },
        {
            "name": "script_run",
            "description": "Run an Agent-authored Python, TypeScript, or JavaScript script inside an authorized workspace. Automatically injects RCUA_LOCAL_API, RCUA_SCRIPT_TOKEN, and rcua_helper.py / rcua_helper.mjs for fast Code-Mode GUI loops, assertions, and file verification.",
            "inputSchema": {
                "type": "object",
                "required": ["runtime", "code", "cwd"],
                "properties": {
                    "runtime": { "type": "string", "enum": ["python", "type_script", "java_script"] },
                    "code": { "type": "string" },
                    "cwd": { "type": "string" },
                    "args": { "type": "array", "items": { "type": "string" } },
                    "packages": { "type": "array", "items": { "type": "string" } },
                    "timeout_secs": { "type": "integer", "default": 120 }
                }
            }
        },
        {
            "name": "app_launch",
            "description": "Launch a target cross-platform GUI app (Tauri 2, Rust GPUI, Go GUI, etc.) with RUST_BACKTRACE=1, optional WebView2 CDP debugging port, PID-to-window tracking, and initial window screenshot.",
            "inputSchema": {
                "type": "object",
                "required": ["program", "cwd"],
                "properties": {
                    "program": { "type": "string" },
                    "args": { "type": "array", "items": { "type": "string" } },
                    "cwd": { "type": "string" },
                    "env": { "type": "object", "additionalProperties": { "type": "string" } },
                    "enable_cdp": { "type": "boolean", "default": false },
                    "cdp_port": { "type": "integer", "default": 9222 },
                    "rust_backtrace": { "type": "boolean", "default": true },
                    "image":image_schema(),
                    "wait_for_window_ms": { "type": "integer", "default": 2500 }
                }
            }
        },
        {
            "name": "app_windows",
            "description": "List active desktop windows (optionally filtered to a specific launched app_id) with logical bounds and DPI scale.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "app_id": { "type": "string" }
                }
            }
        },
        {
            "name": "gui_observe",
            "description": "Capture the current state of a target app window (or primary display): compressed screenshot (optional 100px screenshot coordinate grid for GPUI/custom canvases), compact accessibility tree (supports a11y_query, a11y_max_elements, a11y_max_depth, a11y_tree_format on cua-driver v0.76+), and incremental app stdout/stderr logs.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "app_id": { "type": "string" },
                    "window_id": { "type": "string" },
                    "include_screenshot": { "type": "boolean", "default": true },
                    "include_a11y": { "type": "boolean", "default": true },
                    "a11y_query": { "type": "string", "description": "Optional case-insensitive substring filter (supports `a|b`) to return only matching accessibility rows and their ancestors." },
                    "a11y_max_elements": { "type": "integer", "minimum": 1, "description": "Optional cap on accessibility nodes walked." },
                    "a11y_max_depth": { "type": "integer", "minimum": 1, "description": "Optional max tree depth for accessibility walk." },
                    "a11y_tree_format": { "type": "string", "enum": ["markdown", "elements", "both"], "description": "Return compact markdown tree (default), structured elements array, or both." },
                    "coordinate_grid": { "type": "boolean", "default": false },
                    "image":image_schema(),
                    "since":{"type":"string","description":"Optional window accessibility diff against latest or a snapshot ID, when supported."},
                    "max_width": { "type": "integer","description":"Legacy capture edge limit. Prefer image.max_dimension." }
                }
            }
        },
        {
            "name": "gui_act_and_observe",
            "description": "Execute one or more GUI actions (click, click_a11y, set_value_a11y, invoke_menu, move, drag, type_text [supports optional a11y_id], hotkey, scroll, wait_ms) on a target window, wait for visual settling, and return a unified telemetry bundle: visual_diff_ratio, ui_changed, new screenshot, a11y tree (plus snapshot_id/elements when requested), incremental logs, and crash/panic status.",
            "inputSchema": {
                "type": "object",
                "required": ["actions"],
                "properties": {
                    "app_id": { "type": "string" },
                    "window_id": { "type": "string" },
                    "actions": { "type": "array", "items": { "type": "object" } },
                    "image":image_schema(),
                    "frame_id":{"type":"string","description":"Pass the last image_info.frame_id when acting on screenshot pixels. Required for cropped or rescaled images."},
                    "settle_timeout_ms": { "type": "integer", "default": 1200 },
                    "include_screenshot": { "type": "boolean", "default": true },
                    "include_a11y": { "type": "boolean", "default": true },
                    "a11y_query": { "type": "string" },
                    "a11y_max_elements": { "type": "integer", "minimum": 1 },
                    "a11y_max_depth": { "type": "integer", "minimum": 1 },
                    "a11y_tree_format": { "type": "string", "enum": ["markdown", "elements", "both"] },
                    "coordinate_grid": { "type": "boolean", "default": false }
                }
            }
        },
        {
            "name": "gui_wait",
            "description": "Wait for a GUI condition to become true: window_ready (app window opens), visual_stable (UI finishes animating), or text_present (text appears in accessibility tree).",
            "inputSchema": {
                "type": "object",
                "required": ["condition"],
                "properties": {
                    "app_id": { "type": "string" },
                    "window_id": { "type": "string" },
                    "condition": { "type": "string", "enum": ["window_ready", "visual_stable", "text_present"] },
                    "text": { "type": "string", "description": "Substring to wait for when condition is text_present" },
                    "timeout_ms": { "type": "integer", "default": 5000 }
                }
            }
        },
        {
            "name": "web_open",
            "description": "Open a URL in an isolated browser session via agent-browser (CDP) OR attach to a managed desktop WebView (Tauri 2 WebView2 / Electron / Wails) via app_id or cdp_target. Returns initial page URL, title, compact @eN interactive snapshot, console errors, failed network requests, and optional screenshot.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session": { "type": "string", "description": "Optional isolated browser session label (default: rcua-default)" },
                    "url": { "type": "string", "description": "Target http://, https://, or workspace-jailed file:// URL" },
                    "app_id": { "type": "string", "description": "Managed app_id launched via app_launch(enable_cdp=true) to attach to over CDP" },
                    "cdp_target": { "type": "string", "description": "Explicit CDP port or HTTP/WS endpoint (subject to host gui_scope policy)" },
                    "headless": { "type": "boolean", "default": true },
                    "viewport": { "type": "array", "items": { "type": "integer", "minimum": 240 }, "minItems": 2, "maxItems": 2 },
                    "include_snapshot": { "type": "boolean", "default": true },
                    "include_screenshot": { "type": "boolean", "default": false },
                    "annotate": { "type": "boolean", "default": false, "description": "Overlay @eN ref badges on the returned screenshot" },
                    "image": image_schema()
                }
            }
        },
        {
            "name": "web_observe",
            "description": "Inspect the active web page via agent-browser: returns compact @eN interactive snapshot (supports delta/selector/depth), console/runtime error summary, failed HTTP 4xx/5xx requests, and optional annotated screenshot.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session": { "type": "string" },
                    "interactive": { "type": "boolean", "default": true },
                    "compact": { "type": "boolean", "default": false },
                    "delta": { "type": "boolean", "default": false },
                    "selector": { "type": "string" },
                    "depth": { "type": "integer", "minimum": 1 },
                    "include_screenshot": { "type": "boolean", "default": false },
                    "annotate": { "type": "boolean", "default": false },
                    "include_diagnostics": { "type": "boolean", "default": true },
                    "image": image_schema()
                }
            }
        },
        {
            "name": "web_act_and_observe",
            "description": "Execute one or more web actions (open, click, fill, type, press, hover, select, check, scroll, wait_for, eval, cookies_set, storage_set, dialog, navigate, tab_switch) using @eN refs or CSS selectors, then return updated snapshot, console errors, failed network requests, and optional screenshot.",
            "inputSchema": {
                "type": "object",
                "required": ["actions"],
                "properties": {
                    "session": { "type": "string" },
                    "actions": { "type": "array", "items": { "type": "object" } },
                    "include_snapshot": { "type": "boolean", "default": true },
                    "delta": { "type": "boolean", "default": false },
                    "include_screenshot": { "type": "boolean", "default": false },
                    "annotate": { "type": "boolean", "default": false },
                    "include_diagnostics": { "type": "boolean", "default": true },
                    "image": image_schema()
                }
            }
        },
        {
            "name": "web_inspect",
            "description": "Deep web runtime inspection via agent-browser: network_requests, network_request (full headers/body by request_id), console, errors, cookies, storage, tabs, vitals, a11y_audit, or eval.",
            "inputSchema": {
                "type": "object",
                "required": ["kind"],
                "properties": {
                    "session": { "type": "string" },
                    "kind": { "type": "string", "enum": ["network_requests", "network_request", "console", "errors", "cookies", "storage", "tabs", "vitals", "a11y_audit", "eval"] },
                    "request_id": { "type": "string" },
                    "filter": { "type": "string" },
                    "status": { "type": "string" },
                    "method": { "type": "string" },
                    "storage_type": { "type": "string", "enum": ["local", "session"] },
                    "key": { "type": "string" },
                    "script": { "type": "string" },
                    "clear": { "type": "boolean", "default": false }
                }
            }
        },
        {
            "name": "web_close",
            "description": "Close a named agent-browser session (or all managed web sessions when all=true).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session": { "type": "string" },
                    "all": { "type": "boolean", "default": false }
                }
            }
        },
        {
            "name": "debug_crash_summary",
            "description": "Collect a complete crash report for a launched GUI app or process: exit code, extracted Rust/Go panic stacktrace, recent stderr tail, and a contact-sheet filmstrip of the last captured frames before crash.",
            "inputSchema": {
                "type": "object",
                "required": ["proc_id"],
                "properties": {
                    "proc_id": { "type": "string" }
                }
            }
        },
        {
            "name": "debug_cdp",
            "description": "Inspect local Chrome DevTools Protocol targets (for Tauri 2 WebView2 / Wails / Electron launched with enable_cdp=true).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "app_id": { "type": "string" },
                    "port": { "type": "integer", "default": 9222 }
                }
            }
        }

    ])
}

async fn execute_tool(state: &AppState, name: &str, args: Value) -> anyhow::Result<Value> {
    match name {
        "node_info" => {
            let info = state.collect_node_info_async().await;
            Ok(text_result(&serde_json::to_string_pretty(&info)?))
        }
        "node_list_peers" => {
            let (configured, discovered) = state.list_peers();
            Ok(text_result(&serde_json::to_string_pretty(&json!({
                "self": state.config.read().node_name,
                "configured_peers": configured.into_iter().map(|p| json!({
                    "id": p.id, "name": p.name, "url": p.url, "enabled": p.enabled
                })).collect::<Vec<_>>(),
                "discovered_lan_peers": discovered,
                "hint": "Pass `_peer`: '<peer_id_or_name>' in any tool's arguments to forward execution to that LAN computer."
            }))?))
        }
        "workspace_fs" => {
            let action = args
                .get("action")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("missing action"))?;
            let path = args
                .get("path")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("missing path"))?;
            let res = state.handle_workspace_fs(
                action,
                path,
                args.get("content").and_then(|v| v.as_str()),
            )?;
            Ok(text_result(&serde_json::to_string_pretty(&res)?))
        }
        "process_exec" => {
            let req: ProcessExecRequest = serde_json::from_value(args)?;
            let res = state.processes.exec(req).await?;
            super::logs::exit(res.exit_code, res.timed_out);
            Ok(text_result(&serde_json::to_string_pretty(&res)?))
        }
        "process_start" => {
            let req: ProcessStartRequest = serde_json::from_value(args)?;
            let res = state.processes.start_background(req).await?;
            super::logs::update(|e| e.target = format!("PID {}", res.pid));
            Ok(text_result(&serde_json::to_string_pretty(&res)?))
        }
        "process_logs" => {
            let proc_id = args
                .get("proc_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("missing proc_id"))?;
            let cursor = args
                .get("cursor")
                .and_then(|v| v.as_u64())
                .map(|v| v as usize);
            let max_lines = args
                .get("max_lines")
                .and_then(|v| v.as_u64())
                .unwrap_or(120) as usize;
            let filter = args.get("filter").and_then(|v| v.as_str());
            let res = state.processes.logs(proc_id, cursor, max_lines, filter)?;
            Ok(text_result(&serde_json::to_string_pretty(&res)?))
        }
        "process_stop" => {
            let proc_id = args
                .get("proc_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("missing proc_id"))?;
            let res = state.processes.stop(proc_id)?;
            Ok(text_result(&serde_json::to_string_pretty(&res)?))
        }
        "script_run" => {
            let req: ScriptRunRequest = serde_json::from_value(args)?;
            let res = state.run_script(req).await?;
            super::logs::exit(res.exit_code, res.timed_out);
            Ok(text_result(&serde_json::to_string_pretty(&res)?))
        }
        "app_launch" => {
            let req: AppLaunchRequest = serde_json::from_value(args)?;
            let res = state.launch_app(req).await?;
            super::logs::update(|e| e.target = format!("PID {}", res.app.pid));
            let mut content = vec![json!({
                "type": "text",
                "text": serde_json::to_string_pretty(&json!({
                    "app": res.app,
                    "windows": res.windows, "image_info":res.image_info
                }))?
            })];
            if let Some(img) = res.initial_screenshot_b64 {
                content.push(json!({
                    "type": "image",
                    "data": img,
                    "mimeType": if res.image_info.as_ref().is_some_and(|i|i.format=="png") {"image/png"}else{"image/jpeg"}
                }));
            }
            Ok(json!({ "content": content }))
        }
        "app_windows" => {
            let app_id = args.get("app_id").and_then(|v| v.as_str());
            let wins = state.gui.list_windows(app_id).await?;
            Ok(text_result(&serde_json::to_string_pretty(&wins)?))
        }
        "gui_observe" => {
            let req: GuiObserveRequest = serde_json::from_value(args)?;
            let res = state.gui.observe(req).await?;
            if let Some(w) = &res.window {
                super::logs::target(w)
            }
            let meta = json!({
                "driver": res.driver, "image_info":res.image_info,
                "app_alive": res.app_alive,
                "window": res.window,
                "a11y_tree_compact": res.a11y_tree_compact,
                "a11y_snapshot_id": res.a11y_snapshot_id,
                "a11y_truncated": res.a11y_truncated,
                "a11y_elements": res.a11y_elements,
                "logs_delta": res.logs_delta,
                "panic_summary": res.panic_summary,
            });
            let mut content = vec![json!({
                "type": "text",
                "text": serde_json::to_string_pretty(&meta)?
            })];
            if let (Some(mime), Some(b64)) = (res.screenshot_mime, res.screenshot_b64) {
                content.push(json!({
                    "type": "image",
                    "data": b64,
                    "mimeType": mime
                }));
            }
            Ok(json!({ "content": content }))
        }
        "gui_act_and_observe" => {
            let req: GuiActAndObserveRequest = serde_json::from_value(args)?;
            super::logs::actions(&req);
            let res = state.gui.act_and_observe(req).await?;
            if let Some(w) = &res.window {
                super::logs::target(w)
            }
            let meta = json!({
                "driver": res.driver, "image_info":res.image_info,
                "actions_executed": res.actions_executed,
                "app_alive": res.app_alive,
                "ui_changed": res.ui_changed,
                "visual_diff_ratio": res.visual_diff_ratio,
                "window": res.window,
                "a11y_tree_compact": res.a11y_tree_compact,
                "a11y_snapshot_id": res.a11y_snapshot_id,
                "a11y_truncated": res.a11y_truncated,
                "a11y_elements": res.a11y_elements,
                "logs_delta": res.logs_delta,
                "panic_summary": res.panic_summary,
            });
            let mut content = vec![json!({
                "type": "text",
                "text": serde_json::to_string_pretty(&meta)?
            })];
            if let (Some(mime), Some(b64)) = (res.screenshot_mime, res.screenshot_b64) {
                content.push(json!({
                    "type": "image",
                    "data": b64,
                    "mimeType": mime
                }));
            }
            Ok(json!({ "content": content }))
        }
        "gui_wait" => {
            let req: GuiWaitRequest = serde_json::from_value(args)?;
            let res = state.gui.wait_for(req).await?;
            if !res.satisfied {
                super::logs::exit(0, true)
            }
            if let Some(w) = &res.window {
                super::logs::target(w)
            }
            Ok(text_result(&serde_json::to_string_pretty(&res)?))
        }
        "web_open" => {
            let req: WebOpenRequest = serde_json::from_value(args)?;
            let res = state.web.open(req).await?;
            super::logs::update(|e| e.target = format!("web:{}", res.session));
            Ok(web_observe_mcp_result(&res)?)
        }
        "web_observe" => {
            let req: WebObserveRequest = serde_json::from_value(args)?;
            let res = state.web.observe(req).await?;
            super::logs::update(|e| e.target = format!("web:{}", res.session));
            Ok(web_observe_mcp_result(&res)?)
        }
        "web_act_and_observe" => {
            let req: WebActAndObserveRequest = serde_json::from_value(args)?;
            super::logs::web_actions(&req);
            let res = state.web.act_and_observe(req).await?;
            super::logs::update(|e| e.target = format!("web:{}", res.session));
            let meta = json!({
                "driver": res.driver,
                "session": res.session,
                "actions_executed": res.actions_executed,
                "last_action_output": res.last_action_output,
                "url": res.url,
                "title": res.title,
                "snapshot": res.snapshot,
                "console_errors": res.console_errors,
                "failed_requests": res.failed_requests,
                "image_info": res.image_info,
            });
            let mut content = vec![json!({
                "type": "text",
                "text": serde_json::to_string_pretty(&meta)?
            })];
            if let (Some(mime), Some(b64)) = (&res.screenshot_mime, &res.screenshot_b64) {
                super::logs::image(b64);
                content.push(json!({
                    "type": "image",
                    "data": b64,
                    "mimeType": mime
                }));
            }
            Ok(json!({ "content": content }))
        }
        "web_inspect" => {
            let req: WebInspectRequest = serde_json::from_value(args)?;
            let res = state.web.inspect(req).await?;
            Ok(text_result(&serde_json::to_string_pretty(&res)?))
        }
        "web_close" => {
            let req: WebCloseRequest = serde_json::from_value(args)?;
            let res = state.web.close(req).await?;
            Ok(text_result(&serde_json::to_string_pretty(&res)?))
        }
        "debug_crash_summary" => {
            let proc_id = args
                .get("proc_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("missing proc_id"))?;
            let summary = state.build_crash_summary(proc_id)?;
            let meta = json!({
                "proc_id": summary.proc_id,
                "running": summary.running,
                "exit_code": summary.exit_code,
                "panic_summary": summary.panic_summary,
                "recent_stderr": summary.recent_stderr,
                "frames_captured": summary.frames_captured,
            });
            let mut content = vec![json!({
                "type": "text",
                "text": serde_json::to_string_pretty(&meta)?
            })];
            if let (Some(mime), Some(b64)) = (summary.flight_record_mime, summary.flight_record_b64)
            {
                content.push(json!({
                    "type": "image",
                    "data": b64,
                    "mimeType": mime
                }));
            }
            Ok(json!({ "content": content }))
        }
        "debug_cdp" => {
            let port = args
                .get("app_id")
                .and_then(|v| v.as_str())
                .and_then(|id| state.processes.get_process(id))
                .and_then(|p| p.cdp_port)
                .or_else(|| args.get("port").and_then(|v| v.as_u64()).map(|p| p as u16))
                .unwrap_or(9222);
            let url = format!("http://127.0.0.1:{port}/json");
            let client = reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(5))
                .build()?;
            let targets: Value = client.get(&url).send().await?.json().await?;
            Ok(text_result(&serde_json::to_string_pretty(&json!({
                "cdp_endpoint": url,
                "targets": targets,
                "hint": "Pass app_id or cdp_target to web_open to attach agent-browser for interactive DOM, console, and network testing."
            }))?))
        }
        other => Err(anyhow::anyhow!("Unknown MCP tool: {other}")),
    }
}

fn text_result(text: &str) -> Value {
    json!({
        "content": [{ "type": "text", "text": text }]
    })
}

fn web_observe_mcp_result(res: &rcua_protocol::WebObserveResult) -> anyhow::Result<Value> {
    let meta = json!({
        "driver": res.driver,
        "session": res.session,
        "url": res.url,
        "title": res.title,
        "snapshot": res.snapshot,
        "console_errors": res.console_errors,
        "failed_requests": res.failed_requests,
        "image_info": res.image_info,
    });
    let mut content = vec![json!({
        "type": "text",
        "text": serde_json::to_string_pretty(&meta)?
    })];
    if let (Some(mime), Some(b64)) = (&res.screenshot_mime, &res.screenshot_b64) {
        super::logs::image(b64);
        content.push(json!({
            "type": "image",
            "data": b64,
            "mimeType": mime
        }));
    }
    Ok(json!({ "content": content }))
}

async fn forward_tool_to_peer(
    state: &AppState,
    peer_key: &str,
    tool_name: &str,
    args: Value,
) -> anyhow::Result<Value> {
    let peer = state
        .config
        .read()
        .peers
        .iter()
        .find(|p| {
            p.enabled
                && (p.id.eq_ignore_ascii_case(peer_key) || p.name.eq_ignore_ascii_case(peer_key))
        })
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("Unknown or disabled LAN peer: '{peer_key}'"))?;

    let mcp_url = format!("{}/mcp", peer.url.trim_end_matches('/'));
    let payload = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {
            "name": tool_name,
            "arguments": args
        }
    });

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(300))
        .build()?;
    let mut headers = axum::http::HeaderMap::new();
    super::logs::update(|e| {
        e.peer = Some(peer.name.clone());
        for (header, value) in [
            ("x-rcua-trace", &e.trace_id),
            ("x-rcua-client", &e.client_name),
            ("x-rcua-client-version", &e.client_version),
            ("x-rcua-client-name", &e.client_id),
            ("x-rcua-via", &e.node),
        ] {
            if let Some(value) = value.as_ref().filter(|s| s.is_ascii()) {
                if let Ok(v) = value.parse::<axum::http::HeaderValue>() {
                    headers.insert(header, v);
                }
            }
        }
    });
    let resp = client
        .post(&mcp_url)
        .headers(headers)
        .bearer_auth(&peer.token)
        .json(&payload)
        .send()
        .await?;

    if !resp.status().is_success() {
        return Err(anyhow::anyhow!(
            "Peer '{}' returned HTTP {}: {}",
            peer.name,
            resp.status(),
            resp.text().await.unwrap_or_default()
        ));
    }

    let body: Value = resp.json().await?;
    if let Some(res) = body.get("result") {
        if let Some(content) = res["content"].as_array() {
            for part in content {
                if part["type"] == "image" {
                    if let Some(data) = part["data"].as_str() {
                        super::logs::image(data)
                    }
                }
            }
        }
        Ok(res.clone())
    } else if let Some(err) = body.get("error") {
        Err(anyhow::anyhow!("Peer '{}' MCP error: {err}", peer.name))
    } else {
        Err(anyhow::anyhow!(
            "Invalid MCP response from peer '{}'",
            peer.name
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_tool_list_exposes_all_20_tools_with_schemas() {
        let tools = mcp_tool_definitions();
        let arr = tools.as_array().expect("tools array");
        assert_eq!(arr.len(), 20);
        let names: Vec<&str> = arr
            .iter()
            .filter_map(|t| t.get("name").and_then(Value::as_str))
            .collect();
        for required in [
            "gui_observe",
            "gui_act_and_observe",
            "web_open",
            "web_observe",
            "web_act_and_observe",
            "web_inspect",
            "web_close",
            "debug_cdp",
        ] {
            assert!(names.contains(&required), "missing MCP tool: {required}");
        }
        for tool in arr {
            assert!(
                tool.get("inputSchema").is_some_and(Value::is_object),
                "tool {:?} missing inputSchema",
                tool.get("name")
            );
        }
        let gui_obs = arr
            .iter()
            .find(|t| t["name"] == "gui_observe")
            .expect("gui_observe");
        let props = gui_obs.pointer("/inputSchema/properties").unwrap();
        for key in [
            "a11y_query",
            "a11y_max_elements",
            "a11y_max_depth",
            "a11y_tree_format",
        ] {
            assert!(props.get(key).is_some(), "gui_observe missing {key}");
        }
    }
}
