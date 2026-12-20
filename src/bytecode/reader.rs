//! Bounds-checked binary reader for the QuickJS serialisation format.

use std::fmt;

/// Error raised while parsing a byte code file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    pub msg: String,
    pub offset: usize,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} (at offset {})", self.msg, self.offset)
    }
}

impl std::error::Error for ParseError {}

pub type PResult<T> = Result<T, ParseError>;

/// A cursor over a byte buffer.  Every accessor checks the bounds and
/// reports the offset of the failure.
#[derive(Clone)]
pub struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
    pub big_endian: bool,
}

impl<'a> Reader<'a> {
    pub fn new(buf: &'a [u8]) -> Self {
        Reader { buf, pos: 0, big_endian: false }
    }

    pub fn pos(&self) -> usize {
        self.pos
    }

    pub fn remaining(&self) -> usize {
        self.buf.len() - self.pos
    }

    pub fn at_end(&self) -> bool {
        self.pos >= self.buf.len()
    }

    pub fn err<T>(&self, msg: impl Into<String>) -> PResult<T> {
        Err(ParseError { msg: msg.into(), offset: self.pos })
    }

    pub fn peek_u8(&self) -> Option<u8> {
        self.buf.get(self.pos).copied()
    }

    pub fn bytes(&mut self, n: usize) -> PResult<&'a [u8]> {
        if n > self.remaining() {
            return self.err(format!("unexpected end of data reading {n} bytes"));
        }
        let s = &self.buf[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }

    pub fn u8(&mut self) -> PResult<u8> {
        Ok(self.bytes(1)?[0])
    }

    pub fn u16(&mut self) -> PResult<u16> {
        let b = self.bytes(2)?;
        Ok(if self.big_endian { u16::from_be_bytes([b[0], b[1]]) } else { u16::from_le_bytes([b[0], b[1]]) })
    }

    pub fn u64(&mut self) -> PResult<u64> {
        let b: [u8; 8] = self.bytes(8)?.try_into().unwrap();
        Ok(if self.big_endian { u64::from_be_bytes(b) } else { u64::from_le_bytes(b) })
    }

    /// Unsigned LEB128 limited to 32 bits (QuickJS `get_leb128`).
    pub fn leb128(&mut self) -> PResult<u32> {
        let start = self.pos;
        let mut v: u32 = 0;
        let mut shift = 0u32;
        loop {
            let Some(b) = self.peek_u8() else {
                self.pos = start;
                return self.err("unexpected end of data in LEB128 value");
            };
            self.pos += 1;
            v |= ((b & 0x7f) as u32) << shift;
            if b & 0x80 == 0 {
                return Ok(v);
            }
            shift += 7;
            if shift >= 32 {
                self.pos = start;
                return self.err("LEB128 value too long");
            }
        }
    }

    /// QuickJS stores signed values zig-zag encoded (`get_sleb128`).
    pub fn sleb128(&mut self) -> PResult<i32> {
        let u = self.leb128()?;
        Ok(((u >> 1) ^ (u & 1).wrapping_neg()) as i32)
    }

    pub fn leb128_usize(&mut self, what: &str, max: usize) -> PResult<usize> {
        let v = self.leb128()? as usize;
        if v > max {
            return self.err(format!("{what} out of range ({v})"));
        }
        Ok(v)
    }
}

/// Endian aware loads from a byte slice (used when decoding operands).
pub fn rd_u16(b: &[u8], be: bool) -> u16 {
    if be {
        u16::from_be_bytes([b[0], b[1]])
    } else {
        u16::from_le_bytes([b[0], b[1]])
    }
}

pub fn rd_u32(b: &[u8], be: bool) -> u32 {
    let a = [b[0], b[1], b[2], b[3]];
    if be {
        u32::from_be_bytes(a)
    } else {
        u32::from_le_bytes(a)
    }
}

pub fn wr_u32(b: &mut [u8], v: u32, be: bool) {
    let a = if be { v.to_be_bytes() } else { v.to_le_bytes() };
    b[..4].copy_from_slice(&a);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leb128_roundtrip() {
        let mut r = Reader::new(&[0xe5, 0x8e, 0x26]);
        assert_eq!(r.leb128().unwrap(), 624485);
        assert!(r.at_end());
    }

    #[test]
    fn leb128_truncated_is_error() {
        let mut r = Reader::new(&[0x80, 0x80]);
        assert!(r.leb128().is_err());
    }

    #[test]
    fn leb128_overlong_is_error() {
        let mut r = Reader::new(&[0xff, 0xff, 0xff, 0xff, 0xff, 0x01]);
        assert!(r.leb128().is_err());
    }

    #[test]
    fn sleb128_zigzag() {
        let mut r = Reader::new(&[0x03, 0x04]);
        assert_eq!(r.sleb128().unwrap(), -2);
        assert_eq!(r.sleb128().unwrap(), 2);
    }

    #[test]
    fn bounds_checked() {
        let mut r = Reader::new(&[1, 2, 3]);
        assert!(r.u64().is_err());
        assert_eq!(r.u16().unwrap(), 0x0201);
        assert!(r.u16().is_err());
    }
}
