"""Tests of the cleaning metrics (hand-computed)."""

from __future__ import annotations

from pathlib import Path

import pytest

from tabench.cleaning import (
    CleaningItem,
    DeleteSpan,
    build_items,
    evaluate_cleaning,
    load_predictions,
    parse_edits,
    run_containing,
)
from tabench.io import FormatError, load_utterances

# "rendez-vous lundi non pardon mardi" -> delete "lundi non pardon" = [1, 4).
RDV_EXPECTED = [DeleteSpan(1, 4, "self_repair")]


def rdv(predicted: list[DeleteSpan]) -> dict:
    return evaluate_cleaning([CleaningItem("sr", 5, RDV_EXPECTED, predicted)])["summary"]


def test_rendez_vous_exact() -> None:
    s = rdv([DeleteSpan(1, 4, "self_repair")])
    assert s["false_deletion_rate"] == 0.0
    assert s["self_correction_exact"] == 1.0
    assert s["word_precision"] == 1.0 and s["word_recall"] == 1.0


def test_rendez_vous_under_deletion() -> None:
    # Only "non pardon" deleted -> "rendez-vous lundi mardi": not applied.
    s = rdv([DeleteSpan(2, 4, "self_repair")])
    assert s["self_correction_covered"] == 0.0
    assert s["self_correction_exact"] == 0.0
    assert s["word_recall"] == pytest.approx(2 / 3)
    assert s["false_deletion_rate"] == 0.0


def test_rendez_vous_over_deletion() -> None:
    # "lundi non pardon mardi" deleted: covered but not exact, 1 false deletion / 5 words.
    s = rdv([DeleteSpan(1, 5, "self_repair")])
    assert s["self_correction_covered"] == 1.0
    assert s["self_correction_exact"] == 0.0
    assert s["n_false_deletions"] == 1
    assert s["false_deletion_rate"] == pytest.approx(1 / 5)


def test_split_prediction_is_still_exact() -> None:
    s = rdv([DeleteSpan(1, 2, "self_repair"), DeleteSpan(2, 4, "self_repair")])
    assert s["self_correction_exact"] == 1.0


def test_run_containing() -> None:
    assert run_containing({1, 2, 3, 7}, 2) == (1, 4)
    assert run_containing({1, 2, 3, 7}, 7) == (7, 8)
    assert run_containing({1}, 0) is None


def test_parse_edits_formats() -> None:
    spans, n_replace = parse_edits(
        [
            {"op": "delete", "span": {"start": 2, "end": 5}, "reason": "self_repair"},
            {"op": "delete", "span": [0, 1], "reason": "filler"},
            {"op": "replace", "span": {"start": 6, "end": 7}, "reason": "glossary", "with": ["x"]},
        ],
        8,
        "t",
    )
    assert spans == [DeleteSpan(2, 5, "self_repair"), DeleteSpan(0, 1, "filler")]
    assert n_replace == 1
    for bad in (
        {"op": "delete", "span": {"start": 3, "end": 3}, "reason": "filler"},
        {"op": "delete", "span": {"start": 0, "end": 9}, "reason": "filler"},
        {"op": "rewrite", "span": [0, 1], "reason": "filler"},
        {"op": "delete", "span": [0, 1], "reason": "translation"},
    ):
        with pytest.raises(FormatError):
            parse_edits([bad], 8, "t")


def test_corpus_from_fixture(examples_dir: Path) -> None:
    refs = load_utterances(examples_dir / "cleaning_demo.ref.jsonl")
    preds = load_predictions(examples_dir / "cleaning_demo.pred.jsonl")
    items, missing, extra = build_items(refs, preds)
    assert missing == ["sr_0005"] and extra == []
    res = evaluate_cleaning(items)
    s = res["summary"]
    # Words: 5 + 9 + 5 + 4 + 8 + 6 = 37.
    assert s["n_words"] == 37
    # E: {1,2,3} {4,5,6} {} {} {2,3,4,5} {0} = 11 ; P: {1,2,3} {4,5,6,7} {1,2} {} {} {0} = 10.
    assert (s["n_expected_deleted"], s["n_predicted_deleted"]) == (11, 10)
    # False: "onze" (sr_0002) + "ne veux" (sr_0003 counter-example).
    assert s["n_false_deletions"] == 3
    assert s["false_deletion_rate"] == pytest.approx(3 / 37)
    assert s["word_precision"] == pytest.approx(7 / 10)
    assert s["word_recall"] == pytest.approx(7 / 11)
    # Self-corrections: sr_0001 exact, sr_0002 covered only, sr_0005 missed.
    assert s["n_self_corrections"] == 3
    assert s["self_correction_covered"] == pytest.approx(2 / 3)
    assert s["self_correction_exact"] == pytest.approx(1 / 3)
    assert s["false_trigger_utterances"] == 1
    assert (s["counter_examples"], s["counter_example_false_triggers"]) == (2, 1)
    assert res["per_reason"]["filler"] == {"n": 1, "covered": 1, "exact": 1}
