"""Entry point for ``python -m tabench``."""

from __future__ import annotations

import sys

from tabench.cli import main

if __name__ == "__main__":
    sys.exit(main())
