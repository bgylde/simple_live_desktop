//! 统一增量解封装器（FLV / MPEG-TS / fMP4），向 C++ OH_VideoDecoder/OH_AudioCodec
//! 统一输出 4 字节 Annex-B 视频帧与裸 AAC 帧 + AudioSpecificConfig。
use simple_live_ffi::{LiveError, StreamReader};
use simple_live_flv::{
    Demuxer as FlvDemuxer, Event as FlvEvent, TIMESCALE as FLV_TIMESCALE, Track,
};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

pub const EVENT_NONE: i32 = 0;
pub const EVENT_HEADER: i32 = 1;
pub const EVENT_VIDEO_CONFIG: i32 = 2;
pub const EVENT_AUDIO_CONFIG: i32 = 3;
pub const EVENT_VIDEO_SAMPLE: i32 = 4;
pub const EVENT_AUDIO_SAMPLE: i32 = 5;
pub const EVENT_VIDEO_END: i32 = 6;
pub const EVENT_EOF: i32 = 7;
pub const EVENT_ERROR: i32 = 8;

pub const CODEC_UNKNOWN: i32 = 0;
pub const CODEC_AVC: i32 = 1;
pub const CODEC_HEVC: i32 = 2;

pub const CONTAINER_UNKNOWN: i32 = 0;
pub const CONTAINER_FLV: i32 = 1;
pub const CONTAINER_MPEGTS: i32 = 2;
pub const CONTAINER_FMP4: i32 = 3;

const US_PER_FLV_TICK: i64 = 1_000_000 / FLV_TIMESCALE as i64;
const ADTS_RATES: [u32; 13] = [
    96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350,
];
const MAX_PES_BYTES: usize = 4 * 1024 * 1024;
const MAX_MP4_BOX_BYTES: u64 = 64 * 1024 * 1024;
const TS_PACKET_SIZE: usize = 188;
const TS_PTS_MOD: i64 = 1 << 33;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaEvent {
    Header {
        has_audio: bool,
        has_video: bool,
        container: &'static str,
    },
    VideoConfig {
        codec: i32,
        config_id: i64,
        width: i32,
        height: i32,
        bit_depth: i32,
        /// Annex-B 拼接的 VPS/SPS/PPS
        csd: Vec<u8>,
    },
    AudioConfig {
        config_id: i64,
        sample_rate: i32,
        channels: i32,
        asc: Vec<u8>,
    },
    Sample {
        video: bool,
        config_id: i64,
        timeline: i64,
        dts_us: i64,
        pts_us: i64,
        keyframe: bool,
        data: Vec<u8>,
    },
    VideoEnd,
    Eof,
    Error {
        reason: &'static str,
        detail: String,
    },
}

fn ensure_annexb(nalu: &[u8], out: &mut Vec<u8>) {
    if nalu.is_empty() {
        return;
    }
    if nalu.starts_with(&[0, 0, 0, 1]) {
        out.extend_from_slice(nalu);
    } else if nalu.starts_with(&[0, 0, 1]) {
        out.extend_from_slice(&[0, 0, 0, 1]);
        out.extend_from_slice(&nalu[3..]);
    } else {
        out.extend_from_slice(&[0, 0, 0, 1]);
        out.extend_from_slice(nalu);
    }
}

fn make_audio_specific_config(sample_rate: u32, channels: u8) -> Vec<u8> {
    let freq_index = ADTS_RATES
        .iter()
        .position(|&r| r == sample_rate)
        .unwrap_or(4) as u8;
    let obj_type: u8 = 2; // AAC-LC
    let ch = channels & 0x0f;
    let b0 = (obj_type << 3) | (freq_index >> 1);
    let b1 = ((freq_index & 0x01) << 7) | (ch << 3);
    vec![b0, b1]
}

fn split_annexb_nalus(data: &[u8]) -> Vec<&[u8]> {
    let mut result = Vec::new();
    let len = data.len();
    let mut i = 0;
    let mut nalu_start: Option<usize> = None;
    while i + 2 < len {
        if data[i] == 0 && data[i + 1] == 0 {
            let sc_len = if data[i + 2] == 1 {
                3
            } else if i + 3 < len && data[i + 2] == 0 && data[i + 3] == 1 {
                4
            } else {
                0
            };
            if sc_len > 0 {
                if let Some(start) = nalu_start
                    && i > start
                {
                    result.push(&data[start..i]);
                }
                i += sc_len;
                nalu_start = Some(i);
                continue;
            }
        }
        i += 1;
    }
    if let Some(start) = nalu_start
        && len > start
    {
        result.push(&data[start..len]);
    }
    result
}

fn is_avc_keyframe(nalus: &[&[u8]]) -> bool {
    nalus
        .iter()
        .any(|n| n.first().is_some_and(|b| (b & 0x1f) == 5))
}

fn is_hevc_keyframe(nalus: &[&[u8]]) -> bool {
    nalus.iter().any(|n| {
        n.first().is_some_and(|b| {
            let t = (b >> 1) & 0x3f;
            (16..=21).contains(&t)
        })
    })
}

fn avcc_to_annexb(src: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(src.len());
    let mut pos = 0;
    while pos + 4 <= src.len() {
        let len = u32::from_be_bytes([src[pos], src[pos + 1], src[pos + 2], src[pos + 3]]) as usize;
        pos += 4;
        if len == 0 || pos + len > src.len() {
            break;
        }
        out.extend_from_slice(&[0, 0, 0, 1]);
        out.extend_from_slice(&src[pos..pos + len]);
        pos += len;
    }
    out
}

pub enum LiveDemuxer {
    Flv(FlvDemuxer),
    MpegTs(MpegTsDemuxer),
    Fmp4(Fmp4Demuxer),
}

