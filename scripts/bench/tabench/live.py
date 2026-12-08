"""Live / streaming metrics from timestamped partial hypotheses.

Input: JSONL (``fixtures/schema/partials.schema.json``). Each line is either

- a partial: ``{"t_ms": 800, "words": ["on", "doit"], "stable_len": 1}``,
  optionally ``"utt": "u1"`` (default ``"utt"``) and ``"final": true`` for
  the final hypothesis of the utterance (pass 2). Without a ``final`` line,
  the last partial is the final one. ``words`` may be strings or
  ``{"text": ...}`` objects. ``t_ms`` is counted from the recording start.
- a meta line: ``{"type": "meta", "utt": "u1", "speech_start_ms": 0,
  "speech_end_ms": 2000}`` (end of speech as given by the reference/VAD).

Definitions, per utterance (events sorted by ``t_ms``, up to the final one;
words compared after normalisation unless ``raw``):

- **TTFT** = ``t_ms`` of the first event with at least one word −
  ``speech_start_ms`` (0 if unknown).
- **Finalisation latency** = ``t_ms`` of the final event −
  ``speech_end_ms`` (``None`` if the end of speech is unknown).
- **Erased words** of a transition ``p → q`` = ``len(p) − LCP(p, q)``: the
  words of ``p``'s suffix that ``q`` removes or rewrites. Summed over all
  transitions, including the one to the final hypothesis.
- **Erasure** = erased words / ``max(1, len(final))``.
- **Revision events** = transitions with at least one erased word.
- **Stable violations** = Σ ``max(0, min(p.stable_len, len(p)) − LCP(p, q))``:
  words announced as stable that were revised anyway (should be 0).
- **Partial WER vs final** = Σ d / Σ k over the non-final, non-empty
  partials, where ``(d, k)`` = :func:`tabench.align.best_prefix_distance`
  (final, partial): a partial is compared with the best-matching prefix of
  the final hypothesis, so words not heard yet are not errors.
- With a reference: **final WER** (final vs reference) and **partial WER vs
  reference** (same prefix rule against the reference).

Corpus summary: mean / p50 / p90 / max of TTFT and finalisation (nearest-rank
percentiles), micro-averaged erasure and partial WERs.
"""

from __future__ import annotations

import math
from collections.abc import Sequence
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

from tabench.align import ErrorCounts, best_prefix_distance, word_errors
from tabench.io import FormatError, iter_jsonl
from tabench.normalize import normalize_word, tokenize

DEFAULT_UTT = "utt"


@dataclass
class Partial:
    """One hypothesis emitted at ``t_ms``."""

    t_ms: float
    words: list[str]
    stable_len: int = 0
    final: bool = False


@dataclass
class LiveUtterance:
    """The partial hypotheses of one utterance."""

    utt: str
    partials: list[Partial] = field(default_factory=list)
    speech_start_ms: float | None = None
    speech_end_ms: float | None = None


def _words(value: Any, where: str) -> list[str]:
    if not isinstance(value, list):
        raise FormatError(f"{where}: 'words' must be a list")
    out: list[str] = []
    for w in value:
        if isinstance(w, str):
            out.append(w)
        elif isinstance(w, dict) and isinstance(w.get("text"), str):
            out.append(w["text"])
        else:
            raise FormatError(f"{where}: invalid word {w!r}")
    return out


def parse_partials(objs: Sequence[tuple[str, dict[str, Any]]]) -> list[LiveUtterance]:
    """Builds utterances from decoded JSONL objects ``(location, obj)``."""
    utts: dict[str, LiveUtterance] = {}
    for where, obj in objs:
        uid = str(obj.get("utt", DEFAULT_UTT))
        utt = utts.setdefault(uid, LiveUtterance(uid))
        if obj.get("type") == "meta":
            if "speech_start_ms" in obj:
                utt.speech_start_ms = float(obj["speech_start_ms"])
            if "speech_end_ms" in obj:
                utt.speech_end_ms = float(obj["speech_end_ms"])
            continue
        if "t_ms" not in obj or "words" not in obj:
            raise FormatError(f"{where}: a partial needs 't_ms' and 'words'")
        words = _words(obj["words"], where)
        stable = int(obj.get("stable_len", 0))
        if not 0 <= stable <= len(words):
            raise FormatError(f"{where}: stable_len {stable} out of [0, {len(words)}]")
        utt.partials.append(
            Partial(float(obj["t_ms"]), words, stable, bool(obj.get("final", False)))
        )
    return list(utts.values())


def load_partials(path: str | Path) -> list[LiveUtterance]:
    """Loads a partials JSONL file."""
    p = Path(path)
    return parse_partials([(f"{p}:{n}", obj) for n, obj in iter_jsonl(p)])


def _lcp(a: Sequence[str], b: Sequence[str]) -> int:
    n = 0
    for x, y in zip(a, b, strict=False):
        if x != y:
            break
        n += 1
    return n


def _event_sequence(utt: LiveUtterance) -> list[Partial]:
    events = sorted(utt.partials, key=lambda p: p.t_ms)
    finals = [i for i, p in enumerate(events) if p.final]
    if finals:
        events = events[: finals[-1] + 1]
    return events


