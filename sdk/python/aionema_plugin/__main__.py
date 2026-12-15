"""Create, inspect, package and explicitly simulate native plugins."""

from __future__ import annotations

import argparse
import ast
import base64
import hashlib
from importlib.resources import files
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import unicodedata

from . import (
    Image, _IMAGE_BASE64, PluginError, Storage, _ARGUMENT_KINDS, _AUDIENCES, _CONFIG_LIMIT, _EVENTS, _HOOKS, _INPUT_LIMIT, _KINDS,
    _MAX_PARAMETERS, _OUTPUT_LIMIT, _STATUSES, _check_hook_output, _decode, _encode, _event_input, _event_kind,
    _FILTERS, _filter_input, _hook_input, _input_text, _key, _order, _require, _setting, _text, _tool_input, __release__,
)

FORMAT = "aionema.plugin.v1"
EXTENSION = ".aionema-plugin"
SOURCE_LIMIT = 128 * 1024
MANIFEST_LIMIT = 64 * 1024
PACKAGE_LIMIT = 512 * 1024
_ID = re.compile(r"[a-z][a-z0-9._-]{2,79}")
_PART = r"(0|[1-9][0-9]{0,9})"
_VERSION = re.compile(rf"{_PART}\.{_PART}\.{_PART}(?:-alpha\.{_PART})?")
_PREAMBLE = '''from aionema_plugin import Context, Plugin

plugin = Plugin()


'''
_SCAFFOLD = _PREAMBLE + '''@plugin.command("hello")
def hello(ctx: Context) -> str:
    name = ctx.text.strip()[:64] or "world"
    return f"{ctx.config.text('greeting')}, {name}!"
'''
_OBSERVER = _PREAMBLE + '''@plugin.event("watch", on="{kind}")
def watch(ctx: Context) -> None:
    ctx.log(f"{{ctx.kind}} ({{ctx.event.audience}})")
'''


def _fields(obj: object, names: str, where: str, optional: str = "") -> None:
    required = set(names.split())
    _require(type(obj) is dict and required <= obj.keys() <= required.union(optional.split()),
             f"unexpected or missing {where} fields")


def _read(path: Path, limit: int) -> str:
    _require(not path.is_symlink() and path.is_file(), "expected a regular plugin file")
    with path.open("rb") as stream:
        data = stream.read(limit + 1)
    _require(len(data) <= limit, f"file exceeds {limit} bytes")
    return data.decode("utf-8")


def _list(items: object, name: str, limit: int) -> list:
    _require(type(items) is list and len(items) <= limit, f"{name} must be a list of at most {limit} items")
    return items


def _label(value: object, name: str, limit: int) -> None:
    _require(type(value) is str and bool(value.strip()) and len(value) <= limit
             and all(c in "\r\n\t" or unicodedata.category(c) != "Cc" for c in value),
             f"{name} must contain 1–{limit} characters")


def _parameters(items: object) -> None:
    names = set()
    for param in _list(items, "parameters", _MAX_PARAMETERS):
        _fields(param, "name kind description required", "parameter")
        name = _key(param["name"])
        _require(name not in names, "repeated parameter name")
        names.add(name)
        _require(param["kind"] in _ARGUMENT_KINDS.values(), "invalid parameter kind")
        _require(type(param["required"]) is bool, "parameter required flag must be boolean")
        _label(param["description"], "parameter description", 200)
        _text(param["description"], 200, "parameter description")


def _dependencies(items: object) -> list[str]:
    """Accept package names and version comparisons only, never raw pip options."""
    names = set()
    specs = []
    for item in _list(items, "dependencies", 16):
        _fields(item, "type name", "dependency", optional="version_spec local_only")
        name, spec = item["name"], item.get("version_spec", "")
        _require(item["type"] == "python_package" and type(name) is str
                 and re.fullmatch(r"[a-zA-Z0-9](?:[a-zA-Z0-9_.-]{0,78}[a-zA-Z0-9])?", name),
                 "expected a Python package name")
        key = re.sub(r"[-_.]+", "-", name.lower())
        _require(key not in names and key not in {"pip", "aionema-plugin", "maibot-plugin-sdk"},
                 "reserved or duplicate dependency")
        names.add(key)
        _require(type(item.get("local_only", False)) is bool, "local_only must be boolean")
        _require(type(spec) is str and len(spec) <= 128 and spec.isascii()
                 and not any(c in spec for c in "\n\r\t"), "invalid version specification")
        parts = spec.split(",") if spec else []
        _require(len(parts) <= 8 and all(re.fullmatch(
            r" *(?:==|!=|>=|<=|~=|>|<) *[vV]?[0-9][a-zA-Z0-9.*!+_-]* *", part)
            for part in parts), "use a version comparison such as >=1.0,<2")
        specs.append(name + spec.replace(" ", ""))
    return specs


