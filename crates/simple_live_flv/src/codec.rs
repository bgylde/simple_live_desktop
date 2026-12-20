use super::{Cancellation, Error, MAX_CONFIG_BYTES, MAX_VIDEO_BYTES};

mod hevc;
pub use hevc::HevcConfig;
pub(super) use hevc::hevc;

const START: &[u8] = &[0, 0, 0, 1];
const MAX_NALS: usize = 4096;

#[derive(PartialEq, Eq)]
pub struct AacConfig {
    pub sample_rate: u32,
    pub channels: u8,
    /// 原始 AudioSpecificConfig，可作为 AAC 的 csd-0。
    pub asc: Vec<u8>,
}

#[derive(PartialEq, Eq)]
pub struct AvcConfig {
    pub profile: u8,
    pub level: u8,
    pub width: u32,
    pub height: u32,
    pub nal_length_size: u8,
    /// 各带四字节起始码，可分别作为 AVC 的 csd-0 和 csd-1。
    pub sps: Vec<u8>,
    pub pps: Vec<u8>,
}

struct Bits<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Bits<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn read(&mut self, count: usize) -> Result<u32, Error> {
        let mut value = 0;
        for _ in 0..count {
            let byte = *self.data.get(self.pos / 8).ok_or(Error::InvalidConfig)?;
            value = (value << 1) | u32::from((byte >> (7 - self.pos % 8)) & 1);
            self.pos += 1;
        }
        Ok(value)
    }

    fn ue(&mut self) -> Result<u32, Error> {
        let mut zeros = 0;
        while self.read(1)? == 0 {
            zeros += 1;
            if zeros > 30 {
                return Err(Error::InvalidConfig);
            }
        }
        Ok((1 << zeros) - 1 + self.read(zeros)?)
    }
}

pub(super) fn aac(data: &[u8]) -> Result<AacConfig, Error> {
    const RATES: [u32; 13] = [
        96_000, 88_200, 64_000, 48_000, 44_100, 32_000, 24_000, 22_050, 16_000, 12_000, 11_025,
        8_000, 7_350,
    ];
    if data.len() > MAX_CONFIG_BYTES {
        return Err(Error::SizeLimit);
    }
    let mut bits = Bits::new(data);
    if bits.read(5)? != 2 {
        return Err(Error::UnsupportedConfig);
    }
    let sample_rate = match bits.read(4)? {
        15 => bits.read(24)?,
        i => *RATES.get(i as usize).ok_or(Error::InvalidConfig)?,
    };
    let channels = bits.read(4)? as u8;
    if !(8_000..=96_000).contains(&sample_rate) || !(1..=2).contains(&channels) {
        return Err(Error::UnsupportedConfig);
    }
    // 仅接受标准 1024 采样点 AAC-LC，无核心编码器依赖。FFmpeg 可追加未启用的 SBR 标志。
    if bits.read(3)? != 0 {
        return Err(Error::UnsupportedConfig);
    }
    if bits.pos < data.len() * 8
        && (bits.read(11)? != 0x2b7 || bits.read(5)? != 5 || bits.read(1)? != 0)
    {
        return Err(Error::UnsupportedConfig);
    }
    let padding = data.len() * 8 - bits.pos;
    if padding > 7 || bits.read(padding)? != 0 {
        return Err(Error::InvalidConfig);
    }
    Ok(AacConfig {
        sample_rate,
        channels,
        asc: data.to_vec(),
    })
}

fn parameter<'a>(data: &mut &'a [u8], kind: u8) -> Result<&'a [u8], Error> {
    let [hi, lo, tail @ ..] = *data else {
        return Err(Error::InvalidConfig);
    };
    let size = usize::from(u16::from_be_bytes([*hi, *lo]));
    let (nal, rest) = tail.split_at_checked(size).ok_or(Error::InvalidConfig)?;
    if nal.len() < 2 || nal[0] & 0x9f != kind || nal[0] & 0x60 == 0 {
        return Err(Error::InvalidConfig);
    }
    *data = rest;
    Ok(nal)
}

