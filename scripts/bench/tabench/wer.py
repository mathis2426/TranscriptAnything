"""Corpus WER/MER with per-utterance and per-category details."""

from __future__ import annotations

from collections.abc import Sequence
from dataclasses import asdict, dataclass
from typing import Any

from tabench.align import AlignOp, ErrorCounts, align, counts_from_ops
from tabench.io import Token, Utterance


@dataclass(frozen=True)
class NormOptions:
    """Normalisation options shared by all text metrics."""

    keep_case: bool = False
    keep_punct: bool = False
    split_elisions: bool = False

    def tokens(self, utt: Utterance) -> list[Token]:
        """Normalised tokens of ``utt``."""
        return utt.normalised(
            keep_case=self.keep_case,
            keep_punct=self.keep_punct,
            split_elisions=self.split_elisions,
        )

    def to_dict(self) -> dict[str, bool]:
        """JSON-friendly representation."""
        return asdict(self)


def ops_to_pairs(
    ops: Sequence[AlignOp], ref: Sequence[str], hyp: Sequence[str]
) -> list[list[str | None]]:
    """Readable alignment: ``[kind, ref_word, hyp_word]`` triples."""
    return [
        [
            op.kind,
            ref[op.ref_idx] if op.ref_idx is not None else None,
            hyp[op.hyp_idx] if op.hyp_idx is not None else None,
        ]
        for op in ops
    ]


def evaluate_wer(
    pairs: Sequence[tuple[Utterance, Utterance]],
    norm: NormOptions = NormOptions(),
    *,
    details: bool = False,
) -> dict[str, Any]:
    """Computes the corpus WER (micro-average) and per-utterance WERs.

    Args:
        pairs: ``(reference, hypothesis)`` utterances.
        norm: Normalisation options.
        details: Include the word alignment of each utterance.

    Returns:
        ``{"summary": {...}, "per_category": {...}, "per_utterance": [...]}``.
    """
    total = ErrorCounts()
    per_cat: dict[str, ErrorCounts] = {}
    rows: list[dict[str, Any]] = []
    for ref_utt, hyp_utt in pairs:
        ref = [t.text for t in norm.tokens(ref_utt)]
        hyp = [t.text for t in norm.tokens(hyp_utt)]
        ops = align(ref, hyp)
        counts = counts_from_ops(ops)
        total = total + counts
        if ref_utt.category:
            per_cat[ref_utt.category] = per_cat.get(ref_utt.category, ErrorCounts()) + counts
        row: dict[str, Any] = {"id": ref_utt.id, **counts.to_dict()}
        if details:
            row["alignment"] = ops_to_pairs(ops, ref, hyp)
        rows.append(row)
    return {
        "summary": {"n_utterances": len(rows), **total.to_dict()},
        "per_category": {k: v.to_dict() for k, v in sorted(per_cat.items())},
        "per_utterance": rows,
    }
