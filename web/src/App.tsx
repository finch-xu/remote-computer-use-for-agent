import { useEffect, useMemo, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import {
  Activity,
  Camera,
  Check,
  Copy,
  Cpu,
  FileText,
  Flame,
  FolderOpen,
  FolderPlus,
  Globe,
  KeyRound,
  LayoutDashboard,
  Monitor,
  Network,
  OctagonAlert,
  Pause,
  Play,
  RefreshCw,
  Shield,
  ShieldAlert,
  ShieldCheck,
  Stethoscope,
  Terminal,
  Trash2,
  X,
} from "lucide-react";
import {
  bootstrapConnection,
  clearWebToken,
  pickLocalDirectoryNative,
  RcuaApi,
  saveWebToken,
  syncNativeTrayLocale,
  type ConnectionContext,
} from "./api";
import {
  LANGUAGE_STORAGE_KEY,
  normalizeLanguage,
  type SupportedLanguage,
} from "./i18n";
import type {
  CommandPolicyMode,
  CrashSummaryResponse,
  GuiScopeMode,
  MonitorFrame,
  NodeConfig,
  NodeInfo,
  ProcessLogsResponse,
  ScriptRuntime,
} from "./types";

type TabId = "dashboard" | "policy" | "peers" | "monitor" | "sandbox";

export default function App() {
  const { t, i18n } = useTranslation();
  const [ctx, setCtx] = useState<ConnectionContext | null>(null);
  const [tokenInput, setTokenInput] = useState("");
  const [authError, setAuthError] = useState<string | null>(null);
  const [activeTab, setActiveTab] = useState<TabId>("dashboard");

  useEffect(() => {
    bootstrapConnection().then((boot) => {
      setCtx(boot);
      setTokenInput(boot.token);
      if (boot.initialLanguage && !localStorage.getItem(LANGUAGE_STORAGE_KEY)) {
        const norm = normalizeLanguage(boot.initialLanguage);
        i18n.changeLanguage(norm);
      }
    });
  }, [i18n]);

  // Keep document title, html lang attribute, and Tauri 2 native System Tray labels in sync!
  useEffect(() => {
    const lang = normalizeLanguage(i18n.language);
    document.documentElement.lang = lang;
    document.title = t("app.title");
    syncNativeTrayLocale({
      window_title: t("tray.windowTitle"),
      tooltip: t("tray.tooltip"),
      open_window: t("tray.openWindow"),
      pause_resume: t("tray.pauseResume"),
      kill_switch: t("tray.killSwitch"),
      quit: t("tray.quit"),
    });
  }, [i18n.language, t]);

  const api = useMemo(() => (ctx ? new RcuaApi(ctx) : null), [ctx]);

  const nodeQuery = useQuery({
    queryKey: ["node-info", ctx?.token],
    queryFn: () => api!.getNodeInfo(),
    enabled: !!api && !!ctx?.token,
    refetchInterval: 4000,
    retry: false,
  });

  const configQuery = useQuery({
    queryKey: ["config", ctx?.token],
    queryFn: () => api!.getConfig(),
    enabled: !!api && !!ctx?.token && !nodeQuery.isError,
    retry: false,
  });

  const qc = useQueryClient();

  const switchLanguage = async (next: SupportedLanguage) => {
    localStorage.setItem(LANGUAGE_STORAGE_KEY, next);
    await i18n.changeLanguage(next);
    if (api && configQuery.data && configQuery.data.language !== next) {
      try {
        await api.saveConfig({ ...configQuery.data, language: next });
        qc.invalidateQueries({ queryKey: ["config"] });
      } catch {
        // ignore if not yet authenticated
      }
    }
  };

  const handleControl = async (action: "pause" | "resume" | "kill") => {
    if (!api) return;
    if (action === "pause") await api.pause();
    if (action === "resume") await api.resume();
    if (action === "kill") await api.killSwitch();
    qc.invalidateQueries({ queryKey: ["node-info"] });
    qc.invalidateQueries({ queryKey: ["audit"] });
    qc.invalidateQueries({ queryKey: ["processes"] });
  };

  if (!ctx) {
    return (
      <div className="flex h-screen items-center justify-center bg-zinc-950 text-zinc-400">
        {t("app.connecting")}
      </div>
    );
  }

  const currentLang = normalizeLanguage(i18n.language);

  const needsAuth =
    !ctx.isDesktop &&
    (!ctx.token || (nodeQuery.isError && nodeQuery.error?.message === "UNAUTHORIZED"));

  if (needsAuth) {
    return (
      <div className="flex min-h-screen items-center justify-center bg-zinc-950 p-6">
        <div className="w-full max-w-md rounded-2xl border border-zinc-800 bg-zinc-900/80 p-8 shadow-2xl">
          <div className="mb-6 flex items-center justify-between">
            <div className="flex items-center gap-3">
              <div className="flex h-10 w-10 items-center justify-center rounded-xl bg-indigo-500/20 text-indigo-400">
                <KeyRound className="h-5 w-5" />
              </div>
              <div>
                <h1 className="text-lg font-semibold text-zinc-100">{t("auth.title")}</h1>
                <p className="text-xs text-zinc-400">{t("auth.subtitle")}</p>
              </div>
            </div>
            <LanguageToggle current={currentLang} onChange={switchLanguage} />
          </div>

          <form
            onSubmit={(e) => {
              e.preventDefault();
              setAuthError(null);
              saveWebToken(tokenInput.trim());
              setCtx({ ...ctx, token: tokenInput.trim() });
            }}
            className="space-y-4"
          >
            <div>
              <label className="mb-1.5 block text-xs font-medium text-zinc-400">
                {t("auth.tokenLabel")}
              </label>
              <input
                type="password"
                value={tokenInput}
                onChange={(e) => setTokenInput(e.target.value)}
                placeholder="rcua_..."
                className="w-full rounded-lg border border-zinc-700 bg-zinc-950 px-3 py-2 text-sm text-zinc-100 outline-none focus:border-indigo-500"
              />
            </div>
            {(authError || nodeQuery.isError) && (
              <p className="text-xs text-rose-400">{t("auth.invalid")}</p>
            )}
            <button
              type="submit"
              className="w-full rounded-lg bg-indigo-600 px-4 py-2 text-sm font-medium text-white transition hover:bg-indigo-500"
            >
              {t("auth.connect")}
            </button>
          </form>
        </div>
      </div>
    );
  }

  const info = nodeQuery.data;
  const controlState = info?.control_state ?? "running";

  return (
    <div className="flex h-screen overflow-hidden bg-zinc-950 text-zinc-100">
      {/* Sidebar */}
      <aside className="flex w-60 flex-col border-r border-zinc-800/80 bg-zinc-900/50">
        <div className="border-b border-zinc-800/80 px-5 py-4">
          <div className="flex items-center gap-2.5">
            <div className="flex h-8 w-8 items-center justify-center rounded-lg bg-indigo-600 text-sm font-bold text-white">
              R
            </div>
            <div className="min-w-0">
              <div className="truncate text-sm font-semibold text-zinc-100">
                {info?.node_name ?? "rcua node"}
              </div>
              <div className="text-[11px] text-zinc-400">
                {ctx.isDesktop ? t("app.desktopBadge") : t("app.webBadge")} · v{info?.version ?? "0.1"}
              </div>
            </div>
          </div>
        </div>

        <nav className="flex-1 space-y-1 p-3">
          <NavBtn
            active={activeTab === "dashboard"}
            onClick={() => setActiveTab("dashboard")}
            icon={<LayoutDashboard className="h-4 w-4" />}
            label={t("nav.dashboard")}
          />
          <NavBtn
            active={activeTab === "policy"}
            onClick={() => setActiveTab("policy")}
            icon={<Shield className="h-4 w-4" />}
            label={t("nav.policy")}
          />
          <NavBtn
            active={activeTab === "peers"}
            onClick={() => setActiveTab("peers")}
            icon={<Network className="h-4 w-4" />}
            label={t("nav.peers")}
          />
          <NavBtn
            active={activeTab === "monitor"}
            onClick={() => setActiveTab("monitor")}
            icon={<Monitor className="h-4 w-4" />}
            label={t("nav.monitor")}
          />
          <NavBtn
            active={activeTab === "sandbox"}
            onClick={() => setActiveTab("sandbox")}
            icon={<Terminal className="h-4 w-4" />}
            label={t("nav.sandbox")}
          />
        </nav>

        <div className="space-y-2.5 border-t border-zinc-800/80 p-3 text-xs text-zinc-500">
          <div className="flex items-center justify-between">
            <span>{t("app.language")}</span>
            <LanguageToggle current={currentLang} onChange={switchLanguage} />
          </div>
          <div className="flex items-center justify-between gap-2">
            <span>{t("app.driver")}</span>
            <span
              className={`truncate font-mono text-[11px] ${
                info?.permissions.cua_driver_available === false
                  ? "text-amber-400"
                  : "text-emerald-300"
              }`}
            >
              {info?.active_gui_driver ?? "..."}
            </span>
          </div>
          {!ctx.isDesktop && (
            <button
              onClick={() => {
                clearWebToken();
                setCtx({ ...ctx, token: "" });
              }}
              className="w-full rounded border border-zinc-800 py-1 text-center text-zinc-400 hover:bg-zinc-800 hover:text-zinc-200"
            >
              {t("app.signOut")}
            </button>
          )}
        </div>
      </aside>

      {/* Main Column */}
      <div className="flex flex-1 flex-col overflow-hidden">
        {/* Top Safety Control Bar */}
        <header className="flex items-center justify-between border-b border-zinc-800/80 bg-zinc-900/30 px-6 py-3">
          <div className="flex items-center gap-3">
            <StatusBadge state={controlState} />
            <span className="text-xs text-zinc-400">
              {info
                ? `${info.os}/${info.arch} · LAN http://${info.lan_addresses[0] ?? "127.0.0.1"}:${info.listen_port}`
                : t("status.loadingTelemetry")}
            </span>
          </div>

          <div className="flex items-center gap-2">
            {controlState === "running" ? (
              <button
                onClick={() => handleControl("pause")}
                className="inline-flex items-center gap-1.5 rounded-lg border border-amber-500/40 bg-amber-500/10 px-3 py-1.5 text-xs font-medium text-amber-300 hover:bg-amber-500/20"
              >
                <Pause className="h-3.5 w-3.5" />
                {t("status.pauseAgent")}
              </button>
            ) : (
              <button
                onClick={() => handleControl("resume")}
                className="inline-flex items-center gap-1.5 rounded-lg border border-emerald-500/40 bg-emerald-500/10 px-3 py-1.5 text-xs font-medium text-emerald-300 hover:bg-emerald-500/20"
              >
                <Play className="h-3.5 w-3.5" />
                {t("status.resume")}
              </button>
            )}
            <button
              onClick={() => handleControl("kill")}
              className="inline-flex items-center gap-1.5 rounded-lg bg-rose-600 px-3 py-1.5 text-xs font-semibold text-white hover:bg-rose-500"
            >
              <OctagonAlert className="h-3.5 w-3.5" />
              {t("status.killSwitch")}
            </button>
          </div>
        </header>

        {configQuery.data?.policy.command_mode === "unrestricted" && (
          <div className="flex items-center gap-2 border-b border-amber-500/30 bg-amber-500/10 px-6 py-2 text-xs text-amber-300">
            <ShieldAlert className="h-4 w-4 shrink-0" />
            {t("status.unrestrictedWarning")}
          </div>
        )}

        <main className="flex-1 overflow-y-auto p-6">
          {activeTab === "dashboard" && info && api && <DashboardView info={info} api={api} />}
          {activeTab === "policy" && configQuery.data && api && (
            <PolicyView
              config={configQuery.data}
              api={api}
              onTokenRotated={(newToken) => {
                if (!ctx.isDesktop) saveWebToken(newToken);
                setCtx({ ...ctx, token: newToken });
              }}
            />
          )}
          {activeTab === "peers" && api && <PeersView api={api} />}
          {activeTab === "monitor" && api && <MonitorView api={api} />}
          {activeTab === "sandbox" && info && api && <QuickTestView info={info} api={api} />}
        </main>
      </div>
    </div>
  );
}

function LanguageToggle({
  current,
  onChange,
}: {
  current: SupportedLanguage;
  onChange: (lang: SupportedLanguage) => void;
}) {
  return (
    <div className="inline-flex items-center gap-1 rounded-md border border-zinc-800 bg-zinc-950 p-0.5 text-[11px]">
      <Globe className="ml-1 h-3 w-3 text-zinc-500" />
      <button
        type="button"
        onClick={() => onChange("en")}
        className={`rounded px-1.5 py-0.5 ${
          current === "en" ? "bg-indigo-600 text-white" : "text-zinc-400 hover:text-zinc-200"
        }`}
      >
        EN
      </button>
      <button
        type="button"
        onClick={() => onChange("zh-CN")}
        className={`rounded px-1.5 py-0.5 ${
          current === "zh-CN" ? "bg-indigo-600 text-white" : "text-zinc-400 hover:text-zinc-200"
        }`}
      >
        中文
      </button>
    </div>
  );
}

function NavBtn({
  active,
  onClick,
  icon,
  label,
}: {
  active: boolean;
  onClick: () => void;
  icon: React.ReactNode;
  label: string;
}) {
  return (
    <button
      onClick={onClick}
      className={`flex w-full items-center gap-2.5 rounded-lg px-3 py-2 text-sm transition ${
        active
          ? "bg-indigo-500/15 font-medium text-indigo-300"
          : "text-zinc-400 hover:bg-zinc-800/60 hover:text-zinc-200"
      }`}
    >
      {icon}
      {label}
    </button>
  );
}

function StatusBadge({ state }: { state: string }) {
  const { t } = useTranslation();
  const styles: Record<string, string> = {
    running: "border-emerald-500/40 bg-emerald-500/15 text-emerald-300",
    paused: "border-amber-500/40 bg-amber-500/15 text-amber-300",
    killed: "border-rose-500/40 bg-rose-500/15 text-rose-300",
  };
  return (
    <span
      className={`inline-flex items-center gap-1.5 rounded-full border px-2.5 py-0.5 text-xs font-medium ${
        styles[state] ?? styles.running
      }`}
    >
      <span className="h-1.5 w-1.5 rounded-full bg-current" />
      {t(`status.${state}`, state)}
    </span>
  );
}

function DashboardView({ info, api }: { info: NodeInfo; api: RcuaApi }) {
  const { t } = useTranslation();
  const [mcpTab, setMcpTab] = useState<"http" | "proxy">("http");
  const [copied, setCopied] = useState(false);
  const [grantMsg, setGrantMsg] = useState<string | null>(null);
  const [doctorOut, setDoctorOut] = useState<string | null>(null);
  const qc = useQueryClient();

  const lanUrl = `http://${info.lan_addresses[0] ?? "127.0.0.1"}:${info.listen_port}`;
  const httpConfig = JSON.stringify(
    {
      mcpServers: {
        [info.node_name]: {
          type: "http",
          url: `${lanUrl}/mcp`,
          headers: { Authorization: `Bearer ${api.token}` },
        },
      },
    },
    null,
    2
  );

  const proxyConfig = JSON.stringify(
    {
      mcpServers: {
        [info.node_name]: {
          command: "rcua",
          args: ["mcp-proxy", "--url", lanUrl, "--token", api.token],
        },
      },
    },
    null,
    2
  );

  const snippet = mcpTab === "http" ? httpConfig : proxyConfig;

  const copySnippet = () => {
    navigator.clipboard.writeText(snippet);
    setCopied(true);
    setTimeout(() => setCopied(false), 1800);
  };

  return (
    <div className="mx-auto max-w-5xl space-y-6">
      <section className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-5">
        <div className="mb-4 flex flex-wrap items-center justify-between gap-2">
          <div className="flex items-center gap-2.5">
            {info.permissions.all_ready ? (
              <ShieldCheck className="h-5 w-5 text-emerald-400" />
            ) : (
              <ShieldAlert className="h-5 w-5 text-amber-400" />
            )}
            <div>
              <h2 className="text-sm font-semibold">{t("dashboard.permissionTitle")}</h2>
              <p
                className={`text-xs ${
                  info.permissions.cua_driver_available ? "text-zinc-400" : "text-amber-300"
                }`}
              >
                {info.permissions.cua_driver_available
                  ? t("dashboard.cuaPowered", {
                      version: info.permissions.cua_driver_version ?? "detected",
                    })
                  : t("dashboard.cuaMissing")}
              </p>
            </div>
          </div>
          <div className="flex items-center gap-2">
            <button
              onClick={async () => {
                const res = await api.runDoctor();
                setDoctorOut(res.output);
              }}
              className="inline-flex items-center gap-1.5 rounded-lg border border-zinc-700 px-3 py-1.5 text-xs text-zinc-300 hover:bg-zinc-800"
            >
              <Stethoscope className="h-3.5 w-3.5" />
              {t("dashboard.runDoctor")}
            </button>
            <button
              onClick={() => qc.invalidateQueries({ queryKey: ["node-info"] })}
              className="inline-flex items-center gap-1.5 rounded-lg border border-zinc-700 px-3 py-1.5 text-xs text-zinc-300 hover:bg-zinc-800"
            >
              <RefreshCw className="h-3.5 w-3.5" />
              {t("dashboard.recheck")}
            </button>
          </div>
        </div>

        <div className="grid gap-3 md:grid-cols-2">
          {info.permissions.items.map((item) => (
            <div
              key={item.id}
              className="flex items-start justify-between gap-3 rounded-lg border border-zinc-800 bg-zinc-950/70 p-3.5"
            >
              <div>
                <div className="flex items-center gap-2">
                  <span className="text-sm font-medium text-zinc-200">{item.name}</span>
                  <span
                    className={`rounded px-1.5 py-0.5 text-[10px] font-medium uppercase ${
                      item.state === "granted" || item.state === "not_required"
                        ? "bg-emerald-500/15 text-emerald-300"
                        : "bg-amber-500/15 text-amber-300"
                    }`}
                  >
                    {item.state}
                  </span>
                </div>
                {item.hint && <p className="mt-1 text-xs text-zinc-400">{item.hint}</p>}
                <p className="mt-1 font-mono text-[10px] text-zinc-500">
                  {t("dashboard.source", { source: item.source })}
                </p>
              </div>
              {item.state !== "granted" && item.state !== "not_required" && (
                <button
                  onClick={async () => {
                    const res = await api.grantPermission(item.id);
                    setGrantMsg(res.message);
                  }}
                  className="shrink-0 rounded-md bg-indigo-600 px-2.5 py-1 text-xs font-medium text-white hover:bg-indigo-500"
                >
                  {t("dashboard.grant")}
                </button>
              )}
            </div>
          ))}
        </div>
        {grantMsg && <p className="mt-3 text-xs text-indigo-300">{grantMsg}</p>}
        {doctorOut && (
          <div className="relative mt-3 rounded-lg border border-zinc-800 bg-black p-3">
            <button
              onClick={() => setDoctorOut(null)}
              className="absolute right-2 top-2 text-zinc-500 hover:text-zinc-300"
            >
              <X className="h-3.5 w-3.5" />
            </button>
            <pre className="max-h-48 overflow-auto text-[11px] text-emerald-300">{doctorOut}</pre>
          </div>
        )}
      </section>

      <section className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-5">
        <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
          <div>
            <h2 className="text-sm font-semibold">{t("dashboard.mcpTitle")}</h2>
            <p className="text-xs text-zinc-400">{t("dashboard.mcpSubtitle")}</p>
          </div>
          <div className="flex items-center gap-2">
            <div className="inline-flex rounded-lg border border-zinc-800 bg-zinc-950 p-0.5 text-xs">
              <button
                onClick={() => setMcpTab("http")}
                className={`rounded-md px-2.5 py-1 ${
                  mcpTab === "http" ? "bg-zinc-800 text-zinc-100" : "text-zinc-400"
                }`}
              >
                {t("dashboard.mcpHttpTab")}
              </button>
              <button
                onClick={() => setMcpTab("proxy")}
                className={`rounded-md px-2.5 py-1 ${
                  mcpTab === "proxy" ? "bg-zinc-800 text-zinc-100" : "text-zinc-400"
                }`}
              >
                {t("dashboard.mcpProxyTab")}
              </button>
            </div>
            <button
              onClick={copySnippet}
              className="inline-flex items-center gap-1.5 rounded-lg bg-zinc-800 px-3 py-1.5 text-xs text-zinc-200 hover:bg-zinc-700"
            >
              {copied ? (
                <Check className="h-3.5 w-3.5 text-emerald-400" />
              ) : (
                <Copy className="h-3.5 w-3.5" />
              )}
              {copied ? t("dashboard.copied") : t("dashboard.copyJson")}
            </button>
          </div>
        </div>
        <pre className="overflow-x-auto rounded-lg border border-zinc-800 bg-zinc-950 p-4 text-xs text-indigo-200">
          {snippet}
        </pre>
      </section>

      <div className="grid gap-4 md:grid-cols-2">
        <section className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-5">
          <div className="mb-3 flex items-center gap-2 text-sm font-semibold">
            <Monitor className="h-4 w-4 text-indigo-400" />
            {t("dashboard.displaysTitle")}
          </div>
          <div className="space-y-2">
            {info.displays.length === 0 ? (
              <p className="text-xs text-zinc-500">{t("dashboard.noDisplays")}</p>
            ) : (
              info.displays.map((d) => (
                <div
                  key={d.id}
                  className="flex items-center justify-between rounded-lg border border-zinc-800 bg-zinc-950/70 px-3 py-2 text-xs"
                >
                  <span className="font-medium text-zinc-200">
                    {d.name}{" "}
                    {d.is_primary && (
                      <span className="text-indigo-400">{t("dashboard.primary")}</span>
                    )}
                  </span>
                  <span className="font-mono text-zinc-400">
                    {d.width}×{d.height} @ {Math.round(d.scale_factor * 100)}% DPI
                  </span>
                </div>
              ))
            )}
          </div>
        </section>

        <section className="rounded-xl border border-zinc-800 bg-zinc-900/50 p-5">
          <div className="mb-3 flex items-center gap-2 text-sm font-semibold">
            <Cpu className="h-4 w-4 text-indigo-400" />
            {t("dashboard.toolchainsTitle")}
          </div>
          <div className="flex flex-wrap gap-1.5">
            {info.toolchains.map((tc) => (
              <span
                key={`tc-${tc.name}`}
                title={tc.version ?? tc.path}
                className="rounded-md border border-zinc-700 bg-zinc-950 px-2 py-1 font-mono text-[11px] text-zinc-200"
              >
                {tc.name}
              </span>
            ))}
            {info.script_runtimes.map((r) => (
              <span
                key={`sr-${r.name}`}
                title={r.version ?? r.path}
                className="rounded-md border border-indigo-500/30 bg-indigo-500/10 px-2 py-1 font-mono text-[11px] text-indigo-300"
              >
                {r.name}
              </span>
            ))}
          </div>
        </section>
      </div>
    </div>
  );
}

function PolicyView({
  config,
  api,
  onTokenRotated,
}: {
  config: NodeConfig;
  api: RcuaApi;
  onTokenRotated: (token: string) => void;
}) {
  const { t } = useTranslation();
  const [draft, setDraft] = useState<NodeConfig>(config);
  const [newPath, setNewPath] = useState("");
  const [browseOpen, setBrowseOpen] = useState(false);
  const [browsePath, setBrowsePath] = useState<string | undefined>(undefined);
  const [savedToast, setSavedToast] = useState(false);
  const qc = useQueryClient();

  useEffect(() => {
    setDraft(config);
  }, [config]);

  const browseQuery = useQuery({
    queryKey: ["fs-browse", browsePath],
    queryFn: () => api.browseFs(browsePath),
    enabled: browseOpen,
  });

  const saveMutation = useMutation({
    mutationFn: (next: NodeConfig) => api.saveConfig(next),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ["config"] });
      qc.invalidateQueries({ queryKey: ["node-info"] });
      setSavedToast(true);
      setTimeout(() => setSavedToast(false), 2000);
    },
  });

  const addRoot = (path: string) => {
    const trimmed = path.trim();
    if (!trimmed) return;
    if (draft.policy.allowed_roots.some((r) => r.path === trimmed)) return;
    setDraft({
      ...draft,
      policy: {
        ...draft.policy,
        allowed_roots: [...draft.policy.allowed_roots, { path: trimmed, read_only: false }],
      },
    });
    setNewPath("");
  };

  const toggleRuntime = (rt: ScriptRuntime) => {
    const cur = draft.policy.script_policy.allowed_runtimes;
    const next = cur.includes(rt) ? cur.filter((x) => x !== rt) : [...cur, rt];
    setDraft({
      ...draft,
      policy: {
        ...draft.policy,
        script_policy: { ...draft.policy.script_policy, allowed_runtimes: next },
      },
    });
  };

  return (
    <div className="mx-auto max-w-4xl space-y-6">
      <div className="flex items-center justify-between">
        <div>
          <h1 className="text-base font-semibold">{t("policy.title")}</h1>
          <p className="text-xs text-zinc-400">{t("policy.subtitle")}</p>
        </div>
        <button
          onClick={() => saveMutation.mutate(draft)}
          disabled={saveMutation.isPending}
          className="inline-flex items-center gap-2 rounded-lg bg-indigo-600 px-4 py-2 text-sm font-medium text-white hover:bg-indigo-500 disabled:opacity-60"
        >
          {savedToast ? <Check className="h-4 w-4" /> : null}
          {saveMutation.isPending
            ? t("policy.saving")
            : savedToast
              ? t("policy.saved")
              : t("policy.save")}
        </button>
      </div>

      {/* 1. Allowed Workspaces */}
      <section className="space-y-4 rounded-xl border border-zinc-800 bg-zinc-900/50 p-5">
        <div>
          <h2 className="text-sm font-semibold">{t("policy.section1Title")}</h2>
          <p className="text-xs text-zinc-400">{t("policy.section1Desc")}</p>
        </div>

        <div className="space-y-2">
          {draft.policy.allowed_roots.map((root, idx) => (
            <div
              key={`${root.path}-${idx}`}
              className="flex items-center justify-between gap-3 rounded-lg border border-zinc-800 bg-zinc-950 px-3 py-2"
            >
              <span className="truncate font-mono text-xs text-zinc-200">{root.path}</span>
              <div className="flex items-center gap-3">
                <label className="flex items-center gap-1.5 text-xs text-zinc-400">
                  <input
                    type="checkbox"
                    checked={root.read_only}
                    onChange={(e) => {
                      const roots = [...draft.policy.allowed_roots];
                      roots[idx] = { ...roots[idx], read_only: e.target.checked };
                      setDraft({ ...draft, policy: { ...draft.policy, allowed_roots: roots } });
                    }}
                  />
                  {t("policy.readOnly")}
                </label>
                <button
                  onClick={() => {
                    const roots = draft.policy.allowed_roots.filter((_, i) => i !== idx);
                    setDraft({ ...draft, policy: { ...draft.policy, allowed_roots: roots } });
                  }}
                  className="text-zinc-500 hover:text-rose-400"
                >
                  <Trash2 className="h-4 w-4" />
                </button>
              </div>
            </div>
          ))}
        </div>

        <div className="flex gap-2">
          <input
            value={newPath}
            onChange={(e) => setNewPath(e.target.value)}
            placeholder="~/rcua-workspaces/my-project"
            className="flex-1 rounded-lg border border-zinc-700 bg-zinc-950 px-3 py-1.5 font-mono text-xs text-zinc-100 outline-none focus:border-indigo-500"
          />
          <button
            onClick={() => addRoot(newPath)}
            className="inline-flex items-center gap-1.5 rounded-lg bg-zinc-800 px-3 py-1.5 text-xs text-zinc-200 hover:bg-zinc-700"
          >
            <FolderPlus className="h-3.5 w-3.5" />
            {t("policy.add")}
          </button>
          <button
            onClick={async () => {
              if (api.isDesktop) {
                const picked = await pickLocalDirectoryNative();
                if (picked) addRoot(picked);
              } else {
                setBrowseOpen(true);
              }
            }}
            className="inline-flex items-center gap-1.5 rounded-lg border border-zinc-700 px-3 py-1.5 text-xs text-zinc-200 hover:bg-zinc-800"
          >
            <FolderOpen className="h-3.5 w-3.5" />
            {t("policy.browse")}
          </button>
        </div>

        {browseOpen && browseQuery.data && (
          <div className="space-y-2 rounded-lg border border-zinc-700 bg-zinc-950 p-3">
            <div className="flex items-center justify-between text-xs">
              <span className="font-mono text-zinc-300">{browseQuery.data.path}</span>
              <div className="flex gap-2">
                {browseQuery.data.parent && (
                  <button
                    onClick={() => setBrowsePath(browseQuery.data!.parent!)}
                    className="rounded bg-zinc-800 px-2 py-0.5 text-zinc-300"
                  >
                    {t("policy.up")}
                  </button>
                )}
                <button
                  onClick={() => {
                    addRoot(browseQuery.data!.path);
                    setBrowseOpen(false);
                  }}
                  className="rounded bg-indigo-600 px-2 py-0.5 text-white"
                >
                  {t("policy.selectFolder")}
                </button>
                <button
                  onClick={() => setBrowseOpen(false)}
                  className="rounded bg-zinc-800 px-2 py-0.5 text-zinc-400"
                >
                  {t("policy.close")}
                </button>
              </div>
            </div>
            <div className="grid max-h-44 grid-cols-2 gap-1 overflow-y-auto">
              {browseQuery.data.directories.map((d) => (
                <button
                  key={d.path}
                  onClick={() => setBrowsePath(d.path)}
                  className="truncate rounded px-2 py-1 text-left text-xs text-zinc-300 hover:bg-zinc-800"
                >
                  📁 {d.name}
                </button>
              ))}
            </div>
          </div>
        )}
      </section>

      {/* 2. Command Policy */}
      <section className="space-y-4 rounded-xl border border-zinc-800 bg-zinc-900/50 p-5">
        <h2 className="text-sm font-semibold">{t("policy.section2Title")}</h2>
        <div className="grid gap-3 md:grid-cols-3">
          {(
            [
              ["strict_build", t("policy.strictBuildTitle"), t("policy.strictBuildDesc")],
              ["standard_dev", t("policy.standardDevTitle"), t("policy.standardDevDesc")],
              ["unrestricted", t("policy.unrestrictedTitle"), t("policy.unrestrictedDesc")],
            ] as [CommandPolicyMode, string, string][]
          ).map(([mode, title, desc]) => (
            <button
              key={mode}
              onClick={() =>
                setDraft({ ...draft, policy: { ...draft.policy, command_mode: mode } })
              }
              className={`rounded-lg border p-3 text-left transition ${
                draft.policy.command_mode === mode
                  ? "border-indigo-500 bg-indigo-500/10"
                  : "border-zinc-800 bg-zinc-950 hover:border-zinc-700"
              }`}
            >
              <div className="text-xs font-semibold text-zinc-100">{title}</div>
              <p className="mt-1 text-[11px] text-zinc-400">{desc}</p>
            </button>
          ))}
        </div>
      </section>

      {/* 3. Script Policy */}
      <section className="space-y-4 rounded-xl border border-zinc-800 bg-zinc-900/50 p-5">
        <div className="flex items-center justify-between">
          <div>
            <h2 className="text-sm font-semibold">{t("policy.section3Title")}</h2>
            <p className="text-xs text-zinc-400">{t("policy.section3Desc")}</p>
          </div>
          <input
            type="checkbox"
            checked={draft.policy.script_policy.enabled}
            onChange={(e) =>
              setDraft({
                ...draft,
                policy: {
                  ...draft.policy,
                  script_policy: { ...draft.policy.script_policy, enabled: e.target.checked },
                },
              })
            }
            className="h-4 w-4"
          />
        </div>

        <div className="flex flex-wrap items-center gap-3">
          {(
            [
              ["python", "Python (uv / python3)"],
              ["type_script", "TypeScript (bun / tsx)"],
              ["java_script", "JavaScript (bun / node)"],
            ] as [ScriptRuntime, string][]
          ).map(([rt, label]) => {
            const on = draft.policy.script_policy.allowed_runtimes.includes(rt);
            return (
              <button
                key={rt}
                onClick={() => toggleRuntime(rt)}
                className={`rounded-lg border px-3 py-1.5 text-xs ${
                  on
                    ? "border-indigo-500 bg-indigo-500/15 text-indigo-200"
                    : "border-zinc-800 bg-zinc-950 text-zinc-500"
                }`}
              >
                {label}
              </button>
            );
          })}
        </div>

        <div className="flex flex-wrap gap-6 text-xs text-zinc-300">
          <label className="flex items-center gap-2">
            <input
              type="checkbox"
              checked={draft.policy.script_policy.allow_local_api_callback}
              onChange={(e) =>
                setDraft({
                  ...draft,
                  policy: {
                    ...draft.policy,
                    script_policy: {
                      ...draft.policy.script_policy,
                      allow_local_api_callback: e.target.checked,
                    },
                  },
                })
              }
            />
            {t("policy.injectLocalApi")}
          </label>
          <label className="flex items-center gap-2">
            <input
              type="checkbox"
              checked={draft.policy.script_policy.allow_ephemeral_deps}
              onChange={(e) =>
                setDraft({
                  ...draft,
                  policy: {
                    ...draft.policy,
                    script_policy: {
                      ...draft.policy.script_policy,
                      allow_ephemeral_deps: e.target.checked,
                    },
                  },
                })
              }
            />
            {t("policy.allowEphemeralDeps")}
          </label>
        </div>
      </section>

      {/* 4. GUI Scope, Driver & Node Settings */}
      <section className="space-y-4 rounded-xl border border-zinc-800 bg-zinc-900/50 p-5">
        <h2 className="text-sm font-semibold">{t("policy.section4Title")}</h2>
        <div className="grid gap-4 md:grid-cols-2">
          <div>
            <label className="mb-1 block text-xs text-zinc-400">{t("policy.guiBoundary")}</label>
            <select
              value={draft.policy.gui_scope}
              onChange={(e) =>
                setDraft({
                  ...draft,
                  policy: { ...draft.policy, gui_scope: e.target.value as GuiScopeMode },
                })
              }
              className="w-full rounded-lg border border-zinc-700 bg-zinc-950 px-3 py-2 text-xs text-zinc-100"
            >
              <option value="managed_app_only">{t("policy.managedAppOnly")}</option>
              <option value="full_desktop">{t("policy.fullDesktop")}</option>
            </select>
          </div>
          <div>
            <label className="mb-1 block text-xs text-zinc-400">{t("policy.guiDriver")}</label>
            <input
              type="text"
              value={draft.cua_driver_path ?? ""}
              onChange={(e) =>
                setDraft({
                  ...draft,
                  gui_driver_mode: "cua_sidecar",
                  cua_driver_path: e.target.value.trim() ? e.target.value : null,
                })
              }
              placeholder={t("policy.cuaPathPlaceholder")}
              className="w-full rounded-lg border border-zinc-700 bg-zinc-950 px-3 py-2 font-mono text-xs text-zinc-100 placeholder:text-zinc-600"
            />
            <p className="mt-1 text-[11px] text-zinc-500">{t("policy.cuaOnlyHint")}</p>
          </div>
        </div>

        <div className="flex flex-wrap items-center justify-between gap-4 pt-2 text-xs text-zinc-300">
          <div className="flex flex-wrap gap-6">
            <label className="flex items-center gap-2">
              <input
                type="checkbox"
                checked={draft.keep_awake_on_session}
                onChange={(e) =>
                  setDraft({ ...draft, keep_awake_on_session: e.target.checked })
                }
              />
              {t("policy.keepAwake")}
            </label>
            <label className="flex items-center gap-2">
              <input
                type="checkbox"
                checked={draft.minimize_to_tray}
                onChange={(e) => setDraft({ ...draft, minimize_to_tray: e.target.checked })}
              />
              {t("policy.minimizeToTray")}
            </label>
          </div>
          <button
            onClick={async () => {
              const res = await api.rotateToken();
              onTokenRotated(res.auth_token);
            }}
            className="rounded-lg border border-zinc-700 px-3 py-1.5 text-xs text-zinc-300 hover:bg-zinc-800"
          >
            {t("policy.rotateToken")}
          </button>
        </div>
      </section>
    </div>
  );
}

