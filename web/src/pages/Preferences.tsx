import { invoke } from '@tauri-apps/api/core';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { useTranslation } from 'react-i18next';
import { useState } from 'react';
import { ErrorText, Switch } from '../components/ui';
import type { useAppUpdate } from '../hooks/useAppUpdate';
import type { RcuaApi } from '../api';
import type { RequestPage } from '../types';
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

export default function Preferences({ api, refresh, updates }: { api: RcuaApi; refresh: () => void; updates: ReturnType<typeof useAppUpdate> }) {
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
              {install.isPending ? t('updates.installing')
                : check.isFetching ? t('updates.checking')
                : check.isError ? t('updates.failed')
                : available ? t('updates.available', { version: available.version })
                : t('updates.current')}
            </span>
            <div className="actions">
              <button className="btn ghost" onClick={() => releases.mutate()}>GitHub Releases ↗</button>
              <button className="btn" disabled={check.isFetching || install.isPending}
                onClick={() => { install.reset(); releases.reset(); void check.refetch(); }}>
                {t('updates.check')}
              </button>
              {available?.installable && !check.isError && (
                <button className="btn primary" disabled={check.isFetching || install.isPending}
                  onClick={() => install.mutate(available.version)}>
                  {t('updates.install')}
                </button>
              )}
            </div>
          </div>
          <ErrorText error={install.error || releases.error || check.error} />
        </section>
      )}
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
