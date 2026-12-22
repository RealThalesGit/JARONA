//! A small `.xz` decoder (LZMA2 filter only), for the Frida gadgets, which
//! are published as `.xz` files: no `xz` program is needed on Windows or
//! Android.
//!
//! Every block's check (CRC32, CRC64 or SHA-256 skipped) is verified, so a
//! truncated or damaged download is refused.

/// Decompress a whole `.xz` file.
pub fn decompress(input: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut pos = 0;
    // concatenated streams, separated by stream padding
    loop {
        pos = stream(input, pos, &mut out)?;
        while pos < input.len() && input[pos..].starts_with(&[0; 4]) {
            pos += 4;
        }
        if pos >= input.len() {
            return Ok(out);
        }
    }
}

const MAGIC: [u8; 6] = [0xfd, b'7', b'z', b'X', b'Z', 0];

fn err<T>(msg: &str) -> Result<T, String> {
    Err(format!("xz: {msg}"))
}

fn vli(b: &[u8], pos: &mut usize) -> Result<u64, String> {
    let mut v = 0u64;
    for k in 0..9 {
        let Some(&x) = b.get(*pos) else { return err("truncated") };
        *pos += 1;
        v |= u64::from(x & 0x7f) << (7 * k);
        if x & 0x80 == 0 {
            return Ok(v);
        }
    }
    err("bad integer")
}

/// One stream starting at `pos`; returns the position after it.
fn stream(input: &[u8], mut pos: usize, out: &mut Vec<u8>) -> Result<usize, String> {
    let header = input.get(pos..pos + 12).ok_or("xz: truncated header")?;
    if header[..6] != MAGIC {
        return err("not an .xz file");
    }
    if crc32(&header[6..8]) != u32::from_le_bytes(header[8..12].try_into().unwrap()) {
        return err("damaged header");
    }
    let check = header[7] & 0xf;
    let check_size = match check {
        0 => 0,
        1 => 4,
        4 => 8,
        10 => 32,
        _ => return err("unknown check type"),
    };
    pos += 12;
    let mut blocks = 0u64;
    loop {
        let size_byte = *input.get(pos).ok_or("xz: truncated")?;
        if size_byte == 0 {
            break; // the index
        }
        let hsize = (usize::from(size_byte) + 1) * 4;
        let h = input.get(pos..pos + hsize).ok_or("xz: truncated block header")?;
        if crc32(&h[..hsize - 4]) != u32::from_le_bytes(h[hsize - 4..].try_into().unwrap()) {
            return err("damaged block header");
        }
        let flags = h[1];
        let mut p = 2;
        if flags & 0x40 != 0 {
            vli(h, &mut p)?; // compressed size
        }
        let unpacked = if flags & 0x80 != 0 { Some(vli(h, &mut p)?) } else { None };
        let filters = usize::from(flags & 3) + 1;
        let mut dict_ok = false;
        for _ in 0..filters {
            let id = vli(h, &mut p)?;
            let n = vli(h, &mut p)? as usize;
            if id != 0x21 || n != 1 || filters != 1 {
                return err("only the LZMA2 filter is supported");
            }
            dict_ok = h.get(p).is_some_and(|&d| d <= 40);
            p += n;
        }
        if !dict_ok {
            return err("bad LZMA2 properties");
        }
        pos += hsize;
        let start = out.len();
        let used = lzma2(&input[pos..], out)?;
        pos += used;
        if unpacked.is_some_and(|u| u != (out.len() - start) as u64) {
            return err("block size mismatch");
        }
        while pos % 4 != 0 {
            if input.get(pos) != Some(&0) {
                return err("bad block padding");
            }
            pos += 1;
        }
        let stored = input.get(pos..pos + check_size).ok_or("xz: truncated check")?;
        let data = &out[start..];
        let ok = match check {
            1 => crc32(data).to_le_bytes()[..] == *stored,
            4 => crc64(data).to_le_bytes()[..] == *stored,
            _ => true,
        };
        if !ok {
            return err("data does not match its checksum (damaged download?)");
        }
        pos += check_size;
        blocks += 1;
    }
    // index: indicator, record count, records, padding, CRC32
    let index_start = pos;
    pos += 1;
    let records = vli(input, &mut pos)?;
    if records != blocks {
        return err("index does not match the blocks");
    }
    for _ in 0..records {
        vli(input, &mut pos)?;
        vli(input, &mut pos)?;
    }
    while (pos - index_start) % 4 != 0 {
        pos += 1;
    }
    let index = input.get(index_start..pos + 4).ok_or("xz: truncated index")?;
    let n = index.len() - 4;
    if crc32(&index[..n]) != u32::from_le_bytes(index[n..].try_into().unwrap()) {
        return err("damaged index");
    }
    pos += 4;
    // footer: CRC32, backward size, the header's flags, magic "YZ"
    let footer = input.get(pos..pos + 12).ok_or("xz: truncated footer")?;
    let backward = (u64::from(u32::from_le_bytes(footer[4..8].try_into().unwrap())) + 1) * 4;
    if &footer[10..12] != b"YZ"
        || crc32(&footer[4..10]) != u32::from_le_bytes(footer[..4].try_into().unwrap())
        || footer[8..10] != header[6..8]
        || backward != (n + 4) as u64
    {
        return err("damaged footer");
    }
    Ok(pos + 12)
}

