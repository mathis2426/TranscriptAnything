"""Word-level Levenshtein alignment, WER and MER.

Definitions (``N`` = number of reference words, ``H`` hits, ``S``
substitutions, ``D`` deletions, ``I`` insertions; ``N = H + S + D``):

- ``WER = (S + D + I) / N``. Convention when ``N == 0``: 0 if ``I == 0``,
  else 1.
- ``MER = (S + D + I) / (H + S + D + I)`` (match error rate, bounded by 1);
  0 when the denominator is 0.

Corpus-level rates are micro-averages: counts are summed over utterances
before dividing (:class:`ErrorCounts` supports ``+``).

The alignment uses unit costs. Among optimal paths, the backtrace prefers a
diagonal move (hit/substitution), then a deletion, then an insertion, which
makes results deterministic.
"""

from __future__ import annotations

from collections.abc import Sequence
from dataclasses import dataclass
from typing import Literal

OpKind = Literal["C", "S", "D", "I"]


@dataclass(frozen=True)
class AlignOp:
    """One alignment step.

    ``kind`` is ``C`` (correct), ``S`` (substitution), ``D`` (deletion: a
    reference word is missing) or ``I`` (insertion: an extra hypothesis word).
    """

    kind: OpKind
    ref_idx: int | None
    hyp_idx: int | None


@dataclass
class ErrorCounts:
    """Hit/substitution/deletion/insertion counts; summable."""

    hits: int = 0
    subs: int = 0
    dels: int = 0
    ins: int = 0

    @property
    def n_ref(self) -> int:
        """Number of reference words (``H + S + D``)."""
        return self.hits + self.subs + self.dels

    @property
    def n_hyp(self) -> int:
        """Number of hypothesis words (``H + S + I``)."""
        return self.hits + self.subs + self.ins

    @property
    def errors(self) -> int:
        """``S + D + I``."""
        return self.subs + self.dels + self.ins

    @property
    def wer(self) -> float:
        """Word error rate, see the module docstring."""
        if self.n_ref == 0:
            return 0.0 if self.ins == 0 else 1.0
        return self.errors / self.n_ref

    @property
    def mer(self) -> float:
        """Match error rate, see the module docstring."""
        denom = self.hits + self.errors
        return self.errors / denom if denom else 0.0

    def add_op(self, kind: OpKind) -> None:
        """Counts one alignment operation."""
        if kind == "C":
            self.hits += 1
        elif kind == "S":
            self.subs += 1
        elif kind == "D":
            self.dels += 1
        else:
            self.ins += 1

    def __add__(self, other: ErrorCounts) -> ErrorCounts:
        return ErrorCounts(
            self.hits + other.hits,
            self.subs + other.subs,
            self.dels + other.dels,
            self.ins + other.ins,
        )

    def to_dict(self) -> dict[str, float | int]:
        """JSON-friendly representation."""
        return {
            "n_ref": self.n_ref,
            "hits": self.hits,
            "subs": self.subs,
            "dels": self.dels,
            "ins": self.ins,
            "errors": self.errors,
            "wer": self.wer,
            "mer": self.mer,
        }


def _distance_matrix(ref: Sequence[str], hyp: Sequence[str]) -> list[list[int]]:
    n, m = len(ref), len(hyp)
    d = [[0] * (m + 1) for _ in range(n + 1)]
    for i in range(n + 1):
        d[i][0] = i
    for j in range(m + 1):
        d[0][j] = j
    for i in range(1, n + 1):
        ri = ref[i - 1]
        row, prev = d[i], d[i - 1]
        for j in range(1, m + 1):
            sub = prev[j - 1] + (0 if ri == hyp[j - 1] else 1)
            row[j] = min(sub, prev[j] + 1, row[j - 1] + 1)
    return d


def align(ref: Sequence[str], hyp: Sequence[str]) -> list[AlignOp]:
    """Aligns two token sequences with a minimal number of edits.

    Returns:
        The operations in reading order.
    """
    d = _distance_matrix(ref, hyp)
    i, j = len(ref), len(hyp)
    ops: list[AlignOp] = []
    while i > 0 or j > 0:
        if i > 0 and j > 0:
            same = ref[i - 1] == hyp[j - 1]
            if d[i][j] == d[i - 1][j - 1] + (0 if same else 1):
                ops.append(AlignOp("C" if same else "S", i - 1, j - 1))
                i, j = i - 1, j - 1
                continue
        if i > 0 and d[i][j] == d[i - 1][j] + 1:
            ops.append(AlignOp("D", i - 1, None))
            i -= 1
        else:
            ops.append(AlignOp("I", None, j - 1))
            j -= 1
    ops.reverse()
    return ops


def counts_from_ops(ops: Sequence[AlignOp]) -> ErrorCounts:
    """Counts the operations of an alignment."""
    counts = ErrorCounts()
    for op in ops:
        counts.add_op(op.kind)
    return counts


def word_errors(ref: Sequence[str], hyp: Sequence[str]) -> ErrorCounts:
    """Aligns ``ref`` and ``hyp`` and returns the error counts."""
    return counts_from_ops(align(ref, hyp))


def edit_distance(ref: Sequence[str], hyp: Sequence[str]) -> int:
    """Word-level Levenshtein distance."""
    return _distance_matrix(ref, hyp)[len(ref)][len(hyp)]


def best_prefix_distance(target: Sequence[str], partial: Sequence[str]) -> tuple[int, int]:
    """Matches ``partial`` against the best prefix of ``target``.

    Used for streaming hypotheses, which only cover the beginning of the
    utterance: words not heard yet must not count as deletions.

    Returns:
        ``(distance, k)`` where ``k`` is the length of the prefix
        ``target[:k]`` minimising ``edit_distance(target[:k], partial)``.
        Ties are broken towards the longest prefix.
    """
    d = _distance_matrix(target, partial)
    m = len(partial)
    best_k, best = 0, d[0][m]
    for k in range(1, len(target) + 1):
        if d[k][m] <= best:
            best_k, best = k, d[k][m]
    return best, best_k


def ref_neighbours(ops: Sequence[AlignOp]) -> list[tuple[int | None, int | None]]:
    """For each operation, the closest reference indices before and after it.

    For ``C``/``S``/``D`` both values are the operation's own ``ref_idx``.
    For an insertion, they are the reference words surrounding it (``None``
    at the edges). Used to attribute insertions to languages or zones.
    """
    out: list[tuple[int | None, int | None]] = [(None, None)] * len(ops)
    prev: int | None = None
    prevs: list[int | None] = []
    for op in ops:
        if op.ref_idx is not None:
            prev = op.ref_idx
        prevs.append(prev)
    nxt: int | None = None
    for k in range(len(ops) - 1, -1, -1):
        op = ops[k]
        if op.ref_idx is not None:
            nxt = op.ref_idx
            out[k] = (op.ref_idx, op.ref_idx)
        else:
            out[k] = (prevs[k], nxt)
    return out
