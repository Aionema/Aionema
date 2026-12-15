"""Build the two versions of the example and their shared dependency offline. Pass a new directory."""

import base64
import hashlib
from pathlib import Path
import sys
import zipfile


def build(root: Path, name: str, version: str, code: str, requires: str = "") -> None:
    stem = f"{name}-{version}"
    metadata = f"{stem}.dist-info"
    files = {
        f"{name}.py": code,
        f"{metadata}/METADATA": (f"Metadata-Version: 2.1\nName: {name.replace('_', '-')}\n"
                                 f"Version: {version}\nLicense: AGPL-3.0-only\n{requires}\n"),
        f"{metadata}/WHEEL": "Wheel-Version: 1.0\nRoot-Is-Purelib: true\nTag: py3-none-any\n",
    }
    records = []
    with zipfile.ZipFile(root / f"{stem}-py3-none-any.whl", "x") as wheel:
        for path, content in files.items():
            data = content.encode()
            digest = base64.urlsafe_b64encode(hashlib.sha256(data).digest()).decode().rstrip("=")
            records.append(f"{path},sha256={digest},{len(data)}\n")
            wheel.writestr(zipfile.ZipInfo(path), data)
        wheel.writestr(zipfile.ZipInfo(f"{metadata}/RECORD"),
                       "".join(records) + f"{metadata}/RECORD,,\n")


if __name__ == "__main__":
    directory = Path(sys.argv[1])
    directory.mkdir(parents=True, exist_ok=False)
    build(directory, "aionema_example_sector", "1.0",
          "def sector(angle, count):\n    return (angle * count + 180) // 360 % count\n")
    for number, names in (("1.0", "N NE E SE S SW W NW"),
                          ("2.0", "North Northeast East Southeast South Southwest West Northwest")):
        build(directory, "aionema_example_bearing", number,
              'from aionema_example_sector import sector\n'
              f'POINTS = "{names}".split()\n\n'
              'def direction(angle):\n    return POINTS[sector(angle, len(POINTS))]\n',
              'Requires-Dist: aionema-example-sector==1.0\n')
