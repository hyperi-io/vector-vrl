"""`build_system.py --skip-vector` against a crate that doesn't build.

The stages run for real: `cargo` reads the broken manifest and fails.
"""

import sys

import pytest

import build_system


def _built_vector_tree(root):
    """A `vector/` checkout that build detection reads as already built."""
    deps = root / "vector" / "target" / "release" / "deps"
    deps.mkdir(parents=True)
    (deps / "libvector.rlib").write_bytes(b"")
    (root / "vector" / "Cargo.toml").write_text(
        '[package]\nname = "vector"\nversion = "0.1.0"\n', encoding="utf-8"
    )


def test_skip_vector_stops_at_a_crate_that_does_not_build(
    tmp_path, monkeypatch, capsys
):
    _built_vector_tree(tmp_path)
    (tmp_path / "vector-bindings").mkdir()
    (tmp_path / "vector-bindings" / "Cargo.toml").write_text(
        "not a manifest [", encoding="utf-8"
    )
    (tmp_path / "vector-vrl").mkdir()
    monkeypatch.setattr(sys, "argv", ["build_system.py", "--skip-vector"])

    with pytest.raises(SystemExit) as stopped:
        build_system.main(tmp_path)

    assert stopped.value.code == 1
    output = capsys.readouterr().out
    assert "Vector bindings failed" in output
    assert "Building Python layer" not in output
