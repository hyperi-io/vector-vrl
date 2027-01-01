"""The fixture programs in tests/vrl/, run in-process through the compiled bindings.

Each row pins what one input comes out as. A nested value comes back as JSON
text, so a row lists it decoded.
"""

import hashlib
import json
from pathlib import Path

import pytest

from tests.bindings import one_event_each, require_bindings

require_bindings()

from vector_vrl import execute_vrl  # noqa: E402

PROGRAMS = Path(__file__).parent.parent / "vrl"

ACCESS = '{} - user1 [01/Jan/2025:00:00:00 +0000] "{} {} HTTP/1.1" {} 1234'.format


def _decoded(value):
    if isinstance(value, str) and value.startswith(("{", "[")):
        return json.loads(value)
    return value


CASES = [
    pytest.param(
        "basic_transforms",
        {
            "level": "info",
            "message": "  test log  ",
            "timestamp": "2025-01-01T00:00:00Z",
        },
        {
            "level": "INFO",
            "severity_number": 6,
            "is_problem": False,
            "message": "test log",
            "message_length": 8,
            "timestamp": "2025-01-01T00:00:00Z",
        },
        id="basic_info",
    ),
    pytest.param(
        "basic_transforms",
        {"level": "error", "message": "down", "timestamp": "not a time"},
        {
            "level": "ERROR",
            "severity_number": 3,
            "is_problem": True,
            "timestamp_source": "ingest",
        },
        id="basic_error_with_a_bad_timestamp",
    ),
    pytest.param(
        "complex_routing",
        {"level": "ERROR", "service": "api"},
        {"route": "alerts", "retention_days": 90, "partition_key": "api/high"},
        id="route_user_facing_error",
    ),
    pytest.param(
        "complex_routing",
        {"level": "ERROR", "service": "db"},
        {"route": "errors", "retention_days": 30, "user_facing": False},
        id="route_internal_error",
    ),
    pytest.param(
        "complex_routing",
        {"level": "warn", "service": "cache"},
        {"route": "warnings", "retention_days": 14, "level": "WARN"},
        id="route_warning",
    ),
    pytest.param(
        "complex_routing",
        {"level": "DEBUG", "service": "cache"},
        {"route": "archive", "sample_rate": 0.1},
        id="route_chatter",
    ),
    pytest.param(
        "complex_routing",
        {"level": "INFO", "service": "db"},
        {"route": "default", "retention_days": 7},
        id="route_default",
    ),
    pytest.param(
        "data_enrichment",
        {"user_id": 123, "action": "Login", "ip": "192.168.1.100"},
        {
            "action": "login",
            "retention_days": 365,
            "enrichment": {
                "action_category": "authentication",
                "is_sensitive": True,
                "network_zone": "internal",
                "source": "data_enrichment_v1",
                "user_bucket": 3,
            },
        },
        id="enrich_internal_login",
    ),
    pytest.param(
        "data_enrichment",
        {"user_id": "7", "action": "view", "ip": "8.8.8.8"},
        {
            "user_id": 7,
            "retention_days": 30,
            "enrichment": {
                "action_category": "browse",
                "is_sensitive": False,
                "network_zone": "external",
                "source": "data_enrichment_v1",
                "user_bucket": 7,
            },
        },
        id="enrich_external_view",
    ),
    pytest.param(
        "error_handling",
        {
            "json_data": '{"level": "info"}',
            "log_line": "2025-01-01T00:00:00 INFO Test message",
        },
        {
            "level": "INFO",
            "decoded": {"level": "info"},
            "error_handling": {
                "error_count": 0,
                "errors": [],
                "handler": "error_handling_v1",
                "ok": True,
            },
        },
        id="errors_none",
    ),
    pytest.param(
        "error_handling",
        {"json_data": "invalid json{", "log_line": "ERROR: Failed"},
        {"level": "ERROR", "json_data_valid": False},
        id="errors_bad_json",
    ),
    pytest.param(
        "error_handling",
        {"status_code_str": "503"},
        {"status_code": 503, "status_class": "server_error", "level": "UNKNOWN"},
        id="errors_numeric_string",
    ),
    pytest.param(
        "error_handling",
        {"status_code_str": "not_a_number"},
        {"status_code": None, "level": "UNKNOWN"},
        id="errors_bad_number",
    ),
    pytest.param(
        "log_parsing",
        {"raw_log": ACCESS("192.168.1.100", "GET", "/api/v1/users", 200)},
        {
            "parsed": True,
            "client_ip": "192.168.1.100",
            "request_method": "GET",
            "request_path": "/api/v1/users",
            "status_code": 200,
            "response_bytes": 1234,
            "status_class": "success",
            "severity": "info",
        },
        id="access_log_success",
    ),
    pytest.param(
        "log_parsing",
        {"raw_log": ACCESS("10.0.0.1", "POST", "/data", 503)},
        {"status_class": "server_error", "severity": "error"},
        id="access_log_server_error",
    ),
    pytest.param(
        "log_parsing",
        {"raw_log": "not an access log"},
        {"parsed": False, "log_type": "unparsed", "raw_log": "not an access log"},
        id="access_log_unparsed",
    ),
    pytest.param(
        "metrics_extraction",
        {"duration_ms": 150, "status_code": 200, "request_count": 100},
        {
            "metric_name": "http_request_duration",
            "metrics": {
                "duration_seconds": 0.15,
                "error_count": 0,
                "extractor": "metrics_extraction_v1",
                "is_error": False,
                "latency_bucket": "le_500ms",
                "outcome": "success",
                "request_count": 100,
                "slo_met": True,
            },
        },
        id="metrics_within_slo",
    ),
    pytest.param(
        "metrics_extraction",
        {"duration_ms": 1500, "status_code": 500, "request_count": 50},
        {
            "metrics": {
                "duration_seconds": 1.5,
                "error_count": 50,
                "extractor": "metrics_extraction_v1",
                "is_error": True,
                "latency_bucket": "gt_1s",
                "outcome": "server_error",
                "request_count": 50,
                "slo_met": False,
            },
        },
        id="metrics_server_error",
    ),
    pytest.param(
        "vector_0_49_features",
        {"data": {"nested": {"value": 123}}},
        {
            "deep_value": 123,
            "data_keys": ["nested"],
            "data_flat": {"nested.value": 123},
            "compacted": {"kept": "value"},
            "feature_count": 6,
        },
        id="collection_helpers_on_an_object",
    ),
    pytest.param(
        "vector_0_49_features",
        {"array": [1, 2, 2, 4]},
        {
            "array_length": 4,
            "array_unique": [1, 2, 4],
            "array_evens": [2, 2, 4],
            "array_doubled": [2, 4, 4, 8],
            "feature_count": 6,
        },
        id="collection_helpers_on_an_array",
    ),
]