function PeersView({ api }: { api: RcuaApi }) {
  const { t } = useTranslation();
  const [name, setName] = useState("");
  const [url, setUrl] = useState("");
  const [token, setToken] = useState("");
  const [probeMsg, setProbeMsg] = useState<string | null>(null);
  const qc = useQueryClient();

  const peersQuery = useQuery({
    queryKey: ["peers"],
    queryFn: () => api.getPeers(),
    refetchInterval: 5000,
  });

  const upsertMutation = useMutation({
    mutationFn: () =>
      api.upsertPeer({
        id: "",
        name: name.trim(),
        url: url.trim(),
        token: token.trim(),
        enabled: true,
      }),
    onSuccess: () => {
      setName("");
      setUrl("");
      setToken("");
      setProbeMsg(null);
      qc.invalidateQueries({ queryKey: ["peers"] });
    },
  });

  const deleteMutation = useMutation({
    mutationFn: (id: string) => api.deletePeer(id),
    onSuccess: () => qc.invalidateQueries({ queryKey: ["peers"] }),
  });

  const discovered = peersQuery.data?.discovered ?? [];
  const configured = peersQuery.data?.configured ?? [];

  return (
    <div className="mx-auto max-w-4xl space-y-6">
      <div>
        <h1 className="text-base font-semibold">{t("peers.title")}</h1>
        <p className="text-xs text-zinc-400">{t("peers.subtitle")}</p>
      </div>

      {/* mDNS Discovered */}
      <section className="space-y-3 rounded-xl border border-zinc-800 bg-zinc-900/50 p-5">
        <h2 className="text-sm font-semibold">{t("peers.discoveredTitle")}</h2>
        {discovered.length === 0 ? (
          <p className="text-xs text-zinc-500">{t("peers.noDiscovered")}</p>
        ) : (
          <div className="space-y-2">
            {discovered.map((d) => (
              <div
                key={d.instance_name}
                className="flex items-center justify-between gap-3 rounded-lg border border-zinc-800 bg-zinc-950 px-3 py-2.5 text-xs"
              >
                <div>
                  <span className="font-semibold text-zinc-100">{d.node_name}</span>{" "}
                  <span className="font-mono text-zinc-400">{d.url}</span>
                  {d.os && (
                    <span className="ml-2 rounded bg-zinc-800 px-1.5 py-0.5 text-[10px] text-zinc-300">
                      {d.os}/{d.arch}
                    </span>
                  )}
                </div>
                {d.configured_peer_id ? (
                  <span className="rounded bg-emerald-500/15 px-2 py-0.5 text-emerald-300">
                    {t("peers.paired")}
                  </span>
                ) : (
                  <button
                    onClick={() => {
                      setName(d.node_name);
                      setUrl(d.url);
                    }}
                    className="rounded-md bg-indigo-600 px-2.5 py-1 text-white hover:bg-indigo-500"
                  >
                    {t("peers.pairBtn")}
                  </button>
                )}
              </div>
            ))}
          </div>
        )}
      </section>

      {/* Add / Pair Form */}
      <section className="space-y-3 rounded-xl border border-zinc-800 bg-zinc-900/50 p-5">
        <h2 className="text-sm font-semibold">{t("peers.addTitle")}</h2>
        <div className="grid gap-3 md:grid-cols-3">
          <input
            value={name}
            onChange={(e) => setName(e.target.value)}
            placeholder={t("peers.namePlaceholder")}
            className="rounded-lg border border-zinc-700 bg-zinc-950 px-3 py-2 text-xs text-zinc-100 outline-none focus:border-indigo-500"
          />
          <input
            value={url}
            onChange={(e) => setUrl(e.target.value)}
            placeholder={t("peers.urlPlaceholder")}
            className="rounded-lg border border-zinc-700 bg-zinc-950 px-3 py-2 font-mono text-xs text-zinc-100 outline-none focus:border-indigo-500"
          />
          <input
            type="password"
            value={token}
            onChange={(e) => setToken(e.target.value)}
            placeholder={t("peers.tokenPlaceholder")}
            className="rounded-lg border border-zinc-700 bg-zinc-950 px-3 py-2 font-mono text-xs text-zinc-100 outline-none focus:border-indigo-500"
          />
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <button
            onClick={async () => {
              setProbeMsg(null);
              try {
                const info = await api.probePeer(url.trim(), token.trim());
                setProbeMsg(
                  t("peers.probeOk", { name: info.node_name, os: info.os, arch: info.arch })
                );
                if (!name.trim()) setName(info.node_name);
              } catch (err: any) {
                setProbeMsg(`Error: ${err.message}`);
              }
            }}
            disabled={!url.trim() || !token.trim()}
            className="rounded-lg border border-zinc-700 px-3 py-1.5 text-xs text-zinc-200 hover:bg-zinc-800 disabled:opacity-50"
          >
            {t("peers.probeBtn")}
          </button>
          <button
            onClick={() => upsertMutation.mutate()}
            disabled={!name.trim() || !url.trim() || !token.trim() || upsertMutation.isPending}
            className="rounded-lg bg-indigo-600 px-3 py-1.5 text-xs font-medium text-white hover:bg-indigo-500 disabled:opacity-50"
          >
            {t("peers.savePeerBtn")}
          </button>
          {probeMsg && <span className="text-xs text-indigo-300">{probeMsg}</span>}
        </div>
      </section>

      {/* Configured Peers */}
      <section className="space-y-3 rounded-xl border border-zinc-800 bg-zinc-900/50 p-5">
        <h2 className="text-sm font-semibold">{t("peers.configuredTitle")}</h2>
        {configured.length === 0 ? (
          <p className="text-xs text-zinc-500">{t("peers.noConfigured")}</p>
        ) : (
          <div className="space-y-2">
            {configured.map((p) => (
              <div
                key={p.id}
                className="flex items-center justify-between rounded-lg border border-zinc-800 bg-zinc-950 px-3 py-2.5 text-xs"
              >
                <div>
                  <span className="font-semibold text-zinc-100">{p.name}</span>{" "}
                  <span className="font-mono text-zinc-400">{p.url}</span>{" "}
                  <span className="font-mono text-[10px] text-zinc-500">({p.id})</span>
                </div>
                <button
                  onClick={() => deleteMutation.mutate(p.id)}
                  className="text-zinc-500 hover:text-rose-400"
                >
                  <Trash2 className="h-4 w-4" />
                </button>
              </div>
            ))}
          </div>
        )}
        <p className="rounded-lg border border-indigo-500/20 bg-indigo-500/5 p-3 text-xs text-indigo-200">
          {t("peers.routingHint")}
        </p>
      </section>
    </div>
  );
}

