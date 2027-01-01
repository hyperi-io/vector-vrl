"""Core 3-stage build system for vector-vrl."""

import hashlib
import io
import os
import shutil
import subprocess
import tarfile
import tempfile
import time
from pathlib import Path

from common import BuildStage, ErrorType, StageResult, log_message
from dependency_sync import DependencyManager
from monitoring import BuildMonitor
from vector_detection import VectorDetector
from vector_pin import VECTOR_SOURCE_URL, current_source_sha256

# Imports the package, requires the bundled extension and runs one program, so
# neither an unrelated `vector` module nor a wheel without its extension passes.
_VERIFY_SCRIPT = (
    "from vector_vrl import execute_vrl, get_bindings_info\n"
    "info = get_bindings_info()\n"
    "assert info['bundled'], info\n"
    "assert execute_vrl('.ok = true', ['{}'])[0].events == [{'ok': True}]\n"
)


def verify_python_layer(python: Path, cwd: Path) -> bool:
    """Whether `python` imports vector_vrl with its bundled bindings and runs VRL."""
    try:
        result = subprocess.run(
            [str(python), "-c", _VERIFY_SCRIPT],
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            cwd=cwd,
            timeout=60,
            check=False,
        )
    except (OSError, subprocess.TimeoutExpired) as error:
        log_message(f"Python layer verification could not run: {error}")
        return False
    if result.returncode != 0:
        log_message(f"Python layer verification failed: {result.stderr.strip()[-500:]}")
        return False
    return True