/// Decode LZMA2 data into `out`; returns the bytes of input used.
fn lzma2(input: &[u8], out: &mut Vec<u8>) -> Result<usize, String> {
    let mut pos = 0;
    let mut dec: Option<Lzma> = None;
    let mut dict_start = out.len();
    let mut need_dict_reset = true;
    loop {
        let control = *input.get(pos).ok_or("xz: truncated LZMA2 data")?;
        pos += 1;
        match control {
            0 => return Ok(pos),
            1 | 2 => {
                if control == 1 {
                    dict_start = out.len();
                    need_dict_reset = false;
                } else if need_dict_reset {
                    return err("LZMA2 data without a dictionary reset");
                }
                let n = usize::from(u16::from_be_bytes([
                    *input.get(pos).ok_or("xz: truncated")?,
                    *input.get(pos + 1).ok_or("xz: truncated")?,
                ])) + 1;
                pos += 2;
                out.extend_from_slice(input.get(pos..pos + n).ok_or("xz: truncated chunk")?);
                pos += n;
            }
            0x80..=0xff => {
                let h = input.get(pos..pos + 4).ok_or("xz: truncated chunk header")?;
                let unpacked = ((usize::from(control & 0x1f) << 16) | usize::from(h[0]) << 8 | usize::from(h[1])) + 1;
                let packed = (usize::from(h[2]) << 8 | usize::from(h[3])) + 1;
                pos += 4;
                let reset = (control >> 5) & 3;
                if reset == 3 {
                    dict_start = out.len();
                    need_dict_reset = false;
                } else if need_dict_reset {
                    return err("LZMA2 data without a dictionary reset");
                }
                if reset >= 2 {
                    let props = *input.get(pos).ok_or("xz: truncated")?;
                    pos += 1;
                    dec = Some(Lzma::new(props)?);
                } else if reset == 1 {
                    let props = dec.as_ref().ok_or("xz: LZMA2 state reset without properties")?.props;
                    dec = Some(Lzma::new(props)?);
                }
                let d = dec.as_mut().ok_or("xz: LZMA2 chunk without properties")?;
                let chunk = input.get(pos..pos + packed).ok_or("xz: truncated chunk")?;
                d.decode(chunk, out, dict_start, unpacked)?;
                pos += packed;
            }
            _ => return err("bad LZMA2 control byte"),
        }
    }
}

struct Rc<'a> {
    data: &'a [u8],
    pos: usize,
    range: u32,
    code: u32,
}

