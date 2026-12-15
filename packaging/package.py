"""Build release archives from a public Git revision and the locked Cargo graph."""

import argparse
import hashlib
import json
import os
import re
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile
import tomllib
import zipfile


ROOT = Path(__file__).resolve().parents[1]
REPO = "https://github.com/Aionema/Aionema"
VERSION = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]["package"]["version"]
BINARIES = ("aionema", "aionema-replay", "aionema-ledger", "aionema-study", "aionema-attention", "aionema-reflect", "aionema-society", "aionema-import", "aionema-ethos")
SOURCE_URL = f"{REPO}/releases/download/v{VERSION}/aionema-{VERSION}-source.tar.gz"


def capture(*args, cwd=ROOT, env=None):
    return subprocess.check_output(args, cwd=cwd, env=env, text=True).strip()


def checksum(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def write_checksum(path):
    path.with_name(path.name + ".sha256").write_text(f"{checksum(path)}  {path.name}\n")


def revision():
    value = os.environ.get("AIONEMA_BUILD_REVISION")
    if not value:
        embedded = ROOT / "SOURCE_REVISION"
        value = embedded.read_text().strip() if embedded.is_file() else capture("git", "rev-parse", "HEAD")
    if len(value) not in (40, 64) or any(c not in "0123456789abcdef" for c in value):
        raise ValueError("A full Git revision is required for a release archive")
    return value


def notices(output, target=None):
    args = ["cargo", "metadata", "--all-features", "--locked", "--format-version", "1"]
    if target:
        args += ["--filter-platform", target]
    graph = json.loads(capture(*args))
    reached = {n["id"] for n in graph["resolve"]["nodes"]}
    packages = sorted((p for p in graph["packages"] if p["id"] in reached and p["source"]),
                      key=lambda p: (p["name"], p["version"]))
    output.mkdir(parents=True, exist_ok=True)
    with (output / "THIRD-PARTY-NOTICES.txt").open("w", encoding="utf-8", newline="\n") as out:
        out.write("Third-party components in the locked Cargo graph\n\n")
        for p in packages:
            base = Path(p["manifest_path"]).parent
            out.write(f"\n===== {p['name']} {p['version']} =====\n")
            out.write(f"License: {p['license'] or 'see supplied license file'}\n")
            out.write(f"Source: https://crates.io/crates/{p['name']}/{p['version']}\n")
            candidates = set()
            for item in base.iterdir():
                name = item.name.upper()
                if name.startswith(("LICEN", "COPYING", "NOTICE", "COPYRIGHT", "UNLICENSE")):
                    if item.is_file():
                        candidates.add(item)
                    elif item.is_dir():
                        candidates.update(v for v in item.rglob("*") if v.is_file())
            if p.get("license_file"):
                candidates.add(base / p["license_file"])
            for item in sorted(candidates):
                if not item.resolve().is_relative_to(base.resolve()) or not item.is_file():
                    continue
                try:
                    content = item.read_text(encoding="utf-8")
                except UnicodeDecodeError:
                    continue
                out.write(f"\n[{item.relative_to(base)}]\n{content.rstrip()}\n")
        out.write(f"\nThe full dependency sources as distributed by their authors are included in {SOURCE_URL}\n")


def source(output):
    rev = revision()
    name = f"aionema-{VERSION}-source"
    output.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as temp:
        temp = Path(temp)
        tree = temp / name
        tree.mkdir()
        tracked = temp / "tracked.tar"
        subprocess.run(["git", "archive", "--format=tar", "-o", str(tracked), rev], cwd=ROOT, check=True)
        with tarfile.open(tracked) as archive:
            for member in archive:
                path = Path(member.name)
                if path.is_absolute() or ".." in path.parts or not (member.isdir() or member.isfile()):
                    raise ValueError(f"Unexpected source tree entry: {path}")
                if member.isdir():
                    (tree / path).mkdir(parents=True, exist_ok=True)
                else:
                    (tree / path).parent.mkdir(parents=True, exist_ok=True)
                    with archive.extractfile(member) as src, (tree / path).open("wb") as dst:
                        shutil.copyfileobj(src, dst)
                    (tree / path).chmod(member.mode)
        (tree / "SOURCE_REVISION").write_text(rev + "\n")
        config = capture("cargo", "vendor", "--locked", "--versioned-dirs", "vendor", cwd=tree)
        assert tomllib.loads(config)["source"]["crates-io"]["replace-with"]
        (tree / ".cargo").mkdir(exist_ok=True)
        (tree / ".cargo/config.toml").write_text(config + "\n")
        bundle = output / f"{name}.tar.gz"
        with tarfile.open(bundle, "w:gz", compresslevel=5) as archive:
            archive.add(tree, arcname=name)
    write_checksum(bundle)
    print(bundle)


def check_sdk():
    """Keep bundled SDK metadata and first-party examples on the preview line."""
    root = ROOT / "sdk" / "python"
    if not re.fullmatch(r"0\.\d+\.\d+-alpha\.\d+", VERSION):
        raise ValueError("Expected a 0.x alpha release for the preview SDK")
    version = capture(sys.executable, "-B", "-S", "-m", "aionema_plugin", "--version", cwd=root)
    if version != VERSION:
        raise ValueError("The bundled Python SDK must match the preview version")
    for name in ("starlight", "hooks", "observer", "units", "filters", "compass", "catchup", "sparkline", "fieldnote"):
        manifest = json.loads((root / "examples" / name / "manifest.json").read_bytes())
        if manifest["version"] != VERSION:
            raise ValueError(f"{name} must match the preview version")


def binary(output, platform, target, bin_dir):
    check_sdk()
    name = f"aionema-{VERSION}-{platform}"
    windows = platform.startswith("windows-")
    apple = platform.startswith("macos-")
    output.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as temp:
        folder = Path(temp) / name
        folder.mkdir()
        for binary_name in BINARIES:
            filename = binary_name + (".exe" if windows else "")
            shutil.copy2(bin_dir / filename, folder / filename)
        (folder / "examples").mkdir()
        for filename in ("recall-policy.wat", "recall-policy.wasm"):
            shutil.copy2(ROOT / "docs" / "guides" / filename, folder / "examples" / filename)
        shutil.copy2(ROOT / "LICENSE", folder / "LICENSE")
        sdk = folder / "sdk" / "python"
        for path in ("pyproject.toml", "build_sdk.py", "aionema_plugin/__init__.py",
                     "aionema_plugin/__main__.py", "examples/starlight/manifest.json",
                     "examples/starlight/plugin.py", "examples/hooks/manifest.json",
                     "examples/hooks/plugin.py", "examples/observer/manifest.json",
                     "examples/observer/plugin.py", "examples/units/manifest.json",
                     "examples/units/plugin.py", "examples/filters/manifest.json",
                     "examples/filters/plugin.py", "aionema_plugin/dependencies.py",
                     "examples/catchup/manifest.json", "examples/catchup/plugin.py",
                     "examples/sparkline/manifest.json", "examples/sparkline/plugin.py",
                     "examples/compass/manifest.json", "examples/compass/plugin.py",
                     "examples/compass/build_wheels.py", "examples/fieldnote/manifest.json",
                     "examples/fieldnote/plugin.py"):
            (sdk / path).parent.mkdir(exist_ok=True, parents=True)
            shutil.copyfile(ROOT / "sdk" / "python" / path, sdk / path)
        notices(folder, target)
        (folder / "SOURCE.txt").write_text(
            f"Aionema {VERSION}\nGNU AGPL-3.0-only\nRevision: {revision()}\n"
            f"Corresponding source (including vendored dependencies): {SOURCE_URL}\n"
            f"Repository: {REPO}/tree/{revision()}\n", encoding="utf-8")
        if windows:
            launcher = folder / "Start Aionema.cmd"
            launcher.write_bytes(b'@echo off\r\n"%~dp0aionema.exe" launch\r\nif errorlevel 1 pause\r\n')
        else:
            launcher = folder / ("Start Aionema.command" if apple else "Start Aionema.sh")
            launcher.write_text('#!/bin/sh\nset -eu\ncd "$(dirname "$0")"\nexec ./aionema launch\n', newline="\n")
            launcher.chmod(0o755)
        (folder / "START-HERE.txt").write_text(
            f"Aionema 恒宇 {VERSION}\n\nExtract the whole archive and run {launcher.name}. "
            "The console opens in your browser. The first launch displays the deployer token once. "
            "Keep the terminal open while using the host.\n\n"
            "The launcher uses a separate data directory "
            "for this version unless you set AIONEMA_DATA.\n\n"
            f"完整解压后运行 {launcher.name}，浏览器会打开管理台。首次启动在终端显示部署者令牌，"
            "服务运行时保留该终端。\n\n"
            "启动器默认使用当前版本独立的数据目录。"
            "设置 AIONEMA_DATA 可指定其他目录。\n\n"
            "Plugin SDK / 插件开发工具: sdk/python (Python 3.10+)\n"
            f"English: {REPO}/blob/v{VERSION}/docs/guides/deploy.en.md\n"
            f"简体中文: {REPO}/blob/v{VERSION}/docs/guides/deploy.zh-CN.md\n", encoding="utf-8")
        bundle = output / (name + (".zip" if windows or apple else ".tar.gz"))
        if windows or apple:
            with zipfile.ZipFile(bundle, "w", zipfile.ZIP_DEFLATED, compresslevel=6) as archive:
                for file in sorted(folder.rglob("*")):
                    if file.is_file():
                        archive.write(file, file.relative_to(folder.parent).as_posix())
        else:
            with tarfile.open(bundle, "w:gz", compresslevel=5) as archive:
                archive.add(folder, arcname=name)
    write_checksum(bundle)
    print(bundle)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)
    for command in ("source", "notices", "binary"):
        arguments = sub.add_parser(command)
        arguments.add_argument("--out", type=Path, required=True)
        if command in ("notices", "binary"):
            arguments.add_argument("--target")
        if command == "binary":
            arguments.add_argument("--platform", required=True)
            arguments.add_argument("--bin-dir", type=Path, default=ROOT / "target/release")
    options = parser.parse_args()
    if options.command == "source":
        source(options.out.resolve())
    elif options.command == "binary":
        binary(options.out.resolve(), options.platform, options.target, options.bin_dir.resolve())
    else:
        notices(options.out.resolve(), options.target)
