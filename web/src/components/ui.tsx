import { useEffect, useId, useRef, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { X } from 'lucide-react';

export function Dialog({ title, children, close, wide = false }: {
  title: string; children: ReactNode; close: () => void; wide?: boolean;
}) {
  const { t } = useTranslation();
  const ref = useRef<HTMLDialogElement>(null);
  const heading = useId();
  useEffect(() => {
    const dialog = ref.current!;
    dialog.showModal();
    return () => dialog.close();
  }, []);
  return (
    <dialog ref={ref} aria-labelledby={heading} className={wide ? 'wide' : ''} onCancel={close}>
      <header className="panel-head">
        <h2 id={heading}>{title}</h2>
        <button className="btn icon ghost" aria-label={t('policy.close')} onClick={close}><X /></button>
      </header>
      <div className="dialog-body">{children}</div>
    </dialog>
  );
}

export function ErrorText({ error }: { error: unknown }) {
  if (!error) return null;
  return <p role="alert" className="error">{error instanceof Error ? error.message : String(error)}</p>;
}

export function Switch({ label, checked, change }: {
  label: string; checked: boolean; change: (checked: boolean) => void;
}) {
  return <label className="switch-row">{label}
    <input type="checkbox" role="switch" checked={checked} onChange={event => change(event.target.checked)} />
  </label>;
}
