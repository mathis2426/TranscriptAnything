"""Cleaning-pass metrics (self-corrections, false deletions).

Edits follow the ``ta-core`` contract (``crates/ta-core/src/edit.rs``):
``{"op": "delete", "span": {"start": 2, "end": 5}, "reason": "self_repair"}``,
spans being half-open word ranges ``[start, end)`` over the verbatim words
(the ``words`` of the reference, *not* normalised). The shorthand
``"span": [2, 5]`` of doc 06 is accepted too. ``replace`` edits are not
deletions: they are counted (``n_replace``) but ignored by these metrics.

Inputs: the reference (expected ``edits`` per utterance, optional
``counter_example: true``) and the predictions (``{"id", "edits"}`` per
line). For each utterance, ``E`` is the set of word indices deleted by the
expected edits and ``P`` by the predicted ones.

Definitions (sums over the corpus; ``W`` = number of verbatim words):

- **False deletion rate** = ``|P \\ E| / W`` (target < 1 %).
- **Word precision** = ``|P ∩ E| / |P|``; **word recall** = ``|P ∩ E| / |E|``
  (``None`` when the denominator is 0).
- **Self-corrections**: the expected delete edits whose reason is in
  ``reasons`` (default ``self_repair`` and ``voice_command``). One is
  *covered* if all its words are in ``P``, and *exact* if moreover the
  maximal run of consecutive indices of ``P`` containing it equals the run of
  ``E`` containing it (no over- or under-deletion around it).
  ``self_correction_exact`` = exact / expected (target > 85 %);
  ``self_correction_covered`` = covered / expected.
- **False-trigger utterances**: utterances without any expected deletion
  where something was deleted; reported separately for the utterances
  flagged ``counter_example`` (``je ne veux pas``, ``I actually enjoyed it``).
"""

from __future__ import annotations

from collections.abc import Iterable, Sequence
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from tabench.io import FormatError, Utterance, iter_jsonl

DEFAULT_REASONS: frozenset[str] = frozenset({"self_repair", "voice_command"})
VALID_REASONS = frozenset(
    {"self_repair", "filler", "repetition", "voice_command", "glossary", "other"}
)


@dataclass(frozen=True)
class DeleteSpan:
    """A delete edit over ``[start, end)``."""

    start: int
    end: int
    reason: str

    @property
    def indices(self) -> range:
        """Word indices covered by the span."""
        return range(self.start, self.end)


@dataclass
class CleaningItem:
    """Expected vs predicted edits for one utterance."""

    id: str
    n_words: int
    expected: list[DeleteSpan]
    predicted: list[DeleteSpan]
    counter_example: bool = False
    n_replace: int = 0


def parse_edits(edits: Sequence[Any], n_words: int, where: str) -> tuple[list[DeleteSpan], int]:
    """Parses ``ta-core`` edits; returns the delete spans and the number of replaces.

    Raises:
        FormatError: unknown op, malformed or out-of-range span.
    """
    spans: list[DeleteSpan] = []
    n_replace = 0
    for k, e in enumerate(edits):
        if not isinstance(e, dict):
            raise FormatError(f"{where}: edit {k} must be an object")
        op = e.get("op")
        span = e.get("span")
        if isinstance(span, dict):
            start, end = span.get("start"), span.get("end")
        elif isinstance(span, list) and len(span) == 2:
            start, end = span
        else:
            raise FormatError(f"{where}: edit {k} has an invalid span {span!r}")
        if not (isinstance(start, int) and isinstance(end, int) and 0 <= start < end <= n_words):
            raise FormatError(
                f"{where}: edit {k} span {start}..{end} out of range ({n_words} words)"
            )
        reason = e.get("reason", "other")
        if reason not in VALID_REASONS:
            raise FormatError(f"{where}: edit {k} has an unknown reason {reason!r}")
        if op == "delete":
            spans.append(DeleteSpan(start, end, reason))
        elif op == "replace":
            n_replace += 1
        else:
            raise FormatError(f"{where}: edit {k} has an unknown op {op!r}")
    return spans, n_replace


def deleted_indices(spans: Iterable[DeleteSpan]) -> set[int]:
    """Union of the word indices deleted by ``spans``."""
    return {i for s in spans for i in s.indices}


def run_containing(indices: set[int], i: int) -> tuple[int, int] | None:
    """Maximal run ``[start, end)`` of consecutive indices containing ``i``."""
    if i not in indices:
        return None
    start = i
    while start - 1 in indices:
        start -= 1
    end = i + 1
    while end in indices:
        end += 1
    return start, end


