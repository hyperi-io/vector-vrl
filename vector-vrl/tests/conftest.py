"""Shared fixtures: a real Vector binary for subprocess-based tests.

No mocks - tests that need Vector get a REAL vector process, either a
locally-built binary or a container run of the official image. The cascade
(local binary -> docker -> skip) means a dev with `vector` already built runs
fast, CI (which has docker but no local Vector checkout) uses the container,
and an environment with neither reports the test as skipped, never a fake
pass. Hard-fails instead of skipping when $CI is set and docker is
unavailable too - a gate that could not run has not passed.
"""

import os
import shutil
import subprocess
import uuid
from collections.abc import Callable
from pathlib import Path

import pytest

# The Vector release this repo tests against and builds. build/vector_pin.py update
# rewrites all four values.
# renovate: datasource=docker depName=timberio/vector
_VECTOR_TAG = "0.64.0-debian"
# The multi-arch index digest of _VECTOR_TAG.
_VECTOR_DIGEST = (
    "sha256:7082f74b3b403057f75fdde4233a61e91c665b3c94106cd1792b86c2a5042a63"
)
# The source archive the build orchestrator downloads.
_VECTOR_SOURCE_SHA256 = (
    "6475081cdcb14920902393e63fdb5040a2adf7174f1766ae06cd03f06042104c"
)
# The release binaries CI installs.
_VECTOR_BINARY_SHA256 = {
    "x86_64-unknown-linux-gnu": "d84f6c3bf3faa3e07ab9af4149ebf68428ec062d197851078070a87d3895615b",
    "aarch64-unknown-linux-gnu": "608693a8282198e7949cda0b3ac4ed0a81442dfc38e0271e71f384f10351d2e2",
}
_DEFAULT_IMAGE = f"timberio/vector:{_VECTOR_TAG}@{_VECTOR_DIGEST}"

_SUITE_LABEL = "io.hyperi.test.suite=vector_vrl"


def _in_ci() -> bool:
    return bool(os.environ.get("CI"))


def _docker_available() -> bool:
    if shutil.which("docker") is None:
        return False
    return (
        subprocess.run(["docker", "info"], capture_output=True, timeout=10).returncode
        == 0
    )


def _local_vector_binary() -> Path | None:
    """A locally-built vector binary, if present (fast path for devs)."""
    for candidate in (
        "vector/target/release/vector",
        "vector/target/debug/vector",
        "../vector/target/release/vector",
        "../vector/target/debug/vector",
    ):
        path = Path(candidate)
        if path.is_file():
            return path.resolve()
    found = shutil.which("vector")
    return Path(found) if found else None


def _run_local(binary: Path, args: list[str], cwd: Path) -> subprocess.CompletedProcess:
    return subprocess.run(
        [str(binary), *args],
        cwd=cwd,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        timeout=60,
    )


def _run_containerized(args: list[str], cwd: Path) -> subprocess.CompletedProcess:
    """One-shot `docker run` of the official Vector image against `cwd`.

    `cwd` is mounted at its own path, so the absolute paths a test passes resolve
    inside the container. The image's ENTRYPOINT is the `vector` binary, so
    `args` follows the image directly.
    """
    image = os.environ.get("VECTOR_VRL_TEST_VECTOR_IMAGE", _DEFAULT_IMAGE)
    name = f"vector_vrl-test-{uuid.uuid4().hex}"
    cmd = [
        "docker",
        "run",
        "--rm",
        "--name",
        name,
        "--label",
        _SUITE_LABEL,
        "--label",
        f"io.hyperi.test.owner-pid={os.getpid()}",
        "-v",
        f"{cwd}:{cwd}",
        "-w",
        str(cwd),
        image,
        *args,
    ]
    try:
        return subprocess.run(
            cmd,
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            timeout=90,
        )
    except subprocess.TimeoutExpired:
        # Killing the client leaves the container running.
        subprocess.run(["docker", "rm", "-f", name], capture_output=True, timeout=30)
        raise


@pytest.fixture(scope="session")
def vector_runner() -> Callable[[list[str], Path], subprocess.CompletedProcess]:
    """Returns `run(args, cwd)` - executes `vector <args>` with `cwd` as the
    working directory, using a local binary if available, else a throwaway
    container of the official image, else skips (or fails under CI)."""
    local = _local_vector_binary()
    if local is not None:
        return lambda args, cwd: _run_local(local, args, cwd)

    if _docker_available():
        return _run_containerized

    if _in_ci():
        pytest.fail(
            "no local vector binary and docker is unavailable in CI - "
            "the quality/test image is missing docker, this is an "
            "environment gap, not a real skip"
        )
    pytest.skip(
        "no local vector binary and no docker - install docker to run this test"
    )
