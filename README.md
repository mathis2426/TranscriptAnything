# Transcript Anything

**Transcription audio par IA 100 % locale : vos données ne quittent jamais votre machine.**

Trois modes dans une seule application desktop (macOS, Windows, Linux) :

- 🎙️ **Réunions** : capture micro + audio système (sans bot), identification des locuteurs, chapitres, compte rendu (décisions, actions).
- ⌨️ **Dictée** : raccourci global, texte inséré dans n'importe quelle application, correction intelligente par LLM local.
- 🔀 **Français + anglais mélangés**, même au sein d'une phrase, et **transcription live qui se corrige** (« lundi… non, mardi » → « mardi ») avec une latence réglable (Instantané / Équilibré / Précis).
- 🎬 **Vidéos & YouTube** : import d'un fichier ou d'une URL, transcription, résumé, sous-titres.

Le tout se connecte à vos outils via **MCP** (Claude Desktop, Cursor…), une **API locale** et l'export **Notion**.

> Statut : 🟡 cadrage terminé, développement en phase 0.

## Documentation

| Document | Contenu |
|---|---|
| [01 — Contexte](docs/01-contexte.md) | Vision, cas d'usage, exigences, questions ouvertes |
| [02 — État de l'art](docs/02-etat-de-l-art.md) | Moteurs STT, diarisation, LLM locaux, concurrence (déc. 2026) |
| [03 — Architecture](docs/03-architecture.md) | Stack Tauri 2 + Rust, composants, arborescence, risques |
| [04 — Plan d'action](docs/04-plan-action.md) | ADR initiaux, phases, jalons, indicateurs |
| [05 — Orchestration multi-agents](docs/05-orchestration-agents.md) | Rôles des agents, processus, DoD |
| [06 — Bilingue & live auto-correctif](docs/06-live-bilingue-autocorrection.md) | FR/EN mélangés, transcription live qui se corrige, préréglages de latence |

## Stack (cible)

Tauri 2 · Rust · React/TypeScript · Kyutai stt-1b-en_fr · Nemotron Streaming · Qwen3-ASR · Parakeet v3 · Whisper (sherpa-onnx / transcribe.cpp / whisper.cpp) · Silero VAD · sherpa-onnx diarization · llama.cpp (Qwen3.5 / Gemma 4 / Ministral 3) · SQLite FTS5 · MCP (rmcp)
