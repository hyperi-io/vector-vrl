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


def one_event_each(vrl_code: str, logs: list[str]) -> list[dict]:
    """The event each input came out as, failing on any input that is not ok."""
    from vector_vrl import execute_vrl

    results = execute_vrl(vrl_code, logs)
    failed = [result.error for result in results if not result.ok]
    assert not failed, failed
    events = []
    for result in results:
        (event,) = result.events
        events.append(event)
    return events
