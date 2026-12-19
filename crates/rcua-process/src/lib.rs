use anyhow::{anyhow, Context, Result};
use chrono::Utc;
use parking_lot::RwLock;
use rcua_platform::{find_in_path, kill_process_tree, new_hidden_command};
use rcua_policy::PolicyEngine;
use rcua_protocol::{
    AppLaunchRequest, LogLine, ProcessExecRequest, ProcessExecResult, ProcessInfo,
    ProcessLogsResponse, ProcessStartRequest, ScriptRunRequest, ScriptRunResult, ScriptRuntime,
};
use regex::Regex;
use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use uuid::Uuid;

const MAX_LOG_LINES_PER_PROCESS: usize = 2000;
const MAX_OUTPUT_CHARS: usize = 64_000;

struct ManagedProcessState {
    info: ProcessInfo,
    logs: VecDeque<LogLine>,
    next_seq: usize,
    last_observe_cursor: usize,
}

#[derive(Clone)]
pub struct ProcessManager {
    policy: Arc<PolicyEngine>,
    processes: Arc<RwLock<HashMap<String, Arc<RwLock<ManagedProcessState>>>>>,
}

impl ProcessManager {
    pub fn new(policy: Arc<PolicyEngine>) -> Self {
        Self {
            policy,
            processes: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    /// Execute a build/package/test command synchronously with policy checks and timeout.
    pub async fn exec(&self, req: ProcessExecRequest) -> Result<ProcessExecResult> {
        let valid_cwd = self
            .policy
            .validate_command(&req.program, &req.args, &req.cwd)?;

        self.policy.record_audit(
            "process_exec",
            &format!("{} {}", req.program, req.args.join(" ")),
            true,
            Some(format!("cwd={}", valid_cwd.display())),
            None,
        );

        let filtered_env = self.policy.filter_env(&req.env);
        let started = Instant::now();

        let mut cmd = Command::from(new_hidden_command(&req.program));
        cmd.args(&req.args)
            .current_dir(&valid_cwd)
            .env_clear()
            .envs(&filtered_env)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let child = cmd
            .spawn()
            .with_context(|| format!("failed to spawn '{}'", req.program))?;
        let pid = child.id().unwrap_or(0);

        let timeout = Duration::from_secs(req.timeout_secs.clamp(1, 1800));
        match tokio::time::timeout(timeout, child.wait_with_output()).await {
            Ok(Ok(output)) => {
                let stdout = truncate_tail(String::from_utf8_lossy(&output.stdout).as_ref());
                let stderr = truncate_tail(String::from_utf8_lossy(&output.stderr).as_ref());
                let panic_summary = extract_panic_summary(&stderr)
                    .or_else(|| extract_panic_summary(&stdout));
                Ok(ProcessExecResult {
                    exit_code: output.status.code().unwrap_or(-1),
                    timed_out: false,
                    duration_ms: started.elapsed().as_millis() as u64,
                    stdout,
                    stderr,
                    panic_summary,
                })
            }
            Ok(Err(e)) => Err(anyhow!("process wait failed: {e}")),
            Err(_) => {
                if pid > 0 {
                    kill_process_tree(pid);
                }
                Ok(ProcessExecResult {
                    exit_code: -1,
                    timed_out: true,
                    duration_ms: started.elapsed().as_millis() as u64,
                    stdout: String::new(),
                    stderr: format!("Process timed out after {}s and was terminated", timeout.as_secs()),
                    panic_summary: None,
                })
            }
        }
    }

    /// Start a background process (dev server, build watch, or managed GUI app).
    pub async fn start_background(&self, req: ProcessStartRequest) -> Result<ProcessInfo> {
        self.spawn_managed(
            &req.program,
            &req.args,
            &req.cwd,
            &req.env,
            req.label,
            None,
            false,
        )
        .await
    }

    /// Launch a target GUI application with debugging instrumentation (`RUST_BACKTRACE=1`,
    /// optional WebView2 CDP port injection on Windows) and register its PID for window scope locking.
    pub async fn launch_app(&self, req: &AppLaunchRequest) -> Result<ProcessInfo> {
        let mut env = req.env.clone();
        if req.rust_backtrace {
            env.entry("RUST_BACKTRACE".into())
                .or_insert_with(|| "1".into());
        }
        let cdp_port = if req.enable_cdp {
            let port = req.cdp_port.unwrap_or(9222);
            // Tauri 2 / Wails WebView2 on Windows honors WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS
            env.entry("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS".into())
                .or_insert_with(|| format!("--remote-debugging-port={port}"));
            env.entry("RCUA_CDP_PORT".into())
                .or_insert_with(|| port.to_string());
            Some(port)
        } else {
            None
        };

        self.spawn_managed(
            &req.program,
            &req.args,
            &req.cwd,
            &env,
            Some(format!("app:{}", req.program)),
            cdp_port,
            true,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn spawn_managed(
        &self,
        program: &str,
        args: &[String],
        cwd: &str,
        extra_env: &HashMap<String, String>,
        label: Option<String>,
        cdp_port: Option<u16>,
        register_gui_pid: bool,
    ) -> Result<ProcessInfo> {
        let valid_cwd = self.policy.validate_command(program, args, cwd)?;
        let filtered_env = self.policy.filter_env(extra_env);

        let mut cmd = Command::from(new_hidden_command(program));
        cmd.args(args)
            .current_dir(&valid_cwd)
            .env_clear()
            .envs(&filtered_env)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = cmd
            .spawn()
            .with_context(|| format!("failed to spawn '{program}'"))?;
        let pid = child.id().unwrap_or(0);
        let proc_id = format!("proc_{}", &Uuid::new_v4().to_string()[..8]);

        if register_gui_pid && pid > 0 {
            self.policy.register_managed_pid(pid);
        }

        let info = ProcessInfo {
            proc_id: proc_id.clone(),
            pid,
            program: program.to_string(),
            cwd: valid_cwd.to_string_lossy().to_string(),
            label,
            running: true,
            exit_code: None,
            started_at: Utc::now(),
            cdp_port,
            panic_summary: None,
        };

        let state = Arc::new(RwLock::new(ManagedProcessState {
            info: info.clone(),
            logs: VecDeque::with_capacity(256),
            next_seq: 0,
            last_observe_cursor: 0,
        }));

        self.processes
            .write()
            .insert(proc_id.clone(), Arc::clone(&state));

        self.policy.record_audit(
            if register_gui_pid {
                "app_launch"
            } else {
                "process_start"
            },
            &format!("Started {} (pid={pid}, id={proc_id})", program),
            true,
            Some(format!("cwd={}", valid_cwd.display())),
            None,
        );

        if let Some(stdout) = child.stdout.take() {
            let st = Arc::clone(&state);
            tokio::spawn(async move {
                let mut reader = BufReader::new(stdout).lines();
                while let Ok(Some(line)) = reader.next_line().await {
                    push_log_line(&st, "stdout", line);
                }
            });
        }

        if let Some(stderr) = child.stderr.take() {
            let st = Arc::clone(&state);
            tokio::spawn(async move {
                let mut reader = BufReader::new(stderr).lines();
                while let Ok(Some(line)) = reader.next_line().await {
                    push_log_line(&st, "stderr", line);
                }
            });
        }

        let policy_ref = Arc::clone(&self.policy);
        let st_wait = Arc::clone(&state);
        tokio::spawn(async move {
            let exit_code = match child.wait().await {
                Ok(status) => status.code().unwrap_or(-1),
                Err(_) => -1,
            };
            if register_gui_pid && pid > 0 {
                policy_ref.unregister_managed_pid(pid);
            }
            let mut guard = st_wait.write();
            guard.info.running = false;
            guard.info.exit_code = Some(exit_code);
            let stderr_text: String = guard
                .logs
                .iter()
                .filter(|l| l.stream == "stderr")
                .map(|l| l.text.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            guard.info.panic_summary = extract_panic_summary(&stderr_text);
        });

        Ok(info)
    }

    pub fn list_processes(&self) -> Vec<ProcessInfo> {
        self.processes
            .read()
            .values()
            .map(|st| st.read().info.clone())
            .collect()
    }

    pub fn get_process(&self, proc_id: &str) -> Option<ProcessInfo> {
        self.processes
            .read()
            .get(proc_id)
            .map(|st| st.read().info.clone())
    }

    pub fn logs(
        &self,
        proc_id: &str,
        cursor: Option<usize>,
        max_lines: usize,
        filter: Option<&str>,
    ) -> Result<ProcessLogsResponse> {
        let st = self
            .processes
            .read()
            .get(proc_id)
            .cloned()
            .ok_or_else(|| anyhow!("unknown proc_id: {proc_id}"))?;

        let guard = st.read();
        let start_seq = cursor.unwrap_or(0);
        let regex = filter.and_then(|pat| Regex::new(pat).ok());

        let mut lines: Vec<LogLine> = guard
            .logs
            .iter()
            .filter(|l| l.seq >= start_seq)
            .filter(|l| match &regex {
                Some(re) => re.is_match(&l.text),
                None => true,
            })
            .cloned()
            .collect();

        let cap = max_lines.clamp(1, 500);
        if lines.len() > cap {
            lines = lines.split_off(lines.len() - cap);
        }

        Ok(ProcessLogsResponse {
            proc_id: proc_id.to_string(),
            running: guard.info.running,
            exit_code: guard.info.exit_code,
            next_cursor: guard.next_seq,
            lines,
            panic_summary: guard.info.panic_summary.clone(),
        })
    }

    /// Pull incremental logs emitted since the previous GUI observation for `proc_id`.
    pub fn take_observe_logs_delta(&self, proc_id: &str) -> (Option<bool>, Vec<LogLine>, Option<String>) {
        let Some(st) = self.processes.read().get(proc_id).cloned() else {
            return (None, Vec::new(), None);
        };
        let mut guard = st.write();
        let from = guard.last_observe_cursor;
        let mut delta: Vec<LogLine> = guard
            .logs
            .iter()
            .filter(|l| l.seq >= from)
            .cloned()
            .collect();
        if delta.len() > 80 {
            delta = delta.split_off(delta.len() - 80);
        }
        guard.last_observe_cursor = guard.next_seq;
        (
            Some(guard.info.running),
            delta,
            guard.info.panic_summary.clone(),
        )
    }

    pub fn stop(&self, proc_id: &str) -> Result<ProcessInfo> {
        let st = self
            .processes
            .read()
            .get(proc_id)
            .cloned()
            .ok_or_else(|| anyhow!("unknown proc_id: {proc_id}"))?;
        let pid = st.read().info.pid;
        if pid > 0 {
            kill_process_tree(pid);
            self.policy.unregister_managed_pid(pid);
        }
        let mut guard = st.write();
        guard.info.running = false;
        self.policy.record_audit(
            "process_stop",
            &format!("Stopped {proc_id} (pid={pid})"),
            true,
            None,
            None,
        );
        Ok(guard.info.clone())
    }

    /// Emergency kill switch: terminate all running managed processes immediately.
    pub fn kill_all(&self) -> usize {
        let items: Vec<Arc<RwLock<ManagedProcessState>>> =
            self.processes.read().values().cloned().collect();
        let mut killed = 0;
        for st in items {
            let mut guard = st.write();
            if guard.info.running && guard.info.pid > 0 {
                kill_process_tree(guard.info.pid);
                self.policy.unregister_managed_pid(guard.info.pid);
                guard.info.running = false;
                killed += 1;
            }
        }
        killed
    }

    /// Execute an Agent-authored Python / TypeScript / JavaScript script inside an isolated
    /// `.rcua-scripts` folder under the authorized workspace, optionally injecting Code-Mode
    /// `RCUA_LOCAL_API` + `RCUA_SCRIPT_TOKEN` + helper libraries.
    pub async fn run_script(
        &self,
        req: ScriptRunRequest,
        local_api_url: &str,
        script_token: Option<&str>,
    ) -> Result<ScriptRunResult> {
        let (valid_cwd, timeout_secs) = self.policy.validate_script(
            req.runtime,
            &req.cwd,
            &req.packages,
            req.timeout_secs,
        )?;

        let scripts_dir = valid_cwd.join(".rcua-scripts");
        std::fs::create_dir_all(&scripts_dir)?;

        // Write lightweight Code-Mode helpers so Agent scripts can directly call the local node API.
        write_code_mode_helpers(&scripts_dir)?;

        let ext = match req.runtime {
            ScriptRuntime::Python => "py",
            ScriptRuntime::TypeScript => "ts",
            ScriptRuntime::JavaScript => "mjs",
        };
        let script_file = scripts_dir.join(format!("run_{}.{ext}", &Uuid::new_v4().to_string()[..8]));
        std::fs::write(&script_file, &req.code)?;

        let (program, mut cmd_args, runtime_used) =
            resolve_script_command(req.runtime, &script_file, &req.packages)?;
        cmd_args.extend(req.args.clone());

        let mut extra_env = HashMap::new();
        let policy_cfg = self.policy.get_policy();
        if policy_cfg.script_policy.allow_local_api_callback {
            extra_env.insert("RCUA_LOCAL_API".into(), local_api_url.to_string());
            if let Some(tok) = script_token {
                extra_env.insert("RCUA_SCRIPT_TOKEN".into(), tok.to_string());
            }
            extra_env.insert(
                "PYTHONPATH".into(),
                scripts_dir.to_string_lossy().to_string(),
            );
        }

        self.policy.record_audit(
            "script_run",
            &format!("Running {:?} script via {runtime_used}", req.runtime),
            true,
            Some(format!("cwd={}", valid_cwd.display())),
            None,
        );

        let filtered_env = self.policy.filter_env(&extra_env);
        let started = Instant::now();

        let child = Command::from(new_hidden_command(&program))
            .args(&cmd_args)
            .current_dir(&valid_cwd)
            .env_clear()
            .envs(&filtered_env)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| format!("failed to spawn script runtime '{program}'"))?;
        let pid = child.id().unwrap_or(0);

        let result = match tokio::time::timeout(
            Duration::from_secs(timeout_secs),
            child.wait_with_output(),
        )
        .await
        {
            Ok(Ok(output)) => ScriptRunResult {
                runtime_used,
                exit_code: output.status.code().unwrap_or(-1),
                timed_out: false,
                duration_ms: started.elapsed().as_millis() as u64,
                stdout: truncate_tail(String::from_utf8_lossy(&output.stdout).as_ref()),
                stderr: truncate_tail(String::from_utf8_lossy(&output.stderr).as_ref()),
            },
            Ok(Err(e)) => return Err(anyhow!("script execution failed: {e}")),
            Err(_) => {
                if pid > 0 {
                    kill_process_tree(pid);
                }
                ScriptRunResult {
                    runtime_used,
                    exit_code: -1,
                    timed_out: true,
                    duration_ms: started.elapsed().as_millis() as u64,
                    stdout: String::new(),
                    stderr: format!("Script timed out after {timeout_secs}s and was terminated"),
                }
            }
        };

        // Clean up temporary script file after run
        let _ = std::fs::remove_file(&script_file);
        Ok(result)
    }
}

fn push_log_line(state: &Arc<RwLock<ManagedProcessState>>, stream: &str, text: String) {
    let mut guard = state.write();
    let seq = guard.next_seq;
    guard.next_seq += 1;
    if guard.logs.len() >= MAX_LOG_LINES_PER_PROCESS {
        guard.logs.pop_front();
    }
    guard.logs.push_back(LogLine {
        seq,
        stream: stream.to_string(),
        timestamp: Utc::now(),
        text,
    });
}

fn resolve_script_command(
    runtime: ScriptRuntime,
    script_file: &Path,
    packages: &[String],
) -> Result<(String, Vec<String>, String)> {
    let file_str = script_file.to_string_lossy().to_string();
    match runtime {
        ScriptRuntime::Python => {
            if let Some(uv) = find_in_path("uv") {
                let mut args = vec!["run".to_string()];
                for pkg in packages {
                    args.push("--with".to_string());
                    args.push(pkg.clone());
                }
                args.push(file_str);
                return Ok((uv.to_string_lossy().to_string(), args, "uv".into()));
            }
            if let Some(py) = find_in_path("python3").or_else(|| find_in_path("python")) {
                return Ok((
                    py.to_string_lossy().to_string(),
                    vec![file_str],
                    "python3".into(),
                ));
            }
            Err(anyhow!("No Python runtime (uv/python3/python) found on host"))
        }
        ScriptRuntime::TypeScript => {
            if let Some(bun) = find_in_path("bun") {
                return Ok((
                    bun.to_string_lossy().to_string(),
                    vec!["run".into(), file_str],
                    "bun".into(),
                ));
            }
            if let Some(tsx) = find_in_path("tsx") {
                return Ok((
                    tsx.to_string_lossy().to_string(),
                    vec![file_str],
                    "tsx".into(),
                ));
            }
            if let Some(node) = find_in_path("node") {
                return Ok((
                    node.to_string_lossy().to_string(),
                    vec!["--experimental-strip-types".into(), file_str],
                    "node".into(),
                ));
            }
            Err(anyhow!("No TypeScript runtime (bun/tsx/node) found on host"))
        }
        ScriptRuntime::JavaScript => {
            if let Some(bun) = find_in_path("bun") {
                return Ok((
                    bun.to_string_lossy().to_string(),
                    vec!["run".into(), file_str],
                    "bun".into(),
                ));
            }
            if let Some(node) = find_in_path("node") {
                return Ok((
                    node.to_string_lossy().to_string(),
                    vec![file_str],
                    "node".into(),
                ));
            }
            Err(anyhow!("No JavaScript runtime (bun/node) found on host"))
        }
    }
}

fn write_code_mode_helpers(scripts_dir: &Path) -> Result<()> {
    let py_helper = r#"import json, os, urllib.request

API = os.environ.get("RCUA_LOCAL_API", "http://127.0.0.1:9527")
TOKEN = os.environ.get("RCUA_SCRIPT_TOKEN", "")

def _call(method, path, payload=None):
    data = json.dumps(payload).encode("utf-8") if payload is not None else None
    req = urllib.request.Request(
        f"{API}{path}",
        data=data,
        method=method,
        headers={
            "Content-Type": "application/json",
            "Authorization": f"Bearer {TOKEN}",
        },
    )
    with urllib.request.urlopen(req, timeout=60) as resp:
        return json.loads(resp.read().decode("utf-8"))

def node_info():
    return _call("GET", "/api/node/info")

def observe(app_id=None, include_screenshot=False, include_a11y=True, a11y_query=None):
    return _call("POST", "/api/gui/observe", {
        "app_id": app_id,
        "include_screenshot": include_screenshot,
        "include_a11y": include_a11y,
        "a11y_query": a11y_query,
    })

def act(actions, app_id=None, include_screenshot=False, a11y_query=None):
    return _call("POST", "/api/gui/act", {
        "app_id": app_id,
        "actions": actions,
        "include_screenshot": include_screenshot,
        "a11y_query": a11y_query,
    })

def web_open(url=None, app_id=None, session=None, include_screenshot=False, annotate=False):
    return _call("POST", "/api/web/open", {
        "url": url,
        "app_id": app_id,
        "session": session,
        "include_screenshot": include_screenshot,
        "annotate": annotate,
    })

def web_observe(session=None, delta=False, include_screenshot=False, annotate=False):
    return _call("POST", "/api/web/observe", {
        "session": session,
        "delta": delta,
        "include_screenshot": include_screenshot,
        "annotate": annotate,
    })

def web_act(actions, session=None, delta=False, include_screenshot=False):
    return _call("POST", "/api/web/act", {
        "session": session,
        "actions": actions,
        "delta": delta,
        "include_screenshot": include_screenshot,
    })

def web_inspect(kind, session=None, **kwargs):
    return _call("POST", "/api/web/inspect", {"kind": kind, "session": session, **kwargs})

def web_close(session=None, all_sessions=False):
    return _call("POST", "/api/web/close", {"session": session, "all": all_sessions})

def logs(proc_id, cursor=0):
    return _call("GET", f"/api/processes/{proc_id}/logs?cursor={cursor}")
"#;

    let js_helper = r#"const API = process.env.RCUA_LOCAL_API || "http://127.0.0.1:9527";
const TOKEN = process.env.RCUA_SCRIPT_TOKEN || "";

async function call(method, path, payload) {
  const res = await fetch(`${API}${path}`, {
    method,
    headers: {
      "Content-Type": "application/json",
      "Authorization": `Bearer ${TOKEN}`,
    },
    body: payload !== undefined ? JSON.stringify(payload) : undefined,
  });
  if (!res.ok) throw new Error(`rcua API ${res.status}: ${await res.text()}`);
  return res.json();
}

export const nodeInfo = () => call("GET", "/api/node/info");
export const observe = (opts = {}) => call("POST", "/api/gui/observe", opts);
export const act = (actions, opts = {}) => call("POST", "/api/gui/act", { actions, ...opts });
export const webOpen = (opts = {}) => call("POST", "/api/web/open", opts);
export const webObserve = (opts = {}) => call("POST", "/api/web/observe", opts);
export const webAct = (actions, opts = {}) => call("POST", "/api/web/act", { actions, ...opts });
export const webInspect = (kind, opts = {}) => call("POST", "/api/web/inspect", { kind, ...opts });
export const webClose = (opts = {}) => call("POST", "/api/web/close", opts);
export const logs = (procId, cursor = 0) => call("GET", `/api/processes/${procId}/logs?cursor=${cursor}`);
"#;

    let py_path = scripts_dir.join("rcua_helper.py");
    std::fs::write(py_path, py_helper)?;
    let js_path = scripts_dir.join("rcua_helper.mjs");
    std::fs::write(js_path, js_helper)?;
    Ok(())
}

/// Extract concise Rust (`thread '...' panicked at ...`) or Go (`panic: ... / goroutine ...`)
/// crash summaries from process stderr/stdout.
pub fn extract_panic_summary(text: &str) -> Option<String> {
    let lines: Vec<&str> = text.lines().collect();
    for (idx, line) in lines.iter().enumerate() {
        let lower = line.to_lowercase();
        let is_rust_panic = lower.contains("panicked at");
        let is_go_panic = line.starts_with("panic:") || line.contains("fatal error:");
        let is_segfault = lower.contains("segmentation fault") || lower.contains("sigsegv");
        if is_rust_panic || is_go_panic || is_segfault {
            let end = (idx + 18).min(lines.len());
            return Some(lines[idx..end].join("\n"));
        }
    }
    None
}

fn truncate_tail(s: &str) -> String {
    if s.len() <= MAX_OUTPUT_CHARS {
        return s.to_string();
    }
    let start = s.len() - MAX_OUTPUT_CHARS;
    let safe_start = s.ceil_char_boundary(start);
    format!("...[truncated]...\n{}", &s[safe_start..])
}

#[cfg(test)]
mod tests {
    use super::*;
    use rcua_protocol::{AllowedRoot, PolicyConfig};

    #[test]
    fn extracts_rust_and_go_panics() {
        let rust_err = "INFO starting\nthread 'main' panicked at src/app.rs:42:9:\nindex out of bounds\nstack backtrace:\n  0: main";
        let summary = extract_panic_summary(rust_err).unwrap();
        assert!(summary.contains("panicked at src/app.rs:42:9"));

        let go_err = "panic: runtime error: invalid memory address\ngoroutine 1 [running]:\nmain.main()";
        let summary_go = extract_panic_summary(go_err).unwrap();
        assert!(summary_go.contains("goroutine 1"));
    }

    #[tokio::test]
    async fn runs_python_script_in_allowed_workspace() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = PolicyConfig::default();
        cfg.allowed_roots = vec![AllowedRoot {
            path: dir.path().to_string_lossy().to_string(),
            read_only: false,
            label: None,
        }];
        let policy = Arc::new(PolicyEngine::new(cfg));
        let pm = ProcessManager::new(policy);

        if find_in_path("python3").is_some() || find_in_path("uv").is_some() {
            let res = pm
                .run_script(
                    ScriptRunRequest {
                        runtime: ScriptRuntime::Python,
                        code: "import os; print('ok:' + os.environ.get('RCUA_LOCAL_API', ''))"
                            .into(),
                        cwd: dir.path().to_string_lossy().to_string(),
                        args: vec![],
                        packages: vec![],
                        timeout_secs: 15,
                    },
                    "http://127.0.0.1:9527",
                    Some("test_tok"),
                )
                .await
                .unwrap();
            assert_eq!(res.exit_code, 0);
            assert!(res.stdout.contains("ok:http://127.0.0.1:9527"));
        }
    }
}
