# CLAUDE.md — Transcript Anything

Application desktop de transcription **100 % locale** (réunions, dictée, vidéos/YouTube) avec intégrations MCP, API et Notion.

## À lire avant toute tâche
- `docs/01-contexte.md` : vision et exigences
- `docs/03-architecture.md` : architecture et arborescence cible
- `docs/04-plan-action.md` : ADR et phase en cours
- `docs/05-orchestration-agents.md` : rôles, périmètres de fichiers, Definition of Done

## Règles non négociables
- **Aucun appel réseau** pendant le traitement (STT, diarisation, LLM). Réseau autorisé uniquement pour : téléchargement de modèles, téléchargement YouTube demandé par l'utilisateur, exports/intégrations déclenchés par l'utilisateur.
- **Pas de télémétrie.**
- Toute nouvelle dépendance ou tout nouveau modèle : vérifier la licence et l'ajouter au registre des licences.
- Respecter les contrats de `crates/ta-core` ; tout changement de contrat passe par l'orchestrateur.
- Langue de la documentation : français. Code, identifiants et commentaires : anglais.

## Conventions
- Rust : `cargo fmt`, `cargo clippy -- -D warnings`, tests avec `cargo nextest`.
- Front : TypeScript strict, Vitest.
- Commits : Conventional Commits (`feat:`, `fix:`, `docs:`…).