impl LiveDemuxer {
    pub fn from_name(name: &str) -> Result<(Self, i32), &'static str> {
        match name {
            "flv" => Ok((Self::Flv(FlvDemuxer::default()), CONTAINER_FLV)),
            "mpegts" => Ok((Self::MpegTs(MpegTsDemuxer::default()), CONTAINER_MPEGTS)),
            "fmp4" => Ok((Self::Fmp4(Fmp4Demuxer::default()), CONTAINER_FMP4)),
            _ => Err("unsupported_container"),
        }
    }

    pub fn push(
        &mut self,
        data: &[u8],
        out: &mut VecDeque<MediaEvent>,
    ) -> Result<(), (&'static str, String)> {
        match self {
            Self::Flv(d) => {
                let mut slice = data;
                loop {
                    match d.next(&mut slice) {
                        Ok(Some(event)) => match event {
                            FlvEvent::Header(tracks) => out.push_back(MediaEvent::Header {
                                has_audio: tracks.audio,
                                has_video: tracks.video,
                                container: "flv",
                            }),
                            FlvEvent::AvcConfig { id, config } => {
                                let mut csd =
                                    Vec::with_capacity(config.sps.len() + config.pps.len() + 8);
                                ensure_annexb(&config.sps, &mut csd);
                                ensure_annexb(&config.pps, &mut csd);
                                out.push_back(MediaEvent::VideoConfig {
                                    codec: CODEC_AVC,
                                    config_id: id as i64,
                                    width: config.width as i32,
                                    height: config.height as i32,
                                    bit_depth: 8,
                                    csd,
                                });
                            }
                            FlvEvent::HevcConfig { id, config } => {
                                let mut csd = Vec::with_capacity(
                                    config.vps.len() + config.sps.len() + config.pps.len() + 12,
                                );
                                ensure_annexb(&config.vps, &mut csd);
                                ensure_annexb(&config.sps, &mut csd);
                                ensure_annexb(&config.pps, &mut csd);
                                out.push_back(MediaEvent::VideoConfig {
                                    codec: CODEC_HEVC,
                                    config_id: id as i64,
                                    width: config.width as i32,
                                    height: config.height as i32,
                                    bit_depth: config.bit_depth as i32,
                                    csd,
                                });
                            }
                            FlvEvent::AacConfig { id, config } => {
                                out.push_back(MediaEvent::AudioConfig {
                                    config_id: id as i64,
                                    sample_rate: config.sample_rate as i32,
                                    channels: config.channels as i32,
                                    asc: config.asc.clone(),
                                })
                            }
                            FlvEvent::Sample(sample) => {
                                out.push_back(MediaEvent::Sample {
                                    video: sample.track == Track::Video,
                                    config_id: sample.config_id as i64,
                                    timeline: sample.timeline as i64,
                                    dts_us: sample.dts_ms.saturating_mul(US_PER_FLV_TICK),
                                    pts_us: sample.pts_ms.saturating_mul(US_PER_FLV_TICK),
                                    keyframe: sample.keyframe,
                                    data: sample.data,
                                });
                            }
                            FlvEvent::VideoEnd => out.push_back(MediaEvent::VideoEnd),
                        },
                        Ok(None) => break,
                        Err(e) => {
                            let reason = match e {
                                simple_live_flv::Error::Cancelled => "cancelled",
                                simple_live_flv::Error::UnsupportedCodec
                                | simple_live_flv::Error::UnsupportedConfig => "unsupported",
                                _ => "malformed",
                            };
                            return Err((reason, format!("flv_{e:?}").to_lowercase()));
                        }
                    }
                }
                Ok(())
            }
            Self::MpegTs(d) => d.push(data, out),
            Self::Fmp4(d) => d.push(data, out),
        }
    }

    pub fn finish(&mut self, out: &mut VecDeque<MediaEvent>) {
        match self {
            Self::Flv(d) => {
                let _ = d.finish();
            }
            Self::MpegTs(d) => d.finish(out),
            Self::Fmp4(d) => d.finish(),
        }
    }
}

#[derive(Default)]
pub struct MpegTsDemuxer {
    buf: Vec<u8>,
    emitted_header: bool,
    pmt_pid: Option<u16>,
    video_pid: Option<u16>,
    video_is_hevc: bool,
    audio_pid: Option<u16>,
    video_pes: Vec<u8>,
    video_pes_start: bool,
    audio_pes: Vec<u8>,
    audio_pes_start: bool,
    video_config_id: i64,
    audio_config_id: i64,
    last_vps: Vec<u8>,
    last_sps: Vec<u8>,
    last_pps: Vec<u8>,
    last_audio_rate: u32,
    last_audio_channels: u8,
    base_pts: Option<i64>,
    last_pts_90k: i64,
    pts_wrap_offset: i64,
}

impl MpegTsDemuxer {
    pub fn push(
        &mut self,
        data: &[u8],
        out: &mut VecDeque<MediaEvent>,
    ) -> Result<(), (&'static str, String)> {
        if data.is_empty() {
            return Ok(());
        }
        // 只拼接跨读取边界的尾包，完整的 188 字节包直接从输入切片解析。
        let mut data = data;
        if !self.buf.is_empty() {
            let n = data.len().min(TS_PACKET_SIZE - self.buf.len());
            self.buf.extend_from_slice(&data[..n]);
            data = &data[n..];
            if self.buf.len() < TS_PACKET_SIZE {
                return Ok(());
            }
            if self.buf[0] == 0x47 && (data.len() < TS_PACKET_SIZE || data[0] == 0x47) {
                let mut packet = std::mem::take(&mut self.buf);
                self.parse_packet(&packet, out);
                packet.clear();
                self.buf = packet;
            } else {
                // 起始位置失步时保留可能跨界的同步字节。
                let mut joined = std::mem::take(&mut self.buf);
                joined.extend_from_slice(data);
                return self.push(&joined[1..], out);
            }
        }
        let mut offset = 0;
        while data.len() - offset >= TS_PACKET_SIZE {
            if data[offset] != 0x47 {
                offset += 1;
                continue;
            }
            if data.len() - offset >= TS_PACKET_SIZE * 2 && data[offset + TS_PACKET_SIZE] != 0x47 {
                offset += 1;
                continue;
            }
            self.parse_packet(&data[offset..offset + TS_PACKET_SIZE], out);
            offset += TS_PACKET_SIZE;
        }
        self.buf.extend_from_slice(&data[offset..]);
        Ok(())
    }

