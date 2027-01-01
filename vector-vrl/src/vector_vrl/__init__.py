"""vector-vrl - run Vector's transform language (VRL) in Python, in-process.

Wraps the compiled `vector-bindings` extension, which links Vector's own VRL
compiler and runtime. This is the VRL language only - there is no
sources/transforms/sinks pipeline here.
"""

import time
import warnings
from importlib.metadata import PackageNotFoundError
from importlib.metadata import version as _pkg_version
from typing import TYPE_CHECKING

from .config_check import (
    ConfigCheck,
    TransformCheck,
    VectorValidation,
    validate_config,
    validate_config_with_vector,
)
from .production_patterns import (
    ProductionPatterns,
    get_apache_combined,
    get_docker_container,
    get_json_application,
    get_kubernetes_pods,
    get_nginx_access,
    production_patterns,
)
from .thg_performance import (
    THGMetrics,
    THGPerformanceAssessor,
    THGResult,
    quick_thg_assessment,
)
from .vector_test_utils import VectorTestRunner, remap_chain

# Import from the bundled vector-bindings extension. Type checkers take the
# names from the stub beside the compiled module and never see the runtime
# fallbacks below.
if TYPE_CHECKING:
    from ._bindings.vector_bindings import (
        EventResult,
        Vector,
        VrlResult,
        clear_enrichment_tables,
        execute_vrl,
        execute_vrl_with_secrets,
        get_vrl_performance,
        list_enrichment_tables,
        register_enrichment_table,
        validate_vrl,
    )

    _bindings_source = "bundled"
    _bindings_available = True
else:
    try:
        from ._bindings import (
            EventResult,
            Vector,
            VrlResult,
            clear_enrichment_tables,
            execute_vrl,
            execute_vrl_with_secrets,
            get_vrl_performance,
            list_enrichment_tables,
            register_enrichment_table,
            validate_vrl,
        )

        _bindings_source = "bundled"
        _bindings_available = True

    # Only a wheel shipped without its compiled extension gets here. There is
    # no fallback to a top-level `vector_bindings`: nobody owns that PyPI name.
    except ImportError as e:  # pragma: no cover
        _import_error = e
        _missing = (
            f"vector_vrl._bindings.vector_bindings did not import ({e}). Reinstall "
            "vector-vrl, or run `maturin develop --release` in vector-vrl/."
        )
        warnings.warn(_missing, RuntimeWarning, stacklevel=2)
        _bindings_available = False
        _bindings_source = "none"

        class _Unavailable:
            """Stands in for every name the extension exports. Calling it raises."""

            def __init__(self, *_args, **_kwargs):
                """Raise ImportError naming the module that did not import."""
                raise ImportError(_missing) from _import_error

        EventResult = Vector = VrlResult = _Unavailable
        execute_vrl = execute_vrl_with_secrets = validate_vrl = _Unavailable
        get_vrl_performance = register_enrichment_table = _Unavailable
        clear_enrichment_tables = list_enrichment_tables = _Unavailable


# Version information - read from the installed package's own metadata
# (stamped into pyproject.toml at release time by hyperi-ci stamp-version),
# never hardcoded here as a second value that could drift from it.
try:
    __version__ = _pkg_version("vector-vrl")
except PackageNotFoundError:  # pragma: no cover - editable/dev install, no metadata
    __version__ = "0.0.0+unknown"
__author__ = "HyperI"


def get_bindings_info():
    """Get information about available bindings."""
    return {
        "available": _bindings_available,
        "source": _bindings_source,
        "version": __version__,
        "bundled": _bindings_source == "bundled",
    }


# Re-export key components
__all__ = [
    "EventResult",
    "Vector",
    "VrlResult",
    "execute_vrl",
    # Same execution as execute_vrl, but each result also has the event's
    # secret store after the program ran
    "execute_vrl_with_secrets",
    "validate_vrl",
    "get_vrl_performance",
    "get_bindings_info",
    # Enrichment tables, registered before the VRL that uses them is compiled
    "register_enrichment_table",
    "clear_enrichment_tables",
    "list_enrichment_tables",
    # Vector-config checking
    "validate_config",
    "validate_config_with_vector",
    "ConfigCheck",
    "TransformCheck",
    "VectorValidation",
    # THG Performance Assessment
    "THGPerformanceAssessor",
    "THGMetrics",
    "THGResult",
    "quick_thg_assessment",
    "assess_vrl_performance",
    "execute_vector_pipeline",
    "VectorTestRunner",
    # Production Patterns
    "ProductionPatterns",
    "production_patterns",
    "get_apache_combined",
    "get_nginx_access",
    "get_json_application",
    "get_kubernetes_pods",
    "get_docker_container",
]


def assess_vrl_performance(
    vrl_code: str, test_logs: list, pattern_name: str = "custom"
) -> dict:  # pragma: no cover - delegates to thg_performance.py, outside the tested bindings surface
    """Assess VRL performance with THG scoring.

    Args:
        vrl_code: VRL code to test
        test_logs: List of test log entries
        pattern_name: Name for the pattern being tested

    Returns:
        dict: Complete THG assessment results
    """
    assessor = THGPerformanceAssessor()
    result = assessor.assess_pattern_performance(pattern_name, vrl_code, test_logs)

    return {
        "thg_score": result.thg_score,
        "performance_grade": result.performance_grade,
        "events_per_second": result.metrics.events_per_second,
        "bytes_per_second": result.metrics.bytes_per_second,
        "error_rate_percent": result.metrics.error_rate_percent,
        "recommendations": result.recommendations,
        "processing_time_seconds": result.metrics.processing_time_seconds,
    }


def execute_vector_pipeline(
    config: dict, input_data: list, timeout: float = 30
) -> dict:  # pragma: no cover - delegates to vector_test_utils.py, outside the tested bindings surface
    """Run a Vector config's remap transforms over `input_data` in a real Vector.

    The config's remap transforms run in the order their `inputs` chain them,
    each with its own options. Its sources and sinks are not used: the events
    come from `input_data` and what comes out is returned.

    Args:
        config: Vector configuration dictionary
        input_data: List of input log entries
        timeout: Seconds before the Vector run is killed and reported failed

    Returns:
        dict: Execution results with performance metrics

    Raises:
        ValueError: the transforms are not one chain of inline remaps.
    """
    transforms = remap_chain(config)
    runner = VectorTestRunner()

    start_time = time.time()
    success, results, error_msg = runner.run_remap_chain(
        transforms, input_data, "pipeline", timeout
    )
    end_time = time.time()

    processing_time = end_time - start_time
    events_processed = len(results) if success else 0
    throughput = events_processed / processing_time if processing_time > 0 else 0

    return {
        "success": success,
        "events_processed": events_processed,
        "processing_time_seconds": processing_time,
        "throughput_eps": throughput,
        "results": results if success else [],
        "error_message": error_msg if not success else None,
        "performance_summary": {
            "grade": "A+"
            if throughput >= 1000
            else "A"
            if throughput >= 500
            else "B"
            if throughput >= 250
            else "C"
            if throughput >= 100
            else "D"
            if throughput >= 50
            else "F",
            "thg_estimated": min(1000, throughput * 0.8 + 100),  # Quick THG estimate
        },
    }
