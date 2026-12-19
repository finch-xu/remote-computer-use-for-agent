import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { ArrowUp, CodeXml, Folder, FolderOpen, Globe, KeyRound, Monitor, Plus, Settings, Shield, Trash2 } from 'lucide-react';
import { pickLocalDirectoryNative, type RcuaApi } from '../api';
import type { GuiScopeMode, NodeConfig, PolicyConfig, ScriptPolicy, WebPolicy } from '../types';
import { Dialog, ErrorText, Switch } from '../components/ui';

function DirectoryBrowser({ api, select, close }: { api: RcuaApi; select: (path: string) => void; close: () => void }) {
  const { t } = useTranslation();
  const [path, setPath] = useState<string>();
  const { data, error, isPending } = useQuery({ queryKey: ['fs-browse', path], queryFn: () => api.browseFs(path), retry: false });
  return <Dialog title={t('policy.browse')} close={close}>
    {isPending && t('common.loading')}
    <ErrorText error={error} />
    {data && <>
      <div className="row"><code>{data.path}</code>
        {data.parent && <button className="btn" onClick={() => setPath(data.parent!)}><ArrowUp />{t('policy.up')}</button>}
      </div>
      <div className="directories">{data.directories.map(directory =>
        <button className="btn ghost" key={directory.path} onClick={() => setPath(directory.path)}><Folder />{directory.name}</button>)}
      </div>
      <button className="btn primary" onClick={() => { select(data.path); close(); }}>{t('policy.selectFolder')}</button>
    </>}
  </Dialog>;
}

type Props = { config: NodeConfig; api: RcuaApi; onTokenRotated: (token: string) => void; driverFocus: boolean };
const runtimes = [['python', 'Python'], ['type_script', 'TypeScript'], ['java_script', 'JavaScript']] as const;
const modes = [['strict_build', 'strictBuild'], ['standard_dev', 'standardDev'], ['unrestricted', 'unrestricted']] as const;

