// Search among the Notion pages shared with the integration, pick one.

import { FileText, LoaderCircle, Search } from "lucide-react";
import { useEffect, useId, useState } from "react";
import { Button } from "@/components/ui/button";
import { Input, Label } from "@/components/ui/misc";
import { errorMessage } from "@/lib/libraryApi";
import { type PageRef, notionApi } from "@/lib/notionApi";
import { useT } from "@/lib/preferences";

export function NotionPagePicker({ onPick, selectedId }: { onPick(page: PageRef): void; selectedId?: string }) {
  const t = useT();
  const id = useId();
  const [query, setQuery] = useState("");
  const [pages, setPages] = useState<PageRef[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  // Debounced search; a request goes to Notion only while this is shown.
  useEffect(() => {
    let current = true;
    const timer = window.setTimeout(() => {
      setBusy(true);
      notionApi
        .search(query)
        .then((p) => current && (setPages(p), setError(null)))
        .catch((e) => current && setError(errorMessage(e)))
        .finally(() => current && setBusy(false));
    }, 350);
    return () => {
      current = false;
      window.clearTimeout(timer);
    };
  }, [query]);

  return (
    <div className="flex flex-col gap-3">
      <Label htmlFor={`${id}-q`}>{t("notion.search")}</Label>
      <div className="relative">
        <Search className="absolute top-1/2 left-3 size-4 -translate-y-1/2 text-muted-foreground" aria-hidden />
        <Input id={`${id}-q`} value={query} onChange={(e) => setQuery(e.target.value)} className="pl-9" />
      </div>
      {busy && pages === null && (
        <p className="flex items-center gap-2 text-sm text-muted-foreground">
          <LoaderCircle className="size-4 animate-spin" aria-hidden />
          {t("notion.searching")}
        </p>
      )}
      {error && <p className="text-sm text-recording">{error}</p>}
      {pages?.length === 0 && !error && <p className="text-sm text-soft-foreground">{t("notion.searchEmpty")}</p>}
      <ul className="flex max-h-64 flex-col gap-1 overflow-y-auto" aria-busy={busy}>
        {pages?.map((p) => (
          <li key={p.id} className="flex min-h-11 items-center gap-3 rounded-md px-2 hover:bg-muted">
            <FileText className="size-4 shrink-0 text-muted-foreground" aria-hidden />
            <span className="min-w-0 flex-1 truncate">{p.title}</span>
            <Button
              size="sm"
              variant={p.id === selectedId ? "default" : "outline"}
              onClick={() => onPick(p)}
              aria-label={`${t("notion.pick")} — ${p.title}`}
            >
              {t("notion.pick")}
            </Button>
          </li>
        ))}
      </ul>
    </div>
  );
}

export async function openExternal(url: string): Promise<void> {
  try {
    const { openUrl } = await import("@tauri-apps/plugin-opener");
    await openUrl(url);
  } catch {
    window.open(url, "_blank", "noopener");
  }
}
