"""Tests of the simplified DER and of the Hungarian algorithm."""

from __future__ import annotations

import itertools
import random
from pathlib import Path

import pytest

from tabench.der import Turn, evaluate_der, hungarian, load_rttm, parse_rttm, score_file


def turns(file: str, *spec: tuple[float, float, str]) -> list[Turn]:
    return [Turn(file, a, b, s) for a, b, s in spec]


REF1 = turns("f", (0, 10, "A"), (10, 20, "B"))
HYP1 = turns("f", (0, 12, "s1"), (12, 20, "s2"))


def test_confusion_only() -> None:
    r = score_file(REF1, HYP1)
    assert r["mapping"] == {"s1": "A", "s2": "B"}
    assert r["confusion"] == pytest.approx(2.0)  # [10, 12]: B said, s1 (= A) hypothesised
    assert r["missed"] == 0 and r["false_alarm"] == 0
    assert r["der"] == pytest.approx(2 / 20)


def test_collar() -> None:
    # Reference boundaries 0, 10, 20 -> 0.25 + 0.5 + 0.25 s unscored.
    r = score_file(REF1, HYP1, collar=0.25)
    assert r["scored_speech"] == pytest.approx(19.0)
    assert r["der"] == pytest.approx(1.75 / 19)


def test_label_permutation_is_free() -> None:
    hyp = turns("f", (0, 10, "zz"), (10, 20, "aa"))
    assert score_file(REF1, hyp)["der"] == 0.0


def test_missed_false_alarm_and_overlap() -> None:
    ref = turns("g", (0, 5, "A"), (3, 8, "B"))
    hyp = turns("g", (0, 6, "x"), (6, 9, "y"))
    r = score_file(ref, hyp)
    # Intervals: [0,3] A/x, [3,5] AB/x, [5,6] B/x, [6,8] B/y, [8,9] -/y.
    assert r["mapping"] == {"x": "A", "y": "B"}
    assert r["scored_speech"] == pytest.approx(10.0)
    assert r["missed"] == pytest.approx(2.0)
    assert r["false_alarm"] == pytest.approx(1.0)
    assert r["confusion"] == pytest.approx(1.0)
    assert r["der"] == pytest.approx(0.4)
    # Without [3,5]: scored 3 + 1 + 2 = 6 s; errors: 1 s FA + 1 s confusion.
    r = score_file(ref, hyp, ignore_overlap=True)
    assert r["scored_speech"] == pytest.approx(6.0)
    assert r["der"] == pytest.approx(2 / 6)


def test_more_hyp_speakers_than_ref() -> None:
    ref = turns("h", (0, 10, "A"))
    hyp = turns("h", (0, 6, "x"), (6, 10, "y"))
    r = score_file(ref, hyp)
    assert r["mapping"] == {"x": "A"}
    assert r["confusion"] == pytest.approx(4.0)


def test_missing_hypothesis_file() -> None:
    res = evaluate_der(REF1, [])
    assert res["summary"]["der"] == 1.0
    assert res["missing_files"] == ["f"]


def test_parse_rttm() -> None:
    lines = [
        "# comment",
        "SPKR-INFO f 1 <NA> <NA> <NA> unknown A <NA> <NA>",
        "SPEAKER f 1 1.50 2.25 <NA> <NA> A <NA> <NA>",
        "SPEAKER f 1 4.00 0.00 <NA> <NA> B <NA> <NA>",
    ]
    assert parse_rttm(lines) == [Turn("f", 1.5, 3.75, "A")]


def test_hungarian_matches_brute_force() -> None:
    rng = random.Random(7)
    for n, m in [(1, 1), (2, 3), (3, 3), (3, 5), (4, 4)]:
        for _ in range(20):
            cost = [[rng.randint(0, 20) for _ in range(m)] for _ in range(n)]
            cols = hungarian(cost)
            assert len(set(cols)) == n
            got = sum(cost[i][j] for i, j in enumerate(cols))
            best = min(
                sum(cost[i][p[i]] for i in range(n)) for p in itertools.permutations(range(m), n)
            )
            assert got == best
    with pytest.raises(ValueError):
        hungarian([[1], [2]])


def test_corpus_from_fixture(examples_dir: Path) -> None:
    ref = load_rttm(examples_dir / "der_demo.ref.rttm")
    hyp = load_rttm(examples_dir / "der_demo.hyp.rttm")
    s = evaluate_der(ref, hyp)["summary"]
    # mtg_0001: 2 s confusion / 20 s ; mtg_0002: 4 s errors / 10 s.
    assert s["n_files"] == 2
    assert s["scored_speech_s"] == pytest.approx(30.0)
    assert s["der"] == pytest.approx(6 / 30)
    assert s["confusion_rate"] == pytest.approx(3 / 30)
