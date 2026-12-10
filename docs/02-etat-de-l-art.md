# 02 — État de l'art (décembre 2026)

> Synthèse de trois agents de recherche (moteurs STT, diarisation et LLM locaux, analyse concurrentielle), faite le 2026-12-08 à partir de recherches web.
> **Limite** : certains sites (huggingface.co, arxiv.org…) n'étaient pas joignables depuis l'environnement de recherche. Les chiffres viennent d'extraits recoupés et sont **indicatifs**. Ils seront confirmés par notre propre banc d'essai (phase 1).

---

## 1. Moteurs de reconnaissance vocale (STT) locaux

### 1.1 Ce qui a changé depuis 2025
- **Whisper n'a pas de successeur ouvert** : la gamme ouverte d'OpenAI s'arrête à large-v3 / large-v3-turbo.
- Le haut de l'**Open ASR Leaderboard** (anglais) est tenu par de nouveaux modèles ouverts, autour de 5,3-5,8 % de WER : Nemotron 3.5 Transcribe (NVIDIA), Qwen3-ASR-1.7B, Cohere Transcribe, Granite Speech 4.1. Whisper large-v3 est à environ 7,4 %.
- **NVIDIA Parakeet TDT 0.6B v3** est devenu le standard des applications de dictée locales : il est très rapide sur CPU et excellent en français.
- Des **runtimes unifiés** apparaissent : **transcribe.cpp** (GGUF, juin 2026, Whisper + Parakeet + Canary + Qwen3-ASR…, Metal/Vulkan/CUDA) et **sherpa-onnx** (VAD + ASR + diarisation).
- Des modèles **nativement streaming** existent : Voxtral Realtime 4B (Apache-2.0), Kyutai stt-1b-en_fr, Nemotron 3.5 ASR Streaming.

### 1.2 Comparatif (focus français)

| Modèle | Licence | WER FR indicatif | Matériel | Streaming | Timestamps mot |
|---|---|---|---|---|---|
| **Parakeet TDT 0.6B v3** | CC-BY-4.0 (à confirmer) | **≈ 5,2 %** (FLEURS), 25 langues EU | **CPU ok** (int8 ≈ 30× temps réel), GPU, Metal/MLX | Par segments (VAD) | **Natif** |
| **Canary-1B-v2** | CC-BY-4.0 | **≈ 3,4-4,9 %** | GPU conseillé | Non | Aligneur externe |
| Whisper large-v3 | MIT | ≈ 6,3-7,2 % | GPU 6-10 Go | Surcouche | Via alignement |
| **Whisper large-v3-turbo** | MIT | ≈ 8 % | CPU possible, GPU/Metal confortable | Pseudo | Via alignement |
| whisper-large-v3-french-distil (communauté) | MIT | ≈ 9 % | Rapide | Pseudo | Oui |
| Voxtral Realtime 4B | Apache-2.0 | ≈ 10 % | GPU ≈ 9 Go | **Natif** (80 ms-2,4 s) | ? |
| Kyutai stt-1b-en_fr | CC-BY-4.0 | Bon (FR/EN seulement) | GPU / Apple | **Natif** (≈ 0,5 s) | Oui |
| Qwen3-ASR 0.6B/1.7B | Apache-2.0 | FR supporté (non mesuré) | GPU | Oui | Aligneur |
| Moonshine v2 | MIT (EN) / NC (autres langues) | Pas de FR | Edge | Natif | Partiel |
| Vosk | Apache-2.0 | 11-22 % (faible) | CPU léger | Oui | Oui |

**VAD** : **Silero VAD v6** (MIT) est la référence ; il est intégré à whisper.cpp, faster-whisper et sherpa-onnx. TEN VAD est écarté : sa licence est restrictive.

**Streaming Whisper** : LocalAgreement (whisper_streaming) a été supplanté par SimulStreaming. Les modèles nativement streaming rendent ces surcouches moins nécessaires.

### 1.3 Recommandation

> ⚠️ **Révisé le 2026-12-08** : Parakeet v3 et Whisper (en mode auto) **dérivent vers l'anglais** sur du français spontané mélangé d'anglais. Pour le profil « FR+EN mélangés », voir [06 — Bilingue & live auto-correctif](06-live-bilingue-autocorrection.md) : Kyutai stt-1b-en_fr / Nemotron Streaming en live, Qwen3-ASR en passe finale. Le tableau ci-dessous reste valable pour les **profils monolingues**.

| Usage | Par défaut | Plan B |
|---|---|---|
| **Dictée temps réel** | **Parakeet TDT 0.6B v3 int8** + Silero VAD (via sherpa-onnx / transcribe-rs) : latence perçue 300-600 ms, CPU seul | Voxtral Realtime / Kyutai (GPU, vrai streaming) ; Whisper small (petites machines) |
| **Batch FR/EN** (réunions, fichiers) | **Parakeet v3** (rapide, précis) | Canary-1B-v2 (mode « haute précision » GPU) |
| **Batch multilingue** (fichiers) | **Whisper large-v3-turbo** (99 langues) via whisper.cpp | Qwen3-ASR-1.7B |

