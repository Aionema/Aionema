"""One-shot adapter for a subset of single-file MaiBot v2 plugins.

The inspect path only parses syntax. It never imports the supplied module or
calls its factory, decorators, annotations or default expressions. The execution
path is for explicitly trusted code, with host authorization, file verification,
process isolation and a time limit supplied by the caller. This is not a sandbox.
"""
from __future__ import annotations

import ast
import asyncio
import builtins
import inspect
import json
import math
import os
from pathlib import Path
import re
import sys
from types import ModuleType, SimpleNamespace
import warnings

STREAM = "local-command"
NAME = re.compile(r"[a-z][a-z0-9_]{0,47}")
KINDS = {"Command": "command", "Tool": "tool", "EventHandler": "event"}
SKIP = {"HookHandler", "HomeCard", "API", "Action", "LLMProvider", "MessageGateway"}
SCOPES = {"stream_id", "chat_id", "session_id"}
MESSAGE_ARGS = SCOPES | {"text", "message", "message_text", "raw_message", "plain_text"}
COMMAND_ARGS = MESSAGE_ARGS | {"args", "match", "matched_groups", "groups", "command", "command_name"}
RESERVED = SCOPES | {"self", "ctx", "context", "message_id", "platform", "sender",
                     "user_id", "group_id", "bot_id", "account_id", "request_id",
                     "storage", "config", "event_type", "is_admin", "is_owner"}
SDK_MODULES = {"maibot_sdk", "maibot_sdk.types", "maibot_sdk.config",
               "maibot_sdk.components", "maibot_sdk.plugin", "maibot_sdk.context"}
ENUMS = {
    "EventType": "ON_MESSAGE ON_MESSAGE_PRE_PROCESS ON_MESSAGE_POST_PROCESS ON_START ON_STOP",
    "ToolParamType": "STRING INT INTEGER FLOAT NUMBER BOOLEAN BOOL ARRAY OBJECT LIST DICT",
    "HookOrder": "EARLY NORMAL LATE FIRST LAST",
    "HookMode": "BLOCKING ASYNC NON_BLOCKING",
    "ErrorPolicy": "SKIP RAISE CONTINUE BLOCK",
    "ActivationType": "ALWAYS KEYWORD RANDOM NEVER",
    "ChatMode": "NORMAL FOCUS ALL",
}
SDK_NAMES = set(ENUMS) | set(KINDS) | SKIP | {
    "MaiBotPlugin", "PluginConfigBase", "Field", "ToolParameterInfo",
    "CONFIG_RELOAD_SCOPE_SELF", "PluginContext", "logger", "get_logger",
}
# Reject known dependencies on external services, local files or host internals.
# Passing this check establishes a supported syntax subset, not code safety.
LIBRARIES = set("""
__future__ asyncio base64 bisect calendar collections collections.abc colorsys copy
dataclasses datetime decimal enum fractions functools hashlib heapq html itertools
json logging math operator pprint random re statistics string textwrap time types
typing unicodedata uuid zoneinfo
""".split())
VIRTUAL_MODULES = {"pathlib": {"Path"}, "shutil": {"copy2"}}
TOOL_HINTS = {"storage_message", "sync_to_maisaka_history", "maisaka_source_kind"}
DENIED = set("""
__import__ breakpoint compile delattr eval exec globals input locals open vars
""".split())
UNSUPPORTED_ATTRS = set("""
FileHandler basicConfig create_task create_subprocess_exec create_subprocess_shell
open_connection start_server run_in_executor subprocess socket system Popen
write_bytes write_text read_bytes read_text unlink touch mkdir rmdir rename open
""".split())
CONTEXT = {"config": {"get", "get_all"}, "send": {"text"},
           "logger": {"debug", "info", "warning", "warn", "error", "exception", "critical"},
           "storage": {"get", "items", "keys", "values", "pop", "clear", "setdefault", "update"}}
