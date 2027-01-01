#!/usr/bin/env python3
"""Main 3-Stage Build System for vector-vrl.

Modular design with intelligent monitoring and auto-detection
"""

import os
import shutil
import signal
import sys
import time
from pathlib import Path

from common import BuildResult, BuildStage, StageResult, log_message
from core_build import CoreBuildSystem
from vector_pin import pinned_release


class RobustBuildSystem:
    """Main entry point for vector-vrl 3-stage build system."""

    def __init__(self, project_root: Path | None = None):
        """Set up the project root and the core build system."""
        self.project_root = project_root or Path(__file__).parent.parent
        self.core_builder = CoreBuildSystem(self.project_root)

    def robust_build(self) -> BuildResult:
        """Build the pinned Vector release, then the bindings crate and the package."""
        log_message("3-Stage Build: Vector -> Bindings -> Python")
        failed = BuildResult(False, "failed", 0, {})

        version = pinned_release()
        if version is None:
            log_message("No Vector release is pinned in vector-vrl/tests/conftest.py")
            return failed
        log_message(f"Vector {version}")
        start_time = time.time()

        # Auto-detect existing Vector build
        existing_build = self.core_builder.detector.detect_vector_build_info()

        if existing_build and not self.core_builder.detector.should_rebuild_vector(
            existing_build, version
        ):
            # Use existing build
            vector_result = StageResult(
                BuildStage.VECTOR_CORE,
                True,
                0.0,
                error_message=f"Using existing Vector {existing_build['version']} build",
            )
            log_message(
                f"Skipping Vector build - using existing {existing_build['version']}"
            )
        else:
            if not self.core_builder.download_vector(version):
                return failed
            vector_result = self.core_builder.build_vector_core(version)

        if not vector_result.success:
            return failed

        # Stage 1.5: Sync dependencies with Vector
        self.core_builder.dep_manager.sync_vector_dependencies(version)
        self.core_builder.dep_manager.auto_fix_vector_bindings()

        # Stage 2: Vector bindings
        bindings_result = self.core_builder.build_vector_bindings(vector_result)
        if not bindings_result.success:
            return failed

        # Stage 3: Python bindings
        python_result = self.core_builder.build_python_layer(
            vector_result, bindings_result
        )
        if not python_result.success:
            return failed

        total_time = time.time() - start_time
        stage_results = {
            BuildStage.VECTOR_CORE: vector_result,
            BuildStage.VECTOR_BINDINGS: bindings_result,
            BuildStage.PYTHON_BINDINGS: python_result,
        }
        log_message(f"Success with {version} in {total_time:.1f}s!")
        return BuildResult(True, version, total_time, stage_results)


def main(project_root: Path | None = None):
    """Run the 3-stage build system from the command line."""
    import argparse

    parser = argparse.ArgumentParser(description="3-stage build for vector-vrl")
    parser.add_argument("--clean", action="store_true", help="Clean artifacts")
    parser.add_argument("--verbose", "-v", action="store_true", help="Verbose output")
    parser.add_argument(
        "--test-flow",
        action="store_true",
        help="Test build flow without heavy compilation",
    )
    parser.add_argument(
        "--skip-vector",
        action="store_true",
        help="Skip Vector build (test stages 2-3 only)",
    )

    args = parser.parse_args()

    if args.verbose:
        os.environ["VECTOR_VRL_VERBOSE"] = "true"

    build_system = RobustBuildSystem(project_root)

    # Test mode - just test the build flow logic
    if args.test_flow:
        log_message("Testing build flow without heavy compilation...")

        # Test auto-detection
        existing_build = build_system.core_builder.detector.detect_vector_build_info()
        if existing_build:
            log_message(
                f"Auto-detection works: Found Vector {existing_build['version']}"
            )
        else:
            log_message("No existing Vector build detected")

        log_message(f"Pinned release: {pinned_release()}")

        # Test dependency sync
        if existing_build:
            sync_success = (
                build_system.core_builder.dep_manager.sync_vector_dependencies(
                    f"v{existing_build['version']}"
                )
            )
            log_message(f"Dependency sync works: {sync_success}")

        log_message("Build flow test completed successfully!")
        return

    # Skip Vector mode - test stages 2-3 only
    if args.skip_vector:
        log_message("Skip Vector mode - testing stages 2-3 only...")

        # Check if Vector artifacts exist for stages 2-3
        existing_build = build_system.core_builder.detector.detect_vector_build_info()
        if not existing_build:
            log_message("No Vector build found - cannot skip Vector stage")
            log_message("Run without --skip-vector to build Vector first")
            sys.exit(1)

        # Create mock vector result for stages 2-3
        vector_result = StageResult(
            BuildStage.VECTOR_CORE,
            True,
            0.0,
            error_message=f"Using existing Vector {existing_build['version']} build",
        )

        # Test Stage 2: Vector bindings
        build_system.core_builder.dep_manager.sync_vector_dependencies(
            f"v{existing_build['version']}"
        )
        build_system.core_builder.dep_manager.auto_fix_vector_bindings()
        bindings_result = build_system.core_builder.build_vector_bindings(vector_result)

        # Test Stage 3: Python bindings, which only a built crate reaches
        if (
            bindings_result.success
            and build_system.core_builder.build_python_layer(
                vector_result, bindings_result
            ).success
        ):
            log_message("Stages 2-3 completed successfully!")
            sys.exit(0)
        log_message("Stages 2-3 failed")
        sys.exit(1)

    if args.clean:
        log_message("Cleaning...")
        for cleanup in ["target", ".tmp", "vector"]:
            path = build_system.project_root / cleanup
            if path.exists():
                shutil.rmtree(path)

    result = build_system.robust_build()

    sys.exit(0 if result.success else 1)


if __name__ == "__main__":
    # SIGTERM unwinds as Ctrl-C does, so a running build's process group is killed.
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))
    main()
