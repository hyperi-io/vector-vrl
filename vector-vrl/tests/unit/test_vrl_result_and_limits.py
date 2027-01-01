"""Result shapes and limits: VrlResult, the per-input EventResult, and
get_vrl_performance's event-count cap.

No mocks - every case here executes the real compiled bindings.
"""

import gc
import json
import pickle
import subprocess
import sys
import threading
import time
import weakref

import pytest

from tests.bindings import require_bindings

require_bindings()

from vector_vrl._bindings import (  # noqa: E402
    EventResult,
    Vector,
    execute_vrl,
    execute_vrl_with_secrets,
    get_vrl_performance,
    validate_vrl,
)


def _run_python(script: str) -> subprocess.CompletedProcess[str]:
    """Run `script` in a fresh interpreter, so an abort fails one test, not the run."""
    return subprocess.run(
        [sys.executable, "-c", script],
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        timeout=300,
        check=False,
    )


class TestVrlResultImmutability:
    """VrlResult is documented as four read-only attributes."""

    @pytest.mark.parametrize("name", ["success", "output", "error", "error_type"])
    def test_an_attribute_is_read_only(self, name):
        result = validate_vrl(".x = 1")

        with pytest.raises(AttributeError):
            setattr(result, name, None)

    def test_repr_on_success(self):
        """repr() writes values as Rust does, `true` and `Some(...)`, and leaves out
        `error_type`."""
        ok = validate_vrl(".x = 1")
        assert (
            repr(ok)
            == 'VrlResult(success=true, output=Some("VRL syntax valid"), error=None)'
        )

    def test_repr_on_failure(self):
        bad = validate_vrl(".x = ")
        assert repr(bad).startswith("VrlResult(success=false, output=None, error=Some(")


class TestGetVrlPerformanceCap:
    """test_data.len() * iterations is capped at 1,000,000 (docs/reference-python-api.md)."""

    def test_exactly_at_the_cap_is_accepted(self):
        metrics = get_vrl_performance(
            ".processed = true", ['{"a":1}'], iterations=1_000_000
        )
        assert metrics["total_events"] == 1_000_000

    def test_one_past_the_cap_is_rejected(self):
        with pytest.raises(ValueError, match="1000001"):
            get_vrl_performance(".processed = true", ['{"a":1}'], iterations=1_000_001)

    def test_cap_is_the_product_not_either_factor_alone(self):
        """Neither factor alone is over the cap - only their product is."""
        with pytest.raises(ValueError, match="exceeds the 1000000 limit"):
            get_vrl_performance(".processed = true", ["{}"] * 2_000, iterations=1_000)

    def test_memory_does_not_grow_with_iterations(self):
        """1,000 iterations of a 2 MB event is 2 GB if the repeats are built up front."""
        result = _run_python(
            "import resource, sys\n"
            "from vector_vrl import get_vrl_performance\n"
            "get_vrl_performance('.y = 1', ['x' * 2_000_000], iterations=1_000)\n"
            "peak = resource.getrusage(resource.RUSAGE_SELF).ru_maxrss\n"
            "print(peak // (1024 * 1024) if sys.platform == 'darwin' else peak // 1024)\n"
        )
        assert result.returncode == 0, result.stderr
        assert int(result.stdout) < 500, (
            f"peak resident memory {result.stdout.strip()} MB"
        )


