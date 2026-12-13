/**
 * Zero-dependency TypeScript / Bun / Node 20+ client SDK for rcua remote desktop nodes.
 */

export interface RcuaClientOptions {
  url?: string;
  token?: string;
  clientName?: string;
  clientVersion?: string;
}

export interface ImageOptions {
  profile?: "auto" | "economy" | "hd" | "original";
  max_dimension?: number;
  target_kib?: number;
  region?: [number, number, number, number];
}

export type GuiAction =
  | { type: "click"; x: number; y: number; button?: "left" | "right" | "middle"; double?: boolean }
  | { type: "click_a11y"; a11y_id: string }
  | { type: "move"; x: number; y: number }
  | { type: "drag"; from_x: number; from_y: number; to_x: number; to_y: number }
  | { type: "type_text"; text: string }
  | { type: "hotkey"; keys: string[] }
  | { type: "scroll"; x: number; y: number; delta_x: number; delta_y: number }
  | { type: "wait_ms"; ms: number };

export class RcuaClient {
  private baseUrl: string;
  private token: string;

  constructor(private opts: RcuaClientOptions = {}) {
    const env = typeof process !== "undefined" ? process.env : {};
    this.baseUrl = (opts.url || env.RCUA_LOCAL_API || "http://127.0.0.1:9527").replace(/\/+$/, "");
    this.token = opts.token || env.RCUA_SCRIPT_TOKEN || env.RCUA_TOKEN || "";
  }

  private async request<T = any>(method: string, path: string, body?: unknown): Promise<T> {
    const res = await fetch(`${this.baseUrl}${path}`, {
      method,
      headers: {
        "Content-Type": "application/json",
        "X-RCUA-Client": "TypeScript SDK",
        "X-RCUA-Client-Name": this.opts.clientName ?? "",
        "X-RCUA-Client-Version": this.opts.clientVersion ?? "",
        Authorization: `Bearer ${this.token}`,
      },
      body: body !== undefined ? JSON.stringify(body) : undefined,
    });
    if (!res.ok) {
      throw new Error(`rcua HTTP ${res.status} ${method} ${path}: ${await res.text()}`);
    }
    return res.json() as Promise<T>;
  }

  nodeInfo() {
    return this.request("GET", "/api/node/info");
  }

  peers() {
    return this.request("GET", "/api/peers");
  }

  exec(program: string, args: string[], cwd: string, timeoutSecs = 300) {
    return this.request("POST", "/api/processes/exec", {
      program,
      args,
      cwd,
      timeout_secs: timeoutSecs,
    });
  }

  launchApp(opts: {
    program: string;
    cwd: string;
    args?: string[];
    enableCdp?: boolean;
    cdpPort?: number;
    image?: ImageOptions;
    waitForWindowMs?: number;
  }) {
    return this.request("POST", "/api/apps/launch", {
      image: opts.image,
      program: opts.program,
      cwd: opts.cwd,
      args: opts.args ?? [],
      enable_cdp: opts.enableCdp ?? false,
      cdp_port: opts.cdpPort ?? 9222,
      rust_backtrace: true,
      wait_for_window_ms: opts.waitForWindowMs ?? 2500,
    });
  }

  logs(procId: string, cursor = 0, maxLines = 120) {
    return this.request("GET", `/api/processes/${procId}/logs?cursor=${cursor}&max_lines=${maxLines}`);
  }

  stopProcess(procId: string) {
    return this.request("POST", `/api/processes/${procId}/stop`);
  }

  windows(appId?: string) {
    const qs = appId ? `?app_id=${encodeURIComponent(appId)}` : "";
    return this.request("GET", `/api/apps/windows${qs}`);
  }

  observe(opts: {
    appId?: string;
    windowId?: string;
    includeScreenshot?: boolean;
    includeA11y?: boolean;
    image?: ImageOptions;
    since?: string;
    coordinateGrid?: boolean;
  } = {}) {
    return this.request("POST", "/api/gui/observe", {
      app_id: opts.appId,
      window_id: opts.windowId,
      include_screenshot: opts.includeScreenshot ?? true,
      include_a11y: opts.includeA11y ?? true,
      image: opts.image,
      since: opts.since,
      coordinate_grid: opts.coordinateGrid ?? false,
    });
  }

  actAndObserve(
    actions: GuiAction[],
    opts: {
      appId?: string;
      windowId?: string;
      image?: ImageOptions;
      frameId?: string;
      includeScreenshot?: boolean;
      includeA11y?: boolean;
    } = {}
  ) {
    return this.request("POST", "/api/gui/act", {
      image: opts.image,
      frame_id: opts.frameId,
      actions,
      app_id: opts.appId,
      window_id: opts.windowId,
      include_screenshot: opts.includeScreenshot ?? true,
      include_a11y: opts.includeA11y ?? true,
    });
  }

  waitFor(opts: {
    condition: "window_ready" | "visual_stable" | "text_present";
    appId?: string;
    text?: string;
    timeoutMs?: number;
  }) {
    return this.request("POST", "/api/gui/wait", {
      app_id: opts.appId,
      condition: opts.condition,
      text: opts.text,
      timeout_ms: opts.timeoutMs ?? 5000,
    });
  }

  crashSummary(procId: string) {
    return this.request("GET", `/api/debug/crash/${procId}`);
  }

  runScript(runtime: "python" | "type_script" | "java_script", code: string, cwd: string) {
    return this.request("POST", "/api/scripts/run", {
      runtime,
      code,
      cwd,
      args: [],
      packages: [],
      timeout_secs: 60,
    });
  }
}
