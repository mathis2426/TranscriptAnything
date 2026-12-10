// Building blocks shared by the screens (UI v2, docs/design/maquette-v2):
// page frame, header with a back link, preview notice, empty state.

import { ChevronLeft, Eye, type LucideIcon } from "lucide-react";
import type { ReactNode } from "react";
import { Badge } from "@/components/ui/misc";
import type { MessageKey } from "@/i18n/messages";
import { useT } from "@/lib/preferences";
import { type NavId, hrefOf } from "@/lib/routes";
import { cn } from "@/lib/utils";

const NAV_LABEL: Record<NavId, MessageKey> = {
  home: "nav.home",
  projects: "nav.projects",
  library: "nav.library",
  settings: "nav.settings",
};

/** Centered page column. */
export function ScreenFrame({
  width = "narrow",
  className,
  children,
}: {
  /** narrow: 760 px content (mockup), medium ≈ 1024 px, wide ≈ 1280 px. */
  width?: "narrow" | "medium" | "wide";
  className?: string;
  children: ReactNode;
}) {
  return (
    <div
      className={cn(
        "mx-auto flex w-full flex-col gap-10 px-5 pt-8 pb-16 sm:px-8 md:px-10 md:pt-12",
        width === "narrow" && "max-w-[52.5rem]",
        width === "medium" && "max-w-[66rem]",
        width === "wide" && "max-w-[82rem]",
        className,
      )}
    >
      {children}
    </div>
  );
}

/** « ← Accueil »: link back to the sidebar entry a sub-screen belongs to. */
export function BackLink({ to, className }: { to: NavId; className?: string }) {
  const t = useT();
  return (
    <a
      href={hrefOf(to)}
      className={cn(
        "inline-flex min-h-11 w-fit items-center gap-1 rounded-full pr-4 pl-2 font-semibold text-soft-foreground no-underline transition-colors outline-none hover:bg-muted hover:text-foreground focus-visible:ring-[3px] focus-visible:ring-ring/50",
        className,
      )}
    >
      <ChevronLeft className="size-5" aria-hidden />
      <span className="sr-only">{t("common.back")} </span>
      {t(NAV_LABEL[to])}
    </a>
  );
}

export function ScreenHeader({
  title,
  subtitle,
  actions,
  back,
  badge,
}: {
  title: string;
  subtitle?: string;
  actions?: ReactNode;
  /** Back link target, for the screens below a sidebar entry. */
  back?: NavId;
  badge?: ReactNode;
}) {
  return (
    <header className="flex flex-col gap-3">
      {back && <BackLink to={back} className="-ml-2" />}
      <div className="flex flex-wrap items-end justify-between gap-x-6 gap-y-4">
        <div className="min-w-0 space-y-2">
          <div className="flex flex-wrap items-center gap-3">
            <h1 className="text-[1.75rem] leading-tight font-bold tracking-[-0.01em]">{title}</h1>
            {badge}
          </div>
          {subtitle && <p className="max-w-prose text-[15px] leading-relaxed text-muted-foreground">{subtitle}</p>}
        </div>
        {actions && <div className="flex flex-wrap items-center gap-2">{actions}</div>}
      </div>
    </header>
  );
}

/** « Aperçu — bientôt disponible »: marks a screen whose engine is not wired yet. */
export function PreviewBadge() {
  const t = useT();
  return (
    <Badge variant="preview" className="py-1 text-[13px]">
      <Eye aria-hidden />
      {t("preview.badge")}
    </Badge>
  );
}

/** Explanation shown at the top of a preview screen. */
export function PreviewNotice({ children, className }: { children: ReactNode; className?: string }) {
  return (
    <div
      role="note"
      className={cn(
        "flex flex-col gap-2 rounded-lg bg-primary-soft px-5 py-4 text-[15px] leading-relaxed text-foreground",
        className,
      )}
    >
      {children}
    </div>
  );
}

/** Placeholder for a screen that is not implemented yet. */
export function EmptyState({
  icon: Icon,
  title,
  description,
  phase,
  back,
  children,
}: {
  icon: LucideIcon;
  title: string;
  description: string;
  phase: number;
  back?: NavId;
  children?: ReactNode;
}) {
  const t = useT();
  return (
    <ScreenFrame>
      <ScreenHeader title={title} back={back} />
      <div className="flex flex-col items-center gap-5 rounded-2xl bg-surface px-6 py-14 text-center">
        <div className="flex size-16 items-center justify-center rounded-full bg-card shadow-soft">
          <Icon className="size-7 text-primary" strokeWidth={1.7} aria-hidden />
        </div>
        <Badge variant="outline">{t("empty.comingIn", { phase })}</Badge>
        <p className="max-w-md text-[15px] leading-relaxed text-soft-foreground">{description}</p>
        {children}
      </div>
    </ScreenFrame>
  );
}
