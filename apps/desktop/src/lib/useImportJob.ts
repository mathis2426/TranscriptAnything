// React binding of « Un fichier ou une vidéo »: listens to the `import://*`
// events and wraps the `import_*` commands. Outside Tauri (`vite dev` in a
// browser) a simulated job runs instead (`importMock.ts`), so the screen can
// be previewed.

import { invoke, isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useCallback, useEffect, useReducer } from "react";
import { type JobEvent, type LanguageProfile, type Transcript, isJobEvent } from "@/types/core";
import {
  DEFAULT_IMPORT_OPTIONS,
  FINISHED_EVENT,
  type ImportOptions,
  type ImportModel,
  type ImportSource,
  type ImportState,
  type ImportStatus,
  JOB_EVENT,
  STATUS_EVENT,
  emptyImportState,
  importReducer,
  isImportModel,
  isImportStatus,
  isTranscript,
} from "./importJob";

export interface ImportHandlers {
  status(status: ImportStatus): void;
  jobEvent(event: JobEvent): void;
  finished(transcript: Transcript): void;
  /** A file dropped on the window (absolute path). */
  drop(path: string): void;
}

/** What the screen needs from the back end (Tauri or the browser mock). */
export interface ImportBackend {
  demo: boolean;
  status(): Promise<ImportStatus>;
  result(): Promise<Transcript | null>;
  start(source: ImportSource, profile: LanguageProfile, options: ImportOptions): Promise<ImportStatus>;
  cancel(): Promise<ImportStatus>;
  models(profile: LanguageProfile): Promise<ImportModel[]>;
  pickFile(): Promise<string | null>;
  /** Subscribes to the events; returns the unsubscribe function. */
  subscribe(handlers: ImportHandlers): () => void;
}

function checked<T>(guard: (v: unknown) => v is T, what: string) {
  return (v: unknown): T => {
    if (!guard(v)) throw new Error(`unexpected ${what}`);
    return v;
  };
}

const asStatus = checked(isImportStatus, "import status");

export const tauriImportBackend: ImportBackend = {
  demo: false,
  status: async () => asStatus(await invoke<unknown>("import_status")),
  result: async () => {
    const t = await invoke<unknown>("import_result");
    return isTranscript(t) ? t : null;
  },
  start: async (source, profile, options) =>
    asStatus(await invoke<unknown>("import_start", { source, profile, options })),
  cancel: async () => asStatus(await invoke<unknown>("import_cancel")),
  models: async (profile) => {
    const list = await invoke<unknown>("import_models", { profile });
    return Array.isArray(list) ? list.filter(isImportModel) : [];
  },
  pickFile: async () => {
    const path = await invoke<unknown>("import_pick_file");
    return typeof path === "string" ? path : null;
  },
  subscribe: (h) => {
    let disposed = false;
    const unlisteners: (() => void)[] = [];
    const keep = (p: Promise<() => void>) =>
      p.then((un) => (disposed ? un() : unlisteners.push(un))).catch(() => undefined);
    keep(
      listen(STATUS_EVENT, (e) => {
        if (isImportStatus(e.payload)) h.status(e.payload);
      }),
    );
    keep(
      listen(JOB_EVENT, (e) => {
        if (isJobEvent(e.payload)) h.jobEvent(e.payload);
      }),
    );
    keep(
      listen(FINISHED_EVENT, (e) => {
        if (isTranscript(e.payload)) h.finished(e.payload);
      }),
    );
    // Files dropped on the window: Tauri gives their paths.
    keep(
      import("@tauri-apps/api/webview").then(({ getCurrentWebview }) =>
        getCurrentWebview().onDragDropEvent((e) => {
          const path = e.payload.type === "drop" ? e.payload.paths[0] : undefined;
          if (path !== undefined) h.drop(path);
        }),
      ),
    );
    return () => {
      disposed = true;
      unlisteners.forEach((un) => un());
    };
  },
};

/** Browser preview: the simulated job loads on first use only. */
function lazyMockBackend(): ImportBackend {
  let mock: Promise<ImportBackend> | null = null;
  const get = () => {
    mock ??= import("./importMock").then((m) => m.createMockImportBackend());
    return mock;
  };
  return {
    demo: true,
    status: async () => (await get()).status(),
    result: async () => (await get()).result(),
    start: async (s, p, o) => (await get()).start(s, p, o),
    cancel: async () => (await get()).cancel(),
    models: async (p) => (await get()).models(p),
    pickFile: async () => (await get()).pickFile(),
    subscribe: (h) => {
      let un: (() => void) | null = null;
      let disposed = false;
      void get().then((m) => {
        if (!disposed) un = m.subscribe(h);
      });
      return () => {
        disposed = true;
        un?.();
      };
    },
  };
}

export const importBackend: ImportBackend = isTauri() ? tauriImportBackend : lazyMockBackend();

export interface ImportJobApi {
  state: ImportState;
  demo: boolean;
  start(source: ImportSource, profile: LanguageProfile, options?: ImportOptions): Promise<boolean>;
  cancel(): Promise<void>;
  /** Back to the form after a finished, failed or cancelled job. */
  reset(): void;
  models(profile: LanguageProfile): Promise<ImportModel[]>;
  pickFile(): Promise<string | null>;
}

export function useImportJob(
  onError: (message: string) => void,
  onDrop: (path: string) => void,
  backend: ImportBackend = importBackend,
): ImportJobApi {
  const [state, dispatch] = useReducer(importReducer, emptyImportState);

  useEffect(() => {
    let disposed = false;
    const unsubscribe = backend.subscribe({
      status: (status) => dispatch({ type: "status", status }),
      jobEvent: (event) => dispatch({ type: "job_event", event }),
      finished: (transcript) => dispatch({ type: "finished", transcript }),
      drop: (path) => onDrop(path),
    });
    // Back on the screen while a job runs, or after it finished.
    backend
      .status()
      .then(async (status) => {
        if (disposed) return;
        dispatch({ type: "status", status });
        if (status.phase === "finished") {
          const t = await backend.result();
          if (!disposed && t) dispatch({ type: "finished", transcript: t });
        }
      })
      .catch((e: unknown) => onError(String(e)));
    return () => {
      disposed = true;
      unsubscribe();
    };
    // Callbacks are only used for reporting; re-subscribing on their change is useless.
  }, [backend]);

  const start = useCallback(
    async (source: ImportSource, profile: LanguageProfile, options: ImportOptions = DEFAULT_IMPORT_OPTIONS) => {
      try {
        dispatch({ type: "status", status: await backend.start(source, profile, options) });
        return true;
      } catch (e) {
        onError(String(e));
        return false;
      }
    },
    [backend, onError],
  );

  const cancel = useCallback(async () => {
    try {
      dispatch({ type: "status", status: await backend.cancel() });
    } catch (e) {
      onError(String(e));
    }
  }, [backend, onError]);
  const reset = useCallback(() => dispatch({ type: "reset" }), []);
  const models = useCallback((profile: LanguageProfile) => backend.models(profile), [backend]);
  const pickFile = useCallback(() => backend.pickFile(), [backend]);

  return { state, demo: backend.demo, start, cancel, reset, models, pickFile };
}
