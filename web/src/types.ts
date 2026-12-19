export type GuiDriverMode = "cua_sidecar";
export type CommandPolicyMode = "strict_build" | "standard_dev" | "unrestricted";
export type GuiScopeMode = "managed_app_only" | "full_desktop";
export type ScriptRuntime = "python" | "type_script" | "java_script";
export type RuntimeControlState = "running" | "paused" | "killed";
export type PermissionState = "granted" | "denied" | "stale" | "not_required" | "unknown";

export interface AllowedRoot {
  path: string;
  read_only: boolean;
  label?: string | null;
}

export interface ScriptPolicy {
  enabled: boolean;
  allowed_runtimes: ScriptRuntime[];
  allow_local_api_callback: boolean;
  allow_ephemeral_deps: boolean;
  max_timeout_secs: number;
}

export interface WebPolicy {
  enabled: boolean;
  allow_headed: boolean;
  allowed_origins: string[];
}

export interface PolicyConfig {
  allowed_roots: AllowedRoot[];
  command_mode: CommandPolicyMode;
  extra_allowed_commands: string[];
  extra_denied_commands: string[];
  env_passthrough: string[];
  script_policy: ScriptPolicy;
  gui_scope: GuiScopeMode;
  web_policy?: WebPolicy;
}

export interface PeerConfig {
  id: string;
  name: string;
  url: string;
  token: string;
  enabled: boolean;
}

export interface PerformanceSettings {
  profile: 'auto' | 'economy' | 'hd' | 'original';
  max_dimension: number;
  target_kib: number;
  quality: number;
  min_quality: number;
  allow_hd: boolean;
  preview_quality: number;
  adaptive_preview: boolean;
  skip_duplicates: boolean;
  slow_ms: number;
  large_kib: number;
  log_client: boolean;
  log_bytes: boolean;
  log_timings: boolean;
}
export interface NodeConfig {
  client_keys?: Record<string,string>;
  performance?: PerformanceSettings;
  node_name: string;
  listen_host: string;
  listen_port: number;
  auth_token: string;
  language: string;
  gui_driver_mode: GuiDriverMode;
  cua_driver_path?: string | null;
  agent_browser_path?: string | null;
  keep_awake_on_session: boolean;
  minimize_to_tray: boolean;
  policy: PolicyConfig;
  peers: PeerConfig[];
}

export interface DisplayInfo {
  id: number;
  name: string;
  width: number;
  height: number;
  scale_factor: number;
  is_primary: boolean;
}

export interface ToolchainInfo {
  name: string;
  path: string;
  version?: string | null;
}

export interface PermissionItem {
  id: string;
  name: string;
  state: PermissionState;
  source: string;
  hint?: string | null;
}

export interface PermissionReport {
  platform: string;
  all_ready: boolean;
  screen_locked: boolean;
  cua_driver_available: boolean;
  cua_driver_version?: string | null;
  agent_browser_available?: boolean;
  agent_browser_version?: string | null;
  web_browser_available?: boolean;
  web_browser_name?: string | null;
  items: PermissionItem[];
}

export interface NodeInfo {
  node_name: string;
  version: string;
  os: string;
  arch: string;
  lan_addresses: string[];
  listen_port: number;
  control_state: RuntimeControlState;
  active_gui_driver: string;
  active_web_driver?: string;
  displays: DisplayInfo[];
  toolchains: ToolchainInfo[];
  script_runtimes: ToolchainInfo[];
  allowed_roots: AllowedRoot[];
  permissions: PermissionReport;
}

export interface ProcessInfo {
  proc_id: string;
  pid: number;
  program: string;
  cwd: string;
  label?: string | null;
  running: boolean;
  exit_code?: number | null;
  started_at: string;
  cdp_port?: number | null;
  panic_summary?: string | null;
}

export interface AuditEvent {
  id: string;
  timestamp: string;
  kind: string;
  summary: string;
  allowed: boolean;
  detail?: string | null;
  highlight_point?: [number, number] | null;
}

export interface BrowseResponse {
  path: string;
  parent?: string | null;
  directories: { name: string; path: string; is_dir: boolean; size: number }[];
}

export interface MonitorFrame {
  event: "frame";
  window?: PreviewWindow;
  timestamp: string;
  mime: string;
  data_b64: string;
  width: number;
  height: number;
  highlight_point?: [number, number] | null;
}

export interface DiscoveredPeer {
  instance_name: string;
  node_name: string;
  host: string;
  port: number;
  url: string;
  os?: string | null;
  arch?: string | null;
  version?: string | null;
  configured_peer_id?: string | null;
}

export interface LogLine {
  seq: number;
  stream: string;
  timestamp: string;
  text: string;
}

export interface ProcessLogsResponse {
  proc_id: string;
  running: boolean;
  exit_code?: number | null;
  next_cursor: number;
  lines: LogLine[];
  panic_summary?: string | null;
}

export interface CrashSummaryResponse {
  proc_id: string;
  running: boolean;
  exit_code?: number | null;
  panic_summary?: string | null;
  recent_stderr: string[];
  frames_captured: number;
  flight_record_mime?: string | null;
  flight_record_b64?: string | null;
}

export interface PreviewWindow {
  window_id: string;
  pid: number;
  app_name: string;
  title: string;
  bounds: { width: number; height: number };
}
export interface RequestEntry {
  credential?: string;
  client_name?: string;
  client_version?: string;
  client_id?: string;
  node?: string;
  peer?: string;
  via?: string;
  trace_id?: string;
  http_status?: number;
  request_bytes?: number;
  response_bytes?: number;
  image_bytes?: number;
  image_base64_bytes?: number;
  gui?: {
    capture_count: number;
    timings: Record<string, number>;
    image_info?: {
      profile: string; format: string; quality?: number;
      width: number; height: number; original_width?: number; original_height?: number;
      region: number[];
    };
  };
  id: string;
  timestamp: number;
  source: string;
  origin: string;
  operation: string;
  status: 'ok' | 'failed' | 'blocked';
  duration: number;
  target: string;
  actions: string[];
  reason: string;
}
export interface RequestPage {
  items: RequestEntry[];
  stats: { total: number; success: number; blocked: number; avg: number | null; p95?: number; sent?: number; received?: number; image?: number };
  limits: { days: number; mb: number };
  bytes: number;
}