    pub fn finish(&mut self, out: &mut VecDeque<MediaEvent>) {
        self.flush_pes(true, out);
        self.flush_pes(false, out);
        self.buf.clear();
    }

    fn parse_packet(&mut self, pkt: &[u8], out: &mut VecDeque<MediaEvent>) {
        let pusi = (pkt[1] & 0x40) != 0;
        let pid = ((pkt[1] & 0x1f) as u16) << 8 | pkt[2] as u16;
        let afc = (pkt[3] >> 4) & 0x03;
        if afc == 0 || afc == 2 {
            return;
        }
        let payload_offset = if afc == 3 { 5 + pkt[4] as usize } else { 4 };
        if payload_offset >= TS_PACKET_SIZE {
            return;
        }
        let payload = &pkt[payload_offset..TS_PACKET_SIZE];

        if pid == 0 {
            self.parse_pat(payload, pusi);
        } else if Some(pid) == self.pmt_pid {
            self.parse_pmt(payload, pusi, out);
        } else if Some(pid) == self.video_pid {
            if pusi {
                self.flush_pes(true, out);
                self.video_pes_start = true;
            }
            if self.video_pes_start {
                if self.video_pes.len() + payload.len() <= MAX_PES_BYTES {
                    self.video_pes.extend_from_slice(payload);
                } else {
                    self.video_pes.clear();
                    self.video_pes_start = false;
                }
            }
        } else if Some(pid) == self.audio_pid {
            if pusi {
                self.flush_pes(false, out);
                self.audio_pes_start = true;
            }
            if self.audio_pes_start {
                if self.audio_pes.len() + payload.len() <= MAX_PES_BYTES {
                    self.audio_pes.extend_from_slice(payload);
                } else {
                    self.audio_pes.clear();
                    self.audio_pes_start = false;
                }
            }
        }
    }

    fn parse_pat(&mut self, payload: &[u8], pusi: bool) {
        if !pusi || payload.is_empty() {
            return;
        }
        let ptr = payload[0] as usize;
        let sec = 1 + ptr;
        if sec + 12 > payload.len() || payload[sec] != 0x00 {
            return;
        }
        let section_len = (((payload[sec + 1] & 0x0f) as usize) << 8) | payload[sec + 2] as usize;
        let end = (sec + 3 + section_len).saturating_sub(4).min(payload.len());
        let mut pos = sec + 8;
        while pos + 4 <= end {
            let prog = ((payload[pos] as u16) << 8) | payload[pos + 1] as u16;
            let pid = (((payload[pos + 2] & 0x1f) as u16) << 8) | payload[pos + 3] as u16;
            if prog != 0 {
                self.pmt_pid = Some(pid);
                break;
            }
            pos += 4;
        }
    }

    fn parse_pmt(&mut self, payload: &[u8], pusi: bool, out: &mut VecDeque<MediaEvent>) {
        if !pusi || payload.is_empty() {
            return;
        }
        let ptr = payload[0] as usize;
        let sec = 1 + ptr;
        if sec + 12 > payload.len() || payload[sec] != 0x02 {
            return;
        }
        let section_len = (((payload[sec + 1] & 0x0f) as usize) << 8) | payload[sec + 2] as usize;
        let end = (sec + 3 + section_len).saturating_sub(4).min(payload.len());
        let prog_info_len =
            (((payload[sec + 10] & 0x0f) as usize) << 8) | payload[sec + 11] as usize;
        let mut pos = sec + 12 + prog_info_len;
        let mut found_video: Option<(u16, bool)> = None;
        let mut found_audio: Option<u16> = None;
        while pos + 5 <= end {
            let stream_type = payload[pos];
            let elem_pid = (((payload[pos + 1] & 0x1f) as u16) << 8) | payload[pos + 2] as u16;
            let es_info_len =
                (((payload[pos + 3] & 0x0f) as usize) << 8) | payload[pos + 4] as usize;
            match stream_type {
                0x1b if found_video.is_none() => found_video = Some((elem_pid, false)),
                0x24 if found_video.is_none() => found_video = Some((elem_pid, true)),
                0x0f if found_audio.is_none() => found_audio = Some(elem_pid),
                _ => {}
            }
            pos += 5 + es_info_len;
        }
        if let Some((v_pid, is_hevc)) = found_video {
            self.video_pid = Some(v_pid);
            self.video_is_hevc = is_hevc;
        }
        if let Some(a_pid) = found_audio {
            self.audio_pid = Some(a_pid);
        }
        if !self.emitted_header && (self.video_pid.is_some() || self.audio_pid.is_some()) {
            self.emitted_header = true;
            out.push_back(MediaEvent::Header {
                has_audio: self.audio_pid.is_some(),
                has_video: self.video_pid.is_some(),
                container: "mpegts",
            });
        }
    }

    fn flush_pes(&mut self, is_video: bool, out: &mut VecDeque<MediaEvent>) {
        let mut data = if is_video {
            self.video_pes_start = false;
            std::mem::take(&mut self.video_pes)
        } else {
            self.audio_pes_start = false;
            std::mem::take(&mut self.audio_pes)
        };
        self.parse_pes(&data, is_video, out);
        data.clear();
        if is_video {
            self.video_pes = data;
        } else {
            self.audio_pes = data;
        }
    }

