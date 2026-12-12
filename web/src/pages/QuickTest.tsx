import { useLayoutEffect, useRef, useState } from 'react';
import { useMutation } from '@tanstack/react-query';
import { useTranslation } from 'react-i18next';
import { defaultKeymap, history, historyKeymap, indentWithTab } from '@codemirror/commands';
import { javascript } from '@codemirror/lang-javascript';
import { python } from '@codemirror/lang-python';
import { bracketMatching, indentOnInput, indentUnit, syntaxHighlighting } from '@codemirror/language';
import { EditorView, highlightActiveLine, highlightActiveLineGutter, keymap, lineNumbers } from '@codemirror/view';
import { classHighlighter } from '@lezer/highlight';
import { Camera, Check, CodeXml, Copy, Folder, Image, Play, Terminal, Trash2 } from 'lucide-react';
import type { RcuaApi } from '../api';
import type { NodeInfo, ScriptRuntime } from '../types';
import { ErrorText } from '../components/ui';
import { useCopy } from '../hooks/useCopy';
import './quick-test.css';

const languages = { python: 'Python', type_script: 'TypeScript', java_script: 'JavaScript' };
const jsExample = `import { nodeInfo } from "./rcua_helper.mjs";

nodeInfo().then(info => {
  console.log("Connected to:", info.node_name, info.os);
});`;
const examples = {
  python: `import rcua_helper

info = rcua_helper.node_info()
print("Connected to:", info["node_name"], info["os"])`,
  type_script: jsExample,
  java_script: jsExample,
};

function CopyOutput({ text }: { text: string }) {
  const { t } = useTranslation();
  const copy = useCopy(() => text);
  return <>
    {(copy.isSuccess || copy.isError) && <small role="status" className={copy.isSuccess ? 'ok' : 'danger'}>{t(copy.isSuccess ? 'quick.copied' : 'quick.copyFailed')}</small>}
    <button className="btn icon ghost" title={t('quick.copy')} aria-label={t('quick.copy')} disabled={!text} onClick={() => copy.mutate()}>
      {copy.isSuccess ? <Check /> : <Copy />}
    </button>
  </>;
}

function ScriptTest({ api, cwd }: { api: RcuaApi; cwd: string }) {
  const { t } = useTranslation();
  const [runtime, setRuntime] = useState<ScriptRuntime>('python');
  const [empty, setEmpty] = useState(false);
  const editor = useRef<HTMLDivElement>(null);
  const view = useRef<EditorView | null>(null);
  const drafts = useRef<Partial<Record<ScriptRuntime, EditorView['state']>>>({});

  useLayoutEffect(() => {
    const previous = drafts.current[runtime];
    const instance = new EditorView({
      parent: editor.current!,
      ...(previous ? { state: previous } : {
        doc: examples[runtime],
        extensions: [
          runtime === 'python' ? python() : javascript({ typescript: runtime === 'type_script' }),
          lineNumbers(), highlightActiveLineGutter(), highlightActiveLine(), history(), bracketMatching(),
          syntaxHighlighting(classHighlighter), indentOnInput(), indentUnit.of(runtime === 'python' ? '    ' : '  '),
          keymap.of([indentWithTab, ...defaultKeymap, ...historyKeymap]),
          EditorView.contentAttributes.of({ 'aria-label': languages[runtime], spellcheck: 'false' }),
          EditorView.updateListener.of(update => {
            if (update.docChanged) setEmpty(!update.state.doc.toString().trim());
          }),
        ],
      }),
    });
    view.current = instance;
    setEmpty(!instance.state.doc.toString().trim());
    return () => {
      drafts.current[runtime] = instance.state;
      instance.destroy();
      view.current = null;
    };
  }, [runtime]);

  const run = useMutation({
    mutationFn: (code: string) => api.runScript(runtime, code, cwd),
    networkMode: 'always', gcTime: 0,
  });
  function execute() {
    const code = view.current?.state.doc.toString();
    if (code?.trim() && !run.isPending) run.mutate(code);
  }
  const result = run.data;
  const meta = result && `${result.runtime_used} · exit=${result.exit_code} · ${result.duration_ms} ms`;
  const output = result ? `[${meta}]\n--- stdout ---\n${result.stdout}\n--- stderr ---\n${result.stderr}` : run.error?.message ?? '';
  const timedOut = result?.timed_out;
  const failed = run.isError || timedOut || (result && result.exit_code !== 0);
  const shortcut = /Mac/.test(navigator.platform) ? '⌘ Enter' : 'Ctrl + Enter';

  return <div className="quick-script">
    <div className="quick-toolbar">
      <select aria-label={t('quick.language')} value={runtime} disabled={run.isPending}
        onChange={event => setRuntime(event.target.value as ScriptRuntime)}>
        {Object.entries(languages).map(([value, name]) => <option value={value} key={value}>{name}</option>)}
      </select>
      <div className="quick-path muted" title={`${t('quick.cwd')}: ${cwd}`}>
        <Folder /><code>{cwd}</code>
      </div>
      <button className="btn primary" disabled={run.isPending || empty} onClick={execute} aria-keyshortcuts="Control+Enter Meta+Enter">
        <Play />{run.isPending ? t('quick.running') : t('quick.run')}<kbd>{shortcut}</kbd>
      </button>
    </div>
    <div className="quick-editor" ref={editor} onKeyDownCapture={event => {
      if (event.key === 'Enter' && (event.metaKey || event.ctrlKey) && !event.nativeEvent.isComposing) {
        event.preventDefault();
        event.stopPropagation();
        if (!event.repeat) execute();
      }
    }} />
    <div className="quick-output-head">
      <h2><Terminal />{t('quick.output')}</h2>
      <div className="quick-status" role="status">
        {run.isPending && <span className="status muted">{t('quick.running')}</span>}
        {(result || run.isError) && <span className={`status ${failed ? 'danger' : 'ok'}`}>
          {timedOut ? t('quick.timeout') : failed ? t('quick.failed') : t('quick.success')}
        </span>}
        {meta && <code className="muted">{meta}</code>}
      </div>
      <CopyOutput key={run.status} text={output} />
      <button className="btn icon ghost" disabled={!output} title={t('quick.clear')} aria-label={t('quick.clear')} onClick={() => run.reset()}>
        <Trash2 />
      </button>
    </div>
    <div className="quick-output" key={run.status} tabIndex={0} role="region" aria-label={t('quick.output')}>
      {run.isIdle && <span className="muted">{t('quick.emptyOutput')}</span>}
      {run.isError && <pre className="danger" role="alert">{output}</pre>}
      {result && !result.stdout && !result.stderr && <span className="muted">{t('quick.noOutput')}</span>}
      {result?.stdout && <><strong className="muted">stdout</strong><pre>{result.stdout}</pre></>}
      {result?.stderr && <><strong className="danger">stderr</strong><pre className="danger">{result.stderr}</pre></>}
    </div>
  </div>;
}