➡️ À valider par le **banc d'essai interne** (spike S1) : WER, RTF et latence sur des réunions FR réelles, de la dictée et des fichiers audio et vidéo, sur CPU x86, GPU NVIDIA et Mac M-series.

---

## 2. Diarisation (qui parle quand ?)

| Solution | DER indicatif | Vitesse | Licence / accès | Verdict |
|---|---|---|---|---|
| **sherpa-onnx** (segmentation pyannote 3.0 + embeddings WeSpeaker / 3D-Speaker) | ≈ pyannote 3.x | Rapide en C++ / CPU | Apache-2.0, **sans token HF** | ✅ **Par défaut** (embarquable, bindings Rust) |
| pyannote 4 + community-1 | AMI 19,9 % | CPU ≈ 1,5-2× temps réel | Poids CC-BY-4.0, **accès gated HF** | Mode « qualité » (GPU), après revue juridique |
| DiariZen | **AMI 13,9 %** (meilleur) | Lent | **Poids non commerciaux** | ❌ Référence de benchmark seulement |
| Streaming Sortformer v2.1 | Bon | Streaming, ONNX communautaire | NVIDIA Open Model License | À évaluer pour le live (≤ 4 locuteurs) |
| Nemotron 3 Diarization (sept. 2026) | 14,7 % (provisoire) | Streaming | OpenMDW | À surveiller (≤ 8 locuteurs, pas d'ONNX) |

**Astuces produit**
- Enregistrer **deux pistes séparées** (micro = « moi », audio système = « les autres ») donne une diarisation moi/eux gratuite et fiable.
- **Enrôlement de voix** : aucun pipeline open source ne le fait. On calcule un embedding moyen sur 10-60 s de voix, stocké localement, puis on compare chaque cluster par similarité cosinus avec un seuil calibré. Le même extracteur sert à la diarisation (prévu en V2).

---

## 3. LLM locaux (résumé, chapitres, actions, correction de dictée)

### 3.1 Runtimes
| Runtime | Licence | Verdict |
|---|---|---|
| **llama.cpp / llama-server** | MIT | ✅ **Retenu, en sidecar** : universel (CPU/CUDA/Metal/Vulkan), sortie JSON contrainte (`json_schema` / GBNF), crash isolé |
| Ollama | MIT | Option « utiliser mon Ollama existant » (endpoint compatible OpenAI) |
| MLX | MIT | Accélération optionnelle sur Mac |
| LM Studio | Propriétaire | ❌ Non redistribuable |
| vLLM | Apache-2.0 | ❌ Orienté serveur |

### 3.2 Modèles recommandés (GGUF Q4_K_M, licences Apache-2.0)
| RAM | Dictée (< 1 s) | Résumé / chapitres / actions |
|---|---|---|
| 8 Go | Qwen3.5-2B ou Gemma 4 E2B | Qwen3.5-4B / Ministral 3 3B |
| 16 Go | Qwen3.5-4B | **Qwen3.5-9B**, Gemma 4 12B, **Ministral 3 8B** (très bon en FR) |
| 32 Go et plus | Ministral 3 8B | **Qwen3.6-35B-A3B** / Gemma 4 26B-A4B (MoE, rapides sur CPU) |

Aucun benchmark français fiable n'existe pour les petits modèles : **il faut construire notre propre jeu d'évaluation FR/EN**.

### 3.3 Techniques
- **Longues réunions (2 h ≈ 25-30 k tokens)** : traitement en **map-reduce**.
  - Map : blocs de 10-15 min alignés sur les tours de parole, chacun produisant un JSON contraint (`sujets`, `decisions`, `actions{qui, quoi, échéance}`, `résumé_partiel`).
  - Reduce : fusion et déduplication des blocs.
- **Chapitres** : détection des ruptures de sujet par embeddings, puis un titre donné par le LLM.
- **Dictée** : petit modèle sans raisonnement, température 0, consigne « corrige sans changer le sens ». **Commandes vocales gérées de façon déterministe** (règles / GBNF). Affichage du diff des corrections.
- **Toujours valider le JSON** produit (llama.cpp ne gère qu'une partie de JSON Schema) et relancer en cas d'échec.

---

## 4. Paysage concurrentiel

### 4.1 Cartographie
| | **Dictée** | **Réunions** | **Fichiers / vidéo** |
|---|---|---|---|
| **Cloud** | Wispr Flow, Aqua, Willow | Otter, Fireflies, tl;dv, Granola, Notion AI, Krisp, Wispr Notetaker | — |
| **Local** | VoiceInk, Handy, OpenWhispr, Hex, Spokenly, Whispering | Anarlog (ex-Hyprnote), Meetily, Talat | MacWhisper, Buzz, Vibe, noScribe, Aiko, Scriberr |
| **Local, plusieurs modes** | **Superwhisper** (fermé, centré Mac, Windows incomplet), **MacWhisper** (Mac uniquement) | | |

### 4.2 Acteurs clés
| Produit | Modèle | Plateformes | Licence | Notes |
|---|---|---|---|---|
| Superwhisper | Local + cloud | Mac (Windows partiel) | Propriétaire, environ 8,5 $/mois | Dictée + réunions + fichiers + MCP. **Concurrent le plus direct** |
| MacWhisper | Local | Mac | Environ 60 € une fois | Fichiers, réunions, diarisation, dictée |
| Wispr Flow | **Cloud** | Mac/Win/mobile | 12-15 $/mois | Dictée contextuelle de référence ; Notetaker depuis août 2026 |
| Handy | Local | Mac/Win/Linux | **MIT** | Tauri + Parakeet : modèle technique pour la dictée |
| Meetily | Local | Mac/Win | MIT | Tauri + Rust : modèle pour les réunions |
| Anarlog (ex-Hyprnote) | Local d'abord | Mac/Win/Linux | MIT (sauf `enterprise/`) | Réunions + MCP, **pas de dictée** |
| Granola | Transcription cloud | Mac/Win/iOS | 14 $/u/mois | Notes augmentées, MCP |
| Buzz | Local | Mac/Win/Linux | MIT | Seul outil local qui gère **les URL YouTube** |

### 4.3 Table stakes (indispensables en 2026)
- STT local Parakeet/Whisper accéléré.
- Raccourci global avec collage dans n'importe quelle application.
- Nettoyage LLM avec modes.
- Vocabulaire personnalisé.
- Capture audio système **sans bot**.
- Transcription live.
- Résumé avec modèles.
- Diarisation.
- Exports md/txt/srt/vtt/docx.
- **MCP**.

### 4.4 Différenciation de Transcript Anything
1. **Le seul tout-en-un local, ouvert et multiplateforme** : dictée + réunions + fichiers audio et vidéo, à parité Mac, Windows et Linux. En résumé : « le Superwhisper + Granola open source ».
2. **Bibliothèque unifiée et interrogeable** : recherche plein texte (puis sémantique), mémoire vocale exposée via **MCP orienté corpus** pour que Claude, Cursor ou n'importe quel agent l'interroge sans cloud.
3. **Moteur et vocabulaire partagés** entre les modes : ce qui est appris en dictée profite aux réunions.
4. **Confidentialité vérifiable** : code ouvert, mode hors-ligne strict, zéro télémétrie.
5. **Import de fichiers audio et vidéo en local** : rare sur le marché.

### 4.5 Risques marché
- La dictée basique devient une commodité (Apple SpeechAnalyzer, Windows Fluid Dictation).
- Superwhisper et Anarlog avancent vite.
- La diarisation **live** en local reste difficile.

### 4.6 Dépôts dont s'inspirer
- **MIT (réutilisables)** : cjpais/Handy, Zackriya-Solutions/meetily, fastrepl/anarlog (hors `enterprise/`), thewh1teagle/vibe, chidiwilliams/buzz, braden-w/whispering, OpenWhispr, kitlangton/Hex.
- **GPL / AGPL : s'en inspirer sans copier** : VoiceInk, noScribe, whisper-writer, whishper.

---

## 5. Sources principales
- Open ASR Leaderboard : https://huggingface.co/blog/open-asr-leaderboard
- Parakeet v3 : https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3 · Canary : https://huggingface.co/nvidia/canary-1b-v2
- Voxtral Realtime : https://huggingface.co/mistralai/voxtral-mini-4b-realtime-2602 · Kyutai : https://github.com/kyutai-labs/delayed-streams-modeling
- transcribe.cpp : https://github.com/handy-computer/transcribe.cpp · sherpa-onnx : https://github.com/k2-fsa/sherpa-onnx · whisper.cpp : https://github.com/ggml-org/whisper.cpp
- SimulStreaming : https://github.com/ufal/SimulStreaming · WhisperLiveKit : https://github.com/QuentinFuxa/WhisperLiveKit
- pyannote community-1 : https://pyannote.ai/blog/community-1 · DiariZen : https://github.com/BUTSpeechFIT/DiariZen · Sortformer : https://huggingface.co/nvidia/diar_streaming_sortformer_4spk-v2.1
- Gemma 4 : https://blog.google/innovation-and-ai/technology/developers-tools/gemma-4/ · Qwen3.5 : https://artificialanalysis.ai/articles/qwen3-5-small-models · Ministral 3 : https://mistral.ai/news/mistral-3
- llama.cpp grammaires : https://raw.githubusercontent.com/ggml-org/llama.cpp/HEAD/grammars/README.md
- Superwhisper MCP : https://superwhisper.com/blog/cli-mcp · Wispr Notetaker : https://9to5mac.com/2026/08/05/wispr-flow-takes-on-ai-meeting-assistants-with-notetaker-its-first-product-beyond-dictation/
- Handy : https://github.com/cjpais/Handy · Meetily : https://github.com/Zackriya-Solutions/meetily · Anarlog : https://raw.githubusercontent.com/fastrepl/anarlog/main/README.md · Talat : https://techcrunch.com/2026/03/24/talats-ai-meeting-notes-stay-on-your-machine-not-in-the-cloud/
