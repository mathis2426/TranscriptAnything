"""Pytest configuration for the ``tabench`` package.

Makes ``tabench`` importable when the tests are run from the repository root
(``python -m pytest scripts/bench -q``) without installing the package, and
exposes the path of the shared text fixtures.
"""

from __future__ import annotations

import sys
from pathlib import Path

import pytest

BENCH_DIR = Path(__file__).resolve().parent
REPO_ROOT = BENCH_DIR.parents[1]
EXAMPLES_DIR = REPO_ROOT / "fixtures" / "examples"
SCHEMA_DIR = REPO_ROOT / "fixtures" / "schema"

if str(BENCH_DIR) not in sys.path:
    sys.path.insert(0, str(BENCH_DIR))


@pytest.fixture
def examples_dir() -> Path:
    """Directory of the small, versioned text examples (no audio)."""
    return EXAMPLES_DIR


@pytest.fixture
def schema_dir() -> Path:
    """Directory of the JSON Schemas describing the corpus formats."""
    return SCHEMA_DIR