def _manifest(m: dict) -> dict[tuple[str, str], int]:
    _fields(m, "format id name version author license description tags components settings capabilities",
            "manifest", optional="dependencies")
    _dependencies(m.get("dependencies", []))
    _require(m["format"] == FORMAT, "unsupported manifest format")
    _require(type(m["id"]) is str and _ID.fullmatch(m["id"]), "invalid plugin ID")
    match = _VERSION.fullmatch(m["version"]) if type(m["version"]) is str else None
    _require(match and all(int(part) < 2**32 for part in match.groups() if part is not None),
             "expected a version such as 0.1.0-alpha.1 or 0.1.0")
    for key, limit in (("name", 100), ("author", 100), ("license", 80), ("description", 1000)):
        _label(m[key], key, limit)
    tags = _list(m["tags"], "tags", 8)
    for tag in tags:
        _label(tag, "tag", 40)
    stages = (*_HOOKS, *_EVENTS)
    services = ("send.image", "send.emoji", "llm.generate", "llm.get_available_models", "message.get_recent", "message.build_readable")
    allowed = ("reply", "storage", "log", "planner_tool", *stages, *services)
    caps = _list(m["capabilities"], "capabilities", len(allowed))
    _require(all(cap in allowed for cap in caps)
             and len(set(caps)) == len(caps), "invalid or repeated capability")
    components = {}
    for entry in _list(m["components"], "components", 16):
        _fields(entry, "kind name description", "component", optional="order parameters argument_example")
        kind, name = entry["kind"], _key(entry["name"])
        _require(kind in _KINDS and (kind, name) not in components,
                 "invalid or repeated component")
        order = _order(entry.get("order", 0))
        _require(kind not in _EVENTS or "order" not in entry, "subscriptions do not accept order")
        _require(kind in _HOOKS or order == 0, "only hooks accept a nonzero order")
        if "parameters" in entry:
            _require(kind == "tool", "only tools accept parameters")
            _parameters(entry["parameters"])
        if "argument_example" in entry:
            _require("parameters" in entry, "examples require tool parameters")
            _tool_input({"text": "", "arguments": entry["argument_example"]}, entry["parameters"])
        _label(entry["description"], "component description", 200)
        components[kind, name] = order
    _require(components, "declare at least one component")
    _require(not set(caps).intersection(services) or any(kind == "command" for kind, _ in components),
             "host services require a command")
    _require("message.build_readable" not in caps or "message.get_recent" in caps,
             "message.build_readable requires message.get_recent")
    _require(("planner_tool" in caps) == any("parameters" in entry for entry in m["components"]),
             "declare planner_tool exactly when a tool has parameters")
    _require(set(caps).intersection(stages) == {kind for kind, _ in components if kind in stages},
             "each hook or subscription must have a matching capability and component")
    keys = set()
    for entry in _list(m["settings"], "settings", 16):
        _fields(entry, "key label kind default", "setting")
        key = _key(entry["key"])
        _require(key not in keys and entry["kind"] in ("text", "integer", "boolean", "number", "strings"),
                 "invalid or repeated setting")
        _label(entry["label"], "setting label", 200)
        _setting(entry["default"], entry["kind"])
        keys.add(key)
    return components