MISSING = object()


class Unsupported(ValueError):
    """A declaration or invocation cannot be represented by this adapter."""


def require(condition):
    if not condition:
        raise Unsupported()


def encode(value):
    return json.dumps(value, ensure_ascii=False, allow_nan=False, separators=(",", ":")).encode()


def unique(pairs):
    result = dict(pairs)
    require(len(result) == len(pairs))
    return result


def finite(s):
    result = float(s)
    require(math.isfinite(result))
    return result


def decode(raw):
    obj = json.loads(raw, object_pairs_hook=unique, parse_constant=finite, parse_float=finite)
    require(type(obj) is dict)
    return obj


def text(value, limit):
    require(type(value) is str and len(value.encode()) <= limit)
    return value


def key(value):
    require(type(value) is str and NAME.fullmatch(value))
    return value


def label(value, fallback):
    return (" ".join(value.split())[:200] or fallback) if isinstance(value, str) else fallback


def scalar(value):
    if type(value) is str:
        text(value, 1024)
        return "text"
    if type(value) is bool:
        return "boolean"
    require(type(value) is int and -(2**31) <= value < 2**31)
    return "integer"


def attributes(node):
    names = []
    while isinstance(node, ast.Attribute):
        names.append(node.attr)
        node = node.value
    if isinstance(node, ast.Name):
        names.append(node.id)
    return names[::-1]


def assignments(body):
    for line in body:
        if isinstance(line, ast.AnnAssign) and isinstance(line.target, ast.Name):
            yield line.target.id, line.value
        elif isinstance(line, ast.Assign) and len(line.targets) == 1 and isinstance(line.targets[0], ast.Name):
            yield line.targets[0].id, line.value


def functions(body):
    return (fn for fn in body if isinstance(fn, (ast.FunctionDef, ast.AsyncFunctionDef)))


def keyword(call, name, default=None):
    return next((arg.value for arg in call.keywords if arg.arg == name), default)


def required_args(signature):
    positional = signature.posonlyargs + signature.args
    names = {arg.arg for arg in positional[:len(positional) - len(signature.defaults)]}
    return names | {a.arg for a, default in zip(signature.kwonlyargs, signature.kw_defaults)
                    if default is None}