impl Rc<'_> {
    fn new(data: &[u8]) -> Result<Rc<'_>, String> {
        if data.len() < 5 || data[0] != 0 {
            return err("bad range coder start");
        }
        let code = u32::from_be_bytes(data[1..5].try_into().unwrap());
        Ok(Rc { data, pos: 5, range: 0xffff_ffff, code })
    }

    fn normalize(&mut self) {
        if self.range < 1 << 24 {
            self.range <<= 8;
            // reading past the chunk yields zeros: the size checks catch it
            let b = self.data.get(self.pos).copied().unwrap_or(0);
            self.pos += 1;
            self.code = (self.code << 8) | u32::from(b);
        }
    }

    fn bit(&mut self, p: &mut u16) -> u32 {
        self.normalize();
        let bound = (self.range >> 11) * u32::from(*p);
        if self.code < bound {
            self.range = bound;
            *p += (2048 - *p) >> 5;
            0
        } else {
            self.range -= bound;
            self.code -= bound;
            *p -= *p >> 5;
            1
        }
    }

    fn tree(&mut self, probs: &mut [u16], bits: u32) -> u32 {
        let mut m = 1u32;
        for _ in 0..bits {
            m = (m << 1) | self.bit(&mut probs[m as usize]);
        }
        m - (1 << bits)
    }

    fn reverse(&mut self, probs: &mut [u16], bits: u32) -> u32 {
        let (mut m, mut v) = (1u32, 0u32);
        for k in 0..bits {
            let b = self.bit(&mut probs[m as usize]);
            m = (m << 1) | b;
            v |= b << k;
        }
        v
    }

    fn direct(&mut self, bits: u32) -> u32 {
        let mut v = 0u32;
        for _ in 0..bits {
            self.normalize();
            self.range >>= 1;
            let b = u32::from(self.code >= self.range);
            if b == 1 {
                self.code -= self.range;
            }
            v = (v << 1) | b;
        }
        v
    }
}

const PROB_INIT: u16 = 1024;

#[derive(Clone)]
struct Len {
    choice: [u16; 2],
    low: [[u16; 8]; 16],
    mid: [[u16; 8]; 16],
    high: [u16; 256],
}

impl Len {
    fn new() -> Len {
        Len { choice: [PROB_INIT; 2], low: [[PROB_INIT; 8]; 16], mid: [[PROB_INIT; 8]; 16], high: [PROB_INIT; 256] }
    }

    /// Match length minus 2.
    fn decode(&mut self, rc: &mut Rc, pos_state: usize) -> u32 {
        if rc.bit(&mut self.choice[0]) == 0 {
            rc.tree(&mut self.low[pos_state], 3)
        } else if rc.bit(&mut self.choice[1]) == 0 {
            8 + rc.tree(&mut self.mid[pos_state], 3)
        } else {
            16 + rc.tree(&mut self.high, 8)
        }
    }
}

struct Lzma {
    props: u8,
    lc: u32,
    lp_mask: usize,
    pb_mask: usize,
    state: usize,
    reps: [u32; 4],
    literal: Vec<u16>,
    is_match: [u16; 192],
    is_rep: [u16; 12],
    is_rep0: [u16; 12],
    is_rep1: [u16; 12],
    is_rep2: [u16; 12],
    is_rep0_long: [u16; 192],
    slot: [[u16; 64]; 4],
    special: [u16; 115],
    align: [u16; 16],
    len: Len,
    rep_len: Len,
}

