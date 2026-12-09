// « Accueil » (docs/design/maquette-v2/Main.dc.html): one question, three big
// choices, then the three most recent transcripts.

import { ArrowDownToLine, type LucideIcon, Mic, Users } from "lucide-react";
import type { MessageKey } from "@/i18n/messages";
import { useT } from "@/lib/preferences";
import { type ScreenId, hrefOf } from "@/lib/routes";
import { cn } from "@/lib/utils";
import { ScreenFrame } from "./EmptyState";

interface Choice {
  screen: ScreenId;
  title: MessageKey;
  hint: MessageKey;
  icon: LucideIcon;
  /** Icon disc colours. */
  tone: string;
  /** The screen is still a preview (engine not wired yet). */
  soon?: boolean;
}

const CHOICES: Choice[] = [
  {
    screen: "meeting",
    title: "home.meeting",
    hint: "home.meetingHint",
    icon: Users,
    tone: "bg-primary-soft text-primary",
    soon: true,
  },
  {
    screen: "dictation",
    title: "home.dictation",
    hint: "home.dictationHint",
    icon: Mic,
    tone: "bg-amber-soft text-amber",
  },
  {
    screen: "import",
    title: "home.import",
    hint: "home.importHint",
    icon: ArrowDownToLine,
    tone: "bg-cleaned-soft text-cleaned",
    soon: true,
  },
];

export function HomeScreen() {
  const t = useT();
  return (
    <ScreenFrame className="gap-12 md:gap-14 md:pt-20">
      <header className="flex flex-col gap-2 text-center">
        <p className="text-base text-muted-foreground">{t("home.greeting")}</p>
        <h1 className="text-[1.875rem] leading-tight font-bold tracking-[-0.01em] sm:text-4xl">{t("home.title")}</h1>
      </header>

      <section aria-label={t("home.start")} className="grid grid-cols-[repeat(auto-fit,minmax(12.5rem,1fr))] gap-5">
        {CHOICES.map(({ screen, title, hint, icon: Icon, tone, soon }) => (
          <a
            key={screen}
            href={hrefOf(screen)}
            className="group relative flex flex-col items-center gap-3.5 rounded-2xl border border-transparent bg-card px-5 py-8 text-center text-foreground no-underline shadow-soft transition-[box-shadow,transform] outline-none hover:-translate-y-0.5 hover:text-foreground hover:shadow-float focus-visible:ring-[3px] focus-visible:ring-ring/50 motion-reduce:transition-none motion-reduce:hover:translate-y-0 dark:border-border/70"
          >
            {soon && (
              <span className="absolute top-3 right-3 rounded-full bg-muted px-2 py-0.5 text-xs font-semibold text-soft-foreground">
                {t("home.soon")}
              </span>
            )}
            <span className={cn("flex size-16 items-center justify-center rounded-full", tone)}>
              <Icon className="size-7" strokeWidth={1.7} aria-hidden />
            </span>
            <span className="text-lg font-bold">{t(title)}</span>
            <span className="text-sm leading-normal text-muted-foreground">{t(hint)}</span>
          </a>
        ))}
      </section>

      <section aria-labelledby="home-recent" className="flex flex-col gap-3">
        <div className="flex items-baseline justify-between gap-4">
          <h2 id="home-recent" className="text-lg font-bold">
            {t("home.recent")}
          </h2>
          <a
            href={hrefOf("library")}
            className="rounded-sm text-sm font-semibold text-primary no-underline outline-none hover:text-primary-hover hover:underline focus-visible:ring-[3px] focus-visible:ring-ring/50"
          >
            {t("home.seeAll")}
          </a>
        </div>
        {/* No transcript store yet (phase 2): an honest empty state. */}
        <p className="flex min-h-16 items-center rounded-lg bg-surface px-4 text-[15px] text-soft-foreground">
          {t("home.recentEmpty")}
        </p>
      </section>
    </ScreenFrame>
  );
}
