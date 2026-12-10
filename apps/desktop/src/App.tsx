import { FolderKanban, House, LibraryBig, type LucideIcon, Settings, ShieldCheck } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { Toaster } from "sonner";
import type { MessageKey } from "@/i18n/messages";
import { PreferencesProvider, usePreferences, useT } from "@/lib/preferences";
import { NAV_IDS, type NavId, type ScreenId, hrefOf, navFor, screenFromHash } from "@/lib/routes";
import { cn } from "@/lib/utils";
import { DictationScreen } from "@/screens/DictationScreen";
import { HomeScreen } from "@/screens/HomeScreen";
import { ModelsScreen } from "@/screens/ModelsScreen";
import { ProjectScreen } from "@/screens/ProjectScreen";
import { ProjectsScreen } from "@/screens/ProjectsScreen";
import { ImportScreen } from "@/screens/ImportScreen";
import { LibraryScreen } from "@/screens/LibraryScreen";
import { MeetingScreen } from "@/screens/PlaceholderScreens";
import { SettingsScreen } from "@/screens/SettingsScreen";
import { TranscriptScreen } from "@/screens/TranscriptScreen";

const NAV: Record<NavId, { label: MessageKey; icon: LucideIcon }> = {
  home: { label: "nav.home", icon: House },
  projects: { label: "nav.projects", icon: FolderKanban },
  library: { label: "nav.library", icon: LibraryBig },
  settings: { label: "nav.settings", icon: Settings },
};

const SCREENS: Record<ScreenId, () => React.JSX.Element> = {
  home: HomeScreen,
  projects: ProjectsScreen,
  project: ProjectScreen,
  library: LibraryScreen,
  summary: TranscriptScreen,
  meeting: MeetingScreen,
  dictation: DictationScreen,
  import: ImportScreen,
  models: ModelsScreen,
  settings: SettingsScreen,
};

/** App mark of the mockup: three bars on a rounded square. */
function Logo({ className }: { className?: string }) {
  return (
    <svg viewBox="0 0 30 30" aria-hidden className={className}>
      <rect width="30" height="30" rx="10" className="fill-primary" />
      <path
        d="M11.5 12v6M15 9v12M18.5 12v6"
        className="stroke-primary-foreground"
        strokeWidth="2.2"
        strokeLinecap="round"
      />
    </svg>
  );
}

function Shell() {
  const t = useT();
  const { theme } = usePreferences();
  const [screen, setScreen] = useState<ScreenId>(() => screenFromHash(window.location.hash));
  const Screen = SCREENS[screen];
  const active = navFor(screen);
  const mainRef = useRef<HTMLElement>(null);

  useEffect(() => {
    const onHash = () => setScreen(screenFromHash(window.location.hash));
    window.addEventListener("hashchange", onHash);
    return () => window.removeEventListener("hashchange", onHash);
  }, []);

  // A new screen starts at the top.
  useEffect(() => {
    mainRef.current?.scrollTo({ top: 0 });
  }, [screen]);

  return (
    <>
      <div className="flex h-full flex-col md:grid md:grid-cols-[15rem_minmax(0,1fr)]">
        <aside className="flex shrink-0 items-center gap-3 border-b px-3 py-2 md:flex-col md:items-stretch md:gap-8 md:border-b-0 md:bg-sidebar md:px-4 md:py-7">
          <div className="flex items-center gap-2.5 md:px-2.5">
            <Logo className="size-7 shrink-0" />
            <span className="hidden text-[15px] font-bold sm:inline">{t("app.name")}</span>
          </div>
          <nav
            aria-label={t("nav.label")}
            className="ml-auto flex items-center gap-1 md:ml-0 md:flex-col md:items-stretch"
          >
            {NAV_IDS.map((id) => {
              const { label, icon: Icon } = NAV[id];
              const current = active === id;
              return (
                <a
                  key={id}
                  href={hrefOf(id)}
                  aria-current={current ? "page" : undefined}
                  className={cn(
                    "flex min-h-11 items-center gap-2 rounded-md px-3 text-[15px] no-underline transition-colors outline-none focus-visible:ring-[3px] focus-visible:ring-ring/50 md:gap-3",
                    current
                      ? "bg-muted font-bold text-foreground"
                      : "text-soft-foreground hover:bg-muted/60 hover:text-foreground",
                  )}
                >
                  <Icon className="size-[18px] shrink-0" strokeWidth={1.8} aria-hidden />
                  {t(label)}
                </a>
              );
            })}
          </nav>
          <p className="mt-auto hidden items-center gap-2 px-3 text-[13px] text-muted-foreground md:flex">
            <ShieldCheck className="size-4 shrink-0 text-cleaned" aria-hidden />
            {t("app.local")}
          </p>
        </aside>
        <main ref={mainRef} className="min-h-0 flex-1 overflow-y-auto">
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