export default function Policy({ config, api, onTokenRotated, driverFocus }: Props) {
  const { t } = useTranslation();
  const client = useQueryClient();
  const [changes, setChanges] = useState<Partial<NodeConfig>>({});
  const [path, setPath] = useState('');
  const [origin, setOrigin] = useState('');
  const [browse, setBrowse] = useState(false);
  const [confirm, setConfirm] = useState(false);
  const draft = { ...config, ...changes };
  const { policy } = draft;
  const roots = policy.allowed_roots;
  const script = policy.script_policy;
  const web: WebPolicy = policy.web_policy ?? { enabled: true, allow_headed: true, allowed_origins: [] };
  const dirty = JSON.stringify(config) !== JSON.stringify(draft);
  const save = useMutation({
    mutationFn: () => api.saveConfig(draft),
    onSuccess: next => {
      client.setQueryData(['config', api.token], next);
      client.invalidateQueries({ queryKey: ['node-info'] });
      setChanges({});
    },
  });
  const rotate = useMutation({ mutationFn: () => api.rotateToken(), onSuccess: result => onTokenRotated(result.auth_token) });
  function update(patch: Partial<NodeConfig>) {
    save.reset();
    setChanges({ ...changes, ...patch });
  }
  const editPolicy = (patch: Partial<PolicyConfig>) => update({ policy: { ...policy, ...patch } });
  const editScript = (patch: Partial<ScriptPolicy>) => editPolicy({ script_policy: { ...script, ...patch } });
  const editWeb = (patch: Partial<WebPolicy>) => editPolicy({ web_policy: { ...web, ...patch } });
  function addOrigin(value: string) {
    const trimmed = value.trim();
    if (!trimmed || web.allowed_origins.includes(trimmed)) return;
    editWeb({ allowed_origins: [...web.allowed_origins, trimmed] });
    setOrigin('');
  }
  function addRoot(value: string) {
    const trimmed = value.trim();
    if (!trimmed || roots.some(root => root.path === trimmed)) return;
    editPolicy({ allowed_roots: [...roots, { path: trimmed, read_only: false }] });
    setPath('');
  }
  const pick = useMutation({ mutationFn: pickLocalDirectoryNative, onSuccess: value => { if (value) addRoot(value); } });
  return <div className="page settings">
    <div className="page-heading"><div><h1>{t('policy.title')}</h1><p>{t('policy.subtitle')}</p></div></div>
    <fieldset disabled={save.isPending} className="grid min-w-0 gap-4">
      <section className="panel">
        <div className="panel-head"><h2><FolderOpen />{t('policy.section1Title')}</h2><small>{roots.length}</small></div>
        <p className="setting-hint">{t('policy.section1Desc')}</p>
        {roots.map(root => <div key={root.path} className="line">
          <Folder /><code className="grow break-all">{root.path}</code>
          <Switch label={t('policy.readOnly')} checked={root.read_only} change={checked => editPolicy({
            allowed_roots: roots.map(item => item === root ? { ...item, read_only: checked } : item),
          })} />
          <button className="btn icon ghost danger" title={t('common.remove')} onClick={() => editPolicy({ allowed_roots: roots.filter(item => item !== root) })}><Trash2 /></button>
        </div>)}
        <form className="line flex-wrap" onSubmit={event => { event.preventDefault(); addRoot(path); }}>
          <input className="grow font-mono" value={path} aria-label={t('policy.path')} placeholder={t('policy.path')} onChange={event => setPath(event.target.value)} />
          <button className="btn" disabled={!path.trim() || roots.some(root => root.path === path.trim())}><Plus />{t('policy.add')}</button>
          <button type="button" className="btn" disabled={pick.isPending} onClick={() => api.isDesktop ? pick.mutate() : setBrowse(true)}><FolderOpen />{t('policy.browse')}</button>
        </form>
        <ErrorText error={pick.error} />
      </section>
      <section className="panel">
        <div className="panel-head"><h2><Shield />{t('policy.section2Title')}</h2></div>
        {modes.map(([mode, key]) => <label className="line choice" key={mode}>
          <input type="radio" name="mode" checked={policy.command_mode === mode} onChange={() => editPolicy({ command_mode: mode })} />
          <span className={mode === 'unrestricted' ? 'danger' : ''}>{t(`policy.${key}Title`)}<small className="block">{t(`policy.${key}Desc`)}</small></span>
        </label>)}
      </section>
      <section className="panel">
        <div className="panel-head"><h2><CodeXml />{t('policy.section3Title')}</h2>
          <Switch label={t('policy.enabled')} checked={script.enabled} change={enabled => editScript({ enabled })} />
        </div>
        <p className="setting-hint">{t('policy.section3Desc')}</p>
        <fieldset disabled={!script.enabled}>
          <div className="line flex-wrap">{runtimes.map(([runtime, label]) => {
            const active = script.allowed_runtimes.includes(runtime);
            return <button className="btn" key={runtime} aria-pressed={active} onClick={() => editScript({
              allowed_runtimes: active ? script.allowed_runtimes.filter(item => item !== runtime) : [...script.allowed_runtimes, runtime],
            })}>{label}</button>;
          })}</div>
          <Switch label={t('policy.injectLocalApi')} checked={script.allow_local_api_callback} change={checked => editScript({ allow_local_api_callback: checked })} />
          <Switch label={t('policy.allowEphemeralDeps')} checked={script.allow_ephemeral_deps} change={checked => editScript({ allow_ephemeral_deps: checked })} />
        </fieldset>
      </section>
      <section className="panel">
        <div className="panel-head"><h2><Monitor />{t('policy.section4Title')}</h2></div>
        <label className="field">{t('policy.guiBoundary')}
          <select value={policy.gui_scope} onChange={event => editPolicy({ gui_scope: event.target.value as GuiScopeMode })}>
            <option value="managed_app_only">{t('policy.managedAppOnly')}</option>
            <option value="full_desktop">{t('policy.fullDesktop')}</option>
          </select>
        </label>
        <label className="field">{t('policy.guiDriver')}
          <input autoFocus={driverFocus} className="font-mono" value={draft.cua_driver_path ?? ''} placeholder={t('policy.cuaPathPlaceholder')}
            onChange={event => update({ cua_driver_path: event.target.value.trim() ? event.target.value : null })} />
          <small>{t('policy.cuaOnlyHint')}</small>
        </label>
      </section>
      <section className="panel">
        <div className="panel-head"><h2><Globe />{t('policy.webTitle')}</h2>
          <Switch label={t('policy.enabled')} checked={web.enabled} change={enabled => editWeb({ enabled })} />
        </div>
        <p className="setting-hint">{t('policy.webDesc')}</p>
        <fieldset disabled={!web.enabled}>
          <Switch label={t('policy.webAllowHeaded')} checked={web.allow_headed} change={allow_headed => editWeb({ allow_headed })} />
          <label className="field">{t('policy.webDriver')}
            <input className="font-mono" value={draft.agent_browser_path ?? ''} placeholder={t('policy.webPathPlaceholder')}
              onChange={event => update({ agent_browser_path: event.target.value.trim() ? event.target.value : null })} />
            <small>{t('policy.webDriverHint')}</small>
          </label>
          <div className="field">
            <span>{t('policy.webAllowedOrigins')}</span>
            {web.allowed_origins.map(item => <div key={item} className="line">
              <code className="grow break-all">{item}</code>
              <button type="button" className="btn icon ghost danger" title={t('common.remove')} onClick={() => editWeb({ allowed_origins: web.allowed_origins.filter(o => o !== item) })}><Trash2 /></button>
            </div>)}
            <div className="row flex-wrap">
              <input className="grow font-mono" value={origin} placeholder={t('policy.webOriginPlaceholder')} onChange={event => setOrigin(event.target.value)}
                onKeyDown={event => { if (event.key === 'Enter') { event.preventDefault(); addOrigin(origin); } }} />
              <button type="button" className="btn" disabled={!origin.trim() || web.allowed_origins.includes(origin.trim())} onClick={() => addOrigin(origin)}><Plus />{t('policy.add')}</button>
            </div>
            <small>{t('policy.webOriginsHint')}</small>
          </div>
        </fieldset>
      </section>
      <section className="panel">
        <div className="panel-head"><h2><Settings />{t('policy.system')}</h2></div>
        <Switch label={t('policy.keepAwake')} checked={draft.keep_awake_on_session} change={checked => update({ keep_awake_on_session: checked })} />
        <div className="line"><button className="btn danger" disabled={dirty} onClick={() => setConfirm(true)}><KeyRound />{t('policy.rotateToken')}</button></div>
      </section>
    </fieldset>
    {dirty && <div className="panel save-row">
      {save.error ? <ErrorText error={save.error} /> : <span>{t('policy.pending')}</span>}
      <div className="actions">
        <button className="btn" disabled={save.isPending} onClick={() => { setChanges({}); save.reset(); }}>{t('policy.discard')}</button>
        <button className="btn primary" disabled={save.isPending} onClick={() => save.mutate()}>{t(save.isPending ? 'policy.saving' : 'policy.save')}</button>
      </div>
    </div>}
    {save.isSuccess && <div className="toast" role="status">{t('policy.saved')}</div>}
    {browse && <DirectoryBrowser api={api} select={addRoot} close={() => setBrowse(false)} />}
    {confirm && <Dialog title={t('policy.rotateToken')} close={() => setConfirm(false)}>
      <p>{t('policy.rotateWarning')}</p><ErrorText error={rotate.error} />
      <div className="actions">
        <button className="btn" onClick={() => setConfirm(false)}>{t('common.cancel')}</button>
        <button className="btn stop" disabled={rotate.isPending} onClick={() => rotate.mutate()}>{t('policy.rotateToken')}</button>
      </div>
    </Dialog>}
  </div>;
}