class CoreBuildSystem:
    """Main orchestrator for 3-stage build process."""

    def __init__(self, project_root: Path):
        """Set up build directories and the detector, dependency, and monitor components."""
        self.project_root = project_root
        self.vector_dir = project_root / "vector"
        self.vector_vrl_dir = project_root / "vector-vrl"
        self.tmp_dir = project_root / ".tmp"
        self.tmp_dir.mkdir(exist_ok=True, parents=True)

        # Initialize components
        self.source_url = VECTOR_SOURCE_URL
        self.source_sha256 = current_source_sha256()
        self.detector = VectorDetector(project_root, self.vector_dir)
        self.dep_manager = DependencyManager(project_root, self.vector_dir)
        self.monitor = BuildMonitor(
            stall_timeout=600,  # 10 minutes
            verbose=os.environ.get("VECTOR_VRL_VERBOSE", "").lower() == "true",
        )

    def download_vector(self, version: str) -> bool:
        """Put `version`'s source in `vector/`, if its archive has the pinned sha256."""
        from scalo.http import HttpClient

        log_message(f"Downloading Vector {version} source...")
        try:
            if self.vector_dir.exists():
                shutil.rmtree(self.vector_dir)
            with HttpClient(timeout=60.0, follow_redirects=True) as client:
                response = client.get(self.source_url.format(version=version))
            if response.status_code != 200:
                log_message(f"Download failed: HTTP {response.status_code}")
                return False
            digest = hashlib.sha256(response.content).hexdigest()
            if digest != self.source_sha256:
                log_message(
                    f"Source sha256 {digest} is not the pinned {self.source_sha256}"
                )
                return False
            with tempfile.TemporaryDirectory(dir=self.tmp_dir) as extract:
                # extractall's filter="data" refuses absolute paths, `..` and links out of the target.
                # nosemgrep: trailofbits.python.tarfile-extractall-traversal.tarfile-extractall-traversal
                with tarfile.open(
                    fileobj=io.BytesIO(response.content), mode="r:gz"
                ) as tar:
                    tar.extractall(extract, filter="data")
                source = next(Path(extract).glob("vector-*"), None)
                if source is None:
                    log_message("No vector directory found in the archive")
                    return False
                shutil.move(source, self.vector_dir)
        except Exception as e:
            log_message(f"Vector download failed: {e}")
            return False
        log_message(f"Vector {version} ready in /vector")
        return True

    def _run_stage(
        self,
        name: str,
        command: list[str],
        log_file: Path,
        env: dict[str, str],
        cwd: Path,
    ) -> bool:
        """Run one build command in its own process group, with its output in `log_file`."""
        with open(log_file, "w", encoding="utf-8") as f:
            process = subprocess.Popen(
                command,
                stdout=f,
                stderr=subprocess.STDOUT,
                env=env,
                cwd=cwd,
                start_new_session=True,
            )
        return self.monitor.monitor_intelligent_build(process, name, log_file)

    def _stage_error(self, log_file: Path) -> tuple:
        return self.monitor.analyze_stage_error(
            log_file.read_text(encoding="utf-8", errors="replace")
        )

    def build_vector_core(self, version: str) -> StageResult:
        """Stage 1: Build Vector core."""
        log_message(f"Building Vector core {version}")

        start_time = time.time()
        log_file = self.tmp_dir / f"vector_{version}.log"

        if not (self.vector_dir / "Cargo.toml").exists():
            return StageResult(
                BuildStage.VECTOR_CORE,
                False,
                0,
                ErrorType.VECTOR_CORE_FAILURE,
                "No Vector source",
            )

        env = os.environ.copy()
        env["RUSTFLAGS"] = "-C linker=gcc"
        # Use system libraries instead of building from source (fixes GCC 15+ compatibility)
        env["OPENSSL_NO_VENDOR"] = "1"
        env["OPENSSL_STATIC"] = "0"
        # Disable Kerberos to avoid krb5-src GCC 15+ compatibility issues
        env["CARGO_FEATURE_GSSAPI"] = "0"
        env["LIBZ_SYS_STATIC"] = "0"

        success = self._run_stage(
            "Vector Core",
            [
                "cargo",
                "build",
                "--release",
                "--lib",
                "--features",
                "sources-file,sinks-file,sinks-console,transforms-remap",
                "--no-default-features",  # Disable default features that include Kerberos
            ],
            log_file,
            env,
            self.vector_dir,
        )
        build_time = time.time() - start_time

        if success:
            log_message(f"Vector core: {build_time:.1f}s")
            return StageResult(BuildStage.VECTOR_CORE, True, build_time)
        error_type, error_msg = self._stage_error(log_file)
        return StageResult(
            BuildStage.VECTOR_CORE, False, build_time, error_type, error_msg
        )

    def build_vector_bindings(self, vector_result: StageResult) -> StageResult:
        """Stage 2: Build Vector bindings using Vector core artifacts (READ ONLY)."""
        log_message("Building Vector bindings layer")

        if not vector_result.success:
            return StageResult(
                BuildStage.VECTOR_BINDINGS,
                False,
                0,
                ErrorType.DEPENDENCY_FAILURE,
                "Vector core failed",
            )

        # Check if vector-bindings directory exists
        bindings_dir = self.project_root / "vector-bindings"
        if not bindings_dir.exists() or not (bindings_dir / "Cargo.toml").exists():
            log_message("Vector-bindings not configured - skipping stage")
            return StageResult(
                BuildStage.VECTOR_BINDINGS, True, 0
            )  # Success (not required)

        start_time = time.time()
        log_file = self.tmp_dir / f"bindings_{int(time.time())}.log"

        # Setup environment to link against read-only Vector artifacts
        env = os.environ.copy()
        env.update(
            {
                "RUSTFLAGS": f"-C linker=gcc -L {self.vector_dir}/target/release -L {self.vector_dir}/target/release/deps",
                "VECTOR_LIB_DIR": str(self.vector_dir / "target" / "release"),
                "VECTOR_DEPS_DIR": str(self.vector_dir / "target" / "release" / "deps"),
                # Ensure Vector artifacts are available for linking
                "LD_LIBRARY_PATH": f"{self.vector_dir}/target/release:{os.environ.get('LD_LIBRARY_PATH', '')}",
            }
        )

        log_message(
            f"Linking against Vector artifacts in {self.vector_dir}/target/release"
        )

        success = self._run_stage(
            "Vector Bindings",
            ["cargo", "build", "--lib", "--jobs", str(os.cpu_count() or 4)],
            log_file,
            env,
            bindings_dir,
        )
        build_time = time.time() - start_time

        if success:
            log_message(f"Vector bindings: {build_time:.1f}s")
            return StageResult(BuildStage.VECTOR_BINDINGS, True, build_time)
        error_type, error_msg = self._stage_error(log_file)
        log_message(f"Vector bindings failed: {error_type.value}")
        return StageResult(
            BuildStage.VECTOR_BINDINGS, False, build_time, error_type, error_msg
        )

    def build_python_layer(
        self, vector_result: StageResult, bindings_result: StageResult | None = None
    ) -> StageResult:
        """Stage 3: Build Python bindings using Vector core and optional bindings artifacts."""
        log_message("Building Python layer")

        if not vector_result.success:
            return StageResult(
                BuildStage.PYTHON_BINDINGS,
                False,
                0,
                ErrorType.DEPENDENCY_FAILURE,
                "Vector core failed",
            )

        start_time = time.time()
        log_file = self.tmp_dir / f"python_{int(time.time())}.log"

        env = os.environ.copy()
        env.update(
            {
                "RUSTFLAGS": f"-C linker=gcc -L {self.vector_dir}/target/release",
                "PYO3_USE_ABI3_FORWARD_COMPATIBILITY": "1",
                "SKIP_VECTOR_UPDATE": "1",
            }
        )

        # Add bindings artifacts to environment if available
        if bindings_result and bindings_result.success:
            bindings_lib_dir = (
                self.project_root / "vector-bindings" / "target" / "debug"
            )
            if bindings_lib_dir.exists():
                env["RUSTFLAGS"] += f" -L {bindings_lib_dir}"

        success = self._run_stage(
            "Python Layer",
            ["uv", "run", "maturin", "develop"],
            log_file,
            env,
            self.vector_vrl_dir,
        )
        build_time = time.time() - start_time

        if success and verify_python_layer(
            self.vector_vrl_dir / ".venv" / "bin" / "python", self.vector_vrl_dir
        ):
            log_message(f"Python layer: {build_time:.1f}s")
            return StageResult(BuildStage.PYTHON_BINDINGS, True, build_time)

        error_type, error_msg = self._stage_error(log_file)
        return StageResult(
            BuildStage.PYTHON_BINDINGS, False, build_time, error_type, error_msg
        )
