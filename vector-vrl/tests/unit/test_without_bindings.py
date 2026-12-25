"""The suite without the compiled extension: it skips locally and fails under $CI.

A child pytest runs the real test files with the extension's import blocked,
which raises the plain ImportError a missing `.so` raises.
"""

import os
import subprocess
import sys
from pathlib import Path

import pytest

PACKAGE = Path(__file__).resolve().parents[2]

BLOCKED_PYTEST = """
import sys

class Blocked:
    def find_spec(self, name, path=None, target=None):
        if name == "vector_vrl._bindings.vector_bindings":
            raise ImportError("blocked by test_without_bindings")

sys.meta_path.insert(0, Blocked())

import pytest

sys.exit(pytest.main(sys.argv[1:]))
"""


@pytest.mark.parametrize(
    ("ci", "exit_code", "says"),
    [
        pytest.param(None, 0, "skipped", id="local"),
        pytest.param("true", 2, "compiled bindings do not import", id="ci"),
    ],
)
def test_a_missing_extension_skips_locally_and_fails_in_ci(ci, exit_code, says):
    env = {key: value for key, value in os.environ.items() if key != "CI"}
    if ci:
        env["CI"] = ci

    result = subprocess.run(  # noqa: S603 - this interpreter and this repo's tests
        [
            sys.executable,
            "-c",
            BLOCKED_PYTEST,
            "tests",
            f"--ignore={__file__}",
            "-m",
            "not integration and not e2e",
            "-q",
            "-p",
            "no:cacheprovider",
        ],
        cwd=PACKAGE,
        env=env,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        timeout=240,
        check=False,
    )

    assert result.returncode == exit_code, result.stdout[-3000:]
    assert says in result.stdout
