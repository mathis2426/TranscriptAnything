// Demo course sheets of the browser preview (no local AI there): the
// « UI UX design » project of the mockup, and a generic sheet for the
// projects created in the preview.

import type { Course, ProjectSource, SourceRef } from "@/types/projects";

const at = (source_id: string, t: number): SourceRef => ({ source_id, anchor: { kind: "time", t } });

/** The sheet of the mockup (`docs/design/maquette-synthese`). */
export function uiDesignCourse(premium: string, concepts: string): Course {
  return {
    tldr: [
      "Une app paraît **premium** par la façon dont elle gère les **erreurs**, pas par sa beauté.",
      "Une interface se comprend sans mode d'emploi quand chaque élément **montre ce qu'il fait** (signifiants, hiérarchie).",
      "Espace, typographie et couleurs servent d'abord la **lisibilité** : moins, mais mieux réglé.",
    ],
    map: {
      center: "Qualité perçue",
      notions: [
        { label: "Gestion des erreurs", chapter: "erreurs", essential: true, children: ["4 états d'écran"] },
        { label: "Signifiants", chapter: "signifiants", essential: true, children: ["Hiérarchie"] },
        { label: "Lisibilité", chapter: "reglages", essential: false, children: ["Espace blanc"] },
        {
          label: "Couleurs & contraste",
          chapter: "reglages",
          essential: false,
          children: ["Mode sombre", "Typographie"],
        },
      ],
    },
    chapters: [
      {
        id: "erreurs",
        title: "Le soin des erreurs fait la qualité perçue",
        level: "essential",
        score: 0.92,
        takeaway: "Une application paraît premium par la façon dont elle gère ses erreurs, pas par sa beauté.",
        source_ids: [premium, concepts],
        principle:
          "Beaucoup d'interfaces sont soignées dans le cas idéal, mais rien n'est prévu quand ça casse : connexion coupée, champ vide, action impossible. Ce décor sans fondations s'appelle le **design theater** (une interface « de vitrine »).",
        example:
          "Quand Internet coupe, le navigateur affiche un mini-jeu au lieu d'une page d'erreur froide : l'erreur devient un moment agréable.",
        compare: null,
        actions: [
          "Pour chaque écran, prévoir **4 états** : vide, chargement, erreur, succès.",
          "Écrire des messages d'erreur qui disent **quoi faire**, pas seulement ce qui ne va pas.",
        ],
        details: [
          "Une étude de 2007 citée dans la vidéo montre qu'une panne bien gérée peut améliorer la satisfaction.",
          "Tester le produit en le cassant volontairement avant les utilisateurs.",
        ],
        refs: [at(premium, 187), at(premium, 388), at(premium, 548), at(concepts, 402)],
        moments: [at(premium, 388), at(premium, 187), at(premium, 548)],
        figure: { source_id: premium, t: 388, file: "demo-388.jpg" },
      },
      {
        id: "signifiants",
        title: "Une interface qui s'explique toute seule",
        level: "important",
        score: 0.61,
        takeaway: "Chaque élément doit montrer ce qu'il fait et ce qui compte le plus.",
        source_ids: [concepts],
        principle:
          "Un **signifiant** est un indice visuel qui dit comment utiliser un élément : un bouton qui a l'air cliquable, un état survolé, un élément actif mis en avant. La **hiérarchie** guide l'œil : taille, poids et contraste indiquent l'ordre de lecture.",
        example: "",
        compare: {
          avoid: "Trois boutons identiques côte à côte : l'utilisateur ne sait pas lequel est l'action principale.",
          prefer: "Un bouton plein pour l'action principale, un bouton discret (« ghost ») pour les autres.",
        },
        actions: ["Une seule action principale par écran, visuellement dominante."],
        details: [],
        refs: [at(concepts, 0), at(concepts, 370)],
        moments: [at(concepts, 0), at(concepts, 370)],
        figure: null,
      },
      {
        id: "reglages",
        title: "Régler espace, typographie et couleurs",
        level: "bonus",
        score: 0.38,
        takeaway: "",
        source_ids: [concepts],
        principle:
          "Limiter le nombre de polices, aérer avec l'**espace blanc**, aligner les icônes sur la hauteur de ligne. En mode sombre : cartes un peu plus claires que le fond, bordures et ombres atténuées, couleurs vives (badges) désaturées.",
        example: "",
        compare: null,
        actions: [],
        details: [],
        refs: [at(concepts, 354), at(concepts, 385), at(concepts, 423)],
        moments: [],
        figure: null,
      },
    ],
    together:
      "Les deux vidéos se complètent : la première explique **pourquoi** la qualité se joue dans les détails, la seconde donne les **règles concrètes** pour les soigner. Aucune contradiction.",
    checklist: [
      { id: "etats", text: "Chaque écran a ses 4 états : vide, chargement, erreur, succès.", chapter: "erreurs", essential: true },
      { id: "messages", text: "Chaque message d'erreur dit quoi faire.", chapter: "erreurs", essential: true },
      { id: "action", text: "Une seule action principale par écran.", chapter: "signifiants", essential: false },
      { id: "polices", text: "Deux polices au maximum, icônes alignées sur la ligne de texte.", chapter: "reglages", essential: false },
      { id: "sombre", text: "Mode sombre vérifié : contraste, ombres, couleurs vives.", chapter: "reglages", essential: false },
    ],
    sources: [
      {
        source_id: premium,
        title: "The Psychology of Premium Apps",
        gist: "pourquoi les détails et les erreurs font la qualité perçue.",
        duration_s: 612,
      },
      {
        source_id: concepts,
        title: "Every UI/UX Concept Explained in Under 10 Minutes",
        gist: "tour rapide des règles de base de l'interface.",
        duration_s: 545,
      },
    ],
  };
}

