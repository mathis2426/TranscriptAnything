// Download order and labels of what the summaries need (runtime first).

import type { MissingModel } from "@/lib/summaryJob";

/** `1,4 Go` / `1.4 GB`, `350 Mo`. */
export function formatSize(mb: number | null | undefined, locale: "fr" | "en"): string | null {
  if (mb === null || mb === undefined || !Number.isFinite(mb) || mb <= 0) return null;
  const fr = locale === "fr";
  if (mb >= 1000) {
    const gb = (mb / 1000).toFixed(1);
    return `${fr ? gb.replace(".", ",") : gb} ${fr ? "Go" : "GB"}`;
  }
  return `${Math.round(mb)} ${fr ? "Mo" : "MB"}`;
}

/** The runtime (`llama-server`) before the models, without duplicates. */
export function downloadOrder(missing: readonly MissingModel[]): MissingModel[] {
  const seen = new Set<string>();
  const unique = missing.filter((m) => {
    if (seen.has(m.id)) return false;
    seen.add(m.id);
    return true;
  });
  return unique.sort((a, b) => Number(b.id === "llama-server") - Number(a.id === "llama-server"));
}
