// Tauri commands of the « Modèles » screen (src-tauri/src/lab.rs and
// src-tauri/src/models.rs). Outside Tauri (`vite dev` in a browser) a mock
// with demo data is used instead, so the screen can be previewed.

import { invoke, isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { LanguageProfile } from "@/types/core";
import {
  type ChosenConfiguration,
  type DownloadFinished,
  type DownloadOutcome,
  type DownloadProgress,
  FINISHED_EVENT,
  type LabReport,
  type LabState,
  type ModelLocalStatus,
  type ModelsOverview,
  PROGRESS_EVENT,
} from "@/types/models";
import { type DownloadBackend, createDownloadStore } from "./modelDownloads";

export interface ModelsApi extends DownloadBackend {
  /** `true` for the browser mock. */
  demo: boolean;
  labState(): Promise<LabState>;
  testPc(profile: LanguageProfile): Promise<LabReport>;
  chooseConfiguration(tier: string): Promise<ChosenConfiguration>;
  overview(): Promise<ModelsOverview>;
  verify(modelId: string): Promise<ModelLocalStatus>;
  remove(modelId: string): Promise<ModelLocalStatus>;
  /** Opens a licence or model page in the default browser (user click). */
  openUrl(url: string): Promise<void>;
  /**
   * Ids of the models live dictation needs for `profile` (`live_models`):
   * the VAD, plus stand-ins when a chosen model is not supported live yet.
   */
  liveModelIds(profile: LanguageProfile): Promise<string[]>;
}

function modelIds(list: unknown): string[] {
  if (!Array.isArray(list)) return [];
  return list
    .map((m: unknown) => (typeof m === "object" && m !== null ? (m as { model_id?: unknown }).model_id : undefined))
    .filter((id): id is string => typeof id === "string");
}

export const tauriApi: ModelsApi = {
  demo: false,
  labState: () => invoke<LabState>("lab_state"),
  testPc: (profile) => invoke<LabReport>("lab_test_pc", { profile }),
  chooseConfiguration: (tier) => invoke<ChosenConfiguration>("lab_choose_configuration", { tier }),
  overview: () => invoke<ModelsOverview>("models_overview"),
  download: (modelId) => invoke<DownloadOutcome>("models_download", { modelId }),
  cancel: (modelId) => invoke<boolean>("models_cancel", { modelId }),
  verify: (modelId) => invoke<ModelLocalStatus>("models_verify", { modelId }),
  remove: (modelId) => invoke<ModelLocalStatus>("models_delete", { modelId }),
  onProgress: (cb) => listen<DownloadProgress>(PROGRESS_EVENT, (e) => cb(e.payload)),
  onFinished: (cb) =>
    listen<DownloadFinished>(FINISHED_EVENT, (e) => {
      const { model_id, ...outcome } = e.payload;
      cb(model_id, outcome as DownloadOutcome);
    }),
  openUrl: async (url) => {
    const { openUrl } = await import("@tauri-apps/plugin-opener");
    await openUrl(url);
  },
  liveModelIds: async (profile) => modelIds(await invoke<unknown>("live_models", { profile })),
};

/** Browser preview: the mock and its demo fixtures load on first use only. */
function lazyMockApi(): ModelsApi {
  let mock: Promise<ModelsApi> | null = null;
  const get = () => {
    mock ??= import("./modelsMock").then((m) => m.createMockApi());
    return mock;
  };
  return {
    demo: true,
    labState: async () => (await get()).labState(),
    testPc: async (profile) => (await get()).testPc(profile),
    chooseConfiguration: async (tier) => (await get()).chooseConfiguration(tier),
    overview: async () => (await get()).overview(),
    download: async (id) => (await get()).download(id),
    cancel: async (id) => (await get()).cancel(id),
    verify: async (id) => (await get()).verify(id),
    remove: async (id) => (await get()).remove(id),
    onProgress: async (cb) => (await get()).onProgress(cb),
    onFinished: async (cb) => (await get()).onFinished(cb),
    openUrl: async (url) => (await get()).openUrl(url),
    liveModelIds: async (profile) => (await get()).liveModelIds(profile),
  };
}

export const modelsApi: ModelsApi = isTauri() ? tauriApi : lazyMockApi();

/** The app-wide download store. */
export const downloadStore = createDownloadStore(modelsApi);
