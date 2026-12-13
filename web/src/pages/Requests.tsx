import { useState, useEffect } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { useTranslation } from 'react-i18next';
import { ChevronLeft, ChevronRight, Download, RefreshCw, Trash2 } from 'lucide-react';
import { Dialog, ErrorText } from '../components/ui';
import type { RcuaApi } from '../api';
import type { RequestEntry } from '../types';

export function bytes(n?: number) {
  if (n == null) return '—';
  const i = Math.min(4, Math.floor(Math.log2(Math.max(1, n)) / 10));
  return (n / 1024 ** i).toFixed(i ? 1 : 0) + ' ' + ['B', 'KiB', 'MiB', 'GiB', 'TiB'][i];
}

function csvCell(value: unknown) {
  const text = value == null ? '' : typeof value === 'object' ? JSON.stringify(value) : String(value);
  return '"' + (/^\s*[=+@-]/.test(text) ? "'" : '') + text.replaceAll('"', '""') + '"';
}

export function RequestDetail({ entry: r, close }: { entry: RequestEntry; close: () => void }) {
  const { t } = useTranslation();
  const img = r.gui?.image_info;
  const [copied, setCopied] = useState(false);
  return (
    <Dialog title={t('logs.detail')} close={close}>
      <h2>
        {r.operation}{' '}
        <span className={'status ' + (r.status === 'ok' ? 'ok' : 'danger')}>{t('logs.' + r.status)}</span>
      </h2>
      <code>{r.id}</code>
      <button
        className="btn"
        onClick={async () => {
          await navigator.clipboard.writeText(r.id);
          setCopied(true);
        }}
      >
        {copied ? '✓ ' : ''}
        {t('logs.copy')}
      </button>
      <p>
        {new Date(r.timestamp).toLocaleString()} · {r.duration} ms
      </p>
      <p>
        {r.source} · {r.origin} · {r.target || '—'}
      </p>
      <dl className="request-info">
        {r.credential && (
          <>
            <dt>{t('perf.key')}</dt>
            <dd>{r.credential}</dd>
          </>
        )}
        <dt>{t('logs.client')}</dt>
        <dd>
          {[r.client_name, r.client_version, r.client_id].filter(Boolean).join(' · ') || '—'}
        </dd>
        <dt>{t('logs.node')}</dt>
        <dd>{[r.via, r.node, r.peer].filter(Boolean).join(' → ') || '—'}</dd>
        <dt>Trace ID</dt>
        <dd>{r.trace_id || '—'}</dd>
        <dt>HTTP</dt>
        <dd>{r.http_status || '—'}</dd>
        <dt>{t('logs.received')}</dt>
        <dd>{bytes(r.request_bytes)}</dd>
        <dt>{t('logs.sent')}</dt>
        <dd>{bytes(r.response_bytes)}</dd>
        {r.image_bytes != null && (
          <>
            <dt>{t('logs.image')}</dt>
            <dd>{bytes(r.image_bytes)}</dd>
            <dt>Base64</dt>
            <dd>
              {bytes(r.image_base64_bytes)}{' '}
              {r.response_bytes
                ? ' · ' + ((100 * (r.image_base64_bytes || 0)) / r.response_bytes).toFixed(1) + '%'
                : ''}
            </dd>
          </>
        )}
        {r.gui && (
          <>
            <dt>{t('logs.captures')}</dt>
            <dd>{r.gui.capture_count}</dd>
          </>
        )}
        {img && (
          <>
            <dt>{t('perf.profile')}</dt>
            <dd>
              {t('perf.' + img.profile)} · {img.format.toUpperCase()} {img.quality ? 'Q' + img.quality : ''}
            </dd>
            <dt>{t('logs.dimensions')}</dt>
            <dd>
              {img.original_width ? img.original_width + '×' + img.original_height + ' → ' : ''}
              {img.width}×{img.height} px
            </dd>
            <dt>{t('logs.region')}</dt>
            <dd>{img.region.join(', ')}</dd>
          </>
        )}
      </dl>
      {r.gui && Object.keys(r.gui.timings).length > 0 && (
        <section>
          <h3>{t('logs.timings')}</h3>
          {Object.entries({
            ...r.gui.timings,
            other: Math.max(0, r.duration - Object.values(r.gui.timings).reduce((a, b) => a + b, 0)),
          }).map(([k, v]) => (
            <div className="phase" key={k}>
              <span>{t('phase.' + k)}</span>
              <progress max={Math.max(1, r.duration)} value={v} />
              <span>{v} ms</span>
            </div>
          ))}
        </section>
      )}
      {r.reason && <code className="danger">{r.reason}</code>}
      {r.actions.length > 0 && (
        <ol>
          {r.actions.map((a, i) => (
            <li key={i}>
              {i + 1}. {a}
            </li>
          ))}
        </ol>
      )}
      <small className="muted">{t('logs.privacy')}</small>
    </Dialog>
  );
}

