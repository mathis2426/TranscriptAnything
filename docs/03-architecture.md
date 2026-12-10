# 03 — Architecture cible & stack technique

> Synthèse de l'agent « Architecture & Stack » (recherche web du 2026-12-08). Les versions sont à re-vérifier au moment du `cargo add` / `pnpm add`.

## 1. Vue d'ensemble

```
┌──────────────────────── App Tauri 2 (un seul binaire) ──────────────────────────┐
│  UI WebView (React + TS + Vite)  ◄── IPC commands/events (tauri-specta) ──►      │
│ ─────────────────────────────────────────────────────────────────────────────── │
│  Cœur Rust (tokio)                                                                │
│  ┌────────────┐  ┌──────────────┐  ┌───────────────┐  ┌──────────────────────┐   │
│  │ ta-audio   │─►│ ta-pipeline  │─►│ ta-asr        │─►│ ta-diarize           │   │
│  │ mic+système│  │ resample 16k │  │ whisper-rs /  │  │ sherpa-onnx (pyannote│   │
│  │ ring buffer│  │ VAD (Silero) │  │ transcribe-rs │  │ seg + embeddings)    │   │
│  │ AEC/mixage │  │ chunking     │  │ (Parakeet ONNX│  └──────────┬───────────┘   │
│  └────────────┘  └──────────────┘  └───────┬───────┘             │               │
│  ┌────────────┐  ┌──────────────┐  ┌───────▼─────────────────────▼────────────┐  │
│  │ ta-dictate │  │ ta-llm       │◄─┤ ta-store : SQLite (WAL) + FTS5 + sqlite-vec│ │
│  │ hotkey,    │  │ llama.cpp    │  │ + fichiers audio (opus) sur disque        │ │
│  │ injection  │  │ résumé/corr. │  └───────▲───────────────────▲──────────────┘  │
│  └────────────┘  └──────────────┘          │                   │                 │
│  ┌────────────┐  ┌──────────────┐  ┌───────┴──────┐   ┌────────┴────────────┐    │
│  │ ta-models  │  │ ta-media     │  │ ta-export    │   │ ta-api (axum,       │    │
│  │ HF download│  │ sidecars     │  │ md/txt/srt/  │   │ 127.0.0.1 + token)  │    │
│  │ sha256, HW │  │ ffmpeg,yt-dlp│  │ vtt/docx/json│   │ MCP HTTP streamable │    │
│  └────────────┘  └──────────────┘  │ + Notion API │   └─────────────────────┘    │
│                                    └──────────────┘                              │
└──────────────────────────────────────────────────────────────────────────────────┘
      ▲ binaire séparé `ta-mcp` (stdio, lecture seule sur la même DB) pour Claude Desktop, etc.
```

## 2. Choix argumentés

### 2.1 Framework desktop : **Tauri 2** (retenu)
- Bundle de 3 à 10 Mo, contre 85 à 250 Mo pour Electron. Mémoire au repos 3 à 4 fois plus faible.
- Intégration native des crates d'inférence Rust, sans pont Node.
- Auto-update signé (plugin updater) et packaging deb/rpm/AppImage/NSIS/MSI/DMG.
- Précédents directs : **Handy** (dictée, Tauri + whisper-rs + transcribe-rs) et **Hyprnote/Char** (réunions, Tauri v2 + Rust).
- Point d'attention : le WebView Linux (WebKitGTK) se comporte différemment, il faut des tests UI sur les 3 OS.
- Alternatives écartées : Electron (lourd, et des addons natifs resteraient nécessaires) ; natif (trois bases de code).

### 2.2 Inférence : bindings Rust in-process, **pas de sidecar Python**
Un sidecar Python avec torch pèserait plus d'1 Go et compliquerait la signature et le notariat.

| Rôle | Crate | Remarque |
|------|-------|----------|
| ASR Whisper | `whisper-rs` (features metal / vulkan / cuda) | Whisper large-v3-turbo et variantes |
| ASR multi-moteurs | `transcribe-rs` (issu de Handy) | Whisper, Parakeet TDT v3 int8, Moonshine, Canary… |
| ASR streaming bilingue | Kyutai stt-1b-en_fr (candle / MLX), Nemotron Streaming (sherpa-onnx / transcribe.cpp), Qwen3-ASR (transcribe.cpp) | Profil FR+EN mélangés, voir doc 06 ; transcribe.cpp évalué comme runtime unique |
| Diarisation | `sherpa-onnx` (bindings officiels) | Segmentation pyannote + embeddings. `sherpa-rs` semble archivé |
| ONNX générique | `ort` 2.0 (RC) | Version exacte à figer |
| LLM | `llama-cpp-2`, **ou** `llama-server` en sidecar | Le sidecar isole les crashs ; à décider au spike S3 |