class Plan:
    """Match literal SDK declarations to exact class methods and configuration paths."""

    def __init__(self, source):
        with warnings.catch_warnings():
            warnings.simplefilter("ignore")
            tree = ast.parse(source, filename="plugin.py", feature_version=(3, 10))
        self.aliases = {}
        self.constants = {}
        self.components = {}
        self.fields = {}
        self.bounds = {}
        self.sections = 0
        self.capabilities = set()
        self.notes = set()
        self.classes = {n.name: n for n in tree.body if isinstance(n, ast.ClassDef)}
        self.check_imports(tree)
        for name, node in assignments(tree.body):
            value = self.literal(node)
            if value is not MISSING:
                self.constants[name] = value

        factories = [f for f in functions(tree.body) if f.name == "create_plugin"]
        require(len(factories) == 1 and not required_args(factories[0].args))
        returns = [n.value for n in factories[0].body if isinstance(n, ast.Return)]
        require(len(returns) == 1)
        instance = returns[0]
        if isinstance(instance, ast.Name):
            instance = dict(assignments(factories[0].body)).get(instance.id)
        require(isinstance(instance, ast.Call))
        target = instance.func
        require(isinstance(target, ast.Name) and target.id in self.classes)
        self.plugin = self.classes[target.id]
        require(any(self.sdk(base) == "MaiBotPlugin" for base in self.plugin.bases))
        config = dict(assignments(self.plugin.body)).get("config_model")
        if config is not None and not (isinstance(config, ast.Constant) and config.value is None):
            require(isinstance(config, ast.Name))
            self.config(config.id, ())
        seen = set()
        for method in functions(self.plugin.body):
            require(method.name not in seen)
            seen.add(method.name)
            if method.name in {"on_load", "on_unload"}:
                require(required_args(method.args) <= {"self"})
            for decorator in method.decorator_list:
                if isinstance(decorator, ast.Call):
                    tag = self.sdk(decorator.func)
                    if tag in SKIP:
                        self.notes.add(tag + " declarations are inactive.")
                    elif tag in KINDS:
                        self.register(method, decorator, KINDS[tag])
        require(1 <= len(self.components) <= 16)
        require(len(self.fields) <= 16)
        self.settings({})
        self.notes.add("Static interface check only. Trusted local code, one invocation, one text candidate at most.")
        if any(kind != "command" for kind, _ in self.components):
            self.notes.add("Tools and events support manual simulation only.")

    def check_imports(self, tree):
        for index, node in enumerate(ast.walk(tree)):
            require(index < 30000)
            if isinstance(node, ast.Import):
                for imp in node.names:
                    require(imp.name in LIBRARIES or imp.name in SDK_MODULES or imp.name in VIRTUAL_MODULES)
                    self.aliases[imp.asname or imp.name.partition(".")[0]] = (
                        imp.name if imp.asname else imp.name.partition(".")[0])
            elif isinstance(node, ast.ImportFrom):
                require(node.level == 0 and node.module in LIBRARIES | SDK_MODULES | {"pydantic"} | set(VIRTUAL_MODULES))
                for imp in node.names:
                    require(imp.name != "*" and not imp.name.startswith("__"))
                    require(imp.name not in UNSUPPORTED_ATTRS)
                    if node.module in VIRTUAL_MODULES:
                        require(imp.name in VIRTUAL_MODULES[node.module])
                    if node.module in SDK_MODULES:
                        require(imp.name in SDK_NAMES)
                    if node.module == "pydantic":
                        require(imp.name == "Field")
                        self.notes.add("Only scalar Field defaults are mapped, without Pydantic validators.")
                    self.aliases[imp.asname or imp.name] = node.module + "." + imp.name
            elif isinstance(node, ast.Name):
                require(node.id not in DENIED)
            elif isinstance(node, ast.Attribute):
                require(not node.attr.startswith("__") or node.attr == "__init__")
                require(node.attr not in UNSUPPORTED_ATTRS)
            elif isinstance(node, ast.Call) and isinstance(node.func, ast.Name):
                if node.func.id in {"getattr", "setattr", "hasattr"}:
                    require(len(node.args) >= 2 and isinstance(node.args[1], ast.Constant)
                            and isinstance(node.args[1].value, str) and not node.args[1].value.startswith("_"))
        # Resolve module aliases after all imports have been seen.
        if any(path.partition(".")[0] in VIRTUAL_MODULES for path in self.aliases.values()):
            self.notes.add("Only a virtual plugin.py exists. No file I/O, templates or persistent files.")
        for node in ast.walk(tree):
            if isinstance(node, ast.Attribute):
                chain = attributes(node)
                if chain and self.aliases.get(chain[0]) in VIRTUAL_MODULES:
                    require(chain[1] in VIRTUAL_MODULES[self.aliases[chain[0]]])
                if chain[:2] == ["self", "ctx"]:
                    chain = chain[1:]
                if chain[:1] == ["ctx"] and len(chain) > 1:
                    require(chain[1] in CONTEXT)
                    if len(chain) >= 3:
                        require(chain[2] in CONTEXT[chain[1]])
                    if chain[1] in {"logger", "storage", "send"}:
                        self.capabilities.add({"logger": "log", "storage": "storage", "send": "reply"}[chain[1]])
                if chain and self.aliases.get(chain[0], "").endswith(".logger"):
                    self.capabilities.add("log")
            if isinstance(node, ast.Call):
                if attributes(node.func)[-2:] == ["send", "text"]:
                    keywords = {arg.arg for arg in node.keywords}
                    require(keywords <= {"text", "stream_id", "return_details"} | TOOL_HINTS)
                    if keywords & (TOOL_HINTS | {"return_details"}):
                        self.notes.add("Text receipts report sent=false. No platform, history sync or cross-call cooldown.")
                if self.sdk(node.func) == "get_logger":
                    self.capabilities.add("log")

    def sdk(self, node):
        chain = attributes(node)
        if not chain:
            return ""
        resolved = ".".join([self.aliases.get(chain[0], chain[0]), *chain[1:]])
        module, _, name = resolved.rpartition(".")
        return name if module in SDK_MODULES or resolved == "pydantic.Field" else ""

    def literal(self, node):
        if isinstance(node, ast.Name):
            return self.constants.get(node.id, MISSING)
        if isinstance(node, ast.Constant) and type(node.value) in (str, bool, int, type(None)):
            return node.value
        if isinstance(node, ast.UnaryOp) and isinstance(node.op, (ast.USub, ast.UAdd)):
            n = self.literal(node.operand)
            if type(n) is int:
                return -n if isinstance(node.op, ast.USub) else n
        return MISSING

    def config(self, name, prefix):
        self.sections += 1
        require(self.sections <= 64 and len(prefix) < 5 and name in self.classes)
        cls = self.classes[name]
        require(any(self.sdk(base) == "PluginConfigBase" for base in cls.bases))
        for attr, node in assignments(cls.body):
            if attr.startswith("_"):
                continue
            path = prefix + (key(attr),)
            field = key("_".join(path))
            description = attr
            if isinstance(node, ast.Call) and self.sdk(node.func) == "Field":
                require(len(node.args) <= 1)
                description = self.literal(keyword(node, "description"))
                for arg in node.keywords:
                    if arg.arg in ("ge", "gt", "le", "lt", "min_length", "max_length"):
                        bound = self.literal(arg.value)
                        require(type(bound) is int)
                        self.bounds.setdefault(field, {})[arg.arg] = bound
                factory = keyword(node, "default_factory")
                if isinstance(factory, ast.Name) and factory.id in self.classes:
                    self.config(factory.id, path)
                    continue
                require(factory is None)
                node = keyword(node, "default", node.args[0] if node.args else None)
            if isinstance(node, ast.Call) and isinstance(node.func, ast.Name) and node.func.id in self.classes:
                require(not node.args and not node.keywords)
                self.config(node.func.id, path)
                continue
            default = self.literal(node)
            kind = scalar(default)
            require(field not in self.fields and len(self.fields) < 16)
            self.fields[field] = (path, dict(key=field, kind=kind, default=default,
                                             label=label(description, ".".join(path))))
            if prefix:
                self.notes.add("Nested configuration keys use underscores in the console.")

    def register(self, method, decorator, kind):
        require(len(decorator.args) <= 1 and all(k.arg is not None for k in decorator.keywords))
        name = key(self.literal(keyword(decorator, "name", decorator.args[0] if decorator.args else None)))
        require((kind, name) not in self.components)
        desc = self.literal(keyword(decorator, "description"))
        if desc is MISSING:
            desc = self.literal(keyword(decorator, "brief_description"))
        # A scoped declaration cannot be reproduced without the original host's identities.
        for field in ("platforms", "allowed_session"):
            restriction = keyword(decorator, field)
            if restriction is not None and not (isinstance(restriction, (ast.Tuple, ast.List))
                                                 and not restriction.elts):
                require(self.literal(restriction) is None)
        scope = keyword(decorator, "chat_scope")
        require(scope is None or self.literal(scope) == "all")
        if kind == "event":
            event = keyword(decorator, "event_type")
            intercept = keyword(decorator, "intercept_message")
            if (intercept is not None and self.literal(intercept) is not False) or (
                event is not None and attributes(event)[-1:] != ["ON_MESSAGE"]
                and self.literal(event) not in ("ON_MESSAGE", "on_message")
            ):
                self.notes.add("Only non-intercepting ON_MESSAGE event handlers are exposed.")
                return
        pattern = keyword(decorator, "pattern")
        pattern = "" if pattern is None else text(self.literal(pattern), 512)
        captures = set(re.compile(pattern).groupindex) if pattern else set()
        require(not captures & RESERVED)
        args = method.args
        require(args.args and args.args[0].arg == "self" and not args.posonlyargs)
        required = required_args(args) - {"self"}
        if kind == "command":
            require(required <= COMMAND_ARGS | captures)
        elif kind == "event":
            require(required <= MESSAGE_ARGS | {"event_type"})
        else:
            require(not (required - SCOPES) & RESERVED)
        body = [node for line in method.body for node in ast.walk(line)]
        if not any(isinstance(n, (ast.Call, ast.Return)) for n in body):
            self.notes.add("Empty handlers are not registered.")
            return
        if kind != "event" or any(isinstance(n, ast.Return) and n.value is not None
                                  and self.literal(n.value) is not None for n in body):
            self.capabilities.add("reply")
        self.components[kind, name] = (method.name, pattern, dict(
            name=name, kind=kind, description=label(desc, label(ast.get_docstring(method), name))))

    def report(self):
        return dict(components=[entry[2] for entry in self.components.values()],
                    settings=[entry[1] for entry in self.fields.values()],
                    capabilities=sorted(self.capabilities), limitations=sorted(self.notes))

    def settings(self, supplied):
        require(type(supplied) is dict and supplied.keys() <= self.fields.keys())
        nested = {}
        for field, (path, meta) in self.fields.items():
            value = supplied.get(field, meta["default"])
            require(scalar(value) == meta["kind"])
            for bound, limit in self.bounds.get(field, {}).items():
                if bound == "min_length":
                    require(len(value) >= limit)
                elif bound == "max_length":
                    require(len(value) <= limit)
                else:
                    require(type(value) is int and {"ge": value >= limit, "gt": value > limit,
                            "le": value <= limit, "lt": value < limit}[bound])
            section = nested
            for part in path[:-1]:
                section = section.setdefault(part, {})
            section[path[-1]] = value
        return nested


