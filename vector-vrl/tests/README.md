# vector-vrl test suite

Plain pytest, no bespoke runner and no mocks. Binding tests call the compiled PyO3 module in-process, and subprocess tests run a `vector` binary.

The directories:

- `smoke/` holds `test_startup.py`: the package imports and `get_bindings_info()` reports a source.
- `unit/` has no marker. Most call the bindings in-process: results and limits, the `Vector` class, the fixture programs, enrichment tables, config checks, VRL's upstream examples, every stdlib function. `test_vector_cli.py` runs a `vector` binary through `vector_runner`. `test_readme_examples.py` runs every Python block in both READMEs, checks the output each shows, and runs `examples/example.py`.
- `integration/` is `@pytest.mark.integration`: `VectorTestRunner`, `validate_config_with_vector`, and in-process VRL against a `vector` subprocess on the same input.
- `e2e/` is `@pytest.mark.e2e`: a multi-branch VRL pipeline, run through the bindings and through `vector test`.
- `data/` holds the function expectation table and the dump of VRL's upstream examples.
- `vrl/` holds the fixture programs.

```bash
cd vector-vrl
uv run pytest tests/ -v
uv run pytest tests/ -m integration -v
uv run pytest tests/ -m "not slow" -v
uv run pytest tests/smoke -v
uv run pytest tests/unit/test_vector_cli.py -v
```

Unit tests have no marker, and the smoke test doesn't apply the declared `smoke` marker, so select those two by directory. `make test-python` at the root runs `hyperi-ci run test` here, which is plain pytest.

The `vector_runner` fixture in `conftest.py` takes the first of these: a local build (`vector/target/release/vector` and its siblings) or `vector` on `PATH`, then a one-shot `docker run --rm` of `timberio/vector` at the pinned `_VECTOR_TAG` and `_VECTOR_DIGEST`, or the image named in `VECTOR_VRL_TEST_VECTOR_IMAGE`, with the test's `tmp_path` mounted at the same path. With neither it skips the test, or fails it when `$CI` is set, because a gate that can't run must not pass silently.

`test_vector_test_runner.py` and `test_vector_validate.py` look on `PATH` alone, through the `vector_binary` fixture in `integration/conftest.py`, with no container fallback. `test_vrl_harness.py` uses `vector_runner`. A new test follows one of these:

```python
# unit/ or integration/ - a vector subprocess test
def test_new_pattern(vector_runner, tmp_path):
    config = tmp_path / "vector.yaml"
    config.write_text(render_config(some_vrl))
    result = vector_runner(["validate", str(config)], tmp_path)
    assert result.returncode == 0, result.stderr


# integration/ - mark it
import pytest


@pytest.mark.integration
def test_new_binding_case(): ...


# e2e/ - mark it
@pytest.mark.e2e
def test_new_production_pattern(vector_runner, tmp_path): ...
```

Mark a test over 30 seconds `@pytest.mark.slow`, so a fast local loop can leave it out with `-m "not slow"`. A bindings import error means the compiled module isn't built: see [docs/how-to-build-and-test.md](../../docs/how-to-build-and-test.md).
