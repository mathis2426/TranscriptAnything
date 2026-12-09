// « Bibliothèque »: every transcript saved on this computer (ta-store), with
// full-text search (accents ignored), origin filters, sorting, rename and
// delete. In a browser (vite) the mock shows demo items, marked as such.

import { LibraryBig, Mic, MoreHorizontal, Pencil, Search, Trash2, X } from "lucide-react";
import { useEffect, useMemo, useState } from "react";
import { DeleteDialog, RenameDialog } from "@/components/library/ItemDialogs";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import type { MessageKey } from "@/i18n/messages";
import { errorMessage, libraryApi } from "@/lib/libraryApi";
import { ORIGIN_DOT, type TextPart, clock, highlightParts } from "@/lib/libraryView";
import { useT } from "@/lib/preferences";
import { hrefOf, hrefOfTranscript } from "@/lib/routes";
import { useItemMeta, useLibraryVersion } from "@/lib/useLibrary";
import { cn } from "@/lib/utils";
import { ORIGINS, type LibraryItem, type Origin, type Page, type SearchResult, type SortOrder } from "@/types/library";
import { PreviewNotice, ScreenFrame, ScreenHeader } from "./EmptyState";

const PAGE_SIZE = 30;
const SORTS: SortOrder[] = ["newest", "oldest", "title", "longest"];

function Marked({ parts }: { parts: TextPart[] }) {
  return (
    <>
      {parts.map((p, i) =>
        p.hit ? (
          <mark key={i} className="rounded-sm bg-amber-soft px-0.5 font-semibold text-foreground">
            {p.text}
          </mark>
        ) : (
          <span key={i}>{p.text}</span>
        ),
      )}
    </>
  );
}

function useDebounced<T>(value: T, ms: number): T {
  const [v, setV] = useState(value);
  useEffect(() => {
    const id = setTimeout(() => setV(value), ms);
    return () => clearTimeout(id);
  }, [value, ms]);
  return v;
}

type Target = Pick<LibraryItem, "id" | "title">;

function ItemRow({
  item,
  result,
  onRename,
  onDelete,
}: {
  item: LibraryItem;
  result?: SearchResult;
  onRename(item: Target): void;
  onDelete(item: Target): void;
}) {
  const t = useT();
  const meta = useItemMeta();
  const title = result ? highlightParts(item.title, result.title_highlights) : [{ text: item.title, hit: false }];
  return (
    <li className="group relative flex items-start gap-2 rounded-2xl border border-transparent bg-card shadow-soft transition-shadow focus-within:shadow-float hover:shadow-float dark:border-border/70">
      <a
        href={hrefOfTranscript(item.id)}
        className="flex min-w-0 flex-1 items-start gap-4 rounded-2xl py-4 pr-1 pl-5 text-foreground no-underline outline-none hover:text-foreground focus-visible:ring-[3px] focus-visible:ring-ring/50"
      >
        <span className={cn("mt-2 size-2.5 shrink-0 rounded-full", ORIGIN_DOT[item.origin])} aria-hidden />
        <span className="flex min-w-0 flex-1 flex-col gap-1">
          <span className="flex flex-wrap items-baseline justify-between gap-x-4 gap-y-0.5">
            <span className="min-w-0 text-base font-bold break-words">
              <Marked parts={title} />
            </span>
            <span className="shrink-0 text-sm text-muted-foreground">{meta(item)}</span>
          </span>
          {result ? (
            <span className="flex flex-col gap-1 text-sm leading-relaxed text-soft-foreground">
              {result.hits.map((hit) => (
                <span key={hit.segment_id} className="line-clamp-2">
                  {hit.t0 !== null && <span className="mr-1.5 text-xs text-muted-foreground tabular-nums">{clock(hit.t0)}</span>}
                  <Marked parts={highlightParts(hit.snippet, hit.highlights)} />
                </span>
              ))}
              {result.hit_count > result.hits.length && (
                <span className="text-xs text-muted-foreground">{t("lib.hits", { count: result.hit_count })}</span>
              )}
              {result.hits.length === 0 && result.title_highlights.length > 0 && (
                <span className="line-clamp-1 text-muted-foreground">{item.preview}</span>
              )}
            </span>
          ) : (
            item.preview && (
              <span className="line-clamp-2 text-sm leading-relaxed text-soft-foreground">{item.preview}</span>
            )
          )}
        </span>
      </a>
      <DropdownMenu>
        <DropdownMenuTrigger asChild>
          <Button variant="ghost" size="icon" className="mt-2 mr-2 shrink-0" aria-label={t("lib.actions", { title: item.title })}>
            <MoreHorizontal aria-hidden />
          </Button>
        </DropdownMenuTrigger>
        <DropdownMenuContent align="end">
          <DropdownMenuItem onSelect={() => onRename(item)}>
            <Pencil aria-hidden />
            {t("lib.rename")}
          </DropdownMenuItem>
          <DropdownMenuItem variant="destructive" onSelect={() => onDelete(item)}>
            <Trash2 aria-hidden />
            {t("lib.delete")}
          </DropdownMenuItem>
        </DropdownMenuContent>
      </DropdownMenu>
    </li>
  );
}