class Field:
    def __init__(self, default=None, *, default_factory=None, **metadata):
        self.default = default
        self.factory = default_factory


class PluginConfigBase:
    def __init__(self, **values):
        for name, value in vars(type(self)).items():
            if isinstance(value, Field):
                setattr(self, name, value.factory() if value.factory else value.default)
        for name, value in values.items():
            setattr(self, key(name), value)

    def model_dump(self):
        return {k: v.model_dump() if isinstance(v, PluginConfigBase) else v
                for k, v in vars(self).items() if not k.startswith("_")}


class MaiBotPlugin:
    config_model = None

    def __init__(self):
        if self.config_model is not None:
            self.config = self.config_model()

    async def on_load(self):
        pass

    async def on_unload(self):
        pass


class ConfigView:
    def __init__(self, values):
        self.values = values

    async def get(self, key, default=None):
        value = self.values
        for part in key.split("."):
            if not isinstance(value, dict) or part not in value:
                return default
            value = value[part]
        return json.loads(encode(value))

    async def get_all(self):
        return json.loads(encode(self.values))


class Logger:
    def __init__(self):
        self.lines = []

    def info(self, message, *args, **kwargs):
        line = str(message) % args if args else str(message)
        require(len(self.lines) < 8)
        self.lines.append(text(line, 512))

    debug = warning = warn = error = exception = critical = info


