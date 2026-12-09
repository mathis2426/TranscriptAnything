// « Modèles » screen: « Tester mon PC » (hardware + Léger / Équilibré /
// Qualité proposals), choice of a configuration, then the models list with
// verified downloads. Nothing touches the network except a download the user
// clicked.

import { Gauge, Loader2, RefreshCw } from "lucide-react";
import { useCallback, useEffect, useId, useMemo, useState } from "react";
import { toast } from "sonner";
import { ConfigurationCard } from "@/components/models/ConfigurationCard";
import { HardwareSummary } from "@/components/models/HardwareSummary";
import { type BusyKind, ModelList } from "@/components/models/ModelList";
import { Button } from "@/components/ui/button";
import { Badge, Card, Label } from "@/components/ui/misc";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Switch } from "@/components/ui/switch";
import {
  bytesToDownload,
  configurationViews,
  errorText,
  formatBytes,
  formatDate,
  machineWarnings,
  recommendedTier,
  visibleRows,
} from "@/lib/labView";
import { type DownloadEntry, toModelError, useDownloads } from "@/lib/modelDownloads";
import { downloadStore, modelsApi } from "@/lib/modelsApi";
import { usePreferences, useT } from "@/lib/preferences";
import type { LanguageProfile, LanguageProfileKind } from "@/types/core";
import type { LabState, ModelError, ModelRow, ModelsOverview } from "@/types/models";
import { ScreenHeader } from "./EmptyState";

const PROFILE_KINDS: LanguageProfileKind[] = ["fr_en_mixed", "french", "english", "other"];

function profileFromKind(kind: LanguageProfileKind): LanguageProfile {
  return kind === "other" ? { kind, lang: null } : { kind };
}

