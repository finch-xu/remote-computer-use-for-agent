use chrono::Utc;
use parking_lot::RwLock;
use rcua_protocol::{
    AuditEvent, CommandPolicyMode, GuiScopeMode, PolicyConfig, RuntimeControlState, ScriptRuntime,
    WebPolicy, WindowInfo,
};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Component, Path, PathBuf};
use thiserror::Error;
use uuid::Uuid;

// Scope denial metadata to this request, even when several agents execute concurrently.
tokio::task_local! { static DENIAL: std::cell::RefCell<Option<String>>; }
pub async fn with_denial<F: std::future::Future>(future: F) -> (F::Output, Option<String>) {
    DENIAL
        .scope(std::cell::RefCell::new(None), async {
            (future.await, DENIAL.with(|d| d.take()))
        })
        .await
}
fn denied(kind: &str) {
    let _ = DENIAL.try_with(|d| *d.borrow_mut() = Some(kind.into()));
}

const MAX_AUDIT_EVENTS: usize = 300;

/// Always-blocked sensitive path segments/suffixes, even if the user adds their home directory.
const SENSITIVE_PATH_PATTERNS: &[&str] = &[
    ".ssh",
    ".aws",
    ".gnupg",
    ".kube",
    ".config/gh",
    ".config/gcloud",
    ".npmrc",
    ".pypirc",
    "Library/Keychains",
    "Library/Application Support/Google/Chrome",
    "Library/Application Support/Firefox",
    "AppData/Local/Google/Chrome/User Data",
    "AppData/Roaming/Mozilla/Firefox",
    "AppData/Local/Microsoft/Credentials",
    "/etc/shadow",
    "/etc/sudoers",
];

/// Built-in toolchain allowlist for `StrictBuild` mode.
const STRICT_BUILD_COMMANDS: &[&str] = &[
    "cargo",
    "rustc",
    "rustup",
    "rustfmt",
    "clippy-driver",
    "npm",
    "npx",
    "pnpm",
    "pnpx",
    "yarn",
    "node",
    "bun",
    "bunx",
    "deno",
    "tsx",
    "tsc",
    "vite",
    "go",
    "gofmt",
    "wails",
    "git",
    "cmake",
    "ninja",
    "make",
    "msbuild",
    "dotnet",
    "xcodebuild",
    "xcrun",
    "swift",
    "tauri",
    "cargo-tauri",
    "flutter",
    "dart",
    "just",
    "which",
    "where",
    "env",
];

/// Always-blocked destructive commands (for StrictBuild & StandardDev).
const DANGEROUS_COMMANDS: &[&str] = &[
    "sudo",
    "su",
    "doas",
    "shutdown",
    "reboot",
    "halt",
    "poweroff",
    "mkfs",
    "fdisk",
    "parted",
    "diskutil",
    "dd",
    "reg",
    "regedit",
    "bcdedit",
    "format",
    "net",
    "sc",
    "launchctl",
    "systemctl",
    "passwd",
    "dscl",
    "security",
    "csrutil",
];

#[derive(Debug, Error)]
pub enum PolicyError {
    #[error("ERR_AGENT_PAUSED: Agent control is currently paused by the host operator")]
    Paused,
    #[error("ERR_KILL_SWITCH: Emergency kill switch is active; resume in the console first")]
    Killed,
    #[error("ERR_PATH_OUT_OF_SCOPE: Path '{0}' is outside allowed workspace directories")]
    PathOutOfScope(String),
    #[error("ERR_PATH_READ_ONLY: Path '{0}' is mounted read-only")]
    PathReadOnly(String),
    #[error("ERR_SENSITIVE_PATH: Path '{0}' is protected by built-in sensitive path rules")]
    SensitivePath(String),
    #[error("ERR_COMMAND_DENIED: Command '{0}' is blocked by policy ({1})")]
    CommandDenied(String, String),
    #[error("ERR_SCRIPT_DISABLED: Script execution is disabled by host policy")]
    ScriptDisabled,
    #[error("ERR_SCRIPT_RUNTIME_DENIED: Script runtime '{0:?}' is not permitted by host policy")]
    ScriptRuntimeDenied(ScriptRuntime),
    #[error("ERR_SCRIPT_DEPS_DENIED: Ephemeral package installs are disabled by host policy")]
    ScriptDepsDenied,
    #[error("ERR_OUT_OF_WINDOW_SCOPE: GUI action target is outside managed application windows (switch to Full Desktop mode to allow)")]
    OutOfWindowScope,
    #[error("ERR_WEB_DISABLED: Web browser testing is disabled by host policy")]
    WebDisabled,
    #[error("ERR_WEB_URL_DENIED: URL '{0}' is blocked by host web policy ({1})")]
    WebUrlDenied(String, String),
    #[error("ERR_WEB_CDP_SCOPE: Attaching to external CDP target '{0}' is blocked in ManagedAppOnly mode (launch the app via app_launch with enable_cdp=true, or switch to FullDesktop)")]
    WebCdpOutOfScope(String),
}