def utterance_metrics(
    utt: LiveUtterance,
    *,
    reference: Sequence[str] | None = None,
    raw: bool = False,
) -> dict[str, Any]:
    """Live metrics of one utterance (see the module docstring).

    Args:
        utt: The partial hypotheses.
        reference: Normalised reference tokens, if available.
        raw: Compare words exactly instead of normalising them.
    """
    events = _event_sequence(utt)
    if not events:
        raise FormatError(f"utterance {utt.utt!r} has no partial")

    def norm(words: Sequence[str]) -> list[str]:
        return list(words) if raw else [normalize_word(w) for w in words]

    seqs = [norm(p.words) for p in events]
    final = seqs[-1]
    start = utt.speech_start_ms if utt.speech_start_ms is not None else 0.0
    first = next((p for p in events if p.words), None)
    ttft = first.t_ms - start if first is not None else None
    finalization = events[-1].t_ms - utt.speech_end_ms if utt.speech_end_ms is not None else None

    erased = revisions = violations = 0
    for k in range(1, len(seqs)):
        prev, cur = seqs[k - 1], seqs[k]
        lcp = _lcp(prev, cur)
        e = len(prev) - lcp
        erased += e
        revisions += 1 if e > 0 else 0
        violations += max(0, min(events[k - 1].stable_len, len(prev)) - lcp)

    def prefix_sums(target: Sequence[str]) -> tuple[int, int]:
        dist = length = 0
        for seq in seqs[:-1]:
            if not seq:
                continue
            d, k = best_prefix_distance(target, [t for w in seq for t in w.split()])
            dist += d
            length += k
        return dist, length

    final_tokens = [t for w in final for t in w.split()]
    pf_dist, pf_len = prefix_sums(final_tokens)
    out: dict[str, Any] = {
        "utt": utt.utt,
        "n_events": len(events),
        "n_final_words": len(final),
        "ttft_ms": ttft,
        "finalization_ms": finalization,
        "erased_words": erased,
        "erasure": erased / max(1, len(final)),
        "revision_events": revisions,
        "stable_violations": violations,
        "partial_dist_vs_final": pf_dist,
        "partial_len_vs_final": pf_len,
        "partial_wer_vs_final": pf_dist / pf_len if pf_len else None,
    }
    if reference is not None:
        counts = word_errors(list(reference), final_tokens)
        pr_dist, pr_len = prefix_sums(reference)
        out.update(
            {
                "final_counts": counts.to_dict(),
                "final_wer": counts.wer,
                "partial_dist_vs_ref": pr_dist,
                "partial_len_vs_ref": pr_len,
                "partial_wer_vs_ref": pr_dist / pr_len if pr_len else None,
            }
        )
    return out


def percentile(values: Sequence[float], q: float) -> float | None:
    """Nearest-rank percentile (``q`` in ``[0, 100]``); ``None`` if empty."""
    if not values:
        return None
    s = sorted(values)
    rank = max(1, math.ceil(q / 100 * len(s)))
    return s[rank - 1]


def _stats(values: Sequence[float], prefix: str) -> dict[str, float | None]:
    return {
        f"{prefix}_mean": sum(values) / len(values) if values else None,
        f"{prefix}_p50": percentile(values, 50),
        f"{prefix}_p90": percentile(values, 90),
        f"{prefix}_max": max(values) if values else None,
    }


def evaluate_live(
    utts: Sequence[LiveUtterance],
    *,
    references: dict[str, list[str]] | None = None,
    raw: bool = False,
) -> dict[str, Any]:
    """Corpus live metrics.

    Args:
        utts: Utterances with their partials.
        references: Normalised reference tokens by utterance id (optional).
        raw: Compare words exactly.

    Returns:
        ``{"summary": {...}, "per_utterance": [...]}``.
    """
    rows = [
        utterance_metrics(u, reference=references.get(u.utt) if references else None, raw=raw)
        for u in utts
    ]
    ttfts = [r["ttft_ms"] for r in rows if r["ttft_ms"] is not None]
    fins = [r["finalization_ms"] for r in rows if r["finalization_ms"] is not None]
    erased = sum(r["erased_words"] for r in rows)
    n_final = sum(r["n_final_words"] for r in rows)
    pf_d = sum(r["partial_dist_vs_final"] for r in rows)
    pf_l = sum(r["partial_len_vs_final"] for r in rows)
    summary: dict[str, Any] = {
        "n_utterances": len(rows),
        **_stats(ttfts, "ttft_ms"),
        **_stats(fins, "finalization_ms"),
        "erased_words": erased,
        "erasure": erased / max(1, n_final),
        "revision_events": sum(r["revision_events"] for r in rows),
        "stable_violations": sum(r["stable_violations"] for r in rows),
        "partial_wer_vs_final": pf_d / pf_l if pf_l else None,
    }
    with_ref = [r for r in rows if "final_counts" in r]
    if with_ref:
        total = ErrorCounts()
        for r in with_ref:
            c = r["final_counts"]
            total = total + ErrorCounts(c["hits"], c["subs"], c["dels"], c["ins"])
        pr_d = sum(r["partial_dist_vs_ref"] for r in with_ref)
        pr_l = sum(r["partial_len_vs_ref"] for r in with_ref)
        summary["final_wer"] = total.wer
        summary["partial_wer_vs_ref"] = pr_d / pr_l if pr_l else None
    return {"summary": summary, "per_utterance": rows}


def reference_tokens(words: Sequence[str]) -> list[str]:
    """Normalised tokens of reference words (helper for the CLI)."""
    return [t for w in words for t in tokenize(w)]
