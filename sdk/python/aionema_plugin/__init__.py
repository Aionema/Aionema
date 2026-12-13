"""Aionema's single-file Python plugin API and one-invocation JSON protocol."""

from __future__ import annotations

import contextlib
from dataclasses import dataclass
import json
import math
import os
import re
import sys
from types import MappingProxyType
from typing import BinaryIO, Callable, Iterator, Mapping, MutableMapping

__all__ = ["Config", "Context", "HookResult", "Plugin", "PluginError", "Storage"]
__version__ = "1.1.0"

_POST_HOOKS = ("after_reply", "before_send")
_HOOKS = ("filter_history", "before_plan", *_POST_HOOKS)
_KINDS = ("command", "tool", "event", *_HOOKS)
_KEY = re.compile(r"[a-z][a-z0-9_]{0,47}")
_OUTPUT_LIMIT = 64 * 1024
_INPUT_LIMIT = 256 * 1024
_CONFIG_LIMIT = 128 * 1024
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


_Setting = str | int | bool | float | tuple[str, ...]


def _setting(value: object, kind: str | None = None) -> _Setting:
    actual = {str: "text", int: "integer", bool: "boolean", float: "number",
              list: "strings"}.get(type(value))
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


class Storage(MutableMapping[str, str]):
    """Private working copy. A successful response proposes the complete replacement."""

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
        _require(not self._read_only, "hooks cannot write storage")
        updated = {**self._data, _key(key): _text(value, 1024, "storage value")}
        self._check(updated)
        self._data = updated

    def __delitem__(self, key: str) -> None:
        _require(not self._read_only, "hooks cannot write storage")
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


@dataclass(frozen=True, slots=True)
class HookResult:
    """Propose a plan hint, a reply edit, a block, or omitted assistant positions.

    Returning None keeps the original text at after_reply and before_send.
    At filter_history, use increasing, zero-based positions in the full role list.
    """

    text: str | None = None
    blocked: bool = False
    omit: tuple[int, ...] = ()

    @classmethod
    def block(cls) -> HookResult:
        """Stop the outgoing reply at after_reply or before_send."""
        return cls(blocked=True)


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


def _check_hook_output(kind: str, original: str, roles: tuple[str, ...], result: Mapping) -> None:
    _require(not result["storage"], "hooks cannot write storage")
    if kind == "filter_history":
        _require(result["text"] == "", "history filters cannot return text")
    if "blocked" in result:
        _require(kind in _POST_HOOKS and type(result["blocked"]) is bool,
                 "only after_reply and before_send accept a boolean blocked flag")
        _require(not result["blocked"] or result["text"] == "", "blocked replies must have no text")
    if kind in _POST_HOOKS and original and not result.get("blocked"):
        _require(bool(result["text"].strip()), "use HookResult.block() to hold a reply")
    if "omit" in result:
        omit = result["omit"]
        _require(kind == "filter_history" and type(omit) is list and len(omit) <= len(roles)
                 and all(type(i) is int and 0 <= i < len(roles) and roles[i] == "assistant"
                         for i in omit)
                 and omit == sorted(set(omit)), "omit must list increasing assistant positions")


Handler = Callable[[Context], HookResult | str | None]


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
        """Register a tool returning a text result for the host."""
        return self._register("tool", name)

    def event(self, name: str) -> Callable[[Handler], Handler]:
        """Register an observation handler. Return None for no text candidate."""
        return self._register("event", name)

    def hook(self, kind: str, name: str, *, order: int = 0) -> Callable[[Handler], Handler]:
        """Register a hook. The host schedules lower manifest orders first."""
        _require(kind in _HOOKS, "unknown hook")
        _order(order)
        return self._register(kind, name)

    def invoke(self, request: Mapping) -> dict:
        """Simulate a single host call. The input mapping is never mutated."""
        _require(isinstance(request, Mapping), "expected an invocation object")
        is_hook = request.get("kind") in _HOOKS
        _require(request.keys() == (_FIELDS | {"hook"} if is_hook else _FIELDS),
                 "unexpected invocation fields")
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
        storage = Storage(request["storage"], read_only=is_hook)
        roles, group_id = _hook_input(request) if is_hook else ((), None)
        text = _text(request["text"], 16384 if is_hook else 4096, "input")
        logs: list[str] = []

        def log(message: str) -> None:
            _require(len(logs) < 8, "at most eight log entries are allowed")
            logs.append(_text(message, 512, "log entry"))

        ctx = Context(request_id, kind, name, text, settings, storage, log, roles, group_id)
        result = self._handlers[kind, name](ctx)
        response = {
            "protocol": 1,
            "request_id": request_id,
            "text": "",
            "storage": dict(storage),
            "logs": logs,
        }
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
            _check_hook_output(kind, text, roles, response)
        _require(len(_encode(response)) + 1 <= _OUTPUT_LIMIT, "response exceeds 64 KiB")
        return response

    def serve(self, pipe: BinaryIO | None = None) -> None:
        """Read one UTF-8 JSON line and write one response to the host's binary pipe."""
        try:
            target = pipe if pipe is not None else sys.__stdout__.buffer
            line = sys.stdin.buffer.readline(_INPUT_LIMIT + 1)
            _require(len(line) <= _INPUT_LIMIT and line.endswith(b"\n"), "invalid input frame")
            with open(os.devnull, "w", encoding="utf-8") as sink, contextlib.redirect_stdout(sink):
                result = self.invoke(_decode(line))
            target.write(_encode(result) + b"\n")
            target.flush()
        except BaseException:
            # Exceptions may contain observed text or private values.
            print("Aionema plugin invocation failed.", file=sys.stderr)
            raise SystemExit(1) from None
