"""One-shot adapter for a subset of MaiBot v2 plugins.

The inspect path only parses syntax. It never imports the supplied module or
calls its factory, decorators, annotations or default expressions. The execution
path is for explicitly trusted code, with host authorization, file verification,
process isolation and a time limit supplied by the caller. This is not a sandbox.
"""
from __future__ import annotations

import ast
import asyncio
import base64
import builtins
from contextlib import contextmanager
import inspect
import json
import math
import os
from pathlib import Path
import re
import sys
import time
from types import MappingProxyType, ModuleType, SimpleNamespace
import warnings

STREAM = "local-command"
FRAME_LIMIT = 65536
NAME = re.compile(r"[a-z][a-z0-9_]{0,47}")
MODULE = re.compile(r"[A-Za-z_][A-Za-z0-9_]{0,63}")
RESERVED_MODULE = re.compile(r"plugin|bridge|aionema_(?:plugin|msgpack|rpc)|con|prn|aux|nul|(?:com|lpt)[0-9]", re.I)
KINDS = {"Command": "command", "Tool": "tool", "Action": "tool"}
POSITIONAL = {
    "Command": ("description", "pattern", "aliases"),
    "Tool": ("description", "brief_description", "detailed_description", "parameters"),
    "Action": ("description",),
    "EventHandler": ("description", "event_type", "intercept_message", "weight"),
}
HANDLERS = KINDS.keys() | {"EventHandler", "HookHandler"}
SKIP = {"HomeCard", "API", "LLMProvider", "MessageGateway", "ReplyExtension", "WorkflowStep"}
HOOKS = {
    "maisaka.planner.before_request": "filter_history",
    "maisaka.replyer.before_request": "before_plan",
    "maisaka.reply.before_post_process": "after_reply",
    "maisaka.replyer.before_post_process": "after_reply",
    "send_service.before_send": "before_send",
}
ORDER = {"first": -100, "early": -50, "normal": 0, "late": 50, "last": 100}
HOOK_ARGS = {
    "filter_history": {"items"}, "before_plan": {"extra_prompt", "text"},
    "after_reply": {"response"}, "before_send": {"message"},
}
POST_HOOKS = {"after_reply", "before_send"}
EVENT_KINDS = {"ON_MESSAGE": "message_observed", "AFTER_SEND": "delivery_recorded"}
DELIVERY_HOOK = "send_service.after_send"
EVENT_ARGS = {
    "message_observed": {"message", "event", "text", "message_text", "raw_message", "plain_text"},
    "delivery_recorded": {"message", "event", "status"},
}
SCOPES = {"stream_id", "chat_id", "session_id"}
PRIVATE_FIELDS = SCOPES | {"user_id", "user_info", "sender", "sender_id", "group_id", "group_info",
                           "recipient", "recipient_id", "bot_id", "account_id", "request_id",
                           "api_key", "access_token", "token", "secret"}
MESSAGE_ARGS = SCOPES | {"text", "message", "message_text", "raw_message", "plain_text"}
COMMAND_ARGS = MESSAGE_ARGS | {"args", "match", "matched_groups", "groups", "command", "command_name"}
RESERVED = SCOPES | {"self", "ctx", "context", "message_id", "platform", "sender",
                     "user_id", "group_id", "bot_id", "account_id", "request_id",
                     "storage", "config", "event_type", "is_admin", "is_owner"}
# Only the adapter and the authenticated host choose the import surface.
HOST_VERSION = os.environ.pop("AIONEMA_MAIBOT_HOST", "1.4.11")
SDK_VERSION = os.environ.pop("AIONEMA_MAIBOT_SDK", "2.24.0")
HOOK_RESULT = tuple(map(int, SDK_VERSION.split("."))) >= (2, 22, 0)
SDK_MODULES = {"maibot_sdk", "maibot_sdk.types", "maibot_sdk.config",
               "maibot_sdk.components", "maibot_sdk.plugin", "maibot_sdk.context"}
ENUMS = {
    "EventType": ("ON_MESSAGE AFTER_SEND ON_MESSAGE_PRE_PROCESS ON_MESSAGE_POST_PROCESS ON_START ON_STOP "
                  "ON_PLAN POST_LLM AFTER_LLM POST_SEND_PRE_PROCESS POST_SEND UNKNOWN"),
    "ToolParamType": "STRING INT INTEGER FLOAT NUMBER BOOLEAN BOOL ARRAY OBJECT LIST DICT",
    "HookOrder": "EARLY NORMAL LATE FIRST LAST",
    "HookMode": "BLOCKING ASYNC NON_BLOCKING OBSERVE",
    "ErrorPolicy": "SKIP LOG ABORT RAISE CONTINUE BLOCK",
    "ActivationType": "ALWAYS KEYWORD RANDOM NEVER",
    "ChatMode": "NORMAL FOCUS PRIORITY ALL",
}
SDK_NAMES = set(ENUMS) | HANDLERS | SKIP | {
    "MaiBotPlugin", "PluginConfigBase", "Field", "ToolParameterInfo",
    "CONFIG_RELOAD_SCOPE_SELF", "PluginContext", "logger", "get_logger",
}
if HOOK_RESULT:
    SDK_NAMES.add("HookResult")
if tuple(map(int, SDK_VERSION.split("."))) >= (2, 24, 0):
    SDK_NAMES.add("SendResult")