impl Lzma {
    fn new(props: u8) -> Result<Lzma, String> {
        let mut d = u32::from(props);
        if d >= 9 * 5 * 5 {
            return err("bad LZMA properties");
        }
        let lc = d % 9;
        d /= 9;
        let lp = d % 5;
        let pb = d / 5;
        if lc + lp > 4 {
            return err("bad LZMA2 properties");
        }
        Ok(Lzma {
            props,
            lc,
            lp_mask: (1 << lp) - 1,
            pb_mask: (1 << pb) - 1,
            state: 0,
            reps: [0; 4],
            literal: vec![PROB_INIT; 0x300 << (lc + lp)],
            is_match: [PROB_INIT; 192],
            is_rep: [PROB_INIT; 12],
            is_rep0: [PROB_INIT; 12],
            is_rep1: [PROB_INIT; 12],
            is_rep2: [PROB_INIT; 12],
            is_rep0_long: [PROB_INIT; 192],
            slot: [[PROB_INIT; 64]; 4],
            special: [PROB_INIT; 115],
            align: [PROB_INIT; 16],
            len: Len::new(),
            rep_len: Len::new(),
        })
    }

    /// Decode one chunk producing exactly `n` bytes.  `dict_start` is where
    /// the current dictionary begins in `out`.
    fn decode(&mut self, data: &[u8], out: &mut Vec<u8>, dict_start: usize, n: usize) -> Result<(), String> {
        let mut rc = Rc::new(data)?;
        let end = out.len() + n;
        while out.len() < end {
            let pos = out.len() - dict_start;
            let ps = pos & self.pb_mask;
            let st = self.state;
            if rc.bit(&mut self.is_match[(st << 4) + ps]) == 0 {
                let prev = if pos > 0 { u32::from(out[out.len() - 1]) } else { 0 };
                let base = 0x300 * (((pos & self.lp_mask) << self.lc) + (prev >> (8 - self.lc)) as usize);
                let probs = &mut self.literal[base..base + 0x300];
                let mut sym = 1u32;
                if st >= 7 {
                    let dist = self.reps[0] as usize + 1;
                    if dist > pos {
                        return err("corrupt data (distance)");
                    }
                    let mut mbyte = u32::from(out[out.len() - dist]);
                    let mut offs = 0x100u32;
                    while sym < 0x100 {
                        mbyte <<= 1;
                        let mbit = mbyte & offs;
                        let b = rc.bit(&mut probs[(offs + mbit + sym) as usize]);
                        sym = (sym << 1) | b;
                        if b == 0 {
                            offs &= !mbit;
                        } else {
                            offs &= mbit;
                        }
                    }
                } else {
                    while sym < 0x100 {
                        sym = (sym << 1) | rc.bit(&mut probs[sym as usize]);
                    }
                }
                out.push(sym as u8);
                self.state = if st < 4 {
                    0
                } else if st < 10 {
                    st - 3
                } else {
                    st - 6
                };
                continue;
            }
            let len;
            if rc.bit(&mut self.is_rep[st]) == 0 {
                len = self.len.decode(&mut rc, ps);
                self.state = if st < 7 { 7 } else { 10 };
                self.reps = [self.distance(&mut rc, len), self.reps[0], self.reps[1], self.reps[2]];
                if self.reps[0] == u32::MAX {
                    return err("unexpected end marker");
                }
            } else {
                if rc.bit(&mut self.is_rep0[st]) == 0 {
                    if rc.bit(&mut self.is_rep0_long[(st << 4) + ps]) == 0 {
                        // short rep: one byte at distance rep0
                        self.state = if st < 7 { 9 } else { 11 };
                        let dist = self.reps[0] as usize + 1;
                        if dist > pos {
                            return err("corrupt data (distance)");
                        }
                        out.push(out[out.len() - dist]);
                        continue;
                    }
                } else {
                    let dist;
                    if rc.bit(&mut self.is_rep1[st]) == 0 {
                        dist = self.reps[1];
                    } else {
                        if rc.bit(&mut self.is_rep2[st]) == 0 {
                            dist = self.reps[2];
                        } else {
                            dist = self.reps[3];
                            self.reps[3] = self.reps[2];
                        }
                        self.reps[2] = self.reps[1];
                    }
                    self.reps[1] = self.reps[0];
                    self.reps[0] = dist;
                }
                len = self.rep_len.decode(&mut rc, ps);
                self.state = if st < 7 { 8 } else { 11 };
            }
            let dist = self.reps[0] as usize + 1;
            if dist > pos {
                return err("corrupt data (distance)");
            }
            let count = (len as usize + 2).min(end - out.len());
            for _ in 0..count {
                out.push(out[out.len() - dist]);
            }
        }
        if rc.pos > data.len() {
            return err("corrupt data (chunk overrun)");
        }
        Ok(())
    }

