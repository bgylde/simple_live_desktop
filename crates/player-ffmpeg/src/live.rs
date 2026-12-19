//! 一次直播尝试只有一个输入线程。分流后的压缩包和参数快照由各解码线程独占。
//! 此处不重试。上层会话负责为下次尝试创建新的通道和取消令牌。
mod io;
mod queue;
#[cfg(test)]
mod tests;

use crate::{
    AudioBlock, AudioFormat, AudioStats, DecodeStats, Frame, MediaError, audio, av,
    decode::{self, Feed, Packet},
    input,
};
#[cfg(windows)]
use crate::{HardwareFrame, hardware};
use player_net::LiveStream;
use queue::Lane;
pub(crate) use queue::Shared;
use serde::Serialize;
use std::sync::{Arc, Mutex, atomic::AtomicBool};
#[cfg(windows)]
use windows::Win32::Graphics::Direct3D11::ID3D11Device;

pub struct Demux {
    source: LiveStream,
    shared: Arc<Shared>,
}

pub struct Video(Arc<Shared>);

pub struct Audio {
    shared: Arc<Shared>,
    consumer: Mutex<()>,
}

#[derive(Clone)]
pub struct Metrics(Arc<Shared>);

/// 当前代选中轨道的探测值，非实时网络吞吐量或窗口呈现帧率。
/// 音频采样率和声道数来自源轨道，不使用 WASAPI 混音格式。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrackInfo {
    pub video_codec: &'static str,
    pub audio_codec: Option<&'static str>,
    pub video_bps: Option<u64>,
    pub audio_bps: Option<u64>,
    pub sample_rate: Option<u32>,
    pub channels: Option<u32>,
    pub fps: Option<f64>,
}

fn codec_name(id: av::AVCodecID) -> &'static str {
    // SAFETY: libavcodec/codec_id.h 规定 avcodec_get_name 返回非空静态 C 字符串。
    // 直接链接的库在进程内常驻。只读取库内名称，不读取任何输入文本、标签或 URL。
    let raw = unsafe { std::ffi::CStr::from_ptr(av::avcodec_get_name(id)) };
    raw.to_str().unwrap_or("unknown")
}

fn bitrate(value: i64) -> Option<u64> {
    u64::try_from(value).ok().filter(|&n| n > 0)
}

fn declared_fps(nominal: av::AVRational, average: av::AVRational) -> Option<f64> {
    // 短探测时平均值也可能只反映 FLV 的毫秒时基。两个候选都不可信则留空。
    decode::live_rate(nominal, average)
        .map(|[n, d]| f64::from(n) / f64::from(d))
        .filter(|fps| *fps <= 240.)
}

impl TrackInfo {
    fn selected(video: &input::TrackInfo, audio: Option<&input::TrackInfo>) -> Self {
        let stream = video.params();
        let sound = audio.map(input::TrackInfo::params);
        Self {
            video_codec: codec_name(stream.codec_id),
            audio_codec: sound
                .filter(|p| p.codec_id != av::AVCodecID::AV_CODEC_ID_NONE)
                .map(|p| codec_name(p.codec_id)),
            video_bps: bitrate(stream.bit_rate),
            audio_bps: sound.and_then(|p| bitrate(p.bit_rate)),
            sample_rate: sound
                .filter(|p| (7_350..=384_000).contains(&p.sample_rate))
                .map(|p| p.sample_rate as u32),
            channels: sound
                .filter(|p| (1..=32).contains(&p.ch_layout.nb_channels))
                .map(|p| p.ch_layout.nb_channels as u32),
            fps: declared_fps(video.r_frame_rate, video.avg_frame_rate),
        }
    }
}

#[derive(Clone, Copy, Default, Debug, Serialize)]
pub struct Diagnostic {
    /// 当前连接首次失败的解封装或视频步骤。仅固定名称，不含服务端文本。
    pub stage: Option<&'static str>,
    pub native_code: Option<i32>,
    pub video_codec: Option<&'static str>,
    pub width: u32,
    pub height: u32,
    pub extradata_bytes: u32,
    /// 消费端实际取出的压缩视频包，包含启动时等待随机访问点跳过的包。
    pub video_packets: u64,
    pub key_packets: u64,
    pub startup_skipped: u64,
    pub first_video_key: Option<bool>,
    pub last_packet_bytes: u32,
    pub video_frames: u64,
}

#[derive(Clone, Copy, Default, Debug, Serialize)]
pub struct QueueStats {
    pub container: Option<&'static str>,
    pub packets: usize,
    pub bytes: usize,
    pub span_us: u64,
    pub peak_packets: usize,
    pub peak_bytes: usize,
    pub peak_span_us: u64,
    pub received_bytes: u64,
    pub diagnostic: Diagnostic,
}

/// 不打开连接，不创建后台线程。无音频消费者时应立即释放 Audio。
/// stop 为本次尝试独占的取消令牌。HLS 视频消费者提前退出也会取消本代尚未结束的请求。
pub fn channel(source: LiveStream, stop: Arc<AtomicBool>) -> (Demux, Video, Audio, Metrics) {
    let shared = Arc::new(Shared::new(stop, source.is_hls()));
    (
        Demux {
            source,
            shared: shared.clone(),
        },
        Video(shared.clone()),
        Audio {
            shared: shared.clone(),
            consumer: Mutex::new(()),
        },
        Metrics(shared),
    )
}