#[derive(Debug)]
pub struct PolicyEngine {
    policy: RwLock<PolicyConfig>,
    control_state: RwLock<RuntimeControlState>,
    managed_pids: RwLock<HashSet<u32>>,
    audit_log: RwLock<VecDeque<AuditEvent>>,
}

impl PolicyEngine {
    pub fn new(policy: PolicyConfig) -> Self {
        Self {
            policy: RwLock::new(policy),
            control_state: RwLock::new(RuntimeControlState::Running),
            managed_pids: RwLock::new(HashSet::new()),
            audit_log: RwLock::new(VecDeque::with_capacity(MAX_AUDIT_EVENTS)),
        }
    }

    pub fn get_policy(&self) -> PolicyConfig {
        self.policy.read().clone()
    }

    pub fn update_policy(&self, policy: PolicyConfig) {
        *self.policy.write() = policy;
        self.record_audit(
            "policy_update",
            "Host policy configuration updated",
            true,
            None,
            None,
        );
    }

    pub fn control_state(&self) -> RuntimeControlState {
        *self.control_state.read()
    }

    pub fn set_control_state(&self, state: RuntimeControlState) {
        *self.control_state.write() = state;
        self.record_audit(
            "control_state",
            &format!("Runtime control state changed to {state:?}"),
            true,
            None,
            None,
        );
    }

    pub fn ensure_active(&self) -> Result<(), PolicyError> {
        match *self.control_state.read() {
            RuntimeControlState::Running => Ok(()),
            RuntimeControlState::Paused => {
                denied("paused");
                Err(PolicyError::Paused)
            }
            RuntimeControlState::Killed => {
                denied("killed");
                Err(PolicyError::Killed)
            }
        }
    }

    pub fn register_managed_pid(&self, pid: u32) {
        self.managed_pids.write().insert(pid);
    }

    pub fn unregister_managed_pid(&self, pid: u32) {
        self.managed_pids.write().remove(&pid);
    }

    pub fn managed_pids(&self) -> HashSet<u32> {
        self.managed_pids.read().clone()
    }

    pub fn record_audit(
        &self,
        kind: &str,
        summary: &str,
        allowed: bool,
        detail: Option<String>,
        highlight_point: Option<(i32, i32)>,
    ) -> AuditEvent {
        if !allowed {
            denied(kind);
        }
        let ev = AuditEvent {
            id: Uuid::new_v4().to_string(),
            timestamp: Utc::now(),
            kind: kind.to_string(),
            summary: summary.to_string(),
            allowed,
            detail,
            highlight_point,
        };
        let mut log = self.audit_log.write();
        if log.len() >= MAX_AUDIT_EVENTS {
            log.pop_front();
        }
        log.push_back(ev.clone());
        ev
    }

    pub fn recent_audit_events(&self, limit: usize) -> Vec<AuditEvent> {
        let log = self.audit_log.read();
        log.iter().rev().take(limit).cloned().collect()
    }

