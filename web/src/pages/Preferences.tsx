import { invoke } from '@tauri-apps/api/core';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { useTranslation } from 'react-i18next';
import { useState } from 'react';
import { ErrorText, Switch } from '../components/ui';
import type { useAppUpdate } from '../hooks/useAppUpdate';
import type { RcuaApi } from '../api';
import type { PerformanceSettings, RequestPage } from '../types';
import { ClearLogs } from './Requests';

interface Desktop {
  autostart: boolean;
  accept: boolean;
  hidden: boolean;
  tray: boolean;
}
export function previewPrefs() {
  return {
    interval: localStorage.rcua_interval || '1000',
    size: localStorage.rcua_size || '960',
    minutes: localStorage.rcua_minutes || '15',
    highlight: localStorage.rcua_highlight !== 'false',
  };
}

export default function Preferences({
  api,
  refresh,
  updates,
}: {
  api: RcuaApi;
  refresh: () => void;
  updates: ReturnType<typeof useAppUpdate>;
}) {
  const { t } = useTranslation();
  const client = useQueryClient();
  const { check, install, releases } = updates;
  const available = check.data;
  const [preview, setPreview] = useState(previewPrefs);
  const desktop = useQuery({
    queryKey: ['desktop'],
    enabled: api.isDesktop,
    queryFn: () => invoke<Desktop>('desktop_preferences', { next: null }),
  });
  const save = useMutation({
    mutationFn: (next: Desktop) => invoke<Desktop>('desktop_preferences', { next }),
    onSuccess: (data) => {
      client.setQueryData(['desktop'], data);
      refresh();
    },
  });
  const storage = useQuery({
    queryKey: ['requests', 'storage'],
    queryFn: () => api.requests({ limit: '1' }),
  });
  const limits = storage.data?.limits;
  const update = useMutation({
    mutationFn: (next: RequestPage['limits']) => api.setLimits(next),
    onSuccess: () => client.invalidateQueries({ queryKey: ['requests'] }),
  });
  return (
    <div className="page settings">
      <h1>{t('nav.settings')}</h1>
      {api.isDesktop && (
        <section className="panel">
          <h2 className="panel-head">{t('prefs.desktop')}</h2>
          <ErrorText error={desktop.error || save.error} />
          <fieldset disabled={save.isPending}>
            {desktop.data &&
              (['autostart', 'hidden', 'accept', 'tray'] as const).map((key) => (
                <Switch
                  key={key}
                  label={t('prefs.' + key)}
                  checked={desktop.data[key]}
                  change={(value) => save.mutate({ ...desktop.data!, [key]: value })}
                />
              ))}
          </fieldset>
          <p className="line muted">{t('prefs.safety')}</p>
        </section>
      )}
      {api.isDesktop && (
        <section className="panel">
          <h2 className="panel-head">{t('updates.title')}</h2>
          <div className="line row">
            <span role="status">
              {install.isPending
                ? t('updates.installing')
                : check.isFetching
                ? t('updates.checking')
                : check.isError
                ? t('updates.failed')
                : available
                ? t('updates.available', { version: available.version })
                : t('updates.current')}
            </span>
            <div className="actions">
              <button className="btn ghost" onClick={() => releases.mutate()}>
                GitHub Releases ↗
              </button>
              <button
                className="btn"
                disabled={check.isFetching || install.isPending}
                onClick={() => {
                  install.reset();
                  releases.reset();
                  void check.refetch();
                }}
              >
                {t('updates.check')}
              </button>
              {available?.installable && !check.isError && (
                <button
                  className="btn primary"
                  disabled={check.isFetching || install.isPending}
                  onClick={() => install.mutate(available.version)}
                >
                  {t('updates.install')}
                </button>
              )}
            </div>
          </div>
          <ErrorText error={install.error || releases.error || check.error} />
        </section>
      )}
      <PerformancePanel api={api} />
      <ClientKeys api={api} />
      <section className="panel">
        <h2 className="panel-head">{t('nav.monitor')}</h2>
        {Object.entries({
          interval: [500, 1000, 2000, 5000],
          size: [640, 960, 1280, 1600],
          minutes: [5, 15, 30, 60],
        }).map(([k, values]) => (
          <label className="line row" key={k}>
            {t('prefs.' + k)}
            <select
              value={String(preview[k as keyof typeof preview])}
              onChange={(e) => {
                localStorage.setItem('rcua_' + k, e.target.value);
                setPreview(previewPrefs());
              }}
            >
              {values.map((v) => (
                <option key={v} value={v}>
                  {k === 'interval' ? v / 1000 + ' s' : k === 'size' ? v + ' px' : v + ' min'}
                </option>
              ))}
            </select>
          </label>
        ))}
        <Switch
          label={t('prefs.highlight')}
          checked={preview.highlight}
          change={(v) => {
            localStorage.rcua_highlight = String(v);
            setPreview(previewPrefs());
          }}
        />
      </section>
      <section className="panel">
        <h2 className="panel-head">{t('prefs.storage')}</h2>
        <ErrorText error={storage.error || update.error} />
        {limits &&
          (['days', 'mb'] as const).map((k) => (
            <label className="line row" key={k}>
              {t('prefs.' + k)}
              <select
                disabled={update.isPending}
                value={limits[k]}
                onChange={(e) => {
                  const value = Number(e.target.value);
                  if (value >= limits[k] || confirm(t('prefs.reduce')))
                    update.mutate({ ...limits, [k]: value });
                }}
              >
                {[
                  ...new Set([
                    ...(k === 'days' ? [1, 7, 15, 30, 90, 180, 365] : [10, 50, 100, 200, 500, 1024]),
                    limits[k],
                  ]),
                ].map((v) => (
                  <option key={v}>{v}</option>
                ))}
              </select>
            </label>
          ))}
        {storage.data && (
          <div className="line row">
            <span>
              {t('prefs.usage')} · {(storage.data.bytes / 1048576).toFixed(2)} MB
            </span>
            <ClearLogs api={api} />
          </div>
        )}
      </section>
    </div>
  );
}

