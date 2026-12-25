"""Build release archives from a public Git revision and the locked Cargo graph."""

import argparse
import hashlib
import json
import os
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


def binary(output, platform, target, bin_dir):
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
        docker_on_mac = ""
        if apple:
            shutil.copy2(ROOT / "packaging" / "mps-bridge.sh", folder / "mps-bridge.sh")
            for filename in ("compose.release.yaml", "compose.mps.yaml"):
                shutil.copy2(ROOT / filename, folder / filename)
            docker_on_mac = (
                "Docker Desktop + Apple GPU · In this folder, run the following in two terminals. "
                "Keep the first terminal open. Skip the native launcher for this setup.\n"
                "Docker Desktop + Apple GPU · 请在解压目录打开两个终端，分别运行以下命令。"
                "保留第一个终端。使用容器时无需启动原生管理台。\n"
                "1. sh ./mps-bridge.sh ./aionema\n"
                "2. docker compose -f compose.release.yaml -f compose.mps.yaml up -d\n\n"
            )
        (folder / "START-HERE.txt").write_text(
            f"Aionema 恒宇 {VERSION}\n\n{docker_on_mac}Extract the whole archive and run {launcher.name}. "
            "The console opens in your browser. Sign in as deployer with the initial token shown once "
            "in the terminal or supplied through AIONEMA_ADMIN_TOKEN. Set a password to continue. "
            "Use at least 8 characters with uppercase and lowercase letters, a digit and a symbol. "
            "To change it later, open Web interface → Change password. "
            "Keep the terminal open while using the host.\n\n"
            "The launcher uses a separate data directory "
            "for this version unless you set AIONEMA_DATA.\n\n"
            f"完整解压后运行 {launcher.name}，浏览器会打开管理台。使用账号 deployer 和终端首次显示的令牌登录。"
            "如设置了 AIONEMA_ADMIN_TOKEN，请使用该变量的初始值。首次登录须设置密码，"
            "至少 8 个字符，包含大写字母、小写字母、数字和符号。以后可在「WebUI 配置 → 修改登录密码」更换。"
            "服务运行时保留该终端。\n\n"
            "启动器默认使用当前版本独立的数据目录。"
            "设置 AIONEMA_DATA 可指定其他目录。\n\n"
            "Name your Life after signing in, or set AIONEMA_LIFE_NAME before the first launch.\n"
            "首次登录后为主体命名，也可以在首次启动前设置 AIONEMA_LIFE_NAME。\n\n"
            "English deployment guide · https://docs.aionema.chat/en/deploy/\n"
            "中文部署指南 · https://docs.aionema.chat/deploy/\n"
            "部署提示词 · https://docs.aionema.chat/deploy-prompt.md\n\n"
            "Plugin SDK / 插件开发工具 · https://github.com/Aionema/Aionema-SDK (Python 3.10+)\n"
            f"Research / 研究文档 · {REPO}/tree/v{VERSION}/docs\n", encoding="utf-8")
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
