import { invoke } from "@tauri-apps/api/core";
import { open as tauriOpenDialog } from "@tauri-apps/plugin-dialog";
import type {
  AuditEvent, PreviewWindow, RequestPage,
  BrowseResponse,
  CrashSummaryResponse,
  DiscoveredPeer,
  NodeConfig,
  NodeInfo,
  PeerConfig,
  ProcessInfo,
  ProcessLogsResponse,
  ScriptRuntime,
} from "./types";

const TOKEN_STORAGE_KEY = "rcua_auth_token";

export interface ConnectionContext {
  baseUrl: string;
  token: string;
  isDesktop: boolean;
  initialLanguage?: string;
}

export function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

export async function bootstrapConnection(): Promise<ConnectionContext> {
  if (isTauriRuntime()) {
    const boot = await invoke<{ base_url: string; token: string; language?: string }>(
      "get_local_bootstrap"
    );
    return {
      baseUrl: boot.base_url,
      token: boot.token,
      isDesktop: true,
      initialLanguage: boot.language,
    };
  }
  const saved = localStorage.getItem(TOKEN_STORAGE_KEY) || "";
  return {
    baseUrl: "",
    token: saved,
    isDesktop: false,
  };
}

export async function syncNativeTrayLocale(labels: {
  window_title: string;
  tooltip: string;
  open_window: string;
  pause_resume: string;
  kill_switch: string;
  quit: string; monitor: string; logs: string; settings: string; status: string; startup: string;
}): Promise<void> {
  if (!isTauriRuntime()) return;
  try {
    await invoke("sync_tray_locale", { labels });
  } catch {
    // ignore outside desktop tray context
  }
}

export function saveWebToken(token: string) {
  localStorage.setItem(TOKEN_STORAGE_KEY, token);
}

export function clearWebToken() {
  localStorage.removeItem(TOKEN_STORAGE_KEY);
}

export async function pickLocalDirectoryNative(): Promise<string | null> {
  if (!isTauriRuntime()) return null;
  const selected = await tauriOpenDialog({
    directory: true,
    multiple: false,
    title: "Select Authorized Workspace Directory",
  });
  return typeof selected === "string" ? selected : null;
}

export class RcuaApi {
  constructor(private ctx: ConnectionContext) {}

  get baseUrl() {
    return this.ctx.baseUrl;
  }

  get token() {
    return this.ctx.token;
  }

  get isDesktop() {
    return this.ctx.isDesktop;
  }

  private async request<T>(method: string, path: string, body?: unknown): Promise<T> {
    const res = await fetch(`${this.ctx.baseUrl}${path}`, {
      method,
      headers: {
        "Content-Type": "application/json",
        "X-RCUA-Client": path === "/api/scripts/run" || path === "/api/gui/observe" ? "Quick Test" : "Web UI",
        Authorization: `Bearer ${this.ctx.token}`,
      },
      body: body !== undefined ? JSON.stringify(body) : undefined,
    });
    if (res.status === 401) {
      throw new Error("UNAUTHORIZED");
    }
    if (!res.ok) {
      const txt = await res.text();
      throw new Error(txt || `HTTP ${res.status}`);
    }
    return res.json() as Promise<T>;
  }

  getNodeInfo() {
    return this.request<NodeInfo>("GET", "/api/node/info");
  }

  getConfig() {
    return this.request<NodeConfig>("GET", "/api/config");
  }

  saveConfig(cfg: NodeConfig) {
    return this.request<NodeConfig>("PUT", "/api/config", cfg);
  }

  issueKey(name:string) {
    return this.request<{token:string}>("POST","/api/config/client-keys",{name});
  }

  revokeKey(name:string) {
    return this.request("DELETE","/api/config/client-keys",{name});
  }

  rotateToken() {
    return this.request<{ auth_token: string }>("POST", "/api/config/rotate-token");
  }

  grantPermission(permissionId: string) {
    return this.request<{ message: string }>("POST", "/api/permissions/grant", {
      permission_id: permissionId,
    });
  }

  runDoctor() {
    return this.request<{ output: string }>("POST", "/api/permissions/doctor");
  }

  getPeers() {
    return this.request<{ configured: PeerConfig[]; discovered: DiscoveredPeer[] }>(
      "GET",
      "/api/peers"
    );
  }

  upsertPeer(peer: PeerConfig) {
    return this.request<PeerConfig>("POST", "/api/peers", peer);
  }

  deletePeer(id: string) {
    return this.request<{ deleted: boolean }>("DELETE", `/api/peers/${id}`);
  }

  probePeer(url: string, token: string) {
    return this.request<NodeInfo>("POST", "/api/peers/probe", { url, token });
  }

  getProcessLogs(id: string, cursor = 0) {
    return this.request<ProcessLogsResponse>(
      "GET",
      `/api/processes/${id}/logs?cursor=${cursor}&max_lines=200`
    );
  }

  getCrashSummary(id: string) {
    return this.request<CrashSummaryResponse>("GET", `/api/debug/crash/${id}`);
  }

  pause() {
    return this.request<{ control_state: string }>("POST", "/api/control/pause");
  }

  resume() {
    return this.request<{ control_state: string }>("POST", "/api/control/resume");
  }

  killSwitch() {
    return this.request<{ control_state: string; processes_terminated: number }>(
      "POST",
      "/api/control/kill"
    );
  }

  getAudit() {
    return this.request<{ events: AuditEvent[] }>("GET", "/api/audit");
  }

  getProcesses() {
    return this.request<{ processes: ProcessInfo[] }>("GET", "/api/processes");
  }

  stopProcess(id: string) {
    return this.request<ProcessInfo>("POST", `/api/processes/${id}/stop`);
  }

  browseFs(path?: string) {
    const qs = path ? `?path=${encodeURIComponent(path)}` : "";
    return this.request<BrowseResponse>("GET", `/api/fs/browse${qs}`);
  }

  runScript(runtime: ScriptRuntime, code: string, cwd: string) {
    return this.request<{
      runtime_used: string;
      exit_code: number;
      timed_out: boolean;
      duration_ms: number;
      stdout: string;
      stderr: string;
    }>("POST", "/api/scripts/run", {
      runtime,
      code,
      cwd,
      args: [],
      packages: [],
      timeout_secs: 60,
    });
  }

  observeOnce(coordinateGrid: boolean) {
    return this.request<{
      driver: string;
      screenshot_mime?: string;
      screenshot_b64?: string;
      a11y_tree_compact?: string;
    }>("POST", "/api/gui/observe", {
      include_screenshot: true,
      include_a11y: true,
      coordinate_grid: coordinateGrid,

    });
  }

  requests(filter: Record<string,string> = {}) {
    return this.request<RequestPage>("GET", "/api/requests?" + new URLSearchParams(filter));
  }

  clearRequests() { return this.request("DELETE", "/api/requests"); }
  setLimits(limits: RequestPage["limits"]) { return this.request("PUT", "/api/requests", limits); }
  windows() { return this.request<{windows:PreviewWindow[]}>("GET", "/api/apps/windows"); }

  monitorWsUrl(): string {
    const tokenQ = encodeURIComponent(this.ctx.token);
    if (this.ctx.baseUrl) {
      const wsBase = this.ctx.baseUrl.replace(/^http/, "ws");
      return `${wsBase}/ws/monitor?token=${tokenQ}`;
    }
    const proto = window.location.protocol === "https:" ? "wss:" : "ws:";
    return `${proto}//${window.location.host}/ws/monitor?token=${tokenQ}`;
  }
}