function PerformancePanel({ api }: { api: RcuaApi }) {
  const { t } = useTranslation();
  const client = useQueryClient();
  const config = useQuery({ queryKey: ['config', api.token], queryFn: () => api.getConfig() });
  const [draft, edit] = useState<PerformanceSettings>();
  const cfg = draft || config.data?.performance;
  const save = useMutation({
    mutationFn: async (performance: PerformanceSettings) =>
      api.saveConfig({ ...(await api.getConfig()), performance }),
    onSuccess: (data) => {
      client.setQueryData(['config', api.token], data);
      client.invalidateQueries({ queryKey: ['requests'] });
      edit(undefined);
    },
  });
  if (!cfg) return <ErrorText error={config.error} />;
  const fields = {
    max_dimension: [320, 4096],
    target_kib: [16, 8192],
    quality: [40, 95],
    min_quality: [40, cfg.quality],
    preview_quality: [40, 95],
    slow_ms: [1, 600000],
    large_kib: [1, 1048576],
  } as const;
  return (
    <form
      className="panel"
      onSubmit={(e) => {
        e.preventDefault();
        save.mutate(cfg);
      }}
    >
      <h2 className="panel-head">
        {t('perf.title')}
        <button className="btn primary" disabled={!draft || save.isPending}>
          {t('perf.save')}
        </button>
      </h2>
      <ErrorText error={save.error} />
      <fieldset disabled={save.isPending}>
        <label className="line row">
          {t('perf.profile')}
          <select
            value={cfg.profile}
            onChange={(e) => edit({ ...cfg, profile: e.target.value as PerformanceSettings['profile'] })}
          >
            {['auto', 'economy', 'hd', 'original'].map((k) => (
              <option key={k} value={k} disabled={!cfg.allow_hd && ['hd', 'original'].includes(k)}>
                {t('perf.' + k)}
              </option>
            ))}
          </select>
        </label>
        <p className="line muted">{t('perf.hint')}</p>
        {(Object.keys(fields) as (keyof typeof fields)[]).map((k) => (
          <label className="line row" key={k}>
            {t('perf.' + k)}
            <input
              className="w-28"
              type="number"
              required
              min={fields[k][0]}
              max={fields[k][1]}
              value={cfg[k] || ''}
              onChange={(e) => edit({ ...cfg, [k]: Number(e.target.value) })}
            />
          </label>
        ))}
        {(
          [
            'allow_hd',
            'adaptive_preview',
            'skip_duplicates',
            'log_client',
            'log_bytes',
            'log_timings',
          ] as const
        ).map((k) => (
          <Switch
            key={k}
            label={t('perf.' + k)}
            checked={cfg[k]}
            change={(value) =>
              edit({
                ...cfg,
                [k]: value,
                profile:
                  k === 'allow_hd' && !value && ['hd', 'original'].includes(cfg.profile)
                    ? 'auto'
                    : cfg.profile,
              })
            }
          />
        ))}
      </fieldset>
    </form>
  );
}

function ClientKeys({ api }: { api: RcuaApi }) {
  const { t } = useTranslation();
  const cache = useQueryClient();
  const [name, setName] = useState('');
  const [token, setToken] = useState('');
  const config = useQuery({ queryKey: ['config', api.token], queryFn: () => api.getConfig() });
  const change = useMutation({
    mutationFn: async (remove?: string) => {
      if (remove) {
        await api.revokeKey(remove);
        return '';
      }
      return (await api.issueKey(name.trim())).token;
    },
    onSuccess: (secret) => {
      setToken(secret);
      setName('');
      cache.invalidateQueries({ queryKey: ['config'] });
    },
  });
  return (
    <section className="panel">
      <h2 className="panel-head">{t('perf.keys')}</h2>
      <p className="line muted">{t('perf.access')}</p>
      {Object.keys(config.data?.client_keys || {}).map((k) => (
        <div className="line row" key={k}>
          {k}
          <button
            className="btn"
            disabled={change.isPending}
            onClick={() => {
              if (confirm(t('perf.confirm') + ' ' + k)) change.mutate(k);
            }}
          >
            {t('perf.revoke')}
          </button>
        </div>
      ))}
      {token ? (
        <div className="line">
          <p>{t('perf.once')}</p>
          <code className="break-all select-all">{token}</code>
          <button className="btn" onClick={() => setToken('')}>
            {t('perf.hide')}
          </button>
        </div>
      ) : (
        <div className="line actions">
          <input
            maxLength={64}
            placeholder={t('perf.key')}
            value={name}
            onChange={(e) => setName(e.target.value)}
          />
          <button
            className="btn"
            disabled={!name.trim() || change.isPending}
            onClick={() => change.mutate(undefined)}
          >
            {t('perf.issue')}
          </button>
        </div>
      )}
      <ErrorText error={change.error} />
    </section>
  );
}
