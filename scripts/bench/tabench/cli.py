"""Command line: ``python -m tabench wer|codeswitch|live|cleaning|der|report``.

Each metric command prints a readable summary (or the JSON with ``--json``)
and writes the full JSON envelope with ``--out``. ``report`` aggregates a
directory of envelopes into Markdown tables comparing engines.
"""

from __future__ import annotations

import argparse
import json
import sys
from collections.abc import Sequence
from pathlib import Path
from typing import Any

from tabench import __version__
from tabench.cleaning import DEFAULT_REASONS, build_items, evaluate_cleaning, load_predictions
from tabench.codeswitch import DriftParams, evaluate_codeswitch
from tabench.der import evaluate_der, load_rttm
from tabench.io import FormatError, load_utterances, pair_utterances, write_json
from tabench.live import evaluate_live, load_partials
from tabench.report import LIVE_TARGETS, envelope, format_summary, load_results, render_markdown
from tabench.wer import NormOptions, evaluate_wer

_ROLE_SUFFIXES = (".ref", ".hyp", ".pred", ".partials")


def _base(path: str) -> str:
    name = Path(path).name
    for suffix in (".jsonl", ".json", ".txt", ".rttm"):
        if name.endswith(suffix):
            return name[: -len(suffix)]
    return name


def dataset_name(path: str) -> str:
    """Default dataset name: ``<dataset>.ref.jsonl`` → ``<dataset>``."""
    name = _base(path)
    for suffix in _ROLE_SUFFIXES:
        if name.endswith(suffix):
            return name[: -len(suffix)]
    return name


def engine_name(path: str) -> str:
    """Default engine name from a hypothesis path.

    ``<dataset>.hyp_<engine>.jsonl`` → ``<engine>``;
    ``<engine>/<dataset>.hyp.jsonl`` → ``<engine>`` (parent directory);
    otherwise the file stem.
    """
    name = _base(path)
    for role in _ROLE_SUFFIXES:
        if f"{role}_" in name:
            return name.split(f"{role}_", 1)[1]
        if name.endswith(role):
            parent = Path(path).resolve().parent.name
            return parent or name[: -len(role)]
    return name


def _add_common(p: argparse.ArgumentParser) -> None:
    p.add_argument("--engine", help="engine name (default: hypothesis file stem)")
    p.add_argument("--dataset", help="dataset name (default: reference file stem)")
    p.add_argument("--out", help="write the JSON envelope to this file")
    p.add_argument("--json", action="store_true", help="print JSON instead of the summary")


def _add_norm(p: argparse.ArgumentParser) -> None:
    p.add_argument("--keep-case", action="store_true", help="do not lowercase")
    p.add_argument("--keep-punct", action="store_true", help="keep punctuation")
    p.add_argument("--split-elisions", action="store_true", help="split l'/d'/qu' elisions")


def _norm(args: argparse.Namespace) -> NormOptions:
    return NormOptions(args.keep_case, args.keep_punct, args.split_elisions)


def build_parser() -> argparse.ArgumentParser:
    """Builds the argument parser."""
    parser = argparse.ArgumentParser(prog="tabench", description=__doc__)
    parser.add_argument("--version", action="version", version=f"tabench {__version__}")
    sub = parser.add_subparsers(dest="command", required=True)

    p = sub.add_parser("wer", help="WER/MER with S/D/I details")
    p.add_argument("--ref", required=True, help="reference (.jsonl or .txt)")
    p.add_argument("--hyp", required=True, help="hypothesis (.jsonl or .txt)")
    p.add_argument("--details", action="store_true", help="include word alignments")
    _add_norm(p)
    _add_common(p)

    p = sub.add_parser("codeswitch", help="WER per language, at switch points, drift events")
    p.add_argument("--ref", required=True, help="reference annotated with a lang per word")
    p.add_argument("--hyp", required=True, help="hypothesis (.jsonl or .txt)")
    p.add_argument("--switch-window", type=int, default=1, help="switch zone half-width (words)")
    p.add_argument("--drift-dominance", type=float, default=0.6)
    p.add_argument("--drift-min-excess", type=float, default=0.3)
    p.add_argument("--drift-min-words", type=int, default=3)
    p.add_argument("--drift-window", type=int, default=0, help="0 = whole utterance")
    _add_norm(p)
    _add_common(p)

    p = sub.add_parser("live", help="TTFT, finalisation, erasure, partial WER")
    p.add_argument("--partials", required=True, help="partials JSONL")
    p.add_argument("--ref", help="optional reference (.jsonl) matched on 'utt'")
    p.add_argument("--speech-start-ms", type=float, help="default speech start (ms)")
    p.add_argument("--speech-end-ms", type=float, help="default end of speech (ms)")
    p.add_argument("--preset", choices=sorted(LIVE_TARGETS), help="latency preset under test")
    p.add_argument("--raw", action="store_true", help="compare words without normalisation")
    _add_common(p)

    p = sub.add_parser("cleaning", help="false deletions and self-correction recall")
    p.add_argument("--ref", required=True, help="reference with expected 'edits'")
    p.add_argument("--pred", required=True, help="predicted edits JSONL")
    p.add_argument(
        "--reasons",
        default=",".join(sorted(DEFAULT_REASONS)),
        help="edit reasons counted as self-corrections (comma-separated)",
    )
    _add_common(p)

    p = sub.add_parser("der", help="diarisation error rate from RTTM")
    p.add_argument("--ref", required=True, help="reference RTTM")
    p.add_argument("--hyp", required=True, help="hypothesis RTTM")
    p.add_argument("--collar", type=float, default=0.0, help="collar in seconds (e.g. 0.25)")
    p.add_argument("--ignore-overlap", action="store_true", help="skip overlapped speech")
    _add_common(p)

    p = sub.add_parser("report", help="aggregate result JSON files into Markdown")
    p.add_argument("directory", help="directory containing tabench JSON results")
    p.add_argument("--out", help="write the Markdown to this file")
    return parser


