// Strings of the summary readiness notice (SummaryReadiness.tsx) and of the
// waiting summary. Kept apart from messages.ts to limit merge conflicts.

export const readinessFr = {
  "readiness.title": "Le résumé a besoin de l'IA locale",
  "readiness.body": "Le résumé a besoin de {items}. Téléchargez-les une fois : ensuite tout se fait sur cet ordinateur, sans Internet.",
  "readiness.item": "{name} (≈ {size})",
  "readiness.download": "Télécharger",
  "readiness.downloading": "Téléchargement de {name}… {percent} %",
  "readiness.done": "Prêt : les résumés en attente démarrent.",
  "readiness.error": "Le téléchargement a échoué : {error}",
  "readiness.and": " et ",
  "summary.queued": "Résumé en attente : il démarrera dès que l'IA locale sera disponible.",
};

export const readinessEn: Record<keyof typeof readinessFr, string> = {
  "readiness.title": "Summaries need the local AI",
  "readiness.body": "Summaries need {items}. Download them once: everything then runs on this computer, offline.",
  "readiness.item": "{name} (≈ {size})",
  "readiness.download": "Download",
  "readiness.downloading": "Downloading {name}… {percent}%",
  "readiness.done": "Ready: the waiting summaries are starting.",
  "readiness.error": "The download failed: {error}",
  "readiness.and": " and ",
  "summary.queued": "Summary waiting: it will start as soon as the local AI is available.",
};
