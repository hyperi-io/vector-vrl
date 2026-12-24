"""Minimal end-to-end example of vector_vrl's real public API.

Everything here is synchronous and in-process - there is no streaming
pipeline, no `.start()`/`.send()`/`.stop()` lifecycle, and no `vector`
top-level module. The three entry points below come from the compiled
extension. README.md and docs/reference-python-api.md have the full reference.
"""

import json

from vector_vrl import Vector, execute_vrl, validate_vrl

vrl = """
parsed, err = parse_json(.message)
if err == null {
    .level = parsed.level
}
"""

# validate_vrl compiles without running - use it to lint VRL before shipping it.
check = validate_vrl(vrl)
print("VRL compiles:", check.success)

# execute_vrl compiles once, then runs it over every string in the input list.
# Each input gets one result: its events, or the error that stopped it.
events = [json.dumps({"message": json.dumps({"level": "info"})})]
for result in execute_vrl(vrl, events):
    print("execute_vrl:", result.events if result.ok else result.error)

# Vector is a batch runner over the same compiler - initialize() first.
pipeline = Vector({})
pipeline.initialize()
results = pipeline.process_logs(['{"level":"info"}'], ".level = upcase!(.level)")
print("Vector.process_logs:", results)
print("Vector.get_stats:", pipeline.get_stats())
