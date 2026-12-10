// « Envoyer vers Notion » of one library item (Compte rendu view): checks the
// connection and the parent page (chosen here if needed), then sends the
// Compte rendu — and, if ticked, the transcript with speakers and
// timestamps — on the user's click. A second send updates the same page.

import { LoaderCircle, Send } from "lucide-react";
import { useId, useState } from "react";
import { toast } from "sonner";
import { NotionPagePicker, openExternal } from "@/components/notion/NotionPagePicker";
import { Button } from "@/components/ui/button";
import { Dialog, DialogClose, DialogContent, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { errorMessage } from "@/lib/libraryApi";
import { type NotionStatus, notionApi } from "@/lib/notionApi";
import { usePreferences, useT } from "@/lib/preferences";
import { hrefOf } from "@/lib/routes";

export function NotionExportButton({ transcriptId, disabled }: { transcriptId: string; disabled?: boolean }) {
  const t = useT();
  const id = useId();
  const { locale } = usePreferences();
  const [open, setOpen] = useState(false);
  const [status, setStatus] = useState<NotionStatus | null>(null);
  const [sending, setSending] = useState(false);
  const [withTranscript, setWithTranscript] = useState(true);

  const openDialog = () => {
    setOpen(true);
    notionApi
      .status()
      .then(setStatus)
      .catch((e) => toast.error(errorMessage(e)));
  };

  const send = () => {
    setSending(true);
    notionApi
      .exportSummary(transcriptId, locale, withTranscript)
      .then((r) => {
        setOpen(false);
        toast.success(r.updated ? t("notion.updated") : t("notion.sent"), {
          action: { label: t("notion.open"), onClick: () => void openExternal(r.url) },
        });
      })
      .catch((e) => toast.error(errorMessage(e)))
      .finally(() => setSending(false));
  };

  return (
    <>
      <Button variant="outline" onClick={openDialog} disabled={disabled || sending}>
        {sending ? <LoaderCircle className="animate-spin" aria-hidden /> : <Send aria-hidden />}
        {t("notion.send")}
      </Button>
      <Dialog open={open} onOpenChange={(o) => !sending && setOpen(o)}>
        <DialogContent aria-describedby={undefined}>
          <DialogHeader>
            <DialogTitle>{t("notion.dialogTitle")}</DialogTitle>
          </DialogHeader>
          {status && !status.connected && (
            <div className="flex flex-col items-start gap-3">
              <p>{t("notion.setupFirst")}</p>
              <Button variant="secondary" asChild>
                <a href={hrefOf("settings")} onClick={() => setOpen(false)}>
                  {t("notion.setupLink")}
                </a>
              </Button>
            </div>
          )}
          {status?.connected && (
            <div className="flex flex-col gap-4">
              <p className="text-soft-foreground">{t("notion.dialogBody")}</p>
              {notionApi.demo && <p className="text-sm text-muted-foreground">{t("notion.demo")}</p>}
              <p>
                <span className="font-semibold">{t("notion.parent")} : </span>
                {status.parent?.title ?? t("notion.parentNone")}
              </p>
              {!status.parent && (
                <NotionPagePicker
                  onPick={(page) =>
                    void notionApi
                      .setParent(page)
                      .then(setStatus)
                      .catch((e) => toast.error(errorMessage(e)))
                  }
                />
              )}
              <div className="flex items-start gap-3">
                <input
                  id={`${id}-transcript`}
                  type="checkbox"
                  checked={withTranscript}
                  onChange={(e) => setWithTranscript(e.target.checked)}
                  aria-describedby={`${id}-transcript-hint`}
                  className="mt-1 size-4 shrink-0 accent-primary"
                />
                <div className="flex flex-col gap-1">
                  <label htmlFor={`${id}-transcript`} className="font-medium">
                    {t("notion.withTranscript")}
                  </label>
                  <p id={`${id}-transcript-hint`} className="text-sm text-muted-foreground">
                    {t("notion.withTranscriptHint")}
                  </p>
                </div>
              </div>
            </div>
          )}
          <DialogFooter>
            <DialogClose asChild>
              <Button type="button" variant="outline" disabled={sending}>
                {t("notion.cancel")}
              </Button>
            </DialogClose>
            <Button onClick={send} disabled={!status?.connected || !status.parent || sending}>
              {sending && <LoaderCircle className="animate-spin" aria-hidden />}
              {sending ? t("notion.sending") : t("notion.send")}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </>
  );
}
