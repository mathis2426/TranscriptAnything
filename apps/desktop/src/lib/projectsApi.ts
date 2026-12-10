// Tauri commands of the projects (src-tauri/src/project.rs). Outside Tauri
// (`vite dev` in a browser) an in-memory mock with a demo project is used,
// marked `demo`.

import { invoke, isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import {
  type AddOutcome,
  type AddRequest,
  PROJECT_CHANGED_EVENT,
  PROJECT_QUEUE_EVENT,
  type ProjectChange,
  type ProjectDetail,
  type ProjectItem,
  type ProjectSource,
  type QueueStatus,
} from "@/types/projects";

export type Unlisten = () => void;

export interface ProjectsApi {
  demo: boolean;
  list(): Promise<ProjectItem[]>;
  create(title: string): Promise<ProjectItem>;
  rename(id: string, title: string): Promise<ProjectItem>;
  remove(id: string): Promise<boolean>;
  get(id: string): Promise<ProjectDetail | null>;
  add(id: string, request: AddRequest): Promise<AddOutcome>;
  removeSource(sourceId: string): Promise<boolean>;
  retrySource(sourceId: string): Promise<ProjectSource>;
  regenerate(id: string): Promise<void>;
  queue(): Promise<QueueStatus>;
  cancel(): Promise<QueueStatus>;
  /** Native file dialog (several files); `[]` when cancelled. */
  pickFiles(): Promise<string[]>;
  onChanged(cb: (change: ProjectChange) => void): Promise<Unlisten>;
  onQueue(cb: (status: QueueStatus) => void): Promise<Unlisten>;
}

export const tauriProjectsApi: ProjectsApi = {
  demo: false,
  list: () => invoke<ProjectItem[]>("projects_list"),
  create: (title) => invoke<ProjectItem>("project_create", { title }),
  rename: (id, title) => invoke<ProjectItem>("project_rename", { id, title }),
  remove: (id) => invoke<boolean>("project_delete", { id }),
  get: (id) => invoke<ProjectDetail | null>("project_get", { id }),
  add: (id, request) => invoke<AddOutcome>("project_add", { id, request }),
  removeSource: (sourceId) => invoke<boolean>("project_remove_source", { sourceId }),
  retrySource: (sourceId) => invoke<ProjectSource>("project_retry_source", { sourceId }),
  regenerate: (id) => invoke<void>("project_regenerate", { id }),
  queue: () => invoke<QueueStatus>("project_queue_status"),
  cancel: () => invoke<QueueStatus>("project_cancel"),
  pickFiles: () => invoke<string[]>("project_pick_files"),
  onChanged: (cb) => listen<ProjectChange>(PROJECT_CHANGED_EVENT, (e) => cb(e.payload)),
  onQueue: (cb) => listen<QueueStatus>(PROJECT_QUEUE_EVENT, (e) => cb(e.payload)),
};

function lazyMockApi(): ProjectsApi {
  let mock: Promise<ProjectsApi> | null = null;
  const get = () => {
    mock ??= import("./projectsMock").then((m) => m.createMockProjects());
    return mock;
  };
  return {
    demo: true,
    list: async () => (await get()).list(),
    create: async (title) => (await get()).create(title),
    rename: async (id, title) => (await get()).rename(id, title),
    remove: async (id) => (await get()).remove(id),
    get: async (id) => (await get()).get(id),
    add: async (id, r) => (await get()).add(id, r),
    removeSource: async (id) => (await get()).removeSource(id),
    retrySource: async (id) => (await get()).retrySource(id),
    regenerate: async (id) => (await get()).regenerate(id),
    queue: async () => (await get()).queue(),
    cancel: async () => (await get()).cancel(),
    pickFiles: async () => (await get()).pickFiles(),
    onChanged: async (cb) => (await get()).onChanged(cb),
    onQueue: async (cb) => (await get()).onQueue(cb),
  };
}

export const projectsApi: ProjectsApi = isTauri() ? tauriProjectsApi : lazyMockApi();
