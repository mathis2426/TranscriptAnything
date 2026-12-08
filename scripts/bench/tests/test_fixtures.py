"""Consistency of the versioned fixtures and JSON Schemas."""

from __future__ import annotations

import json
from pathlib import Path
from typing import Any

import pytest

from tabench.cleaning import build_items, load_predictions
from tabench.io import iter_jsonl, load_utterances
from tabench.live import load_partials

SCHEMAS = [
    "reference.schema.json",
    "hypothesis.schema.json",
    "partials.schema.json",
    "cleaning_prediction.schema.json",
    "manifest.schema.json",
]

# fixture file -> schema
FILES = {
    "codeswitch_demo.ref.jsonl": "reference.schema.json",
    "codeswitch_demo.hyp_good.jsonl": "hypothesis.schema.json",
    "codeswitch_demo.hyp_drift.jsonl": "hypothesis.schema.json",
    "live_demo.ref.jsonl": "reference.schema.json",
    "live_demo.partials.jsonl": "partials.schema.json",
    "cleaning_demo.ref.jsonl": "reference.schema.json",
    "cleaning_demo.pred.jsonl": "cleaning_prediction.schema.json",
}


@pytest.mark.parametrize("name", SCHEMAS)
def test_schemas_are_valid_json(schema_dir: Path, name: str) -> None:
    schema = json.loads((schema_dir / name).read_text(encoding="utf-8"))
    assert schema["$schema"].endswith("2020-12/schema")
    assert schema.get("title")


def test_examples_load_with_tabench(examples_dir: Path) -> None:
    refs = load_utterances(examples_dir / "codeswitch_demo.ref.jsonl")
    assert all(u.has_langs for u in refs.values())
    load_utterances(examples_dir / "codeswitch_demo.hyp_good.jsonl")
    load_partials(examples_dir / "live_demo.partials.jsonl")
    build_items(
        load_utterances(examples_dir / "cleaning_demo.ref.jsonl"),
        load_predictions(examples_dir / "cleaning_demo.pred.jsonl"),
    )


@pytest.mark.parametrize("name,schema_name", sorted(FILES.items()))
def test_examples_match_schemas(
    examples_dir: Path, schema_dir: Path, name: str, schema_name: str
) -> None:
    """Optional: only runs when ``jsonschema`` happens to be installed."""
    jsonschema = pytest.importorskip("jsonschema")
    referencing = pytest.importorskip("referencing")
    resources: list[tuple[str, Any]] = []
    for s in SCHEMAS:
        contents = json.loads((schema_dir / s).read_text(encoding="utf-8"))
        resources.append((s, referencing.Resource.from_contents(contents)))
    registry = referencing.Registry().with_resources(resources)
    schema = json.loads((schema_dir / schema_name).read_text(encoding="utf-8"))
    validator = jsonschema.Draft202012Validator(schema, registry=registry)
    for lineno, obj in iter_jsonl(examples_dir / name):
        errors = [e.message for e in validator.iter_errors(obj)]
        assert not errors, f"{name}:{lineno}: {errors}"
