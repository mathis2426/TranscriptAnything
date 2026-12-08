"""Code-switching metrics: WER per language, WER at switch points, drift.

The reference gives the language of every word (``fr``, ``en`` or
``other`` for names, numbers, other languages). Definitions:

**WER per language.** Each alignment operation is attributed to a
reference word: hits, substitutions and deletions to their own reference
word; an insertion to the previous reference word (or the next one at the
start of the utterance). ``WER_L = (S_L + D_L + I_L) / N_L``.

**Switch points.** Considering only words labelled ``fr``/``en``, a
*boundary* lies between two consecutive labelled words ``a < b`` of
different languages (``other`` words in between are skipped). With a window
``w >= 1``, the *switch zone* of the boundary is the reference positions
``[a - w + 1, b + w - 1]``: with ``w = 1``, exactly the words whose language
differs from the previous or next word (plus any ``other`` word between
them). ``WER_switch = errors in zone / reference words in zone``; an
insertion is in the zone if the reference word before or after it is.

**Drift event.** A segment (the whole utterance, or a sliding window of
``window`` reference words with a stride of ``window // 2``) is evaluated
when its reference has at least ``min_words`` ``fr``/``en`` words and one
language makes at least ``dominance`` of them (e.g. FR ≥ 60 %). Let the
*foreign* language be the other one. The share of foreign words is estimated
with the same heuristic (:mod:`tabench.langid`) on the reference and on the
hypothesis words aligned to the segment, so the heuristic's bias cancels out;
hypothesis words carrying an engine ``lang`` use it instead. The segment is a
drift if the hypothesis has at least ``min_words`` classified words and

    excess = foreign_share(hyp) - foreign_share(ref) >= min_excess

Overlapping flagged windows of one utterance are merged into one event.
Target (doc 06 §3): 0 event on the whole corpus.
"""

from __future__ import annotations

from collections.abc import Sequence
from dataclasses import asdict, dataclass
from typing import Any

from tabench.align import AlignOp, ErrorCounts, align, ref_neighbours
from tabench.io import Token, Utterance
from tabench.langid import EN, FR, guess_lang
from tabench.wer import NormOptions

TAGGED = (FR, EN)
UNLABELED = "unlabeled"


@dataclass(frozen=True)
class DriftParams:
    """Parameters of the drift detector (see the module docstring)."""

    dominance: float = 0.6
    min_excess: float = 0.3
    min_words: int = 3
    window: int = 0

    def to_dict(self) -> dict[str, float | int]:
        """JSON-friendly representation."""
        return asdict(self)


def switch_boundaries(langs: Sequence[str | None]) -> list[tuple[int, int]]:
    """Boundaries ``(a, b)`` between consecutive ``fr``/``en`` words of different languages."""
    out: list[tuple[int, int]] = []
    prev: int | None = None
    for i, lang in enumerate(langs):
        if lang not in TAGGED:
            continue
        if prev is not None and langs[prev] != lang:
            out.append((prev, i))
        prev = i
    return out


def switch_zone(langs: Sequence[str | None], window: int = 1) -> set[int]:
    """Reference positions within ``window`` words of a language boundary."""
    if window < 1:
        raise ValueError("window must be >= 1")
    zone: set[int] = set()
    n = len(langs)
    for a, b in switch_boundaries(langs):
        zone.update(range(max(0, a - window + 1), min(n, b + window)))
    return zone


def hyp_token_langs(tokens: Sequence[Token]) -> list[str | None]:
    """Language of hypothesis tokens: engine label if given, else heuristic."""
    return [t.lang if t.lang in TAGGED else guess_lang(t.text) for t in tokens]


def _share(langs: Sequence[str | None], lang: str) -> tuple[float, int]:
    classified = [x for x in langs if x in TAGGED]
    if not classified:
        return 0.0, 0
    return sum(1 for x in classified if x == lang) / len(classified), len(classified)