    /// Resolve a path safely (canonicalizing the deepest existing ancestor to defeat symlink escapes)
    /// and verify it resides inside an authorized workspace root and does not touch sensitive paths.
    pub fn validate_path(
        &self,
        raw_path: &str,
        require_write: bool,
    ) -> Result<PathBuf, PolicyError> {
        self.ensure_active()?;
        let expanded = expand_tilde(raw_path);
        let resolved = resolve_with_existing_ancestor(&expanded);
        let normalized_str = normalize_slashes(&resolved);

        if is_sensitive_path(&normalized_str) {
            self.record_audit(
                "path_guard",
                &format!("Blocked sensitive path access: {raw_path}"),
                false,
                None,
                None,
            );
            return Err(PolicyError::SensitivePath(raw_path.to_string()));
        }

        let policy = self.policy.read();
        for root in &policy.allowed_roots {
            let root_expanded = expand_tilde(&root.path);
            let root_resolved = resolve_with_existing_ancestor(&root_expanded);
            if resolved == root_resolved || resolved.starts_with(&root_resolved) {
                if require_write && root.read_only {
                    self.record_audit(
                        "path_guard",
                        &format!("Blocked write to read-only root: {raw_path}"),
                        false,
                        None,
                        None,
                    );
                    return Err(PolicyError::PathReadOnly(raw_path.to_string()));
                }
                return Ok(resolved);
            }
        }

        self.record_audit(
            "path_guard",
            &format!("Blocked out-of-scope path: {raw_path}"),
            false,
            None,
            None,
        );
        Err(PolicyError::PathOutOfScope(raw_path.to_string()))
    }

    /// Validate a command execution against command policy mode, blocklists, and cwd jail.
    pub fn validate_command(
        &self,
        program: &str,
        args: &[String],
        cwd: &str,
    ) -> Result<PathBuf, PolicyError> {
        let valid_cwd = self.validate_path(cwd, false)?;
        let policy = self.policy.read();

        let base_cmd = extract_base_command(program);

        // Explicit custom denylist always wins except Unrestricted? Actually honor custom denylist in Strict & Standard.
        if policy.command_mode != CommandPolicyMode::Unrestricted {
            if policy
                .extra_denied_commands
                .iter()
                .any(|d| d.eq_ignore_ascii_case(&base_cmd))
            {
                return self.deny_cmd(program, "matched custom denylist");
            }

            if DANGEROUS_COMMANDS
                .iter()
                .any(|d| d.eq_ignore_ascii_case(&base_cmd))
            {
                return self.deny_cmd(program, "built-in dangerous command blocklist");
            }

            // Detect destructive arg patterns (e.g. rm -rf /, chmod 777, curl | sh)
            if has_dangerous_arg_pattern(&base_cmd, args) {
                return self.deny_cmd(program, "dangerous argument pattern detected");
            }
        }

        match policy.command_mode {
            CommandPolicyMode::Unrestricted => Ok(valid_cwd),
            CommandPolicyMode::StandardDev => Ok(valid_cwd),
            CommandPolicyMode::StrictBuild => {
                // 1. Built-in build/dev tools
                if STRICT_BUILD_COMMANDS
                    .iter()
                    .any(|c| c.eq_ignore_ascii_case(&base_cmd))
                {
                    return Ok(valid_cwd);
                }

                // 2. Extra user-allowed commands
                if policy
                    .extra_allowed_commands
                    .iter()
                    .any(|c| c.eq_ignore_ascii_case(&base_cmd))
                {
                    return Ok(valid_cwd);
                }

                // 3. Enabled script runtimes (if script execution is enabled)
                if policy.script_policy.enabled
                    && is_allowed_script_binary(&base_cmd, &policy.script_policy.allowed_runtimes)
                {
                    return Ok(valid_cwd);
                }

                // 4. Executable compiled inside an allowed workspace directory (e.g. ./target/debug/my-app)
                let candidate = if Path::new(program).is_absolute() {
                    PathBuf::from(program)
                } else if program.contains('/') || program.contains('\\') {
                    valid_cwd.join(program)
                } else {
                    PathBuf::new()
                };
                if !candidate.as_os_str().is_empty() {
                    let candidate_str = candidate.to_string_lossy().to_string();
                    drop(policy);
                    if self.validate_path(&candidate_str, false).is_ok() {
                        return Ok(valid_cwd);
                    }
                }

                self.deny_cmd(
                    program,
                    "StrictBuild mode only allows build toolchains, configured allowlist, or binaries inside allowed workspaces",
                )
            }
        }
    }

