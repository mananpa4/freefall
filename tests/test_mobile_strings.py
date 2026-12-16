"""The phone apps' texts are the ones clients/scripts/gen_mobile_strings.py writes."""

import subprocess
import sys
from pathlib import Path


def test_the_written_texts_are_current():
    script = Path(__file__).resolve().parents[1] / "clients/scripts/gen_mobile_strings.py"
    r = subprocess.run([sys.executable, "-X", "utf8", str(script), "--check"], capture_output=True, text=True)
    assert r.returncode == 0, r.stdout + r.stderr
