// « Exporter »: one button, the format is picked in a menu, then the app
// asks where to save (native dialog, in Rust).

import { ChevronDown, Download } from "lucide-react";
import { useState } from "react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import type { MessageKey } from "@/i18n/messages";
import { errorMessage, libraryApi } from "@/lib/libraryApi";
import { usePreferences, useT } from "@/lib/preferences";
import { EXPORT_EXTENSION, EXPORT_FORMATS, type ExportFormat } from "@/types/library";

export function ExportMenu({ id, disabled }: { id: string; disabled?: boolean }) {
  const t = useT();
  const { locale } = usePreferences();
  const [busy, setBusy] = useState(false);

  const run = async (format: ExportFormat) => {
    setBusy(true);
    try {
      const path = await libraryApi.exportTo(id, format, { lang: locale });
      if (path) toast.success(t("transcript.exported", { path }));
    } catch (e) {
      toast.error(t("transcript.exportFailed", { error: errorMessage(e) }));
    } finally {
      setBusy(false);
    }
  };

  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <Button variant="secondary" disabled={disabled || busy}>
          <Download aria-hidden />
          {t("transcript.export")}
          <ChevronDown className="opacity-60" aria-hidden />
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end">
        <DropdownMenuLabel>{t("transcript.exportAs")}</DropdownMenuLabel>
        {EXPORT_FORMATS.map((f) => (
          <DropdownMenuItem key={f} onSelect={() => void run(f)}>
            <span className="flex-1">{t(`transcript.format.${f}` as MessageKey)}</span>
            <span className="text-xs text-muted-foreground tabular-nums">.{EXPORT_EXTENSION[f]}</span>
          </DropdownMenuItem>
        ))}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
