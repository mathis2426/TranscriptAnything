// Models list: local state, licence, size and the Télécharger / Annuler /
// Vérifier / Supprimer actions, with live download progress.

import { Download, ExternalLink, Loader2, Pause, RotateCw, ShieldCheck, Trash2, TriangleAlert } from "lucide-react";
import { useState } from "react";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { Button } from "@/components/ui/button";
import { Badge } from "@/components/ui/misc";
import { Progress } from "@/components/ui/progress";
import {
  type StateTone,
  errorText,
  formatBytes,
  formatDuration,
  partialFraction,
  stateBadge,
} from "@/lib/labView";
import { type DownloadEntry, IDLE, etaSeconds, isActive } from "@/lib/modelDownloads";
import { usePreferences, useT } from "@/lib/preferences";
import { cn } from "@/lib/utils";
import type { ModelError, ModelRow } from "@/types/models";

export type BusyKind = "verify" | "delete";

export interface ModelListProps {
  rows: ModelRow[];
  /** Models of the chosen configuration (marked in the list). */
  chosenIds: string[];
  downloads: Readonly<Record<string, DownloadEntry>>;
  busy: Readonly<Record<string, BusyKind>>;
  /** Last error of a verify / delete, per model. */
  errors: Readonly<Record<string, ModelError>>;
  diskFreeBytes: number | null;
  onDownload(row: ModelRow): void;
  onCancel(row: ModelRow): void;
  onVerify(row: ModelRow): void;
  onDelete(row: ModelRow): void;
  onOpenUrl(url: string): void;
}

const TONE: Record<StateTone, string> = {
  muted: "text-muted-foreground",
  progress: "border-transparent bg-amber-soft text-amber",
  ok: "border-transparent bg-cleaned-soft text-cleaned",
  warn: "border-transparent bg-amber-soft text-amber",
  error: "border-transparent bg-recording-soft text-recording",
};

export function ModelList(props: ModelListProps) {
  const [licenceFor, setLicenceFor] = useState<ModelRow | null>(null);
  const [deleteFor, setDeleteFor] = useState<ModelRow | null>(null);
  const t = useT();
  const { locale } = usePreferences();

  const usage = (row: ModelRow) =>
    row.commercial_use ? t("models.licenseCommercial") : t("models.licenseNonCommercial");
  const size = (row: ModelRow) =>
    row.size_bytes === null
      ? t("models.sizeUnknown")
      : row.size_is_estimate
        ? t("models.sizeEstimate", { size: formatBytes(row.size_bytes, locale) })
        : formatBytes(row.size_bytes, locale);

  return (
    <>
      <ul className="divide-y overflow-hidden rounded-2xl border border-transparent bg-card shadow-soft dark:border-border/70">
        {props.rows.map((row) => (
          <ModelItem
            key={row.id}
            row={row}
            inConfig={props.chosenIds.includes(row.id)}
            entry={props.downloads[row.id] ?? IDLE}
            busy={props.busy[row.id]}
            error={props.errors[row.id]}
            diskFreeBytes={props.diskFreeBytes}
            sizeText={size(row)}
            usage={usage(row)}
            onDownload={() => {
              // First download: show the licence before anything is fetched.
              if (row.local.state.state === "absent" && (props.downloads[row.id] ?? IDLE).phase === "idle") {
                setLicenceFor(row);
              } else {
                props.onDownload(row);
              }
            }}
            onCancel={() => props.onCancel(row)}
            onVerify={() => props.onVerify(row)}
            onDelete={() => setDeleteFor(row)}
            onOpenUrl={props.onOpenUrl}
          />
        ))}
      </ul>

      <AlertDialog open={licenceFor !== null} onOpenChange={(open) => !open && setLicenceFor(null)}>
        {licenceFor && (
          <AlertDialogContent>
            <AlertDialogHeader>
              <AlertDialogTitle>{t("models.licenseDialog.title", { name: licenceFor.name })}</AlertDialogTitle>
              <AlertDialogDescription>
                {t("models.licenseDialog.body", { license: licenceFor.license, usage: usage(licenceFor) })}
              </AlertDialogDescription>
            </AlertDialogHeader>
            <div className="space-y-2 text-sm">
              {licenceFor.attribution && (
                <p className="text-muted-foreground">
                  {t("models.licenseDialog.attribution", { attribution: licenceFor.attribution })}
                </p>
              )}
              {licenceFor.license_url && (
                <Button
                  variant="link"
                  className="h-auto px-0 has-[>svg]:px-0"
                  onClick={() => licenceFor.license_url && props.onOpenUrl(licenceFor.license_url)}
                >
                  <ExternalLink aria-hidden />
                  {t("models.licenseLink")}
                </Button>
              )}
              <p>{t("models.licenseDialog.size", { size: size(licenceFor) })}</p>
              <p className="text-xs text-muted-foreground">{t("models.licenseDialog.network")}</p>
            </div>
            <AlertDialogFooter>
              <AlertDialogCancel>{t("common.cancel")}</AlertDialogCancel>
              <AlertDialogAction onClick={() => props.onDownload(licenceFor)}>
                <Download aria-hidden />
                {t("models.licenseDialog.confirm")}
              </AlertDialogAction>
            </AlertDialogFooter>
          </AlertDialogContent>
        )}
      </AlertDialog>

      <AlertDialog open={deleteFor !== null} onOpenChange={(open) => !open && setDeleteFor(null)}>
        {deleteFor && (
          <AlertDialogContent>
            <AlertDialogHeader>
              <AlertDialogTitle>{t("models.confirmDelete.title", { name: deleteFor.name })}</AlertDialogTitle>
              <AlertDialogDescription>
                {t("models.confirmDelete.body", { size: formatBytes(deleteFor.local.size_on_disk, locale) })}
              </AlertDialogDescription>
            </AlertDialogHeader>
            <AlertDialogFooter>
              <AlertDialogCancel>{t("common.cancel")}</AlertDialogCancel>
              <AlertDialogAction variant="destructive" onClick={() => props.onDelete(deleteFor)}>
                <Trash2 aria-hidden />
                {t("models.delete")}
              </AlertDialogAction>
            </AlertDialogFooter>
          </AlertDialogContent>
        )}
      </AlertDialog>
    </>
  );
}

