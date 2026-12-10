# Registre des licences — modèles et composants tiers

> Lot 0.6 (phase 0). État au **2026-12-08**. Version machine : [`models/catalog.json`](../models/catalog.json) (schéma : [`models/catalog.schema.json`](../models/catalog.schema.json)), lu par `crates/ta-models`.
>
> **Méthode et limites.** Recherches web du 2026-12-08. `huggingface.co` et `k2-fsa.github.io` n'étaient **pas joignables** depuis l'environnement : les cartes de modèles Hugging Face n'ont pas pu être lues directement. Les licences ont été recoupées via les extraits des moteurs de recherche, les miroirs, les rapports techniques et, quand c'était possible, les fichiers `LICENSE` / `README` des dépôts GitHub (lus directement).
> - **✅ confirmé** : lu sur la source primaire (fichier LICENSE / README amont, page officielle) ou sur plusieurs sources concordantes dont la carte officielle.
> - **⚠️ à vérifier** : déduit de miroirs ou de sources secondaires, ou sources contradictoires. Champ `license_verified: false` dans le catalogue.
>
> Ce registre n'est **pas un avis juridique**. Voir la dernière section.

**Règles du projet** (CLAUDE.md) : toute nouvelle dépendance ou tout nouveau modèle doit être ajouté ici **et** dans `models/catalog.json` avant d'être utilisé. Une entrée `default` du catalogue ne peut jamais avoir `commercial_use: false` (vérifié par les tests de `ta-models`). Les crates Rust sont couverts séparément par `cargo deny` (lot 0.4).

