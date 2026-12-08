import { Monitor, Moon, Sun } from "lucide-react";
import { Card, Label, Separator } from "@/components/ui/misc";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Switch } from "@/components/ui/switch";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import type { Locale } from "@/i18n/messages";
import { type ThemeChoice, usePreferences, useT } from "@/lib/preferences";
import { ScreenHeader } from "./EmptyState";

const LOCALE_NAMES: Record<Locale, string> = { fr: "Français", en: "English" };

export function SettingsScreen() {
  const t = useT();
  const prefs = usePreferences();
  return (
    <div className="flex h-full flex-col gap-6 p-8">
      <ScreenHeader title={t("settings.title")} subtitle={t("settings.subtitle")} />
      <Card className="max-w-xl divide-y-0 p-0">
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
    </div>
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
    <div className="flex items-center justify-between gap-6 px-5 py-4">
      <div className="space-y-1">
        <Label htmlFor={htmlFor}>{label}</Label>
        {hint && <p className="text-xs text-muted-foreground">{hint}</p>}
      </div>
      {children}
    </div>
  );
}