interface ModelItemProps {
  row: ModelRow;
  inConfig: boolean;
  entry: DownloadEntry;
  busy: BusyKind | undefined;
  error: ModelError | undefined;
  diskFreeBytes: number | null;
  sizeText: string;
  usage: string;
  onDownload(): void;
  onCancel(): void;
  onVerify(): void;
  onDelete(): void;
  onOpenUrl(url: string): void;
}

function ModelItem({
  row,
  inConfig,
  entry,
  busy,
  error,
  diskFreeBytes,
  sizeText,
  usage,
  onDownload,
  onCancel,
  onVerify,
  onDelete,
  onOpenUrl,
}: ModelItemProps) {
  const t = useT();
  const { locale } = usePreferences();
  const active = isActive(entry);
  const state = row.local.state.state;
  const badge = active ? { label: t("state.downloading"), tone: "progress" as const } : stateBadge(row, t);
  const p = entry.progress;
  const fraction = p?.fraction ?? partialFraction(row.local.state, row.size_bytes);
  const showProgress = active || entry.phase === "cancelled";
  const eta = etaSeconds(p);
  const shownError = entry.phase === "error" ? entry.error : (error ?? null);
  const err = shownError ? errorText(shownError, t, locale) : null;
  const remaining =
    row.size_bytes === null
      ? 0
      : row.size_bytes - (row.local.state.state === "partial" ? row.local.state.downloaded_bytes : 0);
  const lowDisk = state !== "present" && diskFreeBytes !== null && remaining > diskFreeBytes;
  const canDownload = row.downloadable && state !== "present" && !active && !busy;
  const resume = state === "partial" || entry.phase === "cancelled";

  return (
    <li className="flex flex-col gap-3 px-6 py-5 sm:flex-row sm:items-start" aria-label={row.name}>
      <div className="min-w-0 flex-1 space-y-1.5">
        <div className="flex flex-wrap items-center gap-2">
          <p className="font-bold">{row.name}</p>
          <Badge variant="outline" className={TONE[badge.tone]}>
            {badge.label}
          </Badge>
          {inConfig && <Badge variant="secondary">{t("models.inConfig")}</Badge>}
        </div>
        <p className="flex flex-wrap items-center gap-x-2 gap-y-0.5 text-xs text-muted-foreground">
          <span>{sizeText}</span>
          <span aria-hidden>·</span>
          <span>
            {t("models.license", { license: row.license })} — {usage}
            {!row.license_verified && ` (${t("models.licenseUnverified")})`}
          </span>
          {row.license_url && (
            <Button
              variant="link"
              size="sm"
              className="h-auto gap-1 px-0 text-xs has-[>svg]:px-0"
              onClick={() => row.license_url && onOpenUrl(row.license_url)}
            >
              <ExternalLink className="size-3" aria-hidden />
              {t("models.licenseLink")}
            </Button>
          )}
          {row.page_url && row.page_url !== row.license_url && (
            <Button
              variant="link"
              size="sm"
              className="h-auto gap-1 px-0 text-xs has-[>svg]:px-0"
              onClick={() => row.page_url && onOpenUrl(row.page_url)}
            >
              <ExternalLink className="size-3" aria-hidden />
              {t("models.page")}
            </Button>
          )}
        </p>
        {!row.downloadable && (
          <p className="text-xs text-muted-foreground">
            {t("models.notDownloadable")} {row.gated && t("models.gated")}
          </p>
        )}

        {showProgress && (
          <div className="space-y-1 pt-1">
            <Progress
              value={fraction === null ? null : fraction * 100}
              aria-label={row.name}
              className={cn(entry.phase === "cancelled" && "[&>[data-slot=progress-indicator]]:bg-muted-foreground/50")}
            />
            <p className="text-xs text-muted-foreground tabular-nums">
              {entry.phase === "cancelled"
                ? t("models.cancelled")
                : entry.phase === "starting"
                  ? t("models.starting")
                  : entry.phase === "cancelling"
                    ? t("models.cancelling")
                    : p
                      ? [
                          p.total !== null
                            ? t("models.progress", {
                                done: formatBytes(p.downloaded, locale),
                                total: formatBytes(p.total, locale),
                                speed: formatBytes(p.bytes_per_sec, locale),
                              })
                            : t("models.progressNoTotal", {
                                done: formatBytes(p.downloaded, locale),
                                speed: formatBytes(p.bytes_per_sec, locale),
                              }),
                          fraction !== null ? `${Math.floor(fraction * 100)} %` : null,
                          eta !== null && p.bytes_per_sec > 0 ? t("models.eta", { eta: formatDuration(eta) }) : null,
                          p.file_count > 1
                            ? t("models.fileOf", { index: p.file_index + 1, count: p.file_count })
                            : null,
                        ]
                          .filter(Boolean)
                          .join(" · ")
                      : t("models.starting")}
            </p>
          </div>
        )}

        {entry.phase === "done" && entry.unpinned && (
          <p className="text-xs text-muted-foreground">{t("models.doneUnpinned")}</p>
        )}
        {lowDisk && !active && !err && (
          <p className="flex items-center gap-1.5 text-xs text-destructive">
            <TriangleAlert className="size-3.5" aria-hidden />
            {t("models.diskWarning", {
              needed: formatBytes(remaining, locale),
              free: formatBytes(diskFreeBytes, locale),
            })}
          </p>
        )}
        {err && (
          <div role="alert" className="space-y-0.5 rounded-lg bg-recording-soft px-4 py-2.5 text-sm">
            <p className="flex gap-1.5 text-destructive">
              <TriangleAlert className="mt-0.5 size-4 shrink-0" aria-hidden />
              <span>{err.text}</span>
            </p>
            {err.detail && <p className="text-xs break-all text-muted-foreground">{err.detail}</p>}
          </div>
        )}
      </div>

      <div className="flex shrink-0 flex-wrap items-center gap-2 sm:justify-end">
        {active ? (
          <Button size="sm" variant="outline" onClick={onCancel} disabled={entry.phase === "cancelling"}>
            {entry.phase === "cancelling" ? <Loader2 className="animate-spin" aria-hidden /> : <Pause aria-hidden />}
            {t("models.cancel")}
          </Button>
        ) : (
          row.downloadable &&
          state !== "present" && (
            <Button size="sm" onClick={onDownload} disabled={!canDownload}>
              {resume ? <RotateCw aria-hidden /> : <Download aria-hidden />}
              {resume ? t("models.resume") : t("models.download")}
            </Button>
          )
        )}
        {busy === "verify" ? (
          <Button size="sm" variant="outline" onClick={onCancel}>
            <Loader2 className="animate-spin" aria-hidden />
            {t("models.verifying")}
          </Button>
        ) : (
          state === "present" && (
            <Button size="sm" variant="outline" onClick={onVerify} disabled={active || busy !== undefined}>
              <ShieldCheck aria-hidden />
              {t("models.verify")}
            </Button>
          )
        )}
        {state !== "absent" && (
          <Button
            size="sm"
            variant="ghost"
            onClick={onDelete}
            disabled={active || busy !== undefined}
            aria-label={`${t("models.delete")} ${row.name}`}
          >
            {busy === "delete" ? <Loader2 className="animate-spin" aria-hidden /> : <Trash2 aria-hidden />}
            {busy === "delete" ? t("models.deleting") : t("models.delete")}
          </Button>
        )}
      </div>
    </li>
  );
}
