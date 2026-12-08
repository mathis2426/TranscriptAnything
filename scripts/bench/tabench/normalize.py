"""Text normalisation for FR/EN word error rates.

The same normalisation is applied to references and hypotheses before
alignment so that the WER measures recognition errors, not formatting:

1. Unicode NFC; zero-width characters removed.
2. Typographic apostrophes (``’ ‘ ʼ ′ ´ ` ＇``) become ``'``; Unicode
   hyphens (U+2010, U+2011) become ``-``.
3. Non-breaking and thin spaces become plain spaces, except a non-breaking
   space used as a French thousands separator (``1 000``) which is removed,
   so ``1 000`` and ``1000`` match.
4. Lower case (unless ``keep_case``).
5. Punctuation becomes a word separator (unless ``keep_punct``), except:
   - ``'`` and ``-`` between two letters/digits (``aujourd'hui``,
     ``l'équipe``, ``rendez-vous``, ``it's``);
   - ``.``, ``,`` and ``:`` between two digits (``3,5``, ``10:30``).
   ``%`` and currency signs become their own token (``50%`` → ``50 %``).
6. Numbers are left as they are: ``trois`` and ``3`` do NOT match. Spell
   numbers consistently in the references (see ``fixtures/README.md``).

Optionally, French elisions can be split (``l'équipe`` → ``l' équipe``).
"""

from __future__ import annotations

import re
import unicodedata

_APOSTROPHES = "’‘ʼ′´`＇"
_HYPHENS = "‐‑"
_SPACES = "            　"
_ZERO_WIDTH = "​‌‍⁠﻿"

_TRANSLATION = str.maketrans(
    {
        **{c: "'" for c in _APOSTROPHES},
        **{c: "-" for c in _HYPHENS},
        **{c: " " for c in _SPACES},
        **{c: None for c in _ZERO_WIDTH},
    }
)

# A non-breaking/thin space between a digit and a group of exactly 3 digits
# is a French thousands separator.
_THOUSANDS_SEP = re.compile(r"(?<=\d)[    ](?=\d{3}(?!\d))")

#: Symbols kept as standalone tokens.
STANDALONE_SYMBOLS = frozenset("%€$£¥")

#: French elided prefixes, longest first.
FR_ELISIONS: tuple[str, ...] = (
    "jusqu'",
    "lorsqu'",
    "puisqu'",
    "quoiqu'",
    "qu'",
    "l'",
    "d'",
    "j'",
    "m'",
    "n'",
    "s'",
    "t'",
    "c'",
)


def _is_word_char(ch: str) -> bool:
    return ch.isalnum() or unicodedata.category(ch).startswith("M")


def _split_elision(token: str) -> list[str]:
    for prefix in FR_ELISIONS:
        if token.startswith(prefix) and len(token) > len(prefix):
            return [prefix, *_split_elision(token[len(prefix) :])]
    return [token]


def tokenize(
    text: str,
    *,
    keep_case: bool = False,
    keep_punct: bool = False,
    split_elisions: bool = False,
) -> list[str]:
    """Normalises ``text`` and splits it into word tokens.

    Args:
        text: Raw transcript text.
        keep_case: Keep the original letter case.
        keep_punct: Keep punctuation (only spaces, apostrophes and hyphens are
            normalised); useful to measure a punctuated WER.
        split_elisions: Split French elisions (``l'équipe`` → ``l'``,
            ``équipe``).

    Returns:
        The list of normalised tokens.
    """
    s = unicodedata.normalize("NFC", text)
    s = _THOUSANDS_SEP.sub("", s)
    s = s.translate(_TRANSLATION)
    if not keep_case:
        s = s.lower()
    if keep_punct:
        tokens = s.split()
    else:
        out: list[str] = []
        n = len(s)
        for i, ch in enumerate(s):
            if _is_word_char(ch):
                out.append(ch)
                continue
            if ch.isspace():
                out.append(" ")
                continue
            prev = s[i - 1] if i > 0 else ""
            nxt = s[i + 1] if i + 1 < n else ""
            if ch in "'-" and prev and nxt and _is_word_char(prev) and _is_word_char(nxt):
                out.append(ch)
            elif ch in ".,:" and prev.isdigit() and nxt.isdigit():
                out.append(ch)
            elif ch in STANDALONE_SYMBOLS:
                out.append(f" {ch} ")
            else:
                out.append(" ")
        tokens = "".join(out).split()
    if split_elisions:
        tokens = [part for tok in tokens for part in _split_elision(tok)]
    return tokens


def normalize_text(
    text: str,
    *,
    keep_case: bool = False,
    keep_punct: bool = False,
    split_elisions: bool = False,
) -> str:
    """Returns the normalised text (tokens joined by single spaces).

    See :func:`tokenize` for the arguments.
    """
    return " ".join(
        tokenize(text, keep_case=keep_case, keep_punct=keep_punct, split_elisions=split_elisions)
    )


def normalize_word(word: str, *, keep_case: bool = False) -> str:
    """Normalises a single word for comparisons (punctuation stripped).

    Returns ``""`` for a word made only of punctuation.
    """
    return " ".join(tokenize(word, keep_case=keep_case))
