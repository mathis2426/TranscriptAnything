"""The corpus reading scripts parse and produce schema-valid references."""

from __future__ import annotations

import importlib.util
import json
import sys
from pathlib import Path

import pytest

from tabench.io import load_utterances

REPO = Path(__file__).resolve().parents[3]
SCRIPT = REPO / "fixtures" / "corpus" / "scripts" / "lot1.txt"


def _builder():
    path = REPO / "scripts" / "corpus" / "build_reading_scripts.py"
    spec = importlib.util.spec_from_file_location("build_reading_scripts", path)
    module = importlib.util.module_from_spec(spec)
    assert spec.loader is not None
    sys.modules[spec.name] = module  # dataclasses look the module up
    spec.loader.exec_module(module)
    return module


def test_markup_is_parsed():
    b = _builder()
    words, edits = b.parse_text("on a [~pushé la {feature} non pardon|self_repair] @Paul {ok}")
    assert [w["lang"] for w in words] == ["fr", "fr", "fr", "fr", "en", "fr", "fr", "other", "en"]
    assert words[2] == {"text": "pushé", "lang": "fr", "francized": True}
    assert edits == [{"op": "delete", "span": {"start": 2, "end": 7}, "reason": "self_repair"}]
    for bad in ("{a {b}}", "[a|nope]", "[a", "a]", "[|filler]"):
        with pytest.raises(ValueError):
            b.parse_text(bad)


def test_generated_references_are_committed_and_valid():
    b = _builder()
    sections, utterances = b.parse_script(SCRIPT)
    lines = b.reference_lines(utterances)
    assert {rec for rec, _ in sections} == set(lines)
    schema = json.loads((REPO / "fixtures" / "schema" / "reference.schema.json").read_text("utf-8"))
    jsonschema = pytest.importorskip("jsonschema")
    for rec, refs in lines.items():
        path = REPO / "fixtures" / "corpus" / b.DOMAINS[rec.split("_")[0]] / f"{rec}.ref.jsonl"
        committed = [json.loads(x) for x in path.read_text("utf-8").splitlines()]
        assert committed == refs, f"{path} is stale: re-run build_reading_scripts.py"
        for ref in refs:
            jsonschema.validate(ref, schema)
        assert len(load_utterances(path)) == len(refs)


def test_self_repairs_never_delete_the_repair():
    b = _builder()
    _, utterances = b.parse_script(SCRIPT)
    for u in utterances:
        for e in u.edits:
            assert e["span"]["end"] <= len(u.words)
            if e["reason"] == "self_repair":
                # Something must remain after the reparandum: the repair.
                assert e["span"]["end"] < len(u.words), u.plain
