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

### 2.7 Passe finale de la dictée : mesures et choix (déc. 2026)

**Problème.** Le porteur trouve que la reconnaissance de la dictée fait trop d'erreurs ; le nettoyage par LLM, lui, convient. Conditions réelles : AirPods en Bluetooth « mains libres » (bande téléphonique ≈ 300–3 400 Hz, échantillonnage 8 kHz, bruit), profil surtout « Français + anglais mélangés », parfois français seul. Passe finale d'alors : Qwen3-ASR 0.6B int8 (CPU, indice « français ») en mixte, Parakeet TDT v3 en français.

**Protocole (mesuré, pas estimé).**
- *Corpus de dictée* (21 énoncés) : 12 en français, 6 en français avec jargon anglais dans la phrase (« faire le merge de la pull request avant la daily »), 3 avec changement de langue **entre deux phrases** (« Je t'envoie le lien de la réunion. Let me know if you can join the call at three. »). Faute de parole française sous licence ouverte joignable depuis l'environnement de dev (Hugging Face bloqué), ils sont **synthétisés** (voix Piper fr_FR siwis, upmc, tom ; en_US lessac pour l'anglais, jargon anglais prononcé avec un accent français), puis passés dans une simulation Bluetooth : bruit rose à 15 dB et 8 dB de rapport signal/bruit, filtre passe-bande 300–3 400 Hz, rééchantillonnage 16 → 8 → 16 kHz.
- *Clips simulés existants* (`scratchpad/sim`, sources : `test_wavs` des modèles sherpa-onnx) : `fr_snr10` / `fr_snr5` (phrase de Parakeet « Ne vous demandez pas ce que votre pays… », bruit à 10 et 5 dB), `fr_then_en` (94 s : phrase française de Qwen3-ASR puis discours anglais), `cut10/20/30` (ses 10, 20, 30 premières secondes), `bt_snr15` / `bt_snr8` (`cut20` en Bluetooth simulé), `en15` (anglais seul). Références : transcriptions fournies avec les `test_wavs`, coupées aux horodatages de Parakeet (± 1 mot à la coupure).
- *Mesure* : WER (et CER) après normalisation `tabench` (minuscules, ponctuation, élisions séparées, nombres en chiffres, hésitations ignorées) ; RTF sur CPU = temps de calcul / durée audio, 4 fils, machine de dev partagée avec d'autres builds (valeurs relatives seulement). Tous les modèles sont les exports int8 de sherpa-onnx (Python `sherpa-onnx`), décodage glouton. Whisper y est donc mesuré **avec les mêmes poids** que la version livrée, mais pas avec le même moteur (livré : whisper.cpp, quantification q5_0, recherche en faisceau de 5 sur GPU, en principe au moins aussi bon).
- *Modes de langue* : `fr` = langue forcée ; `auto` = détection libre ; `fr/en` = détection restreinte au français et à l'anglais (une autre langue détectée → français) ; `fr/en par phrase` = découpe de l'énoncé aux pauses (≥ 0,26 s, énergie), détection français/anglais par morceau, puis décodage des morceaux consécutifs de même langue **ensemble** (tout l'énoncé d'un bloc s'ils sont tous de la même langue) — c'est le mode livré.

**WER (%) par condition** (« Mixte » = jargon anglais dans la phrase ; « Inter » = changement de langue entre phrases ; — = non mesuré) :

| Modèle (taille des poids) | Mode | FR propre | FR BT 15 | FR BT 8 | Mixte propre | Mixte BT 15 | Mixte BT 8 | Inter propre | Inter BT 15 | Inter BT 8 | fr_snr10 | fr_snr5 | bt_snr15 | bt_snr8 | cut20 | cut30 | en15 | fr_then_en | RTF CPU | GPU 6 Go (avec Kyutai + LLM 2B) |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| **Whisper large-v3-turbo** (0,55 Go en q5_0) | **fr/en par phrase** | 3,4 | 1,7 | 6,2 | **6,1** | **8,5** | **18,3** | **0,0** | **0,0** | **4,3** | 0,0 | 4,8 | **23,1** | **40,4** | **7,7** | 27,5 | 7,3 | 27,8 | 1,90 ¹ | ✅ ≈ 0,9 Go |
| Whisper large-v3-turbo | fr/en (énoncé entier) | 3,4 | 1,7 | 3,4 | 6,1 | 8,5 | 15,9 | 45,7 | 47,8 | 34,8 | 0,0 | 4,8 | 96,2 ² | 69,2 | 69,2 | 27,5 | 7,3 | 27,8 | 0,28 | ✅ |
| Whisper large-v3-turbo | fr | 3,4 | 1,7 | 3,4 | 6,1 | 8,5 | 15,9 | 56,5 | 54,3 | 58,7 | 0,0 | 4,8 | 71,2 | 100 | 69,2 | 31,2 | 97,6 ² | 94,5 | 0,24 | ✅ |
| Whisper large-v3-turbo | auto | 3,4 | 1,7 | 3,4 | 6,1 | 8,5 | 15,9 | 45,7 | 47,8 | 34,8 | 0,0 | 4,8 | 96,2 | 69,2 | 69,2 | 27,5 | 7,3 | 27,8 | 0,83 | ✅ |
| Whisper large-v3 (1,0 Go en q5_0) | fr/en | 1,1 | 0,6 | 5,6 | 6,1 | 6,1 | 17,1 | 54,3 | 32,6 | 32,6 | 0,0 | 9,5 | 92,3 | 63,5 | 69,2 | 26,2 | 12,2 | 29,6 | 3,93 | ⚠️ ≈ 1,5 Go, 4× plus lent |
| Qwen3-ASR 0.6B (0,95 Go int8, actuel) | indice fr | 2,3 | 1,1 | 5,1 | 17,1 | 24,4 | 42,7 | 4,3 | 0,0 | 17,4 | 0,0 | 0,0 | 48,1 | 65,4 | 23,1 | 18,8 | 2,4 | 57,4 | 0,25 | CPU seulement (sherpa) |
| Qwen3-ASR 0.6B | auto | 1,7 | 1,7 | 5,1 | 19,5 | 26,8 | 37,8 | 19,6 | 30,4 | 43,5 | 0,0 | 0,0 | 100 ³ | 92,3 | 23,1 | 18,8 | 12,2 | 34,3 | 1,11 | CPU seulement |
| Parakeet TDT v3 (0,64 Go int8, actuel en FR) | — | 1,1 | 4,0 | 7,9 | 11,0 | 18,3 | 40,2 | 0,0 | 39,1 | 21,7 | 0,0 | 9,5 | 100 ² | 92,3 | 55,8 | 45,0 | 14,6 | 37,3 | 0,32 | CPU seulement |
| NVIDIA Canary 180M Flash (0,2 Go) | fr | 4,0 | 4,5 | 7,9 | 28,0 | 28,0 | 47,6 | 50,0 | 52,2 | 60,9 | 9,5 | 9,5 | 92,3 | 98,1 | 94,2 | 77,5 | 100 | 94,2 | 0,40 | non retenu |
| Cohere Transcribe 14 langues (2,7 Go int8) | fr | 4,0 | 1,1 | 1,7 | 6,1 | 11,0 | 17,1 | 54,3 | 30,4 | 43,5 | 0,0 | 0,0 | 53,8 | 75,0 | 69,2 | 77,5 | 100 | 92,0 | 0,20 | non retenu (licence non vérifiée, pas de version GPU simple) |
| Meta Omnilingual ASR 1B CTC v2 (1 Go int8) | — | 5,1 | 5,1 | 9,0 | 19,5 | 26,8 | 39,0 | 0,0 | 6,5 | 10,9 | 0,0 | 9,5 | 73,1 | 76,9 | 71,2 | 82,5 | 75,6 | 96,5 | 0,43 | non retenu |

¹ Avec sherpa-onnx, chaque détection de langue est un décodage complet ; whisper.cpp ne passe que l'encodeur (un pas de décodeur). ² Traduction : l'énoncé (ou sa partie française) ressort en anglais, ou l'inverse. ³ Dérive vers le chinois (« 提案 »), d'où l'indice « français » actuel.

**CER (%)**, mêmes colonnes du corpus (FR propre / BT 15 / BT 8 · Mixte propre / BT 15 / BT 8 · Inter propre / BT 15 / BT 8) : Whisper turbo fr/en par phrase 0,9 / 0,3 / 2,9 · 4,3 / 5,5 / 9,8 · 0,0 / 0,0 / 1,9 ; Qwen3-ASR 0.6B (indice fr) 0,7 / 0,4 / 2,4 · 9,3 / 13,8 / 23,4 · 2,8 / 0,0 / 11,6 ; Parakeet 0,8 / 1,3 / 3,3 · 5,3 / 10,0 / 23,2 · 0,0 / 34,7 / 20,8.

**Non mesurés** : Qwen3-ASR 1.7B et Canary 1B v2 (aucun export sherpa-onnx publié, Hugging Face bloqué), Whisper via whisper.cpp lui-même (fichier ggml sur Hugging Face uniquement).

**Lecture.**
- Le **jargon anglais dans une phrase française** est le cas courant de la dictée du porteur : Whisper divise l'erreur par 2 à 3 par rapport à Qwen3-ASR 0.6B (8,5 % contre 24,4 % en Bluetooth 15 dB, 18 % contre 43 % à 8 dB). Qwen3-ASR francise le jargon (« la daily » → « la Daily », « pull request » → « poule request »…) ; Parakeet aussi, et s'effondre en bande étroite bruitée.
- En **français seul**, tous sont proches en audio propre ; en Bluetooth bruité, Whisper (langue forcée) reste le plus stable (3,4 % à 8 dB contre 5,1 % et 7,9 %).
- Le point faible de Whisper est le **changement de langue entre phrases dans un même énoncé** : décodé d'un bloc, il oublie ou traduit la phrase de l'autre langue (45–57 %). La découpe aux pauses avec détection restreinte par morceau corrige ce cas (0–4 %) sans dégrader le jargon dans la phrase, pour un léger recul sur le français seul très bruité (6,2 % contre 3,4 % à 8 dB, un morceau détecté anglais à tort). Sans pause entre les deux phrases, le défaut reste possible.
- Whisper large-v3 n'apporte pas assez pour 2× la mémoire et 4× le temps. Cohere Transcribe est proche de Whisper sur le jargon mais oublie ou traduit la phrase de l'autre langue (et sa licence n'est pas vérifiée) ; Omnilingual garde bien les deux langues mais fait 2 à 3× plus d'erreurs sur le jargon et sur les longs extraits ; Canary 180M est nettement moins bon.

**Choix.**
- Passe finale de la dictée, profils **mixte, français et anglais**, dans la version « carte graphique » : **Whisper large-v3-turbo, ggml q5_0**, sur le GPU. Langue : figée en français / anglais ; profil mixte = « fr/en par phrase » ci-dessus, jamais de traduction (`translate` désactivé, tokens non-parole supprimés, génériques de sous-titres hallucinés filtrés). Le glossaire et le contexte des énoncés précédents (300 caractères) passent en prompt initial si le pipeline en fournit.
- Sans GPU utilisable (version normale, carte trop ancienne, moins de 2 Go de VRAM, échec au chargement) : **inchangé**, Qwen3-ASR 0.6B (mixte) / Parakeet (français) sur le CPU, avec la raison affichée à côté du modèle.
- **Moteur : whisper.cpp via `whisper-rs`** (CUDA en option de compilation). Écartés : sherpa-onnx CUDA (bibliothèque partagée onnxruntime-gpu + cuDNN 9 ≈ 1 Go à livrer, et les modèles int8 tournent mal sur l'exécuteur CUDA d'ONNX Runtime) ; candle (Whisper sans poids quantifiés épinglables ni tokenizer prêt, il aurait fallu un fichier de plus de 1,6 Go). whisper.cpp se compile avec CMake dans le même job CI que Kyutai, réutilise les DLL CUDA déjà livrées (cudart, cuBLAS) et n'ajoute que ≈ 1 Mo de code CPU et quelques Mo de noyaux CUDA à l'exe.
- **Mémoire GPU** (estimation, non mesurée sur la machine) : ≈ 0,55 Go de poids + ≈ 0,3 Go de tampons (faisceau de 5) + contexte CUDA partagé ≈ **0,9 Go**. Avec Kyutai (≈ 2,5–3 Go) et le LLM de nettoyage 2B (≈ 1,6 Go) : ≈ 5 Go sur 6 Go ; c'est la configuration « Équilibré » que propose désormais la calibration sur le PC cible (doc 07 §8.1).
- **Latence** (estimation) : l'encodeur de Whisper traite toujours une fenêtre de 30 s ; sur une RTX 3060 Laptop on attend ≈ 0,15–0,25 s par passage d'encodeur en f16 et ≈ 0,2–0,4 s de décodage en faisceau pour 10 s de parole, soit **≈ 0,5–0,8 s** pour un énoncé de 10 s sans pause, **≈ 1–1,4 s** avec deux morceaux (une détection par morceau). Dans l'objectif de 1,5 s, à vérifier sur la machine du porteur.

**Limites.** Voix synthétiques et petit corpus : les écarts de moins de 2 points ne sont pas significatifs. À refaire avec de vraies dictées du porteur (AirPods, puis micro intégré).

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
