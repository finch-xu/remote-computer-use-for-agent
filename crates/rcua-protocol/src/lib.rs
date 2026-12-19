use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

pub const DEFAULT_PORT: u16 = 9527;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GuiDriverMode {
    /// Pure `cua-driver` sidecar mode (background A11y & input delivery without stealing the physical mouse).
    /// Accepts legacy `"auto"` and `"native_fallback"` values from older config files so upgrades stay seamless.
    #[serde(alias = "auto", alias = "native_fallback")]
    CuaSidecar,
}

impl Default for GuiDriverMode {
    fn default() -> Self {
        Self::CuaSidecar
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandPolicyMode {
    StrictBuild,
    StandardDev,
    Unrestricted,
}

impl Default for CommandPolicyMode {
    fn default() -> Self {
        Self::StrictBuild
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GuiScopeMode {
    ManagedAppOnly,
    FullDesktop,
}

impl Default for GuiScopeMode {
    fn default() -> Self {
        Self::ManagedAppOnly
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScriptRuntime {
    Python,
    TypeScript,
    JavaScript,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeControlState {
    Running,
    Paused,
    Killed,
}

impl Default for RuntimeControlState {
    fn default() -> Self {
        Self::Running
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AllowedRoot {
    pub path: String,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    pub label: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScriptPolicy {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_script_runtimes")]
    pub allowed_runtimes: Vec<ScriptRuntime>,
    #[serde(default = "default_true")]
    pub allow_local_api_callback: bool,
    #[serde(default)]
    pub allow_ephemeral_deps: bool,
    #[serde(default = "default_script_timeout")]
    pub max_timeout_secs: u64,
}

impl Default for ScriptPolicy {
    fn default() -> Self {
        Self {
            enabled: true,
            allowed_runtimes: default_script_runtimes(),
            allow_local_api_callback: true,
            allow_ephemeral_deps: false,
            max_timeout_secs: default_script_timeout(),
        }
    }
}

fn default_true() -> bool {
    true
}

fn default_script_timeout() -> u64 {
    120
}

fn default_script_runtimes() -> Vec<ScriptRuntime> {
    vec![
        ScriptRuntime::Python,
        ScriptRuntime::TypeScript,
        ScriptRuntime::JavaScript,
    ]
}

fn default_env_passthrough() -> Vec<String> {
    vec![
        "PATH".into(),
        "HOME".into(),
        "USER".into(),
        "USERPROFILE".into(),
        "LOCALAPPDATA".into(),
        "APPDATA".into(),
        "TEMP".into(),
        "TMP".into(),
        "CARGO_HOME".into(),
        "RUSTUP_HOME".into(),
        "GOPATH".into(),
        "GOCACHE".into(),
        "GOMODCACHE".into(),
        "SDKROOT".into(),
        "DEVELOPER_DIR".into(),
        "DISPLAY".into(),
        "WAYLAND_DISPLAY".into(),
        "XDG_RUNTIME_DIR".into(),
        "XDG_SESSION_TYPE".into(),
        "LANG".into(),
        "LC_ALL".into(),
        "TERM".into(),
        "SystemRoot".into(),
        "ComSpec".into(),
    ]
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebPolicy {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_true")]
    pub allow_headed: bool,
    #[serde(default)]
    pub allowed_origins: Vec<String>,
}

impl Default for WebPolicy {
    fn default() -> Self {
        Self {
            enabled: true,
            allow_headed: true,
            allowed_origins: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PolicyConfig {
    #[serde(default)]
    pub allowed_roots: Vec<AllowedRoot>,
    #[serde(default)]
    pub command_mode: CommandPolicyMode,
    #[serde(default)]
    pub extra_allowed_commands: Vec<String>,
    #[serde(default)]
    pub extra_denied_commands: Vec<String>,
    #[serde(default = "default_env_passthrough")]
    pub env_passthrough: Vec<String>,
    #[serde(default)]
    pub script_policy: ScriptPolicy,
    #[serde(default)]
    pub gui_scope: GuiScopeMode,
    #[serde(default)]
    pub web_policy: WebPolicy,
}

impl Default for PolicyConfig {
    fn default() -> Self {
        let default_workspace = default_workspace_dir();
        Self {
            allowed_roots: vec![AllowedRoot {
                path: default_workspace.to_string_lossy().to_string(),
                read_only: false,
                label: Some("Default Agent Workspace".into()),
            }],
            command_mode: CommandPolicyMode::StrictBuild,
            extra_allowed_commands: Vec::new(),
            extra_denied_commands: Vec::new(),
            env_passthrough: default_env_passthrough(),
            script_policy: ScriptPolicy::default(),
            gui_scope: GuiScopeMode::ManagedAppOnly,
            web_policy: WebPolicy::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PeerConfig {
    pub id: String,
    pub name: String,
    pub url: String,
    pub token: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_language() -> String {
    "en".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeConfig {
    #[serde(default)]
    pub client_keys: HashMap<String, String>,
    #[serde(default)]
    pub performance: Performance,
    pub node_name: String,
    pub listen_host: String,
    pub listen_port: u16,
    pub auth_token: String,
    #[serde(default = "default_language")]
    pub language: String,
    #[serde(default)]
    pub gui_driver_mode: GuiDriverMode,
    #[serde(default)]
    pub cua_driver_path: Option<String>,
    #[serde(default)]
    pub agent_browser_path: Option<String>,
    #[serde(default = "default_true")]
    pub keep_awake_on_session: bool,
    #[serde(default = "default_true")]
    pub minimize_to_tray: bool,
    #[serde(default)]
    pub policy: PolicyConfig,
    #[serde(default)]
    pub peers: Vec<PeerConfig>,
}

impl Default for NodeConfig {
    fn default() -> Self {
        let hostname = std::env::var("HOSTNAME")
            .or_else(|_| std::env::var("COMPUTERNAME"))
            .unwrap_or_else(|_| format!("{}-node", std::env::consts::OS));
        Self {
            node_name: hostname,
            client_keys: HashMap::new(),
            listen_host: "0.0.0.0".into(),
            listen_port: DEFAULT_PORT,
            auth_token: generate_auth_token(),
            language: default_language(),
            gui_driver_mode: GuiDriverMode::CuaSidecar,
            cua_driver_path: None,
            agent_browser_path: None,
            keep_awake_on_session: true,
            minimize_to_tray: true,
            policy: PolicyConfig::default(),
            performance: Performance::default(),
            peers: Vec::new(),
        }
    }
}

pub fn default_workspace_dir() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("rcua-workspaces")
}

pub fn default_config_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("rcua")
        .join("config.json")
}

pub fn generate_auth_token() -> String {
    use rand::Rng;
    let mut bytes = [0u8; 24];
    rand::rng().fill(&mut bytes);
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!("rcua_{hex}")
}

// ============================================================
// Node Diagnostics & Environment Profile
// ============================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DisplayInfo {
    pub id: u32,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub scale_factor: f32,
    pub is_primary: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolchainInfo {
    pub name: String,
    pub path: String,
    pub version: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionState {
    Granted,
    Denied,
    Stale,
    NotRequired,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PermissionItem {
    pub id: String,
    pub name: String,
    pub state: PermissionState,
    pub source: String,
    pub hint: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PermissionReport {
    pub platform: String,
    pub all_ready: bool,
    pub screen_locked: bool,
    pub cua_driver_available: bool,
    pub cua_driver_version: Option<String>,
    #[serde(default)]
    pub agent_browser_available: bool,
    #[serde(default)]
    pub agent_browser_version: Option<String>,
    #[serde(default)]
    pub web_browser_available: bool,
    #[serde(default)]
    pub web_browser_name: Option<String>,
    pub items: Vec<PermissionItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeInfo {
    pub node_name: String,
    pub version: String,
    pub os: String,
    pub arch: String,
    pub lan_addresses: Vec<String>,
    pub listen_port: u16,
    pub control_state: RuntimeControlState,
    pub active_gui_driver: String,
    #[serde(default)]
    pub active_web_driver: String,
    pub displays: Vec<DisplayInfo>,
    pub toolchains: Vec<ToolchainInfo>,
    pub script_runtimes: Vec<ToolchainInfo>,
    pub allowed_roots: Vec<AllowedRoot>,
    pub permissions: PermissionReport,
}

// ============================================================
// Workspace Sync & Filesystem
// ============================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncFileEntry {
    pub rel_path: String,
    pub blake3: String,
    pub size: u64,
    #[serde(default)]
    pub executable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncPlanRequest {
    pub target_dir: String,
    pub files: Vec<SyncFileEntry>,
    #[serde(default)]
    pub delete_extraneous: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncPlanResponse {
    pub target_dir: String,
    pub needed_paths: Vec<String>,
    pub unchanged_count: usize,
    pub delete_paths: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncUploadFile {
    pub rel_path: String,
    pub content_zstd_b64: String,
    #[serde(default)]
    pub executable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncApplyRequest {
    pub target_dir: String,
    pub files: Vec<SyncUploadFile>,
    #[serde(default)]
    pub delete_paths: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncApplyResponse {
    pub target_dir: String,
    pub written_files: usize,
    pub deleted_files: usize,
    pub bytes_written: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FsEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
}

// ============================================================
// Process, Build & Script Execution
// ============================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessExecRequest {
    pub program: String,
    #[serde(default)]
    pub args: Vec<String>,
    pub cwd: String,
    #[serde(default)]
    pub env: HashMap<String, String>,
    #[serde(default = "default_exec_timeout")]
    pub timeout_secs: u64,
}

fn default_exec_timeout() -> u64 {
    300
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessExecResult {
    pub exit_code: i32,
    pub timed_out: bool,
    pub duration_ms: u64,
    pub stdout: String,
    pub stderr: String,
    pub panic_summary: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessStartRequest {
    pub program: String,
    #[serde(default)]
    pub args: Vec<String>,
    pub cwd: String,
    #[serde(default)]
    pub env: HashMap<String, String>,
    #[serde(default)]
    pub label: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessInfo {
    pub proc_id: String,
    pub pid: u32,
    pub program: String,
    pub cwd: String,
    pub label: Option<String>,
    pub running: bool,
    pub exit_code: Option<i32>,
    pub started_at: DateTime<Utc>,
    pub cdp_port: Option<u16>,
    pub panic_summary: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessLogsResponse {
    pub proc_id: String,
    pub running: bool,
    pub exit_code: Option<i32>,
    pub next_cursor: usize,
    pub lines: Vec<LogLine>,
    pub panic_summary: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogLine {
    pub seq: usize,
    pub stream: String,
    pub timestamp: DateTime<Utc>,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScriptRunRequest {
    pub runtime: ScriptRuntime,
    pub code: String,
    pub cwd: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub packages: Vec<String>,
    #[serde(default = "default_script_timeout")]
    pub timeout_secs: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScriptRunResult {
    pub runtime_used: String,
    pub exit_code: i32,
    pub timed_out: bool,
    pub duration_ms: u64,
    pub stdout: String,
    pub stderr: String,
}

// ============================================================
// Managed GUI App & Hybrid Observation/Interaction
// ============================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppLaunchRequest {
    #[serde(default)]
    pub image: ImageOptions,
    pub program: String,
    #[serde(default)]
    pub args: Vec<String>,
    pub cwd: String,
    #[serde(default)]
    pub env: HashMap<String, String>,
    #[serde(default)]
    pub enable_cdp: bool,
    #[serde(default)]
    pub cdp_port: Option<u16>,
    #[serde(default = "default_true")]
    pub rust_backtrace: bool,
    #[serde(default = "default_wait_window_ms")]
    pub wait_for_window_ms: u64,
}

fn default_wait_window_ms() -> u64 {
    2500
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct WindowBounds {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub scale_factor: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WindowInfo {
    pub window_id: String,
    pub pid: u32,
    pub app_name: String,
    pub title: String,
    pub bounds: WindowBounds,
    pub is_focused: bool,
    pub is_minimized: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppLaunchResult {
    #[serde(default)]
    pub image_info: Option<ImageInfo>,
    pub app: ProcessInfo,
    pub windows: Vec<WindowInfo>,
    pub initial_screenshot_b64: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct A11yNode {
    pub id: String,
    pub role: String,
    pub name: Option<String>,
    pub value: Option<String>,
    pub bounds: Option<WindowBounds>,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub children: Vec<A11yNode>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum GuiAction {
    Click {
        x: i32,
        y: i32,
        #[serde(default = "default_mouse_button")]
        button: String,
        #[serde(default)]
        double: bool,
    },
    ClickA11y {
        a11y_id: String,
        #[serde(default = "default_mouse_button")]
        button: String,
        #[serde(default)]
        double: bool,
    },
    SetValueA11y {
        a11y_id: String,
        value: String,
    },
    InvokeMenu {
        path: Vec<String>,
    },
    Move {
        x: i32,
        y: i32,
    },
    Drag {
        from_x: i32,
        from_y: i32,
        to_x: i32,
        to_y: i32,
    },
    TypeText {
        text: String,
        #[serde(default)]
        a11y_id: Option<String>,
    },
    Hotkey {
        keys: Vec<String>,
    },
    Scroll {
        x: i32,
        y: i32,
        delta_x: i32,
        delta_y: i32,
    },
    WaitMs {
        ms: u64,
    },
}

fn default_mouse_button() -> String {
    "left".into()
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Profile {
    #[default]
    Auto,
    Economy,
    Hd,
    Original,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(default)]
pub struct Performance {
    pub profile: Profile,
    pub max_dimension: u32,
    pub target_kib: u32,
    pub quality: u8,
    pub min_quality: u8,
    pub allow_hd: bool,
    pub preview_quality: u8,
    pub adaptive_preview: bool,
    pub skip_duplicates: bool,
    pub slow_ms: u64,
    pub large_kib: u64,
    pub log_client: bool,
    pub log_bytes: bool,
    pub log_timings: bool,
}
impl Default for Performance {
    fn default() -> Self {
        Self {
            profile: Profile::Auto,
            max_dimension: 1600,
            target_kib: 200,
            quality: 85,
            min_quality: 75,
            allow_hd: true,
            preview_quality: 70,
            adaptive_preview: true,
            skip_duplicates: true,
            slow_ms: 1000,
            large_kib: 512,
            log_client: true,
            log_bytes: true,
            log_timings: true,
        }
    }
}
impl Performance {
    pub fn valid(&self) -> bool {
        (320..=4096).contains(&self.max_dimension)
            && (16..=8192).contains(&self.target_kib)
            && (40..=95).contains(&self.quality)
            && (40..=self.quality).contains(&self.min_quality)
            && (40..=95).contains(&self.preview_quality)
            && (1..=600000).contains(&self.slow_ms)
            && (1..=1048576).contains(&self.large_kib)
            && (self.allow_hd || !matches!(self.profile, Profile::Hd | Profile::Original))
    }
}
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ImageOptions {
    pub profile: Option<Profile>,
    pub max_dimension: Option<u32>,
    pub target_kib: Option<u32>,
    // Rectangle in native capture pixels, before resizing.
    pub region: Option<[u32; 4]>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImageInfo {
    pub profile: Profile,
    pub format: String,
    pub quality: Option<u8>,
    pub bytes: usize,
    pub width: u32,
    pub height: u32,
    pub original_width: Option<u32>,
    pub original_height: Option<u32>,
    pub frame_id: String,
    pub region: [u32; 4],
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct GuiMetrics {
    pub capture_count: u32,
    pub image_info: Option<ImageInfo>,
    pub timings: std::collections::BTreeMap<String, u64>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuiObserveRequest {
    #[serde(default)]
    pub since: Option<String>,
    #[serde(default)]
    pub image: ImageOptions,
    #[serde(default)]
    pub app_id: Option<String>,
    #[serde(default)]
    pub window_id: Option<String>,
    #[serde(default = "default_true")]
    pub include_screenshot: bool,
    #[serde(default = "default_true")]
    pub include_a11y: bool,
    #[serde(default)]
    pub a11y_query: Option<String>,
    #[serde(default)]
    pub a11y_max_elements: Option<u32>,
    #[serde(default)]
    pub a11y_max_depth: Option<u32>,
    #[serde(default)]
    pub a11y_tree_format: Option<String>,
    #[serde(default)]
    pub coordinate_grid: bool,
    #[serde(default)]
    pub max_width: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuiObserveResult {
    #[serde(default)]
    pub image_info: Option<ImageInfo>,
    pub driver: String,
    pub app_alive: Option<bool>,
    pub window: Option<WindowInfo>,
    pub screenshot_mime: Option<String>,
    pub screenshot_b64: Option<String>,
    pub a11y_tree_compact: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub a11y_snapshot_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub a11y_truncated: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub a11y_elements: Option<serde_json::Value>,
    pub logs_delta: Vec<LogLine>,
    pub panic_summary: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuiActAndObserveRequest {
    #[serde(default)]
    pub frame_id: Option<String>,
    #[serde(default)]
    pub image: ImageOptions,
    #[serde(default)]
    pub app_id: Option<String>,
    #[serde(default)]
    pub window_id: Option<String>,
    pub actions: Vec<GuiAction>,
    #[serde(default = "default_settle_ms")]
    pub settle_timeout_ms: u64,
    #[serde(default = "default_true")]
    pub include_screenshot: bool,
    #[serde(default = "default_true")]
    pub include_a11y: bool,
    #[serde(default)]
    pub a11y_query: Option<String>,
    #[serde(default)]
    pub a11y_max_elements: Option<u32>,
    #[serde(default)]
    pub a11y_max_depth: Option<u32>,
    #[serde(default)]
    pub a11y_tree_format: Option<String>,
    #[serde(default)]
    pub coordinate_grid: bool,
}

fn default_settle_ms() -> u64 {
    1200
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuiActAndObserveResult {
    #[serde(default)]
    pub image_info: Option<ImageInfo>,
    pub driver: String,
    pub actions_executed: usize,
    pub app_alive: Option<bool>,
    pub ui_changed: bool,
    pub visual_diff_ratio: f32,
    pub window: Option<WindowInfo>,
    pub screenshot_mime: Option<String>,
    pub screenshot_b64: Option<String>,
    pub a11y_tree_compact: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub a11y_snapshot_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub a11y_truncated: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub a11y_elements: Option<serde_json::Value>,
    pub logs_delta: Vec<LogLine>,
    pub panic_summary: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GuiWaitCondition {
    WindowReady,
    VisualStable,
    TextPresent,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuiWaitRequest {
    #[serde(default)]
    pub app_id: Option<String>,
    #[serde(default)]
    pub window_id: Option<String>,
    pub condition: GuiWaitCondition,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default = "default_wait_timeout_ms")]
    pub timeout_ms: u64,
}

fn default_wait_timeout_ms() -> u64 {
    5000
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuiWaitResult {
    pub satisfied: bool,
    pub elapsed_ms: u64,
    pub detail: String,
    pub window: Option<WindowInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CrashSummaryResponse {
    pub proc_id: String,
    pub running: bool,
    pub exit_code: Option<i32>,
    pub panic_summary: Option<String>,
    pub recent_stderr: Vec<String>,
    pub frames_captured: usize,
    pub flight_record_mime: Option<String>,
    pub flight_record_b64: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveredPeer {
    pub instance_name: String,
    pub node_name: String,
    pub host: String,
    pub port: u16,
    pub url: String,
    pub os: Option<String>,
    pub arch: Option<String>,
    pub version: Option<String>,
    pub configured_peer_id: Option<String>,
}

// ============================================================
// Web & CDP Browser Testing (agent-browser Sidecar)
// ============================================================

fn default_local_storage() -> String {
    "local".into()
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WebOpenRequest {
    #[serde(default)]
    pub session: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub app_id: Option<String>,
    #[serde(default)]
    pub cdp_target: Option<String>,
    #[serde(default)]
    pub headless: Option<bool>,
    #[serde(default)]
    pub viewport: Option<[u32; 2]>,
    #[serde(default = "default_true")]
    pub include_snapshot: bool,
    #[serde(default)]
    pub include_screenshot: bool,
    #[serde(default)]
    pub annotate: bool,
    #[serde(default)]
    pub image: ImageOptions,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebObserveRequest {
    #[serde(default)]
    pub session: Option<String>,
    #[serde(default = "default_true")]
    pub interactive: bool,
    #[serde(default)]
    pub compact: bool,
    #[serde(default)]
    pub delta: bool,
    #[serde(default)]
    pub selector: Option<String>,
    #[serde(default)]
    pub depth: Option<u32>,
    #[serde(default)]
    pub include_screenshot: bool,
    #[serde(default)]
    pub annotate: bool,
    #[serde(default = "default_true")]
    pub include_diagnostics: bool,
    #[serde(default)]
    pub image: ImageOptions,
}

impl Default for WebObserveRequest {
    fn default() -> Self {
        Self {
            session: None,
            interactive: true,
            compact: false,
            delta: false,
            selector: None,
            depth: None,
            include_screenshot: false,
            annotate: false,
            include_diagnostics: true,
            image: ImageOptions::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebObserveResult {
    pub driver: String,
    pub session: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<String>,
    #[serde(default)]
    pub console_errors: Vec<String>,
    #[serde(default)]
    pub failed_requests: Vec<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_info: Option<ImageInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screenshot_mime: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screenshot_b64: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WebAction {
    Open {
        url: String,
    },
    Click {
        selector: String,
        #[serde(default)]
        double: bool,
    },
    Fill {
        selector: String,
        text: String,
    },
    Type {
        selector: String,
        text: String,
        #[serde(default)]
        clear: bool,
        #[serde(default)]
        delay_ms: Option<u64>,
    },
    Press {
        key: String,
    },
    Hover {
        selector: String,
    },
    Select {
        selector: String,
        values: Vec<String>,
    },
    Check {
        selector: String,
        #[serde(default = "default_true")]
        checked: bool,
    },
    Scroll {
        #[serde(default)]
        selector: Option<String>,
        #[serde(default)]
        direction: Option<String>,
        #[serde(default)]
        amount: Option<i32>,
    },
    WaitFor {
        #[serde(default)]
        selector: Option<String>,
        #[serde(default)]
        text: Option<String>,
        #[serde(default)]
        url: Option<String>,
        #[serde(default)]
        ms: Option<u64>,
    },
    Eval {
        script: String,
    },
    CookiesSet {
        name: String,
        value: String,
        #[serde(default)]
        url: Option<String>,
        #[serde(default)]
        domain: Option<String>,
    },
    StorageSet {
        #[serde(default = "default_local_storage")]
        storage_type: String,
        key: String,
        value: String,
    },
    Dialog {
        accept: bool,
        #[serde(default)]
        prompt_text: Option<String>,
    },
    Navigate {
        action: String,
    },
    TabSwitch {
        tab: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebActAndObserveRequest {
    #[serde(default)]
    pub session: Option<String>,
    pub actions: Vec<WebAction>,
    #[serde(default = "default_true")]
    pub include_snapshot: bool,
    #[serde(default)]
    pub delta: bool,
    #[serde(default)]
    pub include_screenshot: bool,
    #[serde(default)]
    pub annotate: bool,
    #[serde(default = "default_true")]
    pub include_diagnostics: bool,
    #[serde(default)]
    pub image: ImageOptions,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebActAndObserveResult {
    pub driver: String,
    pub session: String,
    pub actions_executed: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_action_output: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<String>,
    #[serde(default)]
    pub console_errors: Vec<String>,
    #[serde(default)]
    pub failed_requests: Vec<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_info: Option<ImageInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screenshot_mime: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screenshot_b64: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WebInspectKind {
    NetworkRequests,
    NetworkRequest,
    Console,
    Errors,
    Cookies,
    Storage,
    Tabs,
    Vitals,
    A11yAudit,
    Eval,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebInspectRequest {
    #[serde(default)]
    pub session: Option<String>,
    pub kind: WebInspectKind,
    #[serde(default)]
    pub request_id: Option<String>,
    #[serde(default)]
    pub filter: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub method: Option<String>,
    #[serde(default)]
    pub storage_type: Option<String>,
    #[serde(default)]
    pub key: Option<String>,
    #[serde(default)]
    pub script: Option<String>,
    #[serde(default)]
    pub clear: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WebCloseRequest {
    #[serde(default)]
    pub session: Option<String>,
    #[serde(default)]
    pub all: bool,
}

// ============================================================
// Audit & Live Monitor Events
// ============================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditEvent {
    pub id: String,
    pub timestamp: DateTime<Utc>,
    pub kind: String,
    pub summary: String,
    pub allowed: bool,
    pub detail: Option<String>,
    pub highlight_point: Option<(i32, i32)>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RequestEntry {
    pub credential: Option<String>,
    pub client_name: Option<String>,
    pub client_version: Option<String>,
    pub client_id: Option<String>,
    pub trace_id: Option<String>,
    pub node: Option<String>,
    pub peer: Option<String>,
    pub via: Option<String>,
    pub http_status: Option<u16>,
    pub request_bytes: Option<u64>,
    pub response_bytes: Option<u64>,
    pub image_bytes: Option<u64>,
    pub image_base64_bytes: Option<u64>,
    pub gui: Option<GuiMetrics>,
    pub id: String,
    pub timestamp: i64,
    pub source: String,
    pub origin: String,
    pub operation: String,
    pub status: String,
    pub duration: u64,
    pub target: String,
    pub actions: Vec<String>,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum MonitorWsMessage {
    StateChanged {
        control_state: RuntimeControlState,
    },
    Audit {
        item: AuditEvent,
    },
    Request {
        item: Box<RequestEntry>,
    },
    PreviewStatus {
        status: String,
    },
    Frame {
        window: Option<WindowInfo>,
        timestamp: DateTime<Utc>,
        mime: String,
        data_b64: String,
        width: u32,
        height: u32,
        highlight_point: Option<(i32, i32)>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gui_driver_mode_accepts_legacy_values_as_cua_sidecar() {
        for raw in ["\"cua_sidecar\"", "\"auto\"", "\"native_fallback\""] {
            let parsed: GuiDriverMode = serde_json::from_str(raw).expect("parse legacy mode");
            assert_eq!(parsed, GuiDriverMode::CuaSidecar);
        }
        assert_eq!(
            serde_json::to_string(&GuiDriverMode::CuaSidecar).unwrap(),
            "\"cua_sidecar\""
        );
    }

    #[test]
    fn gui_action_and_policy_remain_backward_compatible() {
        let click: GuiAction =
            serde_json::from_str(r#"{"type":"click_a11y","a11y_id":"s00000001:3"}"#).unwrap();
        assert!(matches!(
            click,
            GuiAction::ClickA11y { button, double: false, .. } if button == "left"
        ));
        let typed: GuiAction =
            serde_json::from_str(r#"{"type":"type_text","text":"hi"}"#).unwrap();
        assert!(matches!(typed, GuiAction::TypeText { a11y_id: None, .. }));
        let set_val: GuiAction = serde_json::from_str(
            r#"{"type":"set_value_a11y","a11y_id":"s00000001:4","value":"abc"}"#,
        )
        .unwrap();
        assert!(matches!(set_val, GuiAction::SetValueA11y { .. }));
        let menu: GuiAction =
            serde_json::from_str(r#"{"type":"invoke_menu","path":["File","Save As..."]}"#)
                .unwrap();
        assert!(matches!(menu, GuiAction::InvokeMenu { path } if path.len() == 2));

        let legacy_policy: PolicyConfig = serde_json::from_str("{}").unwrap();
        assert!(legacy_policy.web_policy.enabled);
        assert!(legacy_policy.web_policy.allow_headed);
        assert!(legacy_policy.web_policy.allowed_origins.is_empty());
    }
}
