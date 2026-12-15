"""Synthetic MaiBot framing checks. Run with only the Python standard library."""

import io
import unittest

from aionema_msgpack import MAX_BODY, MAX_DEPTH, MAX_VALUES, decode_frame, encode_frame, read_frame

HELLO = (
    b"\x00\x00\x00\xb2\x89\xa5error\xc0\xacmessage_type\xa7request"
    b"\xa6method\xacrunner.hello\xa7payload\x83\xa9runner_id\xa1r\xabsdk_version\xa51.0.0"
    b"\xadsession_token\xa1t\xa9plugin_id\xa0\xb0protocol_version\xa51.0.0"
    b"\xaarequest_id\x01\xaatimeout_ms\xcd\x75\x30\xactimestamp_ms\x00"
)


def hello():
    return {
        "error": None, "message_type": "request", "method": "runner.hello",
        "payload": {"runner_id": "r", "sdk_version": "1.0.0", "session_token": "t"},
        "plugin_id": "", "protocol_version": "1.0.0", "request_id": 1,
        "timeout_ms": 30000, "timestamp_ms": 0,
    }


def with_value(raw):
    body = HELLO[4:].replace(b"\xa1t\xa9plugin_id", raw + b"\xa9plugin_id")
    return len(body).to_bytes(4, "big") + body


class SlowStream(io.BytesIO):
    def read(self, n=-1):
        return super().read(min(n, 2))


class FrameTests(unittest.TestCase):
    def test_exact_frame_and_short_reads(self):
        n = len(HELLO) - 4
        self.assertEqual(encode_frame(hello(), n), HELLO)
        self.assertEqual(decode_frame(HELLO, n), hello())
        self.assertRaises(ValueError, encode_frame, hello(), n - 1)
        self.assertRaises(ValueError, decode_frame, HELLO, n - 1)
        stream = SlowStream(HELLO * 2)
        for _ in range(2):
            self.assertEqual(read_frame(stream, n), hello())
        self.assertRaises(EOFError, read_frame, stream)

    def test_size_checks_and_truncation(self):
        for size in (0, MAX_BODY + 1, 2**32 - 1):
            stream = io.BytesIO(size.to_bytes(4, "big") + b"x")
            self.assertRaises(ValueError, read_frame, stream, 2**32)
            self.assertEqual(stream.tell(), 4)
        for n in range(len(HELLO)):
            self.assertRaises(EOFError, read_frame, io.BytesIO(HELLO[:n]))
            self.assertRaises(ValueError, decode_frame, HELLO[:n])
        self.assertRaises(ValueError, decode_frame, HELLO + HELLO)
        self.assertRaises(ValueError, decode_frame, b"\x00\x00\x00\xb3" + HELLO[4:] + b"\xc0")

    def test_widths_and_types(self):
        message = hello()
        message["payload"] = {
            "numbers": [-2**63, -2**31, -32769, -32768, -129, -128, -33, -32,
                        127, 128, 255, 256, 65535, 65536, 2**32 - 1, 2**64 - 1, 1.5, -0.0],
            "text": ["恒宇🌠"] + ["s" * n for n in (31, 32, 255, 256, 65535, 65536)],
            "values": [True, False, None, [], {}, {str(n): n for n in range(16)}],
        }
        self.assertEqual(decode_frame(encode_frame(message)), message)
        for raw, expected in ((b"\xca\x3f\xc0\x00\x00", 1.5),
                              (b"\xdd\x00\x00\x00\x01\x01", [1]),
                              (b"\xdf\x00\x00\x00\x01\xa1x\x01", {"x": 1})):
            self.assertEqual(decode_frame(with_value(raw))["payload"]["session_token"], expected)

    def test_rejects_bad_envelopes(self):
        for key, bad in (("extra", None), ("protocol_version", "1.1.0"), ("request_id", True),
                         ("request_id", 2**63), ("message_type", "reply"), ("timestamp_ms", -1),
                         ("timeout_ms", 2.0), ("payload", []), ("error", {})):
            self.assertRaises(ValueError, encode_frame, {**hello(), key: bad})
        self.assertRaises(ValueError, decode_frame, HELLO.replace(b"1.0.0", b"2.0.0"))
        message = hello()
        message["message_type"] = "response"
        message["error"] = {"code": "invalid", "message": "", "details": {}}
        self.assertEqual(decode_frame(encode_frame(message)), message)

    def test_rejects_unsupported_and_ambiguous_values(self):
        for raw in (
            b"\x82\xa1x\x01\xd9\x01x\x02", b"\x81\x01\xc0", b"\xa1\xff", b"\xc1",
            b"\xc4\x01x", b"\xd4\x2ax", b"\xca\x7f\x80\x00\x00",
            b"\xcb\x7f\xf8\x00\x00\x00\x00\x00\x00", b"\xdb\xff\xff\xff\xff",
            b"\xdd\xff\xff\xff\xff", b"\xdf\xff\xff\xff\xff",
            b"\x91" * (MAX_DEPTH + 1) + b"\xc0", b"\xdd\x00\x01\x00\x00" + b"\xc0" * MAX_VALUES,
        ):
            self.assertRaises(ValueError, decode_frame, with_value(raw))
        cycle = []
        cycle.append(cycle)
        for bad in (cycle, [None] * MAX_VALUES, {1: "x"}, b"x", float("nan"), float("inf"),
                    -(2**63) - 1, 2**64, "\ud800", object()):
            self.assertRaises(ValueError, encode_frame, {**hello(), "payload": {"x": bad}})


if __name__ == "__main__":
    unittest.main()
