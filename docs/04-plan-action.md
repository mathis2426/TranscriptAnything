# 04 — Plan d'action détaillé

> Durées données **à titre indicatif**, en semaines de travail (S), pour un développement piloté par un orchestrateur et des agents IA spécialisés, sous la supervision du porteur de projet. Chaque phase se termine par un **jalon démontrable**.

## 0. Décisions d'architecture retenues (ADR initiaux)

| # | Décision | Justification | Réversibilité |
|---|---|---|---|
| ADR-001 | **Tauri 2 + cœur Rust + UI React/TypeScript** | Bundle léger, inférence native, précédents Handy, Meetily, Vibe | Faible : structurant |
| ADR-002 | **Inférence in-process en Rust, sans Python** | Packaging et signature simples, démarrage rapide | Moyenne |
| ADR-003 *(révisé le 2026-12-08)* | **STT choisi selon le profil de langue** (voir doc 06). Profil « FR+EN mélangés » : **Kyutai stt-1b-en_fr** / **Nemotron Streaming** en live, **Qwen3-ASR 1.7B** en passe finale. Profils monolingues : Parakeet v3 (avec garde-fou anti-dérive) / Canary. Multilingue : Whisper turbo. | Parakeet v3 et Whisper en mode auto **dérivent vers l'anglais** sur du FR spontané mélangé | Élevée : traits `StreamingAsr` / `AsrEngine` |
| ADR-004 | **VAD Silero v6** | Référence, licence MIT | Élevée |
| ADR-005 | **Diarisation sherpa-onnx** + astuce des deux pistes (micro / système) | Sans token HF, sur CPU, Apache-2.0 | Élevée : trait `Diarizer` |
| ADR-006 | **LLM : llama-server (llama.cpp) en sidecar**, modèles GGUF Apache-2.0 (Qwen3.5, Gemma 4, Ministral 3), endpoint compatible OpenAI | Crash isolé, JSON contraint, option « mon Ollama » gratuite | Élevée : trait `LlmClient` |
| ADR-007 | **SQLite + FTS5** (puis sqlite-vec en V2) | Local, robuste, recherche accentuée FR | Moyenne |
| ADR-008 | **MCP : binaire `ta-mcp` stdio (rmcp)**, lecture seule par défaut | Branchable sur Claude Desktop et tout client MCP | Élevée |
| ADR-009 | **Notion via l'API REST officielle**, export à l'initiative de l'utilisateur, token dans le trousseau OS | Déterministe, sans LLM cloud | Élevée |
| ADR-010 | **yt-dlp et ffmpeg (LGPL) en sidecars téléchargés à la demande** | Mises à jour découplées, licences maîtrisées | Élevée |
| ADR-011 | **Jobs lourds dans un process worker** (même binaire, `--worker`) | Un crash FFI ne fait pas tomber l'UI | Moyenne |
| ADR-013 | **Pipeline live en 3 passes** : provisoire (streaming) → final (batch sur l'énoncé) → nettoyage (règles + LLM) ; **3 préréglages de latence** | Texte rapide **et** précis, qui se corrige en direct | Moyenne |
| ADR-014 | **Le nettoyage LLM renvoie des éditions (suppressions de spans), jamais du texte libre** ; verbatim toujours conservé | Pas d'hallucination ni de traduction, diff affichable, auditabilité | Élevée |
| ADR-015 | **Windows x64 plateforme de référence** ; GPU via CUDA (NVIDIA) ou Vulkan, repli CPU ; installeur Windows de test produit par la CI | Décision du porteur ; machines de test réelles sous Windows | Moyenne |
| ADR-016 | **Licence MIT** | Décision du porteur (open source) ; prouve l'absence de fuite de données | Faible |
| ADR-017 | **Gestionnaire de mémoire VRAM → RAM → SSD + calibrage « Tester mon PC »** ; configurations Léger / Équilibré / Qualité proposées, choix final à l'utilisateur | GPU de 6-8 Go : partage du GPU dans le temps, offload partiel, mmap (doc 07) | Élevée |
| ADR-012 | **Zéro télémétrie, aucun réseau pendant le traitement** ; test « hors ligne » en CI | Promesse produit | Non négociable |

> Les ADR 003, 005, 006, 013 et 014 seront **confirmés ou amendés par les spikes de la phase 1**.

---

## Phase 0 — Cadrage & fondations (S1-S2)

**Objectif** : un dépôt prêt pour le travail en parallèle de plusieurs agents.

| Lot | Tâches | Agent | Livrable |
|---|---|---|---|
| 0.1 Décisions produit | Trancher les questions ouvertes (plateforme prioritaire, licence, matériel minimal, intégrations) | Orchestrateur + porteur | `docs/01-contexte.md` mis à jour |
| 0.2 Scaffold monorepo | Workspace Cargo + pnpm, `apps/desktop` (Tauri 2 + React + Vite + TS), `apps/mcp`, crates vides `ta-*`, `rust-toolchain.toml` | Agent DevOps | App « hello » qui se lance sur 3 OS |
| 0.3 Contrats d'interfaces | Dans `ta-core`, définir les traits et types : `AudioSource`, `AsrEngine`, `Diarizer`, `LlmClient`, `Transcript`, `Segment`, `Speaker`, `Job`, `JobEvent`, et les erreurs | **Orchestrateur / Architecte** | Contrats figés, qui permettent ensuite le travail en parallèle |
| 0.4 CI | GitHub Actions : matrice macos-14 / windows / ubuntu ; fmt, clippy, nextest, vitest, `cargo deny` (licences), `cargo audit` | Agent DevOps | CI verte |
| 0.5 Corpus de benchmark | 10-15 extraits FR/EN (réunion 2-4 locuteurs, dictée, YouTube bruité) avec transcription de référence et annotation locuteurs (RTTM) ; **corpus code-switching FR/EN de 45-60 min annoté en langue par mot** ; **jeu d'auto-corrections FR/EN** ; scripts WER/DER/taux de dérive/erasure (cf. doc 06 §3) | Agent QA / Bench | `fixtures/` + `scripts/bench` |
| 0.6 Politique licences | Registre des modèles et dépendances (licence, attribution, usage commercial) | Agent Docs | `docs/licences.md` + `models/catalog.json` v0 |

**Jalon J0** : la CI est verte sur 3 OS, les contrats sont mergés et le corpus de benchmark est disponible.

> **Avancement au 2026-12-08**
> - ✅ 0.2 scaffold : workspace Cargo + pnpm, Tauri 2 + React.
> - ✅ 0.3 contrats `ta-core` : éditions validées, profils de langue, préréglages de latence, moteurs factices.
> - ✅ 0.4 CI 3 OS + `cargo deny`.
> - ✅ 0.5 outillage de mesure (`scripts/bench`) et protocole du corpus. **Reste à enregistrer le corpus** (`fixtures/README.md`), ce qui demande le porteur.
> - ✅ 0.6 registre des licences et catalogue de modèles v0.
> - ✅ Bonus : coquille de l'interface avec vue live simulée.
> - ✅ 0.1 questions tranchées : Windows prioritaire, MIT, GPU 6-8 Go (doc 07).

---

## Phase 1 — Spikes techniques de dérisquage (S2-S4, en parallèle)

Chaque spike est un **prototype jetable**, conduit par un agent dédié dans un **worktree isolé**, et se termine par un court rapport (mesures + recommandation) qui confirme ou amende un ADR.

| Spike | Question | Critère de succès | Agent |
|---|---|---|---|
| **S1 — Banc STT** | Kyutai stt-1b-en_fr, Nemotron Streaming, Qwen3-ASR, Parakeet v3, Canary, Whisper turbo : WER FR/EN, **code-switching** (dérive, WER aux bascules), RTF, latence, RAM, sur CPU / Apple / NVIDIA | WER FR < 10 % ; **0 dérive** ; WER aux bascules < 15 % ; dictée < 1 s | Agent ML |
| **S2 — Capture audio système** | Capture micro + système sur macOS (process taps / ScreenCaptureKit), Windows (WASAPI loopback) et Linux (PipeWire) | 30 min d'appel visio enregistrées en 2 pistes synchronisées sur chaque OS | Agent Audio |
| **S3 — LLM local** | llama-server en sidecar : démarrage, JSON contraint, résumé map-reduce d'une réunion d'1 h, latence de correction de dictée ; **offload GPU/RAM, MoE experts en RAM, mmap SSD sur 6 et 8 Go de VRAM** | Résumé valide en JSON ; correction < 700 ms avec un modèle 2-4B | Agent LLM |
| **S4 — Diarisation** | sherpa-onnx vs pyannote community-1 : DER sur le corpus, vitesse CPU | DER < 20 % ; > 5× temps réel sur CPU | Agent ML |
| **S5 — Dictée système** | Raccourci global push-to-talk + injection (presse-papier / enigo) sur 3 OS, Wayland compris | Insertion fiable dans navigateur, VS Code, Word, Slack | Agent Desktop |
| **S7 — Live auto-correctif** | Prototype du pipeline en 3 passes avec les 3 préréglages ; nettoyage par éditions de spans (JSON GBNF) ; mesure du TTFT, de la finalisation et de l'erasure ; taux de fausses suppressions | Cibles des préréglages tenues ; fausses suppressions < 1 % ; auto-corrections appliquées > 85 % | Agent ML + Agent LLM |
| **S6 — Médias** | yt-dlp (+ Deno) et ffmpeg LGPL en sidecars, téléchargement à la demande, extraction audio 16 kHz | URL YouTube → WAV en < 30 s pour 10 min | Agent Intégrations |

**Dette d'intégration à traiter à la vague 2 (orchestrateur)**
- ✅ `Placement` / `MoeOffload` / `LaunchPlacement` unifiés dans `ta-core::placement` ; le planificateur (`ta-models`) garde `PlannedPlacement` (avec `DoesNotFit`) et le convertit via `to_launch()`.
- ✅ Sémantique de `AudioChunk::t0` précisée (relative au démarrage de la source).
- `AudioSource` sans canal d'événements (périphérique perdu/changé) : trait local `CaptureSource` dans `ta-audio` ; à remonter dans `ta-core` si le pipeline en a besoin.
- ✅ Ajouter à `ta-core` le signal « effacer la dernière injection » (aujourd'hui `CleanReport::erase_previous` dans `ta-llm` et `LiveNotice::ErasePreviousInjection` dans `ta-pipeline`) pour `ta-dictate`.
- ✅ (sans horodatage d'émission) Remonter dans `ta-core::job` les avertissements du pipeline live (`LiveNotice::Warning` : nettoyage reporté/désactivé/repris) et un horodatage d'émission des `JobEvent`.
- ✅ Remonter `CancelToken` (aujourd'hui dans `ta_models::download`, réexporté par `ta-media`) dans `ta-core` pour l'annulation partagée des tâches.
- ✅ Tranché : horodatages `StreamingAsr` **relatifs à l'énoncé** (depuis le dernier `reset`), l'appelant ajoute le décalage (doc de `ta_core::asr::StreamingAsr`) ; `ta-pipeline` doit encore appliquer ce décalage (lot d'intégration). Ancien constat : `ta-pipeline` supposait des horodatages `StreamingAsr` en **temps du flux**, alors que `ta-asr` (Nemotron) les renvoie **relatifs à l'énoncé en cours**. Fixer la règle dans `ta-core::asr` (proposition : temps du flux, le moteur ajoute le décalage) et aligner `ta-asr`.
- Kyutai (`ta-asr`, feature `kyutai`) : ✅ branché sur la dictée en direct dans la **version « carte graphique »** de l'application (feature `asr-kyutai` + `--cfg ta_cuda`, installeur CI `transcript-anything-windows-x64-gpu-setup`, doc 07 §8), avec repli propre sur Nemotron (CPU) et raison affichée. **Jamais exécuté sur un vrai GPU** : à tester sur la RTX 3060 Laptop du porteur (guide de test §4.2). Restent :
  - tailles et SHA-256 des fichiers Kyutai non relevés (huggingface.co inaccessible depuis l'environnement de dev) ;
  - compute capability de la build fixée à 8.6 (RTX 30 et plus récentes) ;
  - bibliothèques CUDA livrées dans l'installeur au lieu d'être téléchargées à la demande ;
  - exe GPU inutilisable sans pilote NVIDIA (chargement différé de `nvcuda.dll` à essayer) ;
  - placements de `model-config.json` ignorés : Kyutai va toujours sur le GPU s'il est utilisable.
- Whisper large-v3-turbo (`ta-asr`, feature `whisper`, whisper.cpp via `whisper-rs`) : ✅ passe finale de la dictée sur le GPU dans la version « carte graphique » (feature `asr-whisper`, mêmes jobs CI, `CMAKE_CUDA_ARCHITECTURES=86`), choix mesuré au doc 06 §2.7 ; repli Qwen3-ASR 0.6B / Parakeet (CPU) avec la raison. Reste :
  - build CUDA et latence non vérifiées sur la vraie machine (pas de nvcc ni de GPU dans l'environnement de dev) ;
  - l'import de fichiers garde la passe finale sur le CPU ;
  - glossaire utilisateur : transmis à Whisper en prompt initial si le pipeline en reçoit un, mais aucun réglage dans l'interface.
- Brancher `LivePipeline` (`ta-pipeline`, spike S7 ✅ en simulation) sur `ta-audio`, sur l'événement Tauri `segment-updated` et sur `ta-dictate`.
- Décider d'un champ `topics` dans `Summary`, ou garder les sujets dans `key_points`.
- Exposer les outils de test (`hwinfo`, `record_meeting`, `llm_lab`, `inject_test`) dans un écran **« Labo / Tester mon PC »** de l'application, pour que le porteur n'ait pas à utiliser `cargo`.

**Jalon J1** : rapport de synthèse des spikes, ADR mis à jour, choix des modèles par défaut figés dans `catalog.json`.

---

## Phase 2 — MVP « Fichiers & YouTube » (S5-S8)

> On commence par le mode **batch**, le plus simple : il fait naître tout le pipeline (ASR → diarisation → LLM → stockage → export) que les autres modes réutiliseront.

| Lot | Contenu | Agent |
|---|---|---|
| 2.1 `ta-models` | Catalogue, détection matériel, téléchargement reprenable + sha256, écran « Modèles » | Agent ML |
| 2.1b Calibrage & mémoire | Écran « Tester mon PC », détection matériel (DXGI/NVML), mini-benchmark, configurations Léger/Équilibré/Qualité, gestionnaire de mémoire (doc 07) | Agent ML + Frontend |
| 2.2 `ta-media` | Import de fichiers (glisser-déposer), URL YouTube, normalisation audio, sous-titres existants en option | Agent Intégrations |
| 2.3 `ta-pipeline` + `ta-asr` | Jobs (file d'attente, progression, annulation, process worker), VAD, chunking, transcription horodatée mot à mot | Agent Core |
| 2.4 `ta-diarize` | Diarisation offline, renommage manuel des locuteurs | Agent ML |
| 2.5 `ta-llm` | Résumé, chapitres, points clés (map-reduce, JSON validé), modèles de prompts FR/EN | Agent LLM |
| 2.6 `ta-store` | SQLite + migrations, FTS5, conservation de l'audio optionnelle | Agent Core |
| 2.7 UI | Bibliothèque, vue transcription (lecteur synchronisé, édition, locuteurs colorés), vue résumé, recherche | Agent Frontend |
| 2.8 `ta-export` | Markdown, TXT, SRT, VTT, JSON, DOCX | Agent Intégrations |
| 2.9 QA | Tests du pipeline sur le corpus (seuils WER/DER), snapshots des exports, test « réseau coupé » | Agent QA |

> **Avancement au 2026-12-09 (bibliothèque et exports)**
> - ✅ 2.6 `ta-store` : SQLite embarqué (rusqlite `bundled`), migrations versionnées (`PRAGMA user_version`), WAL, recherche plein texte FTS5 sur le texte des segments et les titres (tokenizer `unicode61 remove_diacritics 2` : « reunion » trouve « Réunion »), extraits avec positions de surlignage, liste paginée et triée, filtres par origine (dictée / import / réunion), renommage, suppression « sûre » (`secure_delete`, option FTS5 `secure-delete`, purge du WAL ; l'audio n'est effacé que s'il est dans le dossier audio de l'application). Colonne de conservation de l'audio prête, **sans enregistrement de l'audio** pour l'instant.
> - 🟡 2.7 UI : écran **Bibliothèque** (recherche, filtres, tri, renommer, supprimer), **Récemment** sur l'Accueil, vue **Compte rendu** (onglets Résumé / Transcription, locuteurs colorés, export). Restent : **lecteur audio synchronisé** et **édition** du texte et des noms de locuteurs.
> - 🟡 2.8 `ta-export` : Markdown, TXT, SRT, VTT, JSON, testés par snapshots ; export par une boîte « Enregistrer sous » native (`tauri-plugin-dialog`). Reste : **DOCX** (piste : `docx-rs`, MIT, à évaluer).
> - Point d'entrée pour les autres lots : `library::save_transcript(app, &Transcript, Origin)` (application desktop) ; l'import (2.2/2.3) doit l'appeler avec `Origin::Import` en fin de job.
**État des lots 2.2 / 2.3 (décembre 2026) — « Un fichier ou une vidéo », transcription seule**
- ✅ 2.2 `ta-media::prepare` : un fichier local ou une URL YouTube → WAV 16 kHz mono. Installe d'abord les outils manquants (ffmpeg ; yt-dlp + Deno pour YouTube), avec progression et annulation ; récupère titre, durée et chapitres YouTube ; efface la vidéo téléchargée après extraction. Testé avec les faux sidecars (YouTube injoignable depuis l'environnement de dev). Sous-titres existants : pas encore utilisés.
- ✅ 2.3 `ta-pipeline::batch` : lecture du WAV en flux (mémoire bornée), Silero VAD, regroupement en passages de ≈ 15 s (28 s max), ASR par passage avec le moteur du profil (FR ou EN : Parakeet v3 + garde-fou anti-dérive qui re-décode avec Qwen3-ASR 0.6B ; FR+EN mélangés : Qwen3-ASR 0.6B avec indice français), `Transcript` horodaté mot à mot, `JobEvent` de progression, annulation par `CancelToken`. Mesuré sur CPU (4 cœurs, 95 s de FR puis EN bruité) : Parakeet seul ≈ 10× le temps réel, avec garde-fou ≈ 1,5×, Qwen3-ASR seul ≈ 2×.
- ✅ Application : écran « Un fichier ou une vidéo » (dépôt de fichier, lien YouTube, langue, étapes, temps restant, annulation, transcription avec horodatages, « Tout copier »). Commandes `import_*`, événements `import://status`, `import://job-event`, `import://finished` (le `Transcript` final, à enregistrer dans la bibliothèque par `ta-store`).
- ✅ 2.2 (suite) Sous-titres YouTube d'abord : seul le fichier de sous-titres est téléchargé quand la vidéo en a (auteur puis automatiques dans la langue du profil, puis auteur dans la langue d'origine) ; pas d'audio, pas d'ASR, pas de modèle requis. Provenance enregistrée dans la transcription (`ta-core` : champ additif `provenance`, migration `ta-store` n° 2) et affichée (« Sous-titres de l'auteur », « Sous-titres automatiques de YouTube », « Transcription locale »). Testé avec fixtures VTT/SRT et faux sidecar ; non vérifié contre le vrai YouTube.
- ✅ 2.5 (première version) Résumé par IA locale depuis l'onglet « Résumé » du compte rendu : commande `library_summarize`, progression `summary://status`, annulation (`summary_cancel`), modèle = modèle de résumé de la configuration s'il est installé, sinon le modèle de nettoyage (Qwen3.5 2B par défaut), sinon message + bouton « Télécharger le modèle ». Lancé automatiquement après un import par sous-titres. Déroulé horodaté (`Summary.sections`, champ additif), stocké en bibliothèque (`ta-store::set_summary`) et exporté en Markdown. Testé avec un faux LLM ; non vérifié avec un vrai `llama-server`.
- Reste : file d'attente de plusieurs jobs, process worker séparé, diarisation (2.4), résumé (2.5), enregistrement en bibliothèque (2.6), export (2.8), seuil du garde-fou à régler pour le batch (il re-décode beaucoup sur l'audio bruité), Kyutai en batch dans la version « carte graphique ».

**Jalon J2 — Démo** : glisser une vidéo ou coller une URL YouTube → transcription avec locuteurs → résumé et chapitres → export Markdown. Tout se fait hors ligne, sauf le téléchargement YouTube.

---

## Phase 3 — Mode Dictée (S9-S11)

| Lot | Contenu | Agent |
|---|---|---|
| 3.1 `ta-dictate` | Raccourci global (push-to-talk / bascule), overlay d'enregistrement minimal, injection de texte, restauration du presse-papier | Agent Desktop |
| 3.2 Streaming | Pipeline live en 3 passes (doc 06), profils de langue, **préréglages de latence Instantané / Équilibré / Précis** + curseur, garde-fou anti-dérive | Agent Core + Agent ML |
| 3.3 Correction IA | Modes **Brut / Propre / Reformulé / Personnalisé** ; **auto-corrections orales FR/EN** (« non pardon », « I mean »…) par éditions de spans ; glossaire bilingue personnel ; consigne « ne traduis rien » ; diff des corrections | Agent LLM |
| 3.3b Aperçu & injection | Fenêtre d'aperçu flottante (gris → noir → nettoyé) ; politiques d'injection À la fin / Par phrase / Frappe live (expérimentale) ; « efface ça / scratch that » avant et après injection | Agent Desktop + Frontend |
| 3.4 Commandes vocales | « nouvelle ligne », « point », « supprime ça »… traitées de façon **déterministe** | Agent LLM |
| 3.5 Onboarding | Permissions (Micro, Accessibilité macOS), test du raccourci, choix du modèle selon le matériel | Agent Frontend |
| 3.6 Historique | Les dictées sont enregistrées dans la bibliothèque (désactivable) | Agent Core |

> **Avancement au 2026-12-09 (dictée réelle)**
> - ✅ Choix du micro dans le panneau **Dictée réelle** (liste des entrées `ta-audio`, choix mémorisé dans `live-settings.json`, repli sur le micro par défaut avec un message si l'appareil a disparu), avertissement pour les casques Bluetooth « mains libres », **vumètre** pendant l'écoute (`live://level`).
> - ✅ 3.3 (partiel) **Nettoyage par IA locale branché** sur la dictée : `llama-server` (llama.cpp, version épinglée `b13115`, publication GitHub officielle) se télécharge depuis l'écran **Modèles** comme un modèle (ligne « Moteur d'IA locale (llama.cpp) », variante CUDA 12 pour la version carte graphique, Vulkan/CPU sinon) ; le modèle `cleaning` de la configuration choisie est chargé avec son placement (couches GPU) en même temps que les moteurs live et arrêté avec eux ; `LlmCleaner` reçoit le client. Sans moteur ou sans modèle : « règles seules » et la marche à suivre. **Empreintes sha256 des archives llama.cpp non figées** (inaccessibles depuis l'environnement de développement) : à renseigner (`crates/ta-llm/src/runtime.rs`). **Jamais exécuté avec un vrai modèle** : à tester (guide de test §4.4).
> - ✅ Modes **Brut / Propre** (panneau et pastille flottante). **Reformulé** grisé : le contrat d'éditions de `ta-core` (ADR-014, suppressions de spans, mots de remplacement pris dans le segment ou le glossaire) interdit une réécriture ; il faut un nouveau contrat (proposition à arbitrer par l'orchestrateur). Personnalisé : non commencé.
> - ✅ **Échap annule** la dictée en cours (rien n'est inséré) ; Échap n'est un raccourci global que pendant une dictée injectée. Rappel « Échap annuler » dans la pastille.
> **Avancement au 2026-12-09** : ✅ 3.6 — chaque session de dictée (ou « Tester ici ») terminée avec du texte est enregistrée dans la bibliothèque (origine « Dictée », titre tiré des premiers mots), via un crochet `LiveOutput::session_finished` en fin de session. Réglage **« Enregistrer mes dictées dans la bibliothèque »** (activé par défaut) dans **Réglages**.

**Jalon J3** : dictée en français dans n'importe quelle application, latence < 1 s, corrections pertinentes, sur les 3 OS.

---

## Phase 4 — Mode Réunion (S12-S16)

| Lot | Contenu | Agent |
|---|---|---|
| 4.1 `ta-audio` prod | Capture 2 pistes (micro + système) par OS, mixage, AEC, écriture continue sur disque (résistante aux crashs) | Agent Audio |
| 4.2 Live | Transcription en direct auto-corrective (moi / eux) avec couches **verbatim / nettoyé**, scellement des segments, préréglage de latence ; prise de notes horodatée | Agent Core + Frontend |
| 4.3 Post-traitement | À la fin : re-transcription haute qualité, diarisation fine de la piste « eux », chapitres, résumé structuré (décisions, actions avec responsable et échéance, questions ouvertes) | Agent ML + LLM |
| 4.4 Modèles de CR | Gabarits : réunion d'équipe, client, entretien, cours, 1:1 ; personnalisables | Agent LLM |
| 4.5 Détection de réunion | Option : suggestion d'enregistrer quand Zoom, Teams ou Meet utilisent le micro | Agent Desktop |
| 4.6 Conformité | Rappel de consentement à l'enregistrement, politique de rétention, suppression sécurisée | Agent Docs + Frontend |

**État de la phase 4 (décembre 2026) — « Une réunion » v1**
- ✅ Enregistrement (4.1, Windows) : écran « Une réunion » branché sur `ta_audio::DualTrackRecorder` (micro + son du PC en WASAPI loopback), pause / reprise (le son est remplacé par du silence pour garder la chronologie), temps écoulé, barres de niveau des deux pistes, choix du micro (liste de la dictée) avec alerte casque Bluetooth « mains libres ». Dossiers `<données de l'app>/meetings/reunion-<date>/` jamais écrasés. Hors Windows (ou sans sortie audio) : micro seul, avec message.
- ❌ Pas de texte en direct (4.2) en v1, choix assumé : le pipeline live ouvre son propre micro et garde un moteur streaming chargé pendant tout l'appel, en concurrence avec Teams/Zoom pour le processeur et la carte graphique (RTX 3060 6 Go, 16 Go de RAM), pour un brouillon que la passe finale remplace de toute façon. L'écran montre l'état d'enregistrement et les niveaux.
- 🟡 Post-traitement (4.3) : à « Terminer », chaque piste passe dans le pipeline batch de l'import (mêmes modèles, un seul moteur ASR, un second VAD), locuteurs par piste (micro → « Moi », système → « Participants »), fusion horodatée, écho (même phrase sur les deux pistes) gardé une seule fois par une heuristique texte + chevauchement, progression, annulation, « Relancer la transcription ». Enregistré en bibliothèque (`Origin::Meeting`), puis le compte rendu s'ouvre et le résumé local démarre tout seul si un modèle est installé (les prompts existants extraient déjà décisions, actions avec responsable et échéance, questions ouvertes : pas de changement de `ta-llm`). Diarisation de la piste « Participants » : point d'accroche prêt (`meeting::merge::merge_tracks` accepte les tours d'un `Diarizer`), `ta-diarize` encore vide.
- Testé avec de fausses sources audio et de faux moteurs (aucun périphérique, aucun réseau). **Non vérifié** : la capture loopback réelle sous Windows et un vrai appel Teams/Meet/Zoom (guide de test § 4.8).
- Reste : texte en direct, AEC, diarisation fine, chapitres, gabarits de CR (4.4), détection de réunion (4.5), rétention / suppression des enregistrements depuis l'app (4.6), reprise d'un enregistrement interrompu par un plantage.

**Jalon J4** : une visio d'1 h sur Teams, Meet ou Zoom est enregistrée sans bot, avec compte rendu structuré disponible en moins de 5 min après la fin (machine 16 Go).

---

## Phase 5 — Intégrations MCP / API / Notion (S17-S19)

| Lot | Contenu | Agent |
|---|---|---|
| 5.1 `ta-mcp` (stdio) | Outils `search_transcripts`, `list_recordings`, `get_transcript`, `get_summary`, `list_action_items`, `list_speakers` ; ressources `transcript://{id}` ; prompts « résumer », « extraire les actions ». Lecture seule par défaut. Lancement depuis l'app. | Agent Intégrations |
| 5.2 Outils d'écriture (option) | `transcribe_file`, `transcribe_url` (déclenchent un job local) | Agent Intégrations |
| 5.3 `ta-api` | API HTTP locale (127.0.0.1, token, vérification de l'Origin, désactivée par défaut) + MCP Streamable HTTP | Agent Intégrations |
| 5.4 `ta-notion` | Connexion (token d'intégration dans le trousseau), choix de la page ou base cible, export transcription + résumé + actions, pièce jointe SRT | Agent Intégrations |
| 5.5 Doc utilisateurs | Guide « Brancher Transcript Anything à Claude Desktop / Cursor », guide Notion | Agent Docs |
| 5.6 QA | Conformité MCP (MCP Inspector CLI), tests d'intégration Notion sur un espace de test | Agent QA |

**Avancement (projets, hors calendrier initial)** : les **Projets** (synthèse par thèmes de vidéos, fichiers, documents et pages web, voir doc 03 § 2.7 bis) sont livrés avec l'export de leur synthèse vers Notion (5.4 partiel : connexion par clé d'intégration dans le trousseau, choix de la page parente, création puis mise à jour de la même page). Restent pour 5.4 : export d'une transcription seule, base Notion cible, pièce jointe SRT.

**Jalon J5** : depuis Claude Desktop, demander « Quelles actions m'ont été assignées dans mes réunions cette semaine ? » → réponse fondée sur la bibliothèque locale. Export d'un CR dans Notion en 1 clic.

---

## Phase 6 — Durcissement & bêta publique (S20-S23)

| Lot | Contenu | Agent |
|---|---|---|
| 6.1 Packaging | DMG notarisé, MSI/NSIS signé (Azure Artifact Signing), AppImage/deb/rpm ; signature des sidecars ; auto-update signé | Agent DevOps |
| 6.2 Variantes GPU | Build Metal / Vulkan par défaut, artefact CUDA optionnel | Agent DevOps |
| 6.3 Performance | Profilage mémoire et CPU, modèles adaptés au matériel, gestion batterie | Agent Core |
| 6.4 Audit confidentialité | Vérification qu'aucun appel réseau n'a lieu hors des actions explicites ; doc « Privacy » ; revue de sécurité (API locale, MCP) | Agent QA + `/security-review` |
| 6.5 UX & i18n | Interface FR/EN, accessibilité, raccourcis, thème clair/sombre | Agent Frontend |
| 6.6 Bêta | Programme de bêta-testeurs, canal de retours, crash reports **locaux et opt-in** | Orchestrateur |

**Jalon J6** : **v0.1 bêta** publique signée sur les 3 OS.

---

## V2 et au-delà (backlog priorisé)

1. Enrôlement de voix (reconnaître les participants récurrents).
2. Recherche sémantique (sqlite-vec + embeddings multilingues) et **questions-réponses sur tout l'historique**.
3. Diarisation live (Sortformer / Nemotron Diarization).
4. Intégrations Obsidian, Google Docs, Slack, webhooks.
5. Dictée contextuelle (texte autour du curseur, en local).
6. Traduction (Canary), sous-titrage incrusté.
7. Synchronisation multi-appareils chiffrée de bout en bout, puis mobile.

---

## Calendrier synthétique

```
S1  S2  S3  S4  S5  S6  S7  S8  S9  S10 S11 S12 S13 S14 S15 S16 S17 S18 S19 S20 S21 S22 S23
[P0 ]                                                                                       J0
    [ P1 Spikes ]                                                                            J1
                [   P2 MVP Fichiers/YouTube  ]                                               J2
                                [ P3 Dictée  ]                                               J3
                                            [    P4 Réunions     ]                           J4
                                                                [ P5 MCP/API/Notion]         J5
                                                                            [ P6 Bêta     ]  J6
```

## Indicateurs de suivi

| Indicateur | Cible bêta |
|---|---|
| WER FR (corpus interne) | < 8 % (batch), < 10 % (dictée) |
| Code-switching FR/EN | 0 dérive ; WER aux bascules < 15 % ; WER global < 12 % |
| Live (Équilibré) | TTFT ≤ 800 ms ; finalisation ≤ 1,5 s |
| Nettoyage | fausses suppressions < 1 % ; auto-corrections appliquées > 85 % |
| DER réunions | < 15 % (avec l'astuce 2 pistes) |
| Latence dictée (fin de parole → texte) | < 1 s (p90) |
| Délai du CR après une réunion d'1 h (16 Go) | < 5 min |
| Appels réseau non sollicités | **0** |
| Taille de l'installeur (hors modèles) | < 60 Mo |
| Couverture de tests du cœur Rust | > 70 % |

## Risques projet

| Risque | Probabilité | Impact | Mitigation |
|---|---|---|---|
| Capture audio système instable sur un OS | Moyenne | Fort | Spike S2 tôt, backends multiples, OS prioritaire d'abord |
| Qualité du résumé insuffisante avec de petits LLM | Moyenne | Moyen | Map-reduce, jeu d'évaluation, option « mon Ollama / modèle plus gros » |
| Aucun moteur ne gère bien le FR/EN mélangé | Moyenne | Fort | Matrice de test S1, post-correction LLM bilingue, glossaire, puis fine-tuning léger sur données synthétiques |
| Licences de modèles (NVIDIA, pyannote) | Moyenne | Fort | Registre des licences, alternatives prêtes (Whisper MIT), revue juridique avant la bêta |
| Dérive de périmètre (3 produits en 1) | Élevée | Fort | Phasage strict, moteur commun, chaque phase livrable seule |
| YouTube qui casse yt-dlp | Élevée | Faible | Mise à jour découplée, fonction optionnelle |
| Concurrence (Superwhisper, Anarlog) | Élevée | Moyen | Différenciation open source + multiplateforme + MCP corpus |