    pub fn validate_script(
        &self,
        runtime: ScriptRuntime,
        cwd: &str,
        packages: &[String],
        timeout_secs: u64,
    ) -> Result<(PathBuf, u64), PolicyError> {
        let valid_cwd = self.validate_path(cwd, true)?;
        let policy = self.policy.read();
        if !policy.script_policy.enabled {
            self.record_audit(
                "script_guard",
                "Blocked script_run: script execution disabled",
                false,
                None,
                None,
            );
            return Err(PolicyError::ScriptDisabled);
        }
        if !policy.script_policy.allowed_runtimes.contains(&runtime) {
            self.record_audit(
                "script_guard",
                &format!("Blocked script_run: runtime {runtime:?} not allowed"),
                false,
                None,
                None,
            );
            return Err(PolicyError::ScriptRuntimeDenied(runtime));
        }
        if !packages.is_empty() && !policy.script_policy.allow_ephemeral_deps {
            self.record_audit(
                "script_guard",
                "Blocked script_run: ephemeral package installation disabled",
                false,
                None,
                None,
            );
            return Err(PolicyError::ScriptDepsDenied);
        }
        let clamped_timeout = timeout_secs.clamp(1, policy.script_policy.max_timeout_secs.max(1));
        Ok((valid_cwd, clamped_timeout))
    }

    pub fn filter_env(&self, extra_env: &HashMap<String, String>) -> HashMap<String, String> {
        let policy = self.policy.read();
        let mut out = HashMap::new();
        for key in &policy.env_passthrough {
            if let Ok(val) = std::env::var(key) {
                out.insert(key.clone(), val);
            }
        }
        for (k, v) in extra_env {
            out.insert(k.clone(), v.clone());
        }
        out
    }

    /// Enforce `ManagedAppOnly` window boundary lock before GUI actions.
    pub fn validate_gui_window_scope(
        &self,
        target_window: Option<&WindowInfo>,
    ) -> Result<(), PolicyError> {
        self.ensure_active()?;
        let scope = self.policy.read().gui_scope;
        if scope == GuiScopeMode::FullDesktop {
            return Ok(());
        }
        let managed = self.managed_pids.read();
        if let Some(win) = target_window {
            if managed.contains(&win.pid) {
                return Ok(());
            }
        }
        self.record_audit(
            "gui_scope_guard",
            "Blocked GUI action outside managed application windows",
            false,
            target_window.map(|w| format!("target pid={} title={}", w.pid, w.title)),
            None,
        );
        Err(PolicyError::OutOfWindowScope)
    }

    /// Verify Web/CDP browser automation is permitted by host policy and node is active.
    pub fn validate_web_enabled(&self) -> Result<WebPolicy, PolicyError> {
        self.ensure_active()?;
        let web = self.policy.read().web_policy.clone();
        if !web.enabled {
            self.record_audit(
                "web_guard",
                "Blocked web action: web testing is disabled by host policy",
                false,
                None,
                None,
            );
            return Err(PolicyError::WebDisabled);
        }
        Ok(web)
    }

