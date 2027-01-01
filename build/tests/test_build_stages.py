"""A build stage run against a `cargo` script that fails the way a build can."""

import os
import stat
import time

import pytest

from common import BuildStage, StageResult
from core_build import CoreBuildSystem
from monitoring import BuildMonitor

VECTOR_BUILT = StageResult(BuildStage.VECTOR_CORE, True, 0.0)

# Output that isn't UTF-8.
NOT_UTF8 = "printf 'error: \\377\\376\\n'; exit 1"
# A build that stops printing while a child still runs.
STALLS = 'sleep 60 & echo $! > "$CHILD_PID"; wait'


def _fake_cargo(tmp_path, monkeypatch, script: str) -> CoreBuildSystem:
    binaries = tmp_path / "bin"
    binaries.mkdir()
    cargo = binaries / "cargo"
    cargo.write_text(f"#!/bin/sh\n{script}\n", encoding="utf-8")
    cargo.chmod(cargo.stat().st_mode | stat.S_IXUSR)
    monkeypatch.setenv("PATH", f"{binaries}{os.pathsep}{os.environ['PATH']}")
    # The bindings stage skips a tree with no manifest, and would never run `cargo`.
    (tmp_path / "vector-bindings").mkdir()
    (tmp_path / "vector-bindings" / "Cargo.toml").touch()
    system = CoreBuildSystem(tmp_path)
    system.monitor = BuildMonitor(stall_timeout=1)
    return system


def test_a_build_log_that_is_not_utf8_still_gives_a_result(tmp_path, monkeypatch):
    system = _fake_cargo(tmp_path, monkeypatch, NOT_UTF8)

    result = system.build_vector_bindings(VECTOR_BUILT)

    assert not result.success


def test_a_stalled_build_leaves_no_child_running(tmp_path, monkeypatch):
    child_pid = tmp_path / "child.pid"
    monkeypatch.setenv("CHILD_PID", str(child_pid))
    system = _fake_cargo(tmp_path, monkeypatch, STALLS)

    result = system.build_vector_bindings(VECTOR_BUILT)

    assert not result.success
    pid = int(child_pid.read_text(encoding="utf-8"))
    for _ in range(50):
        try:
            os.kill(pid, 0)
        except ProcessLookupError:
            return
        time.sleep(0.1)
    os.kill(pid, 9)
    pytest.fail("the stalled build's child was still running")