export function ClearLogs({ api }: { api: RcuaApi }) {
  const { t } = useTranslation();
  const client = useQueryClient();
  const clear = useMutation({
    mutationFn: () => api.clearRequests(),
    onSuccess: () => client.invalidateQueries({ queryKey: ['requests'] }),
  });
  return (
    <>
      <button
        className="btn"
        disabled={clear.isPending}
        onClick={() => {
          if (confirm(t('logs.confirm'))) clear.mutate();
        }}
      >
        <Trash2 />
        {t('logs.clear')}
      </button>
      <ErrorText error={clear.error} />
    </>
  );
}

async function download(api: RcuaApi, filter: Record<string, string>, format: string) {
  const csv = format === 'csv';
  const chunks: string[] = [];
  const until = filter.until;
  for (let i = 0; ; i++) {
    const { items } = await api.requests({ ...filter, until, page: String(i), limit: '500' });
    for (const r of items) {
      if (csv && !chunks.length) chunks.push('\uFEFF' + Object.keys(r).join(',') + '\r\n');
      chunks.push(csv ? Object.values(r).map(csvCell).join(',') + '\r\n' : JSON.stringify(r) + '\n');
    }
    if (items.length < 500) break;
  }
  const url = URL.createObjectURL(new Blob(chunks, { type: csv ? 'text/csv' : 'application/x-ndjson' }));
  const link = document.createElement('a');
  link.href = url;
  link.download = 'rcua-' + until + '.' + format;
  link.click();
  setTimeout(() => URL.revokeObjectURL(url), 60000);
}

