//! HEVCDecoderConfigurationRecord 与长度前缀样本。这里只处理一个单层视频序列。
use super::{Bits, Cancellation, Error, MAX_CONFIG_BYTES, MAX_NALS, START, annex_b, rbsp};

mod parameters;

#[derive(PartialEq, Eq)]
pub struct HevcConfig {
    pub profile: u8,
    pub level: u8,
    /// 仅接受 Main 8 位或 Main10 10 位，亮度与色度同位深的 4:2:0。
    pub bit_depth: u8,
    pub width: u32,
    pub height: u32,
    pub nal_length_size: u8,
    /// 各带四字节起始码。Android HEVC 的 csd-0 依次拼接 VPS、SPS、PPS。
    pub vps: Vec<u8>,
    pub sps: Vec<u8>,
    pub pps: Vec<u8>,
    pps_id: u32,
    temporal_layers: u8,
}

fn nal_header(nal: &[u8], invalid: Error) -> Result<(u8, u8), Error> {
    let [a, b, _, ..] = nal else {
        return Err(invalid);
    };
    let kind = (a >> 1) & 63;
    let temporal = b & 7;
    if a & 0x80 != 0 || temporal == 0 || (matches!(kind, 16..=21 | 32..=34) && temporal != 1) {
        return Err(invalid);
    }
    if a & 1 != 0 || b & 0xf8 != 0 {
        return Err(Error::UnsupportedConfig);
    }
    Ok((kind, temporal))
}

/// 从长度前缀转换成 Annex B 后，正文内不得暗藏新的起始码。
/// 不为样本分配 RBSP，跨块保留连续零字节的数量。
fn validate_escapes(payload: &[u8], cancel: &Cancellation) -> Result<(), Error> {
    let mut zeros = 0;
    let mut escaped = false;
    for part in payload.chunks(crate::COPY_STEP) {
        cancel.check()?;
        for &byte in part {
            if (zeros == 2 && byte < 3) || (escaped && byte > 3) {
                return Err(Error::InvalidSample);
            }
            escaped = zeros == 2 && byte == 3;
            zeros = if byte == 0 { zeros + 1 } else { 0 };
        }
    }
    Ok(())
}

fn parameter_sets(mut bytes: &[u8], count: u8) -> Result<[&[u8]; 3], Error> {
    let mut sets: [Option<&[u8]>; 3] = [None; 3];
    let mut seen = 0u64;
    let mut total = 0;
    for _ in 0..count {
        let [header, hi, lo, tail @ ..] = bytes else {
            return Err(Error::InvalidConfig);
        };
        let kind = header & 63;
        let n = usize::from(u16::from_be_bytes([*hi, *lo]));
        if header & 0x40 != 0 || n == 0 {
            return Err(Error::InvalidConfig);
        }
        // 容许 hvcC 额外携带前缀或后缀 SEI，但不将其作为解码参数下发。
        if !matches!(kind, 32..=34 | 39 | 40) || (kind <= 34 && n != 1) || seen & (1 << kind) != 0 {
            return Err(Error::UnsupportedConfig);
        }
        seen |= 1 << kind;
        total += n;
        if total > MAX_NALS {
            return Err(Error::SizeLimit);
        }
        bytes = tail;
        for _ in 0..n {
            let [hi, lo, tail @ ..] = bytes else {
                return Err(Error::InvalidConfig);
            };
            let length = usize::from(u16::from_be_bytes([*hi, *lo]));
            let (nal, rest) = tail.split_at_checked(length).ok_or(Error::InvalidConfig)?;
            if nal_header(nal, Error::InvalidConfig)?.0 != kind {
                return Err(Error::InvalidConfig);
            }
            if kind <= 34 {
                sets[usize::from(kind - 32)] = Some(nal);
            }
            bytes = rest;
        }
    }
    let [Some(vps), Some(sps), Some(pps)] = sets else {
        return Err(Error::InvalidConfig);
    };
    if !bytes.is_empty() {
        return Err(Error::InvalidConfig);
    }
    Ok([vps, sps, pps])
}

