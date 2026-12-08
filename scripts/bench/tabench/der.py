"""Simplified diarisation error rate (DER) from RTTM files.

RTTM lines: ``SPEAKER <file> <chan> <onset> <dur> <NA> <NA> <speaker> <NA> <NA>``
(other line types are ignored). Each file is scored independently, then
durations are summed over files.

Definitions (same as NIST md-eval, without UEM):

1. The timeline is cut into elementary intervals at every reference and
   hypothesis boundary. With a collar ``c > 0``, the intervals within ``c``
   seconds of a *reference* boundary (onset or offset) are not scored.
   With ``ignore_overlap``, intervals where the reference has more than one
   speaker are not scored.
2. Speakers are mapped one-to-one (hypothesis → reference) to maximise the
   total overlapping time, using a Hungarian algorithm (implemented here).
3. For an interval of duration ``d`` with reference speakers ``R`` and
   hypothesis speakers ``H``:
   ``missed += d·max(0, |R|−|H|)``, ``false_alarm += d·max(0, |H|−|R|)``,
   ``confusion += d·(min(|R|, |H|) − #{h ∈ H : map(h) ∈ R})``,
   ``total += d·|R|``.
4. ``DER = (missed + false_alarm + confusion) / total``.

Reference files absent from the hypothesis are scored as entirely missed;
hypothesis files absent from the reference are ignored (reported).
"""

from __future__ import annotations

from collections import defaultdict
from collections.abc import Iterable, Sequence
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from tabench.io import FormatError


@dataclass(frozen=True)
class Turn:
    """A speaker turn ``[start, end)`` in seconds."""

    file: str
    start: float
    end: float
    speaker: str


def parse_rttm(lines: Iterable[str], where: str = "<rttm>") -> list[Turn]:
    """Parses RTTM ``SPEAKER`` lines (zero-duration turns are dropped)."""
    turns: list[Turn] = []
    for lineno, line in enumerate(lines, start=1):
        fields = line.split()
        if not fields or fields[0] != "SPEAKER" or line.lstrip().startswith("#"):
            continue
        if len(fields) < 8:
            raise FormatError(f"{where}:{lineno}: expected at least 8 fields")
        try:
            onset, dur = float(fields[3]), float(fields[4])
        except ValueError as exc:
            raise FormatError(f"{where}:{lineno}: invalid onset/duration") from exc
        if dur < 0:
            raise FormatError(f"{where}:{lineno}: negative duration")
        if dur > 0:
            turns.append(Turn(fields[1], onset, onset + dur, fields[7]))
    return turns


def load_rttm(path: str | Path) -> list[Turn]:
    """Loads an RTTM file."""
    p = Path(path)
    with p.open(encoding="utf-8") as fh:
        return parse_rttm(fh, str(p))


def hungarian(cost: Sequence[Sequence[float]]) -> list[int]:
    """Minimum-cost assignment (Kuhn-Munkres with potentials, O(n²m)).

    Args:
        cost: ``n × m`` matrix with ``n <= m``.

    Returns:
        For each row, the assigned column.
    """
    n = len(cost)
    if n == 0:
        return []
    m = len(cost[0])
    if n > m:
        raise ValueError("hungarian() needs rows <= columns")
    inf = float("inf")
    u = [0.0] * (n + 1)
    v = [0.0] * (m + 1)
    p = [0] * (m + 1)
    way = [0] * (m + 1)
    for i in range(1, n + 1):
        p[0] = i
        j0 = 0
        minv = [inf] * (m + 1)
        used = [False] * (m + 1)
        while True:
            used[j0] = True
            i0 = p[j0]
            delta = inf
            j1 = 0
            for j in range(1, m + 1):
                if not used[j]:
                    cur = cost[i0 - 1][j - 1] - u[i0] - v[j]
                    if cur < minv[j]:
                        minv[j] = cur
                        way[j] = j0
                    if minv[j] < delta:
                        delta = minv[j]
                        j1 = j
            for j in range(m + 1):
                if used[j]:
                    u[p[j]] += delta
                    v[j] -= delta
                else:
                    minv[j] -= delta
            j0 = j1
            if p[j0] == 0:
                break
        while True:
            j1 = way[j0]
            p[j0] = p[j1]
            j0 = j1
            if j0 == 0:
                break
    out = [-1] * n
    for j in range(1, m + 1):
        if p[j]:
            out[p[j] - 1] = j - 1
    return out


