//! 在 HTTP 边界逐块校验大小、TS 同步字节和 fMP4 顶层 box。无需整片驻留。
use crate::{INVALID, NetError};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Ts,
    Init,
    Fragment,
}

pub(super) struct Guard {
    kind: Kind,
    total: u64,
    limit: u64,
    expected: Option<u64>,
    head: [u8; 16],
    used: usize,
    skip: u64,
    first: bool,
    second: bool,
}

impl Guard {
    pub fn new(kind: Kind, expected: Option<u64>) -> Result<Self, NetError> {
        let limit = if kind == Kind::Init {
            2 * 1024 * 1024
        } else {
            16 * 1024 * 1024
        };
        if expected.is_some_and(|n| n == 0 || n > limit || (kind == Kind::Ts && n % 188 != 0)) {
            return Err(INVALID);
        }
        Ok(Self {
            kind,
            total: 0,
            limit,
            expected,
            head: [0; 16],
            used: 0,
            skip: 0,
            first: false,
            second: false,
        })
    }

    pub fn feed(&mut self, mut data: &[u8]) -> Result<(), NetError> {
        let before = self.total;
        self.total = self.total.checked_add(data.len() as u64).ok_or(INVALID)?;
        if self.total > self.expected.unwrap_or(self.limit) {
            return Err(INVALID);
        }
        if self.kind == Kind::Ts {
            let offset = (188 - before % 188) % 188;
            if data
                .iter()
                .skip(offset as usize)
                .step_by(188)
                .any(|b| *b != 0x47)
            {
                return Err(INVALID);
            }
            return Ok(());
        }
        while !data.is_empty() {
            if self.skip != 0 {
                let n = self.skip.min(data.len() as u64);
                self.skip -= n;
                data = &data[n as usize..];
                continue;
            }
            let need = if self.used < 8 { 8 } else { 16 };
            let n = (need - self.used).min(data.len());
            self.head[self.used..self.used + n].copy_from_slice(&data[..n]);
            data = &data[n..];
            self.used += n;
            if self.used != need {
                continue;
            }
            let size = u32::from_be_bytes(self.head[..4].try_into().unwrap()) as u64;
            let size = if size == 1 {
                if self.used < 16 {
                    continue;
                }
                u64::from_be_bytes(self.head[8..].try_into().unwrap())
            } else {
                size
            };
            self.skip = size.checked_sub(self.used as u64).ok_or(INVALID)?;
            let consumed = self.total - data.len() as u64;
            if self.skip > self.expected.unwrap_or(self.limit) - consumed {
                return Err(INVALID);
            }
            match (self.kind, &self.head[4..8]) {
                (Kind::Init, b"ftyp") if !self.first => self.first = true,
                (Kind::Init, b"moov") if self.first && !self.second => self.second = true,
                (Kind::Fragment, b"moof") if !self.first || self.second => {
                    self.first = true;
                    self.second = false;
                }
                (Kind::Fragment, b"mdat") if self.first => self.second = true,
                (
                    _,
                    b"free" | b"skip" | b"sidx" | b"styp" | b"emsg" | b"prft" | b"mfra" | b"ssix",
                ) => {}
                _ => return Err(INVALID),
            }
            self.used = 0;
        }
        Ok(())
    }

    pub fn finish(&self) -> Result<(), NetError> {
        if self.total == 0
            || self.expected.is_some_and(|n| self.total != n)
            || self.skip != 0
            || self.used != 0
            || if self.kind == Kind::Ts {
                !self.total.is_multiple_of(188)
            } else {
                !self.second
            }
        {
            return Err(INVALID);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sync_at_each_transport_packet_and_exact_length() {
        let mut ts = [0u8; 376];
        ts[0] = 0x47;
        ts[188] = 0x47;
        for n in [1, 17, 188, 256] {
            let mut g = Guard::new(Kind::Ts, None).unwrap();
            for b in ts.chunks(n) {
                g.feed(b).unwrap()
            }
            g.finish().unwrap();
        }
        ts[188] = 0;
        assert!(Guard::new(Kind::Ts, Some(376)).unwrap().feed(&ts).is_err());
        assert!(Guard::new(Kind::Ts, Some(375)).is_err());
        assert!(Guard::new(Kind::Ts, Some(64 * 1024 * 1024)).is_err());
    }
    #[test]
    fn each_fragment_needs_media_before_the_next_header() {
        let pair = b"\0\0\0\x08moof\0\0\0\x09mdatx";
        for size in 1..=pair.len() {
            let mut good = Guard::new(Kind::Fragment, None).unwrap();
            for part in pair.repeat(2).chunks(size) {
                good.feed(part).unwrap();
            }
            good.finish().unwrap();
            let mut bad = Guard::new(Kind::Fragment, None).unwrap();
            bad.feed(&pair[..8]).unwrap();
            assert!(pair.chunks(size).try_for_each(|p| bad.feed(p)).is_err());
        }
    }
    #[test]
    fn box_sizes_and_order_are_independent_of_http_chunks() {
        let data = b"\0\0\0\x08moof\0\0\0\x01mdat\0\0\0\0\0\0\0\x11x";
        for n in 1..=data.len() {
            let mut g = Guard::new(Kind::Fragment, Some(data.len() as u64)).unwrap();
            for b in data.chunks(n) {
                g.feed(b).unwrap()
            }
            g.finish().unwrap();
        }
        let mut g = Guard::new(Kind::Fragment, None).unwrap();
        g.feed(&data[..data.len() - 1]).unwrap();
        assert!(g.finish().is_err());
        for b in [
            b"\0\0\0\x08mdat",
            b"\xff\xff\xff\xffmoof",
            b"\0\0\0\x04moof",
        ] {
            assert!(Guard::new(Kind::Fragment, None).unwrap().feed(b).is_err());
        }
    }
}