class TestEventsTheVrlEngineMustNotMangle:
    """Output a JSON-shaped result cannot hold fails the event instead of being rewritten."""

    def test_an_infinite_float_fails_its_event_instead_of_becoming_zero(self):
        events = ['{"message": "1e999"}', '{"message": "2.5"}']

        infinite, finite = execute_vrl(".x = parse_float!(.message)", events)

        assert not infinite.ok
        assert infinite.original == events[0]
        assert "`.x` is an infinite float" in (infinite.error or "")
        assert finite.events == [{"message": "2.5", "x": 2.5}]

    def test_an_infinite_float_counts_as_an_error_in_the_pipeline_stats(self):
        pipeline = Vector({})
        pipeline.initialize()

        pipeline.process_logs(
            ['{"message": "1e999"}', '{"message": "2.5"}'],
            ".x = parse_float!(.message)",
        )

        stats = pipeline.get_stats()
        assert (stats["events_processed"], stats["errors"]) == (1, 1)

    @pytest.mark.parametrize(
        ("vrl", "dots", "error"),
        [
            (". = unflatten(.)", 127, None),
            (". = unflatten(.)", 128, "unflatten: nests past the 128-level limit"),
            ('. = [{"w": unflatten(.)}]', 127, "field `[0]."),
        ],
        ids=["at_the_limit", "past_it", "in_an_array_element"],
    )
    def test_an_event_nested_past_128_levels_fails(self, vrl, dots, error):
        log = '{"' + "a." * dots + 'a": 1}'

        (result,) = execute_vrl(vrl, [log])

        assert result.ok is (error is None), result.error
        assert (error or "") in (result.error or "")

    def test_an_infinite_float_nested_in_the_event_is_found_too(self):
        (result,) = execute_vrl(
            '.n = {"a": [1.5, parse_float!("1e999")]}', ['{"message": "m"}']
        )

        assert "`.n.a[1]` is an infinite float" in (result.error or "")

    @pytest.mark.parametrize(
        ("vrl", "kind"),
        [('. = "value"', "string"), (". = 3", "integer"), (". = null", "null")],
        ids=["string", "integer", "null"],
    )
    def test_a_scalar_event_fails_instead_of_coming_back_empty(self, vrl, kind):
        pipeline = Vector({})
        pipeline.initialize()

        (result,) = pipeline.process_logs(['{"message": "m"}'], vrl)

        error = result.error or ""
        assert f"replaced the event with a value of type {kind}" in error
        stats = pipeline.get_stats()
        assert (stats["events_processed"], stats["errors"]) == (0, 1)

    @pytest.mark.parametrize(
        ("event", "outcome"),
        [
            ('{"id": 18446744073709551615}', "`.id` holds 18446744073709551615"),
            ('{"id": 9223372036854775807}', 9223372036854775807),
            ('{"id": -9223372036854775808}', -9223372036854775808),
        ],
        ids=["above_i64", "i64_max", "i64_min"],
    )
    def test_an_integer_is_kept_exactly_or_its_event_fails(self, event, outcome):
        (result,) = execute_vrl(".seen = true", [event])

        if isinstance(outcome, str):
            assert outcome in (result.error or "")
        else:
            assert result.events == [{"id": outcome, "seen": True}]


def _through_every_entry_point(vrl: str, logs: list[str]) -> list:
    """The results of `execute_vrl`, checked to match the other two entry points."""
    results = execute_vrl(vrl, logs)
    assert _initialized_vector().process_logs(logs, vrl) == results
    with_secrets = execute_vrl_with_secrets(vrl, logs)
    assert [(r.ok, r.events, r.error, r.original) for r in with_secrets] == [
        (r.ok, r.events, r.error, r.original) for r in results
    ]
    assert [r.secrets for r in results] == [None] * len(logs)
    assert [r.secrets for r in with_secrets] == [{}] * len(logs)
    return results