def optimal_mapping(
    overlap: dict[tuple[str, str], float], refs: Sequence[str], hyps: Sequence[str]
) -> dict[str, str]:
    """One-to-one hypothesis → reference mapping maximising the overlap.

    Pairs with zero overlap are dropped from the mapping.
    """
    if not refs or not hyps:
        return {}
    if len(refs) <= len(hyps):
        cost = [[-overlap.get((r, h), 0.0) for h in hyps] for r in refs]
        pairs = [(refs[i], hyps[j]) for i, j in enumerate(hungarian(cost))]
    else:
        cost = [[-overlap.get((r, h), 0.0) for r in refs] for h in hyps]
        pairs = [(refs[j], hyps[i]) for i, j in enumerate(hungarian(cost))]
    return {h: r for r, h in pairs if overlap.get((r, h), 0.0) > 0.0}


def _merge(intervals: list[tuple[float, float]]) -> list[tuple[float, float]]:
    out: list[tuple[float, float]] = []
    for a, b in sorted(intervals):
        if out and a <= out[-1][1]:
            out[-1] = (out[-1][0], max(out[-1][1], b))
        else:
            out.append((a, b))
    return out


def _active(turns: Sequence[Turn], t: float) -> set[str]:
    return {x.speaker for x in turns if x.start < t < x.end}


def score_file(
    ref: Sequence[Turn],
    hyp: Sequence[Turn],
    *,
    collar: float = 0.0,
    ignore_overlap: bool = False,
) -> dict[str, Any]:
    """Scores one file (see the module docstring)."""
    no_score = _merge(
        [(b - collar, b + collar) for t in ref for b in (t.start, t.end)] if collar > 0 else []
    )
    bounds = {b for t in (*ref, *hyp) for b in (t.start, t.end)}
    bounds.update(b for iv in no_score for b in iv)
    points = sorted(bounds)

    intervals: list[tuple[float, set[str], set[str]]] = []
    for a, b in zip(points, points[1:], strict=False):
        if b <= a:
            continue
        mid = (a + b) / 2
        if any(x < mid < y for x, y in no_score):
            continue
        r_set, h_set = _active(ref, mid), _active(hyp, mid)
        if ignore_overlap and len(r_set) > 1:
            continue
        if r_set or h_set:
            intervals.append((b - a, r_set, h_set))

    overlap: dict[tuple[str, str], float] = defaultdict(float)
    for d, r_set, h_set in intervals:
        for r in r_set:
            for h in h_set:
                overlap[(r, h)] += d
    refs = sorted({t.speaker for t in ref})
    hyps = sorted({t.speaker for t in hyp})
    mapping = optimal_mapping(overlap, refs, hyps)

    total = missed = fa = conf = 0.0
    for d, r_set, h_set in intervals:
        matched = sum(1 for h in h_set if mapping.get(h) in r_set)
        total += d * len(r_set)
        missed += d * max(0, len(r_set) - len(h_set))
        fa += d * max(0, len(h_set) - len(r_set))
        conf += d * (min(len(r_set), len(h_set)) - matched)
    return {
        "scored_speech": total,
        "missed": missed,
        "false_alarm": fa,
        "confusion": conf,
        "der": (missed + fa + conf) / total if total else 0.0,
        "mapping": mapping,
        "n_ref_speakers": len(refs),
        "n_hyp_speakers": len(hyps),
    }


def evaluate_der(
    ref: Sequence[Turn],
    hyp: Sequence[Turn],
    *,
    collar: float = 0.0,
    ignore_overlap: bool = False,
) -> dict[str, Any]:
    """Scores all files and sums durations.

    Returns:
        ``{"summary": {...}, "params": {...}, "per_file": {...}}``. Rates in
        the summary are fractions of the scored reference speech.
    """
    by_file_ref: dict[str, list[Turn]] = defaultdict(list)
    by_file_hyp: dict[str, list[Turn]] = defaultdict(list)
    for t in ref:
        by_file_ref[t.file].append(t)
    for t in hyp:
        by_file_hyp[t.file].append(t)
    per_file: dict[str, Any] = {}
    total = missed = fa = conf = 0.0
    for f in sorted(by_file_ref):
        res = score_file(
            by_file_ref[f], by_file_hyp.get(f, []), collar=collar, ignore_overlap=ignore_overlap
        )
        per_file[f] = res
        total += res["scored_speech"]
        missed += res["missed"]
        fa += res["false_alarm"]
        conf += res["confusion"]
    missing = sorted(f for f in by_file_ref if f not in by_file_hyp)
    extra = sorted(f for f in by_file_hyp if f not in by_file_ref)

    def rate(x: float) -> float:
        return x / total if total else 0.0

    return {
        "summary": {
            "n_files": len(per_file),
            "scored_speech_s": total,
            "der": rate(missed + fa + conf),
            "missed_rate": rate(missed),
            "false_alarm_rate": rate(fa),
            "confusion_rate": rate(conf),
            "missed_s": missed,
            "false_alarm_s": fa,
            "confusion_s": conf,
        },
        "params": {"collar": collar, "ignore_overlap": ignore_overlap},
        "missing_files": missing,
        "extra_files": extra,
        "per_file": per_file,
    }
