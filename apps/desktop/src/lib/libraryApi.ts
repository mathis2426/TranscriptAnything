// Tauri commands of the library (src-tauri/src/library.rs). Outside Tauri
// (`vite dev` in a browser) a mock with a few demo transcripts is used, so
// the screens can be previewed; it is marked `demo`.

import { invoke, isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import {
  CHANGED_EVENT,
  type DeleteOutcome,
  type ExportFormat,
  type ExportOptions,
  type LibraryChange,
  type LibraryItem,
  type LibrarySettings,
  type ListQuery,
  type Page,
  type SearchQuery,
  type SearchResult,
  type StoredTranscript,
} from "@/types/library";

export type Unlisten = () => void;

export interface LibraryApi {
  /** `true` for the browser mock (demo transcripts). */
  demo: boolean;
  list(query?: ListQuery): Promise<Page>;
  search(query: SearchQuery): Promise<SearchResult[]>;
  get(id: string): Promise<StoredTranscript | null>;
  rename(id: string, title: string): Promise<LibraryItem>;
  remove(id: string): Promise<DeleteOutcome>;
  /**
   * Asks where to save (native dialog) and writes the export. Resolves to
   * the path written, `null` if the user cancelled.
   */
  exportTo(id: string, format: ExportFormat, options?: ExportOptions): Promise<string | null>;
  settings(): Promise<LibrarySettings>;
  setSettings(settings: LibrarySettings): Promise<LibrarySettings>;
  onChanged(cb: (change: LibraryChange) => void): Promise<Unlisten>;
}

export const tauriLibraryApi: LibraryApi = {
  demo: false,
  list: (query) => invoke<Page>("library_list", { query: query ?? null }),
  search: (query) => invoke<SearchResult[]>("library_search", { query }),
  get: (id) => invoke<StoredTranscript | null>("library_get", { id }),
  rename: (id, title) => invoke<LibraryItem>("library_rename", { id, title }),
  remove: (id) => invoke<DeleteOutcome>("library_delete", { id }),
  exportTo: (id, format, options) =>
    invoke<string | null>("library_export", { id, format, options: options ?? null }),
  settings: () => invoke<LibrarySettings>("library_settings"),
  setSettings: (settings) => invoke<LibrarySettings>("set_library_settings", { settings }),
  onChanged: (cb) => listen<LibraryChange>(CHANGED_EVENT, (e) => cb(e.payload)),
};

/** Browser preview: the mock and its demo data load on first use only. */
function lazyMockApi(): LibraryApi {
  let mock: Promise<LibraryApi> | null = null;
  const get = () => {
    mock ??= import("./libraryMock").then((m) => m.createMockLibrary());
    return mock;
  };
  return {
    demo: true,
    list: async (q) => (await get()).list(q),
    search: async (q) => (await get()).search(q),
    get: async (id) => (await get()).get(id),
    rename: async (id, title) => (await get()).rename(id, title),
    remove: async (id) => (await get()).remove(id),
    exportTo: async (id, f, o) => (await get()).exportTo(id, f, o),
    settings: async () => (await get()).settings(),
    setSettings: async (s) => (await get()).setSettings(s),
    onChanged: async (cb) => (await get()).onChanged(cb),
  };
}

export const libraryApi: LibraryApi = isTauri() ? tauriLibraryApi : lazyMockApi();

/** Error of a library command as a message (commands reject with a string). */
export function errorMessage(e: unknown): string {
  if (typeof e === "string") return e;
  if (e instanceof Error) return e.message;
  return String(e);
}