Légende des colonnes :
- **Commercial** : usage dans un produit commercial autorisé par la licence des poids / du code.
- **Attribution** : mention obligatoire (dans l'écran *À propos* et/ou à côté du binaire).
- **Gated** : téléchargement conditionné (compte + acceptation de conditions + token HF).
- **Installeur** : la licence permet d'embarquer le fichier dans l'installeur (par défaut, les modèles sont **téléchargés à la demande**, ADR-010 / doc 03 §2.8).

---

## 1. Modèles de reconnaissance vocale (ASR)

| Modèle | Licence | Commercial | Attribution | Gated | Installeur | Statut | Vérif. | Sources |
|---|---|---|---|---|---|---|---|---|
| **Kyutai stt-1b-en_fr** (poids) | CC-BY-4.0 | Oui | **Oui** (CC-BY : auteur, licence, lien, modifications) | Non | Oui | **Retenu** — live + final, profil FR+EN (GPU/Apple) | ✅ README amont : « The weights for the speech-to-text models are released under the CC-BY 4.0 license » ; code Python MIT, backend Rust Apache-2.0 | [HF](https://huggingface.co/kyutai/stt-1b-en_fr) · [GitHub](https://github.com/kyutai-labs/delayed-streams-modeling) |
| **NVIDIA Nemotron 3.5 ASR Streaming 0.6B** | OpenMDW-1.1 (nom, pas d'ID SPDX vérifié) | Oui (licence permissive) | **Oui** (conserver licence et avis) | Non | Oui (à confirmer) | **Retenu** — live CPU, tous profils live | ⚠️ OpenMDW-1.1 selon la page NIM (via extraits) et plusieurs miroirs ; un miroir MLX cite la *NVIDIA Open Model License*, un port Core ML une licence d'évaluation non commerciale (discussion ouverte) | [HF](https://huggingface.co/nvidia/nemotron-3.5-asr-streaming-0.6b) · [NIM](https://build.nvidia.com/nvidia/nemotron-asr-streaming/modelcard) · [discussion Core ML](https://huggingface.co/FluidInference/Nemotron-3.5-ASR-Streaming-Multilingual-0.6b-CoreML/discussions/2) |
| **Qwen3-ASR 1.7B** | Apache-2.0 | Oui | Oui (avis de licence / NOTICE) | Non | Oui | **Retenu** — passe finale FR+EN | ⚠️ rapport technique (arXiv 2601.21337) + miroirs ; carte officielle non lue | [arXiv](https://arxiv.org/abs/2601.21337) · [GitHub](https://github.com/QwenLM/Qwen3-ASR) |
| Qwen3-ASR 0.6B | Apache-2.0 | Oui | Oui (avis) | Non | Oui | Candidat (passe 2 légère) | ⚠️ idem ; GGUF transcribe.cpp confirmé | [GGUF](https://huggingface.co/handy-computer/Qwen3-ASR-0.6B-gguf) |
| **NVIDIA Parakeet TDT 0.6B v3** | CC-BY-4.0 | Oui | **Oui** | Non | Oui | **Retenu** — profils monolingues (avec garde-fou) | ⚠️ CC-BY-4.0 sur HF et NGC (« ready for commercial/non-commercial use ») **mais** build.nvidia.com cite la *NVIDIA Open Model License* | [HF](https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3) · [NGC](https://catalog.ngc.nvidia.com/orgs/nim/nvidia/containers/parakeet-0.6b-tdt/-) |
| NVIDIA Canary-1B-v2 | CC-BY-4.0 | Oui | **Oui** | Non | Oui | Candidat (haute précision GPU) | ✅ carte HF (« governed by the CC-BY-4.0 license », « ready for commercial use ») | [HF](https://huggingface.co/nvidia/canary-1b-v2) · [blog NVIDIA](https://blogs.nvidia.com/blog/speech-ai-dataset-models) |
| **Whisper large-v3-turbo** | MIT | Oui | Oui (avis MIT) | Non | Oui | **Retenu** — batch multilingue | ✅ dépôt officiel `openai/whisper-large-v3-turbo` tagué MIT ; OpenAI publie code et poids sous MIT | [HF](https://huggingface.co/openai/whisper-large-v3-turbo) · [S. Willison](https://simonwillison.net/2024/Oct/1/whisper-large-v3-turbo-model) |
| Whisper large-v3 | MIT | Oui | Oui (avis MIT) | Non | Oui | Candidat | ✅ | [HF](https://huggingface.co/openai/whisper-large-v3) |

**Conversions** : les fichiers réellement téléchargés sont des conversions (GGUF `handy-computer/*`, `ggerganov/whisper.cpp`, exports ONNX sherpa-onnx). Elles **héritent** de la licence amont ; pour CC-BY, la quantification est une **modification** à signaler dans l'attribution (« converti au format GGUF »).

## 2. VAD et diarisation

| Modèle | Licence | Commercial | Attribution | Gated | Installeur | Statut | Vérif. | Sources |
|---|---|---|---|---|---|---|---|---|
| **Silero VAD v6** | MIT | Oui | Oui (avis MIT, © Silero Team) | Non | **Oui** (≈ 2 Mo, candidat à l'embarquement) | **Retenu** (ADR-004) | ✅ LICENSE amont lu (« MIT License — Copyright (c) 2020-present Silero Team »). D'anciennes pages affichent encore un badge CC BY-NC : obsolète | [GitHub](https://github.com/snakers4/silero-vad) |
| **Segmentation pyannote 3.0** (export ONNX sherpa-onnx) | MIT | Oui | Oui (© 2022 CNRS) | Amont : **oui** (conditions HF) ; release sherpa-onnx : non | Oui | **Retenu** (ADR-005) | ✅ carte HF `license: mit` ; l'archive sherpa-onnx contient le LICENSE | [HF](https://huggingface.co/pyannote/segmentation-3.0) · [sherpa-onnx](https://github.com/k2-fsa/sherpa-onnx) |
| **WeSpeaker ResNet34-LM (VoxCeleb)** — embeddings | CC-BY-4.0 | Oui | **Oui** | Non | Oui | **Retenu** (embeddings par défaut) | ⚠️ WeSpeaker : « le modèle suit la licence de son jeu de données » (VoxCeleb, CC-BY-4.0) ; carte pyannote tagguée CC-BY-4.0 ; certains miroirs disent Apache-2.0 | [WeSpeaker](https://github.com/wenet-e2e/wespeaker/blob/master/docs/pretrained.md) · [HF pyannote](https://huggingface.co/pyannote/wespeaker-voxceleb-resnet34-LM) |
| 3D-Speaker ERes2Net / CAM++ — embeddings | Apache-2.0 | Oui | Oui (avis) | Non | Oui | Candidat | ⚠️ Apache-2.0 déduite du projet 3D-Speaker / d'un miroir ERes2NetV2 ; non confirmée pour le fichier sherpa-onnx exact. Modèle `zh-cn` entraîné sur du chinois | [3D-Speaker](https://github.com/modelscope/3D-Speaker) |
| pyannote **community-1** | CC-BY-4.0 | Oui | **Oui** | **Oui** (compte HF + conditions + token) | Juridiquement oui (CC-BY), mais contourne le gate : **à valider** | Candidat (mode « qualité », S4) | ✅ carte HF + blog pyannote ; texte exact des conditions du gate non lu | [HF](https://huggingface.co/pyannote/speaker-diarization-community-1) · [blog](https://pyannote.ai/blog/community-1) |
| DiariZen (WavLM, BUT) | Poids **CC-BY-NC-4.0** ; code MIT | **Non** | — | Non | **Non** | **Écarté** (benchmark interne seulement) | ✅ README amont : « The pre-trained model weights are released under the CC BY-NC 4.0 license » | [GitHub](https://github.com/BUTSpeechFIT/DiariZen) |

*Hors registre v0, à surveiller* : Streaming Sortformer v2.1 (NVIDIA Open Model License, live ≤ 4 locuteurs), Nemotron 3 Diarization (OpenMDW, sans ONNX). À ajouter ici avant tout test produit. Attention aussi aux modèles **reverb-diarization** (Rev) proposés dans la doc sherpa-onnx : **non commerciaux**.

## 3. LLM (GGUF, via llama.cpp)

| Modèle | Licence | Commercial | Attribution | Gated | Installeur | Statut | Vérif. | Sources |
|---|---|---|---|---|---|---|---|---|
| Qwen3.5 2B | Apache-2.0 | Oui | Oui (avis) | Non | Oui | Candidat (dictée 8 Go) ; modèle de nettoyage de la dictée par défaut quand *Tester mon PC* n'en a pas choisi d'autre | ✅ famille 0.8B/2B/4B/9B annoncée Apache-2.0 (mars 2026), cartes HF | [HF 2B](https://huggingface.co/Qwen/Qwen3.5-2B) · [Artificial Analysis](https://artificialanalysis.ai/articles/qwen3-5-small-models) |
| **Qwen3.5 4B** | Apache-2.0 | Oui | Oui (avis) | Non | Oui | **Retenu** provisoire (nettoyage, résumé 8 Go) | ✅ (déclaration de famille ; carte 4B non lue isolément) | idem |
| **Qwen3.5 9B** | Apache-2.0 | Oui | Oui (avis) | Non | Oui | **Retenu** provisoire (résumé 16 Go) | ✅ carte HF `license: apache-2.0` | [HF 9B](https://huggingface.co/Qwen/Qwen3.5-9B) |
| Gemma 4 E2B / E4B | Apache-2.0 | Oui | Oui (avis) | Non (à confirmer sur HF) | Oui | Candidats | ✅ billet Google : premier Gemma sous Apache-2.0 ; cartes HF E2B/E4B | [Google](https://blog.google/innovation-and-ai/technology/developers-tools/gemma-4/) · [HF E2B](https://huggingface.co/google/gemma-4-E2B) |
| Gemma 4 12B (« Unified ») | Apache-2.0 | Oui | Oui (avis) | ? | Oui | Candidat | ⚠️ présent dans la doc développeur (5 tailles) mais absent du billet de lancement ; licence présumée identique | [ai.google.dev](https://ai.google.dev/gemma/docs/core/model_card_4) |
| Ministral 3 3B / 8B (Instruct 2512) | Apache-2.0 | Oui | Oui (avis) | Non | Oui | Candidats | ✅ annonce Mistral, cartes HF, arXiv 2601.08584 | [Mistral](https://mistral.ai/news/mistral-3) · [HF 8B](https://huggingface.co/mistralai/Ministral-3-8B-Instruct-2512) |
| Qwen3.6-35B-A3B (MoE) | Apache-2.0 | Oui | Oui (avis) | Non | Oui (≈ 20 Go : téléchargement seulement) | Candidat (32 Go +) | ⚠️ miroirs (GGUF Unsloth, galerie Raschka) ; LICENSE Qwen non lu. La version **NVIDIA NIM** ajoute la *NVIDIA Open Model License* : ne pas l'utiliser | [GGUF](https://huggingface.co/unsloth/Qwen3.6-35B-A3B-GGUF) · [NGC](https://catalog.ngc.nvidia.com/orgs/nim/teams/qwen/models/qwen3.6-35b-a3b) |

**GGUF tiers** (Unsloth, bartowski…) : ils héritent de la licence amont, mais un dépôt dérivé peut changer de licence (ex. un fine-tune Qwen3.5-2B publié sous BSL 1.1). Vérifier le champ `license` du dépôt GGUF **au moment de figer la révision** (S1/S3), et préférer les GGUF officiels de l'éditeur quand ils existent.

## 4. Runtimes et composants tiers

| Composant | Licence | Commercial | Attribution | Installeur | Statut | Vérif. | Sources |
|---|---|---|---|---|---|---|---|
| **sherpa-onnx** (k2-fsa) | Apache-2.0 | Oui | Oui (LICENSE + NOTICE éventuel) | Oui (lié) | **Retenu** (VAD, diarisation, ASR ONNX) | ✅ LICENSE amont lu | [GitHub](https://github.com/k2-fsa/sherpa-onnx) |
| **whisper.cpp** (ggml) | MIT | Oui | Oui | Oui (lié) | **Retenu** (Whisper) | ✅ LICENSE amont lu (© The ggml authors) | [GitHub](https://github.com/ggml-org/whisper.cpp) |
| **llama.cpp / llama-server** | MIT | Oui | Oui | Sidecar **téléchargé à la demande** (écran Modèles, ligne « Moteur d'IA locale (llama.cpp) ») | **Retenu** (ADR-006) — nettoyage de la dictée, version épinglée `b13115` | ✅ LICENSE amont lu. Les archives Windows officielles contiennent aussi les bibliothèques `ggml` (MIT) ; leurs autres DLL éventuelles sont à inventorier avant la version publique | [GitHub](https://github.com/ggml-org/llama.cpp) |
| **transcribe.cpp** | MIT (ggml et miniz vendorisés : MIT) | Oui | Oui (+ THIRD-PARTY-LICENSES.md) | Oui (lié) | Candidat runtime unique (Nemotron, Qwen3-ASR, Parakeet, Canary) | ✅ README amont lu. **Ne gère pas Kyutai** | [GitHub](https://github.com/handy-computer/transcribe.cpp) |
| **ONNX Runtime** | MIT | Oui | Oui (© Microsoft) + avis tiers de ses dépendances | Oui (lié par sherpa-onnx) | **Retenu** (via sherpa-onnx) | ✅ LICENSE amont lu | [GitHub](https://github.com/microsoft/onnxruntime) |
| **candle** (Hugging Face) | MIT OU Apache-2.0 | Oui | Oui | Oui (lié) | **Retenu** (Kyutai, version carte graphique) | ✅ README amont (LICENSE-MIT + LICENSE-APACHE) | [GitHub](https://github.com/huggingface/candle) |
| **Bibliothèques d'exécution CUDA 12.6** (NVIDIA) : `cublas64_12.dll`, `cublasLt64_12.dll`, `curand64_10.dll`, `nvrtc64_120_0.dll`, `nvrtc-builtins64_126.dll`, `cudart64_12.dll` | **NVIDIA CUDA Toolkit EULA** (propriétaire, non OSI) | Oui (redistribution autorisée) | Oui : avis NVIDIA, et licence de l'application au moins aussi protectrice pour NVIDIA que l'EULA | **Oui, installeur « carte graphique » seulement** (à côté de l'exe ; aussi dans le kit `asr-cuda`) | **Retenu** pour la version de test GPU | ⚠️ Ces fichiers figurent dans la liste des fichiers redistribuables (EULA, *Attachment A* : cuBLAS, cuBLASLt, cuRAND, NVRTC, CUDA Runtime). Conditions (§ 1.2 de l'EULA) : forme objet seulement, livrés avec une application qui apporte une fonction propre, sans modification ni retrait des avis, pas de distribution séparée. Le pilote (`nvcuda.dll`, NVML) n'est **pas** livré : c'est celui du PC. À relire par le porteur avant toute version publique (et décision « bibliothèques téléchargées à la demande », doc 07 §6) | [EULA](https://docs.nvidia.com/cuda/eula/index.html) |
| **ffmpeg** (build LGPL) | LGPL-2.1-or-later (sans `--enable-gpl` ni `--enable-nonfree`) | Oui sous conditions LGPL | Oui (mention + texte LGPL + offre de sources) | Sidecar téléchargé à la demande (ADR-010) | **Retenu** | ✅ (licence connue ; build à auditer) | [ffmpeg legal](https://www.ffmpeg.org/legal.html) |
| **yt-dlp** | Unlicense (domaine public) | Oui | Non requise (courtoisie) | Sidecar téléchargé à la demande | **Retenu** (fonction optionnelle) | ✅ PyPI / dépôt. Le binaire autonome embarque Python et des dépendances aux licences propres : à inventorier | [GitHub](https://github.com/yt-dlp/yt-dlp) |
| **Deno** (runtime JS requis par yt-dlp pour YouTube) | MIT | Oui | Oui (© the Deno authors) + avis tiers (V8 : BSD-3-Clause…) | Sidecar téléchargé à la demande | **Retenu** (avec yt-dlp) | ✅ LICENSE.md amont lu | [GitHub](https://github.com/denoland/deno) · [yt-dlp #15012](https://github.com/yt-dlp/yt-dlp/issues/15012) |

---

## 5. Synthèse : points bloquants et incertitudes

| Sujet | Gravité | Action |
|---|---|---|
| DiariZen non commercial | Bloquant (résolu) | Écarté ; benchmark interne seulement, jamais téléchargé par l'app |
| Nemotron 3.5 Streaming : OpenMDW-1.1 vs NVIDIA Open Model License vs licence d'évaluation (miroirs) | **Élevée** (modèle par défaut du live CPU) | Lire la carte et le LICENSE officiels HF avant S1 ; conserver le texte OpenMDW dans l'app |
| Parakeet v3 : CC-BY-4.0 (HF, NGC) vs NVIDIA Open Model License (build.nvidia.com) | Moyenne (les deux autorisent l'usage commercial) | Se fonder sur le dépôt HF effectivement téléchargé ; archiver sa licence à la révision figée |
| Embeddings WeSpeaker : CC-BY-4.0 vs Apache-2.0 | Faible (deux licences permissives) | Appliquer la plus contraignante (CC-BY, attribution) |
| pyannote community-1 : redistribution d'un modèle « gated » | Moyenne | Ne pas créer de miroir ; téléchargement par l'utilisateur avec son token, ou revue juridique |
| Qwen3-ASR, Qwen3.6 : cartes officielles non lues | Faible | Vérifier au moment de figer les révisions (S1/S3) |
| Dépôts GGUF supposés (Nemotron, Qwen3-ASR 1.7B, LLM Unsloth) | Faible (technique) | Confirmer noms de dépôts et fichiers au spike S1 (`pinned: true`) |

---

## 6. Obligations d'attribution (texte de l'écran « À propos »)

Texte à afficher dans *Paramètres → À propos → Licences tierces*, généré à terme depuis le champ `attribution` de `models/catalog.json` (seuls les modèles **installés** sont listés) et depuis `cargo about` / `cargo deny` pour les crates. Les textes complets des licences (MIT, Apache-2.0, CC BY 4.0, OpenMDW-1.1, LGPL-2.1) sont livrés dans l'application (`licenses/`).

```text
Transcript Anything utilise les modèles et logiciels tiers suivants.

Modèles (téléchargés à la demande ; certains sont convertis au format GGUF ou ONNX,
ce qui constitue une modification de l'œuvre d'origine) :
- Kyutai stt-1b-en_fr © Kyutai — CC BY 4.0 — https://huggingface.co/kyutai/stt-1b-en_fr
- NVIDIA Nemotron 3.5 ASR Streaming 0.6B © NVIDIA Corporation — OpenMDW License 1.1
- NVIDIA Parakeet TDT 0.6B v3 © NVIDIA Corporation — CC BY 4.0 — converti en ONNX int8 (export sherpa-onnx)
- NVIDIA Canary-1B-v2 © NVIDIA Corporation — CC BY 4.0 — converti au format GGUF
- Qwen3-ASR (0.6B, 1.7B) © Alibaba Cloud (Qwen Team) — Apache License 2.0
- Whisper large-v3 / large-v3-turbo © OpenAI — MIT License
- Silero VAD © 2020-present Silero Team — MIT License
- pyannote/segmentation-3.0 © 2022 CNRS — MIT License
- WeSpeaker ResNet34-LM © WeNet community — CC BY 4.0 (entraîné sur VoxCeleb, CC BY 4.0) — converti en ONNX
- 3D-Speaker ERes2Net © Alibaba DAMO Academy — Apache License 2.0 — converti en ONNX
- pyannote speaker-diarization-community-1 © pyannoteAI — CC BY 4.0
- Qwen3.5 / Qwen3.6 © Alibaba Cloud (Qwen Team) — Apache License 2.0 — quantifiés en GGUF
- Gemma 4 © Google — Apache License 2.0 — quantifié en GGUF
- Ministral 3 © Mistral AI — Apache License 2.0 — quantifié en GGUF

Logiciels :
- sherpa-onnx © k2-fsa — Apache License 2.0
- ONNX Runtime © Microsoft Corporation — MIT License
- whisper.cpp, llama.cpp, ggml © The ggml authors — MIT License
- transcribe.cpp © handy-computer — MIT License
- candle © Hugging Face — MIT License / Apache License 2.0
- Version « carte graphique » : bibliothèques d'exécution NVIDIA CUDA (cuBLAS, cuBLASLt,
  cuRAND, NVRTC, CUDA Runtime) © NVIDIA Corporation — redistribuées selon le
  NVIDIA CUDA Toolkit End User License Agreement
- FFmpeg — LGPL v2.1 ou ultérieure — https://ffmpeg.org (sources de la version
  distribuée disponibles sur demande / à l'adresse indiquée)
- yt-dlp — The Unlicense
- Deno © the Deno authors — MIT License
- Police Nunito © 2014 The Nunito Project Authors — SIL Open Font License 1.1

Licence CC BY 4.0 : https://creativecommons.org/licenses/by/4.0/
```

Règles :
- **CC-BY-4.0** : nom de l'auteur, titre, lien vers la licence, lien vers la source et **mention des modifications** (quantification, conversion). Ne pas suggérer un parrainage de l'auteur.
- **MIT / Apache-2.0** : inclure le texte de licence et l'avis de copyright ; pour Apache-2.0, reproduire le fichier `NOTICE` s'il existe.
- **OpenMDW-1.1** : inclure le texte de licence et les avis fournis avec les poids (à confirmer à la lecture du texte officiel).
- **LGPL (ffmpeg)** : voir les points juridiques ci-dessous.

---

## 7. Points à faire valider juridiquement

1. **Licence exacte de Nemotron 3.5 ASR Streaming** (OpenMDW-1.1 ?) et obligations précises de l'OpenMDW (attribution, transmission des avis, éventuelles restrictions d'usage). Idem pour **Parakeet v3** si la *NVIDIA Open Model License* s'applique (clauses de résiliation, garde-fous IA).
2. **CC-BY-4.0 et quantification** : la conversion GGUF/ONNX est-elle bien une « adaptation » ? Forme acceptable de l'attribution dans l'application (écran *À propos* + fichier livré) et pour les fichiers téléchargés.
3. **Modèles « gated »** (pyannote community-1, segmentation-3.0 amont) : peut-on servir ces poids depuis un miroir propre au projet (la licence le permet) sans enfreindre les conditions d'accès Hugging Face acceptées ? Sinon : téléchargement par l'utilisateur avec son propre token.
4. **ffmpeg LGPL** : build sans composants GPL / non libres, liaison dynamique ou sidecar, publication des sources et options de configuration de la version distribuée, texte LGPL fourni. **Brevets** sur certains codecs (AAC, H.264/HEVC) selon les pays de distribution.
5. **yt-dlp + Deno** : risque vis-à-vis des **CGU de YouTube** (fonction optionnelle, déclenchée par l'utilisateur, avertissement) ; inventaire des licences embarquées dans le binaire autonome yt-dlp.
6. **Embeddings de locuteurs et enrôlement de voix (V2)** : une empreinte vocale peut constituer une **donnée biométrique** (RGPD art. 9) ; consentement explicite et stockage local à cadrer. Les poids sont entraînés sur VoxCeleb (contenus YouTube) : vérifier qu'aucune condition du jeu de données ne s'étend aux modèles.
7. **Licence du projet Transcript Anything** (lot 0.1) : compatibilité de la licence retenue avec Apache-2.0, MIT, CC-BY et LGPL (sidecar) — aucune dépendance copyleft forte (GPL/AGPL) n'est retenue à ce jour.
8. **Marques** : usage des noms « Whisper », « Gemma », « Qwen », « NVIDIA », etc. dans l'interface (sélecteur de modèles) — usage nominatif uniquement, sans logo.

---

## 8. Sources principales
- Kyutai : https://github.com/kyutai-labs/delayed-streams-modeling · https://huggingface.co/kyutai/stt-1b-en_fr
- Nemotron 3.5 ASR : https://huggingface.co/nvidia/nemotron-3.5-asr-streaming-0.6b · https://build.nvidia.com/nvidia/nemotron-asr-streaming/modelcard · https://www.marktechpost.com/2026/06/06/nvidia-releases-nemotron-3-5-asr-a-600m-parameter-cache-aware-streaming-model-transcribing-40-language-locales-in-real-time/
- Qwen3-ASR : https://arxiv.org/abs/2601.21337 · https://github.com/QwenLM/Qwen3-ASR
- Parakeet / Canary : https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3 · https://huggingface.co/nvidia/canary-1b-v2 · https://arxiv.org/html/2509.14128v2
- Whisper : https://huggingface.co/openai/whisper-large-v3-turbo
- Silero VAD : https://github.com/snakers4/silero-vad
- pyannote : https://huggingface.co/pyannote/segmentation-3.0 · https://huggingface.co/pyannote/speaker-diarization-community-1 · https://pyannote.ai/blog/community-1
- WeSpeaker : https://wenet-e2e.github.io/wespeaker/pretrained.html · 3D-Speaker : https://github.com/modelscope/3D-Speaker
- DiariZen : https://github.com/BUTSpeechFIT/DiariZen
- Qwen3.5 : https://artificialanalysis.ai/articles/qwen3-5-small-models · Qwen3.6 : https://huggingface.co/unsloth/Qwen3.6-35B-A3B-GGUF
- Gemma 4 : https://blog.google/innovation-and-ai/technology/developers-tools/gemma-4/ · https://ai.google.dev/gemma/docs/core/model_card_4
- Ministral 3 : https://mistral.ai/news/mistral-3 · https://arxiv.org/abs/2601.08584
- Runtimes : https://github.com/k2-fsa/sherpa-onnx · https://github.com/ggml-org/whisper.cpp · https://github.com/ggml-org/llama.cpp · https://github.com/handy-computer/transcribe.cpp · https://github.com/microsoft/onnxruntime · https://github.com/huggingface/candle
- ffmpeg : https://www.ffmpeg.org/legal.html · yt-dlp : https://github.com/yt-dlp/yt-dlp · Deno : https://github.com/denoland/deno

## Dépendances de l'interface (ajout phase 0)
| Composant | Licence | Usage |
|---|---|---|
| React, React DOM | MIT | UI |
| Tauri API / plugins | MIT / Apache-2.0 | Pont Rust ↔ UI |
| radix-ui (via composants shadcn/ui recopiés) | MIT | Primitives accessibles |
| Tailwind CSS v4, class-variance-authority, clsx, tailwind-merge | MIT | Styles |
| sonner | MIT | Notifications |
| lucide-react | ISC | Icônes |
| Police Nunito (paquet `@fontsource-variable/nunito`, fichiers `.woff2` intégrés à l'application, aucun chargement réseau) | OFL-1.1 | Police de l'interface v2 |
| Vite, Vitest, TypeScript | MIT / Apache-2.0 | Outillage (non livré) |

## Dépendances Rust ajoutées en phase 1
| Crate | Licence | Usage |
|---|---|---|
| sysinfo | MIT | RAM, CPU, disques (`ta-models`) |
| windows | MIT OR Apache-2.0 | DXGI : détection GPU sous Windows |
| nvml-wrapper (+ nvml-wrapper-sys, wrapcenum-derive) | MIT OR Apache-2.0 | VRAM NVIDIA (NVML chargé à l'exécution) |
| libloading | ISC | Détection de CUDA / Vulkan |
| cpal | Apache-2.0 | Capture micro multiplateforme (`ta-audio`) |
| wasapi | MIT | Capture du son système (loopback) sous Windows |
| rubato (+ audioadapter*) | MIT OR Apache-2.0 | Rééchantillonnage 16 kHz |
| hound | Apache-2.0 | Écriture WAV |
| windowfunctions | MIT | Fenêtres du rééchantillonneur |
| arboard | MIT OR Apache-2.0 | Presse-papier (`ta-dictate`) |
| enigo (+ x11rb, xkbcommon) | MIT (x11rb : MIT OR Apache-2.0) | Frappe / collage simulés |
| tauri-plugin-global-shortcut (+ global-hotkey) | Apache-2.0 OR MIT | Raccourci de dictée |
| clipboard-win, error-code (transitives) | BSL-1.0 | Presse-papier Windows |
| image, moxcms, pxfm, zune-jpeg (transitives d'arboard) | MIT / Apache-2.0 / BSD-3-Clause / Zlib | Images du presse-papier |
| ureq (+ ureq-proto, utf8-zero) | MIT OR Apache-2.0 | Client HTTP local vers llama-server (`ta-llm`) |
| sha2 | MIT OR Apache-2.0 | Sommes SHA-256 des modèles et sidecars (`ta-models`) |
| native-tls, schannel (Windows) | MIT OR Apache-2.0 / MIT | HTTPS des téléchargements via le magasin de certificats Windows |
| rustls, rustls-platform-verifier, rustls-native-certs (hors Windows) | Apache-2.0 OR ISC OR MIT / MIT OR Apache-2.0 | HTTPS des téléchargements sous Linux / macOS |
| ring, rustls-webpki, untrusted | Apache-2.0 AND ISC / ISC / ISC | Cryptographie TLS (hors Windows) |
| subtle, zeroize | BSD-3-Clause / Apache-2.0 OR MIT | Transitives de rustls |
| zip (lecture seule), flate2, zlib-rs, typed-path | MIT / MIT OR Apache-2.0 / Zlib / MIT OR Apache-2.0 | Décompression des sidecars ffmpeg et Deno (`ta-media`) |
| webpki-root-certs | CDLA-Permissive-2.0 | Présente dans `Cargo.lock` mais compilée pour Android seulement : jamais livrée |
| sherpa-onnx, sherpa-onnx-sys (+ ONNX Runtime précompilé) | Apache-2.0 (ONNX Runtime : MIT) | Moteurs ASR Silero VAD, Parakeet, Nemotron, Qwen3-ASR (`ta-asr`, feature `sherpa`) |
| moshi, candle-core, candle-nn, candle-transformers | MIT OR Apache-2.0 | Kyutai stt-1b-en_fr (`ta-asr`, feature `kyutai`). candle 0.9 tire `zip` 7.4 (avis RUSTSEC ignorés dans `deny.toml` : aucune extraction d'archive) |
| cudarc, candle-kernels / bindgen_cuda (outil de build) | MIT OR Apache-2.0 / MIT | Version « carte graphique » seulement (`--cfg ta_cuda`, feature `asr-kyutai` de l'application) : appels CUDA, cuBLAS, cuRAND, NVRTC (liés dynamiquement aux DLL NVIDIA ci-dessus) et noyaux PTX de candle |
| webpki-roots | CDLA-Permissive-2.0 | Outil de build seulement (script de `sherpa-onnx-sys`) : jamais livré |
| tar (+ filetime), bzip2, libbz2-rs-sys | MIT OR Apache-2.0 / bzip2-1.0.6 (libbz2-rs-sys) | Extraction des archives `.tar.bz2` / `.tar.gz` des modèles après téléchargement (`ta-models`). libbz2-rs-sys est **livré** : mention « bzip2 © Julian Seward » dans l'écran « À propos » |

## Dépendances Rust ajoutées en phase 2 (lots 2.2 / 2.3 : fichier ou vidéo)
| Crate | Licence | Usage |
|---|---|---|
| tauri-plugin-dialog 2.9 | Apache-2.0 OR MIT | Fenêtre « Choisir un fichier » de l'écran « Un fichier ou une vidéo » |
| rfd 0.18 (transitive) | MIT | Boîtes de dialogue natives (Windows, macOS, GTK) |
| tauri-plugin-fs 2.8 (transitive) | Apache-2.0 OR MIT | Tiré par le plugin de dialogue ; aucune commande `fs` exposée à l'interface |
| objc2-uniform-type-identifiers (transitive, macOS) | Zlib OR Apache-2.0 OR MIT | Filtres de types de fichiers sous macOS |

`hound` (déjà listé) sert aussi à lire le WAV 16 kHz en flux dans `ta-pipeline::batch` ; `ta-asr` y devient une dépendance (feature `real-engines` pour les essais avec de vrais modèles).

### Sources des sidecars téléchargés à la demande (Windows x64)
| Sidecar | Origine | Vérification | Remarque |
|---|---|---|---|
| yt-dlp | release `latest` du dépôt GitHub yt-dlp/yt-dlp (`yt-dlp.exe`) | `SHA2-256SUMS` de la release | Binaire PyInstaller : licences embarquées dans `THIRD_PARTY_LICENSES.txt` de la release, à reprendre dans « À propos » |
| ffmpeg | builds automatiques FFmpeg-Builds (BtbN), variante `win64-lgpl-shared` | `checksums.sha256` de la release | LGPL sans GPL ni non-free ; seuls `bin/` (sans ffplay) et `LICENSE.txt` sont extraits. Les builds `latest` changent chaque jour : figer une somme avant la version publique |
| Deno | release `latest` du dépôt GitHub denoland/deno | `<fichier>.sha256sum` | Placé en tête du `PATH` de yt-dlp uniquement |
| llama-server (llama.cpp, MIT) | release **`b13115`** (épinglée) du dépôt GitHub ggml-org/llama.cpp : `llama-b13115-bin-win-cuda-12.4-x64.zip` (version carte graphique NVIDIA), `llama-b13115-bin-win-vulkan-x64.zip` (version normale : Vulkan ou processeur) ; pour le développement `…-bin-ubuntu-x64.tar.gz`, `…-bin-macos-arm64.tar.gz`, `…-bin-macos-x64.tar.gz`. Si le dossier de l'application ne contient pas les DLL CUDA 12, `cudart-llama-bin-win-cuda-12.4-x64.zip` de la même release (bibliothèques NVIDIA redistribuables, EULA CUDA, voir § 4) | **Aucune somme figée** : l'API et les pages de release GitHub n'étaient pas joignables depuis l'environnement de développement (noms des fichiers lus dans `.github/workflows/release.yml` du tag). Taille estimée, fichier marqué « non épinglé » dans l'écran Modèles | Téléchargé et décompressé comme un modèle (`crates/ta-llm/src/runtime.rs`, `apps/desktop/src-tauri/src/llm.rs`), hôtes autorisés par `HostPolicy::official` (test `runtime_urls_are_allowed_by_the_download_policy`). Lancé en local seulement (`127.0.0.1`, port aléatoire, clé d'API aléatoire), arrêté avec les moteurs de dictée. **Avant la version publique : figer les sha256** (`RuntimeAsset::sha256`) |

La somme est publiée dans la même release que le fichier : elle détecte une corruption, pas une release compromise. Pour la version publique, figer les sommes dans l'application (`SidecarSource::with_sha256`).

L'application de bureau dépend désormais aussi de `ta-llm` (crate interne : client HTTP local `ureq` déjà listé, gestion de llama-server) : aucune nouvelle dépendance tierce (`cargo deny check` vert).

## Dépendances ajoutées en phase 2 — bibliothèque et exports (lots 2.6 à 2.8)
| Composant | Licence | Usage |
|---|---|---|
| rusqlite (+ hashlink, fallible-iterator, fallible-streaming-iterator) | MIT / MIT OR Apache-2.0 | Accès SQLite de la bibliothèque (`ta-store`) |
| libsqlite3-sys, feature `bundled` | MIT | Compile SQLite dans l'application (FTS5 activé) : la recherche ne dépend pas du SQLite du système |
| **SQLite** 3.54 (amalgamation embarquée par libsqlite3-sys) | **Domaine public** | Base de la bibliothèque. Aucune attribution requise ; mention de courtoisie dans « À propos » |
| sqlite-wasm-rs, rsqlite-vfs | MIT | Présentes dans `Cargo.lock` mais compilées pour wasm32 seulement : jamais livrées |
| tauri-plugin-dialog, tauri-plugin-fs (dépendance du précédent) | Apache-2.0 OR MIT | Boîte de dialogue « Enregistrer sous » de l'export, ouverte côté Rust (l'interface n'a aucune permission sur les fichiers) |
| rfd | MIT | Boîtes de dialogue natives (Windows, macOS, GTK) |
| objc2-uniform-type-identifiers | Zlib OR Apache-2.0 OR MIT | Filtres de fichiers de rfd sous macOS |
| tempfile (tests seulement, déjà présent) | MIT OR Apache-2.0 | Bases temporaires des tests de `ta-store` |

`ta-export` n'ajoute aucune dépendance (Markdown, TXT, SRT, VTT et JSON sont écrits à la main). **DOCX non implémenté** : à faire avec une crate permissive (par ex. `docx-rs`, MIT) après revue de ses dépendances.

## Passe finale sur carte graphique : Whisper (whisper.cpp)

| Composant | Licence | Usage |
|---|---|---|
| **whisper-rs** 0.16.0, **whisper-rs-sys** 0.15.0 | Unlicense | Liaisons Rust de whisper.cpp (`ta-asr`, feature `whisper`). whisper.cpp/ggml vendorisés dans whisper-rs-sys : **MIT** (déjà au § 4), compilés et liés statiquement |
| cmake (crate) | MIT OR Apache-2.0 | Build de whisper.cpp (build seulement, non livré) |
| bindgen, clang-sys, cexpr, nom, minimal-lexical, prettyplease, shlex, itertools, fs_extra | BSD-3-Clause (bindgen) ; Apache-2.0 (clang-sys) ; MIT (nom, fs_extra) ; MIT OR Apache-2.0 (les autres) | Build seulement (génération des liaisons, repli sur les liaisons fournies sans libclang) : rien n'est livré |
| **Whisper large-v3-turbo, conversion ggml q5_0** (`ggerganov/whisper.cpp`, fichier `ggml-large-v3-turbo-q5_0.bin`, révision `5359861c…`) | MIT (poids OpenAI ; quantification = modification à mentionner : « converti au format ggml, quantifié q5_0 ») | Passe finale de la dictée sur GPU (version carte graphique). Empreinte sha256 `394221709c…ffa7e2` (574 041 195 octets) relevée dans plusieurs projets publics, non recalculée (huggingface.co inaccessible depuis l'environnement de dev) : le téléchargeur la vérifie |
| CUDA (cudart, cuBLAS, cuBLASLt) | Licence NVIDIA CUDA EULA (redistribution des DLL autorisée, annexe « Attachment A ») | Déjà livrées pour Kyutai dans l'installeur GPU ; ggml-cuda les réutilise, aucune DLL en plus |

### Modèles utilisés seulement pour le banc d'essai (doc 06 § 2.7, non livrés)

| Modèle (export sherpa-onnx) | Licence | Remarque |
|---|---|---|
| Whisper large-v3 et large-v3-turbo (ONNX int8) | MIT | Mesure de la précision de Whisper (mêmes poids que la conversion ggml) |
| NVIDIA Canary 180M Flash (en, es, de, fr) | CC-BY-4.0 (carte NVIDIA) | Non retenu ; non vérifié au-delà de la carte du modèle |
| Cohere Transcribe (14 langues, int8) | Non vérifiée | Non retenu ; à vérifier avant toute intégration |
| Meta Omnilingual ASR 1B CTC v2 (int8) | Apache-2.0 (LICENSE de l'archive lu) | Non retenu |
| Voix Piper fr_FR (siwis, upmc, tom) et en_US (lessac), via `piper-tts` 1.9.0 (GPL-3.0, espeak-ng) | Voix : CC-BY-4.0 / CC-BY-SA / MIT selon la voix (non vérifiées une à une) ; `piper-tts` : GPL-3.0 | Synthèse du petit corpus de dictée du banc d'essai uniquement, dans un environnement jetable : **ni code ni voix dans l'application ni dans le dépôt** |

## Dépendances ajoutées pour les « Projets » (documents, pages web)
| Composant | Licence | Usage |
|---|---|---|
| **lopdf** 0.42 (`default-features = false`) | MIT | Lecture du texte des PDF, page par page (`ta-docs`). Choisi plutôt que `pdf-extract` (paniques connues sur des PDF mal formés) |
| encoding_rs | (Apache-2.0 OR MIT) AND BSD-3-Clause | Décodage des encodages des PDF (dépendance de lopdf). **Livré** : la partie BSD-3-Clause (données WHATWG) demande l'avis de copyright dans « À propos » |
| aes, cbc, ecb, cipher, inout, block-padding, md-5, sha2, digest, block-buffer, crypto-common, generic-array, cpufeatures, chacha20, rand, rand_core | MIT OR Apache-2.0 (ecb, generic-array : MIT) | Déchiffrement des PDF protégés par un mot de passe vide (dépendances de lopdf) |
| stringprep, unicode-bidi, unicode-normalization, unicode-properties | MIT OR Apache-2.0 (+ Unicode-3.0 pour les tables) | Mots de passe PDF (dépendances de lopdf). Tables Unicode : avis Unicode dans « À propos » |
| rangemap, ttf-parser, core_detect, multiversion_no_op | MIT OR Apache-2.0 | Dépendances de lopdf. ttf-parser est signalé « non maintenu » (RUSTSEC-2026-0192, aucune faille) : ignoré dans `deny.toml` tant que lopdf en dépend |
| quick-xml 0.42 | MIT | Lecture du XML des fichiers DOCX (`ta-docs`) ; `zip` (déjà listé) ouvre l'archive |
| ureq (déjà listé) | MIT OR Apache-2.0 | Désormais aussi dans l'application de bureau : téléchargement d'une page web **seulement quand l'utilisateur l'ajoute à un projet** (8 Mo max., adresses locales/privées refusées) |

L'extraction du texte lisible des pages HTML est écrite à la main dans `ta-docs` (aucune dépendance).

## Dépendances ajoutées pour l'export Notion
| Composant | Licence | Usage |
|---|---|---|
| **keyring** 3.6 (`default-features = false`, features `windows-native`, `apple-native`, `linux-native`) | MIT OR Apache-2.0 | Rangement de la clé d'intégration Notion dans le trousseau du système (Gestionnaire d'identification Windows, Trousseau macOS). Jamais dans un fichier |
| linux-keyutils | Apache-2.0 OR MIT | Trousseau du noyau Linux (développement : la clé ne survit pas à un redémarrage ; aucun D-Bus ni bibliothèque système) |
| security-framework (2.x et 3.x), core-foundation (0.9 et 0.10) | MIT OR Apache-2.0 | Trousseau macOS (dépendances de keyring) |
| windows-sys 0.60 / windows-targets 0.53 (et leurs `windows_*`), byteorder, zeroize | MIT OR Apache-2.0 (byteorder : Unlicense OR MIT ; zeroize : Apache-2.0 OR MIT) | Gestionnaire d'identification Windows (dépendances de keyring) |

`ta-notion` n'a pas de dépendance HTTP : l'application lui fournit le transport HTTPS (`ureq`, déjà listé, avec la configuration TLS de `ta-models`). L'API Notion n'est appelée que sur action de l'utilisateur (connexion, recherche de la page, « Envoyer vers Notion »).