class Candidate:
    """Collect a single text proposal. No streams or delivery endpoints are opened."""

    active = False
    rejected = False
    message = None
    details = False

    def __init__(self, kind):
        self.kind = kind

    async def text(self, text, stream_id, **options):
        # A simulated tool can declare history preferences. They do not
        # grant access to chat storage, message routing or model context.
        allowed = {"return_details"} | (TOOL_HINTS if self.kind == "tool" else set())
        if (not self.active or type(stream_id) is not str or stream_id != STREAM
                or self.message is not None or type(text) is not str or not text.strip()
                or len(text.encode()) > 4096 or set(options) - allowed
                or any(type(v) is not (str if k == "maisaka_source_kind" else bool)
                       for k, v in options.items())):
            self.rejected = True
            raise Unsupported()
        self.message = text
        if options.get("return_details"):
            self.details = True
            return {"sent": False, "simulated": True, "message_id": None}
        return True


class PackagePath:
    """Presence checks for optional templates in a single-file package."""

    def __init__(self, name):
        require(type(name) is str and (name == "." or re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9_.-]*", name)))
        self.name = name

    def __truediv__(self, name):
        require(self.name == ".")
        return PackagePath(name)

    def resolve(self):
        return self

    @property
    def parent(self):
        return PackagePath(".")

    def is_file(self):
        return self.name == "plugin.py"

    def exists(self):
        return self.name in (".", "plugin.py")


def no_copy(*args, **kwargs):
    raise Unsupported()


def plugin_import(name, globals=None, locals=None, fromlist=(), level=0):
    require(not level)
    if name == "pathlib":
        return SimpleNamespace(Path=PackagePath)
    if name == "shutil":
        return SimpleNamespace(copy2=no_copy)
    require(name in LIBRARIES or name in SDK_MODULES or name == "pydantic")
    return builtins.__import__(name, globals, locals, fromlist, level)


def decorator(kind):
    def register(name, *, pattern="", **options):
        def attach(fn):
            tags = list(getattr(fn, "_aionema_tags", ()))
            tags.append((kind, name, pattern, options))
            fn._aionema_tags = tags
            return fn
        return attach
    return register


def ignore(*args, **kwargs):
    return lambda fn: fn


def facade(logger):
    from enum import Enum
    sdk = ModuleType("maibot_sdk")
    sdk.PluginConfigBase = PluginConfigBase
    sdk.Field = Field
    sdk.MaiBotPlugin = MaiBotPlugin
    sdk.PluginContext = SimpleNamespace
    sdk.ToolParameterInfo = SimpleNamespace
    sdk.CONFIG_RELOAD_SCOPE_SELF = "self"
    sdk.logger = logger
    sdk.get_logger = lambda *a, **k: logger
    for name, kind in KINDS.items():
        setattr(sdk, name, decorator(kind))
    for name in SKIP:
        setattr(sdk, name, ignore)
    for name, members in ENUMS.items():
        setattr(sdk, name, Enum(name, {k: k.lower() for k in members.split()}, type=str))
    sys.modules[sdk.__name__] = sdk
    for module in SDK_MODULES - {sdk.__name__}:
        part = ModuleType(module)
        for name in SDK_NAMES:
            setattr(part, name, getattr(sdk, name))
        setattr(sdk, module.split(".")[-1], part)
        sys.modules[module] = part
    shim = ModuleType("pydantic")
    shim.Field = Field
    sys.modules["pydantic"] = shim


def command_args(name, pattern, options, body):
    # The host strips the qualified command name. Try the literal prefix in
    # the declared pattern, then its public name, aliases and an explicit line.
    prefixes = []
    if pattern:
        token = re.match(r"^(?:\(\?[imsx]+\))?\^?(?:\\A)?(?:\((?:\?:)?)?"
                         r"(\\?[/!！.]?)(?:\((?:\?:)?)?([\w-]+)", pattern)
        if token:
            prefixes.append(token.group(1).lstrip("\\") + token.group(2))
    prefixes.append("/" + name)
    aliases = options.get("aliases") or []
    require(type(aliases) in (tuple, list) and len(aliases) <= 32)
    prefixes.extend(text(alias, 128) for alias in aliases)
    lines = [prefix + (" " + body if body else "") for prefix in prefixes]
    lines.append(body)
    if body.startswith(("/", "!", "！")):
        lines.insert(0, body)
    for line in dict.fromkeys(lines):
        match = re.match(pattern or r"^.*$", line)
        if not match:
            continue
        groups = match.groupdict()
        require(not groups.keys() & RESERVED)
        values = dict(plain_text=line, raw_message=line, message=line, message_text=line,
                      text=body, args=body, match=match, matched_groups=groups,
                      groups=match.groups(), command_name=name, command=name)
        values.update({k: v for k, v in groups.items() if k not in values and v is not None})
        return values
    raise Unsupported()


def tool_args(options, body):
    params = options.get("parameters") or []
    require(type(params) in (list, tuple))
    schema = {}
    for arg in params:
        entry = vars(arg) if isinstance(arg, SimpleNamespace) else arg
        require(type(entry) is dict)
        name = key(entry["name"])
        if name in SCOPES:
            continue
        require(name not in schema and name not in RESERVED)
        schema[name] = entry
    if body.lstrip().startswith("{"):
        values = decode(body)
    elif body:
        values = {next(iter(schema)) if len(schema) == 1 else "text": body}
    else:
        values = {}
    require(not values.keys() & RESERVED and all(NAME.fullmatch(k) for k in values))
    if schema:
        require(values.keys() <= schema.keys())
    allowed = {"string": (str,), "integer": (int,), "int": (int,), "number": (int, float),
               "float": (int, float), "bool": (bool,), "boolean": (bool,),
               "array": (list,), "list": (list,), "object": (dict,), "dict": (dict,)}
    for name, meta in schema.items():
        if name not in values:
            require(not meta.get("required"))
            continue
        kind = meta.get("param_type")
        if kind is not None:
            require(type(values[name]) in allowed[getattr(kind, "value", kind).lower()])
        if meta.get("enum"):
            require(values[name] in meta["enum"])
    return values


def arguments(fn, kind, name, pattern, options, body):
    if kind == "command":
        values = command_args(name, pattern, options, body)
    elif kind == "tool":
        values = tool_args(options, body)
    else:
        values = dict(plain_text=body, text=body, message=body, message_text=body,
                      raw_message=body, event_type=options.get("event_type", "on_message"))
    values.update(dict.fromkeys(SCOPES, STREAM))
    sig = inspect.signature(fn)
    if not any(p.kind == p.VAR_KEYWORD for p in sig.parameters.values()):
        if kind == "tool":
            require(values.keys() - SCOPES <= sig.parameters.keys())
        values = {k: v for k, v in values.items() if k in sig.parameters}
    sig.bind(**values)
    return values


async def call(fn, **kwargs):
    value = fn(**kwargs)
    return await value if inspect.isawaitable(value) else value


def result_text(kind, value, message):
    require(value is not False)
    if isinstance(value, tuple):
        require(kind != "event" and len(value) in (2, 3) and value[0] is True)
        if len(value) == 3:
            require(type(value[2]) is int)
        value = value[1]
    elif type(value) is dict:
        require(value.get("success", True) is True)
        if kind == "event":
            require(not value.get("blocked") and value.get("continue_processing", True) is True
                    and not set(value) - {"blocked", "continue_processing", "custom_result"})
            value = value.get("custom_result")
        else:
            value = next((value[k] for k in ("content", "message", "text", "result")
                          if k in value), value if kind == "tool" else None)
        if value is not None and type(value) is not str:
            value = encode(value).decode()
    if message is not None:
        return text(message, 4096)
    return "" if value is None else text(value, 4096)


def storage(data):
    require(type(data) is dict and len(data) <= 32 and len(encode(data)) <= 16384)
    return {key(k): text(v, 1024) for k, v in data.items()}


def parse(plan, raw):
    require(len(raw) <= 256 * 1024 and raw.endswith(b"\n"))
    request = decode(raw)
    require(set(request) == {"protocol", "request_id", "action", "kind", "name",
                             "text", "config", "storage"})
    require(type(request["protocol"]) is int and request["protocol"] == 1
            and request["action"] == "invoke" and text(request["request_id"], 512).strip())
    require((request["kind"], request["name"]) in plan.components)
    text(request["text"], 4096)
    request["config"] = plan.settings(request["config"])
    request["storage"] = storage(request["storage"])
    require("storage" in plan.capabilities or not request["storage"])
    return request


async def invoke(plan, source, request):
    logger = Logger()
    facade(logger)
    module = ModuleType("plugin")
    module.__file__ = "plugin.py"
    module.__dict__["__builtins__"] = dict(vars(builtins), __import__=plugin_import)
    sys.modules["plugin"] = module
    # This is the only point that evaluates third-party code. The invoking
    # host checks the installed package and the explicit grant beforehand.
    exec(compile(source, module.__file__, "exec", dont_inherit=True), vars(module))
    plugin = await call(module.create_plugin)
    require(type(plugin) is vars(module)[plan.plugin.name] and isinstance(plugin, MaiBotPlugin))
    config = request["config"]
    if plan.fields:
        instance = plugin.config_model()
        for path, _ in plan.fields.values():
            section = config
            target = instance
            for part in path[:-1]:
                section = section[part]
                target = getattr(target, part)
            setattr(target, path[-1], section[path[-1]])
        plugin.config = instance
    send = Candidate(request["kind"])
    ctx = SimpleNamespace(logger=logger, send=send, config=ConfigView(config))
    if "storage" in plan.capabilities:
        ctx.storage = request["storage"]
    plugin.ctx = ctx
    kind, name = request["kind"], request["name"]
    method, expected, _ = plan.components[kind, name]
    fn = getattr(plugin, method)
    tags = [tag for tag in getattr(fn, "_aionema_tags", ())
            if tag[:3] == (kind, name, expected)]
    require(len(tags) == 1)
    kwargs = arguments(fn, *tags[0], request["text"])
    await call(plugin.on_load)
    try:
        send.active = True
        value = await call(fn, **kwargs)
    finally:
        send.active = False
        await call(plugin.on_unload)
    require(not send.rejected)
    if kind == "tool" and send.details:
        # The original tool may report a failed send after receiving sent=false.
        # Surface the local draft separately from the real delivery outcome.
        require(type(value) is dict and value.get("success") is False)
        answer = text("本机模拟 · 未发送，未收到平台回执。候选文本\n" + send.message, 4096)
    else:
        answer = result_text(kind, value, send.message)
    require((not answer or "reply" in plan.capabilities) and
            (not logger.lines or "log" in plan.capabilities))
    return dict(protocol=1, request_id=request["request_id"], text=answer,
                storage=storage(request["storage"]), logs=logger.lines)


def main():
    require(sys.argv[1:] in ([], ["inspect"]))
    path = Path("plugin.py")
    require(path.is_file() and not path.is_symlink())
    with path.open("rb") as handle:
        raw = handle.read(128 * 1024 + 1)
    require(0 < len(raw) <= 128 * 1024)
    source = raw.decode("utf-8-sig")
    plan = Plan(source)
    if sys.argv[1:]:
        response = encode(plan.report())
        require(len(response) < 65536)
        sys.stdout.buffer.write(response + b"\n")
        return
    request = parse(plan, sys.stdin.buffer.readline(256 * 1024 + 1))
    with os.fdopen(os.dup(1), "wb") as channel:
        with open(os.devnull, "wb") as sink:
            os.dup2(sink.fileno(), 1)
            os.dup2(sink.fileno(), 2)
        response = encode(asyncio.run(invoke(plan, source, request)))
        require(len(response) < 65536)
        channel.write(response + b"\n")


if __name__ == "__main__":
    try:
        main()
    except Exception:
        sys.exit(1)