Variantes GPU : build par défaut CPU + Vulkan (Windows/Linux) et Metal (macOS) ; CUDA en artefact séparé ou téléchargé à la demande.

### 2.3 Capture audio (`ta-audio`, un trait `CaptureSource` par OS)
- **Micro** : `cpal`.
- **macOS** : Core Audio *process taps* (14.2+). Repli sur ScreenCaptureKit.
- **Windows** : WASAPI loopback ; *process loopback* pour cibler Teams ou Zoom.
- **Linux** : moniteur PipeWire (`pipewire-rs`), repli sur PulseAudio.
- Deux pistes séparées (« moi » / « les autres ») : diarisation gratuite moi/eux et annulation d'écho (AEC).
- **État (v1, décembre 2026)** : Windows seulement pour le son du PC. Le module `apps/desktop/src-tauri/src/meeting/` enregistre avec `DualTrackRecorder`, puis transcrit chaque piste avec `ta_pipeline::BatchJob` (modèles de l'import) et fusionne (`meeting::merge` : « Moi » / « Participants », écho dédoublonné sur le texte, accroche pour un `Diarizer`). Pas d'AEC ni de texte en direct pour l'instant.

### 2.4 Dictée
- Raccourci : `tauri-plugin-global-shortcut` (Pressed/Released, donc push-to-talk). Sous Wayland : portail XDG GlobalShortcuts ou CLI `--toggle`.
- Injection, mode par défaut : sauvegarde du presse-papier → `enigo` envoie Cmd/Ctrl+V → restauration du presse-papier. Mode alternatif : frappe caractère par caractère. Sous Linux : wtype / dotool / xdotool.
- macOS : onboarding des permissions Accessibilité et Micro.

### 2.5 YouTube & vidéo
- **yt-dlp** en sidecar **téléchargé à la demande** et mis à jour indépendamment de l'app. Il exige un runtime JS (Deno).
- Si des sous-titres existent, les récupérer d'abord (`--write-subs --skip-download`) comme raccourci, avec une option pour forcer la transcription locale.
  - Implémenté (décembre 2026) : `ta-media::prepare_subtitles` lit les métadonnées (`subtitles`, `automatic_captions`), choisit une piste (auteur dans la langue cible → automatique **originale** dans la langue cible, jamais une traduction automatique → auteur dans la langue de la vidéo), télécharge ce seul fichier et `ta-media::captions` le lit (VTT/SRT, dédoublonnage des sous-titres « déroulants » de YouTube, balises et entités retirées, passages de 5 à 20 s). La transcription porte `provenance` (`ta-core`, `kind: subtitles`, moteur `youtube-subtitles`, `automatic`, `lang`) ; aucun modèle ASR n'est nécessaire. Option « Utiliser les sous-titres de YouTube » cochée par défaut ; sans sous-titres, repli sur téléchargement + transcription locale.
  - Le résumé local (`ta-llm::summary`, map-reduce) tourne ensuite sur le même `llama-server` que le nettoyage (contexte 8 k, blocs de 10 min / 12 000 caractères, fusion bornée à 16 000 caractères puis fusion déterministe) ; il est stocké dans `ta-store` (`Summary.sections` = déroulé horodaté) et exporté en Markdown.
- Avertissement CGU YouTube ; fonction désactivable.
- **ffmpeg** en build **LGPL** pour la vidéo ; **Symphonia** pour le décodage audio courant.

### 2.6 Stockage
- SQLite (WAL) via `rusqlite` (bundled) ou `sqlx`.
- FTS5 avec `unicode61 remove_diacritics 2` (accents français).
- Recherche sémantique (V2) : `sqlite-vec` + embeddings locaux multilingues (bge-m3 / multilingual-e5).
- Schéma initial : `recordings`, `segments(start, end, speaker_id, text, confidence)`, `speakers`, `summaries`, `chapters`, `embeddings`, `settings`.

### 2.7 MCP & API & Notion
- `rmcp` (SDK Rust officiel). Binaire `ta-mcp` en **stdio** pour Claude Desktop et autres clients, plus un endpoint Streamable HTTP sur 127.0.0.1 (token + vérification de l'Origin).
- La spec MCP du 2026-07-28 est sans état : garder une couche MCP fine au-dessus d'un service de requêtes interne.
- **Outils** : `search_transcripts`, `list_recordings`, `get_transcript`, `get_summary`, `list_speakers`. **Ressources** : `transcript://{id}`. **Prompts** : « résumer la réunion », « extraire les actions ». Lecture seule par défaut.
- **Notion** : API REST officielle depuis Rust (`ta-notion`, version d'API `2026-03-11`). Le crate ne contient que la logique (blocs, limites de 100 enfants par requête et 2000 caractères par texte, ~3 requêtes/s, `Retry-After` sur 429/529) derrière un trait `Transport` ; l'application fournit le transport HTTPS (`ureq` + TLS de `ta-models`). Token d'intégration stocké dans le trousseau OS (`keyring` 3 : Gestionnaire d'identification Windows, Trousseau macOS, keyutils Linux), jamais dans un fichier ni un log ; `notion.json` (réglages) ne garde que la page parente et la page de chaque projet exporté (mise à jour en place au ré-export, `erase_content`). Export uniquement à l'initiative de l'utilisateur. À faire : File Upload API pour joindre le SRT ou l'audio, export d'une transcription seule.

### 2.7 bis Projets (synthèse multi-sources)
- **Sources** : liens YouTube (plusieurs, un par ligne), fichiers audio/vidéo (chaîne d'import existante), documents PDF/DOCX/TXT/MD (`ta-docs`, local : `lopdf`, `zip` + `quick-xml`), pages web (téléchargées à l'ajout seulement, texte lisible extrait par `ta-docs::extract_html`), transcriptions de la bibliothèque.
- **Stockage** (`ta-store`, migration 3) : `documents` + `document_chunks` (ancres page / titre, FTS5), `projects` (synthèse JSON, drapeau `stale`), `project_sources` (état, thèmes par source en cache).
- **Fiche de cours** (`ta-llm::course`, passes courtes pour un petit modèle 8k, contrats additifs `ta_core::project::{Course, Chapter, ProjectPrefs…}`) :
  1. *extraction* par source (en cache, colonne `project_sources.extract`, migration 4) : idées avec sujet, insistance de l'auteur (1–3), rôle (central / appui / illustration), exemple, actions, termes définis, moments ou pages ; le résumé existant (vidéo) ou le digest par blocs (document) sert d'entrée ;
  2. *regroupement et score* : le LLM ne fait que regrouper les sujets en chapitres (repli : recouvrement de mots) ; le code calcule le score (sources qui en parlent 0,35, insistance 0,30, rôle central 0,20, volume 0,15), l'ordre, le niveau (Essentiel / Important / Bon à savoir) et fusionne au-delà de 4 chapitres ;
  3. *un appel par chapitre* (schéma JSON, budget selon le niveau : ~60 % de la place pour l'essentiel) : à retenir, principe, exemple, à éviter / à faire, actions, détails ; les citations ne sont que des pastilles calculées par le code ;
  4. *appels finaux* : « En 30 secondes » + idée centrale + « ensemble », carte des notions, checklist. Chaque appel a un repli déterministe (`fallback`). Ajouter une source ne relit qu'elle ; « Régénérer » reprend à l'étape 2.
- **Choix de l'utilisateur** (`projects.prefs`, hors synthèse, conservés à la régénération) : modèle du projet (Rapide 2B / Équilibré 4B / Qualité 9B du catalogue, placement par la calibration sinon le planificateur mémoire), niveau de chaque chapitre, cases cochées, image choisie ou retirée.
- **Captures** (`ta-media::frames`) : pour les chapitres Essentiel / Important, une image au moment cité : YouTube → 3 s téléchargées (`--download-sections`, ≤ 480p) puis une image `ffmpeg` (360p) ; fichier vidéo local → image directe ; rien pour l'audio et les documents. Rangées dans `app_data/projects/<id>/frames`, servies à l'interface en `data:` URL.
- **Exports** : Notion (`ta-notion::course_report` : callouts, toggles, to-do, images envoyées par la File Upload API en multipart, carte des notions en liste imbriquée) et Markdown (`ta-export::course`, images copiées dans `<nom>_images/`).
- **File** (`src-tauri/src/project.rs`) : un import et un travail LLM à la fois (verrou global du moteur partagé avec les résumés), attente du modèle puis reprise automatique après téléchargement, annulation, événements `project://changed` et `project://queue`.
- **Résumé automatique** : chaque import (YouTube, fichier) et chaque réunion met le résumé en file (`summary::auto_start` → `enqueue`) ; il attend le modèle s'il manque.

### 2.8 Gestion des modèles
- `models/catalog.json` versionné : URL Hugging Face figée sur une révision, sha256, taille, licence, RAM/VRAM requises.
- Téléchargement reprenable, sha256 calculé en streaming, renommage atomique.
- Détection matériel (Metal / Vulkan / CUDA / RAM / cœurs) qui sert à recommander un modèle.

## 3. Arborescence cible du dépôt

```
TranscriptAnything/
├── apps/
│   ├── desktop/              # Tauri : src-tauri/ (Rust) + src/ (React + TS)
│   └── mcp/                  # binaire ta-mcp (rmcp, stdio)
├── crates/
│   ├── ta-core/              # types domaine, erreurs, config
│   ├── ta-audio/             # capture micro/système par OS, mixage, AEC
│   ├── ta-pipeline/          # resample, VAD, chunking, orchestration des jobs
│   ├── ta-asr/ ta-diarize/ ta-llm/ ta-embed/
│   ├── ta-store/             # SQLite, migrations, FTS5, sqlite-vec
│   ├── ta-models/            # catalogue, téléchargement, checksums, détection HW
│   ├── ta-media/             # wrappers ffmpeg / yt-dlp
│   ├── ta-export/            # md, txt, srt, vtt, docx, json
│   ├── ta-notion/            # client API Notion (export des synthèses de projet)
│   ├── ta-docs/              # texte des PDF, DOCX, TXT/MD, pages web (local)
│   ├── ta-api/               # axum HTTP local + MCP streamable
│   └── ta-dictate/           # hotkey, injection de texte, presse-papier
├── models/catalog.json
├── fixtures/audio/           # extraits courts + références (WER/DER)
├── docs/
├── scripts/
├── .github/workflows/        # ci.yml, release.yml
├── Cargo.toml (workspace)  pnpm-workspace.yaml  rust-toolchain.toml
```

## 4. Tests & CI
- Rust : `cargo nextest`, snapshots `insta` pour les exports, `clippy -D warnings`, `cargo deny` (licences), `cargo audit`.
- Pipeline : fixtures audio avec seuils **WER** et **DER**, modèles « tiny » en cache CI.
- UI : Vitest + quelques tests de bout en bout (`tauri-driver`).
- MCP : conformité vérifiée avec MCP Inspector en CLI.
- Matrice GitHub Actions : `macos-latest` (arm64), `windows-latest`, `ubuntu-22.04` ; `tauri-action` pour les releases signées.
- Capture audio réelle : checklist de tests manuels par OS avant chaque release.

## 5. Risques techniques & mitigations

| Risque | Mitigation |
|---|---|
| API audio système qui change (permissions TCC macOS, PipeWire) | Trait `CaptureSource` à plusieurs backends, diagnostic des permissions intégré, tests manuels avant release |
| Crash FFI (llama / whisper / sherpa) qui fait tomber l'app | Jobs lourds dans un process worker (même binaire, `--worker`) ; audio écrit en continu sur disque |
| Explosion de la matrice de builds GPU | Build par défaut Metal/Vulkan ; CUDA en variante ; feature flags |
| yt-dlp cassé, ou risque CGU | Mise à jour découplée, repli sur les sous-titres, avertissement, fonction optionnelle |
| Licences (ffmpeg GPL, modèles non commerciaux) | ffmpeg LGPL, champ `license` dans le catalogue, `cargo deny`, revue |
| Dictée sous Wayland | Portail GlobalShortcuts + CLI `--toggle` ; wtype/dotool ; repli presse-papier |
| Spec MCP mouvante | Couche MCP fine au-dessus d'un service interne ; suivre `rmcp` |
| API locale exposée | Écoute sur 127.0.0.1 uniquement, token aléatoire, vérification de l'Origin, désactivée par défaut |
| Signature et notariat des sidecars | Signature récursive dans `release.yml`, vérifiée par `codesign` / `spctl` |

## 6. Sources
- Tauri : https://v2.tauri.app/release/updater/ · https://v2.tauri.app/plugin/global-shortcut/
- Tauri vs Electron : https://dev.to/gethopp/tauri-vs-electron-performance-bundle-size-and-the-real-trade-offs-1el4
- Handy : https://github.com/cjpais/Handy · Hyprnote/Char : https://deepwiki.com/fastrepl/char
- Crates : https://docs.rs/crate/transcribe-rs · https://docs.rs/crate/whisper-rs/latest · https://docs.rs/sherpa-onnx · https://docs.rs/crate/ort/latest · https://docs.rs/crate/llama-cpp-2/latest · https://docs.rs/crate/cpal/latest
- Audio système : https://github.com/insidegui/AudioCap · https://github.com/HEnquist/wasapi-rs · https://docs.rs/crate/screencapturekit/3.1.2
- Wayland : https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.GlobalShortcuts.html
- yt-dlp : https://github.com/yt-dlp/yt-dlp/issues/15012 · ffmpeg : https://www.ffmpeg.org/legal.html
- MCP : https://docs.rs/crate/rmcp/3.12.1 · https://blog.modelcontextprotocol.io/posts/2026-07-28/
- Notion : https://developers.notion.com/page/changelog · https://developers.notion.com/reference/upload-file.md
