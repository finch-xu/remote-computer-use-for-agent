import { lazy, Suspense, useEffect, useMemo, useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { useTranslation } from 'react-i18next';
import { listen } from "@tauri-apps/api/event";
import { Settings, ScrollText, AppWindow, ChevronDown, CodeXml, Languages, LayoutDashboard, LogOut, Monitor, Moon, Network, OctagonAlert, PanelLeft, Pause, Play, Radio, ShieldCheck, Sun, TriangleAlert } from 'lucide-react';
import { bootstrapConnection, clearWebToken, type ConnectionContext, RcuaApi, saveWebToken, syncNativeTrayLocale } from './api';
import { LANGUAGE_STORAGE_KEY, normalizeLanguage } from './i18n';
import { useAppUpdate } from './hooks/useAppUpdate';
import { useTheme, type Appearance } from './hooks/useTheme';
import { ErrorText } from './components/ui';
import Dashboard from './pages/Dashboard';
import MonitorPage from './pages/Monitor';
import Policy from './pages/Policy';
import Peers from './pages/Peers';

import Requests from './pages/Requests';
import Preferences from './pages/Preferences';
const QuickTest = lazy(() => import('./pages/QuickTest'));
const navigation = { dashboard: LayoutDashboard, peers: Network, monitor: Radio, logs: ScrollText, sandbox: CodeXml, policy: ShieldCheck, settings: Settings };
type Tab = keyof typeof navigation;
const themes = { system: Monitor, light: Sun, dark: Moon };

function Brand() {
  return <div className="brand"><span aria-hidden="true" />rcua</div>;
}

export default function App() {
  const { t, i18n } = useTranslation();
  const { mode, setMode } = useTheme();
  const ThemeIcon = themes[mode];
  const client = useQueryClient();
  const [connection, setConnection] = useState<ConnectionContext | null>(null);
  const [token, setToken] = useState('');
  const [tab, setTab] = useState<Tab>('dashboard');
  const [driverFocus, setDriverFocus] = useState(false);
  const [compact, setCompact] = useState(() => localStorage.rcua_compact === 'true');
  const [bootstrapError, setBootstrapError] = useState<unknown>();
  useEffect(() => {
    bootstrapConnection().then(boot => {
      setConnection(boot);
      if (boot.initialLanguage && !localStorage.getItem(LANGUAGE_STORAGE_KEY)) {
        i18n.changeLanguage(normalizeLanguage(boot.initialLanguage));
      }
    }).catch(setBootstrapError);
  }, [i18n]);
  const [trayRevision,refreshTray]=useState(0);
  useEffect(()=>{
    if(!connection?.isDesktop)return;
    const handlers=[listen<Tab>('navigate',e=>setTab(e.payload)),listen('startup-changed',()=>{
      refreshTray(n=>n+1);
      client.invalidateQueries({queryKey:['desktop']});
    })];
    return ()=>{handlers.forEach(handler=>handler.then(stop=>stop()))};
  },[connection,client]);
  const api = useMemo(() => connection && new RcuaApi(connection), [connection]);
  const updates = useAppUpdate(!!api?.isDesktop);
  const node = useQuery({
    queryKey: ['node-info', api?.token], queryFn: () => api!.getNodeInfo(),
    enabled: !!api?.token, retry: false, refetchInterval: 4000,
  });
  const info = node.data;
  const today = useQuery({
    queryKey: ['requests', 'today', api?.token],
    queryFn: async () => (await api!.requests({ since: String(new Date().setHours(0,0,0,0)), limit: '1' })).stats.total,
    enabled: !!info && !!api?.isDesktop, refetchInterval: 60000,
  });
  useEffect(() => {
    document.documentElement.lang = i18n.language;
    document.title = t('app.title');
    syncNativeTrayLocale({
      monitor:t('nav.monitor'), logs:t('nav.logs'),settings:t('nav.settings'),startup:t('prefs.autostart'),
      status: info ? t('status.'+info.control_state) + (today.data == null ? '' : ' · '+t('tray.today',{count:today.data})) : t('app.connecting'),
      window_title: t('tray.windowTitle'), tooltip: t('tray.tooltip'), open_window: t('tray.openWindow'),
      pause_resume: t('tray.pauseResume'), kill_switch: t('tray.killSwitch'), quit: t('tray.quit'),
    });
  }, [i18n.language, t, info?.control_state, today.data, trayRevision]);


  const config = useQuery({
    queryKey: ['config', api?.token], queryFn: () => api!.getConfig(), enabled: !!info, retry: false,
  });
  const control = useMutation({
    mutationFn: async (action: 'pause' | 'resume' | 'kill') => {
      if (action === 'kill') await api!.killSwitch();
      else await api![action]();
    },
    onSuccess: () => {
      for (const name of ['node-info', 'audit', 'processes']) client.invalidateQueries({ queryKey: [name] });
    },
  });
  const language = useMutation({
    mutationFn: async (next: string) => {
      localStorage.setItem(LANGUAGE_STORAGE_KEY, next);
      await i18n.changeLanguage(next);
      if (config.data && config.data.language !== next && api) {
        const updated = await api.saveConfig({ ...config.data, language: next });
        client.setQueryData(['config', api.token], updated);
      }
    },
  });
  const preferences = <div className="preferences">
    <label title={t('app.theme')}><ThemeIcon /><span>{t(`theme.${mode}`)}</span><ChevronDown />
      <select aria-label={t('app.theme')} value={mode} onChange={event => setMode(event.target.value as Appearance)}>
        {Object.keys(themes).map(value => <option key={value} value={value}>{t(`theme.${value}`)}</option>)}
      </select>
    </label>
    <label title={t('app.language')}><Languages /><span>{i18n.language === 'en' ? 'English' : '简体中文'}</span><ChevronDown />
      <select aria-label={t('app.language')} value={i18n.language} disabled={language.isPending} onChange={event => language.mutate(event.target.value)}>
        <option value="zh-CN">简体中文</option><option value="en">English</option>
      </select>
    </label>
  </div>;
  if (!connection || !api) return <div className="centered"><Brand />{bootstrapError ? <><ErrorText error={bootstrapError} /><button className="btn" onClick={() => location.reload()}>{t('common.retry')}</button></> : t('app.connecting')}</div>;

  function authenticate(next: string) {
    if (!connection) return;
    client.clear();
    if (!connection.isDesktop) {
      if (next) saveWebToken(next);
      else clearWebToken();
    }
    setToken('');
    setTab('dashboard');
    setConnection({ ...connection, token: next });
  }
  const invalid = node.error?.message === 'UNAUTHORIZED';
  if (!api.isDesktop && (!api.token || invalid)) return <div className="centered">
    <form className="panel login" onSubmit={event => { event.preventDefault(); authenticate(token.trim()); }}>
      <Brand />
      <div><h1>{t('auth.title')}</h1><p className="muted">{t('auth.subtitle')}</p></div>
      <label className="field">{t('auth.tokenLabel')}<input type="password" value={token} placeholder="rcua_…" onChange={event => setToken(event.target.value)} /></label>
      {invalid && <p className="error" role="alert">{t('auth.invalid')}</p>}
      <button className="btn primary" disabled={!token.trim()}>{t('auth.connect')}</button>
      {preferences}
    </form>
  </div>;

  const state = info?.control_state;
  const loading = <p className="empty">{t('common.loading')}</p>;
  return <div className={`shell ${compact ? 'compact' : ''}`}>
    <aside>
      <div className="brand-row"><Brand /><button className="btn ghost icon" title={t('app.collapse')} aria-pressed={compact} onClick={() => {
        localStorage.rcua_compact = String(!compact);
        setCompact(!compact);
      }}><PanelLeft /></button></div>
      <nav>{(Object.keys(navigation) as Tab[]).map(name => {
        const Icon = navigation[name];
        const label = t(`nav.${name}`);
        const available = name === 'settings' && updates.check.data;
        const title = available ? label + ' · ' + t('updates.available', { version: available.version }) : label;
        return <div key={name}>
          {(name === 'dashboard' || name === 'policy') && <h3>{t(name === 'dashboard' ? 'app.workspace' : 'app.manage')}</h3>}
          <button aria-label={title} title={title} aria-current={tab === name ? 'page' : undefined} onClick={() => { setTab(name); setDriverFocus(false); }}>
            <Icon /><span>{label}</span>{available && <i className="update-dot" />}
          </button>
        </div>;
      })}</nav>
      {preferences}
      <div className="identity" title={info?.node_name}>
        <AppWindow /><div className="min-w-0 grow"><div className="truncate font-semibold">{info?.node_name ?? 'rcua'}</div>
          <small>{t(api.isDesktop ? 'app.desktopBadge' : 'app.webBadge')} {info && `· v${info.version}`}</small>
        </div>
        {!api.isDesktop && <button className="btn ghost icon" title={t('app.signOut')} onClick={() => authenticate('')}><LogOut /></button>}
      </div>
    </aside>
    <div className="workspace">
      <header className="control-bar">
        <span className={`status ${node.isError ? 'danger' : state === 'running' ? 'ok' : state === 'killed' ? 'danger' : 'warn'}`}>
          {node.isError ? t('monitor.disconnected') : state ? t(`status.${state}`) : t('app.connecting')}
        </span>
        <div className="host-address muted truncate">{info && <>{info.os} / {info.arch} <code>{info.lan_addresses[0] ?? '127.0.0.1'}:{info.listen_port}</code></>}</div>
        {state && <button className="btn" disabled={control.isPending} onClick={() => control.mutate(state === 'running' ? 'pause' : 'resume')}>
          {state === 'running' ? <Pause /> : <Play />}{t(state === 'running' ? 'status.pauseAgent' : 'status.resume')}
        </button>}
        <button className="btn stop" onClick={() => control.mutate('kill')}><OctagonAlert />{t('status.killSwitch')}</button>
      </header>
      {config.data?.policy.command_mode === 'unrestricted' && <div className="warning"><TriangleAlert />{t('status.unrestrictedWarning')}</div>}
      <ErrorText error={control.error || language.error} />
      {node.isError && <div className="warning">{t('app.connectionError')}<button className="btn" onClick={() => node.refetch()}>{t('common.retry')}</button></div>}
      <main key={tab} className={tab === 'monitor' ? 'monitor-view' : ''}>
        {!info ? (!node.isError && loading) : <Suspense fallback={loading}>
          {tab === 'dashboard' && <Dashboard info={info} api={api} configure={() => { setDriverFocus(true); setTab('policy'); }} />}
          {tab === 'monitor' && <MonitorPage api={api} openLogs={()=>setTab('logs')} />}
          {tab === 'logs' && <Requests api={api} />}
          {tab === 'settings' && <Preferences updates={updates} api={api} refresh={()=>refreshTray(n=>n+1)} />}
          {tab === 'peers' && <Peers api={api} />}
          {tab === 'policy' && (config.data ? <Policy api={api} config={config.data} onTokenRotated={authenticate} driverFocus={driverFocus} /> : config.error ? <ErrorText error={config.error} /> : loading)}
          {tab === 'sandbox' && <QuickTest api={api} info={info} />}
        </Suspense>}
      </main>
    </div>
  </div>;
}
