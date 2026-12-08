"""Tests of the FR/EN text normalisation."""

from __future__ import annotations

import pytest

from tabench.normalize import normalize_text, normalize_word, tokenize


def test_lowercase_and_punctuation() -> None:
    assert normalize_text("On doit push la feature, avant la deadline !") == (
        "on doit push la feature avant la deadline"
    )


def test_keep_case() -> None:
    assert normalize_text("Bonjour Paul.", keep_case=True) == "Bonjour Paul"


def test_typographic_apostrophes_and_elisions() -> None:
    assert tokenize("L’équipe n’est pas là, aujourd’hui") == [
        "l'équipe",
        "n'est",
        "pas",
        "là",
        "aujourd'hui",
    ]
    assert tokenize("I’ll send it") == tokenize("I'll send it") == ["i'll", "send", "it"]


def test_split_elisions() -> None:
    assert tokenize("l'équipe qu'il jusqu'à", split_elisions=True) == [
        "l'",
        "équipe",
        "qu'",
        "il",
        "jusqu'",
        "à",
    ]


def test_hyphens_kept_inside_words_only() -> None:
    assert tokenize("rendez-vous — peut-être -oui-") == ["rendez-vous", "peut-être", "oui"]


def test_non_breaking_spaces() -> None:
    # U+00A0 before "?" and U+202F inside a number (thousands separator).
    assert tokenize("Vraiment ? 1 000 euros") == ["vraiment", "1000", "euros"]
    assert tokenize("deux mots") == ["deux", "mots"]


def test_numbers_left_as_is() -> None:
    assert tokenize("3,5 % à 10:30, soit 1.5") == ["3,5", "%", "à", "10:30", "soit", "1.5"]
    assert tokenize("50%") == ["50", "%"]
    # Numbers are not converted to words: "trois" != "3".
    assert tokenize("trois") != tokenize("3")


def test_keep_punct() -> None:
    assert tokenize("Oui, d’accord.", keep_punct=True) == ["oui,", "d'accord."]


def test_unicode_nfc() -> None:
    decomposed = "décalée"  # "décalée" with combining accents
    assert normalize_text(decomposed) == "décalée"


@pytest.mark.parametrize("word,expected", [(",", ""), ("deadline.", "deadline"), ("«oui»", "oui")])
def test_normalize_word(word: str, expected: str) -> None:
    assert normalize_word(word) == expected