@pytest.mark.parametrize(("program", "event", "expected"), CASES)
def test_a_fixture_program_gives_the_expected_event(program, event, expected):
    vrl = (PROGRAMS / f"{program}.vrl").read_text(encoding="utf-8")

    (out,) = one_event_each(vrl, [json.dumps(event)])

    assert expected.keys() <= out.keys()
    assert {key: _decoded(out[key]) for key in expected} == expected
    if program == "vector_0_49_features":
        assert out["fingerprint"] == hashlib.sha256(out["encoded"].encode()).hexdigest()


@pytest.mark.parametrize(
    ("message", "verdicts"),
    [
        pytest.param(
            "SELECT * FROM users WHERE id=1 UNION SELECT password",
            {"sql_injection_detected": True, "xss_detected": False},
            id="sql_injection",
        ),
        pytest.param(
            "<script>alert(1)</script>",
            {"sql_injection_detected": False, "xss_detected": True},
            id="cross_site_scripting",
        ),
        pytest.param(
            "Normal log message",
            {"threat_score": 0, "action": "allow"},
            id="benign",
        ),
    ],
)
def test_security_filtering_gives_each_message_its_verdict(message, verdicts):
    vrl = (PROGRAMS / "security_filtering.vrl").read_text(encoding="utf-8")

    (out,) = one_event_each(vrl, [json.dumps({"message": message})])

    security = json.loads(out["security"])
    assert {key: security[key] for key in verdicts} == verdicts
    assert out["threat_detected"] is (security["threat_score"] > 0)


@pytest.mark.parametrize(
    "log",
    [
        "not valid json {",
        '{"incomplete": ',
        "Unicode: \u2764\ufe0f \U0001f600",
        "Quotes: \"test\" 'test'",
        "Newlines:\nand\ttabs",
        "x" * 10000,
    ],
    ids=["brace_text", "cut_off_json", "unicode", "quotes", "control", "large"],
)
def test_a_line_that_is_not_a_json_object_becomes_the_message(log):
    (out,) = one_event_each(".processed = true\n.size = length!(.message)", [log])

    # VRL counts a string's bytes.
    assert out == {"message": log, "processed": True, "size": len(log.encode())}


def test_string_functions_on_a_json_field():
    vrl = ".up = upcase!(.text)\n.down = downcase!(.text)\n.n = length!(.text)"

    (out,) = one_event_each(vrl, ['{"text": "Hello World"}'])

    assert (out["up"], out["down"], out["n"]) == ("HELLO WORLD", "hello world", 11)


def test_no_input_gives_no_result():
    assert execute_vrl(".processed = true", []) == []
