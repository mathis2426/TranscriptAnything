"""End-to-end tests of the CLI and of the Markdown report."""

from __future__ import annotations

import json
import subprocess
import sys
from pathlib import Path

import pytest

from tabench.cli import dataset_name, engine_name, main
from tabench.report import load_results, render_markdown

BENCH_DIR = Path(__file__).resolve().parents[1]


def run(argv: list[str], capsys: pytest.CaptureFixture[str]) -> tuple[int, str]:
    code = main(argv)
    return code, capsys.readouterr().out


def test_names() -> None:
    assert dataset_name("x/cs_v1.ref.jsonl") == "cs_v1"
    assert engine_name("x/cs_v1.hyp_kyutai.jsonl") == "kyutai"
    assert engine_name("results/qwen3/cs_v1.hyp.jsonl") == "qwen3"
    assert engine_name("out.txt") == "out"


def test_all_commands_and_report(
    examples_dir: Path, tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    e = examples_dir
    out = tmp_path / "results"
    commands = [
        [
            "wer",
            "--ref",
            str(e / "codeswitch_demo.ref.jsonl"),
            "--hyp",
            str(e / "codeswitch_demo.hyp_good.jsonl"),
            "--details",
        ],
        [
            "codeswitch",
            "--ref",
            str(e / "codeswitch_demo.ref.jsonl"),
            "--hyp",
            str(e / "codeswitch_demo.hyp_good.jsonl"),
        ],
        [
            "codeswitch",
            "--ref",
            str(e / "codeswitch_demo.ref.jsonl"),
            "--hyp",
            str(e / "codeswitch_demo.hyp_drift.jsonl"),
        ],
        [
            "live",
            "--partials",
            str(e / "live_demo.partials.jsonl"),
            "--ref",
            str(e / "live_demo.ref.jsonl"),
            "--preset",
            "balanced",
            "--engine",
            "demo",
        ],
        [
            "cleaning",
            "--ref",
            str(e / "cleaning_demo.ref.jsonl"),
            "--pred",
            str(e / "cleaning_demo.pred.jsonl"),
            "--engine",
            "rules",
        ],
        [
            "der",
            "--ref",
            str(e / "der_demo.ref.rttm"),
            "--hyp",
            str(e / "der_demo.hyp.rttm"),
            "--engine",
            "sherpa",
            "--collar",
            "0.25",
        ],
    ]
    for k, argv in enumerate(commands):
        code, text = run([*argv, "--out", str(out / f"{k}.json")], capsys)
        assert code == 0
        assert text.startswith(f"tabench {argv[0]}")

    drift = json.loads((out / "2.json").read_text(encoding="utf-8"))
    assert drift["engine"] == "drift"
    assert drift["dataset"] == "codeswitch_demo"
    assert drift["summary"]["drift_events"] == 2
    wer = json.loads((out / "0.json").read_text(encoding="utf-8"))
    assert wer["per_utterance"][1]["alignment"][6] == ["S", "then", "den"]

    assert len(load_results(out)) == len(commands)
    md_path = tmp_path / "report.md"
    code, text = run(["report", str(out), "--out", str(md_path)], capsys)
    assert code == 0
    md = md_path.read_text(encoding="utf-8")
    assert md.strip() == text.strip()
    assert "## Code-switching FR/EN (S1)" in md
    # Good engine: 0 drift (OK); drifting engine: 2 (KO).
    assert "| good | codeswitch_demo |" in md
    assert "| 0 OK |" in md and "| 2 KO |" in md
    assert "## Nettoyage / auto-corrections (S7)" in md
    assert "## Diarisation (S4)" in md
    assert "## Live / streaming (S7)" in md


def test_json_output_and_errors(
    examples_dir: Path, tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    code, text = run(
        [
            "der",
            "--ref",
            str(examples_dir / "der_demo.ref.rttm"),
            "--hyp",
            str(examples_dir / "der_demo.hyp.rttm"),
            "--json",
        ],
        capsys,
    )
    assert code == 0
    assert json.loads(text)["summary"]["der"] == pytest.approx(0.2)

    bad = tmp_path / "bad.jsonl"
    bad.write_text('{"id": "x"}\n', encoding="utf-8")
    assert main(["wer", "--ref", str(bad), "--hyp", str(bad)]) == 2


def test_report_empty(tmp_path: Path) -> None:
    assert "Aucun résultat" in render_markdown(load_results(tmp_path))


def test_python_dash_m(examples_dir: Path) -> None:
    proc = subprocess.run(
        [
            sys.executable,
            "-m",
            "tabench",
            "wer",
            "--ref",
            str(examples_dir / "codeswitch_demo.ref.jsonl"),
            "--hyp",
            str(examples_dir / "codeswitch_demo.hyp_good.jsonl"),
        ],
        cwd=BENCH_DIR,
        capture_output=True,
        text=True,
        check=True,
    )
    assert "wer" in proc.stdout and "4.44 %" in proc.stdout
