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
  | { type: "click_a11y"; a11y_id: string; button?: "left" | "right" | "middle"; double?: boolean }
  | { type: "set_value_a11y"; a11y_id: string; value: string }
  | { type: "invoke_menu"; path: string[] }
  | { type: "move"; x: number; y: number }
  | { type: "drag"; from_x: number; from_y: number; to_x: number; to_y: number }
  | { type: "type_text"; text: string; a11y_id?: string }
  | { type: "hotkey"; keys: string[] }
  | { type: "scroll"; x: number; y: number; delta_x: number; delta_y: number }
  | { type: "wait_ms"; ms: number };

export type WebAction =
  | { type: "open"; url: string }
  | { type: "click"; selector: string; double?: boolean }
  | { type: "fill"; selector: string; text: string }
  | { type: "type"; selector: string; text: string; clear?: boolean; delay_ms?: number }
  | { type: "press"; key: string }
  | { type: "hover"; selector: string }
  | { type: "select"; selector: string; values: string[] }
  | { type: "check"; selector: string; checked?: boolean }
  | { type: "scroll"; selector?: string; direction?: string; amount?: number }
  | { type: "wait_for"; selector?: string; text?: string; url?: string; ms?: number }
  | { type: "eval"; script: string }
  | { type: "cookies_set"; name: string; value: string; url?: string; domain?: string }
  | { type: "storage_set"; storage_type?: "local" | "session"; key: string; value: string }
  | { type: "dialog"; accept: boolean; prompt_text?: string }
  | { type: "navigate"; action: "back" | "forward" | "reload" }
  | { type: "tab_switch"; tab: string };

export type WebInspectKind =
  | "network_requests"
  | "network_request"
  | "console"
  | "errors"
  | "cookies"
  | "storage"
  | "tabs"
  | "vitals"
  | "a11y_audit"
  | "eval";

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
    a11yQuery?: string;
    a11yMaxElements?: number;
    a11yMaxDepth?: number;
    a11yTreeFormat?: "markdown" | "elements" | "both";
    image?: ImageOptions;
    since?: string;
    coordinateGrid?: boolean;
  } = {}) {
    return this.request("POST", "/api/gui/observe", {
      app_id: opts.appId,
      window_id: opts.windowId,
      include_screenshot: opts.includeScreenshot ?? true,
      include_a11y: opts.includeA11y ?? true,
      a11y_query: opts.a11yQuery,
      a11y_max_elements: opts.a11yMaxElements,
      a11y_max_depth: opts.a11yMaxDepth,
      a11y_tree_format: opts.a11yTreeFormat,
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
      a11yQuery?: string;
      a11yMaxElements?: number;
      a11yMaxDepth?: number;
      a11yTreeFormat?: "markdown" | "elements" | "both";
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
      a11y_query: opts.a11yQuery,
      a11y_max_elements: opts.a11yMaxElements,
      a11y_max_depth: opts.a11yMaxDepth,
      a11y_tree_format: opts.a11yTreeFormat,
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

  webOpen(opts: {
    session?: string;
    url?: string;
    appId?: string;
    cdpTarget?: string;
    headless?: boolean;
    viewport?: [number, number];
    includeSnapshot?: boolean;
    includeScreenshot?: boolean;
    annotate?: boolean;
    image?: ImageOptions;
  }) {
    return this.request("POST", "/api/web/open", {
      session: opts.session,
      url: opts.url,
      app_id: opts.appId,
      cdp_target: opts.cdpTarget,
      headless: opts.headless,
      viewport: opts.viewport,
      include_snapshot: opts.includeSnapshot ?? true,
      include_screenshot: opts.includeScreenshot ?? false,
      annotate: opts.annotate ?? false,
      image: opts.image,
    });
  }

  webObserve(opts: {
    session?: string;
    interactive?: boolean;
    compact?: boolean;
    delta?: boolean;
    selector?: string;
    depth?: number;
    includeScreenshot?: boolean;
    annotate?: boolean;
    includeDiagnostics?: boolean;
    image?: ImageOptions;
  } = {}) {
    return this.request("POST", "/api/web/observe", {
      session: opts.session,
      interactive: opts.interactive ?? true,
      compact: opts.compact ?? false,
      delta: opts.delta ?? false,
      selector: opts.selector,
      depth: opts.depth,
      include_screenshot: opts.includeScreenshot ?? false,
      annotate: opts.annotate ?? false,
      include_diagnostics: opts.includeDiagnostics ?? true,
      image: opts.image,
    });
  }

  webActAndObserve(
    actions: WebAction[],
    opts: {
      session?: string;
      includeSnapshot?: boolean;
      delta?: boolean;
      includeScreenshot?: boolean;
      annotate?: boolean;
      includeDiagnostics?: boolean;
      image?: ImageOptions;
    } = {}
  ) {
    return this.request("POST", "/api/web/act", {
      session: opts.session,
      actions,
      include_snapshot: opts.includeSnapshot ?? true,
      delta: opts.delta ?? false,
      include_screenshot: opts.includeScreenshot ?? false,
      annotate: opts.annotate ?? false,
      include_diagnostics: opts.includeDiagnostics ?? true,
      image: opts.image,
    });
  }

  webInspect(opts: {
    kind: WebInspectKind;
    session?: string;
    requestId?: string;
    filter?: string;
    status?: string;
    method?: string;
    storageType?: "local" | "session";
    key?: string;
    script?: string;
    clear?: boolean;
  }) {
    return this.request("POST", "/api/web/inspect", {
      session: opts.session,
      kind: opts.kind,
      request_id: opts.requestId,
      filter: opts.filter,
      status: opts.status,
      method: opts.method,
      storage_type: opts.storageType,
      key: opts.key,
      script: opts.script,
      clear: opts.clear ?? false,
    });
  }

  webClose(opts: { session?: string; all?: boolean } = {}) {
    return this.request("POST", "/api/web/close", {
      session: opts.session,
      all: opts.all ?? false,
    });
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
