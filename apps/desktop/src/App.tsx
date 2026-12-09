import {
  Boxes,
  Import,
  LibraryBig,
  type LucideIcon,
  Mic,
  Settings,
  ShieldCheck,
  Users,
} from "lucide-react";
import { useEffect, useState } from "react";
import { Toaster } from "sonner";
import type { MessageKey } from "@/i18n/messages";
import { PreferencesProvider, usePreferences, useT } from "@/lib/preferences";
import { cn } from "@/lib/utils";
import { DictationScreen } from "@/screens/DictationScreen";
import { ModelsScreen } from "@/screens/ModelsScreen";
import { ImportScreen, LibraryScreen, MeetingScreen } from "@/screens/PlaceholderScreens";
import { SettingsScreen } from "@/screens/SettingsScreen";

type ScreenId = "library" | "meeting" | "dictation" | "import" | "models" | "settings";

interface NavItem {
  id: ScreenId;
  label: MessageKey;
  icon: LucideIcon;
}

const NAV_WORK: NavItem[] = [
  { id: "library", label: "nav.library", icon: LibraryBig },
  { id: "meeting", label: "nav.meeting", icon: Users },
  { id: "dictation", label: "nav.dictation", icon: Mic },
  { id: "import", label: "nav.import", icon: Import },
];
const NAV_APP: NavItem[] = [
  { id: "models", label: "nav.models", icon: Boxes },
  { id: "settings", label: "nav.settings", icon: Settings },
];

const SCREENS: Record<ScreenId, () => React.JSX.Element> = {
  library: LibraryScreen,
  meeting: MeetingScreen,
  dictation: DictationScreen,
  import: ImportScreen,
  models: ModelsScreen,
  settings: SettingsScreen,
};

function initialScreen(): ScreenId {
  const hash = window.location.hash.slice(1);
  return hash in SCREENS ? (hash as ScreenId) : "dictation";
}

function Shell() {
  const t = useT();
  const { theme } = usePreferences();
  const [screen, setScreen] = useState<ScreenId>(initialScreen);
  const Screen = SCREENS[screen];

  useEffect(() => {
    const onHash = () => setScreen(initialScreen());
    window.addEventListener("hashchange", onHash);
    return () => window.removeEventListener("hashchange", onHash);
  }, []);

  const go = (id: ScreenId) => {
    setScreen(id);
    window.history.replaceState(null, "", `#${id}`);
  };

  const navGroup = (title: MessageKey, items: NavItem[]) => (
    <div className="space-y-1">
      <p className="px-3 pb-1 text-[11px] font-medium tracking-wider text-muted-foreground/80 uppercase">
        {t(title)}
      </p>
      {items.map(({ id, label, icon: Icon }) => (
        <button
          key={id}
          type="button"
          onClick={() => go(id)}
          aria-current={screen === id ? "page" : undefined}
          className={cn(
            "flex w-full items-center gap-2.5 rounded-md px-3 py-1.5 text-sm transition-colors outline-none focus-visible:ring-2 focus-visible:ring-ring/40",
            screen === id
              ? "bg-card font-medium text-foreground shadow-xs ring-1 ring-border"
              : "text-muted-foreground hover:bg-accent hover:text-foreground",
          )}
        >
          <Icon className="size-4" strokeWidth={screen === id ? 2.1 : 1.75} />
          {t(label)}
        </button>
      ))}
    </div>
  );

  return (
    <>
      <div className="grid h-full grid-cols-[14.5rem_minmax(0,1fr)]">
        <aside className="flex flex-col gap-6 border-r bg-sidebar px-3 py-5">
          <div className="flex items-center gap-2.5 px-3">
            <img src="/favicon.svg" alt="" className="size-7" />
            <div className="leading-tight">
              <p className="font-serif text-[15px] font-semibold tracking-tight">{t("app.name")}</p>
              <p className="text-[11px] text-muted-foreground">{t("app.tagline")}</p>
            </div>
          </div>
          <nav className="flex flex-1 flex-col gap-5" aria-label="Navigation">
            {navGroup("nav.sectionWork", NAV_WORK)}
            {navGroup("nav.sectionApp", NAV_APP)}
          </nav>
          <p className="flex items-center gap-2 px-3 text-xs text-muted-foreground">
            <ShieldCheck className="size-3.5 text-cleaned" />
            {t("app.local")}
          </p>
        </aside>
        <main className="min-h-0 overflow-y-auto">
          <Screen />
        </main>
      </div>
      <Toaster position="bottom-right" theme={theme} />
    </>
  );
}

export default function App() {
  return (
    <PreferencesProvider>
      <Shell />
    </PreferencesProvider>
  );
}