export function LibraryScreen() {
  const t = useT();
  const version = useLibraryVersion();
  const [origin, setOrigin] = useState<Origin | null>(null);
  const [sort, setSort] = useState<SortOrder>("newest");
  const [limit, setLimit] = useState(PAGE_SIZE);
  const [query, setQuery] = useState("");
  const searchText = useDebounced(query.trim(), 200);
  const [page, setPage] = useState<Page | null>(null);
  const [results, setResults] = useState<SearchResult[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [renaming, setRenaming] = useState<Target | null>(null);
  const [deleting, setDeleting] = useState<Target | null>(null);

  // The list (also gives the per-origin counts of the filters).
  useEffect(() => {
    let cancelled = false;
    libraryApi
      .list({ origin, sort, limit, offset: 0 })
      .then((p) => {
        if (cancelled) return;
        setPage(p);
        setError(null);
      })
      .catch((e) => !cancelled && setError(errorMessage(e)));
    return () => {
      cancelled = true;
    };
  }, [origin, sort, limit, version]);

  useEffect(() => {
    if (!searchText) {
      setResults(null);
      return;
    }
    let cancelled = false;
    libraryApi
      .search({ text: searchText, origin, limit: 50, hits_per_item: 2 })
      .then((r) => !cancelled && setResults(r))
      .catch((e) => !cancelled && setError(errorMessage(e)));
    return () => {
      cancelled = true;
    };
  }, [searchText, origin, version]);

  const counts = page?.counts;
  const filters = useMemo(() => [null, ...ORIGINS] as (Origin | null)[], []);
  const searching = searchText.length > 0;
  const totalEmpty = counts?.all === 0;

  return (
    <ScreenFrame className="gap-8">
      <ScreenHeader title={t("library.title")} subtitle={t("lib.subtitle")} />

      {libraryApi.demo && (
        <PreviewNotice>
          <p>{t("lib.demo")}</p>
        </PreviewNotice>
      )}

      {error && (
        <p role="alert" className="rounded-lg bg-recording-soft px-4 py-3 text-[15px] text-recording">
          {t("lib.error", { error })}
        </p>
      )}

      {!totalEmpty && (
        <div className="flex flex-col gap-4">
          <div className="relative">
            <Search
              className="pointer-events-none absolute top-1/2 left-4 size-5 -translate-y-1/2 text-muted-foreground"
              aria-hidden
            />
            <input
              type="search"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder={t("lib.searchPlaceholder")}
              aria-label={t("lib.search")}
              className="h-12 w-full rounded-full border border-input bg-card pr-12 pl-12 text-[15px] shadow-soft outline-none transition-shadow placeholder:text-muted-foreground focus-visible:ring-[3px] focus-visible:ring-ring/40 [&::-webkit-search-cancel-button]:hidden"
            />
            {query && (
              <Button
                variant="ghost"
                size="icon"
                className="absolute top-1/2 right-1 size-10 -translate-y-1/2"
                aria-label={t("lib.clearSearch")}
                onClick={() => setQuery("")}
              >
                <X aria-hidden />
              </Button>
            )}
          </div>

          <div className="flex flex-wrap items-center justify-between gap-3">
            <div role="group" aria-label={t("lib.filters")} className="flex flex-wrap gap-1 rounded-full bg-muted p-1">
              {filters.map((o) => {
                const key = o ?? "all";
                const n = counts ? counts[key] : undefined;
                const selected = origin === o;
                return (
                  <button
                    key={key}
                    type="button"
                    aria-pressed={selected}
                    onClick={() => {
                      setOrigin(o);
                      setLimit(PAGE_SIZE);
                    }}
                    className={cn(
                      "flex min-h-9 items-center gap-1.5 rounded-full px-3.5 text-sm transition-colors outline-none focus-visible:ring-[3px] focus-visible:ring-ring/50",
                      selected
                        ? "bg-card font-bold text-foreground shadow-[0_1px_3px_rgb(43_39_34/0.12)]"
                        : "text-soft-foreground hover:text-foreground",
                    )}
                  >
                    {t(`lib.filter.${key}` as MessageKey)}
                    {n !== undefined && <span className="text-xs text-muted-foreground tabular-nums">{n}</span>}
                  </button>
                );
              })}
            </div>
            {!searching && (
              <Select value={sort} onValueChange={(v) => setSort(v as SortOrder)}>
                <SelectTrigger className="h-10 w-auto min-w-44 rounded-full" aria-label={t("lib.sort")}>
                  <SelectValue />
                </SelectTrigger>
                <SelectContent align="end">
                  {SORTS.map((s) => (
                    <SelectItem key={s} value={s}>
                      {t(`lib.sort.${s}` as MessageKey)}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            )}
          </div>
        </div>
      )}

      {page === null && !error ? (
        <p className="text-muted-foreground">{t("lib.loading")}</p>
      ) : totalEmpty ? (
        <div className="flex flex-col items-center gap-5 rounded-2xl bg-surface px-6 py-14 text-center">
          <div className="flex size-16 items-center justify-center rounded-full bg-card shadow-soft">
            <LibraryBig className="size-7 text-primary" strokeWidth={1.7} aria-hidden />
          </div>
          <p className="text-lg font-bold">{t("lib.empty")}</p>
          <p className="max-w-md text-[15px] leading-relaxed text-soft-foreground">{t("lib.emptyHint")}</p>
          <div className="flex flex-wrap items-center justify-center gap-x-6 gap-y-3">
            <Button asChild>
              <a href={hrefOf("dictation")} className="no-underline">
                <Mic aria-hidden />
                {t("lib.emptyDictate")}
              </a>
            </Button>
            <a
              href={hrefOf("summary")}
              className="rounded-sm font-semibold text-primary no-underline outline-none hover:text-primary-hover hover:underline focus-visible:ring-[3px] focus-visible:ring-ring/50"
            >
              {t("library.examplePreview")}
            </a>
          </div>
        </div>
      ) : searching && results !== null ? (
        <section aria-live="polite" className="flex flex-col gap-3">
          <p className="text-sm text-muted-foreground">
            {results.length > 0
              ? t("lib.results", { count: results.length, query: searchText })
              : t("lib.noResults", { query: searchText })}
          </p>
          {results.length === 0 ? (
            <p className="rounded-lg bg-surface px-4 py-4 text-[15px] text-soft-foreground">{t("lib.noResultsHint")}</p>
          ) : (
            <ul className="flex flex-col gap-3">
              {results.map((r) => (
                <ItemRow key={r.item.id} item={r.item} result={r} onRename={setRenaming} onDelete={setDeleting} />
              ))}
            </ul>
          )}
        </section>
      ) : page ? (
        <section className="flex flex-col gap-3">
          <p className="text-sm text-muted-foreground">{t("lib.count", { count: page.total })}</p>
          {page.items.length === 0 ? (
            <p className="rounded-lg bg-surface px-4 py-4 text-[15px] text-soft-foreground">{t("lib.emptyFilter")}</p>
          ) : (
            <ul className="flex flex-col gap-3">
              {page.items.map((item) => (
                <ItemRow key={item.id} item={item} onRename={setRenaming} onDelete={setDeleting} />
              ))}
            </ul>
          )}
          {page.items.length < page.total && (
            <Button variant="secondary" className="self-center" onClick={() => setLimit((l) => l + PAGE_SIZE)}>
              {t("lib.more")}
            </Button>
          )}
        </section>
      ) : null}

      <RenameDialog item={renaming} onOpenChange={(open) => !open && setRenaming(null)} />
      <DeleteDialog item={deleting} onOpenChange={(open) => !open && setDeleting(null)} />
    </ScreenFrame>
  );
}