    fn parse_pes(&mut self, data: &[u8], is_video: bool, out: &mut VecDeque<MediaEvent>) {
        if data.len() < 9 || !data.starts_with(&[0, 0, 1]) {
            return;
        }
        let flags = data[7];
        let header_len = data[8] as usize;
        let payload_start = 9 + header_len;
        if payload_start >= data.len() {
            return;
        }
        let pts_raw = if (flags & 0x80) != 0 && data.len() >= 14 {
            Some(read_ts_timestamp(&data[9..14]))
        } else {
            None
        };
        let dts_raw = if (flags & 0x40) != 0 && data.len() >= 19 {
            Some(read_ts_timestamp(&data[14..19]))
        } else {
            None
        };
        let Some(raw_pts) = pts_raw else {
            return;
        };
        let unwrapped_pts = self.unwrap_pts(raw_pts);
        let unwrapped_dts = if let Some(raw_dts) = dts_raw {
            let mut diff = raw_dts - raw_pts;
            if diff > TS_PTS_MOD / 2 {
                diff -= TS_PTS_MOD;
            } else if diff < -(TS_PTS_MOD / 2) {
                diff += TS_PTS_MOD;
            }
            unwrapped_pts + diff
        } else {
            unwrapped_pts
        };
        let base = *self.base_pts.get_or_insert(unwrapped_pts);
        let pts_us = (unwrapped_pts - base).saturating_mul(1000) / 90;
        let dts_us = (unwrapped_dts - base).saturating_mul(1000) / 90;
        let declared = read_u16(data, 4) as usize;
        let end = if declared == 0 {
            data.len()
        } else {
            6 + declared
        };
        let Some(payload) = data.get(payload_start..end) else {
            return;
        };
        if is_video {
            self.handle_video(payload, dts_us, pts_us, out);
        } else {
            self.handle_audio(payload, pts_us, out);
        }
    }

    fn handle_video(
        &mut self,
        payload: &[u8],
        dts_us: i64,
        pts_us: i64,
        out: &mut VecDeque<MediaEvent>,
    ) {
        let nalus = split_annexb_nalus(payload);
        if nalus.is_empty() {
            return;
        }
        let mut updated = false;
        for nalu in &nalus {
            let Some(&first) = nalu.first() else {
                continue;
            };
            if self.video_is_hevc {
                match (first >> 1) & 0x3f {
                    32 if *nalu != self.last_vps.as_slice() => {
                        self.last_vps = nalu.to_vec();
                        updated = true;
                    }
                    33 if *nalu != self.last_sps.as_slice() => {
                        self.last_sps = nalu.to_vec();
                        updated = true;
                    }
                    34 if *nalu != self.last_pps.as_slice() => {
                        self.last_pps = nalu.to_vec();
                        updated = true;
                    }
                    _ => {}
                }
            } else {
                match first & 0x1f {
                    7 if *nalu != self.last_sps.as_slice() => {
                        self.last_sps = nalu.to_vec();
                        updated = true;
                    }
                    8 if *nalu != self.last_pps.as_slice() => {
                        self.last_pps = nalu.to_vec();
                        updated = true;
                    }
                    _ => {}
                }
            }
        }
        if updated {
            if self.video_is_hevc
                && !self.last_vps.is_empty()
                && !self.last_sps.is_empty()
                && !self.last_pps.is_empty()
            {
                self.video_config_id += 1;
                let mut csd = Vec::new();
                ensure_annexb(&self.last_vps, &mut csd);
                ensure_annexb(&self.last_sps, &mut csd);
                ensure_annexb(&self.last_pps, &mut csd);
                out.push_back(MediaEvent::VideoConfig {
                    codec: CODEC_HEVC,
                    config_id: self.video_config_id,
                    width: 0,
                    height: 0,
                    bit_depth: 8,
                    csd,
                });
            } else if !self.video_is_hevc && !self.last_sps.is_empty() && !self.last_pps.is_empty()
            {
                self.video_config_id += 1;
                let mut csd = Vec::new();
                ensure_annexb(&self.last_sps, &mut csd);
                ensure_annexb(&self.last_pps, &mut csd);
                out.push_back(MediaEvent::VideoConfig {
                    codec: CODEC_AVC,
                    config_id: self.video_config_id,
                    width: 0,
                    height: 0,
                    bit_depth: 8,
                    csd,
                });
            }
        }
        if self.video_config_id == 0 {
            return;
        }
        let keyframe = if self.video_is_hevc {
            is_hevc_keyframe(&nalus)
        } else {
            is_avc_keyframe(&nalus)
        };
        out.push_back(MediaEvent::Sample {
            video: true,
            config_id: self.video_config_id,
            timeline: 0,
            dts_us,
            pts_us,
            keyframe,
            data: payload.to_vec(),
        });
    }

    fn handle_audio(&mut self, payload: &[u8], pts_us: i64, out: &mut VecDeque<MediaEvent>) {
        let mut offset = 0;
        let mut idx = 0i64;
        while offset + 7 <= payload.len() {
            if payload[offset] != 0xff || (payload[offset + 1] & 0xf0) != 0xf0 {
                offset += 1;
                continue;
            }
            let protection_absent = (payload[offset + 1] & 0x01) != 0;
            let freq_index = ((payload[offset + 2] >> 2) & 0x0f) as usize;
            let channels =
                ((payload[offset + 2] & 0x01) << 2) | ((payload[offset + 3] >> 6) & 0x03);
            let frame_len = (((payload[offset + 3] & 0x03) as usize) << 11)
                | ((payload[offset + 4] as usize) << 3)
                | ((payload[offset + 5] >> 5) as usize);
            let header_len = if protection_absent { 7 } else { 9 };
            if frame_len <= header_len
                || offset + frame_len > payload.len()
                || freq_index >= ADTS_RATES.len()
                || channels == 0
            {
                break;
            }
            let sample_rate = ADTS_RATES[freq_index];
            if sample_rate != self.last_audio_rate || channels != self.last_audio_channels {
                self.last_audio_rate = sample_rate;
                self.last_audio_channels = channels;
                self.audio_config_id += 1;
                out.push_back(MediaEvent::AudioConfig {
                    config_id: self.audio_config_id,
                    sample_rate: sample_rate as i32,
                    channels: channels as i32,
                    asc: make_audio_specific_config(sample_rate, channels),
                });
            }
            let frame_pts_us = pts_us + (idx * 1024 * 1_000_000) / sample_rate as i64;
            out.push_back(MediaEvent::Sample {
                video: false,
                config_id: self.audio_config_id,
                timeline: 0,
                dts_us: frame_pts_us,
                pts_us: frame_pts_us,
                keyframe: true,
                data: payload[offset + header_len..offset + frame_len].to_vec(),
            });
            offset += frame_len;
            idx += 1;
        }
    }

