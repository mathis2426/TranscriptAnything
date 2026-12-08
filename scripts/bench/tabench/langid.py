"""Heuristic per-word language guess (FR / EN / unknown).

This is a stop-gap *indicator* used to spot drift (an engine silently
translating French into English, or the reverse) when the engine does not
report a language per word. It is deliberately simple, deterministic and
offline. Rules, in order:

1. Tokens without letters (numbers, symbols) → unknown.
2. Explicitly ambiguous words (``on``, ``a``, ``plus``, ``client``,
   ``comment``, ``me``…) → unknown.
3. Embedded lexicons of frequent words: French-only → ``fr``, English-only
   → ``en`` (a word present in both lists is treated as ambiguous).
4. French elision prefix (``l'``, ``d'``, ``qu'``…) → ``fr``.
5. English contraction (``'s``, ``n't``, ``'re``, ``'ve``, ``'ll``, ``'m``,
   ``'d``) → ``en``.
6. French diacritic (``é è ê à ç ù œ``…) → ``fr``.
7. Suffix of a word of at least 5 letters: ``-ing``, ``-ness``, ``-ould``,
   ``-ght`` → ``en``; ``-aient``, ``-eaux``, ``-euse``, ``-eux`` → ``fr``.
8. Hyphenated word: the parts are classified; if all known parts agree,
   that language, else unknown.
9. Otherwise → unknown.

Known limits (it is an indicator, not a LID model):

- Unknown words are frequent (rare words, names, French words without
  accents absent from the lexicon); shares are computed on classified words
  only, so short segments are unreliable (see ``min_words`` in
  :mod:`tabench.codeswitch`).
- Anglicisms used in French (``meeting``, ``deadline``, ``week-end``) are
  classified ``en``, which is consistent with the per-word reference
  annotation but not with the speaker's matrix language.
- Francised verbs (``pusher``, ``merger``) are unknown.
- Proper nouns are unknown or misclassified (``Paris`` unknown, ``Will``
  possibly ``en``).
- Accented English loanwords (``café``, ``naïve``) are classified ``fr``.

Replace it with a real word-level LID (or the engine's own language tags) as
soon as one is available: hypothesis words carrying a ``lang`` field always
take precedence over this heuristic.
"""

from __future__ import annotations

from collections.abc import Iterable

from tabench.normalize import FR_ELISIONS, normalize_word

FR = "fr"
EN = "en"

_FR_LEXICON = frozenset(
    """
    le la les un une des du de au aux et ou mais donc ni je tu il elle nous vous ils elles
    te se moi toi lui leur leurs eux ce cet cette ces mon ma mes ta tes sa ses notre nos
    votre vos qui que quoi dont quand pourquoi combien est sont suis es sommes êtes était
    étaient été être avoir ai as avons avez ont avait avaient faire fait fais font faisait dit
    dire dis va vais vas allons allez vont aller peut peux pouvons pouvez peuvent pouvoir doit
    dois devons devez doivent devoir veux veut voulons voulez veulent vouloir faut sais sait
    savoir voir vois voit vu mettre mis prendre prend prends pris venir viens vient donner donne
    pas ne très trop bien mal aussi encore déjà toujours jamais rien tout tous toute toutes
    autre autres même avec sans pour par sur sous dans entre chez vers avant après pendant
    depuis contre selon oui non si alors puis ensuite enfin bon ben euh hein voilà ici là
    maintenant aujourd'hui hier demain soir matin semaine mois année jour jours lundi mardi
    mercredi jeudi vendredi samedi dimanche heure heures temps fois chose choses gens travail
    réunion équipe projet peu beaucoup assez petit petite grand grande nouveau nouvelle premier
    première dernier dernière deux trois quatre cinq six sept huit neuf dix onze douze vingt
    trente cent mille parce comme ça cela ceci celui celle ceux quelque quelques chaque
    plusieurs pardon merci attends attendez efface plutôt envoyer envoie envoies finir finis
    finit terminer demander demande besoin aide dois rendez vous nous leur voici avoir
    pense penses croire crois parler parle dernier rendre rends mettre mets regarde regarder
    sinon peut-être vraiment juste surtout bientôt tard tôt quoi faites disons dites
    """.split()
)