function MonitorView({ api }: { api: RcuaApi }) {
  const { t } = useTranslation();
  const [frame, setFrame] = useState<MonitorFrame | null>(null);
  const [wsConnected, setWsConnected] = useState(false);
  const [selectedLogs, setSelectedLogs] = useState<ProcessLogsResponse | null>(null);
  const [selectedCrash, setSelectedCrash] = useState<CrashSummaryResponse | null>(null);
  const qc = useQueryClient();

  const auditQuery = useQuery({
    queryKey: ["audit"],
    queryFn: () => api.getAudit(),
    refetchInterval: 2500,
  });

  const procQuery = useQuery({
    queryKey: ["processes"],
    queryFn: () => api.getProcesses(),
    refetchInterval: 2500,
  });

  useEffect(() => {
    const ws = new WebSocket(api.monitorWsUrl());
    ws.onopen = () => setWsConnected(true);
    ws.onclose = () => setWsConnected(false);
    ws.onmessage = (ev) => {
      try {
        const msg = JSON.parse(ev.data);
        if (msg.event === "frame") setFrame(msg);
        if (msg.event === "state_changed") {
          qc.invalidateQueries({ queryKey: ["node-info"] });
        }
      } catch {
        // ignore malformed frames
      }
    };
    return () => ws.close();
  }, [api, qc]);

  return (
    <div className="grid h-full gap-5 lg:grid-cols-3">
      <div className="flex flex-col rounded-xl border border-zinc-800 bg-zinc-900/50 p-4 lg:col-span-2">
        <div className="mb-3 flex items-center justify-between text-xs">
          <span className="font-semibold text-zinc-200">{t("monitor.livePreview")}</span>
          <div className="flex items-center gap-3">
            {frame?.highlight_point && (
              <span className="font-mono text-[11px] text-rose-300">
                {t("monitor.lastClick", {
                  x: frame.highlight_point[0],
                  y: frame.highlight_point[1],
                })}
              </span>
            )}
            <span className={wsConnected ? "text-emerald-400" : "text-zinc-500"}>
              ● {wsConnected ? t("monitor.streaming") : t("monitor.disconnected")}
            </span>
          </div>
        </div>
        <div className="relative flex flex-1 items-center justify-center overflow-hidden rounded-lg border border-zinc-800 bg-black">
          {frame ? (
            <img
              src={`data:${frame.mime};base64,${frame.data_b64}`}
              alt="Live remote desktop"
              className="max-h-full max-w-full object-contain"
            />
          ) : (
            <div className="p-8 text-center text-xs text-zinc-500">{t("monitor.waitingFrame")}</div>
          )}
        </div>

        <div className="mt-4">
          <h3 className="mb-2 text-xs font-semibold text-zinc-300">
            {t("monitor.managedProcesses")}
          </h3>
          <div className="space-y-1.5">
            {(procQuery.data?.processes ?? []).length === 0 ? (
              <p className="text-xs text-zinc-500">{t("monitor.noProcesses")}</p>
            ) : (
              procQuery.data!.processes.map((p) => (
                <div
                  key={p.proc_id}
                  className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-zinc-800 bg-zinc-950 px-3 py-2 text-xs"
                >
                  <div className="min-w-0">
                    <span className="font-mono text-indigo-300">{p.proc_id}</span>{" "}
                    <span className="text-zinc-200">{p.program}</span>{" "}
                    <span className="text-zinc-500">pid={p.pid}</span>
                    {p.cdp_port && (
                      <span className="ml-2 rounded bg-emerald-500/15 px-1.5 py-0.5 text-[10px] text-emerald-300">
                        CDP:{p.cdp_port}
                      </span>
                    )}
                  </div>
                  <div className="flex items-center gap-1.5">
                    <button
                      onClick={async () => setSelectedLogs(await api.getProcessLogs(p.proc_id))}
                      className="inline-flex items-center gap-1 rounded bg-zinc-800 px-2 py-0.5 text-zinc-300 hover:bg-zinc-700"
                    >
                      <FileText className="h-3 w-3" />
                      {t("monitor.viewLogs")}
                    </button>
                    <button
                      onClick={async () => setSelectedCrash(await api.getCrashSummary(p.proc_id))}
                      className="inline-flex items-center gap-1 rounded bg-amber-500/15 px-2 py-0.5 text-amber-300 hover:bg-amber-500/25"
                    >
                      <Flame className="h-3 w-3" />
                      {t("monitor.crashReport")}
                    </button>
                    {p.running ? (
                      <button
                        onClick={() => api.stopProcess(p.proc_id)}
                        className="rounded bg-rose-500/20 px-2 py-0.5 text-rose-300 hover:bg-rose-500/30"
                      >
                        {t("monitor.stop")}
                      </button>
                    ) : (
                      <span className="text-zinc-500">exit={p.exit_code}</span>
                    )}
                  </div>
                </div>
              ))
            )}
          </div>
        </div>
      </div>

      {/* Audit Timeline */}
      <div className="flex flex-col rounded-xl border border-zinc-800 bg-zinc-900/50 p-4">
        <div className="mb-3 flex items-center gap-2 text-xs font-semibold text-zinc-200">
          <Activity className="h-4 w-4 text-indigo-400" />
          {t("monitor.auditTitle")}
        </div>
        <div className="flex-1 space-y-2 overflow-y-auto pr-1">
          {(auditQuery.data?.events ?? []).map((ev) => (
            <div
              key={ev.id}
              className={`rounded-lg border p-2.5 text-xs ${
                ev.allowed
                  ? "border-zinc-800 bg-zinc-950/70"
                  : "border-rose-500/40 bg-rose-500/10"
              }`}
            >
              <div className="flex items-center justify-between gap-2">
                <span className="font-mono text-[10px] uppercase text-indigo-300">{ev.kind}</span>
                <span className="text-[10px] text-zinc-500">
                  {new Date(ev.timestamp).toLocaleTimeString()}
                </span>
              </div>
              <p className="mt-1 text-zinc-200">{ev.summary}</p>
              {ev.detail && (
                <p className="mt-0.5 truncate font-mono text-[10px] text-zinc-400">{ev.detail}</p>
              )}
            </div>
          ))}
        </div>
      </div>

      {/* Logs Modal */}
      {selectedLogs && (
        <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/70 p-6">
          <div className="flex max-h-[80vh] w-full max-w-3xl flex-col rounded-xl border border-zinc-700 bg-zinc-900 p-4">
            <div className="mb-3 flex items-center justify-between">
              <h3 className="text-sm font-semibold">
                {t("monitor.logsModalTitle", { id: selectedLogs.proc_id })}
              </h3>
              <button onClick={() => setSelectedLogs(null)} className="text-zinc-400 hover:text-white">
                <X className="h-4 w-4" />
              </button>
            </div>
            <pre className="flex-1 overflow-auto rounded-lg bg-black p-3 text-[11px] text-zinc-200">
              {selectedLogs.lines.length === 0
                ? t("monitor.noLogsYet")
                : selectedLogs.lines.map((l) => `[${l.stream}] ${l.text}`).join("\n")}
            </pre>
          </div>
        </div>
      )}

      {/* Crash Summary & Filmstrip Modal */}
      {selectedCrash && (
        <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/70 p-6">
          <div className="flex max-h-[85vh] w-full max-w-4xl flex-col gap-3 overflow-auto rounded-xl border border-zinc-700 bg-zinc-900 p-5">
            <div className="flex items-center justify-between">
              <h3 className="text-sm font-semibold">
                {t("monitor.crashModalTitle", { id: selectedCrash.proc_id })}
              </h3>
              <button onClick={() => setSelectedCrash(null)} className="text-zinc-400 hover:text-white">
                <X className="h-4 w-4" />
              </button>
            </div>
            <p className="text-xs text-zinc-400">
              exit={selectedCrash.exit_code ?? "running"} ·{" "}
              {t("monitor.framesCaptured", { count: selectedCrash.frames_captured })}
            </p>
            {selectedCrash.panic_summary && (
              <pre className="overflow-auto rounded-lg border border-rose-500/30 bg-rose-950/30 p-3 text-[11px] text-rose-200">
                {selectedCrash.panic_summary}
              </pre>
            )}
            {selectedCrash.flight_record_b64 && selectedCrash.flight_record_mime && (
              <img
                src={`data:${selectedCrash.flight_record_mime};base64,${selectedCrash.flight_record_b64}`}
                alt="Flight recorder contact sheet"
                className="w-full rounded-lg border border-zinc-800"
              />
            )}
          </div>
        </div>
      )}
    </div>
  );
}

