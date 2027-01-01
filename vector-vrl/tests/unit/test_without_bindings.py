"""The package and the suite without the compiled extension.

Each case runs a child interpreter with the extension's import blocked, which
raises the plain ImportError a missing `.so` raises.
"""

import os
import subprocess
import sys
from pathlib import Path

import pytest

PACKAGE = Path(__file__).resolve().parents[2]

BLOCK = """
import sys

class Blocked:
    def find_spec(self, name, path=None, target=None):
        if name == "vector_vrl._bindings.vector_bindings":
            raise ImportError("blocked by test_without_bindings")

sys.meta_path.insert(0, Blocked())
"""

BLOCKED_PYTEST = BLOCK + "import pytest\nsys.exit(pytest.main(sys.argv[1:]))\n"

# Every name the extension exports raises, as does the checker built on one.
BLOCKED_PACKAGE = (
    BLOCK
    + """
import ast
from pathlib import Path

import vector_vrl

assert vector_vrl.get_bindings_info()["source"] == "none"
assert [n for n in vector_vrl.__all__ if not hasattr(vector_vrl, n)] == []

stub = Path(vector_vrl.__file__).parent / "_bindings" / "vector_bindings.pyi"
exported = next(
    ast.literal_eval(node.value)
    for node in ast.parse(stub.read_text(encoding="utf-8")).body
    if isinstance(node, ast.Assign) and node.targets[0].id == "__all__"
)
calls = {n: getattr(vector_vrl, n) for n in exported if n != "__version__"}
remap = {"transforms": {"t": {"type": "remap", "source": "."}}}
calls["validate_config"] = lambda: vector_vrl.validate_config(remap)
for name, call in calls.items():
    try:
        call()
    except ImportError as error:
        message = str(error)
        assert "vector_vrl._bindings.vector_bindings" in message, (name, message)
        assert "maturin develop" in message, (name, message)
        assert "blocked by test_without_bindings" in message, (name, message)
    else:
        raise AssertionError(f"{name} did not raise")
"""
)


def _run_blocked(script: str, *args: str, ci: str | None = None):
    env = {
        key: value
        for key, value in os.environ.items()
        if key not in ("CI", "PYTEST_ADDOPTS")
    }
    if ci:
        env["CI"] = ci
    return subprocess.run(  # noqa: S603 - this interpreter and this repo's tests
        [sys.executable, "-c", script, *args],
        cwd=PACKAGE,
        env=env,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        timeout=240,
        check=False,
    )


def test_the_package_imports_and_says_what_is_missing():
    result = _run_blocked(BLOCKED_PACKAGE)

    assert result.returncode == 0, result.stderr[-3000:]
    assert result.stdout == ""
    assert "RuntimeWarning" in result.stderr


@pytest.mark.parametrize(
    ("ci", "exit_code", "says"),
    [
        pytest.param(None, 0, "compiled bindings do not import", id="local"),
        pytest.param("true", 1, "compiled bindings do not import", id="ci"),
    ],
)
def test_a_missing_extension_skips_locally_and_fails_in_ci(ci, exit_code, says):
    # The tests that drive a `vector` binary need no extension, so stay out.
    result = _run_blocked(
        BLOCKED_PYTEST,
        "tests",
        f"--ignore={__file__}",
        "--ignore=tests/unit/test_vector_cli.py",
        "--continue-on-collection-errors",
        "-m",
        "not integration and not e2e",
        "-rs",
        "-q",
        "-p",
        "no:cacheprovider",
        ci=ci,
    )

    output = result.stdout
    assert result.returncode == exit_code, output[-3000:] + result.stderr[-2000:]
    assert says in output
    skips = [line for line in output.splitlines() if line.startswith("SKIPPED")]
    if ci:
        assert skips == [], "a module skipped under $CI"
    else:
        assert skips
