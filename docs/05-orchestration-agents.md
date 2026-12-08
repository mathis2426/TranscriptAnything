# 05 — Orchestration multi-agents

> Comment le développement est réparti entre un **orchestrateur** (Claude, chef d'orchestre) et des **agents spécialisés**, sous la supervision du porteur de projet.

## 1. Rôles

| Agent | Périmètre (crates / dossiers) | Compétences |
|---|---|---|
| **Orchestrateur** | Tout le dépôt (lecture), `docs/`, `crates/ta-core` (contrats) | Découpage, contrats d'interfaces, revue, intégration, arbitrages, suivi des jalons |
| **Architecte** | `docs/adr/`, `ta-core` | ADR, revues de conception, cohérence globale |
| **Agent Audio** | `ta-audio` | Capture micro/système par OS, AEC, mixage, formats |
| **Agent ML / Inférence** | `ta-asr`, `ta-diarize`, `ta-models`, `ta-embed` | Moteurs STT, VAD, diarisation, téléchargement de modèles, benchmark |
| **Agent LLM** | `ta-llm`, `prompts/` | Sidecar llama-server, prompts, JSON contraint, map-reduce, évaluation des résumés |
| **Agent Core** | `ta-pipeline`, `ta-store` | Orchestration des jobs, process worker, SQLite/FTS5, migrations |
| **Agent Desktop** | `apps/desktop/src-tauri`, `ta-dictate` | Commandes Tauri, raccourcis globaux, injection de texte, permissions OS |
| **Agent Frontend** | `apps/desktop/src` | React/TS, UX, lecteur synchronisé, i18n, accessibilité |
| **Agent Intégrations** | `ta-media`, `ta-export`, `ta-notion`, `ta-api`, `apps/mcp` | yt-dlp/ffmpeg, exports, Notion, MCP, API locale |
| **Agent QA / Bench** | `fixtures/`, `scripts/bench`, tests e2e | WER/DER, tests de non-régression, test hors ligne, conformité MCP |
| **Agent DevOps** | `.github/`, packaging | CI multi-OS, signature, releases, variantes GPU |
| **Agent Docs** | `docs/`, `README.md` | Docs utilisateur et développeur, registre des licences |

## 2. Principes d'orchestration

1. **Contrats d'abord** : l'orchestrateur fige les traits et types de `ta-core` *avant* de lancer des agents en parallèle. Chaque agent code contre ces contrats, avec des implémentations factices (*mocks*) pour les dépendances pas encore prêtes.
2. **Un lot = une branche = un worktree isolé** : les agents travaillent en parallèle sans se marcher dessus (`isolation: worktree`). Le périmètre de fichiers de chaque agent est explicite (tableau ci-dessus).
3. **Brief autoportant** : chaque agent reçoit un brief contenant le contexte (lien vers `docs/`), l'objectif, les fichiers autorisés, les contrats à respecter, la *Definition of Done* et le format du rapport attendu.
4. **Revue systématique** : toute contribution passe par une revue de code automatisée (`/code-review`), puis par la validation de l'orchestrateur avant l'intégration. Une revue de sécurité (`/security-review`) est faite pour `ta-api`, `ta-mcp` et `ta-notion`.
5. **Mesurer, pas supposer** : les choix de modèles sont tranchés par le banc d'essai (`scripts/bench`), pas par la documentation.
6. **Le porteur de projet décide** pour les choix produit, les licences, la publication et tout ce qui est irréversible.

## 3. Definition of Done (DoD) d'un lot
- [ ] Code conforme aux contrats `ta-core`, `cargo fmt` + `clippy -D warnings` OK.
- [ ] Tests unitaires et d'intégration ajoutés ; CI verte sur les 3 OS (ou exception documentée).
- [ ] Aucun appel réseau introduit hors des cas autorisés (ADR-012).
- [ ] Licences des nouvelles dépendances et nouveaux modèles ajoutées au registre.
- [ ] Doc mise à jour (README de crate + `docs/` si besoin).
- [ ] Rapport d'agent : ce qui a été fait, mesures, limites connues, suites proposées.

## 4. Cycle type d'un sprint (1 semaine)

```
Lundi    : l'orchestrateur planifie → briefs → lancement des agents en parallèle (worktrees)
Mar-Jeu  : les agents implémentent ; l'orchestrateur répond aux blocages et arbitre
Jeudi    : revues de code automatisées + corrections
Vendredi : intégration sur la branche de dev, démo du jalon, rétro, mise à jour du plan
```

## 5. Gabarit de brief d'agent

```markdown
## Contexte
Transcript Anything — voir docs/01-contexte.md, docs/03-architecture.md, ADR concernés.
## Objectif
<résultat attendu, mesurable>
## Périmètre
Fichiers autorisés : <liste>. Ne pas modifier : <liste>.
## Contrats
<traits/types de ta-core à implémenter ou consommer>
## Definition of Done
<critères spécifiques + DoD générale>
## Rapport attendu
Résumé, mesures, décisions prises, points ouverts, fichiers modifiés.
```

## 6. Première vague d'agents (phase 0 → phase 1)

| Ordre | Agent(s) | Lot | Dépend de |
|---|---|---|---|
| 1 | Orchestrateur | Validation des questions ouvertes avec le porteur | — |
| 2 | DevOps | 0.2 Scaffold monorepo + 0.4 CI | 1 |
| 2 | QA / Bench | 0.5 Corpus et scripts WER/DER | 1 |
| 2 | Docs | 0.6 Registre des licences | 1 |
| 3 | Orchestrateur / Architecte | 0.3 Contrats `ta-core` | 2 (scaffold) |
| 4 | ML, Audio, LLM, Desktop, Intégrations | Spikes S1 à S6 **en parallèle** | 3 |
