import {
  type ReactNode,
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useState,
  useSyncExternalStore,
} from "react";
import { type Locale, type MessageKey, LOCALES, translate } from "@/i18n/messages";

export type ThemeChoice = "system" | "light" | "dark";

interface StoredPrefs {
  locale: Locale;
  theme: ThemeChoice;
  /** `null` follows `prefers-reduced-motion`. */
  reduceMotion: boolean | null;
}

interface Preferences {
  locale: Locale;
  theme: ThemeChoice;
  reduceMotion: boolean;
  setLocale(locale: Locale): void;
  setTheme(theme: ThemeChoice): void;
  setReduceMotion(value: boolean): void;
}

const STORAGE_KEY = "ta.preferences";
const DEFAULTS: StoredPrefs = { locale: "fr", theme: "system", reduceMotion: null };

function load(): StoredPrefs {
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (!raw) return DEFAULTS;
    const p = JSON.parse(raw) as Partial<StoredPrefs>;
    return {
      locale: LOCALES.includes(p.locale as Locale) ? (p.locale as Locale) : DEFAULTS.locale,
      theme: p.theme === "light" || p.theme === "dark" ? p.theme : "system",
      reduceMotion: typeof p.reduceMotion === "boolean" ? p.reduceMotion : null,
    };
  } catch {
    return DEFAULTS;
  }
}

function useMediaQuery(query: string): boolean {
  return useSyncExternalStore(
    (onChange) => {
      const mq = window.matchMedia(query);
      mq.addEventListener("change", onChange);
      return () => mq.removeEventListener("change", onChange);
    },
    () => window.matchMedia(query).matches,
    () => false,
  );
}

const PreferencesContext = createContext<Preferences | null>(null);

export function PreferencesProvider({ children }: { children: ReactNode }) {
  const [stored, setStored] = useState<StoredPrefs>(load);
  const systemDark = useMediaQuery("(prefers-color-scheme: dark)");
  const systemReduce = useMediaQuery("(prefers-reduced-motion: reduce)");

  const update = useCallback((patch: Partial<StoredPrefs>) => {
    setStored((prev) => {
      const next = { ...prev, ...patch };
      try {
        localStorage.setItem(STORAGE_KEY, JSON.stringify(next));
      } catch {
        // Storage unavailable: keep the preference for this session only.
      }
      return next;
    });
  }, []);

  const dark = stored.theme === "dark" || (stored.theme === "system" && systemDark);
  const reduceMotion = stored.reduceMotion ?? systemReduce;

  useEffect(() => {
    const root = document.documentElement;
    root.dataset.theme = dark ? "dark" : "light";
    root.lang = stored.locale;
    if (reduceMotion) root.dataset.reduceMotion = "";
    else delete root.dataset.reduceMotion;
  }, [dark, stored.locale, reduceMotion]);

  const value = useMemo<Preferences>(
    () => ({
      locale: stored.locale,
      theme: stored.theme,
      reduceMotion,
      setLocale: (locale) => update({ locale }),
      setTheme: (theme) => update({ theme }),
      setReduceMotion: (v) => update({ reduceMotion: v }),
    }),
    [stored, reduceMotion, update],
  );

  return <PreferencesContext.Provider value={value}>{children}</PreferencesContext.Provider>;
}

export function usePreferences(): Preferences {
  const ctx = useContext(PreferencesContext);
  if (!ctx) throw new Error("usePreferences outside PreferencesProvider");
  return ctx;
}

export type TFunction = (key: MessageKey, vars?: Record<string, string | number>) => string;

export function useT(): TFunction {
  const { locale } = usePreferences();
  return useCallback<TFunction>((key, vars) => translate(locale, key, vars), [locale]);
}
