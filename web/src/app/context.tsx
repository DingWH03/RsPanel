import { createContext, useCallback, useContext, useEffect, useMemo, useState, type ReactNode } from 'react';
import { api, setCsrfToken, setUnauthorizedHandler } from '../api/client';
import { translate, type Lang } from '../locales';

export interface UserDto {
  id: string;
  username: string;
  display_name: string;
  email?: string | null;
  status: string;
  totp_enabled: boolean;
  last_login_at?: number | null;
  created_at: number;
  roles: string[];
}

export interface AuthMe {
  user: UserDto;
  permissions: string[];
  host_scope: string;
  roles: Array<{ role_id: string; role_name: string; scope_type: string; scope_id: string }>;
  initialized: boolean;
}

interface AppContextValue {
  lang: Lang;
  setLang: (lang: Lang) => void;
  t: (key: string) => string;
  theme: 'light' | 'dark';
  toggleTheme: () => void;
  me: AuthMe | null;
  authLoading: boolean;
  refreshMe: () => Promise<void>;
  setSession: (csrf: string, me: AuthMe) => void;
  logout: () => Promise<void>;
}

const AppContext = createContext<AppContextValue | null>(null);

export function AppProvider({ children }: { children: ReactNode }) {
  const [lang, setLangState] = useState<Lang>(() => (localStorage.getItem('rspanel_lang') === 'en' ? 'en' : 'zh-CN'));
  const [theme, setTheme] = useState<'light' | 'dark'>(() => {
    const saved = localStorage.getItem('rspanel_theme');
    if (saved === 'dark' || saved === 'light') return saved;
    return window.matchMedia?.('(prefers-color-scheme: dark)').matches ? 'dark' : 'light';
  });
  const [me, setMe] = useState<AuthMe | null>(null);
  const [authLoading, setAuthLoading] = useState(true);

  const refreshMe = useCallback(async () => {
    try {
      const data = await api<AuthMe>('/auth/me');
      setMe(data);
    } catch {
      setMe(null);
    } finally {
      setAuthLoading(false);
    }
  }, []);

  useEffect(() => {
    void refreshMe();
  }, [refreshMe]);

  useEffect(() => {
    document.documentElement.dataset.theme = theme;
    localStorage.setItem('rspanel_theme', theme);
  }, [theme]);

  useEffect(() => {
    document.documentElement.lang = lang;
    localStorage.setItem('rspanel_lang', lang);
  }, [lang]);

  useEffect(() => {
    setUnauthorizedHandler(() => setMe(null));
    return () => setUnauthorizedHandler(null);
  }, []);

  const setLang = useCallback((next: Lang) => setLangState(next), []);
  const t = useCallback((key: string) => translate(lang, key), [lang]);
  const toggleTheme = useCallback(() => setTheme((v) => (v === 'dark' ? 'light' : 'dark')), []);
  const setSession = useCallback((csrf: string, data: AuthMe) => {
    setCsrfToken(csrf);
    setMe(data);
  }, []);
  const logout = useCallback(async () => {
    try {
      await api('/auth/logout', { method: 'POST' });
    } catch {
      // ignore logout errors
    }
    setCsrfToken('');
    setMe(null);
  }, []);

  const value = useMemo(
    () => ({ lang, setLang, t, theme, toggleTheme, me, authLoading, refreshMe, setSession, logout }),
    [lang, setLang, t, theme, toggleTheme, me, authLoading, refreshMe, setSession, logout],
  );
  return <AppContext.Provider value={value}>{children}</AppContext.Provider>;
}

export function useApp(): AppContextValue {
  const ctx = useContext(AppContext);
  if (!ctx) throw new Error('useApp must be used inside AppProvider');
  return ctx;
}
