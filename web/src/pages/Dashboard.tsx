import { useState } from 'react';
import { useMutation, useQueryClient } from '@tanstack/react-query';
import { useTranslation } from 'react-i18next';
import { Check, CircleCheck, CircleHelp, CircleAlert, Copy, Cpu, Eye, EyeOff, Info, Monitor, Plug, RefreshCw, ShieldCheck, Stethoscope } from 'lucide-react';
import type { RcuaApi } from '../api';
import type { NodeInfo } from '../types';
import { Dialog, ErrorText } from '../components/ui';
import { useCopy } from '../hooks/useCopy';

type Props = { info: NodeInfo; api: RcuaApi; configure: () => void };

function Environment({ info, api, configure }: Props) {
  const { t } = useTranslation();
  const client = useQueryClient();
  const report = info.permissions;
  const platform = report.platform || info.os;
  const available = report.cua_driver_available;
  const recheck = useMutation({ mutationFn: () => client.invalidateQueries({ queryKey: ['node-info'] }) });
  const doctor = useMutation({ mutationFn: () => api.runDoctor() });
  const grant = useMutation({ mutationFn: (id: string) => api.grantPermission(id), onSuccess: () => recheck.mutate() });
  return <section className="panel">
    <div className="panel-head">
      <h2><ShieldCheck />{t('dashboard.permissionTitle')}</h2>
      <div className="actions">
        <button className="btn ghost" disabled={doctor.isPending} onClick={() => doctor.mutate()}><Stethoscope />{t('dashboard.runDoctor')}</button>
        <button className="btn" disabled={recheck.isPending} onClick={() => recheck.mutate()}><RefreshCw className={recheck.isPending ? 'animate-spin' : ''} />{t('dashboard.recheck')}</button>
      </div>
    </div>
    <div className="line">
      {available ? <CircleCheck className="ok" /> : <CircleAlert className="warn" />}
      <div className="grow">{t('app.driver')} <small className="ml-2">{available ? report.cua_driver_version || info.active_gui_driver : t('dashboard.cuaMissing')}</small></div>
      {available ? <span className="ok">{t('dashboard.detected')}</span> : <button className="btn" onClick={configure}>{t('dashboard.configure')}</button>}
    </div>
    <div className="line">
      {report.agent_browser_available ? <CircleCheck className="ok" /> : <Info className="muted" />}
      <div className="grow">
        {t('dashboard.webDriver')}
        <small className="ml-2">
          {report.agent_browser_available
            ? [report.agent_browser_version || info.active_web_driver, report.web_browser_name].filter(Boolean).join(' · ')
            : t('dashboard.webMissing')}
        </small>
      </div>
      {report.agent_browser_available
        ? <span className="ok">{t('dashboard.detected')}</span>
        : <button className="btn ghost" onClick={configure}>{t('dashboard.configure')}</button>}
    </div>
    {platform === 'windows' && <div className="line">
      <Info className="muted" /><div className="grow">{t('dashboard.interactive_session')}<small className="block">{t('dashboard.sessionHint')}</small></div>
      <span className="muted shrink-0">{t('dashboard.not_required')}</span>
    </div>}
    {report.items.map(item => {
      const macGrant = platform === 'macos' && ['accessibility', 'screen_recording'].includes(item.id);
      const linuxSession = platform === 'linux' && item.id === 'display_session';
      if (!macGrant && !linuxSession) return null;
      const ready = item.state === 'granted' || item.state === 'not_required';
      const unknown = item.state === 'unknown';
      const Icon = ready ? CircleCheck : unknown ? CircleHelp : CircleAlert;
      const session = linuxSession && item.name.match(/\(([^)]+)\)/)?.[1];
      return <div key={item.id} className="line" title={t('dashboard.source', { source: item.source })}>
        <Icon className={ready ? 'ok' : unknown ? 'muted' : 'warn'} />
        <div className="grow">{t(`dashboard.${item.id}`)} {session && session !== 'unknown' && <small>{session}</small>}
          {!ready && <small className="block">{t(linuxSession ? 'dashboard.linuxHint' : unknown ? 'dashboard.unknownHint' : 'dashboard.macHint')}</small>}
        </div>
        <span className={ready ? 'ok' : unknown ? 'muted' : 'warn'}>{t(`dashboard.${linuxSession && ready ? 'detected' : item.state}`)}</span>
        {macGrant && !ready && !unknown && <button className="btn primary" disabled={grant.isPending} onClick={() => grant.mutate(item.id)}>{t('dashboard.grant')}</button>}
      </div>;
    })}
    <ErrorText error={grant.error || doctor.error} />
    {grant.data && <p role="status" className="console">{grant.data.message}</p>}
    {doctor.data && <Dialog wide title={t('dashboard.runDoctor')} close={doctor.reset}><pre className="console">{doctor.data.output}</pre></Dialog>}
  </section>;
}

