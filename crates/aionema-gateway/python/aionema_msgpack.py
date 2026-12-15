"""Bounded JSON subset of MaiBot 1.3.19 / 1.4.9 MessagePack RPC frames.

A four-byte big-endian size precedes one Envelope.model_dump() map. The
session owner checks permissions, methods, request correlation and deadlines.
"""

import math
import struct
from typing import BinaryIO

MAX_BODY = 16 * 1024 * 1024  # Common ceiling of the two transports.
MAX_DEPTH = 32
MAX_VALUES = 65_536  # Values, including containers, excluding keys.
_FIELDS = {"protocol_version", "request_id", "message_type", "method", "plugin_id",
           "timestamp_ms", "timeout_ms", "payload", "error"}


def _validate(message: dict) -> None:
    if (type(message) is not dict or message.keys() != _FIELDS
            or message["protocol_version"] != "1.0.0"
            or message["message_type"] not in ("request", "response", "broadcast")
            or any(type(message[k]) is not int or not 0 <= message[k] < 2**63
                   for k in ("request_id", "timestamp_ms", "timeout_ms"))
            or type(message["method"]) is not str or type(message["plugin_id"]) is not str
            or type(message["payload"]) is not dict
            or (message["error"] is not None
                and (message["message_type"] != "response" or type(message["error"]) is not dict))):
        raise ValueError("invalid MaiBot envelope")


def _integer(n: int) -> bytes:
    if -32 <= n <= 127:
        return bytes([n & 255])
    for offset, width in enumerate((1, 2, 4, 8)):
        if n >= 0 and n < 1 << (8 * width):
            return bytes([0xcc + offset]) + n.to_bytes(width, "big")
        if n < 0 and n >= -(1 << (8 * width - 1)):
            return bytes([0xd0 + offset]) + n.to_bytes(width, "big", signed=True)
    raise ValueError("integer outside MessagePack range")


def _length(fix: int, wide: int, n: int) -> bytes:
    if n < (32 if fix == 0xa0 else 16):
        return bytes([fix | n])
    if fix == 0xa0 and n < 256:
        return bytes([0xd9, n])
    if n < 65536:
        return struct.pack(">BH", wide, n)
    if n <= MAX_BODY:
        return struct.pack(">BI", wide + 1, n)
    raise ValueError("oversized MessagePack item")


def encode_frame(message: dict, limit: int = MAX_BODY) -> bytes:
    """Encode a complete frame. The limit excludes the four-byte prefix."""
    _validate(message)
    out = bytearray(4)
    end = 4 + min(limit, MAX_BODY)
    remaining = MAX_VALUES

    def append(data: bytes) -> None:
        if len(out) + len(data) > end:
            raise ValueError("oversized MaiBot frame")
        out.extend(data)

    def string(text: str) -> None:
        if type(text) is not str or len(text) > end - len(out):
            raise ValueError("invalid or oversized MessagePack string")
        data = text.encode("utf-8")
        append(_length(0xa0, 0xda, len(data)))
        append(data)

    def pack(value, depth: int) -> None:
        nonlocal remaining
        if depth > MAX_DEPTH or not remaining:
            raise ValueError("MessagePack nesting or value limit exceeded")
        remaining -= 1
        if value is None:
            append(b"\xc0")
        elif type(value) is bool:
            append(b"\xc3" if value else b"\xc2")
        elif type(value) is int:
            append(_integer(value))
        elif type(value) is float and math.isfinite(value):
            append(struct.pack(">Bd", 0xcb, value))
        elif type(value) is str:
            string(value)
        elif type(value) is list:
            append(_length(0x90, 0xdc, len(value)))
            for item in value:
                pack(item, depth + 1)
        elif type(value) is dict:
            append(_length(0x80, 0xde, len(value)))
            for key, item in value.items():
                string(key)
                pack(item, depth + 1)
        else:
            raise ValueError("unsupported MessagePack value")

    pack(message, 0)
    struct.pack_into(">I", out, 0, len(out) - 4)
    return bytes(out)


def _size(header: bytes, limit: int) -> int:
    n = int.from_bytes(header, "big")
    if len(header) != 4 or not 0 < n <= min(limit, MAX_BODY):
        raise ValueError("invalid MaiBot frame size")
    return n


def _decode(data: bytes) -> dict:
    offset = 0
    remaining = MAX_VALUES

    def take(n: int) -> bytes:
        nonlocal offset
        if offset + n > len(data):
            raise ValueError("truncated MessagePack data")
        offset += n
        return data[offset - n:offset]

    def length(tag: int) -> int:
        if tag <= 0x9f:
            return tag & 15
        if tag <= 0xbf:
            return tag & 31
        if tag == 0xd9:
            return take(1)[0]
        return int.from_bytes(take(4 if tag & 1 else 2), "big")

    def string(tag: int) -> str:
        if not (0xa0 <= tag <= 0xbf or 0xd9 <= tag <= 0xdb):
            raise ValueError("expected MessagePack string")
        return take(length(tag)).decode("utf-8")

    def unpack(depth: int):
        nonlocal remaining
        if depth > MAX_DEPTH or not remaining:
            raise ValueError("MessagePack nesting or value limit exceeded")
        remaining -= 1
        tag = take(1)[0]
        if tag <= 0x7f:
            return tag
        if tag >= 0xe0:
            return tag - 256
        if tag == 0xc0:
            return None
        if tag in (0xc2, 0xc3):
            return tag == 0xc3
        if 0xcc <= tag <= 0xd3:
            return int.from_bytes(take(1 << (tag & 3)), "big", signed=tag >= 0xd0)
        if tag in (0xca, 0xcb):
            value, = struct.unpack(">f", take(4)) if tag == 0xca else struct.unpack(">d", take(8))
            if not math.isfinite(value):
                raise ValueError("non-finite MessagePack number")
            return value
        if 0xa0 <= tag <= 0xbf or 0xd9 <= tag <= 0xdb:
            return string(tag)
        if 0x90 <= tag <= 0x9f or tag in (0xdc, 0xdd):
            n = length(tag)
            if n > min(remaining, len(data) - offset):
                raise ValueError("invalid MessagePack array length")
            return [unpack(depth + 1) for _ in range(n)]
        if 0x80 <= tag <= 0x8f or tag in (0xde, 0xdf):
            n = length(tag)
            if n > min(remaining, (len(data) - offset) // 2):
                raise ValueError("invalid MessagePack map length")
            result = {}
            for _ in range(n):
                key = string(take(1)[0])
                if key in result:
                    raise ValueError("duplicate MessagePack key")
                result[key] = unpack(depth + 1)
            return result
        raise ValueError("unsupported MessagePack marker")

    message = unpack(0)
    if offset != len(data):
        raise ValueError("trailing MessagePack data")
    _validate(message)
    return message


def decode_frame(frame: bytes, limit: int = MAX_BODY) -> dict:
    """Decode one frame, rejecting extra bytes both inside and after it."""
    if _size(frame[:4], limit) != len(frame) - 4:
        raise ValueError("incorrect MaiBot frame size")
    return _decode(frame[4:])


def read_frame(stream: BinaryIO, limit: int = MAX_BODY) -> dict:
    """Read exactly one frame from a blocking binary stream."""
    def exact(n: int) -> bytes:
        data = bytearray()
        while len(data) < n:
            chunk = stream.read(n - len(data))
            if not chunk:
                raise EOFError("incomplete MaiBot frame")
            data.extend(chunk)
        return bytes(data)

    return _decode(exact(_size(exact(4), limit)))
