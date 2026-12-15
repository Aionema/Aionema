//! MaiBot 1.3.19 / 1.4.9 RPC. A four-byte big-endian size precedes one
//! MessagePack Envelope.model_dump(). Only the JSON subset crosses this bridge.
//! The caller owns session, method, correlation, deadline and permission checks.
use serde_json::{Map, Number, Value};
use std::io::{self, Read};

const MAX_BODY: usize = 16 * 1024 * 1024; // Common ceiling of the two transports.
const MAX_DEPTH: usize = 32;
const MAX_VALUES: usize = 65_536; // Counts values, including containers, excluding keys.

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid or oversized MaiBot RPC frame",
    )
}

fn validate(message: &Value) -> io::Result<()> {
    let m = message.as_object().ok_or_else(invalid)?;
    let kind = m.get("message_type").and_then(Value::as_str);
    if m.len() == 9
        && m.get("protocol_version").and_then(Value::as_str) == Some("1.0.0")
        && matches!(kind, Some("request" | "response" | "broadcast"))
        && ["request_id", "timestamp_ms", "timeout_ms"]
            .iter()
            .all(|&key| m.get(key).and_then(Value::as_i64).is_some_and(|n| n >= 0))
        && m.get("method").is_some_and(Value::is_string)
        && m.get("plugin_id").is_some_and(Value::is_string)
        && m.get("payload").is_some_and(Value::is_object)
        && m.get("error")
            .is_some_and(|v| v.is_null() || (kind == Some("response") && v.is_object()))
    {
        Ok(())
    } else {
        Err(invalid())
    }
}

/// Encode one complete frame. The limit excludes the four-byte prefix.
pub(super) fn encode_frame(message: &Value, limit: usize) -> io::Result<Vec<u8>> {
    validate(message)?;
    let mut encoder = Encoder {
        out: vec![0; 4],
        limit: 4 + limit.min(MAX_BODY),
        remaining: MAX_VALUES,
    };
    encoder.value(message, 0)?;
    let len = (encoder.out.len() - 4) as u32;
    encoder.out[..4].copy_from_slice(&len.to_be_bytes());
    Ok(encoder.out)
}

struct Encoder {
    out: Vec<u8>,
    limit: usize,
    remaining: usize,
}

impl Encoder {
    fn append(&mut self, data: &[u8]) -> io::Result<()> {
        if data.len() > self.limit - self.out.len() {
            return Err(invalid());
        }
        self.out.extend_from_slice(data);
        Ok(())
    }

    fn tagged(&mut self, tag: u8, data: &[u8]) -> io::Result<()> {
        self.append(&[tag])?;
        self.append(data)
    }

    fn number(&mut self, n: &Number) -> io::Result<()> {
        if let Some(v) = n.as_u64() {
            match v {
                0..=127 => self.append(&[v as u8]),
                128..=255 => self.append(&[0xcc, v as u8]),
                256..=65535 => self.tagged(0xcd, &(v as u16).to_be_bytes()),
                65536..=0xffff_ffff => self.tagged(0xce, &(v as u32).to_be_bytes()),
                _ => self.tagged(0xcf, &v.to_be_bytes()),
            }
        } else if let Some(v) = n.as_i64() {
            match v {
                -32..=-1 => self.append(&[v as u8]),
                -128..=-33 => self.append(&[0xd0, v as u8]),
                -32768..=-129 => self.tagged(0xd1, &(v as i16).to_be_bytes()),
                -2147483648..=-32769 => self.tagged(0xd2, &(v as i32).to_be_bytes()),
                _ => self.tagged(0xd3, &v.to_be_bytes()),
            }
        } else {
            let v = n.as_f64().filter(|v| v.is_finite()).ok_or_else(invalid)?;
            self.tagged(0xcb, &v.to_be_bytes())
        }
    }