    /// Validate a URL before navigating via `agent-browser`.
    /// Blocks dangerous internal schemes, jails `file://` URLs inside `allowed_roots`,
    /// and enforces `web_policy.allowed_origins` when non-empty.
    pub fn validate_web_url(&self, raw_url: &str) -> Result<(), PolicyError> {
        let web = self.validate_web_enabled()?;
        let trimmed = raw_url.trim();
        let lower = trimmed.to_lowercase();

        if lower == "about:blank" {
            return Ok(());
        }

        for blocked in [
            "chrome://",
            "chrome-extension://",
            "edge://",
            "brave://",
            "opera://",
            "vivaldi://",
            "devtools://",
            "view-source:",
            "javascript:",
            "data:",
        ] {
            if lower.starts_with(blocked) {
                self.record_audit(
                    "web_url_guard",
                    &format!("Blocked disallowed browser scheme: {blocked}"),
                    false,
                    None,
                    None,
                );
                return Err(PolicyError::WebUrlDenied(
                    trimmed.to_string(),
                    format!("disallowed scheme '{blocked}'"),
                ));
            }
        }

        if let Some(local_path) = strip_file_url(trimmed) {
            self.validate_path(&local_path, false)?;
            return Ok(());
        }

        let Some((scheme, host, port)) = parse_http_origin(trimmed) else {
            self.record_audit(
                "web_url_guard",
                "Blocked invalid or unsupported URL scheme",
                false,
                None,
                None,
            );
            return Err(PolicyError::WebUrlDenied(
                trimmed.to_string(),
                "only http://, https://, file:// (inside allowed workspaces), and about:blank are allowed".into(),
            ));
        };

        if !web.allowed_origins.is_empty() {
            let matched = web
                .allowed_origins
                .iter()
                .any(|pattern| origin_matches(pattern, &scheme, &host, port));
            if !matched {
                self.record_audit(
                    "web_url_guard",
                    "Blocked web navigation: origin not in allowed_origins",
                    false,
                    Some(format!("{scheme}://{host}{}", port.map(|p| format!(":{p}")).unwrap_or_default())),
                    None,
                );
                return Err(PolicyError::WebUrlDenied(
                    trimmed.to_string(),
                    "origin is not in web_policy.allowed_origins".into(),
                ));
            }
        }

        Ok(())
    }

    /// Guard CDP attachment so `ManagedAppOnly` hosts only attach to `ProcessManager`-tracked apps.
    pub fn validate_web_cdp_attach(
        &self,
        _cdp_port: Option<u16>,
        is_managed_app: bool,
        raw_target: &str,
    ) -> Result<(), PolicyError> {
        self.validate_web_enabled()?;
        let scope = self.policy.read().gui_scope;
        if scope == GuiScopeMode::ManagedAppOnly && !is_managed_app {
            self.record_audit(
                "web_cdp_guard",
                "Blocked CDP attach to unmanaged browser target",
                false,
                Some(raw_target.to_string()),
                None,
            );
            return Err(PolicyError::WebCdpOutOfScope(raw_target.to_string()));
        }
        Ok(())
    }

    /// Generate a `cua-driver` compatible bounded capability manifest YAML reflecting current policy.
    pub fn generate_cua_capability_manifest(&self) -> String {
        let policy = self.policy.read();
        let mode = match policy.gui_scope {
            GuiScopeMode::ManagedAppOnly => "managed_app_only",
            GuiScopeMode::FullDesktop => "full_desktop",
        };
        let managed_pids: Vec<u32> = self.managed_pids.read().iter().copied().collect();
        let mut yaml = String::from("# Auto-generated by rcua-policy\nversion: 1\n");
        yaml.push_str(&format!("scope: {mode}\n"));
        yaml.push_str("capabilities:\n");
        yaml.push_str("  screenshot: true\n");
        yaml.push_str("  accessibility_tree: true\n");
        yaml.push_str("  input_injection: true\n");
        yaml.push_str("  browser_profile_attach: false\n");
        if !managed_pids.is_empty() {
            yaml.push_str("allowed_pids:\n");
            for pid in managed_pids {
                yaml.push_str(&format!("  - {pid}\n"));
            }
        }
        yaml
    }

    fn deny_cmd(&self, program: &str, reason: &str) -> Result<PathBuf, PolicyError> {
        self.record_audit(
            "command_guard",
            &format!("Blocked command '{program}': {reason}"),
            false,
            None,
            None,
        );
        Err(PolicyError::CommandDenied(
            program.to_string(),
            reason.to_string(),
        ))
    }
}

pub fn expand_tilde(raw: &str) -> PathBuf {
    if raw == "~" {
        return dirs_home();
    }
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        return dirs_home().join(rest);
    }
    PathBuf::from(raw)
}

