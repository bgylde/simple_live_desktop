//! 仅解析完整的 HLS 快照。结果含临时地址，禁止派生 Debug 或拼进错误信息。
//! URI 保留原文，由请求层相对清单地址解析并逐次检查来源和权限。
use crate::NetError;
use std::cmp::Reverse;

const INVALID: NetError = NetError::new("invalid_input", None);
const UNSUPPORTED: NetError = NetError::new("unsupported_codec", None);
const MAX_BYTES: usize = 512 * 1024;
const MAX_LINE: usize = 8192;
const MAX_URI: usize = 4096;
const MAX_VARIANTS: usize = 128;
const MAX_SEGMENTS: usize = 2048;
const MAX_DURATION_MS: u64 = 120_000;
const MAX_RANGE: u64 = 16 * 1024 * 1024;
const MAX_INIT: u64 = 2 * 1024 * 1024;

pub(super) enum Playlist {
    Master(Vec<Variant>),
    Media(Media),
}

pub(super) struct Variant {
    pub(super) uri: String,
    pub(super) bandwidth: u64,
}

pub(super) struct Media {
    pub(super) sequence: u64,
    pub(super) target_ms: u64,
    pub(super) ended: bool,
    pub(super) segments: Vec<Segment>,
}

pub(super) struct Segment {
    pub(super) uri: String,
    pub(super) duration_ms: u64,
    pub(super) init: Option<Resource>,
    pub(super) range: Option<ByteRange>,
    pub(super) timeline: u64,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Resource {
    pub(super) uri: String,
    pub(super) range: Option<ByteRange>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct ByteRange {
    pub(super) offset: u64,
    pub(super) len: u64,
}

fn number(s: &str) -> Result<u64, NetError> {
    if s.len() > 20 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err(INVALID);
    }
    s.parse().map_err(|_| INVALID)
}

fn uri(s: &str) -> Result<&str, NetError> {
    if s.is_empty()
        || s.len() > MAX_URI
        || s.contains(['"', '\\'])
        || s.contains("{$")
        || s.chars().any(char::is_whitespace)
    {
        return Err(INVALID);
    }
    Ok(s)
}

/// 属性值可以包含逗号，例如 CODECS 和带查询串的初始化地址。重复键一律拒绝。
struct Attrs<'a>(Vec<(&'a str, &'a str, bool)>);

impl<'a> Attrs<'a> {
    fn parse(mut raw: &'a str) -> Result<Self, NetError> {
        let mut attrs = Self(Vec::new());
        loop {
            let (key, rest) = raw.split_once('=').ok_or(INVALID)?;
            if key.is_empty()
                || attrs.0.len() == 32
                || !key
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'-')
                || attrs.0.iter().any(|(name, _, _)| *name == key)
            {
                return Err(INVALID);
            }
            let quoted = rest.starts_with('"');
            let (value, tail) = if let Some(s) = rest.strip_prefix('"') {
                s.split_once('"').ok_or(INVALID)?
            } else {
                let (value, tail) = rest.split_at(rest.find(',').unwrap_or(rest.len()));
                if value.is_empty() || value.contains('"') || value.chars().any(char::is_whitespace)
                {
                    return Err(INVALID);
                }
                (value, tail)
            };
            attrs.0.push((key, value, quoted));
            if tail.is_empty() {
                return Ok(attrs);
            }
            raw = tail.strip_prefix(',').ok_or(INVALID)?;
        }
    }

    fn get(&self, name: &str, quoted: bool) -> Result<Option<&'a str>, NetError> {
        match self.0.iter().find(|(k, _, _)| *k == name) {
            Some((_, value, q)) if *q == quoted && !value.is_empty() => Ok(Some(value)),
            Some(_) => Err(INVALID),
            None => Ok(None),
        }
    }
}