export default function Requests({ api }: { api: RcuaApi }) {
  const { t } = useTranslation();
  const [selected, select] = useState<RequestEntry>();
  const [format, setFormat] = useState('jsonl');
  const [filter, setFilter] = useState({
    q: '',
    client: '',
    origin: '',
    node: '',
    tool: '',
    kind: '',
    sort: '',
    source: '',
    status: '',
    hours: '24',
  });
  const [page, setPage] = useState(0);
  const [now, refresh] = useState(Date.now);
  const change = (key: string, value: string) => {
    setFilter({ ...filter, [key]: value });
    setPage(0);
    refresh(Date.now());
  };
  const { hours, ...fields } = filter;
  const params = {
    ...fields,
    since: hours === '0' ? '0' : String(now - Number(hours) * 3600000),
    until: String(now),
  };
  const query = useQuery({
    queryKey: ['requests', params, page],
    queryFn: () => api.requests({ ...params, page: String(page) }),
  });
  const stats = query.data?.stats;
  useEffect(() => {
    if (stats && page > 0 && page * 50 >= stats.total) setPage(0);
  }, [stats, page]);
  const save = useMutation({ mutationFn: () => download(api, params, format) });
  return (
    <div className="page">
      <div className="page-heading">
        <h1>{t('nav.logs')}</h1>
        <div className="actions">
          <select aria-label={t('logs.export')} value={format} onChange={(e) => setFormat(e.target.value)}>
            <option value="jsonl">JSONL</option>
            <option value="csv">CSV</option>
          </select>
          <button className="btn" disabled={!stats?.total || save.isPending} onClick={() => save.mutate()}>
            <Download />
            {t('logs.export')}
          </button>
          <ClearLogs api={api} />
        </div>
      </div>
      <div className="request-stats">
        {['total', 'success', 'avg', 'p95', 'received', 'sent'].map((key, i) => (
          <div className="panel" key={key}>
            <small className="muted">{t('logs.' + key)}</small>
            <h1>
              {stats
                ? [
                    stats.total,
                    stats.total ? ((stats.success * 100) / stats.total).toFixed(1) + '%' : '—',
                    stats.avg == null ? '—' : Math.round(stats.avg) + ' ms',
                    stats.p95 == null ? '—' : stats.p95 + ' ms',
                    bytes(stats.received),
                    bytes(stats.sent),
                  ][i]
                : '—'}
            </h1>
          </div>
        ))}
      </div>
      <section className="panel">
        <div className="panel-head actions">
          <input
            className="grow min-w-0"
            type="search"
            placeholder={t('logs.search')}
            value={filter.q}
            onChange={(e) => change('q', e.target.value)}
          />
          {Object.entries({
            hours: ['1', '24', '168', '720', '0'],
            source: ['', 'REST', 'MCP', 'Peer', 'Desktop'],
            status: ['', 'ok', 'blocked', 'failed'],
            kind: ['', 'images', 'noImages', 'slow', 'large'],
            sort: ['', 'duration', 'received', 'sent'],
          }).map(([key, values]) => (
            <select
              key={key}
              aria-label={t('logs.' + key)}
              value={filter[key as keyof typeof filter]}
              onChange={(e) => change(key, e.target.value)}
            >
              {values.map((v) => (
                <option key={v} value={v}>
                  {key === 'source' && v ? v : t('logs.' + (v || key))}
                </option>
              ))}
            </select>
          ))}
          <button
            className="btn icon"
            title={t('logs.refresh')}
            onClick={() => {
              refresh(Date.now());
              setPage(0);
            }}
          >
            <RefreshCw />
          </button>
        </div>
        <details className="log-filters">
          <summary>{t('logs.filters')}</summary>
          <div className="actions">
            {(['client', 'origin', 'node', 'tool'] as const).map((k) => (
              <input
                key={k}
                type="search"
                aria-label={t('logs.' + k)}
                placeholder={t('logs.' + k)}
                value={filter[k]}
                onChange={(e) => change(k, e.target.value)}
              />
            ))}
          </div>
        </details>
        <ErrorText error={query.error || save.error} />
        <div className="overflow-x-auto">
          <table className="request-table">
            <thead>
              <tr>
                {['time', 'client', 'operation', 'target', 'duration', 'received', 'sent', 'result'].map(
                  (k) => (
                    <th key={k}>{t('logs.' + k)}</th>
                  )
                )}
              </tr>
            </thead>
            <tbody>
              {query.data?.items.map((r) => (
                <tr key={r.id} onClick={() => select(r)}>
                  <td>
                    {new Date(r.timestamp).toLocaleTimeString()}
                    <small>{new Date(r.timestamp).toLocaleDateString()}</small>
                  </td>
                  <td>
                    {r.credential || r.client_name || r.source}
                    <small>{r.origin || '—'}</small>
                  </td>
                  <td>
                    <button onClick={() => select(r)}>{r.operation}</button>
                    <small>
                      {r.source} · {r.peer || r.node || '—'}
                    </small>
                  </td>

                  <td>{r.target || '—'}</td>
                  <td>{r.duration} ms</td>
                  <td>{bytes(r.request_bytes)}</td>
                  <td>
                    {bytes(r.response_bytes)}
                    {r.image_bytes != null && (
                      <small>
                        {t('logs.image')} {bytes(r.image_bytes)}
                      </small>
                    )}
                  </td>
                  <td>
                    <span
                      className={
                        'status ' + (r.status === 'ok' ? 'ok' : r.status === 'blocked' ? 'warn' : 'danger')
                      }
                    >
                      {t('logs.' + r.status)}
                    </span>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
        {!query.data?.items.length && (
          <p className="empty">{t(query.isPending ? 'common.loading' : 'monitor.empty')}</p>
        )}
        <div className="panel-head">
          <small className="muted">{t('logs.privacy')}</small>
          <div className="actions">
            <button className="btn icon" disabled={!page} onClick={() => setPage(page - 1)}>
              <ChevronLeft />
            </button>
            {page + 1} / {Math.max(1, Math.ceil((stats?.total || 0) / 50))}
            <button
              className="btn icon"
              disabled={(page + 1) * 50 >= (stats?.total || 0)}
              onClick={() => setPage(page + 1)}
            >
              <ChevronRight />
            </button>
          </div>
        </div>
      </section>
      {selected && <RequestDetail entry={selected} close={() => select(undefined)} />}
    </div>
  );
}
