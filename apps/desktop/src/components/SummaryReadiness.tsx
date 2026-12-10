// « Le résumé a besoin du moteur d'IA locale et du modèle … — Télécharger »:
// shown before an import or in a project when the local AI is missing.
// The download runs from here (runtime first); once it ends the app starts
// the waiting summaries on its own (`summary::on_model_downloaded`).

import { Download, LoaderCircle, Sparkles } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import { Button } from "@/components/ui/button";
import { Progress } from "@/components/ui/progress";
import { type DownloadEntry, useDownloads } from "@/lib/modelDownloads";
import { downloadStore } from "@/lib/modelsApi";
import { usePreferences, useT } from "@/lib/preferences";
import { downloadOrder, formatSize } from "@/lib/readiness";
import { type MissingModel, type SummaryApi, type SummaryAvailability, summaryApi } from "@/lib/summaryJob";

export function SummaryReadiness({
  api = summaryApi,
  missingHint,
}: {
  api?: SummaryApi;
  /** What the caller already knows is missing (project queue). */
  missingHint?: MissingModel[];
}) {
  const t = useT();
  const { locale } = usePreferences();
  const [availability, setAvailability] = useState<SummaryAvailability | null>(null);
  const [running, setRunning] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [done, setDone] = useState(false);
  const downloads = useDownloads(downloadStore);

  const check = useCallback(() => {
    api
      .availability()
      .then(setAvailability)
      .catch(() => undefined);
  }, [api]);
  useEffect(check, [check]);

  if (done && availability?.ready) {
    return (
      <p role="status" className="flex items-center gap-2 rounded-lg bg-cleaned-soft px-4 py-3 text-cleaned">
        <Sparkles className="size-4" aria-hidden />
        {t("readiness.done")}
      </p>
    );
  }
  if (availability === null || availability.ready) return null;
  const missing = downloadOrder(availability.missing.length > 0 ? availability.missing : (missingHint ?? []));
  if (missing.length === 0) {
    return availability.message ? <p className="text-sm text-soft-foreground">{availability.message}</p> : null;
  }
  const items = missing.map((m) => {
    const size = formatSize(m.size_mb, locale);
    return size ? t("readiness.item", { name: m.name, size }) : m.name;
  });

  const downloadAll = async () => {
    setError(null);
    for (const m of missing) {
      setRunning(m.name);
      const end = await new Promise<DownloadEntry>((resolve) => downloadStore.start(m.id, resolve));
      if (end.phase !== "done") {
        setRunning(null);
        setError(end.error?.message ?? end.phase);
        return;
      }
    }
    setRunning(null);
    setDone(true);
    check();
  };

  const current = running ? missing.find((m) => m.name === running) : undefined;
  const fraction = current ? (downloads[current.id]?.progress?.fraction ?? 0) : 0;

  return (
    <section
      aria-live="polite"
      className="flex flex-col items-start gap-3 rounded-2xl border border-amber/30 bg-amber-soft px-5 py-4"
    >
      <p className="font-bold">{t("readiness.title")}</p>
      <p className="text-[15px] leading-relaxed">{t("readiness.body", { items: items.join(t("readiness.and")) })}</p>
      {running ? (
        <div className="flex w-full flex-col gap-2">
          <p className="flex items-center gap-2 text-sm font-semibold">
            <LoaderCircle className="size-4 animate-spin" aria-hidden />
            {t("readiness.downloading", { name: running, percent: Math.round(fraction * 100) })}
          </p>
          <Progress value={Math.round(fraction * 100)} aria-label={running} />
        </div>
      ) : (
        <Button onClick={() => void downloadAll()}>
          <Download aria-hidden />
          {t("readiness.download")}
        </Button>
      )}
      {error && (
        <p role="alert" className="text-sm text-recording">
          {t("readiness.error", { error })}
        </p>
      )}
    </section>
  );
}
