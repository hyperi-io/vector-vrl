"""The demo scripts in examples/ run through, with a real `vector` binary.

Each demo catches its own errors and prints them, so the exit code says nothing.
"""

import subprocess
import sys
from pathlib import Path

import pytest

from tests.bindings import require_bindings

pytestmark = pytest.mark.integration

EXAMPLES = Path(__file__).resolve().parents[2] / "examples"
FAILURES = ("demo failed", "benchmark failed", ": error - ")


@pytest.mark.parametrize(
    "script", ["production_patterns_demo.py", "thg_performance_demo.py"]
)
def test_a_demo_script_runs_through(vector_binary, script: str):
    require_bindings()

    result = subprocess.run(  # noqa: S603 - this interpreter and this repo's example
        [sys.executable, str(EXAMPLES / script)],
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        timeout=120,
        check=False,
    )

    assert result.returncode == 0, result.stderr
    printed = result.stdout.lower()
    assert [failure for failure in FAILURES if failure in printed] == [], result.stdout