_EN_LEXICON = frozenset(
    """
    the an and or but so if then than that this these those there their they them he she it
    its we you your our my him her his i is are was were be been being am have has had do
    does did done will would can could should shall may might must not no yes to of in at by
    for with from up down out over under into about after before again just only also very
    really too more most much many some any all every each other another such own same few
    what which who whom whose when where why how here now today tomorrow yesterday week month
    year time day days meeting call deadline feature push pull merge branch commit release
    deploy build fix bug issue customer email send sent get got make made take took go going
    gone come came know knew think thought say said see saw want need like look use work
    working let lets okay ok actually mean wait scratch never mind sorry thanks thank please
    because though although while still yet already always something nothing everything
    anything someone people thing things way well good great right new old first last next
    big small long little sure maybe probably should team review ship roadmap backlog sprint
    workflow done ready later soon enjoyed enjoy love hate why yeah hello hi bye guys
    """.split()
)

#: Words frequent in both languages (or homographs): never classified.
AMBIGUOUS = frozenset(
    """
    on a an as plus me client clients point points question questions rapport rapports comment
    date dates message messages important son met car or page pages table tables minute
    minutes type types test tests simple simples fin pain chat coin four sale tape bras main
    mail ton sort sorts six cent grand premier aide encore long
    """.split()
)

FR_WORDS = (_FR_LEXICON - _EN_LEXICON) - AMBIGUOUS
EN_WORDS = (_EN_LEXICON - _FR_LEXICON) - AMBIGUOUS

_FR_DIACRITICS = frozenset("éèêëàâäîïôöùûüçœæÿ")
_EN_CONTRACTIONS = ("'s", "n't", "'re", "'ve", "'ll", "'m", "'d")
_EN_SUFFIXES = ("ing", "ness", "ould", "ght")
_FR_SUFFIXES = ("aient", "eaux", "euse", "eux")
_MIN_SUFFIX_LEN = 5


def guess_lang(word: str) -> str | None:
    """Guesses the language of one word.

    Args:
        word: A raw or normalised word.

    Returns:
        ``"fr"``, ``"en"`` or ``None`` (unknown/ambiguous).
    """
    w = normalize_word(word)
    if not w or " " in w:
        parts = w.split()
        return _agree(guess_lang(p) for p in parts) if len(parts) > 1 else None
    if not any(c.isalpha() for c in w):
        return None
    if w in AMBIGUOUS:
        return None
    if w in FR_WORDS:
        return FR
    if w in EN_WORDS:
        return EN
    for prefix in FR_ELISIONS:
        if w.startswith(prefix) and len(w) > len(prefix):
            return FR
    if w.endswith(_EN_CONTRACTIONS):
        return EN
    if any(c in _FR_DIACRITICS for c in w):
        return FR
    if "-" in w:
        return _agree(guess_lang(p) for p in w.split("-") if p)
    if len(w) >= _MIN_SUFFIX_LEN:
        if w.endswith(_EN_SUFFIXES):
            return EN
        if w.endswith(_FR_SUFFIXES):
            return FR
    return None


def _agree(langs: Iterable[str | None]) -> str | None:
    known = {lang for lang in langs if lang is not None}
    return known.pop() if len(known) == 1 else None


def lang_counts(langs: Iterable[str | None]) -> dict[str, int]:
    """Counts ``fr``, ``en`` and unknown (``none``) labels."""
    counts = {FR: 0, EN: 0, "none": 0}
    for lang in langs:
        if lang == FR:
            counts[FR] += 1
        elif lang == EN:
            counts[EN] += 1
        else:
            counts["none"] += 1
    return counts