class TestEventResult:
    """One result per input, with the status apart from the event's own fields."""

    def test_an_event_with_its_own_status_fields_comes_back_whole(self):
        event = {"error": "disk full", "ok": False, "events": 3, "original": "x"}

        (result,) = _through_every_entry_point(".seen = true", [json.dumps(event)])

        assert (result.ok, result.error, result.original) == (True, None, None)
        assert result.events == [{**event, "seen": True}]

    @pytest.mark.parametrize(
        ("vrl", "events"),
        [
            (
                ". = unnest!(.list)",
                [
                    {"id": 7, "list": '{"a":1}'},
                    {"id": 7, "list": '{"a":2}'},
                ],
            ),
            (". = .list", [{"a": 1}, {"a": 2}]),
            (
                '. = [1, "two", null, [3]]',
                [
                    {"message": 1},
                    {"message": "two"},
                    {"message": None},
                    {"message": "[3]"},
                ],
            ),
            (". = []", []),
        ],
        ids=["unnest", "objects", "non_objects", "empty"],
    )
    def test_an_array_root_is_one_event_per_element(self, vrl, events):
        log = json.dumps({"id": 7, "list": [{"a": 1}, {"a": 2}]})

        (result,) = _through_every_entry_point(vrl, [log])

        assert (result.ok, result.error, result.original) == (True, None, None)
        assert result.events == events

    @pytest.mark.parametrize(
        ("vrl", "error"),
        [
            ("abort", "VRL aborted"),
            ('.seen = true\nabort "not wanted"', "not wanted"),
            ('. = [{"a": 1}, {"x": parse_float!("1e999")}]', "`[1].x`"),
        ],
        ids=["abort", "abort_with_message", "one_bad_element"],
    )
    def test_an_input_that_is_not_ok_has_no_events(self, vrl, error):
        log = '{"message": "m"}'

        (result,) = _through_every_entry_point(vrl, [log])

        assert (result.ok, result.events, result.original) == (False, [], log)
        assert error in result.error

    def test_results_keep_input_order_and_count_apart_from_events(self):
        logs = ['{"n": 2}', '{"n": "x"}', '{"n": 0}', '{"n": 1}']
        vrl = (
            "count = to_int!(.n)\n"
            'if count == 2 { . = [{"i": 1}, {"i": 2}, {"i": 3}] }\n'
            "if count == 0 { . = [] }"
        )
        pipeline = _initialized_vector()

        results = pipeline.process_logs(logs, vrl)

        assert [r.ok for r in results] == [True, False, True, True]
        assert [r.events for r in results] == [
            [{"i": 1}, {"i": 2}, {"i": 3}],
            [],
            [],
            [{"n": 1}],
        ]
        stats = pipeline.get_stats()
        assert stats["inputs"] == 4
        assert stats["events_processed"] == 3
        assert stats["errors"] == 1
        assert stats["events_emitted"] == 4

    @pytest.mark.parametrize("protocol", range(pickle.HIGHEST_PROTOCOL + 1))
    @pytest.mark.parametrize("vrl", [". = .", "abort"], ids=["ok", "failed"])
    @pytest.mark.parametrize(
        ("entry", "secrets"),
        [(execute_vrl, None), (execute_vrl_with_secrets, {"token": "hunter2"})],
        ids=["no_secrets", "with_secrets"],
    )
    def test_a_result_survives_pickling(self, entry, secrets, vrl, protocol):
        (result,) = entry(vrl, ['{"a": 1}'], {"token": "hunter2"})

        restored = pickle.loads(pickle.dumps(result, protocol))  # noqa: S301 - our own bytes

        assert restored == result
        assert restored.secrets == secrets

    def test_appending_to_events_leaves_the_result_as_it_was(self):
        (failed,) = execute_vrl("abort", ["{}"])
        mine: list = []
        built = EventResult(False, mine, "why")

        failed.events.append({"a": 1})
        mine.append({"a": 1})

        for result in (failed, built):
            assert result.events == []
            assert "events=[]" in repr(result)
            assert pickle.loads(pickle.dumps(result)) == result  # noqa: S301 - our own bytes

    @pytest.mark.parametrize(
        "other",
        [
            (True, [{"x": 2}], None, None, {"k": "v"}),
            (True, [{"x": 1}], None, "in", {"k": "v"}),
            (True, [{"x": 1}], None, None, {"k": "w"}),
            (True, [{"x": 1}], None, None, None),
            (False, [], "why", None, {"k": "v"}),
        ],
        ids=["events", "original", "a_secret", "no_secrets", "ok_and_error"],
    )
    def test_results_differ_when_any_part_differs(self, other):
        parts = (True, [{"x": 1}], None, None, {"k": "v"})

        assert EventResult(*parts) == EventResult(*parts)
        assert EventResult(*parts) != EventResult(*other)
        assert EventResult(False, [], "a") != EventResult(False, [], "b")
        assert EventResult(*parts) != {"x": 1}

    @pytest.mark.parametrize(
        "parts",
        [(True, [], "why"), (False, []), (False, [{"x": 1}], "why")],
        ids=["ok_with_an_error", "failed_with_no_error", "failed_with_events"],
    )
    def test_the_constructor_rejects_parts_that_disagree(self, parts):
        with pytest.raises(ValueError, match="an ok result has no error"):
            EventResult(*parts)

    def test_a_result_its_own_events_hold_is_collected(self):
        class Marker:
            pass

        marker = Marker()
        gone = weakref.ref(marker)
        (result,) = execute_vrl(".x = 1", ["{}"])
        result.events[0]["result"] = result
        result.events[0]["marker"] = marker

        del result, marker
        gc.collect()

        assert gone() is None

    @pytest.mark.parametrize("name", ["ok", "events", "error", "original", "secrets"])
    def test_an_attribute_is_read_only(self, name):
        (result,) = execute_vrl(".x = 1", ["{}"])

        with pytest.raises(AttributeError):
            setattr(result, name, None)

    def test_repr_shows_the_parts_and_hides_secret_values(self):
        (plain,) = execute_vrl(".x = 1", ["{}"])
        (secret,) = execute_vrl_with_secrets(".x = 1", ["{}"], {"token": "hunter2"})

        assert repr(plain) == (
            "EventResult(ok=True, events=[{'x': 1}], error=None, original=None)"
        )
        assert repr(secret) == (
            "EventResult(ok=True, events=[{'x': 1}], error=None, original=None,"
            " secrets={'token': '[CREDENTIAL_FIELD_REDACTED]'})"
        )