pub(super) fn parse(bytes: &[u8]) -> Result<Playlist, NetError> {
    if bytes.len() > MAX_BYTES {
        return Err(INVALID);
    }
    let mut lines = std::str::from_utf8(bytes).map_err(|_| INVALID)?.lines();
    if lines.next() != Some("#EXTM3U") {
        return Err(INVALID);
    }
    let mut is_master = false;
    let mut version = None;
    for line in lines.clone() {
        if line.len() > MAX_LINE || line.chars().any(char::is_control) {
            return Err(INVALID);
        }
        if let Some(value) = line.strip_prefix("#EXT-X-VERSION:") {
            let n = number(value)?;
            if n == 0 || version.replace(n).is_some() {
                return Err(INVALID);
            }
            if n > 7 {
                return Err(UNSUPPORTED);
            }
        }
        is_master |= line.starts_with("#EXT-X-STREAM-INF:");
    }
    let records = lines.filter(|line| {
        !line.is_empty()
            && (!line.starts_with('#') || line.starts_with("#EXT"))
            && !line.starts_with("#EXT-X-VERSION:")
            && *line != "#EXT-X-INDEPENDENT-SEGMENTS"
    });
    if is_master {
        master(records).map(Playlist::Master)
    } else {
        media(records).map(Playlist::Media)
    }
}

/// 兼容声明完整的复用流，缺少 CODECS 时让解封装器核验。
/// 已明确只含音频、未知编码或分离视频的档位不能作为自动回退目标。
fn codec_rank(codecs: Option<&str>) -> Option<u8> {
    let Some(raw) = codecs else { return Some(4) };
    let mut video = None;
    let mut audio = false;
    for codec in raw.split(',') {
        let codec = codec.trim().to_ascii_lowercase();
        let family = codec.split('.').next()?;
        let rank = match family {
            "avc1" | "avc3" | "avc" | "h264" => 0,
            "hev1" | "hvc1" | "hevc" | "h265" => 1,
            "aac" | "mp4a"
                if matches!(
                    codec.as_str(),
                    "aac" | "mp4a.40.1" | "mp4a.40.2" | "mp4a.40.5" | "mp4a.40.29"
                ) =>
            {
                audio = true;
                continue;
            }
            _ => return None,
        };
        if video.replace(rank).is_some_and(|old| old != rank) {
            return None;
        }
    }
    Some(video? + if audio { 0 } else { 2 })
}

fn master<'a>(records: impl Iterator<Item = &'a str>) -> Result<Vec<Variant>, NetError> {
    let mut groups = Vec::new();
    let mut candidates = Vec::new();
    let mut pending = None;
    let mut count = 0;
    for record in records {
        if let Some(raw) = pending.take() {
            if record.starts_with('#') {
                return Err(INVALID);
            }
            let address = uri(record)?;
            let attrs = Attrs::parse(raw)?;
            let bandwidth = number(attrs.get("BANDWIDTH", false)?.ok_or(INVALID)?)?;
            if bandwidth == 0 {
                return Err(INVALID);
            }
            if let Some(rank) = codec_rank(attrs.get("CODECS", true)?)
                && attrs.get("VIDEO", true)?.is_none()
            {
                let variant = Variant {
                    uri: address.to_owned(),
                    bandwidth,
                };
                candidates.push((rank, variant, attrs.get("AUDIO", true)?));
            }
        } else if let Some(raw) = record.strip_prefix("#EXT-X-STREAM-INF:") {
            count += 1;
            if count > MAX_VARIANTS {
                return Err(INVALID);
            }
            pending = Some(raw);
        } else if let Some(raw) = record.strip_prefix("#EXT-X-MEDIA:") {
            let attrs = Attrs::parse(raw)?;
            match attrs.get("TYPE", false)?.ok_or(INVALID)? {
                "AUDIO" => {
                    if groups.len() == MAX_VARIANTS {
                        return Err(INVALID);
                    }
                    let name = attrs.get("GROUP-ID", true)?.ok_or(INVALID)?;
                    groups.push((name, attrs.get("URI", true)?.is_none()));
                }
                "VIDEO" | "SUBTITLES" | "CLOSED-CAPTIONS" => (),
                _ => return Err(UNSUPPORTED),
            }
        } else if record.starts_with("#EXT-X-I-FRAME-STREAM-INF:")
            || record.starts_with("#EXT-X-SESSION-DATA:")
        {
            // 不打开预览帧、字幕或会话元数据的外部地址。
        } else {
            return Err(if record.starts_with("#EXT-X-") {
                UNSUPPORTED
            } else {
                INVALID
            });
        }
    }
    if pending.is_some() {
        return Err(INVALID);
    }
    // 声明允许出现在引用之后。只有包含内嵌音轨的组才可在单连接中使用。
    candidates.retain(|(_, _, audio)| audio.is_none_or(|name| groups.contains(&(name, true))));
    if candidates.is_empty() {
        return Err(UNSUPPORTED);
    }
    candidates.sort_by_key(|(rank, variant, _)| (*rank, Reverse(variant.bandwidth)));
    Ok(candidates
        .into_iter()
        .map(|(_, variant, _)| variant)
        .collect())
}

