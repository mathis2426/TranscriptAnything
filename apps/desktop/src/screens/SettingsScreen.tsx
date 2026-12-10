import { ArrowRight, Boxes, Monitor, Moon, Sun } from "lucide-react";
import { LibrarySettingsSection } from "@/components/library/LibrarySettingsSection";
import { NotionSettingsSection } from "@/components/notion/NotionSettingsSection";
import { Card, Label, Separator } from "@/components/ui/misc";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Switch } from "@/components/ui/switch";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import type { Locale } from "@/i18n/messages";
import { type ThemeChoice, usePreferences, useT } from "@/lib/preferences";
import { hrefOf } from "@/lib/routes";
import { ScreenFrame, ScreenHeader } from "./EmptyState";

const LOCALE_NAMES: Record<Locale, string> = { fr: "Français", en: "English" };

export function SettingsScreen() {
  const t = useT();
  const prefs = usePreferences();
  return (
    <ScreenFrame>
      <ScreenHeader title={t("settings.title")} subtitle={t("settings.subtitle")} />

      <section aria-labelledby="settings-models" className="flex flex-col gap-3">
        <h2 id="settings-models" className="text-lg font-bold">
          {t("settings.models")}
        </h2>
        {/* « Modèles » lives under Réglages since the v2 navigation (#models). */}
        <a
          href={hrefOf("models")}
          className="group flex items-center gap-4 rounded-2xl border border-transparent bg-card px-5 py-5 text-foreground no-underline shadow-soft transition-shadow outline-none hover:text-foreground hover:shadow-float focus-visible:ring-[3px] focus-visible:ring-ring/50 dark:border-border/70"
        >
          <span className="flex size-12 shrink-0 items-center justify-center rounded-full bg-primary-soft text-primary">
            <Boxes className="size-5" strokeWidth={1.8} aria-hidden />
          </span>
          <span className="min-w-0 flex-1 space-y-1">
            <span className="block font-bold">{t("settings.modelsOpen")}</span>
            <span className="block text-sm leading-relaxed text-muted-foreground">{t("settings.modelsHint")}</span>
          </span>
          <ArrowRight
            className="size-5 shrink-0 text-soft-foreground transition-transform group-hover:translate-x-0.5 motion-reduce:transition-none"
            aria-hidden
          />
        </a>
      </section>

      <LibrarySettingsSection />

      <NotionSettingsSection />

      <section aria-labelledby="settings-appearance" className="flex flex-col gap-3">
        <h2 id="settings-appearance" className="text-lg font-bold">
          {t("settings.appearance")}
        </h2>
        <Card className="p-0">
          <Row label={t("settings.language")} htmlFor="settings-locale">
            <Select value={prefs.locale} onValueChange={(v) => prefs.setLocale(v as Locale)}>
              <SelectTrigger id="settings-locale" className="w-44">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {(Object.keys(LOCALE_NAMES) as Locale[]).map((l) => (
                  <SelectItem key={l} value={l}>
                    {LOCALE_NAMES[l]}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          </Row>
          <Separator />
          <Row label={t("settings.theme")}>
            <ToggleGroup
              type="single"
              value={prefs.theme}
              onValueChange={(v) => v && prefs.setTheme(v as ThemeChoice)}
              aria-label={t("settings.theme")}
            >
              <ToggleGroupItem value="system">
                <Monitor />
                {t("settings.theme.system")}
              </ToggleGroupItem>
              <ToggleGroupItem value="light">
                <Sun />
                {t("settings.theme.light")}
              </ToggleGroupItem>
              <ToggleGroupItem value="dark">
                <Moon />
                {t("settings.theme.dark")}
              </ToggleGroupItem>
            </ToggleGroup>
          </Row>
          <Separator />
          <Row label={t("settings.reduceMotion")} hint={t("settings.reduceMotionHint")} htmlFor="settings-motion">
            <Switch id="settings-motion" checked={prefs.reduceMotion} onCheckedChange={prefs.setReduceMotion} />
          </Row>
        </Card>
      </section>
    </ScreenFrame>
  );
}

function Row({
  label,
  hint,
  htmlFor,
  children,
}: {
  label: string;
  hint?: string;
  htmlFor?: string;
  children: React.ReactNode;
}) {
  return (
    <div className="flex flex-wrap items-center justify-between gap-x-6 gap-y-3 px-6 py-5">
      <div className="space-y-1">
        <Label htmlFor={htmlFor} className="text-[15px]">
          {label}
        </Label>
        {hint && <p className="text-sm text-muted-foreground">{hint}</p>}
      </div>
      {children}
    </div>
  );
}
