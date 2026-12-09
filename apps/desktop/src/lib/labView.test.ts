import { describe, expect, it } from "vitest";
import labFixture from "@/fixtures/lab-report.json";
import overviewFixture from "@/fixtures/models-overview.json";
import { type MessageKey, translate } from "@/i18n/messages";
import type { TFunction } from "@/lib/preferences";
import type { Configuration, LabReport, ModelRow, ModelsOverview } from "@/types/models";
import {
  bytesToDownload,
  configurationView,
  configurationViews,
  describeBudget,
  describeHardware,
  errorText,
  formatBytes,
  formatDuration,
  machineWarnings,
  recommendedTier,
  stateBadge,
  visibleRows,
} from "./labView";

const t: TFunction = (key: MessageKey, vars) => translate("fr", key, vars);
const report = labFixture as LabReport;
const overview = overviewFixture as ModelsOverview;
const nbsp = (s: string) => s.replace(/ | /g, " ");

describe("formatting", () => {
  it("formats sizes in French binary units", () => {
    expect(formatBytes(0)).toBe("0 o");
    expect(formatBytes(850 * 1024 * 1024)).toBe("850 Mo");
    expect(formatBytes(1.5 * 1024 ** 3)).toBe("1,5 Go");
    expect(formatBytes(2 * 1024 ** 3, "en")).toBe("2 GB");
    expect(formatBytes(null)).toBe("?");
    expect(formatBytes(Number.NaN)).toBe("?");
  });

  it("formats remaining times", () => {
    expect(formatDuration(42)).toBe("42 s");
    expect(formatDuration(150)).toBe("3 min");
    expect(formatDuration(3900)).toBe("1 h 05");
    expect(formatDuration(-1)).toBe("?");
  });
});

describe("real calibration output (6 GB GPU, 16 GB RAM)", () => {
  const views = configurationViews(report.configurations, t);

  it("renders the three tiers with French labels", () => {
    expect(views.map((v) => v.label)).toEqual(["Léger", "Équilibré", "Qualité"]);
    const balanced = views.find((v) => v.tier === "balanced");
    expect(balanced?.recommended).toBe(true);
    expect(balanced?.available).toBe(true);
    expect(balanced?.models.map((m) => m.roleLabel)).toEqual([
      "Transcription en direct",
      "Nettoyage du texte (IA)",
      "Transcription finale",
      "Résumé (IA)",
    ]);
    expect(balanced?.models.every((m) => m.placement !== null)).toBe(true);
    expect(balanced?.qualityLabel).toBeTruthy();
    expect(["rapide", "moyen", "lent"]).toContain(balanced?.liveSpeed);
    expect(recommendedTier(views)).toBe("balanced");
  });

  it("shows the unavailable tier greyed with its reason", () => {
    const quality = views.find((v) => v.tier === "quality");
    expect(quality?.available).toBe(false);
    expect(quality?.unavailableReason).toMatch(/Qualité indisponible/);
    expect(quality?.sameAs).toBe("Équilibré");
  });

  it("describes the hardware in plain words", () => {
    const lines = describeHardware(report.hardware, t);
    const byId = Object.fromEntries(lines.map((l) => [l.id, nbsp(l.value)]));
    expect(byId.gpu).toContain("GPU simulé 6 Go");
    expect(byId.vram).toBe("6 Go, dont 5,6 Go libres");
    expect(byId.ram).toBe("16 Go, dont 12 Go disponibles");
    expect(byId.cpu).toBe("8 cœurs (16 fils d'exécution)");
    expect(byId.disk).toMatch(/^SSD \(rapide\)/);
    expect(describeBudget(report.budget, t)).toMatch(/sur la carte graphique/);
  });
});