function QuickTestView({ info, api }: { info: NodeInfo; api: RcuaApi }) {
  const { t } = useTranslation();
  const defaultCwd = info.allowed_roots?.[0]?.path ?? "~/rcua-workspaces";
  const [runtime, setRuntime] = useState<ScriptRuntime>("python");
  const [code, setCode] = useState(
    'import rcua_helper\ninfo = rcua_helper.node_info()\nprint("Connected to:", info["node_name"], info["os"])'
  );
  const [output, setOutput] = useState<string>("");
  const [running, setRunning] = useState(false);

  const [grid, setGrid] = useState(true);
  const [capturing, setCapturing] = useState(false);
  const [snapImg, setSnapImg] = useState<string | null>(null);

  const runNow = async () => {
    setRunning(true);
    setOutput("");
    try {
      const res = await api.runScript(runtime, code, defaultCwd);
      setOutput(
        `[${res.runtime_used}] exit=${res.exit_code} (${res.duration_ms}ms)\n--- stdout ---\n${res.stdout}\n--- stderr ---\n${res.stderr}`
      );
    } catch (err: any) {
      setOutput(`Error: ${err.message}`);
    } finally {
      setRunning(false);
    }
  };

  const captureNow = async () => {
    setCapturing(true);
    try {
      const obs = await api.observeOnce(grid);
      if (obs.screenshot_mime && obs.screenshot_b64) {
        setSnapImg(`data:${obs.screenshot_mime};base64,${obs.screenshot_b64}`);
      }
    } finally {
      setCapturing(false);
    }
  };

  return (
    <div className="mx-auto max-w-4xl space-y-6">
      <section className="space-y-4 rounded-xl border border-zinc-800 bg-zinc-900/50 p-5">
        <div>
          <h1 className="text-base font-semibold">{t("sandbox.scriptTitle")}</h1>
          <p className="text-xs text-zinc-400">
            {t("sandbox.scriptDesc")} <code className="text-zinc-200">{defaultCwd}</code>.
          </p>
        </div>
        <div className="flex items-center gap-3">
          <select
            value={runtime}
            onChange={(e) => setRuntime(e.target.value as ScriptRuntime)}
            className="rounded-lg border border-zinc-700 bg-zinc-950 px-3 py-1.5 text-xs text-zinc-100"
          >
            <option value="python">Python</option>
            <option value="type_script">TypeScript</option>
            <option value="java_script">JavaScript</option>
          </select>
          <button
            onClick={runNow}
            disabled={running}
            className="rounded-lg bg-indigo-600 px-4 py-1.5 text-xs font-medium text-white hover:bg-indigo-500 disabled:opacity-60"
          >
            {running ? t("sandbox.running") : t("sandbox.runScript")}
          </button>
        </div>
        <textarea
          value={code}
          onChange={(e) => setCode(e.target.value)}
          rows={6}
          className="w-full rounded-xl border border-zinc-800 bg-zinc-950 p-3 font-mono text-xs text-zinc-100 outline-none focus:border-indigo-500"
        />
        {output && (
          <pre className="overflow-x-auto rounded-xl border border-zinc-800 bg-black p-4 text-xs text-emerald-300">
            {output}
          </pre>
        )}
      </section>

      <section className="space-y-4 rounded-xl border border-zinc-800 bg-zinc-900/50 p-5">
        <div>
          <h2 className="text-sm font-semibold">{t("sandbox.captureTitle")}</h2>
          <p className="text-xs text-zinc-400">{t("sandbox.captureDesc")}</p>
        </div>
        <div className="flex flex-wrap items-center gap-4">
          <label className="flex items-center gap-2 text-xs text-zinc-300">
            <input type="checkbox" checked={grid} onChange={(e) => setGrid(e.target.checked)} />
            {t("sandbox.coordGrid")}
          </label>
          <button
            onClick={captureNow}
            disabled={capturing}
            className="inline-flex items-center gap-1.5 rounded-lg bg-zinc-800 px-3 py-1.5 text-xs font-medium text-zinc-100 hover:bg-zinc-700 disabled:opacity-60"
          >
            <Camera className="h-3.5 w-3.5" />
            {capturing ? t("sandbox.capturing") : t("sandbox.captureNow")}
          </button>
        </div>
        {snapImg && (
          <img
            src={snapImg}
            alt="Observed screen"
            className="w-full rounded-lg border border-zinc-800"
          />
        )}
      </section>
    </div>
  );
}