def _decorator(method: str, call: ast.Call) -> tuple[str, str, int]:
    names = ("kind", "name") if method == "hook" else ("name",)
    _require(len(call.args) <= len(names), "too many decorator arguments")
    values = dict(zip(names, call.args))
    optional = {"event": "on", "hook": "order"}.get(method)
    for keyword in call.keywords:
        _require(keyword.arg is not None and keyword.arg not in values
                 and (keyword.arg in names or keyword.arg == optional), "unexpected decorator keyword")
        values[keyword.arg] = keyword.value
    _require(all(name in values for name in names), "missing decorator argument")
    try:
        args = {key: ast.literal_eval(value) for key, value in values.items()}
    except (ValueError, TypeError):
        raise PluginError("use literal arguments in component decorators") from None
    if method == "event":
        return _event_kind(args.get("on")), _key(args["name"]), 0
    if method == "hook":
        _require(args["kind"] in _HOOKS, "unknown hook")
    return args.get("kind", method), _key(args["name"]), _order(args.get("order", 0))


def _check_code(code: str, expected: dict[tuple[str, str], int]) -> None:
    _text(code, SOURCE_LIMIT, "plugin.py")
    try:
        tree = ast.parse(code, "plugin.py", feature_version=(3, 10))
    except SyntaxError as exc:
        raise PluginError(f"plugin.py syntax error on line {exc.lineno}") from None
    handlers = {}
    for node in tree.body:
        if not isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef)):
            continue
        for decorator in node.decorator_list:
            if not isinstance(decorator, ast.Call) or not isinstance(decorator.func, ast.Attribute):
                continue
            owner, kind = decorator.func.value, decorator.func.attr
            if not isinstance(owner, ast.Name) or owner.id != "plugin" or kind not in (
                "command", "tool", "event", "hook"
            ):
                continue
            _require(isinstance(node, ast.FunctionDef), "use synchronous plugin handlers")
            stage, name, order = _decorator(kind, decorator)
            _require((stage, name) not in handlers, "duplicate component decorator")
            handlers[stage, name] = order
    _require(handlers == expected, "manifest components and orders must match the decorators on plugin")


def _package(path: Path) -> dict:
    _require(not path.is_symlink(), "plugin paths must not be symbolic links")
    if path.is_dir():
        package = {"manifest": _decode(_read(path / "manifest.json", MANIFEST_LIMIT)),
                   "code": _read(path / "plugin.py", SOURCE_LIMIT)}
    else:
        _require(path.suffix == EXTENSION, "expected a plugin directory or .aionema-plugin file")
        package = _decode(_read(path, PACKAGE_LIMIT))
        _fields(package, "manifest code", "package")
    _check_code(package["code"], _manifest(package["manifest"]))
    _require(len(_encode(package["manifest"])) <= MANIFEST_LIMIT, "manifest exceeds 64 KiB")
    _require(len(_encode(package)) + 1 <= PACKAGE_LIMIT, "package exceeds 512 KiB")
    return package


def _new(path: Path, identifier: str | None, kind: str) -> None:
    stem = re.sub(r"[^a-z0-9._-]", "-", path.absolute().name.lower()).strip(".-_") or "hello"
    default = stem if "." in stem and _ID.fullmatch(stem) else "demo." + stem[:75]
    manifest = {
        "format": FORMAT, "id": identifier if identifier is not None else default,
        "name": "Hello", "version": "0.1.0-alpha.1", "author": "Local developer",
        "license": "AGPL-3.0-only", "description": "Greet a chat participant.", "tags": ["greeting"],
        "components": [{"kind": "command", "name": "hello", "description": "Say hello."}],
        "settings": [{"key": "greeting", "label": "Greeting", "kind": "text", "default": "Hello"}],
        "capabilities": ["reply"],
    }
    code = _SCAFFOLD
    if kind in _EVENTS:
        description = "Observe incoming messages." if kind == "message_observed" else "Observe delivery status."
        manifest.update(name="Observer", description=description, tags=["event"],
                        components=[{"kind": kind, "name": "watch", "description": description}],
                        settings=[], capabilities=[kind, "log"])
        code = _OBSERVER.format(kind=kind)
    _check_code(code, _manifest(manifest))
    _require(not path.is_symlink(), "choose a real directory")
    path.mkdir(parents=True, exist_ok=True)
    _require(not any(os.path.lexists(path / f) for f in ("manifest.json", "plugin.py")),
             "plugin.py or manifest.json already exists")
    with (path / "manifest.json").open("x", encoding="utf-8", newline="\n") as out:
        out.write(json.dumps(manifest, ensure_ascii=False, indent=2) + "\n")
    with (path / "plugin.py").open("x", encoding="utf-8", newline="\n") as out:
        out.write(code)
    print(f"Created {manifest['id']} in {path}")


