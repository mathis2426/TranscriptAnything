import { useCallback, useEffect, useState } from "react";
import type { MessageKey } from "@/i18n/messages";
import type { LibraryItem } from "@/types/library";
import { libraryApi } from "./libraryApi";
import { dayLabel, durationLabel } from "./libraryView";
import { usePreferences, useT } from "./preferences";

/** Increments on every `library://changed` event: a dependency to refetch. */
export function useLibraryVersion(): number {
  const [version, setVersion] = useState(0);
  useEffect(() => {
    let unlisten: (() => void) | null = null;
    let disposed = false;
    libraryApi
      .onChanged(() => setVersion((v) => v + 1))
      .then((u) => {
        if (disposed) u();
        else unlisten = u;
      })
      .catch(() => {});
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);
  return version;
}

/** The hash of the window, kept up to date. */
export function useHash(): string {
  const [hash, setHash] = useState(() => window.location.hash);
  useEffect(() => {
    const onHash = () => setHash(window.location.hash);
    window.addEventListener("hashchange", onHash);
    return () => window.removeEventListener("hashchange", onHash);
  }, []);
  return hash;
}

/** « Aujourd'hui », « Hier » or a short date. */
export function useDayLabel(): (createdAt: string) => string {
  const t = useT();
  const { locale } = usePreferences();
  return useCallback(
    (createdAt: string) => {
      const d = dayLabel(createdAt, new Date(), locale);
      return d.kind === "today" ? t("lib.today") : d.kind === "yesterday" ? t("lib.yesterday") : d.text;
    },
    [t, locale],
  );
}

/** « Aujourd'hui · 47 min · Réunion ». */
export function useItemMeta(): (item: LibraryItem, withOrigin?: boolean) => string {
  const t = useT();
  const day = useDayLabel();
  return useCallback(
    (item: LibraryItem, withOrigin = true) => {
      const parts = [day(item.created_at)];
      if (item.duration > 0) parts.push(durationLabel(item.duration));
      if (withOrigin) parts.push(t(`lib.origin.${item.origin}` as MessageKey));
      return parts.join(" · ");
    },
    [t, day],
  );
}