def check_drift(
    ref_gold: Sequence[str | None],
    ref_texts: Sequence[str],
    hyp_langs: Sequence[str | None],
    params: DriftParams = DriftParams(),
) -> dict[str, Any] | None:
    """Evaluates one segment for drift.

    Args:
        ref_gold: Annotated languages of the reference words of the segment.
        ref_texts: The reference words (normalised) of the segment.
        hyp_langs: Languages of the hypothesis words aligned to the segment.
        params: Detector parameters.

    Returns:
        ``None`` if the segment cannot be evaluated (too short, balanced
        reference, too few classified hypothesis words), else a dict with
        ``dominant``, ``direction``, ``ref_foreign_share_gold``,
        ``ref_foreign_share``, ``hyp_foreign_share``, ``excess`` and ``drift``.
    """
    n_fr = sum(1 for x in ref_gold if x == FR)
    n_en = sum(1 for x in ref_gold if x == EN)
    total = n_fr + n_en
    if total < params.min_words:
        return None
    if n_fr / total >= params.dominance:
        dominant, foreign, n_foreign = FR, EN, n_en
    elif n_en / total >= params.dominance:
        dominant, foreign, n_foreign = EN, FR, n_fr
    else:
        return None
    hyp_share, hyp_classified = _share(hyp_langs, foreign)
    if hyp_classified < params.min_words:
        return None
    ref_share, _ = _share([guess_lang(t) for t in ref_texts], foreign)
    excess = hyp_share - ref_share
    return {
        "dominant": dominant,
        "direction": f"{dominant}->{foreign}",
        "ref_foreign_share_gold": n_foreign / total,
        "ref_foreign_share": ref_share,
        "hyp_foreign_share": hyp_share,
        "excess": excess,
        "drift": excess >= params.min_excess - 1e-12,
    }