fn network(kind: &'static str, description: &'static str) -> MediaError {
    MediaError::new("network", kind, description)
}

impl Demux {
    /// 在输入线程执行。直播 EOF 报给会话控制器，主动取消不算故障。
    pub fn run(self) -> Result<(), MediaError> {
        let result = self.pump();
        let result = if self.shared.stopped(false) {
            Ok(())
        } else {
            result
        };
        if let Err(error) = &result {
            self.shared.failure_at(error.stage, error);
        }
        self.shared.close(result);
        result
    }

    fn pump(&self) -> Result<(), MediaError> {
        let shared = &self.shared;
        if shared.stopped(false) {
            return Ok(());
        }
        let mut input = io::Network::open(&self.source, shared.clone())
            .inspect_err(|e| shared.failure_at("open", e))?;
        let video = input
            .input
            .select(false)
            .inspect_err(|e| shared.failure_at("select", e))?;
        let audio = input.input.select(true);
        let video_index = video.index;
        let audio_index = audio.as_ref().map(|s| s.index).ok();
        shared.publish(video, audio);
        while !shared.stopped(false) {
            let packet = Packet::allocate()?;
            // read 可能阻塞并跨过一次停用与恢复。旧读取得到的音频包不能进入新端点。
            let sound = audio_index.and_then(|_| shared.audio_lane());
            input.read(&packet)?;
            let data = packet.data()?;
            if data.size <= 0 {
                continue;
            }
            if data.stream_index == video_index {
                shared.push(Lane::Video, packet)?;
            } else if Some(data.stream_index) == audio_index
                && let Some(lane) = sound
            {
                shared.push(lane, packet)?;
            }
        }
        Ok(())
    }
}

impl Drop for Demux {
    fn drop(&mut self) {
        // 线程启动失败或异常退出时，也要唤醒等待轨道信息的消费者。
        self.shared
            .close(Err(network("cancelled", "直播输入已释放")));
    }
}

impl Video {
    pub fn decode(
        self,
        cancelled: &AtomicBool,
        on_frame: impl FnMut(Frame) -> bool,
    ) -> Result<DecodeStats, MediaError> {
        decode::run(
            || Ok(Feed::Live(&self.0)),
            cancelled,
            decode::Software,
            on_frame,
        )
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub fn decode_with_mode(
        self,
        mode: player_core::DecoderMode,
        cancelled: &AtomicBool,
        on_frame: impl FnMut(Frame) -> bool,
    ) -> Result<DecodeStats, MediaError> {
        crate::accelerated::run(|| Ok(Feed::Live(&self.0)), mode, cancelled, on_frame)
    }

    #[cfg(windows)]
    pub fn decode_hardware(
        self,
        device: &ID3D11Device,
        cancelled: &AtomicBool,
        on_frame: impl FnMut(HardwareFrame) -> bool,
    ) -> Result<DecodeStats, MediaError> {
        hardware::run_hardware(|| Ok(Feed::Live(&self.0)), device, cancelled, on_frame)
    }
}

impl Drop for Video {
    fn drop(&mut self) {
        self.0.disable(false);
    }
}

impl Audio {
    fn claim(&self) -> Result<std::sync::MutexGuard<'_, ()>, MediaError> {
        self.consumer
            .try_lock()
            .map_err(|_| MediaError::new("audio", "busy", "音频队列只能有一个消费者"))
    }

    /// 音频解码线程结束后暂时放弃音频包，视频与连接继续运行。重复调用无副作用。
    /// 下一次 decode 会接收新包，已取消、关闭或被 disable_audio 永久禁用的队列不会恢复。
    pub fn suspend(&self) -> Result<(), MediaError> {
        let _consumer = self.claim()?;
        self.shared.suspend_audio();
        Ok(())
    }

    /// 设备重建时，结束旧调用后从下一个压缩包接续。不会重连或重放之前的包。
    pub fn decode(
        &self,
        format: AudioFormat,
        cancelled: &AtomicBool,
        sink: impl FnMut(AudioBlock<'_>) -> bool,
    ) -> Result<AudioStats, MediaError> {
        let _consumer = self.claim()?;
        audio::run(
            || {
                // 仅在通过取消与输出格式检查后才恢复入队。
                self.shared.resume_audio(cancelled);
                Ok(Feed::Live(&self.shared))
            },
            format,
            cancelled,
            sink,
        )
    }
}

impl Drop for Audio {
    fn drop(&mut self) {
        self.shared.disable(true);
    }
}

impl Metrics {
    /// 选流完成前返回 None。无需等待输入线程或获取压缩包队列锁。
    pub fn tracks(&self) -> Option<TrackInfo> {
        self.0.metadata.get().copied()
    }

    pub fn snapshot(&self) -> QueueStats {
        self.0.snapshot()
    }

    /// 当前代设备不可用时随时停止音频入队，视频不受影响。下一代重新协商音频。
    pub fn disable_audio(&self) {
        self.0.disable(true);
    }
}