/// 调用方已跳过 AVC 或 HEVC 的 NAL 头。仅用于有单独长度上限的参数集。
fn rbsp(payload: &[u8]) -> Result<Vec<u8>, Error> {
    let mut raw = Vec::with_capacity(payload.len());
    let mut zeros = 0;
    for (i, &byte) in payload.iter().enumerate() {
        if zeros == 2 && byte == 3 {
            if payload.get(i + 1).is_none_or(|&next| next > 3) {
                return Err(Error::InvalidConfig);
            }
            zeros = 0;
            continue;
        }
        if zeros == 2 && byte <= 2 {
            return Err(Error::InvalidConfig);
        }
        zeros = if byte == 0 { zeros + 1 } else { 0 };
        raw.push(byte);
    }
    Ok(raw)
}

fn dimensions(sps: &[u8], pps: &[u8], profile: u8) -> Result<(u32, u32), Error> {
    let sps_data = rbsp(&sps[1..])?;
    let mut bits = Bits::new(sps_data.get(3..).ok_or(Error::InvalidConfig)?);
    let sps_id = bits.ue()?;
    let pps_data = rbsp(&pps[1..])?;
    let mut pic = Bits::new(&pps_data);
    if sps_id > 31 || pic.ue()? > 255 || pic.ue()? != sps_id {
        return Err(Error::InvalidConfig);
    }
    pic.read(2)?;
    if pic.ue()? != 0 {
        return Err(Error::UnsupportedConfig);
    }
    if profile == 100 {
        if bits.ue()? != 1 || bits.ue()? != 0 || bits.ue()? != 0 {
            return Err(Error::UnsupportedConfig);
        }
        bits.read(1)?;
        if bits.read(1)? != 0 {
            return Err(Error::UnsupportedConfig);
        }
    }
    if bits.ue()? > 12 {
        return Err(Error::InvalidConfig);
    }
    match bits.ue()? {
        0 if bits.ue()? <= 12 => {}
        1 => {
            bits.read(1)?;
            // 有符号 Exp-Golomb 字段仅需跳过，不参与尺寸计算。
            bits.ue()?;
            bits.ue()?;
            let cycle = bits.ue()?;
            if cycle > 255 {
                return Err(Error::InvalidConfig);
            }
            for _ in 0..cycle {
                bits.ue()?;
            }
        }
        2 => {}
        _ => return Err(Error::InvalidConfig),
    }
    bits.ue()?;
    bits.read(1)?;
    let width_blocks = bits.ue()? + 1;
    let height_blocks = bits.ue()? + 1;
    let frame_factor = 2 - bits.read(1)?;
    if width_blocks > 256 || height_blocks > 256 / frame_factor {
        return Err(Error::UnsupportedConfig);
    }
    if frame_factor == 2 {
        bits.read(1)?;
    }
    bits.read(1)?;
    let (mut width, mut height) = (16 * width_blocks, 16 * height_blocks * frame_factor);
    if bits.read(1)? != 0 {
        let mut crop = |dimension: u32, unit: u32| -> Result<u32, Error> {
            let left = bits.ue()?;
            let right = bits.ue()?;
            if left >= dimension || right >= dimension || (left + right) * unit >= dimension {
                return Err(Error::InvalidConfig);
            }
            Ok(dimension - (left + right) * unit)
        };
        width = crop(width, 2)?;
        height = crop(height, 2 * frame_factor)?;
    }
    bits.read(1)?; // vui_parameters_present_flag。后续 VUI 仍留在原始 SPS 交给解码器。
    Ok((width, height))
}

