import { useEffect, useRef, useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { useTranslation } from 'react-i18next';
import { Activity, ArrowUp, ChevronDown, ChevronUp, CircleStop, FileText, Flame, MonitorPlay, RefreshCw, Terminal } from 'lucide-react';
import type { RcuaApi } from '../api';
import type { AuditEvent, MonitorFrame } from '../types';
import { Dialog, ErrorText } from '../components/ui';
import './monitor.css';

function Preview({ api }: { api: RcuaApi }) {
  const { t } = useTranslation();
  const client = useQueryClient();
  const [frame, setFrame] = useState<MonitorFrame | null>(null);
  const [status, setStatus] = useState<'connecting' | 'waitingFrame' | 'disconnected'>('connecting');
  const [attempt, setAttempt] = useState(0);
  useEffect(() => {
    const socket = new WebSocket(api.monitorWsUrl());
    socket.onopen = () => setStatus('waitingFrame');
    socket.onclose = () => { setStatus('disconnected'); setFrame(null); };
    socket.onmessage = event => {
      try {
        const message = JSON.parse(event.data);
        if (message.event === 'frame') setFrame(message);
        if (message.event === 'state_changed') client.invalidateQueries({ queryKey: ['node-info'] });
      } catch { return; }
    };
    return () => {
      socket.onmessage = socket.onopen = socket.onclose = null;
      socket.close();
    };
  }, [api, client, attempt]);
  const statusText = t(status === 'connecting' ? 'app.connecting' : `monitor.${status}`);
  return <section className="panel preview">
    <div className="panel-head">
      <h2><MonitorPlay />{t('monitor.livePreview')}</h2>
      {frame ? <span className="status ok">{t('monitor.streaming')}</span> :
        status === 'disconnected' && <span className="status warn">{statusText}</span>}
    </div>
    <div className="screen">
      {frame ? <img alt={t('monitor.livePreview')} src={`data:${frame.mime};base64,${frame.data_b64}`} /> :
        status !== 'disconnected' ? statusText : <button className="btn" onClick={() => {
          setStatus('connecting');
          setAttempt(value => value + 1);
        }}><RefreshCw />{t('common.retry')}</button>}
    </div>
    <footer><span>{frame ? `${frame.width} × ${frame.height}` : '—'}</span>
      {frame?.highlight_point && <span>{t('monitor.lastClick', { x: frame.highlight_point[0], y: frame.highlight_point[1] })}</span>}
    </footer>
  </section>;
}

function Processes({ api }: { api: RcuaApi }) {
  const { t } = useTranslation();
  const [collapsed, setCollapsed] = useState(false);
  const [detail, setDetail] = useState<{ id: string; crash: boolean } | null>(null);
  const processes = useQuery({ queryKey: ['processes'], queryFn: () => api.getProcesses(), refetchInterval: 2500 });
  const stop = useMutation({ mutationFn: (id: string) => api.stopProcess(id), onSuccess: () => processes.refetch() });
  const logs = useQuery({ queryKey: ['logs', detail?.id], queryFn: () => api.getProcessLogs(detail!.id), enabled: detail?.crash === false });
  const crash = useQuery({ queryKey: ['crash', detail?.id], queryFn: () => api.getCrashSummary(detail!.id), enabled: detail?.crash === true });
  const report = crash.data;
  const items = processes.data?.processes ?? [];
  return <section className="panel processes">
    <button className="panel-head" aria-expanded={!collapsed} onClick={() => setCollapsed(!collapsed)}>
      <span className="section-title"><Terminal />{t('monitor.managedProcesses')} <small>{items.length}</small></span>
      {collapsed ? <ChevronUp /> : <ChevronDown />}
    </button>
    {!collapsed && <div className="process-list">
      <ErrorText error={processes.error || stop.error} />
      {!items.length && !processes.error && <p className="empty">{t(processes.isPending ? 'common.loading' : 'monitor.noProcesses')}</p>}
      {items.map(item => <div className="row" key={item.proc_id}>
        <div className="grow min-w-0" title={`${item.program} · ${item.proc_id}`}>
          <div className="truncate font-medium">{item.program}</div>
          <div className="muted truncate font-mono text-xs">PID {item.pid} {item.cdp_port && `· CDP ${item.cdp_port}`} · {item.proc_id}</div>
        </div>
        <button className="btn icon ghost" title={t('monitor.viewLogs')} onClick={() => setDetail({ id: item.proc_id, crash: false })}><FileText /></button>
        <button className="btn icon ghost" title={t('monitor.crashReport')} onClick={() => setDetail({ id: item.proc_id, crash: true })}><Flame /></button>
        {item.running ? <button className="btn icon ghost danger" title={t('monitor.stop')} disabled={stop.isPending} onClick={() => stop.mutate(item.proc_id)}><CircleStop /></button> : <code>exit {item.exit_code ?? '–'}</code>}
      </div>)}
    </div>}
    {detail && <Dialog wide title={t(detail.crash ? 'monitor.crashModalTitle' : 'monitor.logsModalTitle', { id: detail.id })} close={() => setDetail(null)}>
      {(detail.crash ? crash : logs).isPending && t('common.loading')}
      <ErrorText error={detail.crash ? crash.error : logs.error} />
      {detail.crash && report && <>
        <p>exit: {report.exit_code ?? '—'} · {t('monitor.framesCaptured', { count: report.frames_captured })}</p>
        {report.panic_summary && <pre className="console danger">{report.panic_summary}</pre>}
        {report.recent_stderr?.length > 0 && <pre className="console">{report.recent_stderr.join('\n')}</pre>}
        {report.flight_record_b64 && <img alt={t('monitor.crashReport')} src={`data:${report.flight_record_mime};base64,${report.flight_record_b64}`} />}
      </>}
      {!detail.crash && logs.data && <pre className="console">{logs.data.lines.map(line => `[${line.stream}] ${line.text}`).join('\n') || t('monitor.noLogsYet')}</pre>}
    </Dialog>}
  </section>;
}

function Timeline({ api }: { api: RcuaApi }) {
  const { t } = useTranslation();
  const list = useRef<HTMLDivElement>(null);
  const [history, setHistory] = useState<AuditEvent[] | null>(null);
  const [kind, setKind] = useState('');
  const [decision, setDecision] = useState('all');
  const audit = useQuery({ queryKey: ['audit'], queryFn: () => api.getAudit(), refetchInterval: 2500 });
  const events = audit.data?.events ?? [];
  const matches = (event: AuditEvent) => (!kind || event.kind === kind) &&
    (decision === 'all' || event.allowed === (decision === 'allowed'));
  const visible = (history ?? events).filter(matches);
  const firstKnown = history ? events.findIndex(event => event.id === history[0]?.id) : 0;
  const pending = events.slice(0, firstKnown < 0 ? events.length : firstKnown).filter(matches).length;
  const latest = () => {
    list.current!.scrollTop = 0;
    setHistory(null);
  };
  return <section className="panel timeline">
    <div className="panel-head"><h2><Activity />{t('monitor.auditTitle')}</h2><small>{visible.length}</small></div>
    <div className="audit-filters">
      <select aria-label={t('monitor.kinds')} value={kind} onChange={event => { setKind(event.target.value); latest(); }}>
        <option value="">{t('monitor.kinds')}</option>
        {[...new Set([...events.map(event => event.kind), kind])].filter(Boolean).sort().map(value => <option key={value}>{value}</option>)}
      </select>
      <select aria-label={t('monitor.decisions')} value={decision} onChange={event => { setDecision(event.target.value); latest(); }}>
        {['all', 'allowed', 'denied'].map(value => <option key={value} value={value}>{t(`monitor.${value}`)}</option>)}
      </select>
    </div>
    <ErrorText error={audit.error} />
    <div className="audit-body">
      {pending > 0 && <button className="btn primary new-events" onClick={latest}><ArrowUp />{t('monitor.new', { count: pending })}</button>}
      <div className="audit-list" ref={list} onScroll={event => {
        if (event.currentTarget.scrollTop <= 1) setHistory(null);
        else if (!history) setHistory(events);
      }}>
        {!visible.length && <p className="empty">{t(audit.isPending ? 'common.loading' : 'monitor.empty')}</p>}
        {visible.map(event => <article key={event.id} className={event.allowed ? '' : 'rejected'}>
          <div className="audit-meta"><strong>{event.kind}</strong><time>{new Date(event.timestamp).toLocaleTimeString()}</time></div>
          {!event.allowed && <span className="danger">{t('monitor.denied')} · </span>}{event.summary}
          {event.detail && <details><summary>{t('monitor.detail')}</summary><pre>{event.detail}</pre></details>}
        </article>)}
      </div>
    </div>
  </section>;
}

export default function Monitor({ api }: { api: RcuaApi }) {
  return <div className="monitor-grid">
    <div className="monitor-left"><Preview api={api} /><Processes api={api} /></div>
    <Timeline api={api} />
  </div>;
}
