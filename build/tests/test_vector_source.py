"""The Vector source download against its pinned sha256, from a local server."""

import hashlib
import io
import tarfile
import threading
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer

import pytest

from core_build import CoreBuildSystem


def _source_archive(path):
    body = b'[package]\nname = "vector"\nversion = "0.1.0"\n'
    member = tarfile.TarInfo("vector-0.1.0/Cargo.toml")
    member.size = len(body)
    with tarfile.open(path, "w:gz") as archive:
        archive.addfile(member, io.BytesIO(body))
    return hashlib.sha256(path.read_bytes()).hexdigest()


@pytest.fixture
def served(tmp_path):
    """A directory served over HTTP, and the sha256 of the archive in it."""
    root = tmp_path / "served"
    root.mkdir()
    digest = _source_archive(root / "v0.1.0.tar.gz")
    handler = partial(SimpleHTTPRequestHandler, directory=str(root))
    server = ThreadingHTTPServer(("127.0.0.1", 0), handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    yield f"http://127.0.0.1:{server.server_port}/{{version}}.tar.gz", digest
    server.shutdown()
    server.server_close()


@pytest.mark.parametrize(
    ("matches", "downloaded"),
    [(True, True), (False, False)],
    ids=["pinned", "tampered"],
)
def test_the_source_is_kept_when_its_sha256_is_the_pinned_one(
    tmp_path, served, matches, downloaded
):
    url, digest = served
    system = CoreBuildSystem(tmp_path / "project")
    system.source_url = url
    system.source_sha256 = digest if matches else "0" * 64

    assert system.download_vector("v0.1.0") is downloaded
    assert (system.vector_dir / "Cargo.toml").exists() is downloaded