describe("defensive rendering", () => {
  it("survives missing optional fields", () => {
    const v = configurationView({ tier: "light" }, t);
    expect(v).not.toBeNull();
    expect(v?.label).toBe("Léger");
    expect(v?.available).toBe(true);
    expect(v?.models).toEqual([]);
    expect(v?.quality).toBeNull();
    expect(v?.liveSpeed).toBeNull();
    expect(v?.summarySpeed).toBeNull();
    expect(v?.downgrades).toEqual([]);
    expect(v?.warnings).toEqual([]);
  });

  it("drops entries without tier and non-array input", () => {
    expect(configurationViews(undefined, t)).toEqual([]);
    expect(configurationViews([null, {}, { tier: "quality" }], t).map((v) => v.tier)).toEqual(["quality"]);
  });

  it("keeps unknown values readable", () => {
    const c = {
      tier: "ultra",
      estimate: { quality: 9, live: null, summary: "warp" },
      choices: [{ role: "translator", model_id: "x" }],
      plan: { live: { models: [{ id: "x", placement: { kind: "teleport" } }] } },
    } as unknown as Configuration;
    const v = configurationView(c, t);
    expect(v?.label).toBe("ultra");
    expect(v?.quality).toBe(5);
    expect(v?.liveSpeed).toBe("sans objet");
    expect(v?.summarySpeed).toBe("warp");
    expect(v?.models[0]).toMatchObject({ roleLabel: "translator", name: "x", placement: "teleport" });
  });

  it("separates machine warnings from placement warnings", () => {
    const c: Configuration = {
      tier: "balanced",
      recommended: true,
      warnings: ["Fermez des applications."],
      plan: {
        post_meeting: {
          models: [{ id: "m", role: "summary", placement: { kind: "cpu_mmap" }, warnings: ["Lu depuis le SSD."] }],
        },
      },
      choices: [{ role: "summary", model_id: "m", model_name: "M" }],
    };
    const v = configurationView(c, t);
    expect(v?.warnings).toEqual(["Lu depuis le SSD."]);
    expect(v?.machineWarnings).toEqual(["Fermez des applications."]);
    expect(v?.models[0]?.placementWarning).toBe(true);
    expect(machineWarnings(v ? [v, v] : [])).toEqual(["Fermez des applications."]);
  });

  it("unavailable tier without reason gets a generic one", () => {
    const v = configurationView({ tier: "quality", available: false }, t);
    expect(v?.unavailableReason).toBe("Indisponible sur ce PC");
    expect(recommendedTier(v ? [v] : [])).toBeNull();
  });

  it("hardware without GPU nor disk", () => {
    const lines = describeHardware({ ram_total_mb: 8192 }, t);
    expect(lines.find((l) => l.id === "gpu")?.value).toMatch(/Aucune carte graphique/);
    expect(lines.find((l) => l.id === "vram")).toBeUndefined();
    expect(lines.find((l) => l.id === "disk")?.value).toBe("Non identifié");
    expect(describeHardware(undefined, t).length).toBeGreaterThan(0);
  });
});

describe("models list", () => {
  const rows = overview.models;
  const row = (id: string) => rows.find((r) => r.id === id) as ModelRow;

  it("labels the local state", () => {
    expect(stateBadge(row("kyutai-stt-1b-en_fr"), t)).toEqual({ label: "Pas téléchargé", tone: "muted" });
    expect(stateBadge(row("qwen3.5-2b-q4_k_m"), t).label).toBe("Prêt");
    expect(stateBadge(row("qwen3-asr-0.6b"), t).label).toBe("Prêt (non vérifiable)");
    expect(nbsp(stateBadge(row("nemotron-3.5-asr-streaming-0.6b"), t).label)).toBe("Incomplet (42 %)");
    const corrupt = { ...row("kyutai-stt-1b-en_fr"), local: { model_id: "k", size_on_disk: 1, state: { state: "corrupt", reason: "x" } } };
    expect(stateBadge(corrupt as ModelRow, t).tone).toBe("error");
  });

  it("counts what is left to download", () => {
    const present = row("qwen3.5-2b-q4_k_m");
    const partial = row("nemotron-3.5-asr-streaming-0.6b");
    expect(bytesToDownload(rows, [present.id])).toBe(0);
    const left = bytesToDownload(rows, [partial.id]);
    expect(left).toBeGreaterThan(0);
    expect(left).toBeLessThan(partial.size_bytes ?? 0);
    expect(bytesToDownload(rows, ["unknown"])).toBe(0);
  });

  it("lists the chosen models first", () => {
    const ids = ["qwen3.5-9b-q4_k_m", "kyutai-stt-1b-en_fr"];
    expect(visibleRows(rows, ids, false).map((r) => r.id)).toEqual(ids);
    const all = visibleRows(rows, ids, true);
    expect(all).toHaveLength(rows.length);
    expect(all.slice(0, 2).map((r) => r.id)).toEqual(ids);
  });

  it("explains errors in French", () => {
    const space = errorText(
      { kind: "insufficient_space", message: "not enough", needed_bytes: 3 * 1024 ** 3, available_bytes: 1024 ** 3 },
      t,
    );
    expect(nbsp(space.text)).toBe(
      "Pas assez de place sur le disque : il faut 3 Go, il reste 1 Go. Libérez de la place puis réessayez.",
    );
    expect(space.detail).toBe("Détail technique : not enough");
    expect(errorText({ kind: "http", message: "", http_status: 503 }, t).text).toMatch(/\(503\)/);
    expect(errorText({ kind: "network", message: "x" }, t).text).toMatch(/connexion Internet/);
    expect(errorText({ kind: "brand_new_kind", message: "" }, t)).toEqual({ text: "Erreur inattendue.", detail: null });
  });
});