def _run_metric(args: argparse.Namespace) -> dict[str, Any]:
    cmd = args.command
    hyp_path = getattr(args, "hyp", None) or getattr(args, "pred", None) or args.partials
    engine = args.engine or engine_name(hyp_path)
    dataset = args.dataset or dataset_name(getattr(args, "ref", None) or hyp_path)

    if cmd in ("wer", "codeswitch"):
        refs = load_utterances(args.ref)
        hyps = load_utterances(args.hyp)
        pairs, missing, extra = pair_utterances(refs, hyps)
        norm = _norm(args)
        if cmd == "wer":
            params: dict[str, Any] = {"normalization": norm.to_dict()}
            result = evaluate_wer(pairs, norm, details=args.details)
        else:
            drift = DriftParams(
                args.drift_dominance, args.drift_min_excess, args.drift_min_words, args.drift_window
            )
            params = {
                "normalization": norm.to_dict(),
                "switch_window": args.switch_window,
                "drift": drift.to_dict(),
            }
            result = evaluate_codeswitch(pairs, norm, switch_window=args.switch_window, drift=drift)
        result["missing_ids"] = missing
        result["extra_ids"] = extra
    elif cmd == "live":
        utts = load_partials(args.partials)
        for u in utts:
            if u.speech_start_ms is None:
                u.speech_start_ms = args.speech_start_ms
            if u.speech_end_ms is None:
                u.speech_end_ms = args.speech_end_ms
        references = None
        if args.ref:
            norm = NormOptions()
            references = {
                uid: [t.text for t in norm.tokens(u)]
                for uid, u in load_utterances(args.ref).items()
            }
        params = {"preset": args.preset, "raw": args.raw}
        result = evaluate_live(utts, references=references, raw=args.raw)
    elif cmd == "cleaning":
        reasons = frozenset(r.strip() for r in args.reasons.split(",") if r.strip())
        items, missing, extra = build_items(load_utterances(args.ref), load_predictions(args.pred))
        params = {"reasons": sorted(reasons)}
        result = evaluate_cleaning(items, reasons=reasons)
        result["missing_ids"] = missing
        result["extra_ids"] = extra
    elif cmd == "der":
        params = {"collar": args.collar, "ignore_overlap": args.ignore_overlap}
        result = evaluate_der(
            load_rttm(args.ref),
            load_rttm(args.hyp),
            collar=args.collar,
            ignore_overlap=args.ignore_overlap,
        )
        result.pop("params", None)
    else:  # pragma: no cover - argparse guarantees the command
        raise ValueError(cmd)
    return envelope(cmd, engine=engine, dataset=dataset, params=params, result=result)


def main(argv: Sequence[str] | None = None) -> int:
    """Runs the CLI; returns the process exit code."""
    args = build_parser().parse_args(argv)
    try:
        if args.command == "report":
            md = render_markdown(load_results(args.directory))
            if args.out:
                Path(args.out).parent.mkdir(parents=True, exist_ok=True)
                Path(args.out).write_text(md, encoding="utf-8")
            print(md)
            return 0
        env = _run_metric(args)
    except (FormatError, OSError) as exc:
        print(f"tabench: error: {exc}", file=sys.stderr)
        return 2
    if args.out:
        write_json(env, args.out)
    if args.json:
        print(json.dumps(env, ensure_ascii=False, indent=2))
    else:
        print(format_summary(env))
    return 0