/** A small sheet for a project of the preview: one chapter per source. */
export function genericCourse(sources: ProjectSource[]): Course {
  const levels = ["essential", "important", "bonus"] as const;
  return {
    tldr: [
      "Fiche de **démonstration** : dans l'application, l'IA locale la rédige à partir des sources.",
      "Les idées dites par plusieurs sources passent en **premier**.",
      "Chaque chapitre finit par des **actions** à appliquer.",
    ],
    map: {
      center: "Démonstration",
      notions: sources.slice(0, 4).map((s, i) => ({
        label: s.title.slice(0, 28),
        chapter: `ch-${i}`,
        essential: i === 0,
        children: ["Idée clé"],
      })),
    },
    chapters: sources.slice(0, 4).map((s, i) => {
      const doc = s.input.kind === "document" || s.input.kind === "web";
      const ref: SourceRef = { source_id: s.id, anchor: doc ? { kind: "page", page: 2 } : { kind: "time", t: 95 + i * 60 } };
      return {
        id: `ch-${i}`,
        title: `Ce que retient « ${s.title} »`,
        level: levels[Math.min(i, 2)] ?? "bonus",
        score: 1 - i * 0.25,
        takeaway: i < 2 ? "Une idée à retenir, en une phrase." : "",
        source_ids: [s.id],
        principle: "Le **principe** expliqué en quelques phrases courtes, les termes techniques définis au passage.",
        example: i < 2 ? "Un exemple concret tiré de la source." : "",
        compare: null,
        actions: i < 2 ? ["Une action à appliquer."] : [],
        details: i === 0 ? ["Un détail chiffré."] : [],
        refs: [ref],
        moments: doc ? [] : [ref],
        figure: null,
      };
    }),
    together: "Les sources se complètent.",
    checklist: [
      { id: "a", text: "Appliquer l'idée essentielle.", chapter: "ch-0", essential: true },
      { id: "b", text: "Relire les exemples.", chapter: "ch-0", essential: false },
      { id: "c", text: "Partager la fiche.", chapter: null, essential: false },
    ],
    sources: sources.map((s) => ({ source_id: s.id, title: s.title, gist: "", duration_s: null })),
  };
}

/** A drawn « frame » for the preview (no video there). */
export function demoFrame(label: string): string {
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 320 180"><rect width="320" height="180" rx="12" fill="#2B2722"/><rect x="14" y="14" width="292" height="152" rx="6" fill="#F4F1EA"/><line x1="40" y1="128" x2="280" y2="128" stroke="#9A9286" stroke-width="2"/><rect x="70" y="96" width="26" height="32" rx="4" fill="#6B645B"/><rect x="190" y="108" width="10" height="20" fill="#6B645B"/><rect x="214" y="100" width="10" height="28" fill="#6B645B"/><text x="160" y="52" text-anchor="middle" font-size="10.5" fill="#6B645B" font-family="system-ui">${label}</text></svg>`;
  return `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`;
}