pub(super) fn avc(data: &[u8]) -> Result<AvcConfig, Error> {
    if data.len() > MAX_CONFIG_BYTES {
        return Err(Error::SizeLimit);
    }
    let [1, profile, constraints, level, length, count, rest @ ..] = data else {
        return Err(Error::InvalidConfig);
    };
    let mut rest = rest;
    if length & 0xfc != 0xfc || count & 0xe0 != 0xe0 || length & 3 == 2 {
        return Err(Error::InvalidConfig);
    }
    if !matches!(*profile, 66 | 77 | 100) || count & 31 != 1 {
        return Err(Error::UnsupportedConfig);
    }
    let sps = parameter(&mut rest, 7)?;
    if sps.get(1..4) != Some(&[*profile, *constraints, *level]) {
        return Err(Error::InvalidConfig);
    }
    let [1, tail @ ..] = rest else {
        return Err(Error::UnsupportedConfig);
    };
    rest = tail;
    let pps = parameter(&mut rest, 8)?;
    // 部分直播封装器将 High Profile 扩展中的 chroma_format 留为 0。
    // 只下发 SPS/PPS，后续 dimensions 仍要求 SPS 明确声明 8 位 4:2:0。
    if !rest.is_empty() && (*profile != 100 || !matches!(rest, [0xfc | 0xfd, 0xf8, 0xf8, 0])) {
        return Err(Error::UnsupportedConfig);
    }
    let (width, height) = dimensions(sps, pps, *profile)?;
    Ok(AvcConfig {
        profile: *profile,
        level: *level,
        width,
        height,
        nal_length_size: (length & 3) + 1,
        sps: [START, sps].concat(),
        pps: [START, pps].concat(),
    })
}

impl AvcConfig {
    pub(super) fn annex_b(
        &self,
        data: &[u8],
        keyframe: bool,
        cancel: &Cancellation,
    ) -> Result<Vec<u8>, Error> {
        annex_b(data, self.nal_length_size, cancel, |nal| {
            if nal.len() < 2 || nal[0] & 0x80 != 0 {
                return Err(Error::InvalidSample);
            }
            match nal[0] & 31 {
                1 | 5 => {
                    let idr = nal[0] & 31 == 5;
                    if keyframe != idr || (idr && nal[0] & 0x60 == 0) {
                        return Err(Error::InvalidKeyframe);
                    }
                    return Ok(true);
                }
                7 if nal == &self.sps[4..] => {}
                8 if nal == &self.pps[4..] => {}
                6 | 9..=12 => {}
                _ => return Err(Error::UnsupportedConfig),
            }
            Ok(false)
        })
    }
}

/// validate 校验每个 NAL，返回是否含图像切片。两种编码共用同一组内存和取消边界。
fn annex_b(
    mut data: &[u8],
    length_size: u8,
    cancel: &Cancellation,
    mut validate: impl FnMut(&[u8]) -> Result<bool, Error>,
) -> Result<Vec<u8>, Error> {
    let prefix = usize::from(length_size);
    let possible = (data.len() / (prefix + 2)).min(MAX_NALS);
    let capacity = (data.len() + (4 - prefix) * possible).min(MAX_VIDEO_BYTES);
    let mut result = Vec::with_capacity(capacity);
    let mut vcl = false;
    let mut units = 0;
    while !data.is_empty() {
        cancel.check()?;
        units += 1;
        if units > MAX_NALS {
            return Err(Error::SizeLimit);
        }
        let (length, tail) = data.split_at_checked(prefix).ok_or(Error::InvalidSample)?;
        let size = length
            .iter()
            .fold(0usize, |n, &byte| (n << 8) | usize::from(byte));
        let (nal, tail) = tail.split_at_checked(size).ok_or(Error::InvalidSample)?;
        if result.len() + 4 + size > MAX_VIDEO_BYTES {
            return Err(Error::SizeLimit);
        }
        vcl |= validate(nal)?;
        result.extend_from_slice(START);
        for chunk in nal.chunks(super::COPY_STEP) {
            cancel.check()?;
            result.extend_from_slice(chunk);
        }
        data = tail;
    }
    if !vcl {
        return Err(Error::InvalidSample);
    }
    Ok(result)
}
