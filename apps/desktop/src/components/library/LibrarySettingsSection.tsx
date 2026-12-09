// Réglages → Bibliothèque: « Enregistrer mes dictées dans la bibliothèque »
// (stored by the Rust side, read when a live dictation ends).

import { useEffect, useState } from "react";
import { toast } from "sonner";
import { Card, Label } from "@/components/ui/misc";
import { Switch } from "@/components/ui/switch";
import { errorMessage, libraryApi } from "@/lib/libraryApi";
import { useT } from "@/lib/preferences";
import type { LibrarySettings } from "@/types/library";

export function LibrarySettingsSection() {
  const t = useT();
  const [settings, setSettings] = useState<LibrarySettings | null>(null);

  useEffect(() => {
    let cancelled = false;
    libraryApi
      .settings()
      .then((s) => !cancelled && setSettings(s))
      .catch((e) => toast.error(errorMessage(e)));
    return () => {
      cancelled = true;
    };
  }, []);

  const toggle = async (save_dictations: boolean) => {
    const previous = settings;
    setSettings({ save_dictations });
    try {
      setSettings(await libraryApi.setSettings({ save_dictations }));
    } catch (e) {
      setSettings(previous);
      toast.error(errorMessage(e));
    }
  };

  return (
    <section aria-labelledby="settings-library" className="flex flex-col gap-3">
      <h2 id="settings-library" className="text-lg font-bold">
        {t("settings.library")}
      </h2>
      <Card className="p-0">
        <div className="flex items-center justify-between gap-x-6 gap-y-3 px-6 py-5">
          <div className="space-y-1">
            <Label htmlFor="settings-save-dictations" className="text-[15px]">
              {t("settings.saveDictations")}
            </Label>
            <p className="text-sm text-muted-foreground">{t("settings.saveDictationsHint")}</p>
          </div>
          <Switch
            id="settings-save-dictations"
            checked={settings?.save_dictations ?? true}
            disabled={settings === null}
            onCheckedChange={toggle}
          />
        </div>
      </Card>
    </section>
  );
}
