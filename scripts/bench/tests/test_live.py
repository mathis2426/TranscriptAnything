"""Tests of the live / streaming metrics (hand-computed)."""

from __future__ import annotations

from pathlib import Path

import pytest

from tabench.io import FormatError
from tabench.live import (
    LiveUtterance,
    Partial,
    evaluate_live,
    load_partials,
    parse_partials,
    percentile,
    utterance_metrics,
)


def feature_utt() -> LiveUtterance:
    """Partials of "on doit push la feature avant la deadline".

    Speech from 0 to 2000 ms; final at 2600 ms.
    """
    return LiveUtterance(
        "lv_0001",
        [
            Partial(400, ["on"], 0),
            Partial(800, ["on", "doit", "pousser"], 1),
            Partial(1200, ["on", "doit", "push", "la"], 2),  # erases "pousser"
            Partial(1600, ["on", "doit", "push", "la", "fiture"], 4),
            Partial(
                2600,
                ["On", "doit", "push", "la", "feature", "avant", "la", "deadline."],
                8,
                final=True,
            ),  # erases "fiture"
        ],
        speech_start_ms=0,
        speech_end_ms=2000,
    )


def test_feature_utterance() -> None:
    m = utterance_metrics(feature_utt())
    assert m["ttft_ms"] == 400
    assert m["finalization_ms"] == 600
    assert m["erased_words"] == 2
    assert m["erasure"] == pytest.approx(2 / 8)
    assert m["revision_events"] == 2
    assert m["stable_violations"] == 0
    # Prefix WER vs final: d = 0+1+0+1, k = 1+3+4+5.
    assert m["partial_dist_vs_final"] == 2
    assert m["partial_len_vs_final"] == 13
    assert m["partial_wer_vs_final"] == pytest.approx(2 / 13)


def test_rendez_vous_stable_violation() -> None:
    utt = LiveUtterance(
        "lv_0002",
        [
            Partial(3500, ["rendez-vous"], 0),
            Partial(3900, ["rendez-vous", "lundi"], 1),
            Partial(4300, ["rendez-vous", "lundi", "non"], 2),
            # "lundi" was announced stable but is rewritten: 1 violation.
            Partial(4700, ["rendez-vous", "mardi"], 1),
            Partial(5200, ["Rendez-vous", "lundi,", "non", "pardon,", "mardi."], 5, final=True),
        ],
        speech_start_ms=3000,
        speech_end_ms=4500,
    )
    ref = "rendez-vous lundi non pardon mardi".split()
    m = utterance_metrics(utt, reference=ref)
    assert m["ttft_ms"] == 500
    assert m["finalization_ms"] == 700
    assert m["erased_words"] == 3  # "lundi non" then "mardi"
    assert m["erasure"] == pytest.approx(3 / 5)
    assert m["revision_events"] == 2
    assert m["stable_violations"] == 1
    assert m["partial_wer_vs_final"] == pytest.approx(1 / 8)
    assert m["final_wer"] == 0.0


def test_raw_mode_counts_formatting_changes() -> None:
    utt = LiveUtterance(
        "u", [Partial(100, ["bonjour"], 0), Partial(200, ["Bonjour."], 1, final=True)]
    )
    assert utterance_metrics(utt)["erased_words"] == 0
    assert utterance_metrics(utt, raw=True)["erased_words"] == 1


def test_last_partial_is_final_by_default_and_unknown_end() -> None:
    utt = LiveUtterance("u", [Partial(300, [], 0), Partial(700, ["hello"], 1)])
    m = utterance_metrics(utt)
    assert m["ttft_ms"] == 700  # first non-empty partial
    assert m["finalization_ms"] is None


def test_events_after_final_are_ignored() -> None:
    utt = LiveUtterance(
        "u",
        [Partial(100, ["a"], 1), Partial(200, ["a", "b"], 2, final=True), Partial(300, ["z"], 0)],
        speech_end_ms=150,
    )
    m = utterance_metrics(utt)
    assert m["n_events"] == 2 and m["erased_words"] == 0 and m["finalization_ms"] == 50


def test_percentile_nearest_rank() -> None:
    assert percentile([400, 500], 50) == 400
    assert percentile([400, 500], 90) == 500
    assert percentile(list(range(1, 11)), 90) == 9
    assert percentile([], 50) is None


def test_corpus_from_fixture(examples_dir: Path) -> None:
    utts = load_partials(examples_dir / "live_demo.partials.jsonl")
    assert [u.utt for u in utts] == ["lv_0001", "lv_0002"]
    refs = {
        "lv_0001": "on doit push la feature avant la deadline".split(),
        "lv_0002": "rendez-vous lundi non pardon mardi".split(),
    }
    s = evaluate_live(utts, references=refs)["summary"]
    assert s["ttft_ms_mean"] == 450
    assert (s["ttft_ms_p50"], s["ttft_ms_p90"]) == (400, 500)
    assert (s["finalization_ms_p50"], s["finalization_ms_p90"]) == (600, 700)
    assert s["erased_words"] == 5
    assert s["erasure"] == pytest.approx(5 / 13)
    assert s["stable_violations"] == 1
    assert s["partial_wer_vs_final"] == pytest.approx(3 / 21)
    assert s["final_wer"] == 0.0
    assert s["partial_wer_vs_ref"] == pytest.approx(3 / 21)


def test_invalid_partial() -> None:
    with pytest.raises(FormatError):
        parse_partials([("x:1", {"t_ms": 1, "words": ["a"], "stable_len": 3})])
    with pytest.raises(FormatError):
        parse_partials([("x:1", {"words": ["a"]})])
