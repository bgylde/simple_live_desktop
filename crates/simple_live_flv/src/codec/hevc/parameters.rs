//! 校验单层 HEVC 参数集的关联与有界语法。未知扩展交给兼容后端。
use super::{Bits, Error};

pub(super) struct Video {
    id: u32,
    pub(super) temporal_layers: u8,
    nested: u32,
}

fn trailing(bits: &mut Bits<'_>) -> Result<(), Error> {
    if bits.read(1)? != 1 {
        return Err(Error::InvalidConfig);
    }
    let padding = bits.data.len() * 8 - bits.pos;
    if padding > 7 || bits.read(padding)? != 0 {
        return Err(Error::InvalidConfig);
    }
    Ok(())
}

/// 只接受 VPS、SPS、hvcC 共享同一个 general_profile_tier_level 的配置。
fn profile(bits: &mut Bits<'_>, header: &[u8], layers: u8) -> Result<(), Error> {
    for &byte in &header[1..13] {
        if bits.read(8)? != u32::from(byte) {
            return Err(Error::InvalidConfig);
        }
    }
    if layers > 1 {
        let flags = bits.read(2 * usize::from(layers - 1))?;
        if bits.read(2 * usize::from(9 - layers))? != 0 {
            return Err(Error::InvalidConfig);
        }
        if flags != 0 {
            return Err(Error::UnsupportedConfig);
        }
    }
    Ok(())
}

fn ordering(bits: &mut Bits<'_>, layers: u8) -> Result<(), Error> {
    let entries = if bits.read(1)? == 0 { 1 } else { layers };
    for _ in 0..entries {
        let max_buffer_minus_one = bits.ue()?;
        if max_buffer_minus_one > 15 || bits.ue()? > max_buffer_minus_one {
            return Err(Error::InvalidConfig);
        }
        bits.ue()?; // max_latency_increase_plus1
    }
    Ok(())
}

pub(super) fn video(header: &[u8], data: &[u8]) -> Result<Video, Error> {
    let mut bits = Bits::new(data);
    let id = bits.read(4)?;
    if bits.read(2)? != 3 || bits.read(6)? != 0 {
        return Err(Error::UnsupportedConfig);
    }
    let temporal_layers = bits.read(3)? as u8 + 1;
    let nested = bits.read(1)?;
    let declared = (header[21] >> 3) & 7;
    if temporal_layers > 7
        || (temporal_layers == 1 && nested == 0)
        || (declared != 0 && declared != temporal_layers)
        || (header[21] & 4 != 0 && nested == 0)
        || bits.read(16)? != 0xffff
    {
        return Err(Error::InvalidConfig);
    }
    profile(&mut bits, header, temporal_layers)?;
    ordering(&mut bits, temporal_layers)?;
    // max_layer_id、额外层集、VPS 时钟及扩展。
    if bits.read(6)? != 0 || bits.ue()? != 0 || bits.read(2)? != 0 {
        return Err(Error::UnsupportedConfig);
    }
    trailing(&mut bits)?;
    Ok(Video {
        id,
        temporal_layers,
        nested,
    })
}

fn crop(bits: &mut Bits<'_>, dimension: u32) -> Result<u32, Error> {
    // 4:2:0 在两个方向均以两个亮度采样点为单位。先限定偏移，再进行乘法。
    let near = bits.ue()?;
    let far = bits.ue()?;
    if near >= dimension || far >= dimension || (near + far) * 2 >= dimension {
        return Err(Error::InvalidConfig);
    }
    Ok(dimension - (near + far) * 2)
}

