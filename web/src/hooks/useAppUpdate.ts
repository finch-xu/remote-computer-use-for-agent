import { useMutation, useQuery } from '@tanstack/react-query';
import { invoke } from '@tauri-apps/api/core';
import { confirm } from '@tauri-apps/plugin-dialog';
import { useTranslation } from 'react-i18next';

interface Available {
  version: string;
  installable: boolean;
}

export function useAppUpdate(desktop: boolean) {
  const { t } = useTranslation();
  const check = useQuery({
    queryKey: ['app-update'],
    enabled: desktop,
    queryFn: () => invoke<Available | null>('check_update'),
    retry: false,
    staleTime: Infinity,
    refetchInterval: 24 * 60 * 60 * 1000,
    refetchIntervalInBackground: true,
    networkMode: 'always',
  });
  const install = useMutation({
    mutationFn: async (version: string) => {
      if (await confirm(t('updates.confirm', { version }), { title: 'rcua', kind: 'warning' })) {
        await invoke('install_update', { version });
      }
    },
    networkMode: 'always',
  });
  const releases = useMutation({
    mutationFn: () => invoke('open_releases'),
    networkMode: 'always',
  });
  return { check, install, releases };
}