export function ModelsScreen() {
  const t = useT();
  const { locale } = usePreferences();
  const id = useId();

  const [profile, setProfile] = useState<LanguageProfile>({ kind: "fr_en_mixed" });
  const [lab, setLab] = useState<LabState>({ report: null, chosen: null });
  const [testing, setTesting] = useState(false);
  const [testError, setTestError] = useState<string | null>(null);
  const [choosing, setChoosing] = useState(false);
  const [overview, setOverview] = useState<ModelsOverview | null>(null);
  const [overviewError, setOverviewError] = useState<ModelError | null>(null);
  const [showAll, setShowAll] = useState(false);
  const [liveIds, setLiveIds] = useState<string[]>([]);
  const [busy, setBusy] = useState<Record<string, BusyKind>>({});
  const [errors, setErrors] = useState<Record<string, ModelError>>({});
  const downloads = useDownloads(downloadStore);

  const refresh = useCallback(async () => {
    try {
      const ov = await modelsApi.overview();
      setOverview(ov);
      setOverviewError(null);
      // A download started before a page reload is still running.
      for (const row of ov.models) {
        if (row.job === "download") downloadStore.dispatch({ type: "sync", modelId: row.id });
      }
    } catch (e) {
      setOverviewError(toModelError(e));
    }
  }, []);

  useEffect(() => {
    modelsApi
      .labState()
      .then((state) => {
        setLab(state);
        const p = state.report?.profile;
        if (p && typeof p.kind === "string") setProfile(p);
      })
      .catch((e: unknown) => console.error("lab_state", e));
    void refresh();
  }, [refresh]);

  // Re-read the disk whenever a download ends (done, cancelled or failed).
  const ended = Object.entries(downloads)
    .filter(([, d]) => d.phase === "done" || d.phase === "cancelled" || d.phase === "error")
    .map(([k, d]) => `${k}:${d.phase}`)
    .join(",");
  useEffect(() => {
    if (ended) void refresh();
  }, [ended, refresh]);

  // Live dictation may need models outside the configuration (speech
  // detection, a stand-in for a model not supported live yet): list them too,
  // so the user never has to search the whole catalogue for them.
  const chosenProfile = lab.chosen?.profile;
  const hasChoice = lab.chosen !== null;
  useEffect(() => {
    if (!hasChoice) {
      setLiveIds([]);
      return;
    }
    let cancelled = false;
    modelsApi
      .liveModelIds(chosenProfile ?? profile)
      .then((ids) => !cancelled && setLiveIds(ids))
      .catch(() => !cancelled && setLiveIds([]));
    return () => {
      cancelled = true;
    };
    // `profile` only matters when the saved choice has none.
  }, [hasChoice, chosenProfile?.kind, lab.chosen?.tier]);

  const views = useMemo(() => configurationViews(lab.report?.configurations, t), [lab.report, t]);
  const highlighted = recommendedTier(views);
  const configIds = lab.chosen?.models.map((m) => m.model_id) ?? [];
  const liveExtra = liveIds.filter((m) => !configIds.includes(m));
  const chosenIds = [...configIds, ...liveExtra];
  const rows = overview ? visibleRows(overview.models, chosenIds, showAll || chosenIds.length === 0) : [];
  const profileChanged = lab.report?.profile !== undefined && lab.report.profile.kind !== profile.kind;

  const testPc = async () => {
    setTesting(true);
    setTestError(null);
    try {
      const report = await modelsApi.testPc(profile);
      setLab((prev) => ({ ...prev, report }));
    } catch (e) {
      setTestError(typeof e === "string" ? e : toModelError(e).message);
    } finally {
      setTesting(false);
    }
  };

  const choose = async (tier: string, label: string) => {
    setChoosing(true);
    try {
      const chosen = await modelsApi.chooseConfiguration(tier);
      setLab((prev) => ({ ...prev, chosen }));
      setShowAll(false);
      toast.success(t("lab.chosenToast", { tier: label }), { description: t("lab.chosenToastDetail") });
    } catch (e) {
      toast.error(t("lab.chooseError"), { description: typeof e === "string" ? e : toModelError(e).message });
    } finally {
      setChoosing(false);
    }
  };

  const clearError = (modelId: string) =>
    setErrors((prev) => {
      const { [modelId]: _, ...rest } = prev;
      return rest;
    });

  const download = (row: ModelRow) => {
    clearError(row.id);
    downloadStore.start(row.id, (entry: DownloadEntry) => {
      if (entry.phase === "done") {
        toast.success(t("models.done", { name: row.name }), {
          description: entry.resumed ? t("models.doneResumed") : undefined,
        });
      }
    });
  };

  const runBusy = async (row: ModelRow, kind: BusyKind, action: () => Promise<void>) => {
    clearError(row.id);
    setBusy((prev) => ({ ...prev, [row.id]: kind }));
    try {
      await action();
    } catch (e) {
      const err = toModelError(e);
      if (err.kind !== "cancelled") setErrors((prev) => ({ ...prev, [row.id]: err }));
    } finally {
      setBusy(({ [row.id]: _, ...rest }) => rest);
      void refresh();
    }
  };

  const verify = (row: ModelRow) =>
    runBusy(row, "verify", async () => {
      const status = await modelsApi.verify(row.id);
      const s = status.state;
      if (s.state === "present") {
        toast.success(t(s.verified ? "models.verifyOk" : "models.verifyUnverified", { name: row.name }));
      } else if (s.state === "corrupt") {
        toast.error(t("models.verifyCorrupt", { name: row.name, reason: s.reason }));
      } else {
        toast.warning(t("models.verifyIncomplete", { name: row.name }));
      }
    });

  const remove = (row: ModelRow) =>
    runBusy(row, "delete", async () => {
      await modelsApi.remove(row.id);
      downloadStore.dispatch({ type: "clear", modelId: row.id });
      toast.success(t("models.deleted", { name: row.name }));
    });

  const cancel = (row: ModelRow) => {
    if (busy[row.id] === "verify") void modelsApi.cancel(row.id);
    else downloadStore.cancel(row.id);
  };

  const openUrl = (url: string) => {
    modelsApi.openUrl(url).catch((e: unknown) => console.error("open url", e));
  };

  const chosenView = views.find((v) => v.tier === lab.chosen?.tier);
  const overviewErr = overviewError ? errorText(overviewError, t, locale) : null;

  return (
    <div className="flex flex-col gap-8 p-8">
      <ScreenHeader title={t("models.title")} subtitle={t("models.subtitle")} />
      {modelsApi.demo && (
        <p className="-mt-4 text-xs text-muted-foreground">
          <Badge variant="outline">{t("models.demo")}</Badge>
        </p>
      )}

      {/* ------------------------------------------------- Tester mon PC */}
      <section aria-labelledby={`${id}-lab`} className="flex flex-col gap-4">
        <div className="flex flex-wrap items-end justify-between gap-4">
          <div className="space-y-1">
            <h2 id={`${id}-lab`} className="font-serif text-xl font-semibold tracking-tight">
              {t("lab.title")}
            </h2>
            <p className="max-w-prose text-sm text-muted-foreground">{t("lab.intro")}</p>
          </div>
          <div className="flex flex-wrap items-end gap-3">
            <div className="w-56 space-y-1.5">
              <Label htmlFor={`${id}-profile`}>{t("lab.profile")}</Label>
              <Select
                value={profile.kind}
                onValueChange={(k) => setProfile(profileFromKind(k as LanguageProfileKind))}
                disabled={testing}
              >
                <SelectTrigger id={`${id}-profile`}>
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {PROFILE_KINDS.map((k) => (
                    <SelectItem key={k} value={k}>
                      {t(`controls.profile.${k}`)}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </div>
            <Button onClick={testPc} disabled={testing}>
              {testing ? <Loader2 className="animate-spin" aria-hidden /> : <Gauge aria-hidden />}
              {testing ? t("lab.running") : lab.report ? t("lab.rerun") : t("lab.run")}
            </Button>
          </div>
        </div>

        {testError && (
          <Card role="alert" className="border-destructive/40 bg-destructive/5 p-4 text-sm">
            <p className="font-medium text-destructive">{t("lab.error")}</p>
            <p className="text-muted-foreground">{testError}</p>
          </Card>
        )}

        {!lab.report ? (
          <p className="rounded-xl border border-dashed px-5 py-8 text-center text-sm text-muted-foreground">
            {t("lab.never")}
          </p>
        ) : (
          <>
            <p className="text-xs text-muted-foreground" aria-live="polite">
              {t("lab.testedAt", { date: formatDate(lab.report.tested_at, locale) })}
              {profileChanged && ` — ${t("lab.profileChanged")}`}
            </p>
            <HardwareSummary
              hardware={lab.report.hardware}
              budget={lab.report.budget}
              warnings={machineWarnings(views)}
            />
            <div className="space-y-1">
              <h3 className="font-serif text-base font-semibold tracking-tight">{t("lab.configs")}</h3>
              <p className="text-xs text-muted-foreground">{t("lab.configsHint")}</p>
            </div>
            <div className="grid gap-4 lg:grid-cols-3">
              {views.map((v) => (
                <ConfigurationCard
                  key={v.tier}
                  view={v}
                  highlighted={v.tier === highlighted}
                  chosen={lab.chosen?.tier === v.tier}
                  choosing={choosing}
                  toDownload={
                    overview
                      ? bytesToDownload(
                          overview.models,
                          v.models.map((m) => m.modelId),
                        )
                      : null
                  }
                  onChoose={() => choose(v.tier, v.label)}
                />
              ))}
            </div>
          </>
        )}
      </section>

      {/* ------------------------------------------------------- Models */}
      <section aria-labelledby={`${id}-models`} className="flex flex-col gap-4">
        <div className="flex flex-wrap items-end justify-between gap-4">
          <div className="space-y-1">
            <h2 id={`${id}-models`} className="font-serif text-xl font-semibold tracking-tight">
              {lab.chosen
                ? t("models.listChosen", { tier: chosenView?.label ?? lab.chosen.tier })
                : t("models.list")}
            </h2>
            {overview && (
              <p className="text-xs break-all text-muted-foreground">
                {t("models.dir", { path: overview.models_dir.path })}
                {overview.models_dir.from_env && ` ${t("models.dirEnv")}`}
                {overview.disk_free_bytes !== null &&
                  ` · ${t("models.diskFree", { free: formatBytes(overview.disk_free_bytes, locale) })}`}
              </p>
            )}
          </div>
          <div className="flex items-center gap-4">
            {chosenIds.length > 0 && (
              <div className="flex items-center gap-2">
                <Switch id={`${id}-all`} checked={showAll} onCheckedChange={setShowAll} />
                <Label htmlFor={`${id}-all`}>{t("models.showAll")}</Label>
              </div>
            )}
            <Button variant="ghost" size="sm" onClick={() => void refresh()}>
              <RefreshCw aria-hidden />
              {t("models.reload")}
            </Button>
          </div>
        </div>

        {!lab.chosen && <p className="text-sm text-muted-foreground">{t("models.listNoChoice")}</p>}
        {lab.chosen && liveExtra.length > 0 && (
          <p className="text-sm text-muted-foreground">{t("models.liveExtra")}</p>
        )}

        {overviewErr && (
          <Card role="alert" className="border-destructive/40 bg-destructive/5 p-4 text-sm">
            <p className="font-medium text-destructive">{t("models.loadError")}</p>
            <p className="text-muted-foreground">{overviewErr.text}</p>
            {overviewErr.detail && <p className="text-xs text-muted-foreground">{overviewErr.detail}</p>}
          </Card>
        )}

        {overview && (
          <ModelList
            rows={rows}
            chosenIds={chosenIds}
            downloads={downloads}
            busy={busy}
            errors={errors}
            diskFreeBytes={overview.disk_free_bytes}
            onDownload={download}
            onCancel={cancel}
            onVerify={verify}
            onDelete={remove}
            onOpenUrl={openUrl}
          />
        )}
      </section>
    </div>
  );
}