    fn distance(&mut self, rc: &mut Rc, len: u32) -> u32 {
        let slot = rc.tree(&mut self.slot[len.min(3) as usize], 6);
        if slot < 4 {
            return slot;
        }
        let bits = (slot >> 1) - 1;
        let mut dist = (2 | (slot & 1)) << bits;
        if slot < 14 {
            let base = (dist - slot) as usize;
            dist += rc.reverse(&mut self.special[base..], bits);
        } else {
            dist += rc.direct(bits - 4) << 4;
            dist += rc.reverse(&mut self.align, 4);
        }
        dist
    }
}

fn crc32(data: &[u8]) -> u32 {
    static TABLE: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    let t = TABLE.get_or_init(|| {
        let mut t = [0u32; 256];
        for (i, e) in t.iter_mut().enumerate() {
            let mut c = i as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 };
            }
            *e = c;
        }
        t
    });
    !data.iter().fold(!0u32, |c, &b| t[((c ^ u32::from(b)) & 0xff) as usize] ^ (c >> 8))
}

fn crc64(data: &[u8]) -> u64 {
    static TABLE: std::sync::OnceLock<[u64; 256]> = std::sync::OnceLock::new();
    let t = TABLE.get_or_init(|| {
        let mut t = [0u64; 256];
        for (i, e) in t.iter_mut().enumerate() {
            let mut c = i as u64;
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xc96c_5795_d787_0f42 ^ (c >> 1) } else { c >> 1 };
            }
            *e = c;
        }
        t
    });
    !data.iter().fold(!0u64, |c, &b| t[((c ^ u64::from(b)) & 0xff) as usize] ^ (c >> 8))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checksums() {
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
        assert_eq!(crc64(b"123456789"), 0x995d_c9bb_df19_39fa);
    }

    /// 200 lines compressed by `xz -9 --block-size=3000` with lc=2 lp=1
    /// pb=1: several blocks.
    #[test]
    fn decodes_blocks_and_odd_properties() {
        const DATA: &[u8] = &[
            0xfd, 0x37, 0x7a, 0x58, 0x5a, 0x00, 0x00, 0x04, 0xe6, 0xd6, 0xb4, 0x46, 0x03, 0xc0, 0xbb, 0x01, 0xb8, 0x17,
            0x21, 0x01, 0x1c, 0x00, 0x00, 0x00, 0x34, 0x24, 0xba, 0x80, 0xe0, 0x0b, 0xb7, 0x00, 0xb3, 0x38, 0x00, 0x33,
            0x1c, 0x89, 0x8f, 0xbc, 0xe2, 0x74, 0x90, 0x0d, 0x97, 0xc8, 0xf6, 0x2b, 0x19, 0x27, 0x34, 0xe4, 0xb3, 0x06,
            0x4a, 0x6e, 0x3f, 0x09, 0x20, 0x91, 0x0f, 0x74, 0x22, 0x99, 0xf2, 0x7d, 0xd0, 0x9b, 0x56, 0x20, 0x10, 0x8d,
            0xa1, 0xd5, 0x1b, 0x21, 0x06, 0x3d, 0xe1, 0x71, 0xd5, 0x3e, 0xfe, 0x12, 0x0e, 0xae, 0x59, 0xcd, 0x6d, 0x24,
            0x9f, 0xbd, 0x30, 0xb5, 0x48, 0x0d, 0x53, 0xe3, 0xda, 0x25, 0x28, 0xe8, 0x5a, 0x6f, 0x48, 0xd4, 0x4a, 0xe9,
            0x79, 0x36, 0xe1, 0xc2, 0x44, 0xd2, 0xaa, 0x07, 0xd3, 0xe9, 0x70, 0xb8, 0xaa, 0x68, 0xb2, 0xc2, 0x53, 0xaf,
            0x24, 0x2a, 0xc6, 0xef, 0x46, 0x2c, 0x48, 0xa7, 0x65, 0x72, 0x96, 0xbe, 0x9e, 0x64, 0x70, 0x67, 0x15, 0x01,
            0x8f, 0xcc, 0x0c, 0x0b, 0x10, 0x0d, 0x59, 0x9a, 0x24, 0x64, 0x30, 0xeb, 0x2a, 0x27, 0x11, 0x16, 0x2d, 0x26,
            0xcc, 0x78, 0xcb, 0xa1, 0xe9, 0x3d, 0x62, 0xb0, 0xf9, 0xe8, 0x7f, 0xba, 0x8a, 0xe6, 0x17, 0x5d, 0x2d, 0x3e,
            0x1a, 0x94, 0xac, 0x08, 0x32, 0xdf, 0x7e, 0xb2, 0xbd, 0xf4, 0x7c, 0x91, 0x5d, 0xb7, 0xf3, 0x37, 0x62, 0x32,
            0xd5, 0x1e, 0x53, 0x28, 0x01, 0x34, 0x66, 0xbc, 0xc6, 0x8b, 0x24, 0xcc, 0x5c, 0x5b, 0x6f, 0x82, 0x00, 0x00,
            0xd2, 0xae, 0x41, 0x59, 0x1f, 0xc3, 0x36, 0x1a, 0x03, 0xc0, 0xb4, 0x01, 0xb8, 0x17, 0x21, 0x01, 0x1c, 0x00,
            0x00, 0x00, 0xb9, 0x7f, 0xb1, 0x71, 0xe0, 0x0b, 0xb7, 0x00, 0xac, 0x38, 0x00, 0x1c, 0x0c, 0x43, 0xe6, 0x94,
            0xb3, 0xf0, 0xe0, 0x05, 0x22, 0x9a, 0x4e, 0xb6, 0x81, 0x53, 0x39, 0x1a, 0x12, 0x74, 0xa1, 0x1e, 0xa4, 0xed,
            0x82, 0xd8, 0xfb, 0x78, 0xcb, 0x03, 0x3e, 0xcd, 0x3e, 0x52, 0x0c, 0xd0, 0xff, 0x7a, 0x7c, 0x80, 0xd3, 0x76,
            0x59, 0x87, 0xf9, 0x54, 0x82, 0x89, 0xfc, 0xf2, 0xd1, 0x3f, 0x82, 0xa3, 0xab, 0x1d, 0x55, 0x05, 0xf6, 0x64,
            0xa0, 0x7d, 0x4f, 0xa7, 0x88, 0xee, 0xbb, 0xfd, 0x8e, 0x6c, 0xf6, 0xdc, 0xe8, 0x1d, 0xa7, 0xe7, 0x42, 0xc1,
            0xe0, 0x2a, 0x2e, 0x4a, 0x79, 0x19, 0x63, 0x2c, 0x0b, 0x35, 0xf2, 0xe0, 0x4e, 0xad, 0xe2, 0x06, 0xf9, 0x55,
            0xc9, 0x11, 0xee, 0x50, 0xf9, 0x76, 0x8e, 0x72, 0xea, 0x40, 0x9d, 0xe9, 0x33, 0x02, 0x5a, 0x20, 0x04, 0x11,
            0x54, 0x2d, 0x04, 0xf3, 0xb0, 0xf7, 0xcc, 0x73, 0xfe, 0xe7, 0x80, 0x59, 0x32, 0xd5, 0x73, 0x22, 0x84, 0x39,
            0xb6, 0x66, 0xd8, 0x4b, 0x58, 0xb6, 0xa1, 0x02, 0x2f, 0x9e, 0xe2, 0xaa, 0xa5, 0xf6, 0x64, 0xba, 0x6c, 0xea,
            0xd9, 0xde, 0xfd, 0x25, 0x94, 0xb0, 0xad, 0x9a, 0xac, 0x2a, 0x70, 0x65, 0xaf, 0xfc, 0x30, 0x24, 0xf4, 0x59,
            0x7d, 0xe6, 0xed, 0x83, 0xac, 0x00, 0x2f, 0xf6, 0x1d, 0x01, 0x72, 0x21, 0xec, 0xb6, 0x03, 0xc0, 0x7f, 0xd2,
            0x0b, 0x21, 0x01, 0x1c, 0x00, 0x00, 0x00, 0x00, 0x1d, 0x08, 0xbd, 0xca, 0xe0, 0x05, 0xd1, 0x00, 0x77, 0x38,
            0x00, 0x39, 0x9d, 0x00, 0x27, 0x31, 0x8a, 0xac, 0x8d, 0x89, 0xde, 0x90, 0xe9, 0x6b, 0xa7, 0x34, 0xc9, 0x7e,
            0x67, 0xb2, 0x03, 0xf1, 0x96, 0xe1, 0xf7, 0xf5, 0x68, 0xd2, 0xb5, 0x46, 0x04, 0x8d, 0x51, 0xfb, 0x85, 0x1c,
            0xdc, 0x2f, 0xb6, 0x5a, 0xd8, 0x3e, 0x4c, 0xe4, 0xc5, 0x87, 0x63, 0xe8, 0xf5, 0xb5, 0xc1, 0xc3, 0x22, 0xd5,
            0x60, 0x82, 0x27, 0x19, 0x48, 0xd3, 0xcc, 0x97, 0x48, 0x05, 0x77, 0x68, 0x7c, 0x4d, 0x25, 0xc4, 0xdf, 0x6d,
            0x76, 0x51, 0x43, 0xe5, 0xc7, 0x58, 0x27, 0xed, 0x65, 0xd1, 0xf0, 0xe9, 0x4f, 0x0b, 0x1a, 0x1a, 0x06, 0xa2,
            0x9b, 0x0d, 0x87, 0x1a, 0x34, 0x2f, 0xe6, 0x64, 0xe3, 0x35, 0x81, 0x9c, 0xe5, 0x32, 0x10, 0x97, 0x9b, 0x82,
            0xcf, 0x61, 0x3c, 0x68, 0x0c, 0x0e, 0xb0, 0xc5, 0x3d, 0xa6, 0x76, 0x00, 0x00, 0x00, 0x59, 0xfe, 0x02, 0x0b,
            0x34, 0xb8, 0xc6, 0x70, 0x00, 0x03, 0xd3, 0x01, 0xb8, 0x17, 0xcc, 0x01, 0xb8, 0x17, 0x97, 0x01, 0xd2, 0x0b,
            0x00, 0x00, 0xd9, 0x03, 0xff, 0x62, 0xac, 0x27, 0x3e, 0x2d, 0x04, 0x00, 0x00, 0x00, 0x00, 0x04, 0x59, 0x5a,
        ];
        let out = decompress(DATA).unwrap();
        let expected: String = (0..200).map(|i| format!("frida-gadget {i}: JARONA xz test line\n")).collect();
        assert_eq!(String::from_utf8(out).unwrap(), expected);
        // any damage is refused
        for k in [20, DATA.len() / 2, DATA.len() - 5] {
            let mut bad = DATA.to_vec();
            bad[k] ^= 0x10;
            assert!(decompress(&bad).is_err(), "{k}");
        }
        assert!(decompress(&DATA[..DATA.len() - 1]).is_err());
    }

    #[test]
    fn rejects_garbage() {
        assert!(decompress(b"").is_err());
        assert!(decompress(b"hello world, not xz at all").is_err());
        let mut x = MAGIC.to_vec();
        x.extend_from_slice(&[0, 4, 0, 0, 0, 0]);
        assert!(decompress(&x).is_err());
    }
}
