"""Run VRL's own upstream examples through this engine.

Every stdlib function ships `examples()` - runnable VRL WITH its expected
result, authored by the people who wrote the function. That is a far better
conformance corpus than anything written here would be, and it refreshes when
vrl does. tests/data/vrl_examples.json is a dump of it, regenerated with
build/vrl-examples-probe.

This complements test_function_coverage.py rather than repeating it: that one
proves each function EXISTS, this one proves it BEHAVES.
"""

import json
import re
from pathlib import Path

import pytest

from tests.bindings import require_bindings
from vector_vrl import execute_vrl, validate_vrl

require_bindings()

DATA = Path(__file__).parent.parent / "data"
EXAMPLES = json.loads((DATA / "vrl_examples.json").read_text(encoding="utf-8"))

# Examples upstream did not flag `skip` but which read a file that only exists
# in vrl's own repo. Vector 0.58.0 rejects this one identically - same E403,
# "Unable to open alias source file" - so excluding it costs no coverage.
NEEDS_UPSTREAM_FILES = ("alias_sources:",)


def _needs_upstream_files(example: dict) -> bool:
    return any(marker in example["source"] for marker in NEEDS_UPSTREAM_FILES)


# Examples whose program replaces the event with an array, one event per element,
# so their upstream value is the list of events rather than a return value.
SPLITS_THE_EVENT = ("unnest",)


def _gated() -> set[str]:
    """Functions the default build does not compile, per the coverage table."""
    out = set()
    for line in (
        (DATA / "vector_vrl_functions.tsv").read_text(encoding="utf-8").splitlines()
    ):
        if line.startswith("#") or not line.strip():
            continue
        name, status, *_ = line.split("\t")
        if status != "supported":
            out.add(name)
    return out


GATED = _gated()
RUNNABLE = [e for e in EXAMPLES if not e["skip"] and not _needs_upstream_files(e)]


def _normalise(value):
    """Compare structurally - nested values come back as JSON strings."""
    if isinstance(value, str):
        try:
            return json.loads(value)
        except ValueError:
            return value
    return value


def _seed(example: dict) -> str:
    return example["input"] or '{"__seed": 1}'


def _wrapped(source: str) -> str:
    """`source` as one block, so its last expression is what gets assigned."""
    return f".__result = if true {{\n{source}\n}}"


def _run(example: dict) -> tuple[str, object]:
    """Run one example. Returns (outcome, value).

    Wrapping the source in a block and assigning it is what makes its return
    value readable, since execute_vrl hands back the mutated event rather than
    the program's own result. A source that won't wrap runs bare and is checked
    for execution only.
    """
    source = example["source"]
    wrapped = _wrapped(source)

    if validate_vrl(wrapped).success:
        (result,) = execute_vrl(wrapped, [_seed(example)])
        if not result.ok:
            return "error", result.error
        return "value", result.events[0].get("__result")

    if not validate_vrl(source).success:
        return "compile_fail", validate_vrl(source).error

    (result,) = execute_vrl(source, [_seed(example)])
    if not result.ok:
        return "error", result.error
    return "ran", result.events


# Their input has no year, so the parser fills in the one on the clock.
YEAR_FROM_CLOCK = ("parse_klog", "parse_linux_authorization")
YEAR = re.compile(r"\d{4}(?=-\d\d-\d\dT)")
LITERAL = re.compile(r"[rst]'(.*)'", re.DOTALL)


def _without_year(value: object) -> object:
    """`value` with the year of every time masked."""
    if isinstance(value, str):
        return YEAR.sub("YYYY", value)
    if isinstance(value, list):
        return [_without_year(item) for item in value]
    if isinstance(value, dict):
        return {key: _without_year(item) for key, item in value.items()}
    return value


@pytest.fixture(autouse=True)
def _utc(monkeypatch):
    """Upstream reads a time written without a zone as UTC. VRL here uses the host's."""
    monkeypatch.setenv("TZ", "UTC")


def _matches(value: object, example: dict) -> bool:
    """Whether `value` is the example's `ok`: text, JSON or a `s'...'` literal."""
    ok = example["ok"]
    if literal := LITERAL.fullmatch(ok):
        ok = literal[1]
    got = _normalise(value)
    wants = [ok, _normalise(ok)]
    if example["function"] in YEAR_FROM_CLOCK:
        got = _without_year(got)
        wants = [_without_year(want) for want in wants]
    return str(value) == ok or any(want in (got, value) for want in wants)


@pytest.mark.parametrize(
    "example",
    RUNNABLE,
    ids=[f"{e['function']}-{i}" for i, e in enumerate(RUNNABLE)],
)
def test_upstream_example(example: dict):
    if example["function"] in SPLITS_THE_EVENT and example["err"] is None:
        (result,) = execute_vrl(example["source"], [_seed(example)])
        assert result.ok, result.error
        events = [
            {key: _normalise(value) for key, value in event.items()}
            for event in result.events
        ]
        assert events == json.loads(example["ok"])
        return

    outcome, value = _run(example)

    if example["function"] in GATED:
        assert outcome == "compile_fail", (
            f"{example['function']} is not in the default build, so its example "
            "should not compile"
        )
        return

    if example["err"] is not None:
        assert outcome in ("error", "compile_fail"), (
            f"upstream expects this to fail: {example['err']}"
        )
        return

    assert outcome != "compile_fail", f"upstream example does not compile: {value}"
    assert outcome != "error", f"upstream example errored at runtime: {value}"
    if outcome == "value" and example["deterministic"]:
        assert _matches(value, example), (
            f"gave {value!r}, upstream says {example['ok']!r}"
        )


def test_most_examples_can_be_checked_on_value():
    """A wrapper that stopped compiling would leave every value unchecked."""
    checked = [e for e in RUNNABLE if e["function"] not in GATED and e["err"] is None]
    wrapped = sum(validate_vrl(_wrapped(e["source"])).success for e in checked)

    assert wrapped > len(checked) * 0.75, f"{wrapped} of {len(checked)}"


def test_the_corpus_is_present_and_broad():
    """A truncated corpus would make every test above vacuous."""
    assert len(EXAMPLES) > 600, f"corpus looks truncated: {len(EXAMPLES)} examples"
    assert len({e["function"] for e in EXAMPLES}) > 195
