// Tauri commands of the Notion integration (src-tauri/src/notion.rs).
// The token is sent once to `notion_connect` and never read back. Outside
// Tauri an in-memory mock is used (nothing is sent), marked `demo`.

import { invoke, isTauri } from "@tauri-apps/api/core";

export interface PageRef {
  id: string;
  title: string;
  url: string;
}

export interface NotionStatus {
  connected: boolean;
  bot: string | null;
  workspace: string | null;
  parent: PageRef | null;
}

export interface Exported {
  page_id: string;
  url: string;
  updated: boolean;
}

export interface NotionApi {
  demo: boolean;
  status(): Promise<NotionStatus>;
  connect(token: string): Promise<NotionStatus>;
  disconnect(): Promise<NotionStatus>;
  search(query: string): Promise<PageRef[]>;
  setParent(page: PageRef): Promise<NotionStatus>;
  /** The Compte rendu of a library item, then its transcript when asked. */
  exportSummary(transcriptId: string, language: string, includeTranscript: boolean): Promise<Exported>;
}

export const tauriNotionApi: NotionApi = {
  demo: false,
  status: () => invoke<NotionStatus>("notion_status"),
  connect: (token) => invoke<NotionStatus>("notion_connect", { token }),
  disconnect: () => invoke<NotionStatus>("notion_disconnect"),
  search: (query) => invoke<PageRef[]>("notion_search", { query }),
  setParent: (page) => invoke<NotionStatus>("notion_set_parent", { page }),
  exportSummary: (transcriptId, language, includeTranscript) =>
    invoke<Exported>("notion_export_summary", { transcriptId, language, includeTranscript }),
};

/** Same rule as the Rust side: checked before anything is sent. */
export function looksLikeToken(token: string): boolean {
  const t = token.trim();
  return (t.startsWith("ntn_") || t.startsWith("secret_")) && t.length >= 20 && /^[\x21-\x7e]+$/.test(t);
}

export function createMockNotion(): NotionApi {
  let status: NotionStatus = { connected: false, bot: null, workspace: null, parent: null };
  const exported = new Map<string, string>();
  const pages: PageRef[] = [
    { id: "p-reunions", title: "Comptes rendus de réunion", url: "https://www.notion.so/p-reunions" },
    { id: "p-notes", title: "Notes", url: "https://www.notion.so/p-notes" },
  ];
  return {
    demo: true,
    status: async () => ({ ...status }),
    connect: async (token) => {
      if (!looksLikeToken(token)) throw "Cette clé ne ressemble pas à une clé d'intégration Notion.";
      status = { ...status, connected: true, bot: "Transcript Anything", workspace: "Démo" };
      return { ...status };
    },
    disconnect: async () => {
      status = { connected: false, bot: null, workspace: null, parent: null };
      exported.clear();
      return { ...status };
    },
    search: async (query) => {
      if (!status.connected) throw "Notion n'est pas connecté.";
      const q = query.trim().toLowerCase();
      return pages.filter((p) => p.title.toLowerCase().includes(q));
    },
    setParent: async (page) => {
      status = { ...status, parent: page };
      return { ...status };
    },
    exportSummary: async (transcriptId) => {
      if (!status.connected) throw "Notion n'est pas connecté.";
      if (!status.parent) throw "Choisissez d'abord la page Notion qui accueillera les comptes rendus.";
      const updated = exported.has(transcriptId);
      const id = exported.get(transcriptId) ?? `demo-${transcriptId}`;
      exported.set(transcriptId, id);
      return { page_id: id, url: `https://www.notion.so/${id}`, updated };
    },
  };
}

export const notionApi: NotionApi = isTauri() ? tauriNotionApi : createMockNotion();
