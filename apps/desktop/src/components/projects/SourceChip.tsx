// A source citation of a project report: a video moment opens the
// transcript at that time, a document its summary, a web page the browser.

import { ExternalLink } from "lucide-react";
import { chipLabel, refTarget } from "@/lib/projectView";
import { cn } from "@/lib/utils";
import type { ProjectSource, SourceRef } from "@/types/projects";

export function SourceChip({
  sref,
  sources,
  label,
  className,
}: {
  sref: SourceRef;
  sources: readonly ProjectSource[];
  /** Text of the chip (default: short title and place). */
  label?: string;
  className?: string;
}) {
  const target = refTarget(sref, sources);
  const text = label ?? chipLabel(sref, sources);
  const classes = cn(
    "inline-flex max-w-full items-center gap-1 rounded-full bg-primary-soft px-2.5 py-0.5 text-[13px] font-semibold text-primary no-underline hover:underline",
    className,
  );
  if (target?.kind === "app") {
    return (
      <a href={target.href} className={classes}>
        <span className="truncate">{text}</span>
      </a>
    );
  }
  if (target?.kind === "external") {
    return (
      <button
        type="button"
        className={classes}
        onClick={() =>
          void import("@tauri-apps/plugin-opener")
            .then(({ openUrl }) => openUrl(target.url))
            .catch(() => window.open(target.url, "_blank", "noopener"))
        }
      >
        <span className="truncate">{text}</span>
        <ExternalLink className="size-3 shrink-0" aria-hidden />
      </button>
    );
  }
  return <span className={cn(classes, "hover:no-underline")}>{text}</span>;
}