    fn unwrap_pts(&mut self, raw: i64) -> i64 {
        if self.base_pts.is_none() {
            self.last_pts_90k = raw;
            return raw;
        }
        let delta = raw - self.last_pts_90k;
        if delta < -(TS_PTS_MOD / 2) {
            self.pts_wrap_offset += TS_PTS_MOD;
        } else if delta > TS_PTS_MOD / 2 {
            self.pts_wrap_offset -= TS_PTS_MOD;
        }
        self.last_pts_90k = raw;
        raw + self.pts_wrap_offset
    }
}

fn read_ts_timestamp(b: &[u8]) -> i64 {
    (((b[0] >> 1) & 0x07) as i64) << 30
        | (b[1] as i64) << 22
        | (((b[2] >> 1) & 0x7f) as i64) << 15
        | (b[3] as i64) << 7
        | (((b[4] >> 1) & 0x7f) as i64)
}

#[derive(Clone, Copy)]
struct Mp4Track {
    id: u32,
    is_video: bool,
    timescale: u32,
    default_duration: u32,
    default_size: u32,
    default_flags: u32,
    config_id: i64,
}

#[derive(Default)]
pub struct Fmp4Demuxer {
    buf: Vec<u8>,
    tracks: HashMap<u32, Mp4Track>,
    next_video_config_id: i64,
    next_audio_config_id: i64,
    timeline: i64,
    // moof 正文及从 moof 起点到下一个 box 的距离（含扩展头及中间 box）。
    pending_moof: Option<(Vec<u8>, usize)>,
    emitted_header: bool,
}

impl Fmp4Demuxer {
    pub fn push(
        &mut self,
        data: &[u8],
        out: &mut VecDeque<MediaEvent>,
    ) -> Result<(), (&'static str, String)> {
        if data.is_empty() {
            return Ok(());
        }
        let mut buf = std::mem::take(&mut self.buf);
        buf.extend_from_slice(data);
        let mut consumed = 0usize;
        while buf.len() - consumed >= 8 {
            let slice = &buf[consumed..];
            let size32 = read_u32(slice, 0) as u64;
            let (box_size, header_size) = if size32 == 1 {
                if slice.len() < 16 {
                    break;
                }
                (read_u64(slice, 8), 16usize)
            } else if size32 == 0 {
                // 实时分片没有确定的文件尾，不能无限等待延伸至 EOF 的 box。
                return Err(("malformed", "fmp4_invalid_box_size".into()));
            } else {
                (size32, 8usize)
            };
            if box_size > MAX_MP4_BOX_BYTES {
                return Err(("malformed", "fmp4_box_too_large".into()));
            }
            let box_size = box_size as usize;
            if box_size < header_size {
                return Err(("malformed", "fmp4_invalid_box_size".into()));
            }
            if slice.len() < box_size {
                break;
            }
            let payload = &slice[header_size..box_size];
            match &slice[4..8] {
                b"moov" => {
                    self.pending_moof = None;
                    self.parse_moov(payload, out);
                }
                b"moof" => self.pending_moof = Some((payload.to_vec(), box_size)),
                b"mdat" => {
                    if let Some((moof, distance)) = self.pending_moof.take() {
                        self.parse_fragment(
                            &moof,
                            payload,
                            distance.saturating_add(header_size),
                            out,
                        )?;
                    }
                }
                _ => {
                    if let Some((_, distance)) = &mut self.pending_moof {
                        *distance = distance.saturating_add(box_size);
                    }
                }
            }
            consumed += box_size;
        }
        if consumed > 0 {
            buf.drain(..consumed);
        }
        self.buf = buf;
        Ok(())
    }

    pub fn finish(&mut self) {
        self.buf.clear();
        self.pending_moof = None;
    }

    fn parse_moov(&mut self, payload: &[u8], out: &mut VecDeque<MediaEvent>) {
        self.timeline += 1;
        let mut new_tracks = HashMap::new();
        let mut trex_defaults: HashMap<u32, (u32, u32, u32)> = HashMap::new();
        for (ty, data) in child_boxes(payload) {
            if ty == b"mvex" {
                for (sub_ty, sub) in child_boxes(data) {
                    if sub_ty == b"trex" && sub.len() >= 24 {
                        trex_defaults.insert(
                            read_u32(sub, 4),
                            (read_u32(sub, 12), read_u32(sub, 16), read_u32(sub, 20)),
                        );
                    }
                }
            } else if ty == b"trak"
                && let Some(track) = self.parse_trak(data, out)
            {
                new_tracks.insert(track.id, track);
            }
        }
        for (id, (dur, size, flags)) in trex_defaults {
            if let Some(t) = new_tracks.get_mut(&id) {
                t.default_duration = dur;
                t.default_size = size;
                t.default_flags = flags;
            }
        }
        self.tracks = new_tracks;
        if !self.emitted_header && !self.tracks.is_empty() {
            self.emitted_header = true;
            out.push_back(MediaEvent::Header {
                has_audio: self.tracks.values().any(|t| !t.is_video),
                has_video: self.tracks.values().any(|t| t.is_video),
                container: "fmp4",
            });
        }
    }