if tuple(map(int, SDK_VERSION.split("."))) < (2, 3, 0):
    SDK_NAMES -= {"Field", "PluginConfigBase", "CONFIG_RELOAD_SCOPE_SELF"}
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
__builtins__ __import__ __loader__ __spec__ breakpoint compile delattr eval exec globals input locals open vars
""".split())
UNSUPPORTED_ATTRS = set("""
FileHandler basicConfig create_task create_subprocess_exec create_subprocess_shell
open_connection start_server run_in_executor subprocess socket system Popen
os sys builtins io importlib import_module exec_module load_module module_from_spec spec_from_file_location
write_bytes write_text read_bytes read_text unlink touch mkdir rmdir rename open
""".split())
CONTEXT = {"config": {"get", "get_all"}, "send": {"text", "image", "emoji"},
           "llm": {"generate", "get_available_models"},
           "message": {"get_recent", "build_readable", "get_by_id", "get_by_time_in_chat", "count_new"},
           "logger": {"debug", "info", "warning", "warn", "error", "exception", "critical"},
           "storage": {"get", "items", "keys", "values", "pop", "clear", "setdefault", "update"}}
# Literal SDK dispatch is limited to the exact same named, bounded methods.
CALLS = {service + "." + method for service in ("send", "llm", "message", "config")
         for method in CONTEXT[service]}
HISTORY_VIEWS = {"message.get_by_id", "message.get_by_time_in_chat", "message.count_new"}
# Only declared third-party imports use the per-version wheel directory.
# A package named after an unsupported standard library module cannot opt it in.
DISTRIBUTIONS = set(filter(None, os.environ.pop("AIONEMA_PYTHON_DISTRIBUTIONS", "").split(",")))
IMPORT_NAMES = {"pillow": "PIL", "beautifulsoup4": "bs4", "pyyaml": "yaml",
                "python-dateutil": "dateutil", "opencv-python": "cv2",
                "opencv-python-headless": "cv2", "scikit-learn": "sklearn",
                "pycryptodome": "Crypto", "python-dotenv": "dotenv",
                "rapidfuzz": "rapidfuzz", "msgpack": "msgpack"}
DECLARED = {IMPORT_NAMES.get(d, d.replace("-", "_")) for d in DISTRIBUTIONS}
DECLARED -= sys.stdlib_module_names | {"maibot_sdk", "aionema_plugin", "aionema_msgpack", "aionema_rpc",
                                       "plugin", "bridge", "pydantic"}


def declared(module):
    return module and module.partition(".")[0] in DECLARED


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


def setting_kind(value):
    if type(value) is str:
        text(value, 1024)
        return "text"
    if type(value) is bool:
        return "boolean"
    if type(value) is float:
        require(math.isfinite(value))
        return "number"
    if type(value) is list:
        require(len(value) <= 64)
        for item in value:
            text(item, 256)
        return "strings"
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


class Source:
    """Keep declarations and aliases local to the file which defined them."""

    def __init__(self, name, raw):
        require(0 < len(raw) <= 128 * 1024)
        self.name = name
        self.code = raw.decode("utf-8-sig")
        with warnings.catch_warnings():
            warnings.simplefilter("ignore")
            self.tree = ast.parse(self.code, filename=name + ".py", feature_version=(3, 10))
        self.aliases = {}
        self.constants = {}
        self.classes = {n.name: n for n in self.tree.body if isinstance(n, ast.ClassDef)}
        self.functions = {fn.name: fn for fn in functions(self.tree.body)}
        self.exports = (self.classes.keys() | self.functions.keys()
                        | {name for name, _ in assignments(self.tree.body)})


class Plan:
    """Match literal SDK declarations to exact class methods and configuration paths."""

    def __init__(self):
        self.sources = {}
        self.source_bytes = 0
        self.owners = {}
        self.missing = set()
        self.loading = set()
        self.components = {}
        self.direct_calls = set()
        self.fields = {}
        self.bounds = {}
        self.sections = 0
        self.capabilities = set()
        self.notes = set()
        self.read("plugin")
        if self.missing:
            return
        factories = [f for f in functions(self.sources["plugin"].tree.body) if f.name == "create_plugin"]
        require(len(factories) == 1 and not required_args(factories[0].args))
        returns = [n.value for n in factories[0].body if isinstance(n, ast.Return)]
        require(len(returns) == 1)
        instance = returns[0]
        if isinstance(instance, ast.Name):
            instance = dict(assignments(factories[0].body)).get(instance.id)
        require(isinstance(instance, ast.Call))
        self.plugin = self.class_for(instance.func)
        require(self.plugin is not None)
        require(any(self.sdk(base) == "MaiBotPlugin" for base in self.plugin.bases))
        config = dict(assignments(self.plugin.body)).get("config_model")
        if config is not None and not (isinstance(config, ast.Constant) and config.value is None):
            self.config(self.class_for(config), ())
        seen = set()
        for method in functions(self.plugin.body):
            require(method.name not in seen)
            seen.add(method.name)
            if method.name in {"on_load", "on_unload"}:
                require(required_args(method.args) <= {"self"})
            for decorator in method.decorator_list:
                if isinstance(decorator, ast.Call):
                    tag = self.sdk(decorator.func)
                    if tag in POSITIONAL and len(decorator.args) > 1:
                        require(len(decorator.args) - 1 <= len(POSITIONAL[tag]))
                        named = [ast.keyword(arg=k, value=v) for k, v in zip(POSITIONAL[tag], decorator.args[1:])]
                        decorator = ast.Call(func=decorator.func, args=decorator.args[:1],
                                             keywords=named + decorator.keywords)
                    if tag in SKIP:
                        self.notes.add(tag + " declarations are inactive.")
                    elif tag == "HookHandler":
                        self.register_hook(method, decorator)
                    elif tag == "EventHandler":
                        self.register_event(method, decorator)
                    elif tag in KINDS:
                        if tag == "Action":
                            self.notes.add("Action maps to a manual tool. No automatic activation or message routing.")
                        self.register(method, decorator, KINDS[tag])
        require(1 <= len(self.components) <= 16)
        require(len(self.fields) <= 16)
        self.settings({})
        if self.direct_calls or any(cap.startswith(("llm.", "message.", "send.")) for cap in self.capabilities):
            require(any(kind == "command" for kind, _ in self.components))
            self.check_command_services()
        if HISTORY_VIEWS & self.capabilities:
            require("message.get_recent" in self.capabilities)
            self.notes.add("History lookups filter a single authorized local snapshot. No platform IDs or attachments.")
        if "message.build_readable" in self.capabilities:
            require("message.get_recent" in self.capabilities)
        if "message.get_recent" in self.capabilities:
            self.notes.add("One history read per command, current chat only. Up to 32 texts in 24 hours, no account IDs.")
        if any(cap.startswith("llm.") for cap in self.capabilities):
            self.notes.add("Commands share the assigned model. At most one text generation per invocation.")
        if self.capabilities.intersection({"send.image", "send.emoji"}):
            self.notes.add("A command can return one image up to 2 MiB. Emoji are delivered as images.")
        self.notes.add("Static interface check only. One invocation, one reply candidate at most.")
        if any(kind in ("tool", "event") for kind, _ in self.components):
            self.notes.add("Tools and untyped events support manual simulation only.")
        if any(kind in EVENT_ARGS for kind, _ in self.components):
            self.notes.add("Subscriptions are read-only. No stream IDs, sender or recipient identities, "
                           "sending, storage, interception or ordering.")
        if any(kind == "delivery_recorded" for kind, _ in self.components):
            self.notes.add("After-send observers receive confirmed deliveries only, without sent text.")
        if any(kind in HOOK_ARGS for kind, _ in self.components):
            self.notes.add("Hooks cannot send or access storage. Host validation and failure policy apply.")

    def read(self, name):
        require(name not in self.loading)
        if name in self.sources or name in self.missing:
            return
        require(len(self.sources) + len(self.missing) < 9)
        require(all(name.lower() != old.lower() for old in self.sources.keys() | self.missing))
        path = Path(name + ".py")
        require(not path.is_symlink())
        if not path.exists() and name != "plugin":
            self.missing.add(name)
            return
        require(path.is_file())
        with path.open("rb") as handle:
            raw = handle.read(128 * 1024 + 1)
        self.source_bytes += len(raw)
        require(self.source_bytes <= 512 * 1024)
        source = Source(name, raw)
        self.sources[name] = source
        self.loading.add(name)
        self.check_imports(source)
        self.loading.remove(name)
        for attr, node in assignments(source.tree.body):
            value = self.literal(node)
            if value is not MISSING:
                source.constants[attr] = value

    def sibling(self, source, node):
        require(node.level == 1 and node in source.tree.body)
        for imp in node.names:
            name = node.module or imp.name
            require(MODULE.fullmatch(name) and not name.startswith("__")
                    and not RESERVED_MODULE.fullmatch(name))
            require(imp.name != "*" and not imp.name.startswith("__"))
            self.read(name)
            if node.module and name in self.sources:
                require(imp.name in self.sources[name].exports)
            source.aliases[imp.asname or imp.name] = "." + name + ("." + imp.name if node.module else "")

    def check_imports(self, source):
        tree, aliases = source.tree, source.aliases
        for index, node in enumerate(ast.walk(tree)):
            require(index < 30000)
            if isinstance(node, (ast.Name, ast.Attribute, ast.ClassDef)):
                self.owners[node] = source
            if isinstance(node, ast.Import):
                for imp in node.names:
                    require(imp.name in LIBRARIES or imp.name in SDK_MODULES or imp.name in VIRTUAL_MODULES
                            or declared(imp.name))
                    aliases[imp.asname or imp.name.partition(".")[0]] = (
                        imp.name if imp.asname else imp.name.partition(".")[0])
            elif isinstance(node, ast.ImportFrom) and node.level:
                self.sibling(source, node)
            elif isinstance(node, ast.ImportFrom):
                require(node.module in LIBRARIES | SDK_MODULES | {"pydantic"} | set(VIRTUAL_MODULES)
                        or declared(node.module))
                for imp in node.names:
                    if imp.name == "__version__" and node.module == "maibot_sdk":
                        aliases[imp.asname or imp.name] = "maibot_sdk.__version__"
                        continue
                    require(imp.name != "*" and not imp.name.startswith("__"))
                    require(imp.name not in UNSUPPORTED_ATTRS)
                    if node.module in VIRTUAL_MODULES:
                        require(imp.name in VIRTUAL_MODULES[node.module])
                    if node.module in SDK_MODULES:
                        require(imp.name in SDK_NAMES)
                    if node.module == "pydantic":
                        require(imp.name == "Field")
                        self.notes.add("Only literal Field defaults are mapped, without Pydantic validators.")
                    aliases[imp.asname or imp.name] = node.module + "." + imp.name
            elif isinstance(node, ast.Name):
                require(node.id not in DENIED)
            elif isinstance(node, ast.Attribute):
                require(not node.attr.startswith("__") or node.attr == "__init__" or
                        (node.attr == "__version__" and isinstance(node.value, ast.Name)
                         and aliases.get(node.value.id) == "maibot_sdk"))
                require(node.attr not in UNSUPPORTED_ATTRS)
            elif isinstance(node, ast.Call) and isinstance(node.func, ast.Name):
                if node.func.id in {"getattr", "setattr", "hasattr"}:
                    require(len(node.args) >= 2 and isinstance(node.args[1], ast.Constant)
                            and isinstance(node.args[1].value, str) and not node.args[1].value.startswith("_")
                            and node.args[1].value not in UNSUPPORTED_ATTRS)
        # Resolve module aliases after all imports have been seen.
        source.exports.update(aliases)
        if any(path.partition(".")[0] in VIRTUAL_MODULES for path in aliases.values()):
            self.notes.add("Only a virtual plugin.py exists. No file I/O, templates or persistent files.")
        for node in ast.walk(tree):
            if isinstance(node, ast.Attribute):
                chain = attributes(node)
                if chain and aliases.get(chain[0]) in SDK_MODULES and chain[-1] == "HookResult":
                    require(HOOK_RESULT)
                if chain and aliases.get(chain[0]) in VIRTUAL_MODULES:
                    require(chain[1] in VIRTUAL_MODULES[aliases[chain[0]]])
                if chain[:2] == ["self", "ctx"]:
                    chain = chain[1:]
                if chain[:1] == ["ctx"] and len(chain) > 1:
                    if chain[1] in {"call_capability", "plugin_id"}:
                        require(len(chain) == 2)
                        continue
                    require(chain[1] in CONTEXT)
                    if len(chain) >= 3:
                        require(chain[2] in CONTEXT[chain[1]])
                        if chain[1] in ("llm", "message"):
                            self.capabilities.add(chain[1] + "." + chain[2])
                        if chain[1] == "send":
                            self.capabilities.add("reply" if chain[2] == "text" else "send." + chain[2])
                    if chain[1] in {"logger", "storage"}:
                        self.capabilities.add({"logger": "log", "storage": "storage"}[chain[1]])
                if chain and aliases.get(chain[0], "").endswith(".logger"):
                    self.capabilities.add("log")
            if isinstance(node, ast.Call):
                operation = attributes(node.func)[-2:]
                if operation == ["ctx", "call_capability"]:
                    require(len(node.args) <= 1 and all(k.arg is not None for k in node.keywords))
                    require(not node.args or keyword(node, "capability") is None)
                    target = node.args[0] if node.args else keyword(node, "capability")
                    require(isinstance(target, ast.Constant) and target.value in CALLS)
                    self.direct_calls.add(target.value)
                    operation = target.value.split(".")
                    timeout = keyword(node, "timeout_ms")
                    require(timeout is None or self.literal(timeout) is None)
                    fields = []
                    for arg in node.keywords:
                        if arg.arg in ("capability", "timeout_ms"):
                            continue
                        field = {"image_base64":"image_data", "emoji_base64":"emoji_data"}.get(arg.arg, arg.arg)
                        fields.append(ast.keyword(arg=field, value=arg.value))
                    require(len({k.arg for k in fields}) == len(fields))
                    node = ast.Call(func=node.func, args=[], keywords=fields)
                if len(operation) == 2 and operation[0] in ("llm", "message") and operation[1] in CONTEXT[operation[0]]:
                    self.capabilities.add(".".join(operation))
                if operation == ["message", "get_recent"]:
                    require(len(node.args) <= 2 and {a.arg for a in node.keywords}
                            <= {"chat_id", "limit", "hours", "limit_mode", "filter_mai"})
                if operation == ["message", "get_by_id"]:
                    require(len(node.args) <= 1 and {a.arg for a in node.keywords}
                            <= {"message_id", "chat_id", "stream_id", "include_binary_data"})
                    binary = keyword(node, "include_binary_data")
                    require(binary is None or self.literal(binary) is False)
                if operation == ["message", "get_by_time_in_chat"]:
                    require(len(node.args) <= 3 and {a.arg for a in node.keywords}
                            <= {"chat_id", "start_time", "end_time", "limit", "filter_mai"})
                if operation == ["message", "count_new"]:
                    require(len(node.args) <= 2 and {a.arg for a in node.keywords} <= {"chat_id", "since"})
                if operation == ["message", "build_readable"]:
                    require(len(node.args) <= 1 and {a.arg for a in node.keywords}
                            <= {"messages", "timestamp_mode", "truncate", "replace_bot_name"})
                if operation == ["llm", "generate"]:
                    require(len(node.args) <= 4 and {a.arg for a in node.keywords}
                            <= {"prompt", "model", "model_name", "temperature", "max_tokens"})
                if operation == ["llm", "get_available_models"]:
                    require(not node.args and not node.keywords)
                if operation in (["send", "image"], ["send", "emoji"]):
                    self.capabilities.add(".".join(operation))
                    require(len(node.args) <= 2 and {arg.arg for arg in node.keywords}
                            <= {operation[1] + "_data", "stream_id", "return_details"})
                if operation == ["send", "text"]:
                    self.capabilities.add("reply")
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
        aliases = self.owners[node].aliases
        resolved = ".".join([aliases.get(chain[0], chain[0]), *chain[1:]])
        module, _, name = resolved.rpartition(".")
        return name if module in SDK_MODULES or resolved == "pydantic.Field" else ""

    def lookup(self, node, table, default):
        if not isinstance(node, (ast.Name, ast.Attribute)):
            return default
        unit = self.owners[node]
        chain = attributes(node)
        path = ".".join([unit.aliases.get(chain[0], chain[0]), *chain[1:]])
        if path.startswith("."):
            module, _, path = path[1:].partition(".")
            unit = self.sources.get(module)
        return getattr(unit, table).get(path, default) if unit is not None else default

    def class_for(self, node):
        return self.lookup(node, "classes", None)

    def literal(self, node):
        if isinstance(node, (ast.Name, ast.Attribute)):
            return self.lookup(node, "constants", MISSING)
        if isinstance(node, ast.Constant) and type(node.value) in (str, bool, float, int, type(None)):
            return node.value
        if isinstance(node, ast.UnaryOp) and isinstance(node.op, (ast.USub, ast.UAdd)):
            n = self.literal(node.operand)
            if type(n) in (float, int):
                return -n if isinstance(node.op, ast.USub) else n
        if isinstance(node, (ast.List, ast.Tuple)) and len(node.elts) <= 64:
            items = [self.literal(n) for n in node.elts]
            if all(type(item) is str for item in items):
                return items if isinstance(node, ast.List) else tuple(items)
        return MISSING

    def factory_default(self, factory):
        if isinstance(factory, ast.Name) and factory.id == "list":
            return []
        require(isinstance(factory, ast.Lambda) and not required_args(factory.args)
                and not factory.args.defaults and not factory.args.kw_defaults)
        node = factory.body
        if isinstance(node, ast.Call):
            require(isinstance(node.func, ast.Name) and node.func.id == "list"
                    and len(node.args) <= 1 and not node.keywords)
            items = self.literal(node.args[0]) if node.args else []
            require(type(items) in (tuple, list))
            return list(items)
        return self.literal(node)

    def config(self, cls, prefix):
        self.sections += 1
        require(self.sections <= 64 and len(prefix) < 5 and cls is not None)
        require(any(self.sdk(base) == "PluginConfigBase" for base in cls.bases))
        floats = {line.target.id for line in cls.body if isinstance(line, ast.AnnAssign)
                  and isinstance(line.target, ast.Name) and attributes(line.annotation) == ["float"]}
        for attr, node in assignments(cls.body):
            if attr.startswith("_"):
                continue
            path = prefix + (key(attr),)
            field = key("_".join(path))
            description = attr
            factory = None
            if isinstance(node, ast.Call) and self.sdk(node.func) == "Field":
                require(len(node.args) <= 1)
                description = self.literal(keyword(node, "description"))
                for arg in node.keywords:
                    if arg.arg in ("ge", "gt", "le", "lt", "min_length", "max_length"):
                        bound = self.literal(arg.value)
                        require(type(bound) in (int, float) and math.isfinite(bound))
                        if arg.arg.endswith("_length"):
                            require(type(bound) is int and bound >= 0)
                        self.bounds.setdefault(field, {})[arg.arg] = bound
                factory = keyword(node, "default_factory")
                node = keyword(node, "default", node.args[0] if node.args else None)
                require(factory is None or node is None)
            if isinstance(node, ast.Call) and self.class_for(node.func) is not None:
                require(not node.args and not node.keywords)
                factory = node.func
            if self.class_for(factory) is not None:
                self.config(self.class_for(factory), path)
                continue
            default = self.literal(node) if factory is None else self.factory_default(factory)
            if attr in floats and type(default) is int:
                default = float(default)
            kind = setting_kind(default)
            require(field not in self.fields and len(self.fields) < 16)
            self.fields[field] = (path, dict(key=field, kind=kind, default=default,
                                             label=label(description, ".".join(path))))
            if prefix:
                self.notes.add("Nested configuration keys use underscores in the console.")

    def enum_option(self, decorator, field, enum, default):
        node = keyword(decorator, field)
        if node is None:
            return default
        if isinstance(node, ast.Attribute) and self.sdk(node.value) == enum:
            require(node.attr in ENUMS[enum].split())
            return node.attr.lower()
        return self.literal(node)

    def register_event(self, method, decorator):
        event = keyword(decorator, "event_type")
        intercept = keyword(decorator, "intercept_message")
        if intercept is not None and self.literal(intercept) is not False:
            self.notes.add("Intercepting EventHandler declarations are inactive.")
            return
        if event is None:
            self.register(method, decorator, "event")
            return
        if (not isinstance(event, ast.Attribute) or self.sdk(event.value) != "EventType"
                or event.attr not in EVENT_KINDS):
            self.notes.add("Only explicit EventType.ON_MESSAGE and EventType.AFTER_SEND are supported.")
            return
        weight = keyword(decorator, "weight")
        if weight is not None:
            value = self.literal(weight)
            require(type(value) is int and value == 0)
        self.register(method, decorator, EVENT_KINDS[event.attr])

    def register_hook(self, method, decorator):
        point = self.literal(decorator.args[0] if decorator.args else keyword(decorator, "hook"))
        if type(point) is not str or (point not in HOOKS and point != DELIVERY_HOOK):
            self.notes.add("Unknown HookHandler declarations are inactive.")
            return
        timeout = keyword(decorator, "timeout_ms")
        if timeout is not None:
            ms = self.literal(timeout)
            require(type(ms) is int and 0 <= ms <= 2**31 - 1)
        if point == DELIVERY_HOOK:
            mode = keyword(decorator, "mode")
            if not (isinstance(mode, ast.Attribute) and self.sdk(mode.value) == "HookMode"
                    and mode.attr == "OBSERVE"):
                self.notes.add("send_service.after_send requires explicit HookMode.OBSERVE.")
                return
            require(self.enum_option(decorator, "order", "HookOrder", "normal") == "normal")
            require(self.enum_option(decorator, "error_policy", "ErrorPolicy", "skip") == "skip")
            self.register(method, decorator, "delivery_recorded")
            return
        require(self.enum_option(decorator, "mode", "HookMode", "blocking") == "blocking")
        self.notes.add("The host withholds failed edits. Blocking handlers get at most five seconds.")
        order = self.enum_option(decorator, "order", "HookOrder", 0)
        if type(order) is str:
            order = ORDER.get(order)
        require(type(order) is int and -100 <= order <= 100)
        self.register(method, decorator, HOOKS[point], order)

    def register(self, method, decorator, kind, order=None):
        require(len(decorator.args) <= 1 and all(k.arg is not None for k in decorator.keywords))
        hook = self.sdk(decorator.func) == "HookHandler"
        require(len({k.arg for k in decorator.keywords}) == len(decorator.keywords))
        require(not decorator.args or keyword(decorator, "hook" if hook else "name") is None)
        positional = decorator.args[0] if decorator.args and not hook else None
        declared = keyword(decorator, "name", positional)
        name = self.literal(declared)
        if hook and (declared is None or name == ""):
            name = method.name
        name = key(name)
        require((kind, name) not in self.components)
        desc = self.literal(keyword(decorator, "description"))
        if desc is MISSING:
            desc = self.literal(keyword(decorator, "brief_description"))
        # A scoped declaration cannot be reproduced without the original host's identities.
        if kind in {"command", "tool"} or hook or kind in EVENT_ARGS:
            options = {"name", "description", "brief_description", "platforms",
                       "allowed_session", "chat_scope", "operator_only"}
            if hook:
                options.update({"hook", "mode", "order", "error_policy", "timeout_ms"})
            elif kind == "tool":
                if self.sdk(decorator.func) == "Action":
                    options.update({"activation_type", "activation_keywords", "activation_probability",
                                    "chat_mode", "action_parameters", "action_require", "associated_types",
                                    "parallel_action", "action_prompt"})
                else:
                    options.update({"parameters", "detailed_description"})
            elif kind in EVENT_ARGS:
                options.update({"event_type", "intercept_message", "weight"})
            else:
                options.update({"pattern", "aliases", "usage", "examples", "help"})
            require(all(arg.arg in options for arg in decorator.keywords))
            require(all(isinstance(d, ast.Call) and self.sdk(d.func) in HANDLERS
                        for d in method.decorator_list))
        operator = keyword(decorator, "operator_only")
        require(operator is None or self.literal(operator) is False)
        for field in ("platforms", "allowed_session"):
            restriction = keyword(decorator, field)
            if restriction is not None and not (isinstance(restriction, (ast.Tuple, ast.List))
                                                 and not restriction.elts):
                require(self.literal(restriction) is None)
        scope = keyword(decorator, "chat_scope")
        require(scope is None or self.literal(scope) == "all")
        pattern = keyword(decorator, "pattern")
        pattern = "" if pattern is None else text(self.literal(pattern), 512)
        captures = set(re.compile(pattern).groupindex) if pattern else set()
        require(not captures & RESERVED)
        args = method.args
        require(args.args and args.args[0].arg == "self" and not args.posonlyargs)
        required = required_args(args) - {"self"}
        if kind == "command":
            require(required <= COMMAND_ARGS | captures)
        elif order is not None:
            require(required <= HOOK_ARGS[kind])
        elif kind in EVENT_ARGS:
            allowed = EVENT_ARGS[kind] | (set() if hook else {"event_type"})
            require({arg.arg for arg in args.args[1:] + args.kwonlyargs} <= allowed)
        elif kind == "event":
            require(required <= MESSAGE_ARGS | {"event_type"})
        else:
            require(not (required - SCOPES) & RESERVED)
        body = [node for line in method.body for node in ast.walk(line)]
        if not any(isinstance(n, (ast.Call, ast.Return)) for n in body):
            self.notes.add("Empty handlers are not registered.")
            return
        component = dict(name=name, kind=kind, description=label(desc, label(ast.get_docstring(method), name)))
        if order is not None:
            require(not any(isinstance(n, ast.Attribute) and attributes(n)[-2:] in (
                ["ctx", "send"], ["ctx", "storage"]) for n in body))
            component["order"] = order
            self.capabilities.add(kind)
        elif kind in EVENT_ARGS:
            self.check_observer(method, kind)
            if kind == "delivery_recorded":
                component["delivered_only"] = True
            self.capabilities.add(kind)
        elif kind == "command" and any(isinstance(n, ast.Call) and (
                attributes(n.func)[-2:] in (["send", "image"], ["send", "emoji"])
                or (attributes(n.func)[-2:] == ["ctx", "call_capability"] and
                    self.literal(n.args[0] if n.args else keyword(n, "capability")) in ("send.image", "send.emoji")))
                for n in body):
            # Text returned after an image is a local handler result, not a second reply.
            pass
        elif kind == "tool":
            # A returned tool result is only visible to the local operator.
            # Actual ctx.send.text calls already require the reply capability.
            pass
        elif kind != "event" or any(isinstance(n, ast.Return) and n.value is not None
                                    and self.literal(n.value) is not None for n in body):
            self.capabilities.add("reply")
        self.components[kind, name] = (method.name, pattern, component)

    def check_command_services(self):
        """Reject identifiable service access outside a command handler."""
        methods = {fn.name: fn for fn in functions(self.plugin.body)}
        pending = [methods.get(name) for name in ("on_load", "on_unload", "__init__")]
        pending.extend(methods[name] for (kind, _), (name, _, _) in self.components.items()
                       if kind != "command")
        seen = set()
        while pending:
            fn = pending.pop()
            if fn is None or fn in seen:
                continue
            seen.add(fn)
            for node in (n for line in fn.body for n in ast.walk(line)):
                if isinstance(node, ast.Attribute):
                    require(attributes(node)[-2:] not in (["ctx", "llm"], ["ctx", "message"], ["ctx", "call_capability"],
                                                          ["send", "image"], ["send", "emoji"]))
                elif isinstance(node, ast.Call):
                    chain = attributes(node.func)
                    if chain[:1] == ["self"] and len(chain) == 2:
                        pending.append(methods.get(chain[1]))
                    else:
                        pending.append(self.lookup(node.func, "functions", None))

    def check_observer(self, method, kind):
        """Check the handler, lifecycle and statically identifiable direct helpers."""
        unavailable = PRIVATE_FIELDS
        if kind == "delivery_recorded":
            unavailable = unavailable | {"text", "raw_message", "plain_text", "processed_plain_text",
                                         "message_text", "response", "content"}
        methods = {fn.name: fn for fn in functions(self.plugin.body)}
        pending = [method, methods.get("on_load"), methods.get("on_unload")]
        seen = set()
        while pending:
            fn = pending.pop()
            if fn is None or fn in seen:
                continue
            seen.add(fn)
            for node in (n for line in fn.body for n in ast.walk(line)):
                if isinstance(node, ast.Return) and fn is method:
                    require(node.value is None or self.literal(node.value) is None)
                elif isinstance(node, ast.Attribute):
                    require(node.attr not in unavailable and attributes(node)[-2:] not in (
                        ["ctx", "send"], ["ctx", "storage"]))
                elif isinstance(node, ast.Subscript):
                    require(self.literal(node.slice) not in unavailable)
                elif isinstance(node, ast.Call):
                    chain = attributes(node.func)
                    if chain[:1] == ["self"] and len(chain) == 2:
                        pending.append(methods.get(chain[1]))
                    else:
                        pending.append(self.lookup(node.func, "functions", None))
                    if node.args and chain[-1:] in (["get"], ["pop"], ["setdefault"]):
                        require(self.literal(node.args[0]) not in unavailable)
                    if chain == ["getattr"] and len(node.args) > 1:
                        require(self.literal(node.args[1]) not in unavailable | {"send", "storage"})

    def report(self):
        if self.missing:
            return {"missing": sorted(self.missing)}
        return dict(components=[entry[2] for entry in self.components.values()],
                    settings=[entry[1] for entry in self.fields.values()],
                    capabilities=sorted(self.capabilities), limitations=sorted(self.notes))

    def settings(self, supplied):
        require(type(supplied) is dict and supplied.keys() <= self.fields.keys())
        nested = {}
        for field, (path, meta) in self.fields.items():
            value = supplied.get(field, meta["default"])
            if meta["kind"] == "number" and type(value) is int:
                value = float(value)
            require(setting_kind(value) == meta["kind"])
            for bound, limit in self.bounds.get(field, {}).items():
                if bound == "min_length":
                    require(len(value) >= limit)
                elif bound == "max_length":
                    require(len(value) <= limit)
                else:
                    require(type(value) in (int, float) and {"ge": value >= limit, "gt": value > limit,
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

    @classmethod
    def get_config_model(cls):
        return cls.config_model

    @classmethod
    def has_config_model(cls):
        return cls.config_model is not None

    @classmethod
    def build_default_config(cls):
        return cls.config_model().model_dump() if cls.config_model is not None else {}

    def get_default_config(self):
        return type(self).build_default_config()

    def get_plugin_config_data(self):
        return self.config.model_dump() if self.config_model is not None else {}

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
    def __init__(self, *, hook):
        self.hook = hook
        self.lines = []

    def info(self, message, *args, **kwargs):
        line = str(message) % args if args else str(message)
        require(len(self.lines) < 8)
        # A long debug preview must not cancel an otherwise valid text change.
        if self.hook:
            line = line.encode()[:512].decode(errors="ignore")
        self.lines.append(text(line, 512))

    debug = warning = warn = error = exception = critical = info


class Candidate:
    """Collect one candidate. Only the host validates and delivers it."""

    active = False
    rejected = False
    message = None
    details = False

    def __init__(self, kind):
        self.kind = kind
        self.picture = None

    async def image(self, image_data, stream_id, **options):
        return self._picture("image", image_data, stream_id, options)

    async def emoji(self, emoji_data, stream_id, **options):
        return self._picture("emoji", emoji_data, stream_id, options)

    def _picture(self, kind, data, stream, options):
        try:
            require(self.active and self.kind == "command" and stream == STREAM and self.message is None
                    and type(stream) is str and type(data) is str and 0 < len(data) <= 4 * ((2 * 1024 * 1024 + 2) // 3)
                    and set(options) <= {"return_details"} and type(options.get("return_details", False)) is bool)
            decoded = base64.b64decode(data, validate=True)
            require(0 < len(decoded) <= 2 * 1024 * 1024)
        except Exception:
            self.rejected = True
            raise Unsupported() from None
        self.picture = {"kind": kind, "data": data}
        self.message = ""
        if options.get("return_details"):
            return {"sent": False, "simulated": True, "message_id": None}
        return True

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
    """Virtual presence checks for optional templates. No filesystem access."""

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


class Loader:
    """Load only the previously inspected source bytes, without searching sys.path."""

    def __init__(self, sources):
        self.sources = sources
        self.modules = {}

    def load(self, name):
        if name not in self.modules:
            source = self.sources[name]
            module = ModuleType("_aionema." + name)
            module.__file__ = name + ".py"
            module.__package__ = "_aionema"
            module.__dict__["__builtins__"] = dict(vars(builtins), __import__=self.plugin_import)
            sys.modules[module.__name__] = self.modules[name] = module
            # Only reached on invocation after the host verifies code and authorization.
            exec(compile(source.code, module.__file__, "exec", dont_inherit=True), vars(module))
        return self.modules[name]

    def plugin_import(self, name, globals=None, locals=None, fromlist=(), level=0):
        if level:
            require(level == 1 and fromlist)
            if name:
                return self.load(name)
            return SimpleNamespace(**{stem: self.load(stem) for stem in fromlist})
        if name == "pathlib":
            return SimpleNamespace(Path=PackagePath)
        if name == "shutil":
            return SimpleNamespace(copy2=no_copy)
        require(name in LIBRARIES or name in SDK_MODULES or name == "pydantic" or declared(name))
        return builtins.__import__(name, globals, locals, fromlist, level)


def decorator(kind):
    def register(name, *args, pattern="", **options):
        fields = POSITIONAL["Command" if kind == "command" else "Tool"]
        require(len(args) <= len(fields))
        for field, value in zip(fields, args):
            if field == "pattern":
                pattern = value
            else:
                require(field not in options)
                options[field] = value
        def attach(fn):
            tags = list(getattr(fn, "_aionema_tags", ()))
            tags.append((kind, name, pattern, options))
            fn._aionema_tags = tags
            return fn
        return attach
    return register


def ignore(*args, **kwargs):
    return lambda fn: fn


def action_handler(name, description="", *, action_parameters=None, **options):
    require(action_parameters is None or type(action_parameters) is dict)
    params = [{"name":key(k), "param_type":"string", "required":False}
              for k in (action_parameters or {})]
    return decorator("tool")(name, description=description, parameters=params, **options)


def event_handler(name, description="", event_type=MISSING, intercept_message=False, weight=0, **options):
    if intercept_message is not False:
        return ignore()
    if event_type is MISSING:
        return decorator("event")(name, **options)
    if type(event_type) is not sys.modules["maibot_sdk"].EventType or event_type.name not in EVENT_KINDS:
        return ignore()
    return decorator(EVENT_KINDS[event_type.name])(name, event_type=event_type, **options)


def hook_handler(hook, *, name=None, **options):
    kind = HOOKS.get(hook)
    if hook == DELIVERY_HOOK and options.get("mode") is sys.modules["maibot_sdk"].HookMode.OBSERVE:
        kind = "delivery_recorded"
    if kind is None:
        return ignore()
    def attach(fn):
        return decorator(kind)(name or fn.__name__, **options)(fn)
    return attach


def facade(logger):
    from enum import Enum
    sdk = ModuleType("maibot_sdk")
    sdk.__version__ = SDK_VERSION
    if HOOK_RESULT:
        # The v2.22 return type is a TypedDict with a dict constructor.
        sdk.HookResult = dict
    sdk.PluginConfigBase = PluginConfigBase
    sdk.Field = Field
    sdk.HookHandler = hook_handler
    sdk.MaiBotPlugin = MaiBotPlugin
    sdk.PluginContext = SimpleNamespace
    sdk.ToolParameterInfo = SimpleNamespace
    sdk.CONFIG_RELOAD_SCOPE_SELF = "self"
    sdk.logger = logger
    sdk.get_logger = lambda *a, **k: logger
    for name, kind in KINDS.items():
        setattr(sdk, name, decorator(kind))
    sdk.Action = action_handler
    if "SendResult" in SDK_NAMES:
        sdk.SendResult = dict
    sdk.EventHandler = event_handler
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
    if type(params) is dict:
        require(params.get("type", "object") == "object" and type(params.get("properties")) is dict)
        required = params.get("required", [])
        require(type(required) is list and set(required) <= params["properties"].keys())
        out = []
        for field, info in params["properties"].items():
            require(type(info) is dict and info.keys() <= {"type", "description", "enum", "default"})
            out.append({"name":field, "param_type": info.get("type","string"),
                        "required": field in required, "enum":info.get("enum")})
        params = out
    require(type(params) in (list, tuple) and len(params) <= 64)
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
        choices = meta.get("enum_values") or meta.get("enum")
        if choices:
            require(type(choices) in (tuple, list) and values[name] in choices)
    return values


def hook_args(kind, body, hook):
    if kind == "filter_history":
        return {"items": [{"index": i, "role": role, "item_type": role.title() + "MessageItem"}
                          for i, role in enumerate(hook["roles"])]}
    if kind == "before_plan":
        return {"text": body, "extra_prompt": ""}
    if kind == "after_reply":
        return {"response": body}
    group_id = hook["group_id"]
    info = {"group_info": {"group_id": group_id}} if group_id is not None else {}
    return {"message": {"message_info": info, "processed_plain_text": body,
                        "raw_message": [{"type": "text", "data": body}]}}


def hook_result(kind, value, body, hook):
    # Rebuild the input independently of any in-place changes made by the handler.
    original = hook_args(kind, body, hook)
    if value is None:
        value = {"action": "continue"}
    require(type(value) is dict)
    if value.get("action") in ("abort", "block"):
        require(kind in POST_HOOKS and value.keys() <= {"action", "custom_result"})
        # An upstream reason is local control data, never a replacement reply.
        details = value.get("custom_result")
        if details is not None:
            require(type(details) is dict and details.keys() <= {"reason"})
            text(details.get("reason", ""), 4096)
        return {"text": "", "blocked": True}
    require(value.keys() <= {"action", "modified_kwargs"})
    require(value.get("action") == "continue")
    changed = value.get("modified_kwargs", original)
    require(type(changed) is dict and changed.keys() <= original.keys())
    if kind == "filter_history":
        items = changed["items"]
        require(type(items) is list and len(items) <= len(original["items"]))
        kept = set()
        last = -1
        for item in items:
            require(type(item) is dict)
            i = item.get("index")
            require(type(i) is int and last < i < len(original["items"]) and item == original["items"][i])
            kept.add(i)
            last = i
        omitted = [i for i in range(len(original["items"])) if i not in kept]
        require(all(hook["roles"][i] == "assistant" for i in omitted))
        return {"text": "", "omit": omitted}
    if kind == "before_plan":
        require(changed.get("text", body) == body)
        return {"text": text(changed["extra_prompt"], 4096)}
    if kind == "after_reply":
        answer = changed["response"]
    else:
        message = changed["message"]
        require(type(message) is dict and message.keys() == original["message"].keys())
        require(message["message_info"] == original["message"]["message_info"])
        parts = message["raw_message"]
        require(type(parts) is list and len(parts) == 1 and type(parts[0]) is dict
                and parts[0].keys() == {"type", "data"} and parts[0]["type"] == "text")
        answer = parts[0]["data"]
        require(message["processed_plain_text"] in (body, answer))
    require(text(answer, 16384).strip() or not body)
    return {"text": answer, "blocked": False}


def event_args(kind, options, body, event):
    message = {key: event[key] for key in ("message_id", "platform", "audience")}
    values = {"event": MappingProxyType(event), "message": MappingProxyType(message)}
    if "event_type" in options:
        values["event_type"] = options["event_type"]
    if kind == "message_observed":
        message.update(raw_message=body, processed_plain_text=body)
        values.update(text=body, message_text=body, plain_text=body, raw_message=body)
    else:
        values["status"] = message["status"] = event["status"]
    return values


def arguments(fn, kind, name, pattern, options, request):
    body = request["text"]
    if kind == "command":
        values = command_args(name, pattern, options, body)
    elif kind == "tool":
        values = tool_args(options, body)
    elif kind in HOOK_ARGS:
        values = hook_args(kind, body, request["hook"])
    elif kind in EVENT_ARGS:
        values = event_args(kind, options, body, request["event"])
    else:
        values = dict(plain_text=body, text=body, message=body, message_text=body,
                      raw_message=body, event_type=options.get("event_type", "on_message"))
    if kind not in HOOK_ARGS and kind not in EVENT_ARGS:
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


def component_type(kind):
    if kind in HOOK_ARGS:
        return "hook"
    if kind in EVENT_ARGS or kind == "event":
        return "event_handler"
    require(kind in ("command", "tool"))
    return kind


def parse(plan, frame):
    payload = frame["payload"]
    require(payload.keys() == {"component_name", "args"} and type(payload["args"]) is dict)
    request = payload["args"]
    fields = {"kind", "text", "config", "storage"}
    kind = request["kind"]
    component = component_type(kind)
    method = "plugin.emit_event" if component == "event_handler" else "plugin.invoke_" + component
    require(frame["method"] == method and (kind, payload["component_name"]) in plan.components)
    if kind == "command" and any(cap.startswith(("llm.", "message.")) for cap in plan.capabilities):
        fields.add("services")
        services = request["services"]
        require(type(services) is dict and services.keys() <= {"models", "generate", "recent", "readable"})
        require(all(type(services.get(k, False)) is bool for k in ("generate", "recent", "readable")))
        require(("models" in services) == ("llm.get_available_models" in plan.capabilities))
        if "models" in services:
            models = services["models"]
            require(type(models) is list and len(models) <= 1
                    and all(type(name) is str and name.strip() for name in models))
        require("llm.generate" in plan.capabilities or not services["generate"])
        require(services.get("recent", False) == ("message.get_recent" in plan.capabilities))
        require(services.get("readable", False) == ("message.build_readable" in plan.capabilities))
    if kind in EVENT_ARGS:
        fields.add("event")
        event = request["event"]
        require(kind in plan.capabilities and request["storage"] == {})
        require(type(event) is dict and event.keys() == {"id", "message_id", "platform", "audience", "status"})
        for field in ("id", "message_id"):
            require(re.fullmatch(r"[a-f0-9]{64}", text(event[field], 64)))
        require(text(event["platform"], 128).strip() and event["audience"] in ("group", "direct"))
        if kind == "message_observed":
            require(event["status"] is None)
        else:
            require(event["status"] == "delivered" and request["text"] == "")
    elif kind in HOOK_ARGS:
        fields.add("hook")
        hook = request["hook"]
        require(type(hook) is dict and hook.keys() == {"roles", "group_id"} and request["storage"] == {})
        roles, group = hook["roles"], hook["group_id"]
        require(type(roles) is list and len(roles) <= 64 and all(r in ("assistant", "user") for r in roles))
        require(request["text"] == "" if kind == "filter_history" else not roles)
        require(group is None or (kind == "before_send" and text(group, 1024).strip()))
    require(request.keys() == fields)
    request["name"] = payload["component_name"]
    request["request_id"] = str(frame["request_id"])
    text(request["text"], 16384 if kind in HOOK_ARGS or kind == "message_observed" else 4096)
    request["config"] = plan.settings(request["config"])
    request["storage"] = storage(request["storage"])
    require("storage" in plan.capabilities or not request["storage"])
    return request


class Session:
    """Single invocation on two independent, synchronous RPC request sequences."""

    def __init__(self, pipe):
        self.started = time.monotonic_ns()
        self.pipe = pipe
        self.input = sys.stdin.buffer
        self.sequence = 0
        self.host_ids = set()
        self.active = None

    def send(self, message_type, request_id, method, plugin_id, payload, limit=FRAME_LIMIT):
        frame = dict(protocol_version="1.0.0", message_type=message_type, request_id=request_id,
                     method=method, plugin_id=plugin_id, payload=payload, error=None,
                     timestamp_ms=time.time_ns() // 1_000_000, timeout_ms=5000 if message_type == "request" else 0)
        self.pipe.write(self.codec.encode_frame(frame, limit))
        self.pipe.flush()

    def ask(self, method, plugin_id, payload):
        self.sequence += 1
        self.send("request", self.sequence, method, plugin_id, payload)
        reply = self.codec.read_frame(self.input, FRAME_LIMIT)
        require(reply["message_type"] == "response" and reply["error"] is None
                and reply["request_id"] == self.sequence and reply["plugin_id"] == plugin_id
                and reply["method"] == method)
        return reply["payload"]

    def receive(self, plugin_id, limit=FRAME_LIMIT):
        frame = self.codec.read_frame(self.input, limit)
        require(frame["message_type"] == "request" and frame["error"] is None
                and frame["plugin_id"] == plugin_id and frame["request_id"] not in self.host_ids)
        self.host_ids.add(frame["request_id"])
        return frame

    def answer(self, request, payload, limit=FRAME_LIMIT):
        self.send("response", request["request_id"], request["method"], request["plugin_id"], payload, limit)

    def start(self, plan):
        token, runner, self.plugin, version = (os.environ.pop("AIONEMA_RPC_" + key)
                                               for key in ("TOKEN", "RUNNER", "PLUGIN", "VERSION"))
        require(all(value.strip() for value in (token, runner, self.plugin, version)))
        # The host installs this file alongside the bridge. Neither inspection
        # nor plugin module discovery imports the transport or any plugin code.
        import importlib.util
        path = Path(__file__).resolve().with_name("aionema_msgpack.py")
        spec = importlib.util.spec_from_file_location("aionema_msgpack", path)
        self.codec = importlib.util.module_from_spec(spec)
        sys.modules[spec.name] = self.codec
        spec.loader.exec_module(self.codec)

        hello = self.ask("runner.hello", "", dict(runner_id=runner, sdk_version=SDK_VERSION, session_token=token))
        require(hello.keys() == {"accepted", "host_version", "reason"} and hello["accepted"] is True
                and hello["host_version"] == HOST_VERSION and hello["reason"] == "")
        report = plan.report()
        components = []
        for meta in report["components"]:
            entry = dict(name=meta["name"], component_type=component_type(meta["kind"]), plugin_id=self.plugin,
                         chat_scope="all", allowed_session=[], metadata=meta)
            if HOST_VERSION.startswith("1.4."):
                entry["platforms"] = []
            components.append(entry)
        registration = dict(plugin_id=self.plugin, plugin_version=version, components=components,
                            capabilities_required=report["capabilities"])
        reply = self.ask("plugin.register_components", self.plugin, registration)
        require(reply.keys() == {"accepted"} and reply["accepted"] is True)
        ready = self.ask("runner.ready", "", dict(loaded_plugins=[self.plugin], failed_plugins=[]))
        require(ready.keys() == {"accepted"} and ready["accepted"] is True)
        health = self.receive("")
        require(health["method"] == "plugin.health" and not health["payload"])
        uptime = (time.monotonic_ns() - self.started) // 1_000_000
        self.answer(health, dict(healthy=True, loaded_plugins=[self.plugin], uptime_ms=uptime))

    @contextmanager
    def capability(self, request_id, method, **params):
        require(self.active == request_id)
        # A failed exchange invalidates the invocation even if the plugin catches the exception.
        self.active = None
        reply = self.ask("cap.call", self.plugin, dict(capability=method, args=params))
        require(reply.keys() == {"success", "result"} and reply["success"] is True
                and type(reply["result"]) is dict)
        yield reply["result"]
        self.active = request_id

    def finish(self):
        shutdown = self.receive("")
        payload = shutdown["payload"]
        require(shutdown["method"] == "plugin.shutdown" and payload.keys() == {"reason", "drain_timeout_ms"}
                and payload["reason"] == "completed" and type(payload["drain_timeout_ms"]) is int
                and payload["drain_timeout_ms"] == 0)
        self.answer(shutdown, dict(acknowledged=True))
        require(self.input.read(1) == b"")


def check_prompt(prompt):
    if type(prompt) is str:
        require(text(prompt, 16384).strip())
        return
    require(type(prompt) is list and 1 <= len(prompt) <= 32)
    remaining = 16384
    for i, item in enumerate(prompt):
        require(type(item) is dict and item.keys() == {"role", "content"}
                and (item["role"] in ("user", "assistant") or (i == 0 and item["role"] == "system"))
                and text(item["content"], remaining).strip())
        remaining -= len(item["content"].encode())
    require(prompt[-1]["role"] == "user")


def command_services(request, session, permissions):
    """Expose the command's grants. Reading and generating each spend one host call."""
    config = request["services"]
    models = config.get("models")
    can_generate = config.get("generate", False)
    can_read = config.get("recent", False)

    async def get_available_models():
        require(models is not None)
        return list(models)

    async def generate(prompt, model="", temperature=None, max_tokens=None, *, model_name=""):
        nonlocal can_generate
        require(type(model_name) is str and type(model) is str and (not model_name or not model or model == model_name))
        model = model or model_name
        require(can_generate and type(model) is str and (not model or models is None or model in models))
        require(temperature is None or (type(temperature) in (int, float) and 0 <= temperature <= 2))
        require(max_tokens is None or (type(max_tokens) is int and 0 < max_tokens < 2**32))
        check_prompt(prompt)
        can_generate = False
        with session.capability(request["request_id"], "llm.generate", prompt=prompt,
                                model=model, temperature=temperature, max_tokens=max_tokens) as result:
            require(result.keys() == {"success", "model", "model_name", "response", "reasoning"}
                    and result["success"] is True and result["reasoning"] == ""
                    and type(result["model"]) is str and result["model"].strip()
                    and result["model_name"] == result["model"]
                    and (not model or model == result["model"])
                    and (models is None or result["model"] in models)
                    and text(result["response"], 16384).strip())
            return result

    issued = None

    async def get_recent(chat_id, limit=10, *, hours=24, limit_mode="latest", filter_mai=False):
        nonlocal can_read, issued
        require(can_read and chat_id == STREAM and limit_mode == "latest" and type(filter_mai) is bool)
        require(type(limit) is int and 1 <= limit <= 100 and type(hours) in (int, float) and 0 <= hours <= 24)
        can_read = False
        with session.capability(request["request_id"], "message.get_recent",
                                limit=limit, hours=hours, include_replies=not filter_mai) as result:
            require(result.keys() == {"messages"} and type(result["messages"]) is list
                    and len(result["messages"]) <= min(limit, 32))
            messages = []
            remaining = 16384
            for i, row in enumerate(result["messages"]):
                require(type(row) is dict and row.keys() == {"role", "text", "at_ms"}
                        and (row["role"] == "user" or (not filter_mai and row["role"] == "assistant"))
                        and type(row["at_ms"]) is int and -(2**63) <= row["at_ms"] < 2**63
                        and text(row["text"], remaining).strip())
                remaining -= len(row["text"].encode())
                messages.append(dict(message_id=f"local-{i}", session_id=STREAM, platform="local",
                                     timestamp=str(row["at_ms"] / 1000), processed_plain_text=row["text"],
                                     role=row["role"], message_info={},
                                     raw_message=[{"type": "text", "data": row["text"]}]))
            issued = json.loads(encode(messages))
            return messages

    def snapshot(chat_id):
        require(chat_id == STREAM and issued is not None)
        return json.loads(encode(issued))

    def seconds(timestamp):
        require(type(timestamp) in (str, int, float))
        try:
            value = float(timestamp)
        except ValueError:
            from datetime import datetime
            value = datetime.fromisoformat(timestamp).timestamp()
        require(math.isfinite(value))
        return value

    async def get_by_id(message_id, *, chat_id="", stream_id="", include_binary_data=False):
        require(chat_id in ("", STREAM) and stream_id in ("", STREAM) and include_binary_data is False)
        require(type(message_id) is str and re.fullmatch(r"local-[0-9]{1,2}", message_id))
        return next((row for row in snapshot(STREAM) if row["message_id"] == message_id), None)

    async def get_by_time_in_chat(chat_id, start_time, end_time, *, limit=32, filter_mai=False):
        require(type(limit) is int and 1 <= limit <= 32 and type(filter_mai) is bool)
        start, end = seconds(start_time), seconds(end_time)
        require(start <= end)
        return [row for row in snapshot(chat_id) if start <= float(row["timestamp"]) <= end
                and (not filter_mai or row["role"] != "assistant")][-limit:]

    async def count_new(chat_id, since):
        start = seconds(since)
        return sum(float(row["timestamp"]) > start for row in snapshot(chat_id))

    async def build_readable(messages, *, replace_bot_name=True, timestamp_mode="relative", truncate=False):
        require(config.get("readable") and type(messages) is list and len(messages) <= 32
                and type(replace_bot_name) is bool and type(truncate) is bool
                and timestamp_mode in (None, "relative", "normal"))
        lines = []
        for message in messages:
            require(message["session_id"] == STREAM and message["role"] in ("assistant", "user"))
            role = "Bot" if replace_bot_name and message["role"] == "assistant" else message["role"]
            body = text(message["processed_plain_text"], 16384)
            if truncate and len(body) > 200:
                body = body[:200] + "…"
            stamp = float(message["timestamp"])
            prefix = ""
            if timestamp_mode == "relative":
                prefix = f"[{max(0, int(time.time()-stamp))}s ago] "
            elif timestamp_mode == "normal":
                prefix = time.strftime("[%Y-%m-%d %H:%M:%S] ", time.localtime(stamp))
            lines.append(f"{prefix}{role}: {body}")
        return "\n".join(lines)

    services = {}
    if models is not None or can_generate:
        services["llm"] = SimpleNamespace(get_available_models=get_available_models, generate=generate)
    if can_read:
        views = {"get_by_id":get_by_id, "get_by_time_in_chat":get_by_time_in_chat, "count_new":count_new}
        services["message"] = SimpleNamespace(get_recent=get_recent, build_readable=build_readable,
            **{name: fn for name, fn in views.items() if "message." + name in permissions})
    return services


