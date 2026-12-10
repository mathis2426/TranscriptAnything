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
- **Budget RAM** : RAM **totale** moins une réserve système de max(3 Go, 25 %) (8 Go → 5 Go, 16 Go → 12 Go, 32 Go → 24 Go). La RAM libre du moment ne réduit pas le budget : si elle est inférieure au besoin de la configuration (+ 512 Mo), un avertissement « Fermez des applications… » est affiché, sans changer les modèles proposés.
- **Accélération par moteur** (table `RUNTIME_GPU_BACKENDS`, `ta-models/src/catalog.rs`) : llama.cpp, whisper.cpp et transcribe.cpp → CUDA / Vulkan / Metal ; candle (Kyutai) → CUDA / Metal ; **sherpa-onnx → CPU uniquement** (Nemotron, Parakeet, Qwen3-ASR 0.6B, Silero restent en RAM tant qu'il n'y a pas de build sherpa GPU).
- **Paliers** : toujours trois entrées (Léger, Équilibré, Qualité). Équilibré est la référence recommandée ; un palier qui reproduit exactement un autre est marqué **indisponible** avec une raison en français (`available`, `same_as`, `unavailable_reason`) : l'interface affiche 1 à 3 choix.
- **Vieux GPU** : compute capability lue via NVML ; sous 8.0, les modèles bf16 (`requirements.bf16`, ex. Kyutai) sont comptés en f32 (×2) avec un avertissement ; sous 7.5, note « builds CUDA 12.x nécessaires » (CUDA 13 ne gère plus Maxwell/Pascal/Volta).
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

## 7. Premiers résultats terrain (kit de test, 2026-12-08)

> **Attention** : le test 1 a été passé sur un **ancien PC qui ne sera pas utilisé** (GTX 1080, 8 Go de RAM). Ses chiffres ne servent **pas** à dimensionner les configurations cibles (§3 et §6) ; ils restent utiles comme cas « vieux matériel » et ont révélé des défauts génériques du calibrage (§7.2, points 2 à 4). Les rapports des PC cibles (8 Go et 6 Go de VRAM) sont attendus.

### 7.1 Matériel relevé (`hwinfo`)
| Élément | Valeur |
|---|---|
| GPU | NVIDIA GeForce **GTX 1080**, 8 Go (architecture **Pascal**, compute capability **6.1**), CUDA + Vulkan détectés via DXGI + NVML |
| VRAM libre au moment du test | 6,2 Go sur 8 (≈ 2 Go pris par Windows et les applications ouvertes) → budget 5,4 Go après marge |
| CPU | 4 cœurs / 8 threads |
| RAM | **8 Go**, dont seulement **1,3 Go disponibles** au moment du test → budget RAM **0,3 Go** |
| Disque des modèles | SSD, 44 Go libres |

Résultat du calibrage : Léger = Nemotron + Qwen3.5 2B + Qwen3-ASR 0.6B (live) puis Qwen3.5 4B (résumé) ; Équilibré (recommandé) = idem avec Kyutai au live ; **Qualité identique à Équilibré** après dégradations (mémoire insuffisante).

### 7.2 Problèmes mis en évidence
✅ Les quatre points sont corrigés (2026-12-09, voir §4). Sur ce PC, le calibrage donne désormais un budget RAM de 5 Go avec l'avertissement « Fermez des applications », Léger et Équilibré distincts, Qualité indisponible.

1. **Pascal (CC 6.1)** :
   - pas de bf16 ni de f16 rapide : Kyutai doit tourner en **f32** (≈ 2× la VRAM estimée, plus de 4 Go) → le planificateur doit connaître la compute capability (NVML `cuda_compute_capability`) et majorer la VRAM des modèles concernés ;
   - **CUDA 13 ne gère plus Pascal** : télécharger les builds **CUDA 12.x** de llama.cpp / candle pour ces cartes, et compiler les noyaux candle pour `sm_61` en plus de `sm_86`/`sm_89`.
2. **Modèles sherpa-onnx placés « sur GPU »** alors que la bibliothèque sherpa livrée est **CPU uniquement** : le planificateur doit les placer en RAM tant qu'il n'y a pas de build sherpa CUDA.
3. **Budget RAM calculé sur la RAM libre instantanée** (1,3 Go) : trop pessimiste et instable sur un PC de 8 Go. Proposer : budget sur la RAM totale moins une réserve système, avec un avertissement « fermez des applications » quand la RAM libre est insuffisante, et le repli mmap/SSD sinon.
4. **Paliers identiques** (Équilibré = Qualité) : ne proposer que des paliers distincts, ou expliquer pourquoi le palier supérieur est indisponible.

