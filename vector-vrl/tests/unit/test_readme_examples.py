"""Run the code the READMEs and `examples/example.py` tell people to run.

A README's `# ...` line under an expression is what that expression shows, so
each is compared with its real repr.
"""

import ast
import re
import subprocess
import sys
from pathlib import Path

import pytest

from tests.bindings import require_bindings

PACKAGE = Path(__file__).resolve().parents[2]
READMES = {"package": PACKAGE / "README.md", "root": PACKAGE.parent / "README.md"}

BLOCK = re.compile(r"```python\n(.*?)```", re.DOTALL)

CASES = [
    pytest.param(source, id=f"{label}-{index}")
    for label, path in READMES.items()
    for index, source in enumerate(BLOCK.findall(path.read_text(encoding="utf-8")))
]


@pytest.mark.parametrize("label", READMES)
def test_each_readme_has_a_python_block(label):
    assert BLOCK.findall(READMES[label].read_text(encoding="utf-8"))


@pytest.mark.parametrize("source", CASES)
def test_a_readme_block_shows_what_it_says(source: str):
    require_bindings()
    lines = source.splitlines()
    namespace: dict = {"__name__": "__readme__"}
    shown, said = [], []
    for node in ast.parse(source).body:
        after = lines[node.end_lineno] if node.end_lineno < len(lines) else ""
        if isinstance(node, ast.Expr) and after.startswith("# "):
            expression = compile(ast.Expression(node.value), "README", "eval")
            shown.append(repr(eval(expression, namespace)))  # noqa: S307 - our docs
            said.append(after.removeprefix("# "))
        else:
            module = ast.Module([node], type_ignores=[])
            exec(compile(module, "README", "exec"), namespace)  # noqa: S102 - our docs

    assert shown == said
    assert len(said) == sum(line.startswith("# ") for line in lines)


def test_the_example_script_runs():
    require_bindings()

    result = subprocess.run(  # noqa: S603 - this interpreter and this repo's example
        [sys.executable, str(PACKAGE / "examples" / "example.py")],
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        timeout=60,
        check=False,
    )

    assert result.returncode == 0, result.stderr
    assert "VRL compiles: True" in result.stdout
    assert "execute_vrl: [{'level': 'info'" in result.stdout
    assert "'events_processed': 1" in result.stdout
