"""The Rust brain's data still says what this Python brain says.

A change to a pattern, a word list, a prompt or an instant command fails here
until `python clients/scripts/gen_brain_data.py` has rewritten the files.
"""

from __future__ import annotations

import subprocess
import sys
import unicodedata
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]


def test_the_rust_data_is_current():
    table = ROOT / "clients/brain/engine/src/data/unicode.rs"
    if f"Unicode {unicodedata.unidata_version}" not in table.read_text(encoding="utf-8"):
        pytest.skip(f"the tables were made with another Unicode than {unicodedata.unidata_version}")
    # A process of its own: the script builds gates for every platform.
    run = subprocess.run(
        [sys.executable, "-X", "utf8", ROOT / "clients/scripts/gen_brain_data.py", "--check"],
        capture_output=True,
        text=True,
        encoding="utf-8",
    )
    assert run.returncode == 0, run.stdout + run.stderr
