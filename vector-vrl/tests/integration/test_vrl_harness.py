"""In-process execution against a real `vector test` run of the same VRL.

A message that is a JSON object is parsed into the event's fields by
`execute_vrl`, where `vector test`'s `raw` input wraps it under `.message`, so
each case hands Vector the parsed fields through `log_fields`. The whole module
skips without the compiled extension.
"""

import json
from pathlib import Path

import pytest
import yaml

from tests.bindings import require_bindings

pytestmark = pytest.mark.integration

require_bindings()

from vector_vrl import execute_vrl  # noqa: E402


@pytest.mark.parametrize(
    ("vrl", "cases"),
    [
        pytest.param(
            ".level = upcase!(.level)\n.processed = true",
            [
                ({"level": "info"}, {"level": "INFO", "processed": True}),
                ({"level": "error"}, {"level": "ERROR", "processed": True}),
            ],
            id="basic_transform",
        ),
        pytest.param(
            ".user_id = to_int(.user) ?? 0",
            [
                ({"user": "123"}, {"user": "123", "user_id": 123}),
                ({"user": "x"}, {"user": "x", "user_id": 0}),
            ],
            id="field_operations",
        ),
    ],
)
def test_in_process_and_vector_give_the_same_event(vector_runner, tmp_path, vrl, cases):
    results = execute_vrl(vrl, [json.dumps(event) for event, _ in cases])

    assert [result.events for result in results] == [[out] for _, out in cases]
    for index, (event, out) in enumerate(cases):
        config = {
            "transforms": {"t": {"type": "remap", "inputs": [], "source": vrl}},
            "tests": [
                {
                    "name": f"case_{index}",
                    "input": {"insert_at": "t", "type": "log", "log_fields": event},
                    "outputs": [
                        {
                            "extract_from": "t",
                            "conditions": [
                                {
                                    "type": "vrl",
                                    "source": " && ".join(
                                        f".{key} == {json.dumps(value)}"
                                        for key, value in out.items()
                                    ),
                                }
                            ],
                        }
                    ],
                }
            ],
        }
        config_path = tmp_path / f"case_{index}.yaml"
        config_path.write_text(yaml.dump(config), encoding="utf-8")

        ran = vector_runner(["test", str(config_path)], Path(tmp_path))

        assert ran.returncode == 0, f"case_{index}:\n{ran.stdout}\n{ran.stderr}"