# Reserve a response pipe before executing any module-level plugin code.
_BOOTSTRAP = """import os, sys
with os.fdopen(os.dup(1), 'wb') as pipe, open(os.devnull, 'wb') as sink:
    os.dup2(sink.fileno(), 1)
    sys.path.insert(0, sys.argv[1])
    if len(sys.argv) == 3:
        sys.path.append(sys.argv[2])
    import json
    sample, history = json.loads(sys.stdin.buffer.readline())
    def simulate(method, params):
        if method == "message.get_recent":
            import time
            now = int(time.time() * 1000)
            rows = [dict(row, at_ms=now-i*60000) for i, row in enumerate(reversed(history))
                    if i*60 <= params["hours"] * 3600 and (params["include_replies"] or row["role"] == "user")]
            return {"messages": list(reversed(rows[:params["limit"]]))}
        if method != "llm.generate" or params["model"] not in ("", "simulated"):
            raise ValueError("unavailable service")
        return dict(success=True, response=sample, model="simulated", model_name="simulated", reasoning="")
    import plugin
    plugin.plugin.serve(pipe, host_call=simulate)
"""


def _run(package: dict, args: argparse.Namespace) -> bytes:
    manifest = package["manifest"]
    ordered = sorted(manifest["components"], key=lambda c: c.get("order", 0))
    component = next((c for c in ordered if c["kind"] == args.kind
                      and (args.name is None or args.name == c["name"])), None)
    _require(component is not None, "component not declared")
    supplied = _decode(args.config)
    config = {}
    for setting in manifest["settings"]:
        key = setting["key"]
        config[key] = _setting(supplied.pop(key, setting["default"]), setting["kind"])
    _require(not supplied, "unknown configuration key")
    _require(len(_encode(config)) <= _CONFIG_LIMIT, "configuration exceeds 128 KiB")
    storage = dict(Storage(_decode(args.storage)))
    caps = manifest["capabilities"]
    _require(not storage or "storage" in caps, "storage capability not declared")
    request = {
        "protocol": 1, "request_id": "local-simulation", "action": "invoke",
        "kind": args.kind, "name": component["name"],
        "text": _input_text(args.kind, args.text), "config": config, "storage": storage,
    }
    service = args.kind == "command" and "llm.generate" in caps
    _require(service or args.model_response is None, "--model-response requires llm.generate")
    sample = "Simulated model response" if args.model_response is None else args.model_response
    _require(_text(sample, 16384, "simulation").strip(), "empty model response")
    recent = args.kind == "command" and "message.get_recent" in caps
    _require(recent or args.history is None, "--history requires message.get_recent")
    history = [] if args.history is None else _list(json.loads(args.history), "history", 32)
    for row in history:
        _fields(row, "role text", "history line")
        _require(row["role"] in ("user", "assistant") and _text(row["text"], 16384, "text").strip(),
                 "invalid history line")
    _require(sum(len(r["text"].encode()) for r in history) <= 16384, "history exceeds 16 KiB")
    if args.kind == "command" and (recent or service or "llm.get_available_models" in caps):
        request["services"] = {"generate": service, "recent": recent, "readable": "message.build_readable" in caps}
        if "llm.get_available_models" in caps:
            request["services"]["models"] = ["simulated"]
    is_hook = args.kind in _HOOKS
    is_event = args.kind in _EVENTS
    is_planner = "parameters" in component
    _require(is_planner or args.arguments is None, "only planner tools accept --arguments")
    if is_planner:
        request["arguments"] = {} if args.arguments is None else _decode(args.arguments)
        _tool_input(request, component["parameters"])
    _require(args.kind == "filter_history" or args.roles is None,
             "only filter_history accepts --roles")
    _require(args.kind == "before_send" or args.group_id is None,
             "only before_send accepts --group-id")
    _require(is_event or (args.platform is None and args.audience is None),
             "only subscriptions accept --platform and --audience")
    _require((args.kind == "delivery_recorded") == (args.status is not None),
             "supply --status exactly for delivery_recorded")
    if is_event:
        request["event"] = {
            "id": "a" * 64, "message_id": "b" * 64,
            "platform": "local" if args.platform is None else args.platform,
            "audience": args.audience or "group", "status": args.status,
        }
        _event_input(request)
    _require((args.kind in _FILTERS) == (args.candidates is not None),
             "supply --candidates exactly for filter_recall or filter_learning")
    candidates = ()
    if args.kind in _FILTERS:
        request["hook"] = {"candidates": json.loads(args.candidates)}
        candidates = _filter_input(request)
        roles = ()
    elif is_hook:
        request["hook"] = {
            "group_id": args.group_id,
            "roles": [] if args.roles is None else json.loads(args.roles),
        }
        roles, _ = _hook_input(request)
    frame = _encode(request) + b"\n"
    _require(len(frame) <= _INPUT_LIMIT, "request exceeds 256 KiB")
    with tempfile.TemporaryDirectory(prefix="aionema-plugin-") as directory:
        root = Path(directory)
        (root / "aionema_plugin.py").write_bytes(files("aionema_plugin").joinpath("__init__.py").read_bytes())
        (root / "plugin.py").write_bytes(package["code"].encode("utf-8"))
        environment = {k: os.environ[k] for k in ("SYSTEMROOT", "WINDIR", "TMPDIR", "TMP", "TEMP")
                       if k in os.environ}
        command = [sys.executable, "-I", "-B", "-S", "-X", "utf8", "-c", _BOOTSTRAP, directory]
        dependencies = _dependencies(manifest.get("dependencies", []))
        if dependencies:
            _require(args.wheelhouse is not None, "pass --wheelhouse DIR to run with local dependencies")
            env = dict(environment, HOME=directory, TMPDIR=directory, TEMP=directory, TMP=directory)
            (root / "requirements.json").write_bytes(_encode(dict(
                source="local", directory=str(args.wheelhouse.resolve()), specs=dependencies)))
            setup = subprocess.run(
                [sys.executable, "-I", "-B", "-X", "utf8", "-c",
                 files("aionema_plugin").joinpath("dependencies.py").read_text(encoding="utf-8")],
                cwd=directory, env=env, stdin=subprocess.DEVNULL,
                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=120, check=False,
            )
            _require(setup.returncode == 0, "could not prepare local wheels with this interpreter and pip")
            command.append(str(root / "site"))
        child = subprocess.run(
            command,
            input=_encode([sample, history]) + b"\n" + frame, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
            cwd=directory, env=environment, timeout=5, check=False,
        )
    _require(child.returncode == 0, "plugin process failed")
    can_send_image = args.kind == "command" and bool({"send.image", "send.emoji"}.intersection(caps))
    limit = _OUTPUT_LIMIT + (_IMAGE_BASE64 if can_send_image else 0)
    _require(len(child.stdout) <= limit and child.stdout.count(b"\n") == 1
             and child.stdout.endswith(b"\n"), "invalid response frame")
    result = _decode(child.stdout)
    _fields(result, "protocol request_id text storage logs", "response",
            optional="blocked omit" if is_hook else "image" if can_send_image else "")
    picture = None
    if "image" in result:
        image = result["image"]
        _fields(image, "kind data", "image")
        _require("send." + image["kind"] in caps, "image capability not declared")
        picture = base64.b64decode(image["data"], validate=True)
        _require(Image(picture, result["text"], image["kind"]).frame() == image, "invalid image candidate")
    _require(len(child.stdout) <= _OUTPUT_LIMIT + len(result.get("image", {}).get("data", "")),
             "response exceeds 64 KiB before media")
    _require(type(result["protocol"]) is int and result["protocol"] == 1
             and result["request_id"] == request["request_id"], "response does not match request")
    _text(result["text"], 16384 if args.kind in ("before_send", "after_reply") else 4096, "text candidate")
    Storage(result["storage"])
    for entry in _list(result["logs"], "logs", 8):
        _text(entry, 512, "log entry")
    if is_hook:
        _check_hook_output(args.kind, request["text"], roles, result, len(candidates))
    elif is_event:
        _require(not result["text"] and not result["storage"], "subscriptions are read-only")
    elif is_planner:
        _require(not result["storage"] and not result["logs"], "planner tools cannot write storage or logs")
    else:
        _require(not result["text"] or "reply" in caps, "reply capability not declared")
    _require(not result["storage"] or "storage" in caps, "storage capability not declared")
    _require(not result["logs"] or "log" in caps, "log capability not declared")
    if args.image_out is not None:
        _require(picture is not None, "command returned no image")
        with args.image_out.open("xb") as file:
            file.write(picture)
        result["image"] = {"kind": image["kind"], "bytes": len(picture),
                           "sha256": hashlib.sha256(picture).hexdigest()}
    return _encode(result)


