import { useLayoutEffect, useState } from 'react';
import { setTheme } from '@tauri-apps/api/app';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { isTauriRuntime } from '../api';

export type Appearance = 'system' | 'light' | 'dark';

export function useTheme() {
  const [mode, setMode] = useState<Appearance>(() => {
    const value = localStorage.getItem('rcua_theme');
    return value === 'light' || value === 'dark' ? value : 'system';
  });
  useLayoutEffect(() => {
    localStorage.setItem('rcua_theme', mode);
    const media = matchMedia('(prefers-color-scheme: dark)');
    let active = true;
    let unlisten: (() => void) | undefined;
    const apply = (theme?: string | null) => {
      if (active) document.documentElement.dataset.theme = theme ?? (media.matches ? 'dark' : 'light');
    };
    let changed = false;
    const follow = () => {
      changed = true;
      apply();
    };
    const forced = mode === 'system' ? null : mode;
    apply(forced);
    if (!forced) media.addEventListener('change', follow);
    if (isTauriRuntime()) {
      setTheme(forced).then(async () => {
        if (forced || !active) return;
        const current = getCurrentWindow();
        const dispose = await current.onThemeChanged(event => {
          changed = true;
          apply(event.payload);
        });
        if (!active) return dispose();
        unlisten = dispose;
        const initial = await current.theme();
        if (!changed) apply(initial);
      }).catch(error => console.warn('Native theme sync unavailable', error));
    }
    return () => {
      active = false;
      unlisten?.();
      media.removeEventListener('change', follow);
    };
  }, [mode]);
  return { mode, setMode };
}
