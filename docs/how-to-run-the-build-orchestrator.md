# How to run the build orchestrator

Status: a manual tool. `make` and CI never run it, and its tests (`build/tests/`) cover its helpers, not a full run.

`./build/build` is for when you want Vector itself compiled from source in the same run as this repo. You don't need it for ordinary work: `make check` and `maturin develop` cover that, and `vector-bindings` builds with no Vector checkout at all. Nothing imports it, and it has a separate `pyproject.toml` and `uv.lock`.

The orchestrator compiles a Vector release in one stage, then builds this repo's crate and Python layer in the next.

```mermaid
flowchart TB
    accTitle: L4 Detail -- Build orchestrator
    accDescr: Stage one picks a Vector release, downloads its source and compiles it. Stage two syncs dependency versions, builds the vector-bindings crate and runs maturin develop.

    subgraph s1["1 Vector core"]
        direction LR
        pick["Pick release"] --> fetch["Download source"] --> compile["Compile Vector"]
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

- Pick release runs `git ls-remote --tags` on vectordotdev/vector and takes the two newest releases in turn. When that fails, it uses a fixed list of older releases in `vector_detection.py`.
- Download source puts the release tarball into `vector/` at the repo root, else a shallow `git clone`.
- Compile Vector runs `cargo build --release --lib` in `vector/` with four features. It's skipped when a build of the same release under 24 hours old is there.
- Sync deps rewrites the `serde_json` line in `vector-bindings/Cargo.toml` to the version in Vector's workspace.
- Build crate runs `cargo build --lib` in `vector-bindings/`.
- maturin develop runs `uv run maturin develop` in `vector-vrl/`, then checks that the package imports and runs VRL. maturin must be on PATH, because it isn't one of the project's dependencies.

A download failure, or a failure the build log classes as an upstream compile error, moves on to the older release. Any other failure stops the run, because the problem is in this repo, not upstream. A failed crate build doesn't stop it on its own: the `maturin develop` result decides. Exit code is 0 on success, 1 on failure.

The three build steps are each killed after 10 minutes with no output, 15 minutes with no build-progress line, or 30 minutes in one compile phase.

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
- `--test-flow` runs build detection and release discovery without compiling, plus the dependency sync when a Vector build is there: the cheap check that the orchestrator is wired up.
- `--skip-vector` runs stage 2 against an existing Vector build. It exits 1 with `No Vector build found` when there's none.

`--clean` deletes the `vector/` checkout, which is gitignored, so nothing warns you and nothing restores it. The next full run downloads it again.

`build/` is linted and tested with the rest of the repo, from the root:

```bash
make quality-python    # vector-vrl and build
make test-python
```
