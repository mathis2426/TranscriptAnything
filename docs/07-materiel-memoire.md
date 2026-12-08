# 07 — Matériel cible, calibrage et répartition mémoire

> Décisions du porteur de projet (2026-12-08) :
> - **Windows en priorité**, puis macOS et Linux.
> - Machines de référence : **deux PC avec un GPU de 8 Go et de 6 Go de VRAM**.
> - **Modèles plus légers si nécessaire, mais toujours au choix de l'utilisateur.**
> - **Calibrage** et possibilité d'**utiliser la RAM ou le SSD** quand la VRAM ne suffit pas.

## 1. Principe : la mémoire en cascade VRAM → RAM → SSD

| Niveau | Vitesse | Usage |
|---|---|---|
| **VRAM** (GPU) | Très rapide | Modèles du live (latence critique) en priorité |
| **RAM** | Moyenne | *Offload* partiel : une partie des couches LLM reste sur le CPU (llama.cpp `-ngl N`) ; pour les modèles MoE, les « experts » vont en RAM (`--n-cpu-moe`) et le reste sur le GPU |
| **SSD** | Lente | Poids lus à la demande par *memory-mapping* (`mmap`), quand le modèle dépasse même la RAM. Réservé aux traitements **différés** (résumé de réunion), jamais au live |

**Partage du GPU dans le temps.** Pendant une réunion, seuls les modèles du live sont en VRAM (STT + petit LLM de nettoyage). À la fin, ils sont déchargés et le **gros LLM de résumé** prend la place. On évite ainsi d'avoir tout chargé en même temps.

## 2. Calibrage (« Tester mon PC »)

Au premier lancement, puis à la demande depuis l'écran **Modèles** :
1. **Détection du matériel** :
   - GPU : marque et VRAM libre/totale, via DXGI sous Windows (toutes marques) et NVML pour NVIDIA ;
   - backends disponibles : CUDA (NVIDIA), Vulkan (AMD, Intel, NVIDIA), CPU ;
   - RAM totale et libre, cœurs CPU ;
   - SSD ou HDD, espace libre et débit de lecture.
2. **Mini-benchmark** d'environ 1 min avec de petits modèles : vitesse de transcription (facteur temps réel), tokens/s du LLM selon la répartition GPU/RAM.
3. **Proposition de 3 configurations**, avec pour chacune la mémoire utilisée, la qualité attendue et la latence estimée :
   - **Léger** ;
   - **Équilibré** (recommandé) ;
   - **Qualité**.

   L'utilisateur garde la main : il peut choisir chaque modèle individuellement (mode avancé). Les configurations qui ne tiennent pas sont signalées (« utilisera la RAM, plus lent ») plutôt que cachées.
4. **Re-calibrage automatique** si le matériel change ou si un chargement échoue par manque de mémoire. Repli vers la configuration inférieure, avec un message clair.

## 3. Configurations prévues pour les machines de référence

> Ordres de grandeur, **à mesurer** au spike S3 et pendant le calibrage. Quantification Q4_K_M pour les LLM, sauf mention contraire.

| Usage | **GPU 8 Go** (Équilibré) | **GPU 6 Go** (Équilibré) | Repli CPU seul |
|---|---|---|---|
| STT live FR+EN (passe 1) | Kyutai stt-1b-en_fr q8 (≈ 1,5 Go) | Kyutai stt-1b-en_fr q8 (≈ 1,5 Go) | Nemotron Streaming int4 |
| STT passe finale | Qwen3-ASR 1.7B (≈ 2-4 Go) | Qwen3-ASR 0.6B, ou 1.7B quantifié | Qwen3-ASR 0.6B / Parakeet |
| LLM nettoyage live | Qwen3.5-4B (≈ 3 Go) | Qwen3.5-2B (≈ 1,5 Go) | Qwen3.5-2B |
| LLM résumé (après coup, STT déchargé) | Qwen3.5-9B (≈ 6 Go, tout en VRAM) | Qwen3.5-9B en hybride (≈ 4,5 Go VRAM + RAM) ou 4B en VRAM | Qwen3.5-4B |
| Option « Qualité » résumé | Qwen3.6-35B-A3B MoE : couches communes en VRAM, experts en RAM (≥ 32 Go de RAM conseillés) | idem, plus lent | — |

Budget du live sur GPU 8 Go : environ 1,5 + 3 + 3 = 7,5 Go, ce qui est trop juste. La passe finale est donc **planifiée** : elle utilise la VRAM libérée entre deux énoncés, ou bascule sur un modèle plus petit. **C'est le gestionnaire de mémoire qui arbitre** (cf. §4).

## 4. Gestionnaire de mémoire (crate `ta-models`)
- **Budget VRAM** : VRAM libre mesurée moins une marge de sécurité (environ 10 %, au moins 500 Mo pour Windows et l'affichage).
- **Plan de placement** par modèle : `Gpu`, `Hybrid { gpu_layers }`, `Cpu`, `CpuMmap` (lecture SSD).
- **Priorités** : STT live > LLM de nettoyage > STT passe finale > LLM de résumé.
- **Chargement et déchargement** selon la phase : live, fin de réunion, inactivité.
- **Estimation de la mémoire** par modèle depuis le catalogue (`requirements`), puis affinée par mesure réelle au premier chargement.

## 5. Conséquences sur le plan
- **Windows x64 = plateforme de référence** :
  - tests réels sur les PC du porteur ;
  - la CI produit un **installeur Windows de test (non signé)** à chaque push ;
  - le live sous Windows s'appuie sur la **capture WASAPI** (micro + loopback) ;
  - la dictée utilise le presse-papier puis Ctrl+V.
- **Accélération GPU sous Windows** :
  - **CUDA** si GPU NVIDIA, avec bibliothèques téléchargées à la demande ;
  - **Vulkan** sinon (AMD/Intel) ;
  - **CPU** en dernier recours.
- **Spike S3 étendu** : mesurer le *offload* (couches GPU/RAM, MoE experts en RAM, mmap SSD) sur 6 et 8 Go de VRAM.
- **Nouveau lot 2.1b** : écran « Tester mon PC » (calibrage) + gestionnaire de mémoire.

## 6. Informations confirmées par le porteur (2026-12-08)
- **Cartes graphiques NVIDIA** (8 Go et 6 Go de VRAM). Conséquences :
  - **CUDA est le backend principal** sous Windows (llama.cpp CUDA, whisper.cpp/transcribe.cpp CUDA, candle CUDA pour Kyutai) ;
  - Vulkan sert de repli, puis CPU ;
  - les bibliothèques CUDA (≈ 0,5-1 Go) sont **téléchargées à la demande** au premier calibrage, et non incluses dans l'installeur.
  - La VRAM est lue précisément via **NVML** (déjà implémenté dans `ta-models`).
- **RAM : entre 8 et 32 Go selon le PC.** Les trois cas sont couverts par le planificateur :

| RAM | Effet sur les configurations |
|---|---|
| 8 Go | Pas d'offload lourd en RAM. Le résumé reste en VRAM (4B, ou 9B sur le GPU 8 Go seulement). Mode Qualité MoE indisponible. |
| 16 Go | Offload partiel possible (9B hybride sur le GPU 6 Go). |
| 32 Go | Mode **Qualité** possible : Qwen3.6-35B-A3B avec experts en RAM. |

Le chiffre exact de chaque PC sera relevé par le test n° 1 du kit (`rapport-materiel.json`).
