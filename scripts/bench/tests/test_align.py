"""Tests of the Levenshtein alignment, WER and MER (hand-computed)."""

from __future__ import annotations

import pytest

from tabench.align import (
    AlignOp,
    ErrorCounts,
    align,
    best_prefix_distance,
    edit_distance,
    ref_neighbours,
    word_errors,
)


def test_identical() -> None:
    c = word_errors("on doit push".split(), "on doit push".split())
    assert (c.hits, c.subs, c.dels, c.ins) == (3, 0, 0, 0)
    assert c.wer == 0.0 and c.mer == 0.0


def test_substitution_deletion_insertion() -> None:
    # ref: a b c d ; hyp: a x c d e  -> 1 S (b->x), 1 I (e)
    c = word_errors("a b c d".split(), "a x c d e".split())
    assert (c.hits, c.subs, c.dels, c.ins) == (3, 1, 0, 1)
    assert c.wer == pytest.approx(2 / 4)
    assert c.mer == pytest.approx(2 / 5)


def test_translation_is_substitutions() -> None:
    ref = "on doit push la feature avant la deadline".split()
    hyp = "we must push the feature before the deadline".split()
    c = word_errors(ref, hyp)
    # on->we, doit->must, la->the, avant->before, la->the
    assert (c.hits, c.subs, c.dels, c.ins) == (3, 5, 0, 0)
    assert c.wer == pytest.approx(5 / 8)


def test_deletions_and_wer_above_one() -> None:
    c = word_errors(["a"], "x y z".split())
    assert (c.subs, c.ins) == (1, 2)
    assert c.wer == pytest.approx(3.0)
    assert c.mer == pytest.approx(1.0)
    c = word_errors("a b c".split(), [])
    assert (c.dels, c.wer) == (3, 1.0)


def test_empty_reference_convention() -> None:
    assert word_errors([], []).wer == 0.0
    assert word_errors([], ["x"]).wer == 1.0


def test_alignment_ops_are_ordered() -> None:
    ops = align("a b c".split(), "a c d".split())
    kinds = "".join(op.kind for op in ops)
    assert edit_distance("a b c".split(), "a c d".split()) == 2
    # Two optimal paths (C S S and C D C I): the diagonal is preferred.
    assert kinds == "CSS"
    assert [op.ref_idx for op in ops if op.ref_idx is not None] == [0, 1, 2]
    assert [op.hyp_idx for op in ops if op.hyp_idx is not None] == [0, 1, 2]


def test_counts_are_summable() -> None:
    total = ErrorCounts(3, 1, 0, 1) + ErrorCounts(2, 0, 1, 0)
    assert total.to_dict()["n_ref"] == 7
    assert total.wer == pytest.approx(3 / 7)


def test_best_prefix_distance() -> None:
    final = "on doit push la feature avant la deadline".split()
    assert best_prefix_distance(final, ["on"]) == (0, 1)
    # "pousser" vs "push": tie between k=2 (insertion) and k=3 (substitution).
    assert best_prefix_distance(final, "on doit pousser".split()) == (1, 3)
    assert best_prefix_distance(final, "on doit push la fiture".split()) == (1, 5)
    # An empty partial matches the empty prefix.
    assert best_prefix_distance(final, []) == (0, 0)


def test_ref_neighbours_of_insertions() -> None:
    ops = [AlignOp("I", None, 0), AlignOp("C", 0, 1), AlignOp("I", None, 2), AlignOp("C", 1, 3)]
    assert ref_neighbours(ops) == [(None, 0), (0, 0), (0, 1), (1, 1)]