function ScreenTest({ api }: { api: RcuaApi }) {
  const { t } = useTranslation();
  const [grid, setGrid] = useState(true);
  const [zoom, setZoom] = useState<'fit' | 'actual' | 'enlarge'>('fit');
  const [size, setSize] = useState<{ width: number; height: number } | null>(null);
  const [invalid, setInvalid] = useState(false);
  const capture = useMutation({
    mutationFn: (withGrid: boolean) => api.observeOnce(withGrid),
    networkMode: 'always', gcTime: 0,
  });
  const shot = capture.data;
  const image = !invalid && shot?.screenshot_mime && shot.screenshot_b64
    ? `data:${shot.screenshot_mime};base64,${shot.screenshot_b64}` : null;
  function takeScreenshot() {
    setSize(null);
    setInvalid(false);
    capture.mutate(grid);
  }

  return <div className="quick-screen">
    <div className="quick-toolbar">
      <div className="segmented" role="group" aria-label={t('quick.zoom')}>
        {(['fit', 'actual', 'enlarge'] as const).map(mode => <button key={mode} disabled={!image}
          aria-pressed={zoom === mode} onClick={() => setZoom(mode)}>{t(`quick.${mode}`)}</button>)}
      </div>
      <label className="quick-grid" title={t('quick.gridHint')}>
        <input type="checkbox" checked={grid} disabled={capture.isPending} onChange={event => setGrid(event.target.checked)} />
        {t('quick.grid')}
      </label>
      <button className="btn primary" disabled={capture.isPending} onClick={takeScreenshot}>
        <Camera />{capture.isPending ? t('quick.capturing') : t('quick.capture')}
      </button>
    </div>
    <div className="quick-canvas" key={zoom} tabIndex={0} role="region" aria-label={t('quick.screen')} aria-busy={capture.isPending}>
      {image ? <img src={image} alt={t('quick.screenshot')} className={zoom === 'fit' ? 'quick-fit' : undefined}
        width={size && zoom !== 'fit' ? size.width * (zoom === 'enlarge' ? 2 : 1) : undefined}
        onLoad={({ currentTarget }) => setSize({ width: currentTarget.naturalWidth, height: currentTarget.naturalHeight })}
        onError={() => setInvalid(true)} />
        : capture.isError ? <ErrorText error={capture.error} />
        : capture.isSuccess ? <ErrorText error={t(invalid ? 'quick.invalidImage' : 'quick.noImage')} />
        : <div className="quick-empty muted"><Image />{capture.isPending ? t('quick.capturing') : t('quick.emptyScreen')}</div>}
    </div>
    {shot && <div className="quick-details">
      <div className="quick-meta muted">
        {size && <code>{size.width} × {size.height} px</code>}
        <span>{shot.driver}</span>
        {image && capture.variables && <span>{t('quick.grid')}</span>}
      </div>
      <details>
        <summary>{t('quick.tree')}</summary>
        <pre tabIndex={0}>{shot.a11y_tree_compact || t('quick.noTree')}</pre>
      </details>
    </div>}
  </div>;
}

export default function QuickTest({ api, info }: { api: RcuaApi; info: NodeInfo }) {
  const { t } = useTranslation();
  const [tab, setTab] = useState<'script' | 'screen'>('script');
  return <div className="page quick-page">
    <div className="page-heading">
      <h1>{t('nav.sandbox')}</h1>
      <div className="segmented quick-tabs" role="group" aria-label={t('nav.sandbox')}>
        <button aria-pressed={tab === 'script'} onClick={() => setTab('script')}><CodeXml />{t('quick.script')}</button>
        <button aria-pressed={tab === 'screen'} onClick={() => setTab('screen')}><Camera />{t('quick.screen')}</button>
      </div>
    </div>
    <section className="panel quick-panel" hidden={tab !== 'script'} aria-label={t('quick.script')}>
      <ScriptTest api={api} cwd={info.allowed_roots?.[0]?.path ?? '~/rcua-workspaces'} />
    </section>
    <section className="panel quick-panel" hidden={tab !== 'screen'} aria-label={t('quick.screen')}>
      <ScreenTest api={api} />
    </section>
  </div>;
}