    // The string, array and map families each have a fix header and 16/32-bit lengths.
    fn length(&mut self, fix: u8, wide: u8, n: usize) -> io::Result<()> {
        match n {
            0..=15 => self.append(&[fix | n as u8]),
            16..=31 if fix == 0xa0 => self.append(&[fix | n as u8]),
            32..=255 if fix == 0xa0 => self.append(&[0xd9, n as u8]),
            16..=65535 => self.tagged(wide, &(n as u16).to_be_bytes()),
            65536..=MAX_BODY => self.tagged(wide + 1, &(n as u32).to_be_bytes()),
            _ => Err(invalid()),
        }
    }

    fn string(&mut self, text: &str) -> io::Result<()> {
        self.length(0xa0, 0xda, text.len())?;
        self.append(text.as_bytes())
    }

    fn value(&mut self, v: &Value, depth: usize) -> io::Result<()> {
        if depth > MAX_DEPTH || self.remaining == 0 {
            return Err(invalid());
        }
        self.remaining -= 1;
        match v {
            Value::Null => self.append(&[0xc0]),
            Value::Bool(b) => self.append(&[if *b { 0xc3 } else { 0xc2 }]),
            Value::Number(n) => self.number(n),
            Value::String(s) => self.string(s),
            Value::Array(values) => {
                self.length(0x90, 0xdc, values.len())?;
                for value in values {
                    self.value(value, depth + 1)?;
                }
                Ok(())
            }
            Value::Object(map) => {
                self.length(0x80, 0xde, map.len())?;
                for (key, value) in map {
                    self.string(key)?;
                    self.value(value, depth + 1)?;
                }
                Ok(())
            }
        }
    }
}

fn body_len(header: [u8; 4], limit: usize) -> io::Result<usize> {
    let len = u32::from_be_bytes(header) as usize;
    if len == 0 || len > limit.min(MAX_BODY) {
        return Err(invalid());
    }
    Ok(len)
}

/// Read exactly one frame. Check for clean EOF separately when a stream ends.
pub(super) fn read_frame(input: &mut impl Read, limit: usize) -> io::Result<Value> {
    let mut header = [0; 4];
    input.read_exact(&mut header)?;
    let len = body_len(header, limit)?;
    let mut frame = vec![0; 4 + len];
    frame[..4].copy_from_slice(&header);
    input.read_exact(&mut frame[4..])?;
    decode_frame(&frame, limit)
}

/// Decode one frame, rejecting extra bytes both inside and after it.
pub(super) fn decode_frame(frame: &[u8], limit: usize) -> io::Result<Value> {
    let (header, bytes) = frame.split_first_chunk::<4>().ok_or_else(invalid)?;
    if body_len(*header, limit)? != bytes.len() {
        return Err(invalid());
    }
    let mut decoder = Decoder {
        bytes,
        remaining: MAX_VALUES,
    };
    let value = decoder.value(0)?;
    if !decoder.bytes.is_empty() {
        return Err(invalid());
    }
    validate(&value)?;
    Ok(value)
}

struct Decoder<'a> {
    bytes: &'a [u8],
    remaining: usize,
}

