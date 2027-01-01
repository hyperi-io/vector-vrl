"""Remap programs run through the real `vector vrl` one-shot subcommand.

One pass per case, so no daemon has to be stopped.
"""

import json
from pathlib import Path

import pytest

# The first of the leading three tokens that is an IPv4 address.
FIRST_IP = """
parts = split(string!(.message), " ")
.ip_found = false
if length(parts) > 0 && is_ipv4(string!(parts[0])) {
    .ip_address = parts[0]
    .ip_found = true
}
if !.ip_found && length(parts) > 1 && is_ipv4(string!(parts[1])) {
    .ip_address = parts[1]
    .ip_found = true
}
if !.ip_found && length(parts) > 2 && is_ipv4(string!(parts[2])) {
    .ip_address = parts[2]
    .ip_found = true
}
"""


@pytest.mark.parametrize(
    ("program", "message", "added"),
    [
        pytest.param(".", "test message", {}, id="unchanged"),
        pytest.param(
            '.status = "processed"\n.copy = .message',
            "hello world",
            {"status": "processed", "copy": "hello world"},
            id="assignment",
        ),
        pytest.param(
            '.first_word = split(string!(.message), " ")[0]',
            "hello world test",
            {"first_word": "hello"},
            id="split",
        ),
        pytest.param(
            # --print-object writes a timestamp as `t'...'`, which is not JSON.
            ".year = format_timestamp!(t'2025-01-02T00:00:00Z', \"%Y\")",
            "log entry",
            {"year": "2025"},
            id="timestamp",
        ),
        pytest.param(
            FIRST_IP,
            "10.0.0.1 logged in",
            {"ip_found": True, "ip_address": "10.0.0.1"},
            id="ip_first",
        ),
        pytest.param(
            FIRST_IP,
            "from 10.0.0.2 today",
            {"ip_found": True, "ip_address": "10.0.0.2"},
            id="ip_second",
        ),
        pytest.param(
            FIRST_IP,
            "Client IP: 192.168.1.100",
            {"ip_found": True, "ip_address": "192.168.1.100"},
            id="ip_third",
        ),
        pytest.param(FIRST_IP, "no address here", {"ip_found": False}, id="no_ip"),
    ],
)
def test_vector_vrl_prints_the_remapped_event(
    vector_runner, tmp_path: Path, program: str, message: str, added: dict
) -> None:
    input_file = tmp_path / "input.ndjson"
    input_file.write_text(json.dumps({"message": message}) + "\n", encoding="utf-8")
    program_file = tmp_path / "program.vrl"
    program_file.write_text(program, encoding="utf-8")

    result = vector_runner(
        [
            "vrl",
            "--input",
            str(input_file),
            "--program",
            str(program_file),
            "--print-object",
        ],
        tmp_path,
    )

    assert result.returncode == 0, result.stderr
    # Vector's startup log line shares stdout with the event.
    printed = [
        json.loads(line)
        for line in result.stdout.splitlines()
        if line.strip().startswith("{")
    ]
    assert printed == [{"message": message, **added}]