### 7.3 Autres tests
| Test | Résultat |
|---|---|
| 2 — Dictée (écriture dans d'autres logiciels) | ✅ OK |
| 3 — Enregistrement micro + son du PC | ⏸ pas de micro sur ce PC (un casque/écouteurs avec micro ou la webcam suffisent) |
| 6 — YouTube | ✅ yt-dlp, ffmpeg (LGPL) et Deno téléchargés et vérifiés (SHA-256) depuis les vrais serveurs ; vidéo de 13 min 38 → WAV 16 kHz en **31 s** au total, soit **22,9 s pour 10 min** (critère S6 < 30 s ✅) ; métadonnées, 14 chapitres et sous-titres EN récupérés |

## 8. Version « carte graphique » (build CUDA) de l'application

> Ajout du 2026-12-09. PC cible confirmé par le porteur : **NVIDIA GeForce RTX 3060 Laptop GPU**, compute capability **8.6**, 6 Go de VRAM (≈ 5,3 Go de budget), 16 Go de RAM, plus un GPU Intel intégré (ignoré : seule la carte NVIDIA a CUDA).

La CI produit un second installeur, **`transcript-anything-windows-x64-gpu-setup`** (job `windows-gpu-installer`), en plus de l'installeur CPU, inchangé :
- application compilée avec la feature `asr-kyutai` et `--cfg ta_cuda` (candle CUDA) ;
- passe 1 du live du profil « FR+EN mélangés » : **Kyutai stt-1b-en_fr sur le GPU** ; passe finale inchangée, sur le CPU (Qwen3-ASR 0.6B ; Parakeet pour les profils monolingues) ;
- bibliothèques d'exécution CUDA 12.6 (cuBLAS, cuBLASLt, cuRAND, NVRTC, cudart) **livrées à côté de l'exe**. C'est un écart assumé au § 6 (« téléchargées à la demande ») pour simplifier les tests ; à revoir avant une version publique.

**Cartes couvertes.** candle compile ses noyaux en PTX pour une seule compute capability, réglée par `CUDA_COMPUTE_CAP` en tête du job (une seule variable). Le PTX tourne sur cette génération **et les suivantes** (compilé à la volée par le pilote), jamais sur les précédentes.

| `CUDA_COMPUTE_CAP` | Cartes couvertes | Non couvertes | Poids de Kyutai |
|---|---|---|---|
| **86** (actuel) | RTX 30 (8.6, dont la RTX 3060 Laptop), RTX 40 (8.9), RTX 50 (12.0), H100 (9.0) | A100 (8.0), RTX 20 / GTX 16 (7.5), GTX 10 (6.1) | bf16 |
| 75 (si besoin) | en plus : RTX 20, GTX 16 | GTX 10 et plus anciennes | **f16 partout** : le PTX 7.5 n'a pas de noyaux bf16 ; risque de débordement numérique non mesuré |

Au chargement, l'application vérifie (via NVML) la carte NVIDIA, sa compute capability par rapport à celle de la build et sa mémoire (au moins 3,5 Go). Elle choisit bf16 à partir de 8.0, f16 en dessous. Puis elle initialise CUDA et fait tourner Kyutai une fois sur du silence. En cas d'échec (carte trop ancienne, mémoire insuffisante, pilote trop ancien), elle charge Nemotron (CPU) et affiche la raison dans l'écran Dictée. Code : `apps/desktop/src-tauri/src/gpu.rs`.

**Contraintes connues :**
- **Pilote** : la compilation du PTX à la volée exige un pilote qui gère CUDA 12.6 (pilote ≥ 560). Le premier chargement peut prendre plusieurs minutes ; le pilote garde ensuite le résultat en cache.
- **Pilote NVIDIA obligatoire au démarrage** : cudarc est lié dynamiquement à `nvcuda.dll` (fourni par le pilote). Sur un PC sans pilote NVIDIA, l'exe GPU ne démarre pas : il faut la version normale. Piste d'amélioration : chargement différé (`/DELAYLOAD:nvcuda.dll`), non essayé.
- **VRAM** : Kyutai ≈ 2 Go de poids bf16 + Mimi ≈ 0,4 Go (f32) + contexte CUDA, soit ≈ 3 Go. Cela tient sur 6 Go, mais avec le LLM de nettoyage sur le GPU (pas encore branché), le budget sera juste.
- **Plusieurs GPU NVIDIA** : candle utilise le périphérique CUDA 0. La vérification lit la première carte NVIDIA vue par NVML. Ce sont les mêmes sur un PC à une seule carte NVIDIA.

### 8.1 Passe finale sur le GPU : Whisper large-v3-turbo (ajout du 2026-12-09)

L'installeur GPU compile aussi la feature `asr-whisper` (whisper.cpp + noyaux CUDA de ggml, `CMAKE_CUDA_ARCHITECTURES=86`, mêmes cartes couvertes que Kyutai). La passe finale de la dictée (profils mixte, français et anglais) passe alors à **Whisper large-v3-turbo quantifié q5_0** sur le GPU : ≈ 0,55 Go de poids, **≈ 0,9 Go de VRAM** au total (estimation : tampons de calcul de la recherche en faisceau, contexte CUDA partagé avec candle). Budget du PC cible : Kyutai ≈ 2,5–3 Go + Whisper ≈ 0,9 Go + LLM de nettoyage 2B ≈ 1,6 Go ≈ 5 Go sur 6 Go ; la calibration (préréglage Équilibré) retient exactement cette combinaison. Vérification propre à Whisper : compute capability de la build et au moins 2 Go de VRAM ; un échec au chargement (mémoire, pilote) est mémorisé et la passe finale revient sur le CPU avec la raison, sans toucher à Kyutai. Mesures et choix : doc 06 §2.7.

