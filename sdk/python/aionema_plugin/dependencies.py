"""Install an approved set of wheels in a new staging directory.

This helper is embedded in the host. It never imports plugins or their
packages. The worker uses -S and adds only the sealed target to its path.
"""
import contextlib
import email.parser
import importlib.util
import json
import os
from pathlib import Path
import runpy
import sys
import zipfile
from urllib.parse import urlsplit


def check(condition):
    if not condition:
        raise ValueError()


def local_sources(root):
    # A dedicated wheelhouse never delegates resolution to extra locations.
    check(root.is_absolute() and root.is_dir())
    files = []
    for path in root.glob("*.whl"):
        check(path.is_file() and not path.is_symlink() and len(files) < 1024)
        with zipfile.ZipFile(path) as wheel:
            metadata, = [v for v in wheel.infolist() if v.filename.endswith(".dist-info/METADATA")]
            check(metadata.file_size <= 2 * 1024**2)
            fields = email.parser.BytesHeaderParser().parsebytes(wheel.read(metadata))
            check(not any("@" in str(item) for item in fields.get_all("Requires-Dist", [])))
        files.append("--find-links=" + path.as_uri())
    check(files)
    return ["--no-index", *files]


def install():
    if importlib.util.find_spec("pip") is None:
        return 2
    request = json.loads(Path("requirements.json").read_bytes())
    offline = request["source"] == "local"
    if offline:
        try:
            sources = local_sources(Path(request["directory"]))
        except Exception:
            return 3
    else:
        check(request["source"] == "pypi")
        sources = ["--index-url=https://pypi.org/simple"]
    # All resolution stays in this process. No source builds, VCS clients,
    # credential helpers, secondary indexes or user configuration.
    def policy(event, args):
        if event == "subprocess.Popen":
            raise PermissionError()
        if offline and event in {"socket.connect", "socket.getaddrinfo"}:
            raise PermissionError()
        if event == "socket.getaddrinfo" and args[0] not in {"pypi.org", "files.pythonhosted.org"}:
            raise PermissionError()

    sys.addaudithook(policy)
    os.environ["PIP_CONFIG_FILE"] = os.devnull
    sys.argv = ["pip", "--isolated", "--disable-pip-version-check", "--no-cache-dir",
                "--no-input", "--retries=1", "--timeout=15", "install", "--quiet",
                "--ignore-installed", "--only-binary=:all:", "--no-compile",
                "--no-warn-script-location", "--target=site", "--report=report.json",
                *sources, *request["specs"]]
    try:
        runpy.run_module("pip", run_name="__main__")
    except SystemExit as exc:
        if exc.code:
            return 4
    report = Path("report.json")
    check(report.stat().st_size <= 32 * 1024**2)
    data = json.loads(report.read_bytes())
    check(data["version"] == "1" and 1 <= len(data["install"]) <= 128)
    packages = []
    for item in data["install"]:
        link = item["download_info"]
        url = urlsplit(link["url"])
        check(url.path.lower().endswith(".whl"))
        check((url.scheme == "file" and not url.netloc) if offline
              else (url.scheme == "https" and url.netloc == "files.pythonhosted.org"))
        metadata = item["metadata"]
        check(not any("@" in r for r in metadata.get("requires_dist", [])))
        check(not item.get("is_direct", False))
        archive = link["archive_info"]
        digest = archive.get("hashes", {}).get("sha256")
        if not digest and archive.get("hash", "").startswith("sha256="):
            digest = archive["hash"][7:]
        check(digest)
        packages.append(dict(name=metadata["name"], version=metadata["version"], sha256=digest))
    packages.sort(key=lambda p: p["name"].lower())
    report.unlink()
    Path("requirements.json").unlink()
    Path("resolved.json").write_text(json.dumps(packages), encoding="utf-8")
    return 0


if __name__ == "__main__":
    try:
        with open(os.devnull, "w") as log, contextlib.redirect_stdout(log), contextlib.redirect_stderr(log):
            result = install()
    except Exception:
        result = 5
    sys.exit(result)