impl Decoder<'_> {
    fn read<const N: usize>(&mut self) -> io::Result<[u8; N]> {
        let (head, rest) = self.bytes.split_first_chunk().ok_or_else(invalid)?;
        self.bytes = rest;
        Ok(*head)
    }

    fn length(&mut self, tag: u8) -> io::Result<usize> {
        Ok(match tag {
            0x80..=0x9f => (tag & 15) as usize,
            0xa0..=0xbf => (tag & 31) as usize,
            0xd9 => self.read::<1>()?[0] as usize,
            0xda | 0xdc | 0xde => u16::from_be_bytes(self.read()?) as usize,
            0xdb | 0xdd | 0xdf => u32::from_be_bytes(self.read()?) as usize,
            _ => return Err(invalid()),
        })
    }

    fn string(&mut self, tag: u8) -> io::Result<String> {
        if !matches!(tag, 0xa0..=0xbf | 0xd9..=0xdb) {
            return Err(invalid());
        }
        let len = self.length(tag)?;
        let (text, rest) = self.bytes.split_at_checked(len).ok_or_else(invalid)?;
        self.bytes = rest;
        Ok(std::str::from_utf8(text).map_err(|_| invalid())?.to_owned())
    }

    fn value(&mut self, depth: usize) -> io::Result<Value> {
        if depth > MAX_DEPTH || self.remaining == 0 {
            return Err(invalid());
        }
        self.remaining -= 1;
        let [tag] = self.read()?;
        Ok(match tag {
            0x00..=0x7f => tag.into(),
            0xe0..=0xff => (tag as i8).into(),
            0xc0 => Value::Null,
            0xc2 | 0xc3 => (tag == 0xc3).into(),
            0xcc => u8::from_be_bytes(self.read()?).into(),
            0xcd => u16::from_be_bytes(self.read()?).into(),
            0xce => u32::from_be_bytes(self.read()?).into(),
            0xcf => u64::from_be_bytes(self.read()?).into(),
            0xd0 => i8::from_be_bytes(self.read()?).into(),
            0xd1 => i16::from_be_bytes(self.read()?).into(),
            0xd2 => i32::from_be_bytes(self.read()?).into(),
            0xd3 => i64::from_be_bytes(self.read()?).into(),
            0xca | 0xcb => {
                let v = if tag == 0xca {
                    f32::from_be_bytes(self.read()?) as f64
                } else {
                    f64::from_be_bytes(self.read()?)
                };
                Value::Number(Number::from_f64(v).ok_or_else(invalid)?)
            }
            0xa0..=0xbf | 0xd9..=0xdb => self.string(tag)?.into(),
            0x90..=0x9f | 0xdc | 0xdd => {
                let len = self.length(tag)?;
                if len > self.remaining || len > self.bytes.len() {
                    return Err(invalid());
                }
                let mut values = Vec::new();
                for _ in 0..len {
                    values.push(self.value(depth + 1)?);
                }
                Value::Array(values)
            }
            0x80..=0x8f | 0xde | 0xdf => {
                let len = self.length(tag)?;
                if len > self.remaining || len > self.bytes.len() / 2 {
                    return Err(invalid());
                }
                let mut map = Map::new();
                for _ in 0..len {
                    let [key_tag] = self.read()?;
                    let key = self.string(key_tag)?;
                    if map.contains_key(&key) {
                        return Err(invalid());
                    }
                    map.insert(key, self.value(depth + 1)?);
                }
                Value::Object(map)
            }
            _ => return Err(invalid()), // binary, extensions and reserved markers
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // Same synthetic vector as the Python test, with sorted keys.
    const HELLO: &[u8] = b"\x00\x00\x00\xb2\x89\xa5error\xc0\xacmessage_type\xa7request\
        \xa6method\xacrunner.hello\xa7payload\x83\xa9runner_id\xa1r\xabsdk_version\xa51.0.0\
        \xadsession_token\xa1t\xa9plugin_id\xa0\xb0protocol_version\xa51.0.0\
        \xaarequest_id\x01\xaatimeout_ms\xcd\x75\x30\xactimestamp_ms\x00";

    fn hello() -> Value {
        json!({
            "error": null, "message_type": "request", "method": "runner.hello",
            "payload": {"runner_id": "r", "sdk_version": "1.0.0", "session_token": "t"},
            "plugin_id": "", "protocol_version": "1.0.0", "request_id": 1,
            "timeout_ms": 30000, "timestamp_ms": 0
        })
    }

    #[test]
    fn exact_hello_and_consecutive_frames() {
        let n = HELLO.len() - 4;
        assert_eq!(encode_frame(&hello(), n).unwrap(), HELLO);
        assert!(encode_frame(&hello(), n - 1).is_err());
        assert!(decode_frame(HELLO, n - 1).is_err());
        let pair = [HELLO, HELLO].concat();
        assert!(decode_frame(&pair, n).is_err());
        let mut input = pair.as_slice();
        assert_eq!(read_frame(&mut input, n).unwrap(), hello());
        assert_eq!(read_frame(&mut input, n).unwrap(), hello());
        assert!(input.is_empty());
    }

    #[test]
    fn json_values_and_width_boundaries() {
        let mut msg = hello();
        msg["message_type"] = json!("response");
        msg["payload"] = json!({
            "numbers": [i64::MIN, i32::MIN, -32769, -32768, -129, -128, -33, -32, 127,
                128, 255, 256, 65535, 65536, u32::MAX, u64::MAX, 1.5, -0.0],
            "text": ["恒宇🌠", "s".repeat(31), "s".repeat(32), "s".repeat(255),
                "s".repeat(256), "s".repeat(65535), "s".repeat(65536)],
            "values": [true, false, null, [], {}]
        });
        let frame = encode_frame(&msg, MAX_BODY).unwrap();
        assert_eq!(decode_frame(&frame, MAX_BODY).unwrap(), msg);
        let mut decoder = Decoder {
            bytes: b"\xca\x3f\xc0\x00\x00",
            remaining: 1,
        };
        assert_eq!(decoder.value(0).unwrap(), json!(1.5));
    }

    #[test]
    fn rejects_invalid_lengths_before_reading_the_body() {
        for header in [0u32, MAX_BODY as u32 + 1, u32::MAX] {
            let frame = [header.to_be_bytes().as_slice(), b"x"].concat();
            let mut input = frame.as_slice();
            assert!(read_frame(&mut input, usize::MAX).is_err());
            assert_eq!(input, b"x");
        }
        for n in 0..HELLO.len() {
            assert!(read_frame(&mut &HELLO[..n], MAX_BODY).is_err());
        }
        let mut trailing = HELLO.to_vec();
        trailing.push(0xc0);
        trailing[3] += 1;
        assert!(decode_frame(&trailing, MAX_BODY).is_err());
    }

    #[test]
    fn rejects_ambiguous_and_unsupported_values() {
        let malformed: &[&[u8]] = &[
            b"\x82\xa1x\x01\xd9\x01x\x02", // Duplicate key with a different wire width.
            b"\x81\x01\xc0",
            b"\xa1\xff",
            b"\xc1",
            b"\xc4\x01x",
            b"\xd4\x2ax",
            b"\xca\x7f\x80\x00\x00",
            b"\xcb\x7f\xf8\x00\x00\x00\x00\x00\x00",
            b"\xdb\xff\xff\xff\xff",
            b"\xdd\xff\xff\xff\xff",
            b"\xdf\xff\xff\xff\xff",
        ];
        for bytes in malformed {
            let mut decoder = Decoder {
                bytes,
                remaining: MAX_VALUES,
            };
            assert!(decoder.value(0).is_err(), "{bytes:?}");
        }
        for (key, bad) in [
            ("extra", json!(null)),
            ("protocol_version", json!("1.1.0")),
            ("message_type", json!("reply")),
            ("request_id", json!(true)),
            ("timestamp_ms", json!(-1)),
            ("timeout_ms", json!(2.0)),
            ("payload", json!([])),
            ("error", json!({})),
        ] {
            let mut msg = hello();
            msg[key] = bad;
            assert!(encode_frame(&msg, MAX_BODY).is_err());
        }
    }

    #[test]
    fn limits_decoded_work_even_for_compact_frames() {
        let mut msg = hello();
        let mut deep = Value::Null;
        for _ in 0..MAX_DEPTH {
            deep = Value::Array(vec![deep]);
        }
        msg["payload"]["deep"] = deep;
        assert!(encode_frame(&msg, MAX_BODY).is_err());
        let mut deep = vec![0x91; MAX_DEPTH + 1];
        deep.push(0xc0);
        let mut wide = vec![0xdd, 0, 1, 0, 0];
        wide.extend(vec![0xc0; MAX_VALUES]);
        for bytes in [deep, wide] {
            let mut decoder = Decoder {
                bytes: &bytes,
                remaining: MAX_VALUES,
            };
            assert!(decoder.value(0).is_err());
        }
    }
}
