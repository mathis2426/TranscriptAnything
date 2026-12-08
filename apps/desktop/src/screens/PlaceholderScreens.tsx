import { Boxes, FileAudio, Import, LibraryBig, Link2, Users } from "lucide-react";
import { useT } from "@/lib/preferences";
import { EmptyState } from "./EmptyState";

// Phases from docs/04-plan-action.md.

export function LibraryScreen() {
  const t = useT();
  return <EmptyState icon={LibraryBig} title={t("library.title")} description={t("library.empty")} phase={2} />;
}

export function MeetingScreen() {
  const t = useT();
  return <EmptyState icon={Users} title={t("meeting.title")} description={t("meeting.empty")} phase={4} />;
}

export function ModelsScreen() {
  const t = useT();
  return <EmptyState icon={Boxes} title={t("models.title")} description={t("models.empty")} phase={2} />;
}

export function ImportScreen() {
  const t = useT();
  const sources = [
    { icon: FileAudio, title: t("import.file"), hint: t("import.fileHint") },
    { icon: Link2, title: t("import.url"), hint: t("import.urlHint") },
  ];
  return (
    <EmptyState icon={Import} title={t("import.title")} description={t("import.empty")} phase={2}>
      <div className="mt-2 grid w-full max-w-md grid-cols-2 gap-3">
        {sources.map(({ icon: Icon, title, hint }) => (
          <div
            key={title}
            aria-disabled
            className="flex flex-col items-start gap-1.5 rounded-lg border bg-card px-4 py-3 text-left opacity-60"
          >
            <Icon className="size-4 text-muted-foreground" />
            <span className="text-sm font-medium">{title}</span>
            <span className="text-xs text-muted-foreground">{hint}</span>
          </div>
        ))}
      </div>
    </EmptyState>
  );
}
