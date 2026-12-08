"""Tests of the heuristic per-word language guess."""

from __future__ import annotations

import pytest

from tabench.langid import AMBIGUOUS, EN_WORDS, FR_WORDS, guess_lang, lang_counts


@pytest.mark.parametrize(
    "word,lang",
    [
        ("doit", "fr"),
        ("avant", "fr"),
        ("push", "en"),
        ("deadline", "en"),
        ("the", "en"),
        ("décalée", "fr"),  # diacritic
        ("l'équipe", "fr"),  # elision
        ("qu'il", "fr"),
        ("it's", "en"),  # contraction
        ("doesn't", "en"),
        ("postponing", "en"),  # -ing suffix
        ("heureux", "fr"),  # -eux suffix
        ("rendez-vous", "fr"),  # hyphenated, parts agree
        ("week-end", "en"),  # anglicism: classified en (documented limit)
        ("on", None),  # ambiguous FR/EN
        ("plus", None),
        ("42", None),
        ("pusher", None),  # francised verb: unknown (documented limit)
        ("Paris", None),  # proper noun: unknown
    ],
)
def test_guess_lang(word: str, lang: str | None) -> None:
    assert guess_lang(word) == lang


def test_lexicons_are_disjoint() -> None:
    assert not FR_WORDS & EN_WORDS
    assert not (FR_WORDS | EN_WORDS) & AMBIGUOUS


def test_code_switched_sentence() -> None:
    langs = [guess_lang(w) for w in "on doit push la feature avant la deadline".split()]
    assert langs == [None, "fr", "en", "fr", "en", "fr", "fr", "en"]
    assert lang_counts(langs) == {"fr": 4, "en": 3, "none": 1}
