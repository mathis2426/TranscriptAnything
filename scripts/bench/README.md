# tabench — banc de mesure de Transcript Anything

Outils de **développement** (non livrés dans l'application) pour les spikes **S1** (moteurs STT, code-switching FR/EN), **S4** (diarisation) et **S7** (live auto-correctif), puis pour les tests de non-régression du lot 2.9. Voir `docs/04-plan-action.md` (lot 0.5) et `docs/06-live-bilingue-autocorrection.md` §3.

- Python ≥ 3.11, **bibliothèque standard uniquement** (pas de torch, pyannote, jiwer…). Seul `pytest` sert aux tests.
- **Aucun accès réseau.** Les moteurs sont exécutés ailleurs (spikes de l'Agent ML) ; `tabench` ne fait que comparer des fichiers texte.
- Les formats d'entrée sont décrits par les JSON Schemas de `fixtures/schema/` ; le protocole de constitution du corpus est dans `fixtures/README.md`.

## Utilisation

Depuis la racine du dépôt, sans installation :

```bash
export PYTHONPATH=scripts/bench
python -m tabench --help
```

ou, dans un environnement virtuel : `pip install -e scripts/bench` puis `tabench …`.

Chaque commande affiche un résumé lisible (`--json` pour le JSON complet) et écrit, avec `--out`, une **enveloppe JSON** (`tool`, `version`, `metric`, `engine`, `dataset`, `params`, `summary`, détails). Les noms `--engine` et `--dataset` sont déduits des fichiers à défaut : `<jeu>.ref.jsonl` → jeu ; `<jeu>.hyp_<moteur>.jsonl` ou `<moteur>/<jeu>.hyp.jsonl` → moteur.

```bash
E=fixtures/examples
# WER / MER avec détail S/D/I (--details : alignement mot à mot)
python -m tabench wer --ref $E/codeswitch_demo.ref.jsonl --hyp $E/codeswitch_demo.hyp_good.jsonl

# Code-switching : WER par langue, WER aux bascules, événements de dérive
python -m tabench codeswitch --ref $E/codeswitch_demo.ref.jsonl --hyp $E/codeswitch_demo.hyp_drift.jsonl \
  --switch-window 1 --drift-dominance 0.6 --drift-min-excess 0.3 --drift-min-words 3 --drift-window 0

# Live : TTFT, finalisation, erasure, WER des partiels
python -m tabench live --partials $E/live_demo.partials.jsonl --ref $E/live_demo.ref.jsonl --preset balanced

# Nettoyage : fausses suppressions, auto-corrections appliquées
python -m tabench cleaning --ref $E/cleaning_demo.ref.jsonl --pred $E/cleaning_demo.pred.jsonl

# Diarisation : DER (collar optionnel, --ignore-overlap)
python -m tabench der --ref $E/der_demo.ref.rttm --hyp $E/der_demo.hyp.rttm --collar 0.25

# Agrégation d'un dossier de résultats en tableaux Markdown comparant les moteurs
python -m tabench report results/ --out results/rapport.md
```

Convention conseillée pour les spikes : `scripts/bench/results/<spike>/<moteur>/<jeu>.<métrique>.json` (dossier ignoré par git) ; copier le tableau produit par `report` dans le compte rendu du spike.

Options de normalisation communes à `wer` et `codeswitch` : `--keep-case`, `--keep-punct`, `--split-elisions`.

## Métriques (définitions exactes)

Les définitions complètes sont dans les docstrings des modules ; résumé :

| Commande | Module | Définitions |
|---|---|---|
| `wer` | `align.py`, `wer.py` | Alignement Levenshtein mot à mot (coûts unitaires ; en cas d'égalité : diagonale, puis suppression, puis insertion). `WER = (S+D+I)/N`, `MER = (S+D+I)/(H+S+D+I)`. Corpus = micro-moyenne (comptes sommés). `N = 0` : WER 0 sans insertion, 1 sinon. |
| `codeswitch` | `codeswitch.py` | **WER par langue** : chaque opération est attribuée à un mot de référence (une insertion au mot de référence précédent, ou suivant en début d'énoncé). **Bascule** : entre deux mots consécutifs étiquetés `fr`/`en` de langues différentes (les mots `other` sont sautés). **Zone de bascule** (fenêtre `w`) : positions `[a−w+1, b+w−1]` ; `w = 1` ⇒ les mots dont la langue diffère du précédent ou du suivant. **WER aux bascules** = erreurs dans la zone / mots de référence de la zone (insertion comptée si un mot voisin est dans la zone). **Dérive** : segment (énoncé entier, ou fenêtre glissante de `--drift-window` mots, pas = moitié) dont la référence a ≥ `min_words` mots `fr`/`en` et une langue dominante ≥ `dominance` ; on estime la part de mots de l'*autre* langue avec la même heuristique sur la référence et sur l'hypothèse alignée (le biais s'annule) ; dérive si l'hypothèse a ≥ `min_words` mots classés et `part_hyp − part_ref ≥ min_excess`. Fenêtres signalées qui se chevauchent = un seul événement. |
| `live` | `live.py` | **TTFT** = 1er partiel non vide − début de parole. **Finalisation** = hypothèse finale − fin de parole. **Mots effacés** d'une transition `p → q` = `len(p) − LCP(p, q)`, sommés (transition vers la finale incluse). **Erasure** = mots effacés / longueur finale. **Violations stables** = Σ `max(0, min(p.stable_len, len(p)) − LCP)`. **WER partiels vs final** = Σ distances / Σ longueurs de préfixe, chaque partiel étant comparé au meilleur préfixe de la finale (les mots pas encore prononcés ne sont pas des erreurs). Avec `--ref` : WER final et WER partiels vs référence. Résumé : moyenne, p50, p90 (rang le plus proche), max. |
| `cleaning` | `cleaning.py` | Éditions au format `ta-core` (`{"op":"delete","span":{"start":2,"end":5},"reason":"self_repair"}`, intervalle `[start, end)` sur les mots verbatim ; `"span":[2,5]` accepté ; `replace` ignoré mais compté). `E`/`P` = mots supprimés attendus/prédits. **Fausses suppressions** = `|P \ E|` / nombre de mots. **Précision/rappel** mot à mot. **Auto-corrections** (raisons `self_repair`, `voice_command` par défaut) : *couverte* si tous ses mots sont dans `P`, *exacte* si en plus la plage contiguë de `P` qui la contient est identique à celle de `E`. **Déclenchements à tort** : énoncés sans suppression attendue où quelque chose est supprimé, et parmi eux les contre-exemples. |
| `der` | `der.py` | Comme `md-eval` sans UEM : intervalles élémentaires ; collar = zones de ± `c` s autour de chaque frontière de la référence non évaluées ; association locuteurs hypothèse → référence un-à-un maximisant le recouvrement (**algorithme hongrois maison**, vérifié contre une recherche exhaustive) ; `manqué = d·max(0,|R|−|H|)`, `fausse alarme = d·max(0,|H|−|R|)`, `confusion = d·(min(|R|,|H|) − appariés)` ; `DER = (manqué + FA + confusion) / parole de référence`. Durées sommées sur les fichiers. |

Le rapport Markdown vérifie les critères d'adoption quand ils s'appliquent (`OK`/`KO`) : dérives = 0, WER aux bascules < 15 %, WER global du corpus mixte < 12 %, fausses suppressions < 1 %, auto-corrections exactes > 85 %, DER < 20 % (S4), TTFT/finalisation p90 ≤ cibles du préréglage passé avec `--preset` (`crates/ta-core/src/latency.rs`).

## Heuristique de langue par mot (`langid.py`) — un indicateur, pas un modèle

Sert uniquement à estimer la part de mots anglais/français d'une hypothèse quand le moteur ne fournit pas de langue par mot (si l'hypothèse porte un champ `lang` par mot, il est utilisé). Règles, dans l'ordre : sans lettre → inconnu ; mots ambigus explicites (`on`, `a`, `plus`, `client`, `comment`, `me`…) → inconnu ; petits lexiques embarqués de mots fréquents (≈ 275 mots FR, ≈ 225 mots EN, ≈ 55 ambigus ; un mot présent dans les deux est ambigu) ; élision (`l'`, `d'`, `qu'`…) → FR ; contraction (`'s`, `n't`, `'ll`…) → EN ; diacritique français → FR ; suffixe sur ≥ 5 lettres (`-ing`, `-ness`, `-ould`, `-ght` → EN ; `-aient`, `-eaux`, `-euse`, `-eux` → FR) ; mot composé : accord des parties.

Limites connues :
- beaucoup de mots **inconnus** (mots rares, noms propres, mots français sans accent absents du lexique) : les parts sont calculées sur les seuls mots classés, d'où le seuil `min_words` ; les segments courts sont peu fiables ;
- les **anglicismes** (`meeting`, `deadline`, `week-end`) sont classés EN, ce qui est cohérent avec l'annotation par mot mais pas avec la langue matrice de la phrase ;
- les **verbes francisés** (`pusher`, `merger`) sont inconnus ; les **noms propres** peuvent être mal classés ;
- les emprunts accentués (`café`, `naïve`) sont classés FR ;
- la détection de dérive compare la même heuristique des deux côtés, ce qui atténue ces biais sans les supprimer : un moteur qui *translittère* (« fiture ») n'est pas vu comme une dérive mais comme des substitutions.

À remplacer par une LID mot à mot réelle (ou par les étiquettes de langue des moteurs bilingues) dès qu'elle est disponible ; les seuils par défaut (`dominance 0,6`, `min_excess 0,3`, `min_words 3`) sont à recaler sur le corpus réel (partie `dev`).

## Limites connues des métriques

- Pas de normalisation des nombres (« trois » ≠ « 3 ») ni des variantes orthographiques : la convention de transcription du corpus (voir `fixtures/README.md`) doit être suivie, et les écarts d'ITN des moteurs signalés dans les comptes rendus.
- DER sans UEM (toute la durée couverte par les tours est évaluée) et sans recouvrement multi-hypothèse particulier ; complexité quadratique suffisante pour des réunions d'une heure.
- Les WER partiels utilisent le meilleur préfixe (égalités résolues vers le préfixe le plus long), légèrement indulgent.

## Jeux publics à intégrer plus tard

| Jeu | Contenu | Licence | Statut |
|---|---|---|---|
| ServiceNow `asr_codeswitched` (sous-ensemble FR-EN) | ≈ 298 enregistrements FR-EN code-switchés (cf. billet Hugging Face de ServiceNow, doc 06 §5) | **À vérifier** (fiche du jeu sur Hugging Face) avant tout téléchargement ; usage interne de mesure uniquement, pas de redistribution | À convertir au format `reference.schema.json` (langue par mot à annoter ou dériver) |
| CS-FLEURS, paire fr-en (arXiv 2509.14161) | Phrases code-switchées dérivées de FLEURS | **À vérifier** (FLEURS est publié sous CC-BY-4.0 ; confirmer la licence propre de CS-FLEURS et des voix synthétiques éventuelles) | Idem |
| CoSE-E | Benchmark de code-switching cité par doc 06 | **À vérifier** | Optionnel |

Toute intégration passe par le registre des licences (Agent Docs) et par une entrée `source.kind = "public_dataset"` du manifeste (`fixtures/schema/manifest.schema.json`). Les audios téléchargés restent hors dépôt.

## Développement

```bash
python -m pytest scripts/bench -q          # depuis la racine (conftest.py + pyproject.toml gèrent les imports)
ruff check scripts/bench && ruff format --check scripts/bench   # si ruff est disponible
mypy --strict scripts/bench/tabench                            # si mypy est disponible
```

Les tests reposent sur de petits exemples calculés à la main (« on doit push la feature avant la deadline », sa traduction parasite en anglais, « rendez-vous lundi non pardon mardi »…) et sur les fixtures texte de `fixtures/examples/`. Si `jsonschema` est installé, les fixtures sont aussi validées contre les schémas (test ignoré sinon).

Arborescence :

```
scripts/bench/
  pyproject.toml   conftest.py   README.md
  tabench/
    normalize.py   # normalisation FR/EN
    align.py       # Levenshtein, WER, MER, meilleur préfixe
    wer.py         # WER corpus
    langid.py      # heuristique de langue par mot
    codeswitch.py  # WER par langue, bascules, dérive
    live.py        # TTFT, finalisation, erasure, WER partiels
    cleaning.py    # fausses suppressions, auto-corrections
    der.py         # RTTM, hongrois, DER
    report.py      # enveloppes, résumés, rapport Markdown
    io.py          # chargement JSONL/TXT, appariement par id
    cli.py         # python -m tabench …
  tests/
```