function McpConfig({ api, name, url }: { api: RcuaApi; name: string; url: string }) {
  const { t } = useTranslation();
  const [proxy, setProxy] = useState(false);
  const [reveal, setReveal] = useState(false);
  const snippet = (token: string) => JSON.stringify({ mcpServers: { [name]: proxy ? {
    command: 'rcua', args: ['mcp-proxy', '--url', url, '--token', token],
  } : { type: 'http', url: `${url}/mcp`, headers: { Authorization: `Bearer ${token}` } } } }, null, 2);
  const copy = useCopy(() => snippet(api.token));
  const label = t(reveal ? 'dashboard.hide' : 'dashboard.show');
  return <section className="panel">
    <div className="panel-head"><h2><Plug />{t('dashboard.mcpTitle')}</h2>
      <div className="actions">
        <div className="segmented">{[false, true].map(value => <button key={String(value)} aria-pressed={proxy === value} onClick={() => { setProxy(value); copy.reset(); }}>
          {t(value ? 'dashboard.mcpProxyTab' : 'dashboard.mcpHttpTab')}
        </button>)}</div>
        <button className="btn icon ghost" title={label} aria-label={label} onClick={() => setReveal(!reveal)}>{reveal ? <EyeOff /> : <Eye />}</button>
        <button className="btn primary" onClick={() => copy.mutate()}>{copy.isSuccess ? <Check /> : <Copy />}{t(copy.isSuccess ? 'dashboard.copied' : 'dashboard.copyJson')}</button>
      </div>
    </div>
    <pre className="snippet">{snippet(reveal ? api.token : '••••••••••••').split(/("(?:[^"\\]|\\.)*")/g).map((part, index, pieces) =>
      index % 2 ? <span key={index} className={pieces[index + 1]?.startsWith(':') ? 'key' : 'value'}>{part}</span> : part
    )}</pre>
    <p className="muted px-5 py-3 text-xs" role="status">{t(copy.isError ? 'dashboard.copyFailed' : 'dashboard.mcpSubtitle')}</p>
  </section>;
}

export default function Dashboard(props: Props) {
  const { t } = useTranslation();
  const { info, api } = props;
  const url = `http://${info.lan_addresses[0] ?? '127.0.0.1'}:${info.listen_port}`;
  const tools = new Map([...info.toolchains, ...info.script_runtimes].map(tool => [tool.path, tool]));
  return <div className="page">
    <div className="page-heading"><div><h1 className="break-all">{info.node_name}</h1><p>{t(api.isDesktop ? 'app.desktopBadge' : 'app.webBadge')} · {info.os} · {info.arch} · v{info.version}</p></div>
      <code className="muted">{url}</code>
    </div>
    <Environment {...props} />
    <McpConfig api={api} name={info.node_name} url={url} />
    <div className="grid gap-4 md:grid-cols-2">
      <section className="panel">
        <div className="panel-head"><h2><Monitor />{t('dashboard.displaysTitle')}</h2></div>
        {!info.displays.length && <p className="empty">{t('dashboard.noDisplays')}</p>}
        {info.displays.map(display => <div className="line" key={display.id}>
          <div>{display.name} {display.is_primary && <small>{t('dashboard.primary')}</small>}
            <code className="block muted text-xs">{display.width} × {display.height} · {Math.round(display.scale_factor * 100)}%</code>
          </div>
        </div>)}
      </section>
      <section className="panel">
        <div className="panel-head"><h2><Cpu />{t('dashboard.toolchainsTitle')}</h2></div>
        <div className="line flex-wrap">{[...tools.values()].map(tool =>
          <code className="tool" key={tool.path} title={`${tool.path} ${tool.version ?? ''}`}>{tool.name}</code>)}
          {!tools.size && <small>{t('dashboard.none')}</small>}
        </div>
      </section>
    </div>
  </div>;
}
