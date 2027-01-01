"""VRL expression checks against the real VRL compiler.

Every assertion goes through `validate_vrl` from the compiled bindings,
so a failure means real VRL disagrees. There is no stand-in checker and
no `import vector` fallback: no such top-level package ships, so a
fallback is a guarantee of testing nothing (issue #17).

`validate_vrl` compiles without running, which is exactly the question
these cases ask - does this expression compile - so nothing here needs an
event to run against.
"""

import pytest

from tests.bindings import require_bindings

require_bindings()

from vector_vrl import validate_vrl  # noqa: E402


def assert_compiles(expr: str) -> None:
    result = validate_vrl(expr)
    assert result.success is True, f"{expr!r} should compile, got: {result.error}"
    assert result.error is None
    assert result.error_type is None


def assert_rejected(expr: str) -> None:
    result = validate_vrl(expr)
    assert result.success is False, f"{expr!r} should be rejected, but it compiled"
    assert result.error
    assert result.error_type == "compilation_error"


class TestVRLInvalidExpressions:
    """Expressions the compiler rejects."""

    @pytest.mark.parametrize(
        "expr",
        [
            "invalid syntax",
            "parse_nonexistent(.field)",
            ".bad = unknown_func(.data)",
            "if .condition {",
        ],
    )
    def test_syntax_errors_detected(self, expr):
        assert_rejected(expr)

    @pytest.mark.parametrize(
        "expr",
        [
            ". = .field +",
            ".field =",
        ],
    )
    def test_incomplete_expressions_detected(self, expr):
        """A truncated expression is a parse failure, not a lenient pass."""
        assert_rejected(expr)

    def test_empty_source_compiles(self):
        """Empty VRL is a no-op program, not an error."""
        assert_compiles("")


class TestVRLErrorReporting:
    """The failure a caller is handed is usable, not just falsy."""

    def test_undefined_function_names_the_problem(self):
        result = validate_vrl("parse_nonexistent(.field)")
        assert result.error is not None
        assert "undefined function" in result.error

    def test_success_carries_no_error(self):
        result = validate_vrl('.level = "INFO"')
        assert result.output == "VRL syntax valid"
        assert result.error is None


def test_yaml_config_validation():
    """The VRL inside a Vector transform config compiles as a whole."""
    import yaml

    config_yaml = """
    sources:
      app:
        type: stdin

    transforms:
      process:
        type: remap
        inputs: ["app"]
        source: |
          .timestamp = now()
          .id = uuid_v4()
          .processed = true

          if .level == "ERROR" {
            .alert = true
          } else {
            .alert = false
          }

    sinks:
      output:
        type: console
        inputs: ["process"]
    """

    config = yaml.safe_load(config_yaml)
    vrl_source = config["transforms"]["process"]["source"]

    # The whole source, not line by line: an `if` block's lines do not
    # compile on their own, so checking them individually measures
    # nothing about the transform.
    assert_compiles(vrl_source)
