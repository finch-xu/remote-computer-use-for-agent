import { useEffect, useRef, useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { useTranslation } from 'react-i18next';
import {
  Activity,
  ArrowUp,
  ChevronDown,
  ChevronUp,
  CircleStop,
  FileText,
  Flame,
  MonitorPlay,
  RefreshCw,
  Terminal,
  Pause,
  Play,
  Maximize,
  Eraser,
} from 'lucide-react';
import type { RcuaApi } from '../api';
import type { MonitorFrame, RequestEntry, RequestPage } from '../types';
import { Dialog, ErrorText } from '../components/ui';
import { previewPrefs } from './Preferences';
import { RequestDetail } from './Requests';
import './monitor.css';

function Preview({ api }: { api: RcuaApi }) {
  const { t } = useTranslation();
  const client = useQueryClient();
  const prefs = previewPrefs();
  const [mode, setMode] = useState('follow');
  const [fixed, setFixed] = useState('');
  const [paused, pause] = useState(false);
  const [hidden, setHidden] = useState(document.hidden);
  const [rate, setRate] = useState({ fps: 0, kib: 0 });
  useEffect(() => {
    const update = () => setHidden(document.hidden);
    document.addEventListener('visibilitychange', update);
    return () => document.removeEventListener('visibilitychange', update);
  }, []);
  const [frame, setFrame] = useState<MonitorFrame>();
  const [status, setStatus] = useState('waiting');
  const [large, expand] = useState(false);
  const [pid = '', windowId = ''] = fixed.split(':');
  const windows = useQuery({
    queryKey: ['windows'],
    queryFn: () => api.windows(),
    enabled: mode === 'fixed',
  });
  useEffect(() => {
    if (hidden) {
      setFrame(undefined);
      return;
    }
    let frames = 0,
      size = 0;
    const meter = window.setInterval(() => {
      setRate({ fps: frames / 5, kib: size / 5120 });
      frames = size = 0;
    }, 5000);
    let socket: WebSocket;
    let retry: number;
    let stopped = false;
    const query = new URLSearchParams({
      mode: paused ? 'off' : mode,
      pid: pid || '0',
      window: windowId,
      size: prefs.size,
      interval: prefs.interval,
    });
    function connect() {
      socket = new WebSocket(api.monitorWsUrl() + '&' + query);
      socket.onopen = () => {
        if (stopped) return;
        setStatus('waiting');
        client.invalidateQueries({ queryKey: ['requests', 'recent'] });
      };
      socket.onclose = () => {
        if (stopped) return;
        setStatus('disconnected');
        setFrame(undefined);
        retry = window.setTimeout(connect, 2500);
      };
      socket.onmessage = (event) => {
        if (stopped) return;
        try {
          const msg = JSON.parse(event.data);
          if (msg.event === 'frame') {
            frames++;
            size += new TextEncoder().encode(event.data).length;
            setFrame(msg);
          }
          if (msg.event === 'preview_status') {
            setFrame(undefined);
            setStatus(msg.status);
          }
          if (msg.event === 'state_changed') {
            setFrame(undefined);
            setStatus(msg.control_state === 'running' ? 'waiting' : 'paused');
            client.invalidateQueries({ queryKey: ['node-info'] });
          }
          if (msg.event === 'request') {
            client.setQueriesData<RequestPage>(
              { queryKey: ['requests', 'recent'] },
              (old) =>
                old && {
                  ...old,
                  items: [msg.item, ...old.items.filter((r) => r.id !== msg.item.id)].slice(0, 200),
                }
            );
          }
        } catch {
          return;
        }
      };
    }
    connect();
    return () => {
      stopped = true;
      clearInterval(meter);
      clearTimeout(retry);
      socket.close();
    };
  }, [api, client, hidden, mode, paused, pid, windowId, prefs.interval, prefs.size]);
  useEffect(() => {
    if (!large) return;
    const escape = (e: KeyboardEvent) => {
      if (e.key === 'Escape') expand(false);
    };
    window.addEventListener('keydown', escape);
    return () => window.removeEventListener('keydown', escape);
  }, [large]);
  const win = frame?.window;
  const point = frame?.highlight_point;
  return (
    <section className={'panel preview' + (large ? ' expanded' : '')}>
      <div className="panel-head">
        <h2>
          <MonitorPlay />
          {t('monitor.livePreview')}
        </h2>
        <div className="actions">
          <select
            aria-label={t('monitor.livePreview')}
            value={mode}
            onChange={(e) => {
              setMode(e.target.value);
              setFrame(undefined);
              pause(false);
            }}
          >
            {['follow', 'fixed', 'desktop'].map((m) => (
              <option key={m} value={m}>
                {t('preview.' + m)}
              </option>
            ))}
          </select>
          <button
            className="btn icon"
            title={t(paused ? 'preview.resume' : 'preview.freeze')}
            onClick={() => pause(!paused)}
          >
            {paused ? <Play /> : <Pause />}
          </button>
          <button className="btn icon" title={t('preview.expand')} onClick={() => expand(!large)}>
            <Maximize />
          </button>
        </div>
      </div>
      {mode === 'fixed' && (
        <div className="audit-filters">
          <select
            value={fixed}
            onChange={(e) => {
              setFixed(e.target.value);
              setFrame(undefined);
              pause(false);
            }}
          >
            <option value="">{t('preview.choose')}</option>
            {windows.data?.windows.map((w) => (
              <option key={w.pid + ':' + w.window_id} value={w.pid + ':' + w.window_id}>
                {w.app_name} · {w.title} · {w.pid}
              </option>
            ))}
          </select>
          <button className="btn icon" title={t('logs.refresh')} onClick={() => windows.refetch()}>
            <RefreshCw />
          </button>
          <ErrorText error={windows.error} />
        </div>
      )}
      <div className="screen">
        {frame ? (
          <svg viewBox={`0 0 ${frame.width} ${frame.height}`} aria-label={t('monitor.livePreview')}>
            <image
              width={frame.width}
              height={frame.height}
              href={`data:${frame.mime};base64,${frame.data_b64}`}
            />
            {prefs.highlight && point && win && (
              <circle
                cx={(point[0] * frame.width) / win.bounds.width}
                cy={(point[1] * frame.height) / win.bounds.height}
                r="13"
                stroke="white"
                strokeWidth="2"
                fill="#ff493599"
              />
            )}
          </svg>
        ) : (
          t('preview.' + (mode === 'fixed' && !fixed ? 'choose' : status))
        )}
      </div>
      <footer>
        <span className="truncate">
          {paused
            ? t('preview.frozen')
            : win
            ? `${win.app_name} · ${win.title} · PID ${win.pid}`
            : t('preview.' + mode)}
        </span>
        {frame && (
          <span className="shrink-0">
            {frame.width}×{frame.height} · JPEG {((frame.data_b64.length * 0.75) / 1024).toFixed(1)} KiB ·{' '}
            {rate.fps.toFixed(1)} FPS · {rate.kib.toFixed(1)} KiB/s
          </span>
        )}
      </footer>
    </section>
  );
}

function Processes({ api }: { api: RcuaApi }) {
  const { t } = useTranslation();
  const [collapsed, setCollapsed] = useState(false);
  const [detail, setDetail] = useState<{ id: string; crash: boolean } | null>(null);
  const processes = useQuery({
    queryKey: ['processes'],
    queryFn: () => api.getProcesses(),
    refetchInterval: 2500,
  });
  const stop = useMutation({
    mutationFn: (id: string) => api.stopProcess(id),
    onSuccess: () => processes.refetch(),
  });
  const logs = useQuery({
    queryKey: ['logs', detail?.id],
    queryFn: () => api.getProcessLogs(detail!.id),
    enabled: detail?.crash === false,
  });
  const crash = useQuery({
    queryKey: ['crash', detail?.id],
    queryFn: () => api.getCrashSummary(detail!.id),
    enabled: detail?.crash === true,
  });
  const report = crash.data;
  const items = processes.data?.processes ?? [];
  return (
    <section className="panel processes">
      <button className="panel-head" aria-expanded={!collapsed} onClick={() => setCollapsed(!collapsed)}>
        <span className="section-title">
          <Terminal />
          {t('monitor.managedProcesses')} <small>{items.length}</small>
        </span>
        {collapsed ? <ChevronUp /> : <ChevronDown />}
      </button>
      {!collapsed && (
        <div className="process-list">
          <ErrorText error={processes.error || stop.error} />
          {!items.length && !processes.error && (
            <p className="empty">{t(processes.isPending ? 'common.loading' : 'monitor.noProcesses')}</p>
          )}
          {items.map((item) => (
            <div className="row" key={item.proc_id}>
              <div className="grow min-w-0" title={`${item.program} · ${item.proc_id}`}>
                <div className="truncate font-medium">{item.program}</div>
                <div className="muted truncate font-mono text-xs">
                  PID {item.pid} {item.cdp_port && `· CDP ${item.cdp_port}`} · {item.proc_id}
                </div>
              </div>
              <button
                className="btn icon ghost"
                title={t('monitor.viewLogs')}
                onClick={() => setDetail({ id: item.proc_id, crash: false })}
              >
                <FileText />
              </button>
              <button
                className="btn icon ghost"
                title={t('monitor.crashReport')}
                onClick={() => setDetail({ id: item.proc_id, crash: true })}
              >
                <Flame />
              </button>
              {item.running ? (
                <button
                  className="btn icon ghost danger"
                  title={t('monitor.stop')}
                  disabled={stop.isPending}
                  onClick={() => stop.mutate(item.proc_id)}
                >
                  <CircleStop />
                </button>
              ) : (
                <code>exit {item.exit_code ?? '–'}</code>
              )}
            </div>
          ))}
        </div>
      )}
      {detail && (
        <Dialog
          wide
          title={t(detail.crash ? 'monitor.crashModalTitle' : 'monitor.logsModalTitle', { id: detail.id })}
          close={() => setDetail(null)}
        >
          {(detail.crash ? crash : logs).isPending && t('common.loading')}
          <ErrorText error={detail.crash ? crash.error : logs.error} />
          {detail.crash && report && (
            <>
              <p>
                exit: {report.exit_code ?? '—'} ·{' '}
                {t('monitor.framesCaptured', { count: report.frames_captured })}
              </p>
              {report.panic_summary && <pre className="console danger">{report.panic_summary}</pre>}
              {report.recent_stderr?.length > 0 && (
                <pre className="console">{report.recent_stderr.join('\n')}</pre>
              )}
              {report.flight_record_b64 && (
                <img
                  alt={t('monitor.crashReport')}
                  src={`data:${report.flight_record_mime};base64,${report.flight_record_b64}`}
                />
              )}
            </>
          )}
          {!detail.crash && logs.data && (
            <pre className="console">
              {logs.data.lines.map((line) => `[${line.stream}] ${line.text}`).join('\n') ||
                t('monitor.noLogsYet')}
            </pre>
          )}
        </Dialog>
      )}
    </section>
  );
}

function Timeline({ api, openLogs }: { api: RcuaApi; openLogs: () => void }) {
  const { t } = useTranslation();
  const list = useRef<HTMLDivElement>(null);
  const [history, setHistory] = useState<RequestEntry[] | null>(null);
  const [paused, pause] = useState(false);
  const [selected, select] = useState<RequestEntry>();
  const [failed, onlyFailed] = useState(false);
  const [cleared, clear] = useState(0);
  const [now, tick] = useState(Date.now);
  useEffect(() => {
    const id = setInterval(() => tick(Date.now()), 1000);
    return () => clearInterval(id);
  }, []);
  const minutes = Number(previewPrefs().minutes);
  const span = minutes * 60000;
  const query = useQuery({
    queryKey: ['requests', 'recent', minutes],
    queryFn: () => api.requests({ since: String(Date.now() - span), limit: '200' }),
    refetchInterval: 30000,
  });
  const events = query.data?.items ?? [];
  const matches = (r: RequestEntry) =>
    r.timestamp >= now - span && r.timestamp > cleared && (!failed || r.status !== 'ok');
  const visible = (history ?? events).filter(matches);
  const pending = history
    ? events.filter((r) => matches(r) && !history.some((old) => old.id === r.id)).length
    : 0;
  const latest = () => {
    list.current!.scrollTop = 0;
    setHistory(null);
    pause(false);
  };
  return (
    <section className="panel timeline">
      <div className="panel-head">
        <h2>
          <Activity />
          {t('preview.activity')}
        </h2>
        <small>{t('preview.recent', { minutes })}</small>
      </div>
      <div className="audit-filters">
        <button className={'btn grow ' + (failed ? 'primary' : '')} onClick={() => onlyFailed(!failed)}>
          {t('preview.failures')}
        </button>
        <button
          className="btn icon"
          title={t(paused ? 'preview.resume' : 'preview.freeze')}
          onClick={() => {
            if (paused) latest();
            else {
              pause(true);
              setHistory(history ?? events);
            }
          }}
        >
          {paused ? <Play /> : <Pause />}
        </button>
        <button
          className="btn icon"
          title={t('preview.clear')}
          onClick={() => {
            clear(Date.now());
            latest();
          }}
        >
          <Eraser />
        </button>
      </div>
      <ErrorText error={query.error} />
      <div className="audit-body">
        {!!pending && (
          <button className="btn primary new-events" onClick={latest}>
            <ArrowUp />
            {t('monitor.new', { count: pending })}
          </button>
        )}
        <div
          className="audit-list"
          ref={list}
          onScroll={(e) => {
            if (paused) return;
            if (e.currentTarget.scrollTop <= 1) setHistory(null);
            else if (!history) setHistory(events);
          }}
        >
          {!visible.length && (
            <p className="empty">{t(query.isPending ? 'common.loading' : 'monitor.empty')}</p>
          )}
          {visible.map((r) => (
            <article key={r.id} className={r.status === 'ok' ? '' : 'rejected'}>
              <button className="w-full text-left" onClick={() => select(r)}>
                <div className="audit-meta">
                  <strong>{r.operation}</strong>
                  <time>{new Date(r.timestamp).toLocaleTimeString()}</time>
                </div>
                <small>
                  {t('logs.' + r.status)} · {r.duration} ms · {r.client_name || r.origin || r.source} ·{' '}
                  {r.target || r.source}
                </small>
              </button>
            </article>
          ))}
        </div>
      </div>
      <button className="btn ghost" onClick={openLogs}>
        {t('preview.all')} →
      </button>
      {selected && <RequestDetail entry={selected} close={() => select(undefined)} />}
    </section>
  );
}

export default function Monitor({ api, openLogs }: { api: RcuaApi; openLogs: () => void }) {
  return (
    <div className="monitor-grid">
      <div className="monitor-left">
        <Preview api={api} />
        <Processes api={api} />
      </div>
      <Timeline api={api} openLogs={openLogs} />
    </div>
  );
}