def _ratio(num: int, den: int) -> float | None:
    return num / den if den else None


def evaluate_cleaning(
    items: Sequence[CleaningItem], *, reasons: frozenset[str] = DEFAULT_REASONS
) -> dict[str, Any]:
    """Corpus cleaning metrics (see the module docstring)."""
    n_words = n_e = n_p = n_tp = n_false = 0
    n_sc = n_covered = n_exact = 0
    false_triggers = ce_total = ce_triggers = n_replace = 0
    per_reason: dict[str, dict[str, int]] = {}
    rows: list[dict[str, Any]] = []
    for it in items:
        e_set = deleted_indices(it.expected)
        p_set = deleted_indices(it.predicted)
        tp = len(e_set & p_set)
        false = sorted(p_set - e_set)
        missed = sorted(e_set - p_set)
        n_words += it.n_words
        n_e += len(e_set)
        n_p += len(p_set)
        n_tp += tp
        n_false += len(false)
        n_replace += it.n_replace
        triggered = not e_set and bool(p_set)
        false_triggers += 1 if triggered else 0
        if it.counter_example:
            ce_total += 1
            ce_triggers += 1 if p_set else 0
        corrections: list[dict[str, Any]] = []
        for span in it.expected:
            stats = per_reason.setdefault(span.reason, {"n": 0, "covered": 0, "exact": 0})
            covered = all(i in p_set for i in span.indices)
            exact = covered and run_containing(p_set, span.start) == run_containing(
                e_set, span.start
            )
            stats["n"] += 1
            stats["covered"] += int(covered)
            stats["exact"] += int(exact)
            if span.reason in reasons:
                n_sc += 1
                n_covered += int(covered)
                n_exact += int(exact)
            corrections.append(
                {
                    "span": [span.start, span.end],
                    "reason": span.reason,
                    "covered": covered,
                    "exact": exact,
                }
            )
        rows.append(
            {
                "id": it.id,
                "n_words": it.n_words,
                "false_deletions": false,
                "missed_deletions": missed,
                "false_trigger": triggered,
                "counter_example": it.counter_example,
                "expected": corrections,
            }
        )
    return {
        "summary": {
            "n_utterances": len(items),
            "n_words": n_words,
            "n_expected_deleted": n_e,
            "n_predicted_deleted": n_p,
            "n_false_deletions": n_false,
            "false_deletion_rate": n_false / n_words if n_words else 0.0,
            "word_precision": _ratio(n_tp, n_p),
            "word_recall": _ratio(n_tp, n_e),
            "n_self_corrections": n_sc,
            "self_correction_covered": _ratio(n_covered, n_sc),
            "self_correction_exact": _ratio(n_exact, n_sc),
            "false_trigger_utterances": false_triggers,
            "counter_examples": ce_total,
            "counter_example_false_triggers": ce_triggers,
            "n_replace_ignored": n_replace,
        },
        "params": {"reasons": sorted(reasons)},
        "per_reason": {k: v for k, v in sorted(per_reason.items())},
        "per_utterance": rows,
    }


def load_predictions(path: str | Path) -> dict[str, list[Any]]:
    """Loads predicted edits: JSONL lines ``{"id": ..., "edits": [...]}``."""
    p = Path(path)
    out: dict[str, list[Any]] = {}
    for lineno, obj in iter_jsonl(p):
        uid = obj.get("id")
        edits = obj.get("edits", [])
        if not isinstance(uid, str) or not isinstance(edits, list):
            raise FormatError(f"{p}:{lineno}: expected {{'id': str, 'edits': list}}")
        if uid in out:
            raise FormatError(f"{p}:{lineno}: duplicate id {uid!r}")
        out[uid] = edits
    return out


def build_items(
    refs: dict[str, Utterance], preds: dict[str, list[Any]]
) -> tuple[list[CleaningItem], list[str], list[str]]:
    """Pairs reference utterances with predicted edits by id.

    A reference without prediction counts as "no edit predicted".

    Returns:
        ``(items, missing_ids, extra_ids)``.
    """
    items: list[CleaningItem] = []
    missing: list[str] = []
    for uid, ref in refs.items():
        n = len(ref.raw_words)
        expected, _ = parse_edits(ref.edits, n, f"reference {uid}")
        if uid not in preds:
            missing.append(uid)
        predicted, n_replace = parse_edits(preds.get(uid, []), n, f"prediction {uid}")
        items.append(CleaningItem(uid, n, expected, predicted, ref.counter_example, n_replace))
    extra = [uid for uid in preds if uid not in refs]
    return items, missing, extra