/// 十进制秒按最近毫秒取整，不接受非有限数、指数或负数。
fn duration(raw: &str) -> Result<u64, NetError> {
    let value = raw.split_once(',').map_or(raw, |(v, _)| v);
    let (seconds, fraction) = match value.split_once('.') {
        Some((_, "")) => return Err(INVALID),
        Some(pair) => pair,
        None => (value, ""),
    };
    let seconds = number(seconds)?;
    if seconds > MAX_DURATION_MS / 1000
        || fraction.len() > 20
        || !fraction.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(INVALID);
    }
    let mut digits = fraction.bytes().map(|b| u64::from(b - b'0'));
    let mut ms = seconds;
    for _ in 0..3 {
        ms = ms * 10 + digits.next().unwrap_or(0);
    }
    ms += u64::from(digits.next().is_some_and(|n| n >= 5));
    if !(1..=MAX_DURATION_MS).contains(&ms) {
        return Err(INVALID);
    }
    Ok(ms)
}

fn byte_range(raw: &str, previous: Option<ByteRange>, limit: u64) -> Result<ByteRange, NetError> {
    let (len, offset) = match raw.split_once('@') {
        Some((n, start)) => (number(n)?, number(start)?),
        None => {
            let prev = previous.ok_or(INVALID)?;
            (
                number(raw)?,
                prev.offset.checked_add(prev.len).ok_or(INVALID)?,
            )
        }
    };
    if !(1..=limit).contains(&len) || offset.checked_add(len).is_none() {
        return Err(INVALID);
    }
    Ok(ByteRange { offset, len })
}

fn init_resource(raw: &str) -> Result<Resource, NetError> {
    let attrs = Attrs::parse(raw)?;
    let address = uri(attrs.get("URI", true)?.ok_or(INVALID)?)?;
    let range = attrs
        .get("BYTERANGE", true)?
        .map(|s| byte_range(s, None, MAX_INIT))
        .transpose()?;
    Ok(Resource {
        uri: address.to_owned(),
        range,
    })
}

