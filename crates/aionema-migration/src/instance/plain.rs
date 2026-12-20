//! Read top-level MaiBot MessageSequence components without expanding quoted
//! messages, forwarded content, attachments, or arbitrary nested structures.
use super::{Value, json};

struct Cursor<'a>(&'a [u8]);
impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (part, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(part)
    }
    fn unsigned(&mut self, width: usize) -> Option<usize> {
        let mut bytes = [0; 4];
        bytes[4 - width..].copy_from_slice(self.take(width)?);
        Some(u32::from_be_bytes(bytes) as usize)
    }
    fn length(&mut self, first: u8, last: u8, wide: &[u8]) -> Option<usize> {
        let tag = self.take(1)?[0];
        if (first..=last).contains(&tag) {
            return Some((tag - first) as usize);
        }
        let width = match tag {
            0xd9 if wide.contains(&tag) => 1,
            0xda | 0xdc | 0xde if wide.contains(&tag) => 2,
            0xdb | 0xdd | 0xdf if wide.contains(&tag) => 4,
            _ => return None,
        };
        self.unsigned(width)
    }
    fn string(&mut self) -> Option<&'a str> {
        let n = self.length(0xa0, 0xbf, &[0xd9, 0xda, 0xdb])?;
        std::str::from_utf8(self.take(n)?).ok()
    }
    fn is_string(&self) -> bool {
        matches!(self.0.first(), Some(0xa0..=0xbf | 0xd9..=0xdb))
    }

    // Consume a complete MessagePack value. Every step consumes at least
    // one byte. Declared lengths never determine recursion or allocation.
    fn skip(&mut self) -> Option<()> {
        let mut outstanding = 1usize;
        while outstanding > 0 {
            outstanding -= 1;
            let tag = self.take(1)?[0];
            let mut children = 0;
            let bytes = match tag {
                0x00..=0x7f | 0xc0 | 0xc2 | 0xc3 | 0xe0..=0xff => 0,
                0xc1 => return None,
                0xcc | 0xd0 => 1,
                0xcd | 0xd1 => 2,
                0xca | 0xce | 0xd2 => 4,
                0xcb | 0xcf | 0xd3 => 8,
                0xa0..=0xbf => (tag - 0xa0) as usize,
                0xc4 | 0xd9 => self.unsigned(1)?,
                0xc5 | 0xda => self.unsigned(2)?,
                0xc6 | 0xdb => self.unsigned(4)?,
                0xc7..=0xc9 => self.unsigned(1 << (tag - 0xc7))?.checked_add(1)?,
                0xd4..=0xd8 => 1 + (1 << (tag - 0xd4)),
                0x80..=0x8f | 0xde | 0xdf => {
                    let pairs = if tag <= 0x8f {
                        (tag - 0x80) as usize
                    } else {
                        self.unsigned(if tag == 0xde { 2 } else { 4 })?
                    };
                    children = pairs.checked_mul(2)?;
                    0
                }
                0x90..=0x9f | 0xdc | 0xdd => {
                    children = if tag <= 0x9f {
                        (tag - 0x90) as usize
                    } else {
                        self.unsigned(if tag == 0xdc { 2 } else { 4 })?
                    };
                    0
                }
            };
            self.take(bytes)?;
            outstanding = outstanding.checked_add(children)?;
            if outstanding > self.0.len() {
                return None;
            }
        }
        Some(())
    }
}

pub(super) struct Decoded {
    pub plain: bool,
    pub text: String,
    pub media: Vec<Value>,
}

pub(super) fn decode(bytes: &[u8]) -> Option<Decoded> {
    let mut c = Cursor(bytes);
    let n = c.length(0x90, 0x9f, &[0xdc, 0xdd])?;
    if n == 0 || n > c.0.len() {
        return None;
    }
    let mut result = Decoded {
        plain: true,
        text: String::new(),
        media: Vec::new(),
    };
    for _ in 0..n {
        let fields = c.length(0x80, 0x8f, &[0xde, 0xdf])?;
        let (mut label, mut data, mut hash) = (None, None, None);
        let mut seen_data = false;
        for _ in 0..fields {
            match c.string()? {
                "type" if label.is_none() => label = Some(c.string()?),
                "hash" if hash.is_none() => hash = Some(c.string()?),
                "data" if !seen_data => {
                    seen_data = true;
                    if c.is_string() {
                        data = Some(c.string()?);
                    } else {
                        c.skip()?;
                    }
                }
                "type" | "hash" | "data" => return None,
                _ => c.skip()?,
            }
        }
        match label? {
            "text" if fields == 2 => result.text.push_str(data?),
            kind @ ("image" | "emoji") => {
                result.plain = false;
                if let Some(h) =
                    hash.filter(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))
                {
                    result
                        .media
                        .push(json!({"type":kind,"hash":h.to_ascii_lowercase()}));
                }
            }
            _ => result.plain = false,
        }
    }
    c.0.is_empty().then_some(result)
}
