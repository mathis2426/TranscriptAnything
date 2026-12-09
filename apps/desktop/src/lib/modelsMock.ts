// Browser-only stand-in for the « Modèles » Tauri commands: demo data
// (simulated 8 GB GPU / 16 GB RAM PC, real calibration output saved as a
// fixture) and simulated downloads. Never touches the network.

import labFixture from "@/fixtures/lab-report.json";
import overviewFixture from "@/fixtures/models-overview.json";
import type { LanguageProfile } from "@/types/core";
import type {
  ChosenConfiguration,
  Configuration,
  DownloadOutcome,
  DownloadProgress,
  LabReport,
  ModelLocalStatus,
  ModelRow,
  ModelsOverview,
} from "@/types/models";
import type { ModelsApi } from "./modelsApi";

const TICK_MS = 250;
/** A simulated download takes about this long, whatever the size. */
const DURATION_S = 8;

export function createMockApi(): ModelsApi {
  const overview = structuredClone(overviewFixture) as ModelsOverview;
  let report: LabReport | null = null;
  let chosen: ChosenConfiguration | null = null;
  const progressListeners = new Set<(p: DownloadProgress) => void>();
  const finishedListeners = new Set<(id: string, o: DownloadOutcome) => void>();
  const cancels = new Map<string, () => void>();

  const row = (id: string): ModelRow => {
    const r = overview.models.find((m) => m.id === id);
    if (!r) throw { kind: "unknown_model", message: `unknown model \`${id}\`` };
    return r;
  };
  const status = (r: ModelRow): ModelLocalStatus => structuredClone(r.local);

  return {
    demo: true,
    async labState() {
      return { report, chosen };
    },
    async testPc(profile: LanguageProfile) {
      await new Promise((r) => setTimeout(r, 600));
      report = { ...(structuredClone(labFixture) as LabReport), profile, tested_at: Math.floor(Date.now() / 1000) };
      return report;
    },
    async chooseConfiguration(tier: string) {
      const config = report?.configurations?.find((c: Configuration) => c.tier === tier);
      if (!config) throw "Lancez d'abord « Tester mon PC ».";
      chosen = {
        version: 1,
        tier,
        profile: report?.profile,
        chosen_at: Math.floor(Date.now() / 1000),
        models: (config.choices ?? []).map((c) => ({
          role: String(c.role),
          model_id: String(c.model_id),
          model_name: c.model_name,
        })),
        configuration: config,
      };
      return chosen;
    },
    async overview() {
      return structuredClone(overview);
    },
    download(modelId: string) {
      return new Promise<DownloadOutcome>((resolve, reject) => {
        let r: ModelRow;
        try {
          r = row(modelId);
        } catch (e) {
          reject(e);
          return;
        }
        if (!r.downloadable) {
          reject({ kind: "no_source", message: `model \`${modelId}\` has no download source` });
          return;
        }
        const total = r.size_bytes ?? 100 * 1024 * 1024;
        const speed = total / DURATION_S;
        const start = r.local.state.state === "partial" ? r.local.state.downloaded_bytes : 0;
        let downloaded = start;
        r.job = "download";
        const emit = () => {
          const p: DownloadProgress = {
            model_id: modelId,
            file: "model.bin",
            file_index: 0,
            file_count: 1,
            downloaded,
            total,
            bytes_per_sec: speed,
            fraction: downloaded / total,
          };
          for (const l of progressListeners) l(p);
        };
        const finish = (outcome: DownloadOutcome) => {
          clearInterval(timer);
          cancels.delete(modelId);
          r.job = null;
          for (const l of finishedListeners) l(modelId, outcome);
          resolve(outcome);
        };
        const timer = setInterval(() => {
          downloaded = Math.min(total, downloaded + (speed * TICK_MS) / 1000);
          r.local = {
            model_id: modelId,
            state:
              downloaded >= total
                ? { state: "present", verified: r.pinned }
                : { state: "partial", downloaded_bytes: downloaded, expected_bytes: total },
            size_on_disk: downloaded,
          };
          emit();
          if (downloaded >= total) finish({ outcome: "done", resumed: start > 0, unpinned: !r.pinned });
        }, TICK_MS);
        cancels.set(modelId, () => finish({ outcome: "cancelled" }));
        emit();
      });
    },
    async cancel(modelId: string) {
      const c = cancels.get(modelId);
      c?.();
      return c !== undefined;
    },
    async verify(modelId: string) {
      await new Promise((r) => setTimeout(r, 800));
      return status(row(modelId));
    },
    async remove(modelId: string) {
      const r = row(modelId);
      r.local = { model_id: modelId, state: { state: "absent" }, size_on_disk: 0 };
      return status(r);
    },
    async onProgress(cb) {
      progressListeners.add(cb);
      return () => progressListeners.delete(cb);
    },
    async onFinished(cb) {
      finishedListeners.add(cb);
      return () => finishedListeners.delete(cb);
    },
    async openUrl(url: string) {
      window.open(url, "_blank", "noopener");
    },
    // Mirrors `engines::presence`: VAD always, Nemotron instead of Kyutai,
    // the local AI engine (llama.cpp) with a cleaning model.
    async liveModelIds() {
      const ids = ["silero-vad-v6"];
      if (chosen?.models.some((m) => m.model_id.startsWith("kyutai-"))) ids.push("nemotron-3.5-asr-streaming-0.6b");
      if (chosen?.models.some((m) => m.role === "cleaning")) ids.push("llama-server");
      return ids;
    },
  };
}
