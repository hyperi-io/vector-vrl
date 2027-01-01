# Architecture

Three components in one checkout, each built and tested from inside its directory.

A call goes through the `vector_vrl` package to the compiled extension, which has the `vrl` compiler linked in, or to a `vector` binary the package runs as a subprocess.

```mermaid
flowchart LR
    accTitle: L3 Components -- vector-vrl
    accDescr: A Python caller hands VRL and events to the vector_vrl package. The package passes them to the vector_bindings extension, which links the vrl crate, or to its binary runners, which start a vector binary as a subprocess.

    caller["Python caller"]

    subgraph pkg["vector-vrl"]
        api["vector_vrl<br/>package"]
        bindings["vector_bindings<br/>extension"]
        runners["Binary runners"]
    end

    vrl["vrl crate"]
    vector["vector binary"]

    caller -->|VRL, events| api
    api --> bindings
    api --> runners
    bindings -->|links| vrl
    runners -->|subprocess| vector

    classDef default fill:#F8FAFC,stroke:#64748B,stroke-width:1px,color:#0F172A
    classDef ext fill:#EEF0F2,stroke:#6B7280,stroke-width:1px,stroke-dasharray:4 3,color:#1F2937
    classDef group fill:none,stroke:#64748B,stroke-width:1px,stroke-dasharray:2 4
    class caller,vrl,vector ext
    class pkg group
```

*Figure 1. L3 Components -- vector-vrl. The caller, the vrl crate and the vector binary are external.* Up: top of vector-vrl.

## Components

Each box in the figure and the code behind it:

| Box | Code |
|---|---|
| `vector_vrl` | `vector-vrl/src/vector_vrl/` |
| `vector_bindings` | `vector-bindings/src/` |
| Binary runners | `config_check.py`, `vector_test_utils.py` |

`__init__.py` re-exports the extension, and `config_check.py` adds the config checks. The extension compiles to a `.so` in `vector-vrl/src/vector_vrl/_bindings/`. The binary runners are `validate_config_with_vector` in `config_check.py`, `VectorTestRunner` in `vector_test_utils.py`, and the THG assessor that drives it.

## Building

The three components build separately, and no single venv, lockfile or `pip install -e .` covers the whole tree:

| Component | Language | Build |
|---|---|---|
| `vector-bindings/` | Rust (Cargo, PyO3) | `cargo` / `maturin` |
| `vector-vrl/` | Python | maturin, not pip/setuptools |
| `build/` | Python | `uv`, a separate `pyproject.toml` |

`vector-bindings/` compiles and runs VRL through the `vrl` compiler, and hands the result to Python. `vector-vrl/` is the package that ships to PyPI, and it wraps `vector-bindings`. `build/` is tooling that drives the other two and is never imported by them: the [build orchestrator](how-to-run-the-build-orchestrator.md), the Vector version pin and the wheel smoke check.

Dependency runs one way, `vector-bindings` into `vector-vrl`, and `build/` drives both without either depending on it.

`vector-vrl/pyproject.toml` builds through maturin, with `manifest-path` pointing at `../vector-bindings/Cargo.toml`, so installing the Python package always compiles the Rust crate. A plain `pip install .` from a setuptools habit won't do what you expect here.

`vector-bindings` reads no Vector checkout. Its `Cargo.toml` pulls the `vrl` crate straight from <https://github.com/vectordotdev/vrl.git>, branch `main`. Every in-process entry point in the [Python API](reference-python-api.md) works from a fresh checkout with nothing else cloned. The binary runners need a `vector` binary.

The orchestrator in `build/` downloads and compiles Vector into a gitignored `vector/` directory at the repo root. Neither `vector-bindings` nor the `vector_vrl` package reads it. The Python tests use a `vector` binary from it if one has been built there. Never edit anything under `vector/`: it's upstream source.

The compiled extension lands in `vector-vrl/src/vector_vrl/_bindings/`. The rest of the package is plain Python, and `validate_config_with_vector` and the binary runners work without the extension.

<a id="what-caller-supplied-vrl-cannot-reach"></a>

## What caller-supplied VRL can't reach

`vector-bindings` restricts the `vrl` crate's features to `stdlib-base` and `enable_crypto_functions`, with `default-features = false`. `vrl`'s default set turns on functions that read the host environment, resolve DNS and make outbound requests, and this crate compiles and runs whatever VRL text a Python caller hands it. So ten functions stay out:

- `enable_env_functions` would add `get_env_var`.
- `enable_system_functions` would add `encode_proto`, `parse_proto`, `parse_etld`, `validate_json_schema`, `get_hostname` and `get_timezone_name`.
- `enable_network_functions` would add `http_request`, `dns_lookup` and `reverse_dns`.

With `enable_system_functions` off, `vrl` also rejects `parse_groks`' `alias_sources` argument, the one file read left in `stdlib-base`. The five decoders (`decode_gzip`, `decode_zlib`, `decode_zstd`, `decode_lz4`, `decode_snappy`) are in `stdlib-base` and expand their input with no output limit, so they bound neither memory nor time on a hostile event.

The crate's `full-stdlib` Cargo feature (`full-stdlib = ["vrl/stdlib"]`) turns all ten on for callers who control their VRL source. It's off by default and the published wheel is built without it. The feature's existence pulls `reqwest` and its TLS stack into `Cargo.lock`, because Cargo resolves the lockfile over the union of all features, but a default build links none of it. If you widen the `vrl` feature set, check what it re-enables before you ship it.

A VRL source string can't nest brackets more than 64 levels deep (`MAX_VRL_NESTING_DEPTH` in `nesting.rs`). The VRL parser recurses once per level, unbounded, and deep enough nesting overflows the stack and aborts the process. The count skips string, raw string, regex and timestamp literals and `#` comments, as VRL's lexer does, so a `")"` inside a literal can't hide a level.

Compiling and running happen on a thread with a 256 MiB stack (`VRL_STACK_BYTES` in `lib.rs`), because operator chains with no brackets recurse as deep. Under a memory limit with no room for 256 MiB, the work runs on the calling thread instead, so long operator chains overflow sooner.

Tests cover each guard: the function list and the `alias_sources` refusal in `vector-bindings/src/lib.rs`, the bracket count in `nesting.rs` and `vector-vrl/tests/unit/test_vector_class.py`, and the VRL stack in `lib.rs`.

None of this reaches the binary runners. They hand the VRL to a `vector` binary, which has every function Vector ships.
