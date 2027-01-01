# How to run the build orchestrator

Status: a manual tool. `make` and CI never run it, and its tests (`build/tests/`) cover its helpers, not a full run.

`./build/build` is for when you want Vector itself compiled from source in the same run as this repo. It builds the release the tests run against, `_VECTOR_TAG` in `vector-vrl/tests/conftest.py`. You don't need it for ordinary work: `make check` and `maturin develop` cover that, and `vector-bindings` builds with no Vector checkout at all. Nothing imports it, and it has a separate `pyproject.toml` and `uv.lock`.

The orchestrator compiles a Vector release in one stage, then builds this repo's crate and Python layer in the next.

```mermaid
flowchart TB
    accTitle: L4 Detail -- Build orchestrator
    accDescr: Stage one downloads the pinned Vector release's source, checks its sha256 and compiles it. Stage two syncs dependency versions, builds the vector-bindings crate and runs maturin develop.

    subgraph s1["1 Vector core"]
        direction LR
        fetch["Download source"] --> check["Check sha256"] --> compile["Compile Vector"]
    end
    subgraph s2["2 This repo"]
        direction LR
        sync["Sync deps"] --> crate["Build crate"] --> develop["maturin develop"]
    end
    s1 --> s2

    classDef default fill:#F8FAFC,stroke:#64748B,stroke-width:1px,color:#0F172A
    classDef group fill:none,stroke:#64748B,stroke-width:1px,stroke-dasharray:2 4
    class s1,s2 group
```

*Figure 1. L4 Detail -- Build orchestrator. Read each stage left to right, then down.* Up: [vector-vrl documentation](README.md).

The steps in the figure, as `build/` runs them:

- Download source fetches the pinned release's source tarball from GitHub.
- Check sha256 compares it with `_VECTOR_SOURCE_SHA256` in `conftest.py`, then extracts it into `vector/` at the repo root. A mismatch stops the run.
- Compile Vector runs `cargo build --release --lib` in `vector/` with four features. It's skipped when a build of the same release under 24 hours old is there.
- Sync deps rewrites the `serde` and `serde_json` lines in `vector-bindings/Cargo.toml` to the versions in Vector's workspace.
- Build crate runs `cargo build --lib` in `vector-bindings/`.
- maturin develop runs `uv run maturin develop` in `vector-vrl/`, then checks that the package imports and runs VRL. maturin must be on PATH, because it isn't one of the project's dependencies.

A failed stage stops the run, so `maturin develop` runs only after the crate builds. Exit code is 0 on success, 1 on failure.

Each build step's whole process group is killed after 10 minutes with no output or 15 minutes with no build-progress line. A phase the log enters has its own limit: 15 minutes downloading, 30 compiling, 10 linking and 5 after an error line.

The sync step edits a tracked file. Read `git diff vector-bindings/Cargo.toml` after a run before you commit anything.

## Running it

```bash
./build/build
```

The launcher creates `build/.venv` and runs `uv sync` on first use, then runs `build_system.py` from the repo root. To manage the environment yourself:

```bash
uv run --directory build python build_system.py
```

The flags:

- `--clean` deletes `target`, `.tmp` and `vector` at the repo root, not under `build/`, then builds. With `--test-flow` or `--skip-vector` the run ends before the clean, so nothing is deleted.
- `--verbose`, `-v` sets `VECTOR_VRL_VERBOSE=true`. Setting it yourself does the same.
- `--test-flow` runs build detection and reads the pin without compiling, plus the dependency sync when a Vector build is there: the cheap check that the orchestrator is wired up.
- `--skip-vector` runs stage 2 against an existing Vector build. It exits 1 with `No Vector build found` when there's none.

`--clean` deletes the `vector/` checkout, which is gitignored, so nothing warns you and nothing restores it. The next full run downloads it again.

`build/` is linted and tested with the rest of the repo, from the root:

```bash
make quality-python    # vector-vrl and build
make test-python
```