ENTRY_POINTS = [execute_vrl, execute_vrl_with_secrets]


class TestEventSecrets:
    """The secret store goes in through both entry points and stays per input."""

    @pytest.mark.parametrize("entry", ENTRY_POINTS)
    def test_a_program_reads_a_seeded_secret(self, entry):
        (result,) = entry('.k = get_secret("api")', ["{}"], {"api": "abc123"})

        assert result.events == [{"k": "abc123"}]

    def test_each_input_has_its_own_store_even_when_it_aborts(self):
        vrl = (
            'if .n == 1 { set_secret("added", "yes") } '
            'else { remove_secret("seed") }\n'
            '.seen = get_secret("added")\n'
            'if .n == 3 { set_secret("kept", "v")\n abort }'
        )
        logs = ['{"n": 1}', '{"n": 2}', '{"n": 3}']

        results = execute_vrl_with_secrets(vrl, logs, {"seed": "s"})

        assert [r.ok for r in results] == [True, True, False]
        assert [r.secrets for r in results] == [
            {"seed": "s", "added": "yes"},
            {},
            {"kept": "v"},
        ]
        assert [r.events for r in results] == [
            [{"n": 1, "seen": "yes"}],
            [{"n": 2, "seen": None}],
            [],
        ]

    @pytest.mark.parametrize("entry", ENTRY_POINTS)
    @pytest.mark.parametrize(
        ("vrl", "value"),
        [
            ('.n = to_int!(get_secret("k"))', "hunter2"),
            ('v = get_secret("k"); remove_secret("k"); .n = to_int!(v)', "hunter2"),
            (
                'set_secret("new", "swordfish"); v = get_secret("new");'
                ' remove_secret("new"); .n = to_int!(v)',
                "swordfish",
            ),
            (
                'set_secret("k", "swordfish"); v = get_secret("k");'
                ' set_secret("k", "next"); .n = to_int!(v)',
                "swordfish",
            ),
        ],
        ids=["seeded", "seeded_then_removed", "set_then_removed", "set_then_replaced"],
    )
    def test_a_runtime_error_masks_the_secret_it_quotes(self, entry, vrl, value):
        (result,) = entry(vrl, ["{}"], {"k": "hunter2"})

        assert not result.ok
        assert value not in (result.error or "")
        assert "[CREDENTIAL_FIELD_REDACTED]" in (result.error or "")

    @pytest.mark.parametrize("control", ["\x00", "\x08", "\x0c", "\x1b", "\xa0\t"])
    def test_a_secret_a_json_error_escapes_is_masked(self, control: str):
        vrl = 'assert!(false, message: encode_json(get_secret("k")))'

        (result,) = execute_vrl(vrl, ["{}"], {"k": f"left{control}right"})

        assert "left" not in (result.error or "")
        assert "[CREDENTIAL_FIELD_REDACTED]" in (result.error or "")


def _ticks_of_another_thread(call) -> tuple[float, int]:
    """Run `call` while a second thread ticks every millisecond.

    Returns the call's duration and the ticks landed inside it. A call holding
    the GIL lets none but the odd one at its edges through.
    """
    ticks: list[float] = []
    stop = threading.Event()

    def tick() -> None:
        while not stop.is_set():
            ticks.append(time.perf_counter())
            time.sleep(0.001)

    ticker = threading.Thread(target=tick)
    ticker.start()
    try:
        time.sleep(0.01)
        start = time.perf_counter()
        call()
        end = time.perf_counter()
    finally:
        stop.set()
        ticker.join()
    return end - start, sum(start < t < end for t in ticks)