pub(crate) fn hevc(data: &[u8]) -> Result<HevcConfig, Error> {
    if data.len() > MAX_CONFIG_BYTES {
        return Err(Error::SizeLimit);
    }
    let (header, arrays) = data.split_at_checked(23).ok_or(Error::InvalidConfig)?;
    let profile = header[1] & 31;
    let level = header[12];
    let bit_depth = (header[17] & 7) + 8;
    let nal_length_size = (header[21] & 3) + 1;
    if header[0] != 1
        || header[13] & 0xf0 != 0xf0
        || header[15] & 0xfc != 0xfc
        || header[16] & 0xfc != 0xfc
        || header[17] & 0xf8 != 0xf8
        || header[18] & 0xf8 != 0xf8
        || nal_length_size == 3
    {
        return Err(Error::InvalidConfig);
    }
    if header[1] & 0xc0 != 0
        // Android 按位深选择解码 profile。此路径不接收 8 位的 Main10。
        || !matches!((profile, bit_depth), (1, 8) | (2, 10))
        || !matches!(
            level,
            30 | 60 | 63 | 90 | 93 | 120 | 123 | 150 | 153 | 156 | 180 | 183 | 186
        )
        || header[16] & 3 != 1
        || header[17] != header[18]
    {
        return Err(Error::UnsupportedConfig);
    }
    let [vps, sps, pps] = parameter_sets(arrays, header[22])?;
    let sequence = parameters::video(header, &rbsp(&vps[2..])?)?;
    let (sps_id, width, height) = parameters::sequence(header, &sequence, &rbsp(&sps[2..])?)?;
    let pps_id = parameters::picture(sps_id, &rbsp(&pps[2..])?)?;
    Ok(HevcConfig {
        profile,
        level,
        bit_depth,
        width,
        height,
        nal_length_size,
        vps: [START, vps].concat(),
        sps: [START, sps].concat(),
        pps: [START, pps].concat(),
        pps_id,
        temporal_layers: sequence.temporal_layers,
    })
}

impl HevcConfig {
    pub(crate) fn annex_b(
        &self,
        data: &[u8],
        keyframe: bool,
        cancel: &Cancellation,
    ) -> Result<Vec<u8>, Error> {
        let mut first = None;
        annex_b(data, self.nal_length_size, cancel, |nal| {
            let (kind, temporal) = nal_header(nal, Error::InvalidSample)?;
            if temporal > self.temporal_layers {
                return Err(Error::InvalidSample);
            }
            validate_escapes(&nal[2..], cancel)?;
            match kind {
                0..=9 | 16..=21 => {
                    let irap = kind >= 16; // BLA、IDR、CRA
                    if keyframe != irap {
                        return Err(Error::InvalidKeyframe);
                    }
                    // 单组参数集下，合法 PPS ID 最多占 13 位，含两个标志仍不足两字节，
                    // 首片无需对整个压缩包做 RBSP 转换。一个 FLV 标签只对应一张图像。
                    let mut bits = Bits::new(&nal[2..]);
                    let start = nal[2] & 0x80 != 0;
                    bits.pos = if irap { 2 } else { 1 };
                    if start != first.is_none()
                        || first.is_some_and(|h| h != (kind, temporal))
                        || bits.ue().ok() != Some(self.pps_id)
                    {
                        return Err(Error::InvalidSample);
                    }
                    first = Some((kind, temporal));
                    return Ok(true);
                }
                32 if nal == &self.vps[4..] && first.is_none() => {}
                33 if nal == &self.sps[4..] && first.is_none() => {}
                34 if nal == &self.pps[4..] && first.is_none() => {}
                35 if first.is_none() => {}
                36..=40 => {}
                _ => return Err(Error::UnsupportedConfig),
            }
            Ok(false)
        })
    }
}
