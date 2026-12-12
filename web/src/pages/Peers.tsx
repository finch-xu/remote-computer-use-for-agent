import { useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { useTranslation } from 'react-i18next';
import { AppWindow, Laptop, Monitor, Network, Plus, Radar, Terminal, Trash2 } from 'lucide-react';
import type { RcuaApi } from '../api';
import type { PeerConfig } from '../types';
import { Dialog, ErrorText } from '../components/ui';

function Device({ os, name, url }: { os?: string | null; name: string; url: string }) {
  const Icon = os === 'windows' ? AppWindow : os === 'macos' ? Laptop : os === 'linux' ? Terminal : Monitor;
  return <><Icon /><div className="grow min-w-0"><div className="font-medium">{name} <small>{os}</small></div><code className="muted text-xs">{url}</code></div></>;
}

function Pair({ api, initial, close, saved }: {
  api: RcuaApi; initial: { name: string; url: string }; close: () => void; saved: () => void;
}) {
  const { t } = useTranslation();
  const [name, setName] = useState(initial.name);
  const [url, setUrl] = useState(initial.url);
  const [token, setToken] = useState('');
  const probe = useMutation({
    mutationFn: () => api.probePeer(url.trim(), token.trim()),
    onSuccess: info => { if (!name.trim()) setName(info.node_name); },
  });
  const save = useMutation({
    mutationFn: () => api.upsertPeer({ name: name.trim(), url: url.trim(), token: token.trim(), id: '', enabled: true }),
    onSuccess: saved,
  });
  const busy = probe.isPending || save.isPending;
  const valid = url.trim() && token.trim();
  return <Dialog title={t('peers.addTitle')} close={close}>
    <label className="field">{t('peers.name')}<input disabled={busy} value={name} placeholder={t('peers.namePlaceholder')} onChange={event => setName(event.target.value)} /></label>
    <label className="field">{t('peers.address')}<input disabled={busy} value={url} placeholder={t('peers.urlPlaceholder')} onChange={event => { setUrl(event.target.value); probe.reset(); }} /></label>
    <label className="field">{t('auth.tokenLabel')}<input disabled={busy} type="password" value={token} placeholder={t('peers.tokenPlaceholder')} onChange={event => { setToken(event.target.value); probe.reset(); }} /></label>
    {probe.data && <p role="status" className="ok">{t('peers.probeOk', { name: probe.data.node_name, os: probe.data.os, arch: probe.data.arch })}</p>}
    <ErrorText error={probe.error || save.error} />
    <div className="actions">
      <button className="btn" disabled={!valid || busy} onClick={() => probe.mutate()}>{t(probe.isPending ? 'peers.testing' : 'peers.probeBtn')}</button>
      <button className="btn primary" disabled={!valid || !name.trim() || busy} onClick={() => save.mutate()}>{t('peers.savePeerBtn')}</button>
    </div>
  </Dialog>;
}

export default function Peers({ api }: { api: RcuaApi }) {
  const { t } = useTranslation();
  const client = useQueryClient();
  const [pair, setPair] = useState<{ name: string; url: string } | null>(null);
  const [remove, setRemove] = useState<PeerConfig | null>(null);
  const peers = useQuery({ queryKey: ['peers'], queryFn: () => api.getPeers(), refetchInterval: 5000 });
  const configured = peers.data?.configured ?? [];
  const discovered = peers.data?.discovered ?? [];
  function refresh() {
    setPair(null);
    setRemove(null);
    client.invalidateQueries({ queryKey: ['config'] });
    client.invalidateQueries({ queryKey: ['peers'] });
  }
  const deletion = useMutation({ mutationFn: (id: string) => api.deletePeer(id), onSuccess: refresh });
  return <div className="page">
    <div className="page-heading">
      <h1>{t('nav.peers')}</h1>
      <button className="btn primary" onClick={() => setPair({ name: '', url: '' })}><Plus />{t('peers.addTitle')}</button>
    </div>
    <ErrorText error={peers.error} />
    {peers.isPending && <p className="empty">{t('common.loading')}</p>}
    {peers.data && <>
      <section className="panel">
        <div className="panel-head"><h2><Network />{t('peers.configuredTitle')}</h2><small>{configured.length}</small></div>
        {!configured.length && <p className="empty">{t('peers.noConfigured')}</p>}
        {configured.map(peer => <div className="line" key={peer.id} title={peer.id}>
          <Device name={peer.name} url={peer.url} os={discovered.find(item => item.configured_peer_id === peer.id)?.os} />
          <small>{t(peer.enabled ? 'peers.paired' : 'peers.disabled')}</small>
          <button className="btn icon ghost danger" title={t('common.remove')} onClick={() => { deletion.reset(); setRemove(peer); }}><Trash2 /></button>
        </div>)}
      </section>
      <section className="panel">
        <div className="panel-head"><h2><Radar />{t('peers.discoveredTitle')}</h2><small>mDNS</small></div>
        {!discovered.length && <p className="empty">{t('peers.noDiscovered')}</p>}
        {discovered.map(peer => <div key={peer.url} className="line">
          <Device os={peer.os} name={peer.node_name} url={peer.url} />
          <small>{peer.arch} {peer.version}</small>
          {peer.configured_peer_id ? <small>{t('peers.paired')}</small> :
            <button className="btn" onClick={() => setPair({ name: peer.node_name, url: peer.url })}>{t('peers.pairBtn')}</button>}
        </div>)}
      </section>
      <p className="muted">{t('peers.routingHint')}</p>
    </>}
    {pair && <Pair api={api} initial={pair} close={() => setPair(null)} saved={refresh} />}
    {remove && <Dialog title={t('common.remove')} close={() => setRemove(null)}>
      <p>{t('peers.remove', { name: remove.name })}</p><ErrorText error={deletion.error} />
      <div className="actions"><button className="btn" onClick={() => setRemove(null)}>{t('common.cancel')}</button>
        <button className="btn stop" disabled={deletion.isPending} onClick={() => deletion.mutate(remove.id)}>{t('common.remove')}</button>
      </div>
    </Dialog>}
  </div>;
}
