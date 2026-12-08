"""Result envelopes, human-readable summaries and the Markdown comparison report.

Every CLI command writes a JSON *envelope*::

    {"tool": "tabench", "version": "0.1.0", "metric": "codeswitch",
     "engine": "kyutai", "dataset": "cs_v1", "params": {...},
     "summary": {...flat numbers...}, ...details}

``report`` scans a directory for such files and renders one Markdown table
per metric, engines as rows, with the adoption criteria of doc 06 §3 /
plan 04 (S1, S4, S7) checked when they apply.
"""

from __future__ import annotations

import json
from collections.abc import Callable
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from tabench import __version__

TOOL = "tabench"

#: Live targets per latency preset (ms), from ``crates/ta-core/src/latency.rs``.
LIVE_TARGETS: dict[str, tuple[float, float]] = {
    "instant": (300, 600),
    "balanced": (800, 1500),
    "accurate": (1500, 3500),
}


def envelope(
    metric: str, *, engine: str, dataset: str, params: dict[str, Any], result: dict[str, Any]
) -> dict[str, Any]:
    """Wraps a metric result in the common envelope."""
    return {
        "tool": TOOL,
        "version": __version__,
        "metric": metric,
        "engine": engine,
        "dataset": dataset,
        "params": params,
        **result,
    }


def _is_rate(key: str) -> bool:
    return any(
        s in key
        for s in ("wer", "mer", "rate", "erasure", "der", "precision", "recall", "self_correction")
    ) and not ("_ms" in key or key.endswith("_s"))


def fmt_value(key: str, value: Any) -> str:
    """Formats a summary value (rates as percentages)."""
    if value is None:
        return "n/a"
    if isinstance(value, bool):
        return str(value).lower()
    if isinstance(value, float):
        if _is_rate(key):
            return f"{value * 100:.2f} %"
        if "_ms" in key:
            return f"{value:.0f}"
        return f"{value:.2f}" if key.endswith("_s") else f"{value:.3f}"
    return str(value)


def format_summary(env: dict[str, Any]) -> str:
    """Human-readable summary of an envelope."""
    lines = [f"tabench {env['metric']} — engine={env['engine']} dataset={env['dataset']}"]
    for key, value in env.get("summary", {}).items():
        lines.append(f"  {key:<32} {fmt_value(key, value)}")
    for ev in env.get("drift", {}).get("events", []):
        lines.append(
            f"  drift {ev['id']} words {ev['start']}-{ev['end']} {ev['direction']}"
            f" (hyp {ev['hyp_foreign_share']:.0%} vs ref {ev['ref_foreign_share']:.0%})"
        )
    for key in ("missing_ids", "extra_ids", "missing_files", "extra_files"):
        if env.get(key):
            lines.append(f"  {key}: {', '.join(env[key])}")
    return "\n".join(lines)


Check = Callable[[float, dict[str, Any]], bool | None]


@dataclass(frozen=True)
class Column:
    """A report column; ``check`` returns pass/fail or ``None`` (not applicable)."""

    key: str
    label: str
    check: Check | None = None
    target: str = ""


def _lt(limit: float) -> Check:
    return lambda v, _env: v < limit


def _gt(limit: float) -> Check:
    return lambda v, _env: v > limit


def _live(idx: int) -> Check:
    def check(v: float, env: dict[str, Any]) -> bool | None:
        preset = env.get("params", {}).get("preset")
        if preset not in LIVE_TARGETS:
            return None
        return v <= LIVE_TARGETS[preset][idx]

    return check


