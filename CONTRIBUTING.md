# Contributing

This guide covers this repository, which is licensed Apache-2.0 or MIT as its LICENSE file says.

One repo, three components that build separately. Read [docs/architecture.md](docs/architecture.md) before you start: no single venv or `pip install -e .` covers the tree, and that's what catches people out.

## Issues

- Pick the form that fits: bug report, feature request or task. A maintainer triages it, so leave labels alone.
- Search open and closed issues first. Add to an existing one rather than opening a duplicate.
- Security problems never go in a public issue. Follow the [security policy](https://github.com/hyperi-io/.github/blob/main/.github/SECURITY.md).

## Pull requests

1. Open or find the issue first. One issue, one pull request. No drive-by changes alongside it.
2. Fork and branch from `main`. Members of the organisation branch in the repository itself.
3. Name the issue it fixes, as in `Fixes #NNN`.
4. Title it as a Conventional Commit, such as `fix: handle an empty config file`. A squash merge uses the title as the commit subject.
5. The type sets the release. `fix:` ships a patch and `feat:` a minor, and most changes are `fix:`. Leave versions, tags and the changelog alone, because CI writes them.
6. Don't add a dependency unless the issue asked for one.
7. Run the repository's own checks before you push. Repositories with a `.hyperi-ci.yaml` use `hyperi-ci check`. Read the workflow files too, as some repos add their own steps.

In repositories that use hyperi-ci, pull requests from forks skip CI and every check reads as passed. A maintainer runs the full checks before merging.

## Tests

Change the fewest tests that prove the fix, in this order.

1. Run the existing tests and find the one that should have caught it.
2. Amend that test, or add a case to its table.
3. Write a new test only when nothing existing covers the behaviour.

Test the failure cases, not only the happy path: bad input, empty input, the boundary. Test data is made up or scrubbed. No real hostnames, addresses, tokens, customer names or log lines.

## Using AI tools

You can use AI tools here. Most of us do. But a person opens the issue or pull request, and that person answers for every line of it. So leave AI attribution out: no co-author trailer and no tool named in the change. An agent never files, comments or pushes on its own.

Agents get the cause wrong far more often than they get the code wrong. They see a symptom, find something nearby that looks guilty, and fix that. So whether you are a person or an agent, the rules below are the same.

**Reproduce a bug first.** Run it on the latest release or `main`, and write down the version or commit you ran. If you can't reproduce it, say so.

**Write the root cause out step by step.** From the input to the wrong output, one step a line, each pointing at a file and line or a command you ran. "Probably a race in X" is a guess, not a cause.

**Keep facts and guesses apart.** Facts are things you ran or read, with the output. Guesses are labelled as guesses, with how confident you are and what result would prove them wrong.

**Review your own change before anyone else sees it.** Assume it is wrong. Re-read the diff and every caller of every function you changed, then run the checks again. With an agent, start a fresh session for this, so it isn't marking its own homework.

**Don't push straight away.** Open the pull request only once the cause is written out, the checks pass and the review is done. A draft pull request is fine for asking a question.

Pull requests that skip these get closed without review. Not personal. Reviewer time is the scarce part.

## Licence

Your contribution is licensed under this repository's LICENSE, the same terms everyone receives it under. Section D.6 of GitHub's Terms of Service says so for any licence, and section 5 of the Apache License 2.0 says it again for an Apache repository. There is no sign-off and no contributor agreement to sign.

## External contributors

You don't need `hyperi-ci` or the repo's git hooks. Standard tooling is enough.

1. Fork, clone your fork, branch off `main`.
2. Change the component you care about, and test it from inside that component's directory. [docs/how-to-build-and-test.md](docs/how-to-build-and-test.md) has the per-component commands.
3. Open a PR against `main`. Your commit messages needn't follow Conventional Commits: the maintainer merging the PR rewrites the merge commit as needed.

Lint config sits in each component's manifest (`vector-vrl/pyproject.toml` and `build/pyproject.toml` for ruff, `vector-bindings/clippy.toml` and `rustfmt.toml` for Rust), so your editor picks it up with no extra setup.

A PR from a fork runs the commit-message check and skips every other job, so most ticks on it are skipped jobs. That keeps CI credentials and runners away from fork-originated workflows. A maintainer pulls the PR and validates it against the full pipeline. If they ask for changes, push to the same branch on your fork.

## Maintainers

The commit-msg hook in `.githooks/` enforces Conventional Commits, and the pre-push hook holds a bare `git push` in favour of `hyperi-ci push`. Turn both on:

```bash
git config core.hooksPath .githooks
```

A clone that points `core.hooksPath` at a component's `.githooks/` runs neither hook until you run this.

To publish `vector-vrl` to PyPI, push to `main` with a `Release: true` trailer on the HEAD commit, or run the workflow by hand through `workflow_dispatch`. The `plan` job in `.github/workflows/ci.yml` reads the trailer and gates the `tag-and-release` job on it. Every other push runs quality and test and stops there. Version, CHANGELOG.md and git tags are semantic-release's, never hand-set.

## Test harness

No mocks. Tests run against the compiled bindings or a `vector` subprocess, never a stub. For bindings coverage, the model to copy is `vector-vrl/tests/unit/test_vector_class.py`, which asserts observed behaviour through the compiled extension. [vector-vrl/tests/README.md](vector-vrl/tests/README.md) maps the suite.

A test that needs the compiled `.so` calls this, at module level or in the test. It skips without the extension and fails under `$CI`:

```python
from tests.bindings import require_bindings

require_bindings()
```

## Security disclosures

Don't open a public issue or PR for a vulnerability. Report it privately from the repository's Security tab, under "Report a vulnerability".

This crate compiles and runs VRL text its caller supplies, so anything that widens what that VRL can reach is a security change. Read [What caller-supplied VRL cannot reach](docs/architecture.md#what-caller-supplied-vrl-cannot-reach) before touching the `vrl` dependency's feature list.

## Context

### What this is

One PyPI wheel built from a three-component checkout. The repo and the package share a name, which misleads: `vector-vrl/` is one directory of three, and the Rust crate beside it does the compiling. It's VRL the language with no sources/transforms/sinks pipeline, and `Vector`'s `config` argument is stored, never applied. Nor is it a wrapper around a Vector checkout: `vector-bindings` pulls the `vrl` crate from git and reads no local Vector source.

### Where things live

| Path | What it holds |
|---|---|
| `vector-bindings/` | Rust crate (PyO3) that compiles and runs VRL. `src/lib.rs` is the Python API, `enrichment.rs` and `secrets.rs` add the VRL functions the `vrl` crate lacks, `nesting.rs` is the bracket guard. A signature change here changes the public API, so update [docs/reference-python-api.md](docs/reference-python-api.md) in the same commit |
| `vector-vrl/` | The package that ships to PyPI. maturin builds it, not setuptools |
| `build/` | Tooling run in place, never imported: the `./build/build` orchestrator, `vector_pin.py` for the Vector test pin and CI's install of it, `wheel_smoke_check.py` for CI's installed-wheel check, and `vrl-examples-probe/`, which dumps VRL's upstream examples for the tests |
| `Makefile` | The one thing the root is a working directory for |
| `docs/` | Architecture, building and testing, the orchestrator, the Python API reference |

There's no manifest at the root, just the three below it ([issue #22](https://github.com/hyperi-io/vector-vrl/issues/22)). Each component resolves its own dependencies and only `vector-vrl` ships, so a root manifest would have nothing to declare. Never edit anything under `vector/`: it's an upstream checkout the orchestrator downloads, gitignored.

### Commands that prove a change

```bash
make check      # quality + test, all three components
make quality    # lint and format
make test       # tests
make build      # the vector-vrl wheel
```

The narrower targets are `quality-rust`, `quality-python`, `quality-docs`, `test-rust` and `test-python`. Apart from `quality-docs`, which lints the docs from the root, each runs `cd <component>` and then the root `Makefile`'s `$(HYPERCI) run <stage> -C .` (`uvx --refresh`), since hyperi-ci has no multi-component repo model. hyperi-ci runs as its own tool, because inside a component's env uv resolves the newest release that env's Python allows, which can be months old. `.github/workflows/ci.yml` calls the same targets, one job per language, rather than hyperi-ci's reusable workflow, which assumes the checkout root is the project and has no wheel matrix.

A local passing run can mislead three ways, all silent:

- The gitignored `.so` under `vector-vrl/src/vector_vrl/_bindings/` isn't rebuilt when the Rust changes (`make test` rebuilds it), and tests needing it skip when it's missing. Under `$CI` that's a failure.
- Tests using the `vector_runner` fixture fall back from a local binary to docker to a skip, and the integration tests skip with no `vector` on PATH. Under `$CI` either skip is a failure, and CI installs the version pinned in `vector-vrl/tests/conftest.py`.
- The wheel smoke check skips the cross-built macOS x86_64 leg.

Detail: [docs/how-to-build-and-test.md](docs/how-to-build-and-test.md).

### What tends to bite

| Don't | Do | Why |
|---|---|---|
| Edit `lib.rs`, then run the Python tests | `maturin develop --release` in `vector-vrl/` first | The tree's `.so` is stale and gives the old behaviour with no warning |
| `pip install .` in `vector-vrl/` | `maturin build --release` | `manifest-path` points at `../vector-bindings/Cargo.toml`, so installing compiles the crate |
| A bare `uvx hyperi-ci` at the root | The `make` targets | It resolves pytest against PATH, not the component's venv. Dies on `unrecognized arguments: --cov=...`, or reports 0% from the wrong directory |
| A Python fenced block in either README as illustration | Runnable code | `vector-vrl/tests/unit/test_readme_examples.py` runs every Python block in both READMEs and compares each `# ...` line with the output |
| Run `./build/build`, then commit everything | Read `git diff vector-bindings/Cargo.toml` first | Its dependency sync rewrites the `serde` and `serde_json` lines to the versions in Vector's workspace |
| Trust the `# vX.Y.Z` comment on a pinned action SHA | `gh api repos/<owner>/<repo>/commits/<sha>` | Nothing checks the comment against the SHA |

### Where this sits

Inbound: hyperi-io/scalo-py, because `build/pyproject.toml` declares `scalo[http]` with a floor and no ceiling. That's the build tooling's dependency alone, since the published wheel has no runtime dependencies. With no ceiling, a scalo major lands here unopposed.

Outbound: nothing in HyperI's suite graph consumes this repo. Changes reach consumers through PyPI.

The two upstreams that matter most are not suite members. `vector-bindings/Cargo.toml` tracks vectordotdev/vrl at branch `main`, and the test binary is a vectordotdev/vector release (the release tarball in CI, the `timberio/vector` image locally when there's no binary on PATH).
