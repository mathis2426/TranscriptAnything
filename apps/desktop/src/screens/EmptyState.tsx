import type { LucideIcon } from "lucide-react";
import type { ReactNode } from "react";
import { Badge } from "@/components/ui/misc";
import { useT } from "@/lib/preferences";

export function ScreenHeader({ title, subtitle, actions }: { title: string; subtitle?: string; actions?: ReactNode }) {
  return (
    <header className="flex flex-wrap items-end justify-between gap-4">
      <div className="space-y-1">
        <h1 className="font-serif text-2xl font-semibold tracking-tight">{title}</h1>
        {subtitle && <p className="max-w-prose text-sm text-muted-foreground">{subtitle}</p>}
      </div>
      {actions && <div className="flex items-center gap-2">{actions}</div>}
    </header>
  );
}

/** Placeholder for a screen that is not implemented yet. */
export function EmptyState({
  icon: Icon,
  title,
  description,
  phase,
  children,
}: {
  icon: LucideIcon;
  title: string;
  description: string;
  phase: number;
  children?: ReactNode;
}) {
  const t = useT();
  return (
    <div className="flex h-full flex-col gap-6 p-8">
      <ScreenHeader title={title} />
      <div className="flex flex-1 flex-col items-center justify-center gap-4 rounded-xl border border-dashed px-6 py-16 text-center">
        <div className="flex size-12 items-center justify-center rounded-full bg-muted">
          <Icon className="size-5 text-muted-foreground" strokeWidth={1.75} />
        </div>
        <Badge variant="outline">{t("empty.comingIn", { phase })}</Badge>
        <p className="max-w-md text-sm leading-relaxed text-muted-foreground">{description}</p>
        {children}
      </div>
    </div>
  );
}
