# 06 — Spécification : bilingue FR/EN mélangé & live auto-correctif

> Exigences ajoutées le 2026-12-08 par le porteur de projet :
> 1. **Mélanger français et anglais**, y compris dans une même phrase.
> 2. **Se corriger en parlant**, et voir **le texte affiché en direct se corriger**, avec une **latence plus ou moins grande** au choix.
>
> Synthèse de deux agents de recherche (code-switching ; transcription live auto-corrective). Aucun modèle n'a encore été testé : **tous les choix ci-dessous sont à confirmer par les spikes S1 et S7.**

---

## 1. Constats de l'état de l'art

### 1.1 Code-switching FR/EN : un point faible de la plupart des moteurs
| Moteur | Gestion de la langue | Comportement constaté sur du FR/EN mélangé | Streaming |
|---|---|---|---|
| **Parakeet TDT v3** | Détection automatique, langue non forçable | ⚠️ **Dérive silencieuse vers l'anglais (il traduit)** sur du FR spontané : 16-31 % des entretiens (Thoth) ; jusqu'à 85 % de WER sur un test mixte (issue dictus #552). Le jargon anglais isolé est bien écrit. | Non (par énoncé) |
| **Whisper large-v3 / turbo** | Un seul jeton de langue | ⚠️ En mode automatique, **traduit vers l'anglais**. Dernier des benchmarks de code-switching (ServiceNow, CoSE-E). Moins mauvais avec `fr` forcé + prompt bilingue. | Surcouche |
| **Kyutai stt-1b-en_fr** | **Bilingue natif FR/EN**, un seul vocabulaire, pas de verrou de langue | Architecture la plus prometteuse a priori ; **aucun benchmark de code-switching publié** | ✅ Natif, délai de 0,5 s |
| **Nemotron 3.5 ASR Streaming 0.6B** | Langue forcée ou automatique | NVIDIA annonce gérer les bascules en milieu de phrase, mais la communauté le conteste. Verrouillé en `fr` : pas d'intrusion d'anglais, mais jargon francisé (« fiture »). | ✅ Natif, morceaux de 80 à 1120 ms, ONNX CPU int4 |
| **Qwen3-ASR 1.7B** | Identification de langue intégrée, 52 langues | Bascules rapides montrées en démo ; non mesuré sur FR/EN | Plutôt batch (transcribe.cpp) |
| Voxtral Realtime 4B | 13 langues | Pas de donnée ; **déprécié** par Mistral ; lourd sur CPU | Natif |
| SenseVoice | — | **Pas de français** → écarté | — |

**Benchmarks de référence** : ServiceNow `asr_codeswitched` (298 enregistrements FR-EN), CoSE-E, CS-FLEURS. → **Aucun chiffre FR/EN publié pour les meilleurs candidats : il faut mesurer nous-mêmes.**

### 1.2 Live auto-correctif
- **Two-pass** : le schéma industriel. Un modèle streaming produit des **partiels**, un modèle plus fort produit le **final** de l'énoncé.
- **Stabilisation** : LocalAgreement-2 (préfixe commun de deux décodages successifs). AWS expose trois niveaux de stabilité, avec un drapeau `Stable` par mot : c'est le modèle de nos préréglages.
- **Délai réglable natif** : Nemotron Streaming (taille de morceau) ; Kyutai (fixe, 0,5 s).
- **Auto-correction orale (self-repair)** : Wispr Flow « Backtrack » (« 2 actually 3 » → « 3 », « scratch that ») ; Windows Fluid Dictation (anglais seulement). Recherche : *Mind the Pause* (ACL 2026), où un tagger de disfluences guide un LLM réécrivain.
- **Métriques** : TTFT (latence du premier mot), latence de finalisation, **erasure** (taux de mots révisés), WER des partiels vs WER du final.

---

## 2. Décisions

### 2.1 Profils de langue (nouveau)
L'utilisateur choisit un profil, par défaut ou par session. Le profil détermine les moteurs utilisés.

| Profil | Passe 1 (live) | Passe 2 (final) | Remarque |
|---|---|---|---|
| **Français + anglais mélangés** *(défaut pour le porteur)* | **Kyutai stt-1b-en_fr** (Apple Silicon / GPU) ; **Nemotron Streaming en auto** (CPU seul) | **Qwen3-ASR 1.7B** (GPU) ou Kyutai avec contexte | Glossaire bilingue personnel ; post-correction LLM « ne traduis rien » |
| Français seul | Nemotron Streaming verrouillé `fr` | Parakeet v3 **avec garde-fou de confiance** ou Canary-1B-v2 | Le plus précis en FR pur |
| Anglais seul | Nemotron Streaming `en` | Parakeet v3 | |
| Multilingue (autre) | — (pas de live) | Whisper large-v3-turbo, langue choisie | Vidéos YouTube étrangères |

**Qwen3-ASR en profil mélangé : indice « français »** (essai du 9 décembre 2026, Qwen3-ASR 0.6B int8, son imitant un micro Bluetooth : bande 300-3 400 Hz, bruit) :

- en mode automatique, Qwen3-ASR écrit du chinois (« 提案 ») ou traduit le français en anglais ;
- avec l'indice « French » dans son invite, il transcrit juste et garde les passages anglais en anglais, y compris un extrait 100 % anglais.

Le profil mélangé passe donc cet indice à Qwen3-ASR (`EngineOptions::language_hint`). C'est un indice et non un verrouillage : le garde-fou et Nemotron (resté en auto) ne changent pas. Sur ce même son, Nemotron reste approximatif avec ou sans `fr` : la qualité du direct dépend surtout du micro.

**Garde-fou anti-dérive** (si Parakeet est utilisé) : quand la confiance moyenne d'un segment est inférieure à environ 0,93, ou qu'une détection de langue (LID) le classe en anglais alors que le profil est FR, on **re-décode** le segment avec un moteur verrouillé ou bilingue.

### 2.2 Pipeline live en 3 passes

```
Micro 16 kHz ─► ring buffer 20 ms ─► Silero VAD
   │
   ├─► PASSE 1 « provisoire »  (moteur streaming du profil)
   │     → partiels : préfixe STABLE (LocalAgreement-2) + queue INSTABLE   [TTFT 0,3-1,5 s]
   │
   ├─► fin d'énoncé (silence VAD, longueur max)
   │
   ├─► PASSE 2 « finale »  (moteur batch du profil, énoncé + 1-2 phrases de contexte)
   │     → VERBATIM final horodaté (fait foi)                               [+0,1-1 s]
   │
   ├─► PASSE 3a « règles » (< 5 ms)
   │     hésitations FR/EN (« euh », « um »), répétitions immédiates, commandes vocales
   │
   └─► PASSE 3b « nettoyage LLM » (llama.cpp, température 0, si un marqueur est détecté ou en dictée)
         → liste d'ÉDITIONS JSON (contrainte GBNF), jamais de texte libre      [+0,3-1,5 s]
```

**Nettoyage par éditions, pas par réécriture.** Le LLM renvoie des **suppressions de spans** par indices de mots, par exemple `{"delete":[[2,5]]}` pour « rendez-vous lundi, non pardon, mardi ». Il ne peut remplacer qu'avec des mots déjà présents ou issus du glossaire. Cela garantit :
- aucune hallucination ni traduction ;
- un verbatim préservé ;
- un diff directement affichable ;
- un retour au verbatim si le JSON est invalide.

**Marqueurs d'auto-correction** (prompt bilingue avec exemples et contre-exemples)
- FR : « non pardon », « enfin », « je veux dire », « plutôt », « non attends », « efface ça ».
- EN : « I mean », « no wait », « actually », « scratch that », « never mind ».
- Contre-exemples à **ne pas** corriger : « je ne veux pas », « I actually enjoyed it ».

### 2.3 Modèle de données d'un segment live
Contrat de référence : `crates/ta-core/src/transcript.rs` et `edit.rs` (miroir TS : `apps/desktop/src/types/core.ts`).
```json
{ "id": 42, "rev": 3, "state": "provisional | final | cleaned | sealed",
  "track": "mic", "speaker": null, "stable_len": 4,
  "words": [{ "text": "push", "t0": 12.9, "t1": 13.1, "confidence": 0.94, "lang": "en" }],
  "edits": [{ "op": "delete", "span": { "start": 2, "end": 5 }, "reason": "self_repair" }] }
```
- La **langue est portée par chaque mot** (`lang`), ce qui gère le code-switching.
- Le verbatim est `words` ; le texte nettoyé est calculé à partir de `words` et `edits` ; il n'est pas stocké.

Le cœur Rust émet un événement Tauri `segment-updated` à chaque révision. L'UI ignore les révisions périmées (`rev` inférieur) et calcule un diff au niveau des mots.

### 2.4 Préréglages de latence
| Paramètre | ⚡ **Instantané** | ⚖️ **Équilibré** (défaut) | 🎯 **Précis** |
|---|---|---|---|
| Morceau de la passe 1 | 160 ms | 560 ms | 1120 ms |
| Partiels affichés | tout, queue en gris clair | préfixe stable + queue atténuée | préfixe stable seulement |
| Silence de fin d'énoncé | 300 ms | 500-600 ms | 800-1000 ms |
| Énoncé max (coupure forcée) | 8 s | 15 s | 25 s |
| Passe 2 | modèle léger | modèle du profil + contexte | modèle le plus précis + glossaire |
| Nettoyage | règles en live, LLM à la fin | règles + LLM 3-4B par phrase | LLM 7-9B, fenêtre de 2 phrases |
| **Cible TTFT** | ≤ 300 ms | ≤ 800 ms | ≤ 1,5 s |
| **Cible de finalisation** | ≤ 0,6 s | ≤ 1,5 s | ≤ 3-4 s |
| Révisions visibles | fréquentes, acceptées | rares | quasi nulles |

L'interface propose un **curseur continu** qui interpole entre ces trois points. Le mode avancé affiche les mesures réelles (TTFT, finalisation, révisions/min).

### 2.5 Dictée vs réunion
**Dictée.** Une fois injecté dans une autre application, le texte est considéré comme **non révisable**. Une **fenêtre d'aperçu** flottante près du curseur montre la progression gris → noir → nettoyé.

Politiques d'injection :
1. **À la fin** *(défaut)* : texte nettoyé injecté au relâchement du raccourci.
2. **Par phrase** : chaque phrase est injectée une fois finale et nettoyée.
3. **Frappe live** *(expérimental)* : seul le préfixe stable est injecté. Les corrections se font par retours arrière, limités à la phrase courante. Ce mode est désactivé dans les terminaux, avec un IME actif et dans les champs à autocomplétion.

« **Efface ça** / **scratch that** » n'est reconnu que s'il est isolé en début ou fin d'énoncé. Avant injection, il édite le tampon. Après injection, il envoie N retours arrière (N = longueur de la dernière injection), avec annulation possible.

**Réunion.** Pas d'injection : tout reste révisable dans l'application. Deux couches :
- **verbatim**, qui fait foi pour l'archive et les citations ;
- **nettoyé**, activable à l'affichage.

Le LLM ne touche jamais au verbatim. Un segment est **scellé** environ 5 s après la passe 2 : plus aucune révision visuelle, pour ne pas gêner la lecture.

### 2.6 UX des révisions
- Provisoire en gris (opacité 55-60 %) → stable en noir → nettoyé avec un petit marqueur. Le survol montre le verbatim et les suppressions barrées.
- Fondu de 150-200 ms sur les seuls mots modifiés. Aucune remise en page au-dessus de la ligne active.
- Défilement automatique uniquement si l'utilisateur est en bas.
- Jamais de révision visuelle au-delà des 2 dernières phrases. Option « réduire les animations ».
- Option « **montrer les corrections** » (barré éphémère) pour gagner la confiance de l'utilisateur ; « annuler le nettoyage » en un clic.

---

## 3. Spike S7 et extension de S1

### Corpus code-switching (lot 0.5)
- 45-60 min, soit 200-300 énoncés : voix du porteur + 2-3 locuteurs, micro de laptop, avec du bruit, lu **et** spontané.
- Répartition :
  - 50 % de FR avec insertions EN (jargon, verbes francisés : « pusher », « merger ») ;
  - 20 % de bascules entre phrases ;
  - 15 % de FR pur et 15 % d'EN pur (témoins).
- \+ sous-ensemble FR-EN de ServiceNow `asr_codeswitched` + paire fr-en de CS-FLEURS.
- Référence annotée avec **la langue de chaque mot**. Jeu d'auto-corrections FR/EN annoté (vraies corrections + contre-exemples).

### Métriques et critères d'adoption
| Métrique | Critère |
|---|---|
| Dérive / traduction parasite | **0 événement** sur tout le corpus |
| WER sur les mots aux points de bascule | < 15 % |
| WER global du corpus mixte | < 12 % |
| WER des témoins monolingues | pas de régression > 1 point vs meilleur moteur monolingue |
| Fausses suppressions du nettoyage | < 1 % des mots |
| Auto-corrections correctement appliquées | > 85 % |
| TTFT / finalisation | conformes aux préréglages, sur les 3 plateformes |

### Matrice de test
Kyutai stt-1b-en_fr · Nemotron 3.5 Streaming (auto et `fr`) · Qwen3-ASR 1.7B · Parakeet v3 (+ garde-fou) · Whisper turbo (`fr` + prompt bilingue)
× CPU x86 · Apple Silicon · GPU NVIDIA.

---

## 4. Risques spécifiques

| Risque | Mitigation |
|---|---|
| Aucun moteur ne passe les critères de code-switching | Post-correction LLM bilingue + glossaire ; à plus long terme, fine-tuning léger sur données synthétiques (texte LLM + TTS : -33 % d'erreurs aux bascules publié sur EN-DE) |
| Kyutai trop lent sur CPU seul | Nemotron en auto sur CPU ; Kyutai réservé à Apple Silicon et aux GPU |
| Runtimes multiples (sherpa-onnx / transcribe.cpp + candle pour Kyutai) | Trait `StreamingAsr` commun ; évaluer transcribe.cpp comme runtime unique |
| Calcul concurrent (passes 1 + 2 + LLM) sur CPU | File d'attente qui abandonne les partiels périmés ; LLM différé ou désactivé si la file sature |
| Sur-correction ou traduction par le LLM | Éditions de spans seulement ; jeu de contre-exemples ; couche verbatim ; annulation en un clic |
| Sauts visuels entre passe 1 et passe 2 | Alignement par horodatage, remplacement limité au segment concerné |
| Faux déclenchement de « efface ça » | Détection stricte (isolé en début/fin d'énoncé) ; affichage dans l'aperçu ; annulation |
| Licences (Kyutai CC-BY, Nemotron OpenMDW) | Attribution dans l'app ; revue avant la bêta |

## 5. Sources
- Code-switching : https://huggingface.co/blog/ServiceNow-AI/code-switching · https://arxiv.org/html/2609.35645v1 · https://arxiv.org/pdf/2509.14161 · https://github.com/getdictus/dictus-ios/issues/552 · https://arxiv.org/abs/2606.21990
- Kyutai : https://huggingface.co/kyutai/stt-1b-en_fr · https://github.com/kyutai-labs/delayed-streams-modeling
- Nemotron Streaming : https://huggingface.co/nvidia/nemotron-3.5-asr-streaming-0.6b · https://huggingface.co/onnx-community/nemotron-3.5-asr-streaming-0.6b-onnx-int4
- Qwen3-ASR : https://github.com/QwenLM/Qwen3-ASR · transcribe.cpp : https://github.com/handy-computer/transcribe.cpp
- Streaming / stabilité : https://github.com/ufal/whisper_streaming · https://github.com/ufal/SimulStreaming · https://docs.aws.amazon.com/transcribe/latest/dg/streaming-partial-results.html · https://arxiv.org/abs/2006.01416
- Self-repair : https://docs.wisprflow.ai/articles/5373093536-how-do-i-use-smart-formatting-backtrack · https://arxiv.org/abs/2605.12242 · https://research.google/blog/identifying-disfluencies-in-natural-speech/
