# Corpus de benchmark — protocole de constitution (lot 0.5)

Ce dossier contient le **corpus de référence** qui sert à trancher les choix de moteurs (« mesurer, pas supposer », doc 05) :

- **S1** — banc STT : WER FR/EN, code-switching (dérive, WER aux bascules), latence ;
- **S4** — diarisation : DER ;
- **S7** — live auto-correctif : TTFT, finalisation, erasure, nettoyage (fausses suppressions, auto-corrections) ;
- **2.9** — tests de non-régression du pipeline (seuils WER/DER).

Les métriques sont calculées par `scripts/bench` (`python -m tabench …`, voir `scripts/bench/README.md`). Sources : `docs/04-plan-action.md` (lot 0.5, indicateurs) et `docs/06-live-bilingue-autocorrection.md` §3.

> État actuel : seuls les **schémas** (`schema/`) et de **petits exemples texte factices** (`examples/`) sont versionnés. Les enregistrements sont à constituer selon ce protocole.

---

## 1. Ce qui est versionné, et ce qui ne l'est pas

| Versionné (git) | **Non versionné** |
|---|---|
| `schema/` : JSON Schemas des formats | **Tout audio** : `.wav`, `.flac`, `.mp3`, `.m4a`, `.opus`, `.webm` (voix de personnes, volume) |
| `examples/` : petits exemples texte factices utilisés par les tests | Formulaires de consentement signés (données personnelles) |
| `corpus/manifest.jsonl` : inventaire (id, empreinte sha256, durée, conditions, licence, id de consentement) | Vidéos YouTube et jeux publics téléchargés |
| `corpus/**/*.ref.jsonl`, `*.rttm`, `*.uem` : références annotées | Sorties brutes des moteurs et résultats (`scripts/bench/results/`) |
| Ce protocole | Toute copie du corpus sur un service en ligne |

Les audios vivent sous `fixtures/audio/` (ignoré par git, cf. `.gitignore` racine et `fixtures/.gitignore`) et sont partagés **hors dépôt** (disque chiffré ou stockage privé choisi par le porteur). Le `sha256` du manifeste garantit que tout le monde mesure les mêmes fichiers. Les références textuelles ne contiennent que des pseudonymes ; si un extrait contient des informations sensibles (noms de clients, chiffres internes), elles sont remplacées dans le script lu, ou l'extrait est écarté.

## 2. Arborescence

```
fixtures/
  README.md                     # ce protocole
  schema/                       # formats (versionnés)
    reference.schema.json       # référence annotée par mot (une ligne JSONL = un énoncé)
    hypothesis.schema.json      # sortie d'un moteur (une ligne JSONL = un énoncé)
    partials.schema.json        # journal des partiels horodatés (live)
    cleaning_prediction.schema.json  # éditions prédites par le nettoyage
    manifest.schema.json        # inventaire des enregistrements
  examples/                     # exemples texte factices (versionnés, utilisés par les tests)
  corpus/                       # références réelles (versionnées)
    manifest.jsonl
    codeswitch/   cs_0001.ref.jsonl …
    selfrepair/   sr_0001.ref.jsonl …
    meeting/      mtg_0001.ref.jsonl  mtg_0001.rttm  [mtg_0001.uem] …
    dictation/    dic_0001.ref.jsonl …
    youtube/      yt_0001.ref.jsonl   [yt_0001.rttm] …
    public/       servicenow_fr_en.ref.jsonl  csfleurs_fr_en.ref.jsonl …
  audio/                        # NON versionné : même sous-arborescence que corpus/
    codeswitch/   cs_0001.wav …
```

## 3. Nommage

