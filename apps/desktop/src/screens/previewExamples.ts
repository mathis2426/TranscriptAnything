// Example content of the Réunion / Compte rendu previews, taken from the
// mockup (docs/design/maquette-v2). Shown only inside screens marked
// « Aperçu — bientôt disponible »: nothing here comes from a real recording.

export const EXAMPLE_MEETING = {
  title: "Point hebdo produit",
  elapsed: "23:41",
  meta: "Aujourd'hui · 47 min · Camille, Yanis et 1 autre",
  lines: [
    {
      speaker: "Camille",
      tone: "primary",
      text: "Bon, côté roadmap, on doit push la feature d'export avant la deadline du 15. Yanis, tu peux me confirmer que le build Windows est prêt ?",
    },
    {
      speaker: "Yanis",
      tone: "amber",
      text: "Oui, la release candidate passe tous les tests. On se revoit mardi pour la démo.",
    },
    {
      speaker: "Intervenant 3",
      tone: "cleaned",
      text: "Pour le budget, je propose qu'on garde l'enveloppe actuelle et qu'on revoie le scope avec le board",
      provisional: "en fin de mois si les chiffres",
    },
  ],
  spotted: ["Pousser la feature d'export avant le 15", "Démo du build Windows mardi"],
  brief: [
    { text: "L'export sort " },
    { text: "avant le 15 décembre", strong: true },
    { text: ". Le build Windows est prêt, la démo est " },
    { text: "déplacée à mardi", strong: true },
    { text: ". Le budget ne change pas." },
  ],
  todo: [
    { task: "Pousser la feature d'export", who: "Camille · 15 déc." },
    { task: "Présenter la démo du build Windows", who: "Yanis · mardi" },
    { task: "Préparer le point budget avec le board", who: "Fin de mois" },
  ],
  decisions: [
    "Décision : sortie de l'export Markdown/DOCX avant le 15 décembre.",
    "Décision : enveloppe budgétaire actuelle conservée.",
    "Question : quels chiffres déclencheront la révision du périmètre ?",
  ],
  unclear: 2,
} as const;

export type ExampleTone = (typeof EXAMPLE_MEETING.lines)[number]["tone"];
