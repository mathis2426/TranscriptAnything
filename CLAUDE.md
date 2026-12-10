# CLAUDE.md — Transcript Anything

Application desktop de transcription **100 % locale** centrée sur la **dictée**, les **réunions** et la **confidentialité** (rien ne quitte l'ordinateur), avec intégrations MCP, API et Notion.

Hors périmètre (décision du 10/12/2026) : résumé de vidéos YouTube et projets multi-sources (contenu public, NotebookLM le fait déjà).

## À lire avant toute tâche
- `docs/01-contexte.md` : vision et exigences
- `docs/03-architecture.md` : architecture et arborescence cible
- `docs/04-plan-action.md` : ADR et phase en cours
- `docs/05-orchestration-agents.md` : rôles, périmètres de fichiers, Definition of Done

## Nouvelles idées
- Avant de concevoir une nouvelle fonctionnalité, appliquer le skill `verifier-pertinence` et donner un avis franc au propriétaire.

## Règles non négociables
- **Aucun appel réseau** pendant le traitement (STT, diarisation, LLM). Réseau autorisé uniquement pour : téléchargement de modèles, exports/intégrations déclenchés par l'utilisateur.
- **Pas de télémétrie.**
- Toute nouvelle dépendance ou tout nouveau modèle : vérifier la licence et l'ajouter au registre des licences.
- Respecter les contrats de `crates/ta-core` ; tout changement de contrat passe par l'orchestrateur.
- Langue de la documentation : français. Code, identifiants et commentaires : anglais.

## Conventions
- Rust : `cargo fmt`, `cargo clippy -- -D warnings`, tests avec `cargo nextest`.
- Front : TypeScript strict, Vitest.
- Commits : Conventional Commits (`feat:`, `fix:`, `docs:`…).
