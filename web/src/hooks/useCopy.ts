import { useEffect } from 'react';
import { useMutation } from '@tanstack/react-query';

async function copyText(text: string) {
  if (navigator.clipboard) return navigator.clipboard.writeText(text);
  const source = document.createElement('textarea');
  const previousFocus = document.activeElement;
  source.value = text;
  source.style.cssText = 'position:fixed;inset:0;opacity:0';
  document.body.append(source);
  try {
    source.select();
    if (!document.execCommand('copy')) throw new Error('Clipboard unavailable');
  } finally {
    source.remove();
    if (previousFocus instanceof HTMLElement) previousFocus.focus({ preventScroll: true });
  }
}

export function useCopy(text: () => string) {
  const copy = useMutation({ mutationFn: () => copyText(text()), networkMode: 'always', gcTime: 0 });
  const { status, reset } = copy;
  useEffect(() => {
    if (status !== 'success' && status !== 'error') return;
    const timer = setTimeout(reset, 2500);
    return () => clearTimeout(timer);
  }, [status, reset]);
  return copy;
}
