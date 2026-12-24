"""What the orchestrator does after a failed crate build.

The stages that download and compile Vector are replaced with fixed results, so
what runs is the real `robust_build` deciding what comes next.
"""

from pathlib import Path

import pytest

from build_system import RobustBuildSystem
from common import BuildStage, ErrorType, StageResult
from core_build import CoreBuildSystem

VERSIONS = ["v0.2.0", "v0.1.0"]


class FixedStages(CoreBuildSystem):
    """Every expensive stage succeeds, apart from the crate build when told."""

    def __init__(self, root: Path, crate_errors: list[ErrorType | None]):
        super().__init__(root)
        self.crate_errors = list(crate_errors)
        self.python_builds = 0
        self.detector.get_vector_versions = lambda: list(VERSIONS)

    def download_vector(self, version):
        return True

    def build_vector_core(self, version):
        return StageResult(BuildStage.VECTOR_CORE, True, 0.0)

    def build_vector_bindings(self, vector_result):
        error = self.crate_errors.pop(0)
        return StageResult(BuildStage.VECTOR_BINDINGS, error is None, 0.0, error)

    def build_python_layer(self, vector_result, bindings_result=None):
        self.python_builds += 1
        return StageResult(BuildStage.PYTHON_BINDINGS, True, 0.0)


@pytest.mark.parametrize(
    ("crate_errors", "built", "crates_left", "python_builds"),
    [
        pytest.param([None], VERSIONS[0], 0, 1, id="crate_builds"),
        pytest.param(
            [ErrorType.UPSTREAM_COMPILE, None], VERSIONS[1], 0, 1, id="upstream_once"
        ),
        pytest.param(
            [ErrorType.UPSTREAM_COMPILE] * 2, None, 0, 0, id="upstream_every_time"
        ),
        pytest.param([ErrorType.OUR_CODE_FAILURE, None], None, 1, 0, id="our_code"),
        pytest.param([ErrorType.DEPENDENCY_FAILURE, None], None, 1, 0, id="deps"),
    ],
)
def test_a_failed_crate_build_is_handled_as_a_failed_python_build_is(
    tmp_path, crate_errors, built, crates_left, python_builds
):
    system = RobustBuildSystem()
    stages = FixedStages(tmp_path, crate_errors)
    system.core_builder = stages

    result = system.robust_build()

    assert result.success is (built is not None)
    if built:
        assert result.vector_version == built
    assert len(stages.crate_errors) == crates_left
    assert stages.python_builds == python_builds
