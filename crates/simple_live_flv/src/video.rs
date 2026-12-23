use super::{
    Arc, AvcConfig, Cancellation, Error, Event, HevcConfig, MAX_SCRIPT_BYTES, Sample, Streams,
    Track, codec,
};

#[derive(PartialEq, Eq)]
pub(super) enum Config {
    Avc(Arc<AvcConfig>),
    Hevc(Arc<HevcConfig>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Codec {
    Avc,
    Hevc,
}

impl Config {
    fn codec(&self) -> Codec {
        match self {
            Self::Avc(_) => Codec::Avc,
            Self::Hevc(_) => Codec::Hevc,
        }
    }

    fn event(&self, id: u64) -> Event {
        match self {
            Self::Avc(c) => Event::AvcConfig {
                id,
                config: c.clone(),
            },
            Self::Hevc(c) => Event::HevcConfig {
                id,
                config: c.clone(),
            },
        }
    }
}

enum Packet<'a> {
    Start(Codec, &'a [u8]),
    Frame(Codec, bool, i32, &'a [u8]),
    End(Codec),
    Metadata,
}

fn packet(data: &[u8]) -> Result<Packet<'_>, Error> {
    // 传统 FLV 的 FrameType 5 只有一个命令字节（开始或结束定位），没有视频包头。
    // 上层已经校验标签边界和 PreviousTagSize。命令不改变解码参数或时间轴。
    if matches!(data, [0x57 | 0x5c, 0 | 1]) {
        return Ok(Packet::Metadata);
    }
    let [format, a, b, c, d, body @ ..] = data else {
        return Err(Error::InvalidTag);
    };
    let enhanced = format & 0x80 != 0;
    let frame_type = (format >> 4) & 7;
    let (codec, kind, cts, payload) = if enhanced {
        let codec = match &data[1..5] {
            b"avc1" => Codec::Avc,
            b"hvc1" => Codec::Hevc,
            _ => return Err(Error::UnsupportedCodec),
        };
        match format & 15 {
            // SequenceStart、SequenceEnd 与 CodedFramesX 均省去合成时间。
            kind @ (0 | 2) => (codec, kind, [0; 3], body),
            1 => {
                let [a, b, c, rest @ ..] = body else {
                    return Err(Error::InvalidTag);
                };
                (codec, 1, [*a, *b, *c], rest)
            }
            3 => (codec, 1, [0; 3], body),
            4 if !body.is_empty() => {
                // 元数据包忽略 FrameType。这里只跳过完整且有界的标签。
                if body.len() > MAX_SCRIPT_BYTES {
                    return Err(Error::SizeLimit);
                }
                return Ok(Packet::Metadata);
            }
            4 => return Err(Error::InvalidTag),
            _ => return Err(Error::UnsupportedConfig),
        }
    } else {
        let codec = match format & 15 {
            7 => Codec::Avc,
            12 => Codec::Hevc,
            _ => return Err(Error::UnsupportedCodec),
        };
        (codec, *a, [*b, *c, *d], body)
    };
    let key = match frame_type {
        1 => true,
        2 => false,
        _ => return Err(Error::InvalidTag),
    };
    let [hi, mid, lo] = cts;
    let offset = i32::from_be_bytes([if hi & 0x80 != 0 { 255 } else { 0 }, hi, mid, lo]);
    match kind {
        0 if key && offset == 0 => Ok(Packet::Start(codec, payload)),
        1 => Ok(Packet::Frame(codec, key, offset, payload)),
        2 if payload.is_empty() && offset == 0 => Ok(Packet::End(codec)),
        _ => Err(Error::InvalidTag),
    }
}

impl Streams {
    fn active_video(&self, codec: Codec) -> Result<&Config, Error> {
        self.video
            .as_ref()
            .filter(|c| c.codec() == codec)
            .ok_or(Error::MissingConfig)
    }

    pub(super) fn video(
        &mut self,
        data: &[u8],
        raw: u32,
        cancel: &Cancellation,
    ) -> Result<Option<Event>, Error> {
        match packet(data)? {
            Packet::Start(codec, payload) => {
                let config = match codec {
                    Codec::Avc => Config::Avc(Arc::new(codec::avc(payload)?)),
                    Codec::Hevc => Config::Hevc(Arc::new(codec::hevc(payload)?)),
                };
                if self.video.as_ref() == Some(&config) {
                    return Ok(None);
                }
                self.video_id = self.video_id.checked_add(1).ok_or(Error::SizeLimit)?;
                let event = config.event(self.video_id);
                self.video = Some(config);
                self.need_keyframe = true;
                Ok(Some(event))
            }
            Packet::Frame(codec, keyframe, composition, payload) => {
                let data = match self.active_video(codec)? {
                    Config::Avc(c) => c.annex_b(payload, keyframe, cancel)?,
                    Config::Hevc(c) => c.annex_b(payload, keyframe, cancel)?,
                };
                let (dts_ms, reset) = self.clock.advance(Track::Video, raw)?;
                self.need_keyframe |= reset;
                if self.need_keyframe && !keyframe {
                    return Ok(None);
                }
                self.need_keyframe = false;
                Ok(Some(Event::Sample(Sample {
                    track: Track::Video,
                    config_id: self.video_id,
                    timeline: self.clock.id,
                    dts_ms,
                    pts_ms: dts_ms
                        .checked_add(i64::from(composition))
                        .ok_or(Error::TimestampOverflow)?,
                    keyframe,
                    data,
                })))
            }
            Packet::End(codec) => {
                self.active_video(codec)?;
                self.video = None;
                Ok(Some(Event::VideoEnd))
            }
            Packet::Metadata => Ok(None),
        }
    }
}
