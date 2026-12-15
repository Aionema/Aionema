"""PEP 517 wheel builder for a completely offline, standard-library-only SDK."""

import base64
import hashlib
from pathlib import Path
from zipfile import ZIP_DEFLATED, ZipFile

from aionema_plugin import __version__


def build_wheel(wheel_directory, config_settings=None, metadata_directory=None):
    root = Path(__file__).parent
    dist = f"aionema_plugin-{__version__}"
    info = f"{dist}.dist-info"
    filename = f"{dist}-py3-none-any.whl"
    records = []
    with ZipFile(Path(wheel_directory) / filename, "w", ZIP_DEFLATED) as archive:
        def add(name: str, data: bytes) -> None:
            archive.writestr(name, data)
            digest = base64.urlsafe_b64encode(hashlib.sha256(data).digest()).rstrip(b"=")
            records.append(f"{name},sha256={digest.decode('ascii')},{len(data)}\n")

        for module in ("__init__.py", "__main__.py", "dependencies.py"):
            path = f"aionema_plugin/{module}"
            add(path, (root / path).read_bytes())
        add(f"{info}/METADATA", (
            "Metadata-Version: 2.4\nName: aionema-plugin\n"
            f"Version: {__version__}\nRequires-Python: >=3.10\n"
            "License-Expression: AGPL-3.0-only\n"
            "Summary: Python SDK and local simulator for native Aionema plugins\n\n"
        ).encode())
        add(f"{info}/WHEEL", (
            b"Wheel-Version: 1.0\nGenerator: aionema-plugin\n"
            b"Root-Is-Purelib: true\nTag: py3-none-any\n"
        ))
        records.append(f"{info}/RECORD,,\n")
        archive.writestr(f"{info}/RECORD", "".join(records))
    return filename