fn media<'a>(records: impl Iterator<Item = &'a str>) -> Result<Media, NetError> {
    let mut target = None;
    let mut sequence = None;
    let mut discontinuity_sequence: Option<u64> = None;
    let mut playlist_type = None;
    let mut ended = false;
    let mut segments: Vec<Segment> = Vec::new();
    let mut init: Option<Resource> = None;
    let mut init_bytes = 0;
    let mut discontinuity = false;
    let mut pending_duration = None;
    let mut pending_range = None;
    for record in records {
        if ended {
            return Err(INVALID);
        }
        if !record.starts_with('#') {
            if segments.len() >= MAX_SEGMENTS {
                return Err(INVALID);
            }
            let address = uri(record)?;
            let duration_ms = pending_duration.take().ok_or(INVALID)?;
            // 只有紧邻的同资源分片才能省略偏移，不能跨 URI 或整文件推算。
            let previous = segments
                .last()
                .filter(|p| p.uri == address)
                .and_then(|p| p.range);
            let range = pending_range
                .take()
                .map(|s| byte_range(s, previous, MAX_RANGE))
                .transpose()?;
            // 每个分片持有自己的初始化信息，限制短清单重复引用长 MAP 时的内存放大。
            init_bytes += init.as_ref().map_or(0, |v| v.uri.len());
            if init_bytes > MAX_BYTES {
                return Err(INVALID);
            }
            if std::mem::take(&mut discontinuity) {
                discontinuity_sequence = Some(
                    discontinuity_sequence
                        .unwrap_or(0)
                        .checked_add(1)
                        .ok_or(INVALID)?,
                );
            }
            segments.push(Segment {
                uri: address.to_owned(),
                duration_ms,
                init: init.clone(),
                range,
                timeline: discontinuity_sequence.unwrap_or(0),
            });
            continue;
        }
        let (tag, value) = record.split_once(':').unwrap_or((record, ""));
        match tag {
            "#EXT-X-TARGETDURATION" => {
                let seconds = number(value)?;
                if !(1..=MAX_DURATION_MS / 1000).contains(&seconds)
                    || target.replace(seconds * 1000).is_some()
                {
                    return Err(INVALID);
                }
            }
            "#EXT-X-MEDIA-SEQUENCE" => {
                if !segments.is_empty() || sequence.replace(number(value)?).is_some() {
                    return Err(INVALID);
                }
            }
            "#EXT-X-DISCONTINUITY-SEQUENCE" => {
                if !segments.is_empty()
                    || discontinuity
                    || discontinuity_sequence.replace(number(value)?).is_some()
                {
                    return Err(INVALID);
                }
            }
            "#EXT-X-PLAYLIST-TYPE" => {
                if !matches!(value, "EVENT" | "VOD") || playlist_type.replace(value).is_some() {
                    return Err(INVALID);
                }
            }
            "#EXTINF" => {
                if pending_duration.replace(duration(value)?).is_some() {
                    return Err(INVALID);
                }
            }
            "#EXT-X-BYTERANGE" => {
                if pending_range.replace(value).is_some() {
                    return Err(INVALID);
                }
            }
            "#EXT-X-MAP" => init = Some(init_resource(value)?),
            "#EXT-X-DISCONTINUITY" if tag == record && !discontinuity => discontinuity = true,
            "#EXT-X-ENDLIST" if tag == record => ended = true,
            "#EXT-X-KEY" if value == "METHOD=NONE" => (),
            "#EXT-X-ALLOW-CACHE" if matches!(value, "YES" | "NO") => (),
            "#EXT-X-PROGRAM-DATE-TIME" | "#EXT-X-DATERANGE" if !value.is_empty() => (),
            // 不请求密钥、独立音轨、部分分片、增量清单或未实现特性引用的任何资源。
            _ if tag.starts_with("#EXT-X-") => return Err(UNSUPPORTED),
            _ => return Err(INVALID),
        }
    }
    let sequence = sequence.unwrap_or(0);
    let target_ms = target.ok_or(INVALID)?;
    if segments.is_empty()
        || discontinuity
        || pending_duration.is_some()
        || pending_range.is_some()
        || sequence.checked_add(segments.len() as u64).is_none()
        || (playlist_type == Some("VOD") && !ended)
        || segments.iter().any(|s| s.duration_ms >= target_ms + 500)
    {
        return Err(INVALID);
    }
    Ok(Media {
        sequence,
        target_ms,
        ended,
        segments,
    })
}

#[cfg(test)]
mod tests;
