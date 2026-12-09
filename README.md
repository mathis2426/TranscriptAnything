# Transcript Anything

**Transcription audio par IA 100 % locale : vos données ne quittent jamais votre machine.**

Trois modes dans une seule application desktop (Windows en priorité, puis macOS et Linux) :

- 🎙️ **Réunions** : capture micro + audio système (sans bot), identification des locuteurs, chapitres, compte rendu (décisions, actions).
- ⌨️ **Dictée** : raccourci global, texte inséré dans n'importe quelle application, correction intelligente par LLM local.
- 🔀 **Français + anglais mélangés**, même au sein d'une phrase, et **transcription live qui se corrige** (« lundi… non, mardi » → « mardi ») avec une latence réglable (Instantané / Équilibré / Précis).
- 🎬 **Vidéos & YouTube** : import d'un fichier ou d'une URL, transcription, résumé, sous-titres.

Le tout se connecte à vos outils via **MCP** (Claude Desktop, Cursor…), une **API locale** et l'export **Notion**.

> Statut : 🟡 phase 0 terminée (fondations). Prochaine étape : phase 1, spikes techniques.

![Écran d'accueil : « Que voulez-vous transcrire ? » et trois grands choix](docs/img/ui-v2-accueil-clair-1280.png)

![Écran Dictée : démo simulée de la transcription live auto-corrective](docs/img/ui-v2-dictee-demo-clair-1280.png)

L'interface (v2 « épurée », maquette dans [`docs/design/maquette-v2/`](docs/design/maquette-v2/)) existe en thème clair et sombre ; toutes les captures sont dans [`docs/img/`](docs/img/).

## Documentation

| Document | Contenu |
|---|---|
| [01 — Contexte](docs/01-contexte.md) | Vision, cas d'usage, exigences, questions ouvertes |
| [02 — État de l'art](docs/02-etat-de-l-art.md) | Moteurs STT, diarisation, LLM locaux, concurrence (déc. 2026) |
| [03 — Architecture](docs/03-architecture.md) | Stack Tauri 2 + Rust, composants, arborescence, risques |
| [04 — Plan d'action](docs/04-plan-action.md) | ADR initiaux, phases, jalons, indicateurs |
| [05 — Orchestration multi-agents](docs/05-orchestration-agents.md) | Rôles des agents, processus, DoD |
| [06 — Bilingue & live auto-correctif](docs/06-live-bilingue-autocorrection.md) | FR/EN mélangés, transcription live qui se corrige, préréglages de latence |
| [07 — Matériel & mémoire](docs/07-materiel-memoire.md) | Windows prioritaire, GPU 6-8 Go, calibrage, répartition VRAM → RAM → SSD |
| [Guide de test Windows](docs/guide-test-windows.md) | Télécharger et essayer la version de test sur votre PC |
| [Licences](docs/licences.md) | Registre des licences des modèles et composants |

## Stack (cible)

Tauri 2 · Rust · React/TypeScript · Kyutai stt-1b-en_fr · Nemotron Streaming · Qwen3-ASR · Parakeet v3 · Whisper (sherpa-onnx / transcribe.cpp / whisper.cpp) · Silero VAD · sherpa-onnx diarization · llama.cpp (Qwen3.5 / Gemma 4 / Ministral 3) · SQLite FTS5 · MCP (rmcp)

## Développement

### Prérequis

Tous les OS :

- **Rust** stable via [rustup](https://rustup.rs) (la version et les composants `rustfmt`/`clippy` sont fixés par `rust-toolchain.toml`, version minimale 1.88).
- **Node.js** 22 LTS ou plus récent et **pnpm** 10 (`corepack enable` active la version déclarée dans `package.json`).
- Dépendances système de Tauri 2 ci-dessous.

| OS | Dépendances système |
|---|---|
| macOS (13+) | Xcode Command Line Tools : `xcode-select --install` |
| Windows (10/11) | Microsoft C++ Build Tools (charge de travail « Développement Desktop en C++ ») et WebView2 (préinstallé sur Windows 11) |
| Linux (Debian/Ubuntu 22.04+) | `sudo apt install libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev libxdo-dev libssl-dev libasound2-dev build-essential curl wget file` |

### Commandes

```bash
pnpm install                                  # dépendances front
pnpm dev                                      # lance l'application en mode développement (Vite + Tauri)
cargo fmt --all --check                       # formatage
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --all-features         # tests Rust
pnpm --filter desktop build                   # build front (tsc + vite)
cargo deny check                              # licences, avis de sécurité, sources (cargo install cargo-deny --locked)
```

La CI (`.github/workflows/ci.yml`) exécute ces vérifications sur macOS 14, Windows et Ubuntu 22.04 à chaque pull request. La politique de licences des dépendances Rust est définie dans `deny.toml` : seules les licences permissives sont acceptées.

## Licence

[MIT](LICENSE). Les modèles d'IA ont leurs propres licences : voir [docs/licences.md](docs/licences.md).