fn dirs_home() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn resolve_with_existing_ancestor(path: &Path) -> PathBuf {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(path)
    };

    // Walk upwards until an existing path can be canonicalized, then re-attach lexical tail.
    let mut existing = abs.as_path();
    let mut tail_parts: Vec<std::ffi::OsString> = Vec::new();
    while !existing.exists() {
        if let Some(name) = existing.file_name() {
            tail_parts.push(name.to_os_string());
        } else {
            break;
        }
        match existing.parent() {
            Some(p) => existing = p,
            None => break,
        }
    }

    let mut base = std::fs::canonicalize(existing).unwrap_or_else(|_| lexical_normalize(existing));
    for part in tail_parts.into_iter().rev() {
        base.push(part);
    }
    lexical_normalize(&base)
}

fn lexical_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn normalize_slashes(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn is_sensitive_path(normalized: &str) -> bool {
    let lower = normalized.to_lowercase();
    for pat in SENSITIVE_PATH_PATTERNS {
        let pat_lower = pat.to_lowercase();
        if pat_lower.starts_with('/') {
            if lower == pat_lower || lower.starts_with(&format!("{pat_lower}/")) {
                return true;
            }
        } else if lower.ends_with(&format!("/{pat_lower}"))
            || lower.contains(&format!("/{pat_lower}/"))
        {
            return true;
        }
    }
    false
}

fn extract_base_command(program: &str) -> String {
    let name = Path::new(program)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(program);
    name.strip_suffix(".exe")
        .or_else(|| name.strip_suffix(".EXE"))
        .unwrap_or(name)
        .to_string()
}

fn is_allowed_script_binary(base_cmd: &str, runtimes: &[ScriptRuntime]) -> bool {
    let lower = base_cmd.to_lowercase();
    if runtimes.contains(&ScriptRuntime::Python)
        && matches!(lower.as_str(), "python" | "python3" | "uv")
    {
        return true;
    }
    if (runtimes.contains(&ScriptRuntime::TypeScript)
        || runtimes.contains(&ScriptRuntime::JavaScript))
        && matches!(lower.as_str(), "node" | "bun" | "tsx" | "deno")
    {
        return true;
    }
    false
}

fn has_dangerous_arg_pattern(base_cmd: &str, args: &[String]) -> bool {
    let joined = args.join(" ").to_lowercase();
    if base_cmd.eq_ignore_ascii_case("rm") {
        let has_recursive = args.iter().any(|a| a.contains('r') && a.starts_with('-'));
        if has_recursive
            && args
                .iter()
                .any(|a| a == "/" || a == "~" || a == "/*" || a.starts_with("/System"))
        {
            return true;
        }
    }
    if base_cmd.eq_ignore_ascii_case("chmod") && joined.contains("777") && joined.contains('/') {
        return true;
    }
    if matches!(
        base_cmd.to_lowercase().as_str(),
        "sh" | "bash" | "zsh" | "pwsh" | "powershell" | "cmd"
    ) && (joined.contains("| sh")
        || joined.contains("| bash")
        || joined.contains("rm -rf /")
        || joined.contains("invoke-expression"))
    {
        return true;
    }
    false
}

fn strip_file_url(url: &str) -> Option<String> {
    let lower = url.to_ascii_lowercase();
    if !lower.starts_with("file://") {
        return None;
    }
    let rest = &url["file://".len()..];
    let stripped = rest.strip_prefix("localhost").unwrap_or(rest);
    let path_part = stripped.split(['?', '#']).next().unwrap_or(stripped);
    // Handle Windows file:///C:/foo/bar -> C:/foo/bar
    let normalized = if path_part.len() >= 3
        && path_part.starts_with('/')
        && path_part.as_bytes()[2] == b':'
        && path_part.as_bytes()[1].is_ascii_alphabetic()
    {
        &path_part[1..]
    } else {
        path_part
    };
    Some(percent_decode_basic(normalized))
}

fn percent_decode_basic(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn parse_http_origin(url: &str) -> Option<(String, String, Option<u16>)> {
    let (scheme, rest) = if let Some(r) = url
        .get(..7)
        .filter(|s| s.eq_ignore_ascii_case("http://"))
        .map(|_| &url[7..])
    {
        ("http".to_string(), r)
    } else if let Some(r) = url
        .get(..8)
        .filter(|s| s.eq_ignore_ascii_case("https://"))
        .map(|_| &url[8..])
    {
        ("https".to_string(), r)
    } else {
        return None;
    };

    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    // Drop optional userinfo (e.g. user:pass@host)
    let hostport = authority.rsplit('@').next().unwrap_or(authority);
    if hostport.is_empty() {
        return None;
    }
    let (host, port) = if let Some(after_open) = hostport.strip_prefix('[') {
        let (ipv6, tail) = after_open.split_once(']')?;
        let port = if let Some(p_str) = tail.strip_prefix(':') {
            Some(p_str.parse::<u16>().ok()?)
        } else {
            None
        };
        (format!("[{}]", ipv6.to_ascii_lowercase()), port)
    } else if let Some((h, p_str)) = hostport.rsplit_once(':') {
        (h.to_ascii_lowercase(), Some(p_str.parse::<u16>().ok()?))
    } else {
        (hostport.to_ascii_lowercase(), None)
    };
    if host.is_empty() {
        return None;
    }
    Some((scheme, host, port))
}

fn effective_port(scheme: &str, port: Option<u16>) -> u16 {
    port.unwrap_or(if scheme == "https" { 443 } else { 80 })
}

fn origin_matches(pattern: &str, scheme: &str, host: &str, port: Option<u16>) -> bool {
    let p = pattern.trim().trim_end_matches('/').to_ascii_lowercase();
    if p.is_empty() {
        return false;
    }
    if p == "*" {
        return true;
    }
    if let Some((p_scheme, rest)) = p.split_once("://") {
        if p_scheme != scheme {
            return false;
        }
        if let Some((p_host, p_port)) = rest.rsplit_once(':') {
            if p_port == "*" {
                return p_host == host;
            }
            if let Ok(parsed_port) = p_port.parse::<u16>() {
                return p_host == host && effective_port(scheme, port) == parsed_port;
            }
        }
        return rest == host && port.is_none_or(|n| n == effective_port(scheme, None));
    }
    // Bare host or host:port pattern
    if let Some((p_host, p_port)) = p.rsplit_once(':') {
        if p_port == "*" {
            return p_host == host;
        }
        if let Ok(parsed_port) = p_port.parse::<u16>() {
            return p_host == host && effective_port(scheme, port) == parsed_port;
        }
    }
    p == host
}

#[cfg(test)]
mod tests {
    use super::*;
    use rcua_protocol::{AllowedRoot, WindowBounds};

    fn test_engine(root: &Path) -> PolicyEngine {
        let mut policy = PolicyConfig::default();
        policy.allowed_roots = vec![AllowedRoot {
            path: root.to_string_lossy().to_string(),
            read_only: false,
            label: Some("test".into()),
        }];
        PolicyEngine::new(policy)
    }

    #[test]
    fn allows_files_inside_workspace_and_blocks_traversal() {
        let dir = tempfile::tempdir().unwrap();
        let engine = test_engine(dir.path());

        let inside = dir.path().join("my-app/src/main.rs");
        assert!(engine
            .validate_path(&inside.to_string_lossy(), true)
            .is_ok());

        let escaped = dir.path().join("../../etc/passwd");
        assert!(matches!(
            engine.validate_path(&escaped.to_string_lossy(), false),
            Err(PolicyError::PathOutOfScope(_))
        ));
    }

    #[test]
    fn blocks_sensitive_paths_even_under_allowed_root() {
        let dir = tempfile::tempdir().unwrap();
        let ssh_dir = dir.path().join(".ssh");
        std::fs::create_dir_all(&ssh_dir).unwrap();
        let engine = test_engine(dir.path());

        let key_path = ssh_dir.join("id_rsa");
        assert!(matches!(
            engine.validate_path(&key_path.to_string_lossy(), false),
            Err(PolicyError::SensitivePath(_))
        ));
    }

    #[test]
    fn strict_build_allows_cargo_and_workspace_binary_but_blocks_sudo() {
        let dir = tempfile::tempdir().unwrap();
        let engine = test_engine(dir.path());
        let cwd = dir.path().to_string_lossy().to_string();

        assert!(engine
            .validate_command("cargo", &["build".into()], &cwd)
            .is_ok());
        assert!(engine
            .validate_command("./target/debug/my-gpui-app", &[], &cwd)
            .is_ok());
        assert!(matches!(
            engine.validate_command("sudo", &["rm".into(), "-rf".into(), "/".into()], &cwd),
            Err(PolicyError::CommandDenied(_, _))
        ));
        assert!(matches!(
            engine.validate_command("curl", &["https://example.com".into()], &cwd),
            Err(PolicyError::CommandDenied(_, _))
        ));
    }

    #[test]
    fn gui_scope_guard_enforces_managed_pid() {
        let dir = tempfile::tempdir().unwrap();
        let engine = test_engine(dir.path());
        engine.register_managed_pid(4242);

        let managed_win = WindowInfo {
            window_id: "w1".into(),
            pid: 4242,
            app_name: "my-app".into(),
            title: "My App".into(),
            bounds: WindowBounds {
                x: 0,
                y: 0,
                width: 800,
                height: 600,
                scale_factor: 2.0,
            },
            is_focused: true,
            is_minimized: false,
        };
        let foreign_win = WindowInfo {
            pid: 9999,
            ..managed_win.clone()
        };

        assert!(engine.validate_gui_window_scope(Some(&managed_win)).is_ok());
        assert!(matches!(
            engine.validate_gui_window_scope(Some(&foreign_win)),
            Err(PolicyError::OutOfWindowScope)
        ));
    }

    #[test]
    fn kill_switch_blocks_everything() {
        let dir = tempfile::tempdir().unwrap();
        let engine = test_engine(dir.path());
        engine.set_control_state(RuntimeControlState::Killed);

        assert!(matches!(
            engine.validate_path(&dir.path().to_string_lossy(), false),
            Err(PolicyError::Killed)
        ));
    }

    #[test]
    fn web_policy_validates_schemes_file_jail_origins_and_cdp_scope() {
        let dir = tempfile::tempdir().unwrap();
        let engine = test_engine(dir.path());

        assert!(engine.validate_web_url("http://127.0.0.1:3000/app").is_ok());
        assert!(engine.validate_web_url("about:blank").is_ok());
        assert!(matches!(
            engine.validate_web_url("chrome://settings"),
            Err(PolicyError::WebUrlDenied(_, _))
        ));
        assert!(matches!(
            engine.validate_web_url("javascript:alert(1)"),
            Err(PolicyError::WebUrlDenied(_, _))
        ));
        assert!(matches!(
            engine.validate_web_url("file:///etc/passwd"),
            Err(PolicyError::PathOutOfScope(_))
        ));

        let inside_html = dir.path().join("index.html");
        let file_url = format!("file://{}", inside_html.to_string_lossy());
        assert!(engine.validate_web_url(&file_url).is_ok());

        // CDP attach guard in ManagedAppOnly
        assert!(engine.validate_web_cdp_attach(Some(9222), true, "9222").is_ok());
        assert!(matches!(
            engine.validate_web_cdp_attach(Some(9222), false, "9222"),
            Err(PolicyError::WebCdpOutOfScope(_))
        ));

        // Origin allowlist enforcement
        let mut policy = engine.get_policy();
        policy.web_policy.allowed_origins = vec![
            "http://localhost:*".into(),
            "https://staging.example.com".into(),
        ];
        engine.update_policy(policy);
        assert!(engine.validate_web_url("http://localhost:5173/login").is_ok());
        assert!(engine.validate_web_url("https://staging.example.com/").is_ok());
        assert!(matches!(
            engine.validate_web_url("https://evil.example.com"),
            Err(PolicyError::WebUrlDenied(_, _))
        ));
    }
}