def _chain(depth: int) -> str:
    return ".x = " + "1 + " * depth + "1"


def _initialized_vector() -> Vector:
    pipeline = Vector({})
    pipeline.initialize()
    return pipeline


class TestGilRelease:
    """Compiling and running VRL leaves the GIL free for other Python threads."""

    @pytest.mark.parametrize(
        "make_call",
        [
            pytest.param(
                # The program grows with size, not the event count, so a fast runner stays under the event cap.
                lambda size: (
                    lambda: get_vrl_performance(
                        _chain(size), ['{"a":1}'], iterations=200
                    )
                ),
                id="get_vrl_performance",
            ),
            pytest.param(
                lambda size: lambda: validate_vrl(_chain(size)), id="validate_vrl"
            ),
            pytest.param(
                lambda size: lambda: execute_vrl(_chain(size), ["{}"]),
                id="execute_vrl",
            ),
            pytest.param(
                lambda size: lambda: execute_vrl_with_secrets(_chain(size), ["{}"]),
                id="execute_vrl_with_secrets",
            ),
            pytest.param(
                lambda size: (
                    lambda: _initialized_vector().process_logs(["{}"], _chain(size))
                ),
                id="process_logs",
            ),
        ],
    )
    def test_another_thread_keeps_running_during_the_call(self, make_call):
        size = 100
        duration, ticks = _ticks_of_another_thread(make_call(size))
        while duration < 0.2 and size < 4000:
            size *= 2
            duration, ticks = _ticks_of_another_thread(make_call(size))

        assert duration >= 0.2, f"size {size} still ran in {duration:.3f}s"
        assert ticks >= 5, f"another thread ticked {ticks} times in {duration:.3f}s"

    def test_threads_sharing_one_pipeline_all_land_in_its_stats(self):
        pipeline = _initialized_vector()
        failures: list[BaseException] = []

        def work() -> None:
            try:
                for _ in range(20):
                    pipeline.process_logs(['{"a": 1}', "plain"], _chain(50))
            except BaseException as error:  # noqa: BLE001 -- reported below
                failures.append(error)

        workers = [threading.Thread(target=work) for _ in range(4)]
        for worker in workers:
            worker.start()
        for worker in workers:
            worker.join()

        assert failures == []
        stats = pipeline.get_stats()
        assert (stats["events_processed"], stats["errors"]) == (160, 0)
        assert stats["bytes_processed"] == 4 * 20 * (len('{"a": 1}') + len("plain"))

    def test_a_batch_that_spans_initialize_stays_out_of_the_new_run(self):
        pipeline = _initialized_vector()
        entered = threading.Event()

        def batch() -> None:
            entered.set()
            pipeline.process_logs(["{}"] * 200_000, ".x = 1")

        # With no forced switch, this thread next runs once the batch has
        # released the GIL, which it does after it has read its run.
        interval = sys.getswitchinterval()
        sys.setswitchinterval(60)
        try:
            worker = threading.Thread(target=batch)
            worker.start()
            entered.wait()
            pipeline.initialize()
        finally:
            sys.setswitchinterval(interval)

        assert worker.is_alive(), "the batch finished before initialize ran"
        worker.join()
        assert pipeline.get_stats()["inputs"] == 0


class TestCallerStack:
    """Compiling must not depend on how much stack the calling thread has."""

    @pytest.mark.parametrize(
        "vrl",
        ["1 + " * 300 + "1", "!" * 300 + "true", "true && " * 300 + "true"],
        ids=["sum", "not", "and"],
    )
    def test_an_operator_chain_compiles_on_a_small_thread(self, vrl: str):
        """None of these nests a bracket, so the 64-level bracket limit lets them through."""
        result = _run_python(
            "import threading\n"
            "from vector_vrl import execute_vrl, validate_vrl\n"
            "threading.stack_size(256 * 1024)\n"
            "outcome = []\n"
            "def work():\n"
            f"    source = '.x = ' + {vrl!r}\n"
            "    outcome.append(validate_vrl(source).success)\n"
            "    outcome.append('x' in execute_vrl(source, ['{}'])[0].events[0])\n"
            "thread = threading.Thread(target=work)\n"
            "thread.start()\n"
            "thread.join()\n"
            "assert outcome == [True, True], outcome\n"
        )
        assert result.returncode == 0, result.stderr
