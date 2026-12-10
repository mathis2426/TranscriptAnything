// Réglages → Intégrations: connect Notion (short guide, integration secret
// sent once to the keychain), choose the page that receives the reports.

import { CheckCircle2, ExternalLink, LoaderCircle } from "lucide-react";
import { useEffect, useId, useState } from "react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Card, Input, Label, Separator } from "@/components/ui/misc";
import { errorMessage } from "@/lib/libraryApi";
import { type NotionStatus, looksLikeToken, notionApi } from "@/lib/notionApi";
import { useT } from "@/lib/preferences";
import { NotionPagePicker, openExternal } from "./NotionPagePicker";

const INTEGRATIONS_URL = "https://www.notion.so/profile/integrations";

export function NotionSettingsSection() {
  const t = useT();
  const id = useId();
  const [status, setStatus] = useState<NotionStatus | null>(null);
  const [token, setToken] = useState("");
  const [busy, setBusy] = useState(false);
  const [choosing, setChoosing] = useState(false);

  useEffect(() => {
    notionApi
      .status()
      .then(setStatus)
      .catch(() => undefined);
  }, []);

  const connect = () => {
    setBusy(true);
    notionApi
      .connect(token)
      .then((s) => {
        setStatus(s);
        setToken("");
        setChoosing(s.parent === null);
        toast.success(t("notion.connectedToast"));
      })
      .catch((e) => toast.error(errorMessage(e)))
      .finally(() => setBusy(false));
  };

  return (
    <section aria-labelledby={`${id}-title`} className="flex flex-col gap-3">
      <h2 id={`${id}-title`} className="text-lg font-bold">
        {t("settings.integrations")}
      </h2>
      <Card className="flex flex-col gap-5 px-6 py-5">
        <div className="space-y-1">
          <p className="flex items-center gap-2 text-[15px] font-bold">
            {t("notion.title")}
            {status?.connected && <CheckCircle2 className="size-4 text-cleaned" aria-hidden />}
          </p>
          <p className="text-sm text-muted-foreground">{t("notion.hint")}</p>
          {notionApi.demo && <p className="text-sm text-muted-foreground">{t("notion.demo")}</p>}
        </div>

        {status?.connected ? (
          <>
            <div className="flex flex-wrap items-center justify-between gap-3">
              <p className="text-[15px]">
                {status.workspace ? t("notion.connectedAs", { workspace: status.workspace }) : t("notion.connected")}
              </p>
              <Button
                variant="outline"
                size="sm"
                onClick={() =>
                  void notionApi
                    .disconnect()
                    .then(setStatus)
                    .catch((e) => toast.error(errorMessage(e)))
                }
              >
                {t("notion.disconnect")}
              </Button>
            </div>
            <Separator />
            <div className="flex flex-wrap items-center justify-between gap-3">
              <div className="space-y-1">
                <p className="text-[15px] font-semibold">{t("notion.parent")}</p>
                <p className="text-sm text-muted-foreground">{status.parent?.title ?? t("notion.parentNone")}</p>
              </div>
              <Button variant="secondary" size="sm" onClick={() => setChoosing((c) => !c)} aria-expanded={choosing}>
                {t("notion.parentChoose")}
              </Button>
            </div>
            {choosing && (
              <NotionPagePicker
                selectedId={status.parent?.id}
                onPick={(page) =>
                  void notionApi
                    .setParent(page)
                    .then((s) => (setStatus(s), setChoosing(false)))
                    .catch((e) => toast.error(errorMessage(e)))
                }
              />
            )}
          </>
        ) : (
          <>
            <div className="flex flex-col gap-2">
              <p className="text-[15px] font-semibold">{t("notion.guideTitle")}</p>
              <ol className="flex list-decimal flex-col gap-1.5 pl-5 text-[15px] leading-relaxed">
                <li>{t("notion.guide1")}</li>
                <li>{t("notion.guide2")}</li>
                <li>{t("notion.guide3")}</li>
                <li>{t("notion.guide4")}</li>
              </ol>
              <Button variant="link" className="h-auto w-fit p-0" onClick={() => void openExternal(INTEGRATIONS_URL)}>
                {t("notion.openIntegrations")}
                <ExternalLink aria-hidden />
              </Button>
            </div>
            <form
              className="flex flex-col gap-2"
              onSubmit={(e) => {
                e.preventDefault();
                if (looksLikeToken(token) && !busy) connect();
              }}
            >
              <Label htmlFor={`${id}-token`}>{t("notion.token")}</Label>
              <div className="flex flex-wrap gap-2">
                <Input
                  id={`${id}-token`}
                  type="password"
                  autoComplete="off"
                  spellCheck={false}
                  value={token}
                  onChange={(e) => setToken(e.target.value)}
                  placeholder="ntn_…"
                  className="min-w-64 flex-1"
                />
                <Button type="submit" disabled={!looksLikeToken(token) || busy}>
                  {busy && <LoaderCircle className="animate-spin" aria-hidden />}
                  {busy ? t("notion.connecting") : t("notion.connect")}
                </Button>
              </div>
              <p className="text-sm text-muted-foreground">{t("notion.tokenHint")}</p>
            </form>
          </>
        )}
      </Card>
    </section>
  );
}