- Identifiant d'enregistrement : `<domaine>_<NNNN>` — `cs` (code-switching), `sr` (auto-corrections), `mtg` (réunion), `dic` (dictée), `yt` (YouTube). Numérotation continue, jamais réutilisée (un extrait retiré garde son numéro).
- Identifiant d'énoncé dans un enregistrement long : `<domaine>_<NNNN>_<MMM>` (ex. `cs_0003_017`), avec `t0`/`t1` en secondes dans l'audio.
- Fichiers : `<id>.wav`, `<id>.ref.jsonl`, `<id>.rttm`, `<id>.uem`. Hypothèses d'un moteur : `scripts/bench/results/<spike>/<moteur>/<jeu>.hyp.jsonl` ; partiels : `<jeu>.partials.jsonl` ; éditions prédites : `<jeu>.pred.jsonl`.
- Locuteurs : pseudonymes `spk_a`, `spk_b`… stables sur tout le corpus (le porteur = `spk_a`). La table pseudonyme ↔ personne reste avec les consentements, hors dépôt.

## 4. Formats de fichiers

| Fichier | Format |
|---|---|
| Audio | WAV **16 kHz, mono, PCM 16 bits** (format d'entrée des moteurs). Conserver aussi l'original (48 kHz, stéréo si deux pistes) sous `audio/raw/`. Réunions enregistrées avec l'application : deux pistes **micro / système** si possible (astuce des deux pistes, ADR-005). |
| Référence | JSONL, une ligne par énoncé, `reference.schema.json` : `id`, `words` (objets `{"text", "lang"}` avec `lang` ∈ `fr`/`en`/`other`, option `francized`), `category`, `speaker`, `style`, `condition`, `edits` attendues, `counter_example`. |
| Hypothèse moteur | JSONL `hypothesis.schema.json` : `id` + `text` ou `words` (avec `lang` par mot si le moteur la fournit). |
| Partiels live | JSONL `partials.schema.json` : lignes `meta` (`speech_start_ms`, `speech_end_ms`) et partiels `{t_ms, words[], stable_len[, final]}`. |
| Éditions prédites | JSONL `cleaning_prediction.schema.json` : `{id, edits[]}` au format `ta-core` (`crates/ta-core/src/edit.rs`). |
| Locuteurs | RTTM standard : `SPEAKER <fichier> 1 <début> <durée> <NA> <NA> <locuteur> <NA> <NA>`. |
| Inventaire | `corpus/manifest.jsonl`, `manifest.schema.json`. |

## 5. Composition du corpus

### 5.1 Extraits généraux — 10 à 15 extraits (WER FR/EN, DER, dictée)

| Domaine | Nombre | Durée | Contenu | Annotations |
|---|---|---|---|---|
| Réunion (`mtg`) | 4-6 | 5-10 min | 2 à 4 locuteurs, visio et présentiel, chevauchements naturels, micro de laptop | Référence + **RTTM** ; deux pistes si possible |
| Dictée (`dic`) | 3-5 | 1-3 min | Phrases dictées (courriels, notes), avec hésitations et auto-corrections | Référence + éditions attendues |
| YouTube (`yt`) | 3-4 | 3-5 min | Contenu bruité (musique de fond, extérieur), FR et EN | Référence (+ RTTM si plusieurs voix). Préférer des vidéos sous **licence Creative Commons** ; noter URL et licence dans le manifeste ; usage interne de mesure, aucune redistribution. |

### 5.2 Corpus code-switching FR/EN — 45 à 60 min, 200 à 300 énoncés

- **Locuteurs** : voix du porteur + 2 à 3 autres locuteurs (accents et débits variés).
- **Conditions** : micro de laptop, avec du bruit réaliste (bureau, café) sur au moins un tiers ; noter `condition` pour chaque énoncé.
- **Style** : environ moitié **lu** (scripts préparés), moitié **spontané** (consignes : raconter sa semaine de travail, décrire un bug, faire un point de sprint…).
- **Répartition des énoncés** (exemple pour 250 énoncés) :

| Catégorie (`category`) | Part | Exemple pour 250 | Contenu |
|---|---|---|---|
| `cs_insertion` | **50 %** | 125 | FR avec insertions EN : jargon (« on doit push la feature avant la deadline »), verbes francisés (« pusher », « merger », « checker »), expressions (« c'est pas un big deal ») |
| `cs_inter_sentence` | **20 %** | 50 | Bascules entre phrases (« je finis le rapport ce soir. Then I'll send it to the client. ») |
| `mono_fr` | **15 %** | 37-38 | Français pur (témoin) |
| `mono_en` | **15 %** | 37-38 | Anglais pur (témoin) |

- Les scripts lus couvrent une liste de jargon tech/produit fréquent (push, pull request, merge, build, release, deploy, feature, bug, deadline, sprint, backlog, roadmap, meeting, call, slide, feedback, design…) et des noms propres (outils, entreprises) étiquetés `other`.
- Le témoin monolingue sert au critère « pas de régression > 1 point vs le meilleur moteur monolingue ».
- S'y ajoutent, quand les licences le permettent, le sous-ensemble FR-EN de ServiceNow `asr_codeswitched` et la paire fr-en de CS-FLEURS (`corpus/public/`, voir `scripts/bench/README.md`).

### 5.3 Jeu d'auto-corrections FR/EN (`sr`)

Énoncés courts, lus et spontanés, annotés avec les **éditions attendues** (`edits`) :

| Type | Volume visé | Exemples |
|---|---|---|
| Auto-corrections FR (`self_repair`) | ≥ 40 | « rendez-vous lundi non pardon mardi » ; « à dix heures enfin onze heures » ; « envoie-le à Paul je veux dire à Marie » ; « plutôt », « non attends » |
| Auto-corrections EN (`self_repair`) | ≥ 25 | « send it to Paul no wait to Marie » ; « 2 actually 3 » ; « I mean » |
| Commandes vocales (`voice_command`) | ≥ 10 | « efface ça » / « scratch that » **isolés** en début ou fin d'énoncé |
| Hésitations et répétitions (`filler`, `repetition`) | ≥ 20 | « euh », « um », « je je pense » |
| **Contre-exemples** (`counter_example: true`, `edits: []`) | ≥ 30 | « je ne veux pas venir », « I actually enjoyed it », « je veux dire quelque chose », « efface ça » au milieu d'une phrase (« il a dit efface ça puis… »), « plutôt bien » |

Les indices des éditions portent sur la liste `words` telle qu'écrite dans la référence (intervalle semi-ouvert `[start, end)`). Une auto-correction supprime le **reparandum et le marqueur** (« lundi non pardon »), jamais la réparation (« mardi »).

## 6. Conventions de transcription et d'annotation

- **Verbatim** : on transcrit ce qui est dit, y compris hésitations (« euh », « um ») et faux départs. La normalisation de `tabench` gère casse, ponctuation, apostrophes typographiques et espaces insécables.
- **Nombres** : `tabench` ne normalise pas les nombres (« trois » ≠ « 3 »). Convention proposée (à valider avec le porteur avant la première annotation) : nombres **en chiffres** pour les quantités, heures et dates (« 10:30 », « 3,5 % ») comme le produisent la plupart des moteurs ; en lettres pour « un/une » article et les expressions figées. Les écarts d'ITN observés sont signalés dans les comptes rendus de spike.
- **Langue par mot** (`lang`) :
  - `en` : mot prononcé en anglais, y compris un anglicisme prononcé à l'anglaise (« deadline », « meeting ») ;
  - `fr` : mot français, y compris les **verbes et mots anglais francisés** (« pusher », « merger », « checker ») marqués `"francized": true`, et les emprunts lexicalisés prononcés à la française (« parking », « week-end » selon la prononciation) ;
  - `other` : noms propres, marques, sigles épelés, nombres ambigus, autres langues (ignorés pour les bascules).
- **Ponctuation** : facultative, détachée ou collée ; elle est retirée par la normalisation.
- **Double annotation** de 10 % du corpus par une seconde personne ; mesurer l'accord (WER entre les deux références, accord sur `lang`) et arbitrer les désaccords avant de geler une version.
- Le premier jet de transcription peut être produit par un moteur **qui n'est pas dans la matrice de test** (pour ne pas biaiser la référence vers un candidat), puis corrigé intégralement à l'écoute.

## 7. Consentement et données personnelles

- **Consentement écrit** de chaque locuteur avant l'enregistrement : finalité (mesure de la qualité de transcription d'un logiciel local), stockage local et hors dépôt, absence de publication, durée de conservation (jusqu'à la fin du projet, puis suppression), droit de retrait à tout moment (l'extrait est alors supprimé et son numéro gelé).
- Le formulaire signé est conservé **hors dépôt** ; le manifeste ne contient que son identifiant (`CONS-AAAA-NNN`), `self` pour le porteur, `public` pour un jeu public.
- Pas de nom réel dans les références ni le manifeste : pseudonymes `spk_*`. Les participants d'une réunion enregistrée doivent **tous** avoir consenti ; sinon l'extrait n'est pas retenu.
- Pas d'audio de tiers récupéré sans droit : YouTube uniquement pour un usage interne de mesure, de préférence sous licence CC, URL et licence notées.

## 8. Étapes de constitution

1. Préparer les scripts lus et les consignes spontanées (répartition du §5.2, jeu du §5.3).
   Les scripts lus sont écrits dans `corpus/scripts/lot*.txt` (balisage : `{anglais}`, `~francisé`, `@NomPropre`, `[supprimé|raison]`, `!` = contre-exemple) ; `python scripts/corpus/build_reading_scripts.py fixtures/corpus/scripts/lot1.txt` génère les références `corpus/<domaine>/<id>.ref.jsonl` et la feuille de lecture `docs/corpus-lot1-a-lire.md`. Lot 1 : 40 énoncés de code-switching (`cs_0001`) et 37 d'auto-corrections (`sr_0001`), lus par le porteur.
2. Recueillir les consentements ; attribuer les pseudonymes.
3. Enregistrer (WAV d'origine), convertir en 16 kHz mono PCM 16 bits, calculer le `sha256`.
4. Segmenter en énoncés (`t0`/`t1`), transcrire (premier jet), corriger à l'écoute.
5. Annoter la langue de chaque mot, les éditions attendues (jeu `sr`), les tours de parole (RTTM des réunions).
6. Seconde passe et double annotation de 10 %.
7. Valider les fichiers : `python -m pytest scripts/bench -q` pour les exemples ; pour le corpus, charger chaque référence avec `tabench` (toute erreur de format est signalée) et, si `jsonschema` est disponible, valider contre les schémas.
8. Renseigner `corpus/manifest.jsonl` et répartir en `dev` (réglage des seuils, ex. paramètres de dérive) / `test` (mesures publiées, jamais utilisé pour régler).
9. Geler une version (commit des références + tag `corpus-vN`) ; toute correction ultérieure crée une nouvelle version et les résultats indiquent la version mesurée.

## 9. Exemples versionnés (`examples/`)

Données **factices**, texte uniquement, utilisées par les tests de `scripts/bench` :

| Fichiers | Contenu |
|---|---|
| `codeswitch_demo.ref.jsonl` + `.hyp_good.jsonl` / `.hyp_drift.jsonl` | 5 énoncés (insertions EN, bascule entre phrases, témoins FR et EN). Le moteur « good » fait 2 erreurs aux bascules ; le moteur « drift » traduit deux énoncés FR en anglais (2 événements de dérive). |
| `live_demo.partials.jsonl` + `live_demo.ref.jsonl` | Partiels horodatés de « on doit push la feature avant la deadline » et « rendez-vous lundi non pardon mardi » (révisions, une violation de stabilité). |
| `cleaning_demo.ref.jsonl` + `.pred.jsonl` | Auto-corrections FR/EN, contre-exemples (« je ne veux pas venir », « I actually enjoyed it »), une hésitation ; prédictions exactes, débordantes, manquées et un faux déclenchement. |
| `der_demo.ref.rttm` + `.hyp.rttm` | Deux réunions factices : confusion simple ; parole manquée, fausse alarme et chevauchement. |