    fn parse_trak(&mut self, data: &[u8], out: &mut VecDeque<MediaEvent>) -> Option<Mp4Track> {
        let mut track_id = 0u32;
        let mut timescale = 1000u32;
        let mut handler = [0u8; 4];
        let mut stsd: Option<&[u8]> = None;
        for (ty, sub) in child_boxes(data) {
            if ty == b"tkhd" && sub.len() >= 24 {
                track_id = read_u32(sub, if sub[0] == 1 { 20 } else { 12 });
            } else if ty == b"mdia" {
                for (m_ty, m_sub) in child_boxes(sub) {
                    if m_ty == b"mdhd" && m_sub.len() >= 20 {
                        let offset = if m_sub[0] == 1 { 20 } else { 12 };
                        timescale =
                            u32::from_be_bytes(m_sub.get(offset..offset + 4)?.try_into().ok()?);
                    } else if m_ty == b"hdlr" && m_sub.len() >= 12 {
                        handler.copy_from_slice(&m_sub[8..12]);
                    } else if m_ty == b"minf" {
                        for (mi_ty, mi_sub) in child_boxes(m_sub) {
                            if mi_ty == b"stbl" {
                                for (s_ty, s_sub) in child_boxes(mi_sub) {
                                    if s_ty == b"stsd" {
                                        stsd = Some(s_sub);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        let stsd = stsd?;
        if track_id == 0 || stsd.len() < 8 {
            return None;
        }
        let entries = &stsd[8..];
        if &handler == b"vide" {
            for (_, entry) in child_boxes(entries) {
                if entry.len() < 78 {
                    continue;
                }
                let width = read_u16(entry, 24) as i32;
                let height = read_u16(entry, 26) as i32;
                for (c_ty, c_sub) in child_boxes(&entry[78..]) {
                    if c_ty == b"avcC"
                        && let Some((sps, pps)) = parse_avcc(c_sub)
                    {
                        self.next_video_config_id += 1;
                        let mut csd = Vec::new();
                        ensure_annexb(sps, &mut csd);
                        ensure_annexb(pps, &mut csd);
                        out.push_back(MediaEvent::VideoConfig {
                            codec: CODEC_AVC,
                            config_id: self.next_video_config_id,
                            width,
                            height,
                            bit_depth: 8,
                            csd,
                        });
                        return Some(Mp4Track {
                            id: track_id,
                            is_video: true,
                            timescale: timescale.max(1),
                            default_duration: 0,
                            default_size: 0,
                            default_flags: 0,
                            config_id: self.next_video_config_id,
                        });
                    } else if c_ty == b"hvcC"
                        && let Some((vps, sps, pps)) = parse_hvcc(c_sub)
                    {
                        self.next_video_config_id += 1;
                        let mut csd = Vec::new();
                        ensure_annexb(vps, &mut csd);
                        ensure_annexb(sps, &mut csd);
                        ensure_annexb(pps, &mut csd);
                        out.push_back(MediaEvent::VideoConfig {
                            codec: CODEC_HEVC,
                            config_id: self.next_video_config_id,
                            width,
                            height,
                            bit_depth: 8,
                            csd,
                        });
                        return Some(Mp4Track {
                            id: track_id,
                            is_video: true,
                            timescale: timescale.max(1),
                            default_duration: 0,
                            default_size: 0,
                            default_flags: 0,
                            config_id: self.next_video_config_id,
                        });
                    }
                }
            }
        } else if &handler == b"soun" {
            for (_, entry) in child_boxes(entries) {
                if entry.len() < 28 {
                    continue;
                }
                let channels = read_u16(entry, 16) as u8;
                let sample_rate = (read_u32(entry, 24) >> 16).max(8000);
                let mut asc = None;
                for (c_ty, c_sub) in child_boxes(&entry[28..]) {
                    if c_ty == b"esds" {
                        asc = parse_esds_asc(c_sub);
                        break;
                    }
                }
                let asc = asc.unwrap_or_else(|| make_audio_specific_config(sample_rate, channels));
                self.next_audio_config_id += 1;
                out.push_back(MediaEvent::AudioConfig {
                    config_id: self.next_audio_config_id,
                    sample_rate: sample_rate as i32,
                    channels: channels as i32,
                    asc,
                });
                return Some(Mp4Track {
                    id: track_id,
                    is_video: false,
                    timescale: timescale.max(1),
                    default_duration: 0,
                    default_size: 0,
                    default_flags: 0,
                    config_id: self.next_audio_config_id,
                });
            }
        }
        None
    }

    fn parse_fragment(
        &self,
        moof: &[u8],
        mdat: &[u8],
        mdat_offset: usize,
        out: &mut VecDeque<MediaEvent>,
    ) -> Result<(), (&'static str, String)> {
        let malformed = || ("malformed", "fmp4_invalid_fragment".to_owned());
        let mut samples_left = 65_536usize;
        let mut mdat_cursor = 0usize;
        for (ty, traf) in child_boxes(moof) {
            if ty != b"traf" {
                continue;
            }
            let mut track_id = 0u32;
            let mut def_dur = None;
            let mut def_size = None;
            let mut def_flags = None;
            let mut base_decode_time = 0u64;
            let mut truns = Vec::new();
            for (sub_ty, sub) in child_boxes(traf) {
                match sub_ty {
                    b"tfhd" if sub.len() >= 8 => {
                        let flags = read_u32(sub, 0) & 0x00ff_ffff;
                        track_id = read_u32(sub, 4);
                        let mut pos = 8;
                        if (flags & 0x01) != 0 {
                            pos += 8;
                        }
                        if (flags & 0x02) != 0 {
                            pos += 4;
                        }
                        if (flags & 0x08) != 0 && pos + 4 <= sub.len() {
                            def_dur = Some(read_u32(sub, pos));
                            pos += 4;
                        }
                        if (flags & 0x10) != 0 && pos + 4 <= sub.len() {
                            def_size = Some(read_u32(sub, pos));
                            pos += 4;
                        }
                        if (flags & 0x20) != 0 && pos + 4 <= sub.len() {
                            def_flags = Some(read_u32(sub, pos));
                        }
                    }
                    b"tfdt" if sub.len() >= 8 => {
                        base_decode_time = if sub[0] == 1 && sub.len() >= 12 {
                            read_u64(sub, 4)
                        } else {
                            read_u32(sub, 4) as u64
                        };
                    }
                    b"trun" => truns.push(sub),
                    _ => {}
                }
            }
            let Some(track) = self.tracks.get(&track_id).copied() else {
                continue;
            };
            let mut dts_ticks = base_decode_time;
            let scale = track.timescale as f64;
            for trun in truns {
                if trun.len() < 8 {
                    return Err(malformed());
                }
                let version = trun[0];
                let flags = read_u32(trun, 0) & 0x00ff_ffff;
                let sample_count = read_u32(trun, 4) as usize;
                // 即使没有逐样本字段，声明的数量也不能无限放大事件队列。
                samples_left = samples_left
                    .checked_sub(sample_count)
                    .ok_or_else(malformed)?;
                let run_fields = (flags & 0x0005).count_ones() as usize;
                let sample_fields = (flags & 0x0f00).count_ones() as usize;
                if trun.len() < 8 + 4 * (run_fields + sample_count * sample_fields) {
                    return Err(malformed());
                }
                let mut pos = 8;
                if (flags & 0x0001) != 0 {
                    let data_offset =
                        usize::try_from(read_u32(trun, pos) as i32).map_err(|_| malformed())?;
                    mdat_cursor = data_offset.checked_sub(mdat_offset).ok_or_else(malformed)?;
                    pos += 4;
                }
                let first_flags = if (flags & 0x0004) != 0 && pos + 4 <= trun.len() {
                    let f = read_u32(trun, pos);
                    pos += 4;
                    Some(f)
                } else {
                    None
                };
                for i in 0..sample_count {
                    let dur = if (flags & 0x0100) != 0 && pos + 4 <= trun.len() {
                        let v = read_u32(trun, pos);
                        pos += 4;
                        v
                    } else {
                        def_dur.unwrap_or(track.default_duration)
                    };
                    let size = if (flags & 0x0200) != 0 && pos + 4 <= trun.len() {
                        let v = read_u32(trun, pos) as usize;
                        pos += 4;
                        v
                    } else {
                        def_size.unwrap_or(track.default_size) as usize
                    };
                    let sample_flags = if (flags & 0x0400) != 0 && pos + 4 <= trun.len() {
                        let v = read_u32(trun, pos);
                        pos += 4;
                        v
                    } else if i == 0 && first_flags.is_some() {
                        first_flags.unwrap_or(0)
                    } else {
                        def_flags.unwrap_or(track.default_flags)
                    };
                    let cto = if (flags & 0x0800) != 0 && pos + 4 <= trun.len() {
                        let raw = read_u32(trun, pos);
                        pos += 4;
                        if version == 0 {
                            raw as i64
                        } else {
                            raw as i32 as i64
                        }
                    } else {
                        0
                    };
                    if size == 0 || size > mdat.len().saturating_sub(mdat_cursor) {
                        return Err(malformed());
                    }
                    let raw_sample = &mdat[mdat_cursor..mdat_cursor + size];
                    mdat_cursor += size;
                    let sample_data = if track.is_video {
                        avcc_to_annexb(raw_sample)
                    } else {
                        raw_sample.to_vec()
                    };
                    let dts_us = ((dts_ticks as f64 / scale) * 1_000_000.0) as i64;
                    let pts_us = (((dts_ticks as f64 + cto as f64) / scale) * 1_000_000.0) as i64;
                    let is_non_sync = ((sample_flags >> 16) & 0x01) != 0;
                    out.push_back(MediaEvent::Sample {
                        video: track.is_video,
                        config_id: track.config_id,
                        timeline: self.timeline.max(0),
                        dts_us,
                        pts_us,
                        keyframe: !track.is_video || !is_non_sync,
                        data: sample_data,
                    });
                    dts_ticks = dts_ticks.checked_add(dur as u64).ok_or_else(malformed)?;
                }
            }
        }
        Ok(())
    }
}

fn child_boxes(mut data: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    std::iter::from_fn(move || {
        let ty = data.get(4..8)?;
        let size32 = read_u32(data, 0);
        let (size, header) = if size32 == 1 {
            if data.len() < 16 {
                return None;
            }
            (usize::try_from(read_u64(data, 8)).ok()?, 16usize)
        } else if size32 == 0 {
            (data.len(), 8usize)
        } else {
            (size32 as usize, 8usize)
        };
        let payload = data.get(header..size)?;
        data = &data[size..];
        Some((ty, payload))
    })
}

fn parse_avcc(data: &[u8]) -> Option<(&[u8], &[u8])> {
    if data.len() < 7 {
        return None;
    }
    let sps_count = (data[5] & 0x1f) as usize;
    let mut pos = 6usize;
    if sps_count == 0 || pos + 2 > data.len() {
        return None;
    }
    let sps_len = read_u16(data, pos) as usize;
    pos += 2;
    if pos + sps_len > data.len() {
        return None;
    }
    let sps = &data[pos..pos + sps_len];
    pos += sps_len;
    for _ in 1..sps_count {
        if pos + 2 > data.len() {
            return None;
        }
        pos += 2 + read_u16(data, pos) as usize;
    }
    if pos + 1 > data.len() {
        return None;
    }
    let pps_count = data[pos] as usize;
    pos += 1;
    if pps_count == 0 || pos + 2 > data.len() {
        return None;
    }
    let pps_len = read_u16(data, pos) as usize;
    pos += 2;
    if pos + pps_len > data.len() {
        return None;
    }
    Some((sps, &data[pos..pos + pps_len]))
}

fn parse_hvcc(data: &[u8]) -> Option<(&[u8], &[u8], &[u8])> {
    if data.len() < 23 {
        return None;
    }
    let num_arrays = data[22] as usize;
    let mut pos = 23usize;
    let (mut vps, mut sps, mut pps) = (None, None, None);
    for _ in 0..num_arrays {
        if pos + 3 > data.len() {
            break;
        }
        let nalu_type = data[pos] & 0x3f;
        let num_nalus = read_u16(data, pos + 1) as usize;
        pos += 3;
        for _ in 0..num_nalus {
            if pos + 2 > data.len() {
                return None;
            }
            let len = read_u16(data, pos) as usize;
            pos += 2;
            if pos + len > data.len() {
                return None;
            }
            let nalu = &data[pos..pos + len];
            pos += len;
            match nalu_type {
                32 if vps.is_none() => vps = Some(nalu),
                33 if sps.is_none() => sps = Some(nalu),
                34 if pps.is_none() => pps = Some(nalu),
                _ => {}
            }
        }
    }
    Some((vps?, sps?, pps?))
}

fn parse_esds_asc(data: &[u8]) -> Option<Vec<u8>> {
    let mut i = 4usize;
    while i + 2 < data.len() {
        if data[i] == 0x05 {
            let mut idx = i + 1;
            let mut len = 0usize;
            for _ in 0..4 {
                if idx >= data.len() {
                    return None;
                }
                let b = data[idx];
                idx += 1;
                len = (len << 7) | (b & 0x7f) as usize;
                if (b & 0x80) == 0 {
                    break;
                }
            }
            if len >= 2 && idx + len <= data.len() {
                return Some(data[idx..idx + len].to_vec());
            }
        }
        i += 1;
    }
    None
}

fn read_u16(d: &[u8], i: usize) -> u16 {
    u16::from_be_bytes([d[i], d[i + 1]])
}

fn read_u32(d: &[u8], i: usize) -> u32 {
    u32::from_be_bytes([d[i], d[i + 1], d[i + 2], d[i + 3]])
}

fn read_u64(d: &[u8], i: usize) -> u64 {
    u64::from_be_bytes([
        d[i],
        d[i + 1],
        d[i + 2],
        d[i + 3],
        d[i + 4],
        d[i + 5],
        d[i + 6],
        d[i + 7],
    ])
}

struct SessionInner {
    buffer: Vec<u8>,
    demuxer: LiveDemuxer,
    queue: VecDeque<MediaEvent>,
    eof_emitted: bool,
}

pub struct MediaSession {
    // poll 会在读取期间持锁，取消必须能独立访问读取器。
    reader: Arc<StreamReader>,
    inner: Mutex<SessionInner>,
    cancelled: AtomicBool,
    received_bytes: AtomicU64,
    container_kind: i32,
}

fn live_error_reason(err: LiveError) -> &'static str {
    match err {
        LiveError::Cancelled => "cancelled",
        LiveError::Timeout => "timeout",
        LiveError::Expired => "expired",
        LiveError::Forbidden => "forbidden",
        LiveError::RateLimited => "rate_limited",
        LiveError::NotFound | LiveError::Offline => "not_found",
        LiveError::Unsupported => "unsupported",
        LiveError::Malformed => "malformed",
        _ => "network",
    }
}

impl MediaSession {
    pub fn open_stream(reader: Arc<StreamReader>) -> Result<Arc<Self>, (&'static str, String)> {
        let container_name = reader.open().map_err(|e| {
            (
                live_error_reason(e),
                reader.failure_detail().unwrap_or_default(),
            )
        })?;
        let (demuxer, container_kind) =
            LiveDemuxer::from_name(&container_name).map_err(|r| (r, container_name))?;
        Ok(Arc::new(Self {
            reader,
            inner: Mutex::new(SessionInner {
                buffer: vec![0; 64 * 1024],
                demuxer,
                queue: VecDeque::new(),
                eof_emitted: false,
            }),
            cancelled: AtomicBool::new(false),
            received_bytes: AtomicU64::new(0),
            container_kind,
        }))
    }

    pub fn poll(&self) -> MediaEvent {
        if self.cancelled.load(Ordering::Acquire) {
            return MediaEvent::Error {
                reason: "cancelled",
                detail: String::new(),
            };
        }
        let Ok(mut inner) = self.inner.lock() else {
            return MediaEvent::Error {
                reason: "malformed",
                detail: "session_poisoned".into(),
            };
        };
        loop {
            if self.cancelled.load(Ordering::Acquire) {
                return MediaEvent::Error {
                    reason: "cancelled",
                    detail: String::new(),
                };
            }
            if let Some(ev) = inner.queue.pop_front() {
                return ev;
            }
            if inner.eof_emitted {
                return MediaEvent::Eof;
            }
            let SessionInner {
                buffer,
                demuxer,
                queue,
                eof_emitted,
            } = &mut *inner;
            match self.reader.read_into(buffer) {
                Ok(0) => {
                    demuxer.finish(queue);
                    *eof_emitted = true;
                    queue.push_back(MediaEvent::Eof);
                }
                Ok(len) => {
                    self.received_bytes.fetch_add(len as u64, Ordering::Relaxed);
                    if let Err((reason, detail)) = demuxer.push(&buffer[..len], queue) {
                        return MediaEvent::Error { reason, detail };
                    }
                }
                Err(error) => {
                    return MediaEvent::Error {
                        reason: live_error_reason(error),
                        detail: self.reader.failure_detail().unwrap_or_default(),
                    };
                }
            }
        }
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        self.reader.cancel();
    }

    pub fn stats(&self) -> (u64, i32, bool) {
        (
            self.received_bytes.load(Ordering::Relaxed),
            self.container_kind,
            self.cancelled.load(Ordering::Acquire),
        )
    }
}