COLUMNS: dict[str, list[Column]] = {
    "wer": [
        Column("n_ref", "Mots réf."),
        Column("wer", "WER"),
        Column("mer", "MER"),
        Column("subs", "S"),
        Column("dels", "D"),
        Column("ins", "I"),
    ],
    "codeswitch": [
        Column("wer", "WER global", _lt(0.12), "< 12 %"),
        Column("wer_fr", "WER FR"),
        Column("wer_en", "WER EN"),
        Column("switch_wer", "WER bascules", _lt(0.15), "< 15 %"),
        Column("n_switch_points", "Bascules"),
        Column("drift_events", "Dérives", lambda v, _e: v == 0, "= 0"),
    ],
    "live": [
        Column("ttft_ms_p50", "TTFT p50 (ms)"),
        Column("ttft_ms_p90", "TTFT p90 (ms)", _live(0), "≤ cible du préréglage"),
        Column("finalization_ms_p50", "Finalisation p50 (ms)"),
        Column("finalization_ms_p90", "Finalisation p90 (ms)", _live(1), "≤ cible du préréglage"),
        Column("erasure", "Erasure"),
        Column("stable_violations", "Violations stables", lambda v, _e: v == 0, "= 0"),
        Column("partial_wer_vs_final", "WER partiels/final"),
        Column("final_wer", "WER final"),
    ],
    "cleaning": [
        Column("false_deletion_rate", "Fausses suppressions", _lt(0.01), "< 1 %"),
        Column("self_correction_exact", "Auto-corrections exactes", _gt(0.85), "> 85 %"),
        Column("self_correction_covered", "Auto-corrections couvertes"),
        Column("word_precision", "Précision (mots)"),
        Column("word_recall", "Rappel (mots)"),
        Column("counter_example_false_triggers", "Contre-exemples déclenchés"),
    ],
    "der": [
        Column("der", "DER", _lt(0.20), "< 20 % (S4)"),
        Column("missed_rate", "Manqué"),
        Column("false_alarm_rate", "Fausse alarme"),
        Column("confusion_rate", "Confusion"),
        Column("scored_speech_s", "Parole évaluée (s)"),
    ],
}

METRIC_TITLES = {
    "wer": "WER",
    "codeswitch": "Code-switching FR/EN (S1)",
    "live": "Live / streaming (S7)",
    "cleaning": "Nettoyage / auto-corrections (S7)",
    "der": "Diarisation (S4)",
}


def load_results(directory: str | Path) -> list[dict[str, Any]]:
    """Loads every tabench envelope found (recursively) in ``directory``."""
    out: list[dict[str, Any]] = []
    for path in sorted(Path(directory).rglob("*.json")):
        try:
            obj = json.loads(path.read_text(encoding="utf-8"))
        except (OSError, json.JSONDecodeError):
            continue
        if isinstance(obj, dict) and obj.get("tool") == TOOL and "metric" in obj:
            out.append(obj)
    return out


def _cell(col: Column, env: dict[str, Any]) -> str:
    value = env.get("summary", {}).get(col.key)
    text = fmt_value(col.key, value)
    if col.check is not None and isinstance(value, int | float) and not isinstance(value, bool):
        ok = col.check(float(value), env)
        if ok is not None:
            text += " OK" if ok else " KO"
    return text


def render_markdown(results: list[dict[str, Any]]) -> str:
    """Renders the comparison tables (one per metric)."""
    if not results:
        return "_Aucun résultat tabench trouvé._\n"
    parts = ["# Rapport tabench", ""]
    metrics = sorted(
        {r["metric"] for r in results}, key=lambda m: list(COLUMNS).index(m) if m in COLUMNS else 99
    )
    for metric in metrics:
        cols = COLUMNS.get(metric) or [
            Column(k, k) for k in next(r for r in results if r["metric"] == metric)["summary"]
        ]
        rows = sorted(
            (r for r in results if r["metric"] == metric),
            key=lambda r: (str(r.get("dataset")), str(r.get("engine"))),
        )
        parts.append(f"## {METRIC_TITLES.get(metric, metric)}")
        parts.append("")
        header = ["Moteur", "Jeu", *(c.label for c in cols)]
        parts.append("| " + " | ".join(header) + " |")
        parts.append("|" + "|".join("---" for _ in header) + "|")
        for r in rows:
            cells = [str(r.get("engine")), str(r.get("dataset")), *(_cell(c, r) for c in cols)]
            parts.append("| " + " | ".join(cells) + " |")
        targets = [f"{c.label} {c.target}" for c in cols if c.target]
        if targets:
            parts.append("")
            parts.append("Critères : " + " ; ".join(targets) + ".")
        parts.append("")
    return "\n".join(parts)
