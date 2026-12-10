// « Par source »: the summary and the ideas of each ready source, one
// section per source (the course sheet merges them, this keeps them apart).

import { Sparkles } from "lucide-react";
import { useEffect, useState } from "react";
import { Card } from "@/components/ui/misc";
import { useT } from "@/lib/preferences";
import { projectsApi } from "@/lib/projectsApi";
import type { ProjectSource, SourceNotes } from "@/types/projects";
import { Rich } from "./CourseView";
import { SourceChip } from "./SourceChip";

export function SourceNotesView({
  projectId,
  sources,
  revision,
}: {
  projectId: string;
  sources: readonly ProjectSource[];
  /** Changes when the project changes: loads again. */
  revision: unknown;
}) {
  const t = useT();
  const [notes, setNotes] = useState<SourceNotes[] | null>(null);
  useEffect(() => {
    let current = true;
    projectsApi
      .sourceNotes(projectId)
      .then((n) => current && setNotes(n))
      .catch(() => current && setNotes([]));
    return () => {
      current = false;
    };
  }, [projectId, revision]);

  if (notes === null) return null;
  if (notes.length === 0) {
    return (
      <div className="flex flex-col items-start gap-3 rounded-2xl bg-surface px-6 py-7">
        <Sparkles className="size-5 text-primary" aria-hidden />
        <p className="text-[15px] text-soft-foreground">{t("project.notes.empty")}</p>
      </div>
    );
  }
  return (
    <div className="flex flex-col gap-5">
      {notes.map((n) => (
        <Card key={n.source_id} className="flex flex-col gap-3 px-6 py-5">
          <h2 className="text-xl font-bold">{n.title}</h2>
          {n.overview && (
            <p className="leading-relaxed">
              <Rich text={n.overview} />
            </p>
          )}
          {n.themes.map((theme, i) => (
            <section key={i} className="flex flex-col gap-2">
              <h3 className="font-bold text-primary">{theme.title}</h3>
              <ul className="flex flex-col gap-2">
                {theme.points.map((p, j) => (
                  <li key={j} className="flex flex-col gap-1">
                    <p className="leading-relaxed">• {p.text}</p>
                    {p.refs.length > 0 && (
                      <div className="flex flex-wrap gap-1.5 pl-3">
                        {p.refs.map((r, k) => (
                          <SourceChip key={k} sref={r} sources={sources} />
                        ))}
                      </div>
                    )}
                  </li>
                ))}
              </ul>
            </section>
          ))}
        </Card>
      ))}
    </div>
  );
}