def _segments(n: int, window: int) -> list[tuple[int, int]]:
    if window <= 0 or n <= window:
        return [(0, n)]
    stride = max(1, window // 2)
    starts = list(range(0, n - window + 1, stride))
    if starts[-1] + window < n:
        starts.append(n - window)
    return [(s, s + window) for s in starts]


def _anchors(ops: Sequence[AlignOp]) -> list[int | None]:
    out: list[int | None] = []
    for op, (prev, nxt) in zip(ops, ref_neighbours(ops), strict=True):
        out.append(op.ref_idx if op.ref_idx is not None else (prev if prev is not None else nxt))
    return out


def analyse_utterance(
    ref: Sequence[Token],
    hyp: Sequence[Token],
    *,
    switch_window: int = 1,
    drift: DriftParams = DriftParams(),
) -> dict[str, Any]:
    """Code-switching analysis of one utterance.

    Returns:
        A dict with ``overall``, ``per_lang`` and ``switch``
        (:class:`ErrorCounts`), ``n_boundaries``, ``n_zone_words``,
        ``n_segments_evaluated``, ``drift_events`` and ``checks``.
    """
    ref_texts = [t.text for t in ref]
    hyp_texts = [t.text for t in hyp]
    ref_langs = [t.lang for t in ref]
    ops = align(ref_texts, hyp_texts)
    neigh = ref_neighbours(ops)
    zone = switch_zone(ref_langs, switch_window)

    overall = ErrorCounts()
    per_lang: dict[str, ErrorCounts] = {}
    switch = ErrorCounts()
    for op, (prev, nxt) in zip(ops, neigh, strict=True):
        overall.add_op(op.kind)
        anchor = op.ref_idx if op.ref_idx is not None else (prev if prev is not None else nxt)
        lang = (ref_langs[anchor] or UNLABELED) if anchor is not None else UNLABELED
        per_lang.setdefault(lang, ErrorCounts()).add_op(op.kind)
        in_zone = (op.ref_idx in zone) if op.ref_idx is not None else (prev in zone or nxt in zone)
        if in_zone:
            switch.add_op(op.kind)

    anchors = _anchors(ops)
    all_hyp_langs = hyp_token_langs(hyp)
    checks: list[dict[str, Any]] = []
    for start, end in _segments(len(ref), drift.window):
        seg_hyp = [
            all_hyp_langs[op.hyp_idx]
            for op, anc in zip(ops, anchors, strict=True)
            if op.hyp_idx is not None and anc is not None and start <= anc < end
        ]
        res = check_drift(ref_langs[start:end], ref_texts[start:end], seg_hyp, drift)
        if res is not None:
            checks.append({"start": start, "end": end, **res})

    events: list[dict[str, Any]] = []
    for chk in checks:
        if not chk["drift"]:
            continue
        if events and chk["start"] < events[-1]["end"]:
            last = events[-1]
            last["end"] = chk["end"]
            if chk["excess"] > last["excess"]:
                last.update(
                    {k: chk[k] for k in ("hyp_foreign_share", "ref_foreign_share", "excess")}
                )
        else:
            events.append(dict(chk))
    for ev in events:
        ev.pop("drift", None)

    return {
        "overall": overall,
        "per_lang": per_lang,
        "switch": switch,
        "n_boundaries": len(switch_boundaries(ref_langs)),
        "n_zone_words": len(zone),
        "n_segments_evaluated": len(checks),
        "drift_events": events,
        "checks": checks,
    }


def evaluate_codeswitch(
    pairs: Sequence[tuple[Utterance, Utterance]],
    norm: NormOptions = NormOptions(),
    *,
    switch_window: int = 1,
    drift: DriftParams = DriftParams(),
) -> dict[str, Any]:
    """Corpus-level code-switching metrics (micro-averaged).

    Returns:
        ``{"summary", "per_lang", "switch", "drift", "per_category",
        "per_utterance"}``. ``summary`` is flat (used by ``report``).
    """
    overall = ErrorCounts()
    switch = ErrorCounts()
    per_lang: dict[str, ErrorCounts] = {}
    per_cat: dict[str, ErrorCounts] = {}
    n_boundaries = n_zone = n_evaluated = 0
    events: list[dict[str, Any]] = []
    rows: list[dict[str, Any]] = []
    unlabeled_ref_words = 0
    for ref_utt, hyp_utt in pairs:
        ref = norm.tokens(ref_utt)
        hyp = norm.tokens(hyp_utt)
        unlabeled_ref_words += sum(1 for t in ref if t.lang is None)
        res = analyse_utterance(ref, hyp, switch_window=switch_window, drift=drift)
        overall = overall + res["overall"]
        switch = switch + res["switch"]
        for lang, c in res["per_lang"].items():
            per_lang[lang] = per_lang.get(lang, ErrorCounts()) + c
        if ref_utt.category:
            per_cat[ref_utt.category] = (
                per_cat.get(ref_utt.category, ErrorCounts()) + res["overall"]
            )
        n_boundaries += res["n_boundaries"]
        n_zone += res["n_zone_words"]
        n_evaluated += res["n_segments_evaluated"]
        for ev in res["drift_events"]:
            events.append({"id": ref_utt.id, **ev})
        rows.append(
            {
                "id": ref_utt.id,
                "category": ref_utt.category,
                "wer": res["overall"].wer,
                "switch_wer": res["switch"].wer if res["switch"].n_ref else None,
                "n_boundaries": res["n_boundaries"],
                "drift_events": len(res["drift_events"]),
            }
        )

    def lang_wer(lang: str) -> float | None:
        c = per_lang.get(lang)
        return c.wer if c is not None and c.n_ref else None

    return {
        "summary": {
            "n_utterances": len(rows),
            "n_ref": overall.n_ref,
            "wer": overall.wer,
            "mer": overall.mer,
            "wer_fr": lang_wer(FR),
            "wer_en": lang_wer(EN),
            "switch_wer": switch.wer if switch.n_ref else None,
            "n_switch_points": n_boundaries,
            "n_switch_zone_words": n_zone,
            "drift_events": len(events),
            "drift_segments_evaluated": n_evaluated,
            "unlabeled_ref_words": unlabeled_ref_words,
        },
        "overall": overall.to_dict(),
        "per_lang": {k: v.to_dict() for k, v in sorted(per_lang.items())},
        "switch": {"window": switch_window, **switch.to_dict()},
        "drift": {"params": drift.to_dict(), "events": events},
        "per_category": {k: v.to_dict() for k, v in sorted(per_cat.items())},
        "per_utterance": rows,
    }