pub(super) fn sequence(header: &[u8], vps: &Video, data: &[u8]) -> Result<(u32, u32, u32), Error> {
    let mut bits = Bits::new(data);
    if bits.read(4)? != vps.id
        || bits.read(3)? + 1 != u32::from(vps.temporal_layers)
        || bits.read(1)? != vps.nested
    {
        return Err(Error::InvalidConfig);
    }
    profile(&mut bits, header, vps.temporal_layers)?;
    let id = bits.ue()?;
    if id > 15 || bits.ue()? != 1 {
        return Err(Error::InvalidConfig);
    }
    let width = bits.ue()?;
    let height = bits.ue()?;
    if width > 4096 || height > 4096 {
        return Err(Error::UnsupportedConfig);
    }
    let visible = if bits.read(1)? != 0 {
        (crop(&mut bits, width)?, crop(&mut bits, height)?)
    } else {
        (width, height)
    };
    if bits.ue()? != u32::from(header[17] & 7)
        || bits.ue()? != u32::from(header[18] & 7)
        || bits.ue()? > 12
    {
        return Err(Error::InvalidConfig);
    }
    ordering(&mut bits, vps.temporal_layers)?;
    let min_block = bits.ue()? + 3;
    let block_delta = bits.ue()?;
    let min_transform = bits.ue()? + 2;
    let transform_delta = bits.ue()?;
    if min_block > 6 || block_delta > 3 || min_transform >= min_block || transform_delta > 3 {
        return Err(Error::InvalidConfig);
    }
    let max_block = min_block + block_delta;
    if !(4..=6).contains(&max_block)
        || width == 0
        || height == 0
        || !width.is_multiple_of(1 << min_block)
        || !height.is_multiple_of(1 << min_block)
        || min_transform + transform_delta > max_block.min(5)
        || bits.ue()? > max_block - min_transform
        || bits.ue()? > max_block - min_transform
    {
        return Err(Error::InvalidConfig);
    }
    if bits.read(1)? != 0 && bits.read(1)? != 0 {
        return Err(Error::UnsupportedConfig); // 自定义缩放矩阵
    }
    bits.read(2)?; // AMP、SAO
    if bits.read(1)? != 0 || bits.ue()? != 0 || bits.read(1)? != 0 {
        return Err(Error::UnsupportedConfig); // PCM、SPS 内显式短期与长期参考图像集
    }
    bits.read(2)?; // temporal_mvp、strong_intra_smoothing
    if bits.read(1)? != 0 {
        vui(&mut bits)?;
    }
    if bits.read(1)? != 0 {
        return Err(Error::UnsupportedConfig);
    }
    trailing(&mut bits)?;
    Ok((id, visible.0, visible.1))
}

fn vui(bits: &mut Bits<'_>) -> Result<(), Error> {
    if bits.read(1)? != 0 && bits.read(8)? == 255 {
        bits.read(32)?; // 扩展采样点宽高比
    }
    if bits.read(1)? != 0 {
        bits.read(1)?; // overscan
    }
    if bits.read(1)? != 0 {
        bits.read(4)?;
        if bits.read(1)? != 0 {
            bits.read(24)?; // 色彩描述
        }
    }
    if bits.read(1)? != 0 {
        bits.ue()?;
        bits.ue()?;
    }
    bits.read(3)?;
    if bits.read(1)? != 0 {
        for _ in 0..4 {
            bits.ue()?; // 默认显示窗口，不覆盖 SPS conformance_window
        }
    }
    if bits.read(1)? != 0 {
        if bits.read(32)? == 0 || bits.read(32)? == 0 {
            return Err(Error::InvalidConfig);
        }
        if bits.read(1)? != 0 {
            bits.ue()?;
        }
        if bits.read(1)? != 0 {
            return Err(Error::UnsupportedConfig); // HRD
        }
    }
    if bits.read(1)? != 0 {
        bits.read(3)?;
        for _ in 0..5 {
            bits.ue()?;
        }
    }
    Ok(())
}

pub(super) fn picture(sps_id: u32, data: &[u8]) -> Result<u32, Error> {
    let mut bits = Bits::new(data);
    let id = bits.ue()?;
    if id > 63 || bits.ue()? != sps_id {
        return Err(Error::InvalidConfig);
    }
    bits.read(7)?; // 切片标志、额外头位数、sign_data_hiding、cabac_init
    if bits.ue()? > 14 || bits.ue()? > 14 {
        return Err(Error::InvalidConfig);
    }
    bits.ue()?; // 有符号 init_qp_minus26 只跳过
    bits.read(2)?;
    if bits.read(1)? != 0 {
        bits.ue()?;
    }
    if bits.ue()? > 24 || bits.ue()? > 24 {
        return Err(Error::InvalidConfig); // 色度量化偏移，绝对值至多 12
    }
    bits.read(4)?;
    if bits.read(1)? != 0 {
        return Err(Error::UnsupportedConfig); // tiles
    }
    bits.read(2)?; // 熵编码同步、跨切片滤波
    if bits.read(1)? != 0 {
        bits.read(1)?;
        if bits.read(1)? == 0 && (bits.ue()? > 12 || bits.ue()? > 12) {
            return Err(Error::InvalidConfig);
        }
    }
    if bits.read(1)? != 0 {
        return Err(Error::UnsupportedConfig); // 自定义缩放矩阵
    }
    bits.read(1)?;
    if bits.ue()? > 4 {
        return Err(Error::InvalidConfig);
    }
    bits.read(1)?;
    if bits.read(1)? != 0 {
        return Err(Error::UnsupportedConfig);
    }
    trailing(&mut bits)?;
    Ok(id)
}
