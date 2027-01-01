# Reference: Python API

Everything the compiled extension exposes. Signatures are from
`vector-bindings/src/lib.rs`, behaviour is what the bindings actually do
when called.

Two import paths, same objects:

```python
from vector_vrl import execute_vrl, validate_vrl, get_vrl_performance, EventResult, Vector, VrlResult
from vector_vrl._bindings import execute_vrl   # equivalent
```

`vector-vrl/src/vector_vrl/__init__.py` re-exports from `._bindings`, and failing that installs stubs that raise `ImportError` on call. Check which you got:

```python
import vector_vrl
vector_vrl.get_bindings_info()
# {'available': True, 'source': 'bundled', 'version': <the package version>, 'bundled': True}
```

`source` is `bundled` or `none`.

Every call that compiles or runs VRL releases the GIL while the VRL compiles and runs, so other Python threads keep running. Converting the Python arguments and building the returned results hold it. Several threads may share one `Vector`: each `process_logs` call adds its counts to `get_stats()`.

## execute_vrl

```python
execute_vrl(vrl_code: str, input_data: list[str], secrets: dict[str, str] | None = None) -> list[EventResult]
```

Compiles `vrl_code` once, then runs it over every string in `input_data`. Returns one [`EventResult`](#eventresult) per input, in input order. An empty input list returns an empty list.

`secrets` seeds every event's secret store before the program runs - see
[Event secrets](#event-secrets). Omit it and each event starts with none.

Raises `ValueError` if the VRL does not compile - that is a whole-batch
failure, because compilation happens before any event is touched. Runtime
errors are per-event and do not raise, see below.

```python
>>> execute_vrl('.level = upcase!(.level)', ['{"level": "info"}'])
[EventResult(ok=True, events=[{'level': 'INFO'}], error=None, original=None)]
```

### How input is parsed

If the string starts with `{`, after any leading whitespace, it is parsed as JSON. Anything else, and any string that starts with `{` but fails to parse, is wrapped as `{"message": <the raw string>}`.

```python
>>> execute_vrl('.seen = true', ['hello world'])[0].events
[{'message': 'hello world', 'seen': True}]
>>> execute_vrl('.seen = true', ['{not json'])[0].events
[{'message': '{not json', 'seen': True}]
```

There is no way to tell "this was plain text" from "this was JSON with a
message field" in the output. If that distinction matters, tag it in your
VRL.

## EventResult

What one input came out as. `execute_vrl`, `execute_vrl_with_secrets` and `Vector.process_logs` each return a list of them, one per input.

| Attribute | Type | `ok` result | Failed or aborted |
|---|---|---|---|
| `ok` | `bool` | `True` | `False` |
| `events` | `list[dict]` | the events the program left | `[]` |
| `error` | `str \| None` | `None` | why it stopped |
| `original` | `str \| None` | `None` | the input string |
| `secrets` | `dict[str, str] \| None` | set by `execute_vrl_with_secrets` alone | the same |

The status sits beside the events, never among their fields, so an event with an `error` or `ok` field of its own comes back whole. The attributes are read-only, two results are equal when all five match, and a result can be pickled. `repr()` hides the values in `secrets`. A value the program copied into an event still shows there, and a pickle holds every value in the clear.

`events` is a fresh list on each read, so appending to it leaves the result as it was. `EventResult(ok, events, error=None, original=None, secrets=None)` builds one, and raises `ValueError` for an `ok` result with an error, or a failed one with no error or with events.

### The events

Each event is a dict of the event's top-level fields after the program ran. The program's return value is discarded.

A time written without a zone is read in the host's local zone, so `parse_nginx_log` and the other parsers give a different timestamp on a host that isn't on UTC. Set `TZ=UTC` in the process to read such times as UTC.

Scalars arrive as native Python types. Nested objects and arrays arrive as
JSON STRINGS, not as dicts and lists:

```python
>>> r = execute_vrl('.obj = {"a": 1}\n.arr = [1,2]\n.n = 3\n.f = 1.5\n.b = true\n.nul = null', ['{"x":1}'])
>>> r[0].events
[{'arr': '[1,2]', 'b': True, 'f': 1.5, 'n': 3, 'nul': None, 'obj': '{"a":1}', 'x': 1}]
```

`json.loads` them yourself if you need the structure. A timestamp comes back as Vector writes it, an RFC 3339 string in UTC such as `2025-01-01T00:00:00Z`, with three, six or nine decimals where it has a fraction. A regex comes back as its pattern.

### Array roots

A program that sets the whole event to an array makes one event per element, as Vector's `remap` does. An element that isn't an object becomes the `message` field of its own event. An empty array gives an `ok` result with no events.

```python
>>> execute_vrl('. = unnest!(.messages)', ['{"host":"a","messages":["one","two"]}'])[0].events
[{'host': 'a', 'messages': 'one'}, {'host': 'a', 'messages': 'two'}]
>>> execute_vrl('. = [1, "two"]', ['{}'])[0].events
[{'message': 1}, {'message': 'two'}]
```

### Failures and aborts

A runtime error doesn't raise. That input's result has `ok` False and no events:

```python
>>> execute_vrl('.p = parse_json!(.message)', ['{"message":"nope"}'])[0]
EventResult(ok=False, events=[], error='VRL error: function call error for "parse_json" at (5:26): unable to parse json: ...', original='{"message":"nope"}')
```

A program that runs `abort` gives `ok` False and no events too, with `error` starting `VRL aborted`. No event comes back, which is what Vector's `remap` does by default (`drop_on_abort`). To pass an aborted input on instead, use its `original`. Vector passes an event on after a runtime error by default (`drop_on_error` false), and `original` is how to do that too.

These also fail the input, with `error` naming the cause:

- A float that is infinite (`parse_float!("1e999")`), because it has no JSON form. The error names the field (``field `.x` is an infinite float``).
- An event that nests arrays and objects more than 128 levels deep, the event
  itself being level 1, as `. = [{"w": unflatten(.)}]` makes of a key with 127
  dots. The error names the first field past the limit (``field `[0].w.a...`
  nests past the 128-level limit for an event``). Converting it would recurse once
  per level on the calling thread and could overflow that thread's stack.
- A program that sets the whole event to something other than an object or an array (`. = "text"`, `. = 3`). The error names the type it was set to.
- A stdlib function that panics on an event's value. `error` starts `VRL panicked`, and the program can't handle it with `??` or an error binding.
- An input integer above `9223372036854775807` (`i64::MAX`) does not fit VRL's
  integer. The error names the field instead of rounding it to a float. An
  integer past `18446744073709551615` is parsed as a float before VRL sees it,
  so that range still arrives rounded.

Where an array root has one element that hits the float or nesting limit, the whole input fails and the error names the element (``field `[1].x` ``).

## Event secrets

Vector attaches a secret store to every event, separate from the event's
fields, and three VRL functions read and write it. All three are compiled in
on every build:

| VRL | Behaviour |
|---|---|
| `get_secret(key)` | The secret's value, or `null` when it is not set. Infallible - no `!` needed |
| `set_secret(key, secret)` | Stores it, replacing any value under that key. Returns `null` |
| `remove_secret(key)` | Drops it. Removing a key that is not set is not an error |

These match the semantics of Vector 0.58.0's functions. Secrets are a separate channel, and reach the event dict only where the program copies one into a field. A runtime error that quotes a secret's value, as `to_int!(get_secret("k"))` does, has `[CREDENTIAL_FIELD_REDACTED]` in its place, whether or not the program has since removed or replaced it. Masking covers each secret whole, and each line of a multi-line one that has 4 bytes or more. An error that quotes any other part of a secret isn't recognised, and nor is a value the program changed first, by changing its case or slicing it.

```python
>>> execute_vrl('.k = get_secret("api_key")', ['{"x":1}'], {"api_key": "abc123"})[0].events
[{'k': 'abc123', 'x': 1}]
```

### execute_vrl_with_secrets

```python
execute_vrl_with_secrets(vrl_code: str, input_data: list[str], secrets: dict[str, str] | None = None) -> list[EventResult]
```

The same execution as `execute_vrl`, with each result's `secrets` set to the input's secret store after the program ran.

```python
>>> r = execute_vrl_with_secrets('set_secret("token", "s3cr3t")', ['{"x":1}'])[0]
>>> r.events, r.secrets
([{'x': 1}], {'token': 's3cr3t'})
```

Secrets are PER EVENT. Every input starts from the same `secrets` argument,
so one event's `set_secret` is invisible to the next:

```python
>>> results = execute_vrl_with_secrets(
...     'if .n == 1 { set_secret("leak", "yes") }\n.seen = get_secret("leak")',
...     ['{"n":1}', '{"n":2}'],
... )
>>> [(r.events, r.secrets) for r in results]
[([{'n': 1, 'seen': 'yes'}], {'leak': 'yes'}), ([{'n': 2, 'seen': None}], {})]
```

An input that fails or aborts still reports its secrets, as they stood when it stopped.

`Vector.process_logs` has no secrets surface: it seeds an empty store and
discards whatever the program left behind.

## validate_vrl

```python
validate_vrl(vrl_code: str) -> VrlResult
```

Compiles without running. Never raises for bad VRL - the failure is in the
returned object. Use it to lint VRL before you ship it.

```python
>>> validate_vrl('.level = upcase!(.level)').success
True
>>> r = validate_vrl('.a = ')
>>> r.success, r.error, r.error_type
(False, 'syntax error', 'compilation_error')
```

## VrlResult

Four read-only attributes:

| Attribute | Type | On success | On failure |
|---|---|---|---|
| `success` | `bool` | `True` | `False` |
| `output` | `str \| None` | `"VRL syntax valid"` | `None` |
| `error` | `str \| None` | `None` | compiler message |
| `error_type` | `str \| None` | `None` | `"compilation_error"` |

`repr()` shows `success`, `output` and `error`, and leaves out `error_type`, which `success` already settles. It writes the values as Rust does, not as Python does: lowercase `true`/`false`, and `Some("...")` or `None`.

```python
>>> repr(validate_vrl('.level = upcase!(.level)'))
'VrlResult(success=true, output=Some("VRL syntax valid"), error=None)'
```

`validate_vrl` is the one function that returns it. `execute_vrl` returns [`EventResult`](#eventresult).

## get_vrl_performance

```python
get_vrl_performance(vrl_code: str, test_data: list[str], iterations: int | None = None) -> dict
```

Cycles `test_data` `iterations` times and times the lot. `iterations`
defaults to 100.

```python
>>> m = get_vrl_performance('.a = 1', ['{"x":1}'], iterations=10)
>>> sorted(m)
['events_per_second', 'processing_time_seconds', 'thg_score', 'total_events']
```

`total_events` is `len(test_data) * iterations`. `thg_score` is
`events_per_second` clamped to a 1000 ceiling - it is not an independent
measurement, so two runs above 1000 eps score identically.

`len(test_data) * iterations` is capped at 1,000,000. Over that, `ValueError`.
Both inputs are caller-controlled, which is why the cap exists. Events run one
at a time, so memory stays at one event however many iterations are asked for,
and the timing covers compiling and running the VRL but not building the
Python results.

This measures the in-process runtime and nothing else. It does not compare
against the `vector` binary.

## Enrichment tables

Vector's two enrichment functions, `get_enrichment_table_record` and
`find_enrichment_table_records`, are compiled in on every build. VRL names a
table by a literal key, never a path. The path is handed over from Python.

### register_enrichment_table

```python
register_enrichment_table(name: str, kind: str, path: str, delimiter: str | None = None) -> None
```

Loads the file at `path` and registers it under `name`. `kind` is `file`, a CSV with a header first row, or `geoip`, a GeoIP2/GeoLite2 `.mmdb`. `delimiter` applies to `file` tables, defaults to `,`, and must be one ASCII character. Registering a name again replaces that table.

The file is read here, so a bad table raises `ValueError` at registration rather than at VRL runtime: an unknown `kind`, an empty `name`, a delimiter longer than one character, an unreadable file, or a CSV row with the wrong number of fields.

```python
>>> register_enrichment_table("users", "file", "users.csv")
>>> execute_vrl('. = get_enrichment_table_record!("users", {"id": .id})', ['{"id": 2}'])[0].events
[{'id': '2', 'name': 'Fred', 'team': 'blue'}]
```

Register before compiling the VRL that uses the table. The name is resolved
at compile time, so an unregistered one fails `validate_vrl` and raises from
`execute_vrl`, naming what is registered:

```python
>>> validate_vrl('. = get_enrichment_table_record!("nope", {"id": "1"})').error
'function compilation error: error[E111] unknown enrichment table "nope"; registered tables: users'
```

### Lookups

`condition` is an object of field and value pairs, and a row must equal every one of them. Equality is the one comparison. A `file` table stores every cell as text, so an integer, float or boolean condition is compared in its text form: `{"id": 2}` matches the cell `2`. `case_sensitive` defaults to `true`, and `select` returns just the fields it names.

| VRL | No row matches | More than one row matches |
|---|---|---|
| `get_enrichment_table_record` | error `No rows found` | error `More than one row found` |
| `find_enrichment_table_records` | `[]` | every match, in file order |

```python
>>> execute_vrl('.r = find_enrichment_table_records!("users", {"team": "RED"}, select: ["name"], case_sensitive: false)', ['{}'])[0].events
[{'r': '[{"name":"Bob"},{"name":"Alice"}]'}]
```

A condition field that is not a column fails the event at runtime, unless the
table has no rows. Compiling
a lookup indexes a `file` table on its condition fields, so a lookup costs the
same however many rows the table holds.

A `geoip` table takes exactly one condition, and its value is the IP address. An address with no record in the database is a no-row match.

### clear_enrichment_tables and list_enrichment_tables

```python
clear_enrichment_tables() -> None
list_enrichment_tables() -> list[dict]
```

`clear_enrichment_tables` empties the registry. Programs compiled before keep the tables they captured. Later compilations see the empty registry.

`list_enrichment_tables` returns one dict per table, name-ordered, with
`name`, `kind`, `path` and `rows`. `rows` is the row count of a `file` table
and `None` for a `geoip` table.

```python
>>> list_enrichment_tables()
[{'name': 'users', 'kind': 'file', 'path': 'users.csv', 'rows': 3}]
```

## Vector

```python
Vector(config_dict: dict)
    .initialize() -> bool
    .process_logs(logs: list[str], vrl_code: str) -> list[EventResult]
    .get_stats() -> dict
```

A batch VRL runner. Read the constraints below before you build anything on
it.

```python
pipeline = Vector({})
pipeline.initialize()
results = pipeline.process_logs(['{"level":"info"}'], '.level = upcase!(.level)')
```

`config_dict` is round-tripped through Python's `json` module, so anything
`json.dumps` handles is accepted - nested dicts, lists, `True`, `None`,
floats, apostrophes. A value `json` cannot serialise raises `TypeError` or
`ValueError` at construction.

`config_dict` is then STORED AND NEVER USED. It does not affect `initialize` or `process_logs`. There is no sources/transforms/sinks execution - you can hand it a full Vector pipeline config and the one thing that runs is the `vrl_code` argument you pass to `process_logs`. That argument is required and is not derived from the config.

`initialize()` sets a flag and returns `True`. Calling `process_logs` first
raises `RuntimeError("Vector not initialized")`.

### What process_logs returns

The same as `execute_vrl`: one [`EventResult`](#eventresult) per log, in order. Uncompilable VRL raises `ValueError("VRL compilation failed: ...")` for the whole batch.

### get_stats

```python
{'inputs': 3, 'events_processed': 2, 'events_emitted': 5, 'bytes_processed': 51, 'errors': 1, 'uptime_seconds': 0.31}
```

Accumulated counts since the most recent `initialize()`: calling `initialize()` again restarts the uptime clock and zeroes the counters, so the numbers always describe one run. A batch still running when `initialize()` is called counts toward neither.

| Key | Counts |
|---|---|
| `inputs` | logs handed to `process_logs` |
| `events_processed` | inputs whose result is `ok` |
| `events_emitted` | events in those results, which an array root makes more or fewer than the inputs |
| `errors` | inputs whose result isn't `ok`, aborts included |
| `bytes_processed` | UTF-8 bytes of every input string, failed inputs included |
| `uptime_seconds` | seconds since `initialize()`, and `0.0` before it is called |

Every input lands in exactly one of `events_processed` or `errors`, so the two sum to `inputs`. VRL that fails to COMPILE raises before any input is touched and moves no counter.

`config_dict` is still stored and never used - see the constraints above.

## validate_config

```python
validate_config(source: dict | str | Path) -> ConfigCheck
```

Compiles the `source` of every `remap` transform in a Vector config. Runs in-process against the VRL compiler, and needs no `vector` binary.

`source` is either a parsed dict, or a path to a `.yaml`/`.yml`/ `.toml`/`.json` config. TOML and JSON parse with the stdlib. YAML needs `pip install vector-vrl[yaml]` and raises `ModuleNotFoundError` naming that extra otherwise. An unsupported suffix, or a file that does not parse to a mapping, raises `ValueError`.

```python
>>> r = validate_config({"transforms": {"t": {"type": "remap", "source": ".a = 1"}}})
>>> r.ok
True
```

`ConfigCheck` has:

| Attribute | Meaning |
|---|---|
| `ok` | every checked transform compiled |
| `checked` | one `TransformCheck` per remap with inline `source` |
| `failures` | the checked ones that did not compile |
| `unchecked` | the checked ones this build could not check |
| `skipped` | remap transform names with their VRL in an external `file:` |

`TransformCheck` is `name`, `ok`, `error`, `unchecked_reason`.

Transforms that are not `type: remap` are ignored entirely. A remap reading
its VRL from `file:` is listed in `skipped` rather than guessed at.

### Why some transforms come back unchecked

Two groups of VRL this build cannot check by itself:

- `get_enrichment_table_record` and `find_enrichment_table_records` DO
  compile here, but against a table registered through
  `register_enrichment_table`. Vector declares its tables in
  `enrichment_tables:` outside VRL, so a config naming a table this process
  was never given is unchecked - register it to have it checked.
- The ten functions the sandboxed default build leaves out (`get_env_var`,
  `get_hostname`, `http_request`, `dns_lookup` and six more - see VRL
  restrictions below) report ``call to undefined function `get_hostname` ``.

VRL calling either group is not a broken config, so those transforms come back with `ok` True and an `unchecked_reason` naming the function, never in `failures`. That holds when those are the source's ONLY compile errors. One more error of any kind, a typo'd function name included, puts the transform in `failures`. Use `validate_config_with_vector` to check the unchecked ones.

The event-secret functions compile on every build, so a config using `get_secret`, `set_secret` or `remove_secret` is checked like any other. The secret BACKEND is declared outside VRL and stays invisible here.

## validate_config_with_vector

```python
validate_config_with_vector(
    path: str | Path,
    *,
    vector_binary: str = "vector",
    no_environment: bool = True,
    deny_warnings: bool = False,
    timeout: float = 60.0,
) -> VectorValidation
```

Runs `vector validate` on a config file. Checks everything `validate_config` cannot - sources, sinks, wiring between components, component options, and the VRL that uses enrichment tables or secrets declared in the config.

One-shot: Vector exits as soon as it has answered. This never starts a daemon and never moves data. `no_environment` passes `--no-environment`, skipping the component and health checks that would open network connections, so validating a file does not dial the configured sinks. With it off, Vector also resolves the config's secret backends, and an `exec` backend runs its command.

Pass only configs you trust. Vector compiles the VRL with its whole function set, outside the [VRL restrictions](#vrl-restrictions), so a file path in a `parse_groks` or `parse_proto` call is read at compile time.

Raises `FileNotFoundError` when the binary is not on PATH, and
`subprocess.TimeoutExpired` if Vector outlives `timeout`.

`VectorValidation` is `ok`, `returncode`, and `output` - Vector's report, which names the offending component on failure.

```python
>>> r = validate_config_with_vector("vector.yaml")
>>> r.ok or r.output
True
```

## VRL restrictions

Two guards apply to every entry point that compiles VRL in-process. `validate_config_with_vector` and [the subprocess surface](#the-subprocess-surface) are outside both.

Environment, system and network functions are not compiled in, so caller-supplied VRL cannot read the host, read a file it names, or reach the network. Ten of them fail to compile with `undefined function`: `get_env_var`, `encode_proto`, `parse_proto`, `parse_etld`, `validate_json_schema`, `get_hostname`, `get_timezone_name`, `http_request`, `dns_lookup` and `reverse_dns`. That is what the published wheel ships. A source build can turn all ten on with the `full-stdlib` Cargo feature. The reasoning is in [What caller-supplied VRL cannot reach](architecture.md#what-caller-supplied-vrl-cannot-reach).

VRL source may not nest brackets more than 64 levels deep (`MAX_VRL_NESTING_DEPTH`). Deep enough nesting overflows the parser's recursion and takes the process down, which no Python `except` can catch, so the check runs before the parser sees the input. Brackets inside string, raw string, regex and timestamp literals and `#` comments do not count. Over the limit you get a message containing `nests`:

```python
>>> validate_vrl('.x = ' + '(' * 1000 + 'true' + ')' * 1000).error
'VRL source nests 1000 levels deep, exceeding the 64-level limit'
```

Chains that nest no bracket (`a + b + c ...`, long `else if` ladders, `!!!x`) recurse just as deep, so compiling and running VRL happens on a thread with a 256 MiB stack, whatever stack the calling thread has. If the process cannot reserve that much address space the work runs on the calling thread instead. A far longer chain still overflows it.

Neither guard bounds memory. Nor is the parse of the event itself bounded: it can take about 120 times the event's size, so 16 MiB of JSON can need 2 GB. `decode_gzip`, `decode_zlib`, `decode_zstd`, `decode_lz4` and `decode_snappy` are compiled in and expand their input with no limit, so a small event can decompress to gigabytes under a program you trust.

`chunks`, `decode_mime_q`, `encode_key_value`, `encode_logfmt`, `flatten`, `format_number`, `join`, `parse_aws_cloudwatch_log_subscription_message`, `parse_cbor`, `parse_cef`, `parse_csv`, `parse_ddtags`, `parse_groks`, `parse_influxdb`, `parse_json`, `parse_key_value`, `parse_logfmt`, `parse_query_string`, `parse_regex_all`, `parse_ruby_hash`, `parse_syslog`, `parse_tokens`, `parse_url`, `parse_xml`, `parse_yaml`, `replace`, `set`, `sieve`, `split`, `split_path`, `tag_types_externally`, `to_entries`, `unflatten` and `unnest` are bounded, and a call past a bound returns an error. Run hostile VRL, or VRL over hostile events, in a child process under a memory and a time limit.

A parser checks its input against these limits before it parses (`vector-bindings/src/bounded/`).

<details><summary>The limit on each call's input</summary>

| Function | Limit |
|---|---|
| `parse_json` | A JSON count of 750,000, at any length |
| `chunks` | 1 MiB |
| `decode_mime_q` | 1 MiB |
| `parse_aws_cloudwatch_log_subscription_message` | 1 MiB. Split a larger batch first |
| `parse_cef` | 1 MiB |
| `parse_csv` | 1 MiB |
| `parse_ddtags` | 1 MiB |
| `parse_groks` | 1 MiB |
| `parse_influxdb` | 1 MiB |
| `parse_query_string` | 1 MiB |
| `parse_syslog` | 1 MiB |
| `parse_tokens` | 1 MiB |
| `parse_url` | 1 MiB |
| `parse_xml` | 1 MiB |
| `split` | 1 MiB |
| `split_path` | 1 MiB |
| `parse_cbor` | 256 KiB |
| `parse_groks` with a `rubyhash` filter | 256 KiB |
| `parse_ruby_hash` | 256 KiB |
| `parse_yaml` | 256 KiB |
| `parse_groks` with a `keyvalue` filter | 128 KiB |
| `parse_key_value` | 128 KiB |
| `parse_logfmt` | 128 KiB |
| `parse_regex_all` | 64 KiB |
| `to_entries` | 93,750 entries |
| `tag_types_externally` | 93,750 values |
| Objects `unflatten` makes from keys | 93,750 a call |
| Objects a `parse_groks` filter makes from keys | 93,750 a call |

</details>

The JSON count adds 8 for each object, 2 for each array and 1 for each `,` and `:` outside strings, and `parse_json` with `max_depth` counts its document twice. `encode_key_value`, `encode_logfmt`, `flatten`, `format_number`, `join`, `replace`, `sieve` and `unnest` check what they are about to build against 32 MiB, which is an estimate of the result's size. `replace` skips the check for a constant replacement of 31 bytes or fewer. `set` and `unflatten` nest at most 128 levels. Within a `parse_groks` line, the `json` filter also keeps to the JSON count. A hash literal, read by `parse_ruby_hash` or grok's `rubyhash` filter, must be shorter the deeper it nests past 64 levels.

The bracket limit is tested in `vector-bindings/src/nesting.rs` and `vector-vrl/tests/unit/test_vector_class.py`, the VRL stack in `vector-bindings/src/lib.rs`.

## The subprocess surface

`vector_vrl.__all__` lists `THGPerformanceAssessor`, `THGMetrics`, `THGResult`, `quick_thg_assessment`, `assess_vrl_performance`, `execute_vector_pipeline`, `VectorTestRunner`, `ProductionPatterns`, `production_patterns`, and the `get_apache_combined` / `get_nginx_access` / `get_json_application` / `get_kubernetes_pods` / `get_docker_container` pattern helpers.

These are a different thing to everything above, and none of them uses the compiled bindings.

The assessor times a whole `vector` process, Vector's own start-up included, so its `events_per_second` and score say little about the VRL. `get_vrl_performance` times compiling and running the VRL alone.

`THGPerformanceAssessor`, `quick_thg_assessment`, `assess_vrl_performance`, `execute_vector_pipeline` and `VectorTestRunner` shell out to a `vector` BINARY - the first `vector` on PATH, else `/usr/bin/vector`, or the path you pass - and `VectorTestRunner` raises `RuntimeError` at construction if no binary exists there. Neither VRL guard applies to them: the binary has Vector's whole function set, `http_request` and `get_env_var` included. Give them only VRL you trust. `THGMetrics` and `THGResult` hold the assessor's results.

`ProductionPatterns`, `production_patterns` and the `get_*` pattern helpers load Vector configs from YAML files in the package. They need PyYAML (`pip install vector-vrl[yaml]`) and no binary. `ProductionPatterns.benchmark_all_patterns` needs both. A pattern it can't load or assess gets an `error` in its entry, and one whose Vector run fails scores grade `F` with the cause in `recommendations`.

`VectorTestRunner` feeds the logs to Vector on stdin and returns when Vector
exits, so a run takes as long as the work. Its `timeout` (60 s by default)
kills a run that goes past it and reports it failed. A run succeeds when
Vector exits 0 and every output line is JSON. Events a program aborts do not
come back, and Vector's stderr is in the error message either way.

`execute_vector_pipeline(config, input_data, timeout=30)` runs the config's remap transforms, in the order their `inputs` chain them and each with its options, over `input_data`. The config's sources and sinks are not used. A config with transforms that are not one chain of inline remaps raises `ValueError`.

They are not part of the in-process API this package is for, and they are
not covered by the test files that describe it. If you want VRL executed,
use `execute_vrl`.
