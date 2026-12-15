"""Aionema's single-file Python plugin API and one-invocation JSON protocol."""

from __future__ import annotations

import base64
import contextlib
from dataclasses import dataclass
import json
import math
import os
import re
import sys
from types import MappingProxyType
from typing import BinaryIO, Callable, Iterator, Mapping, MutableMapping

__all__ = ["Candidate", "Config", "Context", "Event", "HookResult", "Image", "LLM", "Message", "Messages", "Plugin", "PluginError", "Storage"]
__release__ = "0.1.0-alpha.25"
# Wheel names and Python metadata use the normalized PEP 440 spelling.
__version__ = __release__.replace("-alpha.", "a")

_POST_HOOKS = ("after_reply", "before_send")
_FILTERS = ("filter_recall", "filter_learning")
_HOOKS = ("filter_history", *_FILTERS, "before_plan", *_POST_HOOKS)
_EVENTS = ("message_observed", "delivery_recorded")
_AUDIENCES = ("group", "direct")
_STATUSES = ("uncertain", "delivered", "rejected", "suppressed")
_KINDS = ("command", "tool", "event", *_HOOKS, *_EVENTS)
_KEY = re.compile(r"[a-z][a-z0-9_]{0,47}")
_OUTPUT_LIMIT = 64 * 1024
_IMAGE_LIMIT = 2 * 1024 * 1024
_IMAGE_BASE64 = 4 * ((_IMAGE_LIMIT + 2) // 3)
_INPUT_LIMIT = 256 * 1024
_CONFIG_LIMIT = 128 * 1024
_MAX_PARAMETERS = 12
_FIELDS = {"protocol", "request_id", "action", "kind", "name", "text", "config", "storage"}


class PluginError(ValueError):
    """The request or plugin result is outside the v1 contract."""


def _require(ok: bool, message: str) -> None:
    if not ok:
        raise PluginError(message)


def _text(value: object, limit: int, field: str) -> str:
    _require(type(value) is str and len(value.encode("utf-8")) <= limit,
             f"{field} must be a string of at most {limit} UTF-8 bytes")
    return value


def _key(value: object) -> str:
    _require(type(value) is str and _KEY.fullmatch(value) is not None,
             "expected a lowercase ASCII name matching [a-z][a-z0-9_]{0,47}")
    return value


_Argument = str | int | bool | float
_ARGUMENT_KINDS = {str: "text", int: "integer", bool: "boolean", float: "number"}
_Setting = _Argument | tuple[str, ...]


def _setting(value: object, kind: str | None = None) -> _Setting:
    actual = "strings" if type(value) is list else _ARGUMENT_KINDS.get(type(value))
    if kind == "number" and actual == "integer":
        try:
            value = float(value)
        except OverflowError:
            raise PluginError("number setting must be finite") from None
        actual = "number"
    _require(actual is not None and (kind is None or actual == kind),
             "setting type must match its declaration")
    if actual == "text":
        _text(value, 1024, "text setting")
    if actual == "integer":
        _require(-(2**31) <= value < 2**31, "integer setting must fit signed 32 bits")
    if actual == "number":
        _require(math.isfinite(value), "number setting must be finite")
    if actual == "strings":
        _require(len(value) <= 64, "strings setting allows at most 64 items")
        return tuple(_text(item, 256, "strings item") for item in value)
    return value


def _order(value: object) -> int:
    _require(type(value) is int and -100 <= value <= 100, "order must be an integer from -100 to 100")
    return value


def _unique(pairs: list[tuple]) -> dict:
    obj = dict(pairs)
    _require(len(obj) == len(pairs), "duplicate JSON key")
    return obj


def _invalid_constant(_: str) -> None:
    raise PluginError("nonfinite JSON value")


def _decode(data: bytes | str) -> dict:
    if isinstance(data, bytes):
        data = data.decode("utf-8")
    obj = json.loads(data, object_pairs_hook=_unique, parse_constant=_invalid_constant)
    _require(type(obj) is dict, "expected a JSON object")
    return obj


def _encode(obj: object) -> bytes:
    return json.dumps(obj, ensure_ascii=False, allow_nan=False, separators=(",", ":")).encode("utf-8")


_HostCall = Callable[[str, dict], dict]


def _exchange(pipe: BinaryIO, request_id: str) -> _HostCall:
    """Bind service frames to this request. All other stdout stays redirected."""
    def call(method: str, params: dict) -> dict:
        frame = _encode(dict(protocol=1, request_id=request_id, action="host_call",
                             method=method, params=params)) + b"\n"
        _require(len(frame) <= _OUTPUT_LIMIT, "host call exceeds 64 KiB")
        pipe.write(frame)
        pipe.flush()
        incoming = sys.stdin.buffer.readline(_OUTPUT_LIMIT + 1)
        _require(len(incoming) <= _OUTPUT_LIMIT and incoming.endswith(b"\n"), "invalid host frame")
        result = _decode(incoming)
        _require(result.keys() == {"protocol", "request_id", "action", "result"}
                 and type(result["protocol"]) is int and result["protocol"] == 1
                 and result["request_id"] == request_id and result["action"] == "host_result",
                 "mismatched host response")
        return result["result"]

    return call


@dataclass(frozen=True)
class Message:
    """One historical text in ledger order, with time in Unix milliseconds."""

    role: str
    text: str
    at_ms: int


class Messages:
    """A single, bounded read of the chat that triggered the command."""

    def __init__(self, call: _HostCall | None, readable: bool = False) -> None:
        self._call = call
        self._readable = readable

    def get_recent(self, limit: int = 20, *, hours: float = 24,
                   include_replies: bool = True) -> tuple[Message, ...]:
        """Get at most 32 visible lines before this command, oldest first."""
        _require(self._call is not None, "message.get_recent unavailable or already used")
        _require(type(limit) is int and 1 <= limit <= 100 and type(include_replies) is bool
                 and type(hours) in (float, int) and 0 <= hours <= 24, "invalid history request")
        call, self._call = self._call, None
        result = call("message.get_recent", dict(limit=limit, hours=hours, include_replies=include_replies))
        _require(type(result) is dict and result.keys() == {"messages"}, "invalid history")
        rows = result["messages"]
        _require(type(rows) is list and len(rows) <= min(limit, 32), "invalid history size")
        lines = []
        size = 0
        for row in rows:
            _require(type(row) is dict and row.keys() == {"role", "text", "at_ms"}
                     and (row["role"] == "user" or (include_replies and row["role"] == "assistant"))
                     and type(row["at_ms"]) is int and _text(row["text"], 16384, "message").strip(),
                     "invalid history line")
            size += len(row["text"].encode())
            lines.append(Message(**row))
        _require(size <= 16384, "history exceeds 16 KiB")
        return tuple(lines)

    def build_readable(self, messages: tuple[Message, ...]) -> str:
        """Format the supplied text locally, with no second history lookup."""
        _require(self._readable, "message.build_readable unavailable")
        return "\n".join(f"{line.role}: {line.text}" for line in messages)


class LLM:
    """Command-only access to the selected model through the host."""

    def __init__(self, services: Mapping, call: _HostCall | None) -> None:
        _require(isinstance(services, Mapping) and services.keys() <= {"models", "generate", "recent", "readable"}
                 and all(type(services.get(k, False)) is bool for k in ("generate", "recent", "readable"))
                 and (not services.get("readable") or services.get("recent")), "invalid command services")
        self._models = None
        if "models" in services:
            names = services["models"]
            _require(type(names) is list and len(names) <= 1
                     and all(type(n) is str and n.strip() for n in names), "invalid available models")
            self._models = tuple(names)
        self._call = call if services.get("generate") else None

    def get_available_models(self) -> list[str]:
        """Return the assigned model ID or an empty list if no model is bound."""
        _require(self._models is not None, "llm.get_available_models unavailable")
        return list(self._models)

    def generate(self, prompt: str | list[dict[str, str]], model: str = "",
                 temperature: float | None = None, max_tokens: int | None = None) -> dict:
        """Generate one text result. The host enforces authorization and token limits."""
        _require(self._call is not None, "llm.generate unavailable or already used")
        _require(type(model) is str and (not model or self._models is None or model in self._models),
                 "unknown model")
        _require(temperature is None or (type(temperature) in (float, int) and 0 <= temperature <= 2),
                 "temperature must be between 0 and 2")
        _require(max_tokens is None or (type(max_tokens) is int and 0 < max_tokens < 2**32),
                 "max_tokens must be a positive 32-bit integer")
        if type(prompt) is str:
            _require(bool(_text(prompt, 16384, "prompt").strip()), "empty prompt")
        else:
            _require(type(prompt) is list and 1 <= len(prompt) <= 32, "expected 1–32 messages")
            size = 0
            for i, msg in enumerate(prompt):
                _require(type(msg) is dict and msg.keys() == {"role", "content"}
                         and (msg["role"] in ("user", "assistant") or (i == 0 and msg["role"] == "system"))
                         and bool(_text(msg["content"], 16384, "content").strip()), "invalid message")
                size += len(msg["content"].encode())
            _require(size <= 16384 and prompt[-1]["role"] == "user", "invalid message sequence")
        call, self._call = self._call, None
        result = call("llm.generate", dict(prompt=prompt, model=model, temperature=temperature,
                                           max_tokens=max_tokens))
        _require(type(result) is dict and result.keys() == {"success", "model", "model_name",
                                                            "response", "reasoning"}
                 and result["success"] is True and result["reasoning"] == ""
                 and type(result["model"]) is str and result["model"].strip()
                 and result["model"] == result["model_name"]
                 and (not model or result["model"] == model)
                 and (self._models is None or result["model"] in self._models)
                 and _text(result["response"], 16384, "response").strip(), "invalid model result")
        return result


class Storage(MutableMapping[str, str]):
    """Scoped snapshot. Only writable calls propose a complete replacement."""

    def __init__(self, values: Mapping[str, str], *, read_only: bool = False):
        _require(isinstance(values, Mapping) and len(values) <= 32, "storage allows 32 keys")
        self._read_only = read_only
        self._data = {_key(k): _text(v, 1024, "storage value") for k, v in values.items()}
        self._check(self._data)

    @staticmethod
    def _check(values: dict) -> None:
        _require(len(values) <= 32 and len(_encode(values)) <= 16 * 1024,
                 "storage exceeds 32 keys or 16 KiB")

    def __getitem__(self, key: str) -> str:
        return self._data[_key(key)]

    def __setitem__(self, key: str, value: str) -> None:
        _require(not self._read_only, "storage is read-only")
        updated = {**self._data, _key(key): _text(value, 1024, "storage value")}
        self._check(updated)
        self._data = updated

    def __delitem__(self, key: str) -> None:
        _require(not self._read_only, "storage is read-only")
        del self._data[_key(key)]

    def __iter__(self) -> Iterator[str]:
        return iter(self._data)

    def __len__(self) -> int:
        return len(self._data)


@dataclass(frozen=True, slots=True)
class Config(Mapping[str, _Setting]):
    """Read-only settings. Typed accessors reject implicit conversions."""

    _values: Mapping[str, _Setting]

    def __getitem__(self, key: str) -> _Setting:
        return self._values[key]

    def __iter__(self) -> Iterator[str]:
        return iter(self._values)

    def __len__(self) -> int:
        return len(self._values)

    def text(self, key: str) -> str:
        return _setting(self[key], "text")

    def integer(self, key: str) -> int:
        return _setting(self[key], "integer")

    def boolean(self, key: str) -> bool:
        return _setting(self[key], "boolean")

    def number(self, key: str) -> float:
        return _setting(self[key], "number")

    def strings(self, key: str) -> tuple[str, ...]:
        value = self[key]
        _require(type(value) is tuple, "setting type must match its declaration")
        return value


@dataclass(frozen=True, slots=True)
class Event:
    """Metadata for a message or receipt. Only receipts have a status."""

    id: str
    message_id: str
    platform: str
    audience: str
    status: str | None


@dataclass(frozen=True, slots=True)
class Candidate:
    """One authorized catalog entry or proposed observation, without ledger identifiers."""

    kind: str
    basis: str
    label: str
    detail: str


@dataclass(frozen=True, slots=True)
class Context:
    """One immutable observation, validated settings and scoped proposal channels."""

    request_id: str
    kind: str
    name: str
    text: str
    config: Config
    storage: Storage
    log: Callable[[str], None]
    roles: tuple[str, ...] = ()
    group_id: str | None = None
    event: Event | None = None
    _arguments: Mapping[str, _Argument] | None = None
    candidates: tuple[Candidate, ...] = ()
    _llm: LLM | None = None
    _message: Messages | None = None

    @property
    def message(self) -> Messages:
        """A command's authorized chat history service."""
        if self._message is None:
            raise AttributeError("only authorized commands receive message history")
        return self._message

    @property
    def llm(self) -> LLM:
        """Model operations declared by this command's manifest."""
        if self._llm is None:
            raise AttributeError("only authorized commands receive model services")
        return self._llm

    @property
    def arguments(self) -> Mapping[str, _Argument]:
        """Read-only arguments supplied exclusively to planner tools."""
        if self._arguments is None:
            raise AttributeError("only planner tools receive arguments")
        return self._arguments


@dataclass(frozen=True, slots=True)
class HookResult:
    """Propose a plan hint, a reply edit, a block, or positions to omit.

    Returning None keeps the original text at after_reply and before_send.
    Use increasing zero-based positions in ctx.roles for filter_history
    or in ctx.candidates for filter_recall and filter_learning.
    """

    text: str | None = None
    blocked: bool = False
    omit: tuple[int, ...] = ()

    @classmethod
    def block(cls) -> HookResult:
        """Stop the outgoing reply at after_reply or before_send."""
        return cls(blocked=True)


def _event_kind(on: str | None) -> str:
    _require(on is None or on in _EVENTS, "unknown event subscription")
    return "event" if on is None else on


def _event_input(request: Mapping) -> Event:
    event = request["event"]
    _require(isinstance(event, Mapping)
             and event.keys() == {"id", "message_id", "platform", "audience", "status"},
             "unexpected event fields")
    _require(not request["storage"], "subscriptions cannot access storage")
    for key in ("id", "message_id"):
        _require(type(event[key]) is str and re.fullmatch(r"[a-f0-9]{64}", event[key]),
                 f"event {key} must contain 64 lowercase hex digits")
    _require(bool(_text(event["platform"], 128, "platform").strip()), "platform is required")
    _require(event["audience"] in _AUDIENCES, "invalid event audience")
    if request["kind"] == "message_observed":
        _require(event["status"] is None, "message_observed requires a null status")
    else:
        _require(event["status"] in _STATUSES, "delivery_recorded requires a delivery status")
        _require(request["text"] == "", "delivery_recorded requires empty text")
    return Event(**event)


def _input_text(kind: str, value: object) -> str:
    return _text(value, 16384 if kind in _HOOKS or kind == "message_observed" else 4096, "input")


def _tool_input(request: Mapping, parameters: list[dict] | None = None) -> Mapping[str, _Argument]:
    """Check the wire format, plus the manifest when simulating the host."""
    _require(request["text"] == "", "planner tools require empty text")
    values = request["arguments"]
    _require(type(values) is dict and len(values) <= _MAX_PARAMETERS,
             f"expected an object with at most {_MAX_PARAMETERS} arguments")
    kinds = {}
    for name, value in values.items():
        kind = _ARGUMENT_KINDS.get(type(value))
        _require(kind is not None, "tool arguments must be text, integer, boolean or number")
        kinds[_key(name)] = kind
        if kind == "text":
            _text(value, 1024, "text argument")
        elif kind == "integer":
            _require(-(2**63) <= value < 2**63, "integer argument must fit signed 64 bits")
        elif kind == "number":
            _require(math.isfinite(value), "number argument must be finite")
    _require(len(_encode(values)) <= 4096, "tool arguments exceed 4096 bytes")
    if parameters is not None:
        for param in parameters:
            name, expected = param["name"], param["kind"]
            actual = kinds.pop(name, None)
            if actual is None:
                _require(not param["required"], f"missing required argument {name}")
            else:
                _require(actual == expected or (actual == "integer" and expected == "number"),
                         f"argument {name} must be {expected}")
        _require(not kinds, "unknown tool argument")
    return MappingProxyType(values.copy())


def _filter_input(request: Mapping) -> tuple[Candidate, ...]:
    hook = request["hook"]
    _require(not request["storage"] and request["text"] == "", "candidate filters take only candidates")
    _require(isinstance(hook, Mapping) and hook.keys() == {"candidates"}, "unexpected filter fields")
    candidates = hook["candidates"]
    learning = request["kind"] == "filter_learning"
    _require(type(candidates) is list and len(candidates) <= (4 if learning else 9),
             "too many candidates or invalid list")
    result = []
    for c in candidates:
        _require(type(c) is dict and c.keys() == {"kind", "basis", "label", "detail"},
                 "expected a candidate with kind, basis, label and detail")
        _require(c["kind"] in ("expression", "jargon", "sticker", "person", "memory")
                 and c["basis"] in ("observation", "self_report", "third_party_claim",
                                    "inference", "research_edit", "inherited", "continued"),
                 "unknown candidate kind or basis")
        _require(not learning or (c["basis"] == "inference" and c["kind"] != "sticker"),
                 "expected a model learning proposal")
        for key, limit in (("label", 128), ("detail", 512)):
            _require(type(c[key]) is str and bool(c[key].strip()) and len(c[key]) <= limit,
                     f"candidate {key} must contain 1–{limit} characters")
        result.append(Candidate(**c))
    return tuple(result)


def _hook_input(request: Mapping) -> tuple[tuple[str, ...], str | None]:
    kind, hook = request["kind"], request["hook"]
    _require(isinstance(hook, Mapping) and hook.keys() in ({"roles", "group_id"}, {"group_id"}),
             "unexpected hook fields")
    _require(not request["storage"], "hooks cannot access storage")
    roles = hook.get("roles", [])
    _require(type(roles) is list and len(roles) <= 64
             and all(role in ("user", "assistant") for role in roles), "invalid history roles")
    if kind == "filter_history":
        _require("roles" in hook and request["text"] == "", "history requires roles and no text")
    else:
        _require(not roles, "only filter_history accepts roles")
    group_id = hook["group_id"]
    if group_id is not None:
        _require(kind == "before_send", "only before_send accepts a group ID")
        _text(group_id, 1024, "group ID")
    return tuple(roles), group_id


def _check_hook_output(kind: str, original: str, roles: tuple[str, ...], result: Mapping,
                       candidate_count: int = 0) -> None:
    _require(not result["storage"], "hooks cannot write storage")
    if kind == "filter_history" or kind in _FILTERS:
        _require(result["text"] == "", "filters cannot return text")
    if kind in _FILTERS:
        _require(not result["logs"], "candidate filters cannot log")
    if "blocked" in result:
        _require(kind in _POST_HOOKS and type(result["blocked"]) is bool,
                 "only after_reply and before_send accept a boolean blocked flag")
        _require(not result["blocked"] or result["text"] == "", "blocked replies must have no text")
    if kind in _POST_HOOKS and original and not result.get("blocked"):
        _require(bool(result["text"].strip()), "use HookResult.block() to hold a reply")
    if "omit" in result:
        omit = result["omit"]
        size = candidate_count if kind in _FILTERS else len(roles)
        _require((kind in _FILTERS or kind == "filter_history")
                 and type(omit) is list and len(omit) <= size
                 and all(type(i) is int and 0 <= i < size
                         and (kind in _FILTERS or roles[i] == "assistant") for i in omit)
                 and omit == sorted(set(omit)), "omit must list increasing eligible positions")


@dataclass(frozen=True)
class Image:
    """Return one encoded image from a command, with an optional caption."""

    data: bytes
    caption: str = ""
    kind: str = "image"

    def frame(self) -> dict:
        _require(self.kind in ("image", "emoji"), "expected image or emoji")
        _require(type(self.data) is bytes and 0 < len(self.data) <= _IMAGE_LIMIT,
                 "image must contain at most 2 MiB of bytes")
        _require(self.data.startswith((b"\x89PNG\r\n\x1a\n", b"\xff\xd8\xff", b"GIF87a", b"GIF89a"))
                 or (self.data.startswith(b"RIFF") and self.data[8:12] == b"WEBP"),
                 "expected PNG, JPEG, GIF or WebP")
        _text(self.caption, 4096, "image caption")
        return {"kind": self.kind, "data": base64.b64encode(self.data).decode("ascii")}


Handler = Callable[[Context], Image | HookResult | str | None]


class Plugin:
    """Register synchronous handlers and return proposals to the native host."""

    def __init__(self) -> None:
        self._handlers: dict[tuple[str, str], Handler] = {}

    def _register(self, kind: str, name: str) -> Callable[[Handler], Handler]:
        key = (kind, _key(name))

        def register(handler: Handler) -> Handler:
            _require(callable(handler) and key not in self._handlers, "invalid or duplicate handler")
            self._handlers[key] = handler
            return handler

        return register

    def command(self, name: str) -> Callable[[Handler], Handler]:
        """Register a chat command without the leading slash."""
        return self._register("command", name)

    def tool(self, name: str) -> Callable[[Handler], Handler]:
        """Register a tool returning text.

        Declare parameters and planner_tool in the manifest for read-only
        planner calls via ctx.arguments. Manual tools receive ctx.text.
        """
        return self._register("tool", name)

    def event(self, name: str, *, on: str | None = None) -> Callable[[Handler], Handler]:
        """Subscribe to message_observed or delivery_recorded. Omit on for simulation only.

        Subscriptions receive read-only metadata in ctx.event and must return None.
        Only message_observed receives the original message in ctx.text.
        """
        return self._register(_event_kind(on), name)

    def hook(self, kind: str, name: str, *, order: int = 0) -> Callable[[Handler], Handler]:
        """Register a hook. The host schedules lower manifest orders first."""
        _require(kind in _HOOKS, "unknown hook")
        _order(order)
        return self._register(kind, name)

    def invoke(self, request: Mapping, *, host_call: _HostCall | None = None) -> dict:
        """Simulate a single host call. The input mapping is never mutated."""
        _require(isinstance(request, Mapping), "expected an invocation object")
        is_hook = request.get("kind") in _HOOKS
        is_event = request.get("kind") in _EVENTS
        is_planner = request.get("kind") == "tool" and "arguments" in request
        extra = {"hook"} if is_hook else {"event"} if is_event else set()
        if is_planner:
            extra.add("arguments")
        llm = messages = None
        if "services" in request:
            _require(request.get("kind") == "command", "only commands can use host services")
            extra.add("services")
            services = request["services"]
            llm = LLM(services, host_call)
            if services.get("recent"):
                messages = Messages(host_call, services.get("readable", False))
                if not services.get("generate") and "models" not in services:
                    llm = None
        _require(request.keys() == _FIELDS | extra, "unexpected invocation fields")
        _require(type(request["protocol"]) is int and request["protocol"] == 1
                 and request["action"] == "invoke", "unsupported protocol or action")
        request_id = _text(request["request_id"], 512, "request ID")
        _require(bool(request_id.strip()), "request ID is required")
        kind, name = request["kind"], _key(request["name"])
        _require(kind in _KINDS and (kind, name) in self._handlers, "unknown component")
        config = request["config"]
        _require(isinstance(config, Mapping) and len(config) <= 16, "invalid configuration")
        settings = Config(MappingProxyType({_key(k): _setting(v) for k, v in config.items()}))
        _require(len(_encode(dict(settings))) <= _CONFIG_LIMIT, "configuration exceeds 128 KiB")
        storage = Storage(request["storage"], read_only=is_hook or is_event or is_planner)
        candidates = _filter_input(request) if kind in _FILTERS else ()
        roles, group_id = _hook_input(request) if is_hook and kind not in _FILTERS else ((), None)
        event = _event_input(request) if is_event else None
        arguments = _tool_input(request) if is_planner else None
        text = _input_text(kind, request["text"])
        logs: list[str] = []

        def log(message: str) -> None:
            _require(not is_planner and kind not in _FILTERS, "read-only tools and filters cannot log")
            _require(len(logs) < 8, "at most eight log entries are allowed")
            logs.append(_text(message, 512, "log entry"))

        ctx = Context(request_id, kind, name, text, settings, storage, log,
                      roles, group_id, event, _arguments=arguments, candidates=candidates, _llm=llm, _message=messages)
        result = self._handlers[kind, name](ctx)
        if is_event:
            _require(result is None and not storage, "subscriptions must return None and leave storage empty")
        response = {
            "protocol": 1,
            "request_id": request_id,
            "text": "",
            "storage": {} if is_planner else dict(storage),
            "logs": logs,
        }
        if isinstance(result, Image):
            _require(kind == "command", "only commands can propose an image")
            response["image"] = result.frame()
            result = result.caption
        if is_hook:
            proposal = result if isinstance(result, HookResult) else HookResult(text=result)
            _require(type(proposal.blocked) is bool and type(proposal.omit) in (tuple, list),
                     "invalid hook result")
            result = proposal.text
            if proposal.blocked:
                response["blocked"] = True
            elif result is None and kind in _POST_HOOKS:
                result = text
            if proposal.omit:
                response["omit"] = list(proposal.omit)
        response["text"] = "" if result is None else _text(result, 16384 if kind in _POST_HOOKS else 4096, "text candidate")
        if is_hook:
            _check_hook_output(kind, text, roles, response, len(candidates))
        extra_bytes = len(response.get("image", {}).get("data", ""))
        _require(len(_encode(response)) + 1 <= _OUTPUT_LIMIT + extra_bytes, "response exceeds 64 KiB before media")
        return response

    def serve(self, pipe: BinaryIO | None = None, *, host_call: _HostCall | None = None) -> None:
        """Read one invocation, exchange authorized service frames and return one outcome."""
        try:
            target = pipe if pipe is not None else sys.__stdout__.buffer
            line = sys.stdin.buffer.readline(_INPUT_LIMIT + 1)
            _require(len(line) <= _INPUT_LIMIT and line.endswith(b"\n"), "invalid input frame")
            with open(os.devnull, "w", encoding="utf-8") as sink, contextlib.redirect_stdout(sink):
                request = _decode(line)
                result = self.invoke(request, host_call=host_call or _exchange(target, request["request_id"]))
            target.write(_encode(result) + b"\n")
            target.flush()
        except BaseException:
            # Exceptions may contain observed text or private values.
            print("Aionema plugin invocation failed.", file=sys.stderr)
            raise SystemExit(1) from None