async def invoke(plan, request, session):
    kind, name = request["kind"], request["name"]
    services = command_services(request, session, plan.capabilities) if "services" in request else {}
    logger = Logger(hook=kind in HOOK_ARGS)
    facade(logger)
    loader = Loader(plan.sources)
    module = loader.load("plugin")
    plugin = await call(module.create_plugin)
    owner = loader.modules[plan.owners[plan.plugin].name]
    require(type(plugin) is vars(owner)[plan.plugin.name] and isinstance(plugin, MaiBotPlugin))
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
    send = Candidate(kind)
    ctx = SimpleNamespace(logger=logger, config=ConfigView(config), plugin_id=session.plugin)
    if kind == "command" and plan.direct_calls:
        async def call_capability(capability, timeout_ms=None, **kwargs):
            require(session.active == request["request_id"] and timeout_ms is None)
            require(type(capability) is str and capability in plan.direct_calls and capability in CALLS)
            namespace, method = capability.split(".")
            if capability in ("send.image", "send.emoji") and method + "_base64" in kwargs:
                require(method + "_data" not in kwargs)
                kwargs[method + "_data"] = kwargs.pop(method + "_base64")
            return await getattr(getattr(ctx, namespace), method)(**kwargs)
        ctx.call_capability = call_capability
    if kind not in EVENT_ARGS:
        ctx.send = send
    if kind not in HOOK_ARGS and kind not in EVENT_ARGS and "storage" in plan.capabilities:
        ctx.storage = request["storage"]
    plugin.ctx = ctx
    method, expected, _ = plan.components[kind, name]
    fn = getattr(plugin, method)
    tags = [tag for tag in getattr(fn, "_aionema_tags", ())
            if tag[:3] == (kind, name, expected)]
    require(len(tags) == 1)
    options = tags[0][3]
    require(options.get("operator_only", False) is False and options.get("chat_scope", "all") == "all"
            and all(options.get(field) in (None, [], ()) for field in ("allowed_session", "platforms")))
    kwargs = arguments(fn, *tags[0], request)
    await call(plugin.on_load)
    try:
        session.active = request["request_id"]
        vars(ctx).update(services)
        send.active = kind not in HOOK_ARGS and kind not in EVENT_ARGS
        timeout = options.get("timeout_ms", 0) if kind in HOOK_ARGS or kind in EVENT_ARGS else 0
        require(type(timeout) is int and timeout >= 0)
        if timeout:
            # The Rust worker independently caps the entire process, including
            # synchronous handlers and plugin initialization.
            started = asyncio.get_running_loop().time()
            limit = min(5000, timeout) / 1000
            value = await asyncio.wait_for(call(fn, **kwargs), limit)
            require(asyncio.get_running_loop().time() - started <= limit)
        else:
            value = await call(fn, **kwargs)
        require(session.active == request["request_id"])
    finally:
        session.active = None
        send.active = False
        for service in services:
            vars(ctx).pop(service, None)
        await call(plugin.on_unload)
    require(not send.rejected and (not logger.lines or "log" in plan.capabilities))
    outcome = dict(storage=storage(request["storage"]), logs=logger.lines)
    if kind in EVENT_ARGS:
        require(value is None and send.message is None and not outcome["storage"])
        return outcome | {"text": ""}
    if kind in HOOK_ARGS:
        require(send.message is None and kind in plan.capabilities)
        return outcome | hook_result(kind, value, request["text"], request["hook"])
    if kind == "tool" and send.details:
        # The original tool may report a failed send after receiving sent=false.
        # Surface the local draft separately from the real delivery outcome.
        require(type(value) is dict and value.get("success") is False)
        answer = text("本机模拟 · 未发送，未收到平台回执。候选文本\n" + send.message, 4096)
    else:
        answer = result_text(kind, value, send.message)
    require(not answer or "reply" in plan.capabilities or (kind == "tool" and send.message is None))
    if send.picture is not None:
        require("send." + send.picture["kind"] in plan.capabilities and kind == "command")
        outcome["image"] = send.picture
    return outcome | {"text": answer}


def main():
    require(sys.argv[1:] in ([], ["inspect"]))
    plan = Plan()
    if sys.argv[1:]:
        response = encode(plan.report())
        require(len(response) < FRAME_LIMIT)
        sys.stdout.buffer.write(response + b"\n")
        return
    require(not plan.missing)
    with os.fdopen(os.dup(1), "wb") as channel:
        with open(os.devnull, "wb") as sink:
            os.dup2(sink.fileno(), 1)
            os.dup2(sink.fileno(), 2)
        session = Session(channel)
        session.start(plan)
        frame = session.receive(session.plugin, 256 * 1024)
        request = parse(plan, frame)
        site = os.environ.pop("AIONEMA_PYTHON_SITE", None)
        if DISTRIBUTIONS:
            require(site and os.path.isabs(site) and os.path.isdir(site))
            sys.path.append(site)
        result = asyncio.run(invoke(plan, request, session))
        limit = FRAME_LIMIT + len(result.get("image", {}).get("data", ""))
        session.answer(frame, dict(success=True, result=result), limit)
        session.finish()


if __name__ == "__main__":
    try:
        main()
    except Exception:
        sys.exit(1)