def _parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(prog="python -m aionema_plugin", description=__doc__)
    parser.add_argument("--version", action="version", version=__release__)
    commands = parser.add_subparsers(dest="action", required=True)
    new = commands.add_parser("new", help="create a starter command or subscription")
    new.add_argument("path", type=Path, metavar="DIR")
    new.add_argument("--id", dest="identifier", help="plugin ID, for example demo.hello")
    new.add_argument("--kind", choices=("command", *_EVENTS), default="command")
    for name, description in (
        ("check", "inspect a manifest and Python syntax without running the plugin"),
        ("pack", "write a UTF-8 .aionema-plugin file without running the plugin"),
        ("run", "execute trusted code locally with one synthetic request"),
    ):
        cmd = commands.add_parser(name, help=description, description=description)
        cmd.add_argument("path", type=Path, nargs="?", default=Path("."), metavar="PATH")
        if name == "pack":
            cmd.add_argument("-o", "--output", type=Path, help="new .aionema-plugin file")
        if name == "run":
            cmd.add_argument("--kind", choices=_KINDS, default="command")
            cmd.add_argument("--name", help="default to the first component by order for this kind")
            cmd.add_argument("--text", default="", help="synthetic input text")
            cmd.add_argument("--image-out", type=Path, help="save an image result to a new file")
            cmd.add_argument("--history", help="mock history as a JSON list of role and text objects")
            cmd.add_argument("--model-response", help="mock text for a command using llm.generate")
            cmd.add_argument("--arguments", help="JSON object for a planner tool (default {})")
            cmd.add_argument("--candidates", help="filter_recall or filter_learning only, a JSON array")
            cmd.add_argument("--roles", help='filter_history only, e.g. ["user","assistant"]')
            cmd.add_argument("--group-id", help="before_send only, omit for private chat")
            cmd.add_argument("--platform", help="subscription platform (default local)")
            cmd.add_argument("--audience", choices=_AUDIENCES, help="subscription audience (default group)")
            cmd.add_argument("--status", choices=_STATUSES, help="required for delivery_recorded only")
            cmd.add_argument("--wheelhouse", type=Path, help="directory with all required local wheels")
            cmd.add_argument("--config", default="{}", help="JSON configuration overrides")
            cmd.add_argument("--storage", default="{}", help="JSON map of string values")
    return parser


def main() -> int:
    args = _parser().parse_args()
    try:
        if args.action == "new":
            _new(args.path, args.identifier, args.kind)
            return 0
        package = _package(args.path)
        manifest = package["manifest"]
        if args.action == "check":
            print(f"OK {manifest['id']} {manifest['version']} ({len(manifest['components'])} components)")
        elif args.action == "pack":
            path = args.output or Path(f"{manifest['id']}-{manifest['version']}{EXTENSION}")
            _require(path.suffix == EXTENSION, "output name must end with .aionema-plugin")
            with path.open("xb") as out:
                out.write(_encode(package))
            print(path)
        else:
            sys.stdout.buffer.write(_run(package, args) + b"\n")
        return 0
    except PluginError as exc:
        message = str(exc)
    except FileExistsError:
        message = "output already exists"
    except subprocess.TimeoutExpired:
        message = "plugin timed out"
    except (OSError, ValueError, RecursionError, OverflowError):
        message = "check the file path, permissions and UTF-8 JSON syntax"
    print(f"error: {message}", file=sys.stderr)
    return 1


if __name__ == "__main__":
    raise SystemExit(main())
