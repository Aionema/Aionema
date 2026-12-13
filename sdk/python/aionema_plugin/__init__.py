"""Aionema's single-file Python plugin API and one-invocation JSON protocol."""

from __future__ import annotations

import contextlib
from dataclasses import dataclass
import json
import os
import re
import sys
from types import MappingProxyType
from typing import BinaryIO, Callable, Iterator, Mapping, MutableMapping

__all__ = ["Config", "Context", "Plugin", "PluginError", "Storage"]
__version__ = "1.0.0"

_KINDS = ("command", "tool", "event")
_KEY = re.compile(r"[a-z][a-z0-9_]{0,47}")
_OUTPUT_LIMIT = 64 * 1024
_INPUT_LIMIT = 256 * 1024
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


def _setting(value: object, kind: str | None = None) -> str | int | bool:
    actual = {str: "text", int: "integer", bool: "boolean"}.get(type(value))
    _require(actual is not None and (kind is None or actual == kind),
             "setting type must match its declaration")
    if actual == "text":
        _text(value, 1024, "text setting")
    if actual == "integer":
        _require(-(2**31) <= value < 2**31, "integer setting must fit signed 32 bits")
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

    def __init__(self, values: Mapping[str, str]):
        _require(isinstance(values, Mapping) and len(values) <= 32, "storage allows 32 keys")
        self._data = {_key(k): _text(v, 1024, "storage value") for k, v in values.items()}
        self._check(self._data)

    @staticmethod
    def _check(values: dict) -> None:
        _require(len(values) <= 32 and len(_encode(values)) <= 16 * 1024,
                 "storage exceeds 32 keys or 16 KiB")

    def __getitem__(self, key: str) -> str:
        return self._data[_key(key)]

    def __setitem__(self, key: str, value: str) -> None:
        updated = {**self._data, _key(key): _text(value, 1024, "storage value")}
        self._check(updated)
        self._data = updated

    def __delitem__(self, key: str) -> None:
        del self._data[_key(key)]

    def __iter__(self) -> Iterator[str]:
        return iter(self._data)

    def __len__(self) -> int:
        return len(self._data)


@dataclass(frozen=True, slots=True)
class Config(Mapping[str, str | int | bool]):
    """Read-only settings. Typed accessors reject implicit conversions."""

    _values: Mapping[str, str | int | bool]

    def __getitem__(self, key: str) -> str | int | bool:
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


Handler = Callable[[Context], str | None]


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

    def invoke(self, request: Mapping) -> dict:
        """Simulate a single host call. The input mapping is never mutated."""
        _require(isinstance(request, Mapping) and request.keys() == _FIELDS,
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
        storage = Storage(request["storage"])
        logs: list[str] = []

        def log(message: str) -> None:
            _require(len(logs) < 8, "at most eight log entries are allowed")
            logs.append(_text(message, 512, "log entry"))

        ctx = Context(request_id, kind, name, _text(request["text"], 4096, "input"),
                      settings, storage, log)
        result = self._handlers[kind, name](ctx)
        response = {
            "protocol": 1,
            "request_id": request_id,
            "text": "" if result is None else _text(result, 4096, "text candidate"),
            "storage": dict(storage),
            "logs": logs,
        }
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
