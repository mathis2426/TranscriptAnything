// « Récemment » on the Accueil screen: the three latest library items, or the
// honest empty line when there are none.

import { useEffect, useState } from "react";
import { errorMessage, libraryApi } from "@/lib/libraryApi";
import { ORIGIN_DOT } from "@/lib/libraryView";
import { useT } from "@/lib/preferences";
import { hrefOfTranscript } from "@/lib/routes";
import { useItemMeta, useLibraryVersion } from "@/lib/useLibrary";
import { cn } from "@/lib/utils";
import type { LibraryItem } from "@/types/library";

export const RECENT_COUNT = 3;

export function RecentList() {
  const t = useT();
  const meta = useItemMeta();
  const version = useLibraryVersion();
  const [items, setItems] = useState<LibraryItem[] | null>(null);
  const [failed, setFailed] = useState(false);

  useEffect(() => {
    let cancelled = false;
    libraryApi
      .list({ sort: "newest", limit: RECENT_COUNT })
      .then((p) => {
        if (cancelled) return;
        setItems(p.items);
        setFailed(false);
      })
      .catch((e) => {
        if (cancelled) return;
        console.error("library:", errorMessage(e));
        setFailed(true);
      });
    return () => {
      cancelled = true;
    };
  }, [version]);

  if (items === null || items.length === 0) {
    return (
      <p className="flex min-h-16 items-center rounded-lg bg-surface px-4 text-[15px] text-soft-foreground">
        {failed ? t("home.recentError") : items === null ? " " : t("home.recentEmpty")}
      </p>
    );
  }
  return (
    <ul className="flex flex-col">
      {items.map((item) => (
        <li key={item.id}>
          <a
            href={hrefOfTranscript(item.id)}
            className="flex min-h-16 items-center gap-4 rounded-2xl px-4 py-2 text-foreground no-underline transition-colors outline-none hover:bg-card hover:text-foreground hover:shadow-soft focus-visible:ring-[3px] focus-visible:ring-ring/50"
          >
            <span className={cn("size-2.5 shrink-0 rounded-full", ORIGIN_DOT[item.origin])} aria-hidden />
            <span className="min-w-0 flex-1 truncate font-semibold">{item.title}</span>
            <span className="shrink-0 text-sm text-muted-foreground">{meta(item)}</span>
          </a>
        </li>
      ))}
    </ul>
  );
}
