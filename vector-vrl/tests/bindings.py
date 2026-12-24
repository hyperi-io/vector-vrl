"""The rule for a test that needs the compiled extension."""

import os

import pytest


def require_bindings() -> None:
    """Skip without the compiled extension, or fail where $CI is set.

    A call at module level covers the whole module.
    """
    try:
        import vector_vrl._bindings  # noqa: F401
    except ImportError as error:
        reason = (
            "compiled bindings do not import - run `maturin develop --release` "
            f"in vector-vrl/: {error}"
        )
        if os.environ.get("CI"):
            pytest.fail(reason, pytrace=False)
        pytest.skip(reason, allow_module_level=True)
