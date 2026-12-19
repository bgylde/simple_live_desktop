//! 解码线程独占 PulseAudio 连接，兼容 PipeWire 的 pulse 服务和 WSLg。
use super::session::OUTPUT;
use anyhow::{Context as _, Result, bail, ensure};
use libpulse_binding::{
    context::{self, Context},
    def::BufferAttr,
    mainloop::standard::{IterateResult, Mainloop},
    sample::{Format, Spec},
    stream::{self, Latency, SeekMode, Stream},
};
use simple_live_fluent::APP_NAME;
use std::{
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

const FRAME_BYTES: usize = OUTPUT.channels as usize * size_of::<f32>();
const BLOCK_BYTES: u32 = OUTPUT.rate / 100 * FRAME_BYTES as u32; // 10 ms
const OPEN_TIMEOUT: Duration = Duration::from_millis(400);
const WRITE_TIMEOUT: Duration = Duration::from_millis(320);
const FIRST_RETRY: Duration = Duration::from_millis(100);
const MAX_RETRY: Duration = Duration::from_secs(1);
const POLL_INTERVAL: Duration = Duration::from_millis(3);

// None 表示取消。连接、建流和每次等待可写空间都不能无限阻塞退出。
fn wait_for<T>(
    stop: &AtomicBool,
    timeout: Duration,
    mut poll: impl FnMut() -> Result<Option<T>>,
) -> Result<Option<T>> {
    let start = Instant::now();
    while !stop.load(Ordering::Acquire) {
        if let Some(value) = poll()? {
            return Ok(Some(value));
        }
        ensure!(start.elapsed() < timeout, "PulseAudio 输出超时");
        thread::sleep(POLL_INTERVAL);
    }
    Ok(None)
}

// 连接的生存期覆盖流，主循环的生存期覆盖连接。初始化中途取消也会断开连接。
struct Connection {
    context: Context,
    mainloop: Mainloop,
}

impl Connection {
    fn pump(&mut self) -> Result<()> {
        // 只处理已经就绪的事件。限制每轮次数，持续有事件时也能检查取消。
        for _ in 0..8 {
            match self.mainloop.iterate(false) {
                IterateResult::Success(0) => break,
                IterateResult::Success(_) => {}
                _ => bail!("PulseAudio 事件循环已退出"),
            }
        }
        ensure!(self.context.get_state().is_good(), "PulseAudio 连接已断开");
        Ok(())
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.context.disconnect();
    }
}

struct Device {
    stream: Stream,
    connection: Connection,
    opened_at: Instant,
}

impl Device {
    fn open(stop: &AtomicBool) -> Result<Self> {
        ensure!(!stop.load(Ordering::Acquire), "已取消音频输出");
        let start = Instant::now();
        let mainloop = Mainloop::new().context("创建 PulseAudio 事件循环失败")?;
        let context = Context::new(&mainloop, APP_NAME).context("创建 PulseAudio 连接失败")?;
        let mut connection = Connection { context, mainloop };
        connection
            .context
            .connect(None, context::FlagSet::NOAUTOSPAWN, None)
            .context("无法连接 PulseAudio 服务")?;
        wait_for(stop, OPEN_TIMEOUT, || {
            connection.pump()?;
            Ok((connection.context.get_state() == context::State::Ready).then_some(()))
        })?
        .context("已取消音频连接")?;

        let spec = Spec {
            format: Format::FLOAT32NE,
            rate: OUTPUT.rate,
            channels: OUTPUT.channels as u8,
        };
        let mut stream = Stream::new(&mut connection.context, APP_NAME, &spec, None)
            .context("创建 PulseAudio 播放流失败")?;
        let attr = BufferAttr {
            maxlength: BLOCK_BYTES * 16,
            // 包含设备延迟。WSLg 每次约取走 32 ms，给桥接和线程调度留出余量。
            tlength: BLOCK_BYTES * 10,
            prebuf: BLOCK_BYTES * 3,
            minreq: BLOCK_BYTES,
            fragsize: u32::MAX,
        };
        let flags = stream::FlagSet::ADJUST_LATENCY
            | stream::FlagSet::AUTO_TIMING_UPDATE
            | stream::FlagSet::INTERPOLATE_TIMING;
        stream
            .connect_playback(None, Some(&attr), flags, None, None)
            .context("无法连接默认音频输出设备")?;
        wait_for(stop, OPEN_TIMEOUT.saturating_sub(start.elapsed()), || {
            connection.pump()?;
            let state = stream.get_state();
            ensure!(state.is_good(), "PulseAudio 播放流连接失败");
            Ok((state == stream::State::Ready).then_some(()))
        })?
        .context("已取消音频输出")?;
        Ok(Self {
            stream,
            connection,
            opened_at: Instant::now(),
        })
    }

    fn submit(&mut self, bytes: &[u8], stop: &AtomicBool) -> Result<usize> {
        let size = wait_for(stop, WRITE_TIMEOUT, || {
            self.connection.pump()?;
            ensure!(
                self.stream.get_state() == stream::State::Ready,
                "音频输出流已断开"
            );
            let capacity = self.stream.writable_size().context("音频输出不可用")?;
            let frames = capacity.min(bytes.len()) / FRAME_BYTES;
            Ok((frames > 0).then_some(frames * FRAME_BYTES))
        })?;
        let Some(size) = size else {
            return Ok(0);
        };
        self.stream
            .write_copy(&bytes[..size], 0, SeekMode::Relative)?;
        Ok(size)
    }
}

// 设备重连由音频线程推进，不能阻塞视频或反复重开直播连接。
struct Recovery {
    retry_at: Instant,
    backoff: Duration,
}

impl Recovery {
    fn new() -> Self {
        Self {
            retry_at: Instant::now() + FIRST_RETRY,
            backoff: FIRST_RETRY,
        }
    }

    fn postpone(&mut self, now: Instant) {
        self.backoff = (self.backoff * 2).min(MAX_RETRY);
        self.retry_at = now + self.backoff;
    }
}

fn frame_duration(frames: u64) -> Duration {
    Duration::from_nanos(frames * 1_000_000_000 / u64::from(OUTPUT.rate))
}

pub(super) struct Output {
    device: Option<Device>,
    recovery: Option<Recovery>,
    // 下一块 PCM 在单调时钟上的预计起点。跨重连连续累计采样时长，
    // 防止把每次新建设备的缓冲延迟反复计入媒体时间。
    due: Instant,
    submitted: u64,
    skipped: u64,
    played: u64,
}

impl Output {
    pub(super) fn new(stop: &AtomicBool) -> Result<Self> {
        let start = Instant::now();
        let device = Device::open(stop).ok();
        ensure!(!stop.load(Ordering::Acquire), "已取消音频输出");
        Ok(Self {
            recovery: device.is_none().then(Recovery::new),
            due: if device.is_some() {
                Instant::now()
            } else {
                start
            },
            device,
            submitted: 0,
            skipped: 0,
            played: 0,
        })
    }

    pub(super) fn submitted_frames(&self) -> u64 {
        self.submitted
    }

    pub(super) fn is_recovering(&self) -> bool {
        self.recovery.is_some()
    }

    pub(super) fn resume(&mut self) {
        // 用户暂停的时间不算音频欠载。
        self.due = Instant::now();
    }

    // 在下次尝试前仍按每个解码块的到期时间推进，单块最长 10 ms。
    // 若连接已恢复，先跳过重连操作耗时内已经过期的块，再填充新流。
    fn skip_expired(&mut self, frames: u64, stop: &AtomicBool) -> bool {
        let Some(recovery) = &mut self.recovery else {
            return false;
        };
        let end = self.due + frame_duration(frames);
        while !stop.load(Ordering::Acquire) {
            let now = Instant::now();
            if let Some(device) = &self.device {
                // 按恢复时刻固定过期边界，避免实时到达的音频不断被判为过期。
                if end > device.opened_at {
                    self.recovery = None;
                    self.played = self.submitted + self.skipped;
                    return false;
                }
            } else if now >= recovery.retry_at {
                self.device = Device::open(stop).ok();
                if self.device.is_none() {
                    recovery.postpone(Instant::now());
                }
                continue;
            }
            if now >= end {
                self.due = end;
                self.skipped += frames;
                return true;
            }
            thread::sleep((end.min(recovery.retry_at) - now).min(POLL_INTERVAL));
        }
        true
    }

    pub(super) fn write(&mut self, samples: &[f32], stop: &AtomicBool) -> Result<()> {
        ensure!(
            samples.len().is_multiple_of(OUTPUT.channels as usize),
            "立体声采样帧不完整"
        );
        // SAFETY: f32 没有填充字节，流使用本机字节序，write_copy 在返回前复制数据。
        let mut bytes = unsafe {
            std::slice::from_raw_parts(samples.as_ptr().cast::<u8>(), size_of_val(samples))
        };
        while !bytes.is_empty() && !stop.load(Ordering::Acquire) {
            // 直播包本身可能断供。与画面时钟相同，跨秒的断点重新定时。
            let now = Instant::now();
            if now.max(self.due) - now.min(self.due) > Duration::from_secs(1) {
                self.due = now;
            }
            if self.skip_expired((bytes.len() / FRAME_BYTES) as u64, stop) {
                break;
            }
            let device = self.device.as_mut().context("音频输出未初始化")?;
            match device.submit(bytes, stop) {
                Ok(0) => break,
                Ok(size) => {
                    let frames = (size / FRAME_BYTES) as u64;
                    self.submitted += frames;
                    self.due += frame_duration(frames);
                    bytes = &bytes[size..];
                }
                Err(error) => {
                    if stop.load(Ordering::Acquire) {
                        break;
                    }
                    eprintln!("音频输出暂时中断，正在重连，{error}");
                    self.device = None;
                    self.recovery = Some(Recovery::new());
                }
            }
        }
        Ok(())
    }

    pub(super) fn played_frames(&mut self) -> Option<u64> {
        if self.is_recovering() {
            return None;
        }
        // 本地媒体的尾帧等待期间也要提交挂起的写入并接收服务端计时更新。
        let device = self.device.as_mut()?;
        device.connection.pump().ok()?;
        let latency = device.stream.get_latency().ok()?;
        let position = played_position(self.submitted + self.skipped, latency)?;
        self.played = self.played.max(position);
        Some(self.played)
    }
}

// 从已提交的采样帧中减去服务端估算的总延迟，欠载时也不能越过提交位置。
fn played_position(submitted: u64, latency: Latency) -> Option<u64> {
    let pending = match latency {
        Latency::None => return None,
        Latency::Negative(_) => 0,
        Latency::Positive(us) => {
            us.0.saturating_mul(u64::from(OUTPUT.rate))
                .div_ceil(1_000_000)
        }
    };
    submitted.checked_sub(pending).filter(|&n| n > 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use libpulse_binding::time::MicroSeconds;

    #[test]
    fn latency_is_counted_in_stereo_frames_and_bounded_by_submissions() {
        let pending = Latency::Positive(MicroSeconds(10_000));
        assert_eq!(played_position(960, pending), Some(480));
        assert_eq!(played_position(480, pending), None);
        assert_eq!(played_position(100, pending), None);
        assert_eq!(played_position(100, Latency::None), None);
        assert_eq!(
            played_position(100, Latency::Negative(MicroSeconds(1))),
            Some(100)
        );
    }

    #[test]
    fn cancellation_prevents_connection_and_interrupts_wait() -> Result<()> {
        let stop = AtomicBool::new(true);
        assert!(Output::new(&stop).is_err());
        stop.store(false, Ordering::Release);
        let result = wait_for(&stop, WRITE_TIMEOUT, || {
            stop.store(true, Ordering::Release);
            Ok(None::<()>)
        })?;
        assert!(result.is_none());
        stop.store(false, Ordering::Release);
        assert!(wait_for(&stop, Duration::ZERO, || Ok(None::<()>)).is_err());
        Ok(())
    }

    const SILENCE: [f32; BLOCK_BYTES as usize / size_of::<f32>()] =
        [0.; BLOCK_BYTES as usize / size_of::<f32>()];

    #[test]
    fn recovery_skips_stale_blocks_without_advancing_device_or_counting_a_pause() -> Result<()> {
        let stop = AtomicBool::new(false);
        let mut recovery = Recovery::new();
        let now = Instant::now();
        recovery.postpone(now);
        assert_eq!(recovery.retry_at, now + FIRST_RETRY * 2);
        for _ in 0..8 {
            recovery.postpone(now);
        }
        assert_eq!(recovery.retry_at, now + MAX_RETRY);
        let mut output = Output {
            device: None,
            recovery: Some(recovery),
            due: now - Duration::from_millis(500),
            submitted: 480,
            skipped: 0,
            played: 480,
        };
        output.write(&SILENCE, &stop)?;
        assert!(output.is_recovering());
        assert_eq!(output.played_frames(), None);
        assert_eq!(output.submitted_frames(), 480);
        assert_eq!(output.skipped, 480);
        let resumed = Instant::now();
        output.resume();
        output.write(&SILENCE, &stop)?;
        assert!(resumed.elapsed() >= Duration::from_millis(10));
        assert_eq!(output.skipped, 960);
        stop.store(true, Ordering::Release);
        output.write(&SILENCE, &stop)?;
        assert_eq!(output.skipped, 960);
        Ok(())
    }

    // 恢复或重建后，服务端可能先确认可写空间，再异步更新时钟。和播放器一样
    // 逐块提交并读取时钟，避免停止供给后再次欠载，让计时停在旧值上。
    fn play_silence(output: &mut Output, stop: &AtomicBool) -> Result<()> {
        let before = output.submitted + output.skipped;
        let sent = output.submitted;
        let frames = u64::from(OUTPUT.rate / 100);
        for i in 1..=500 {
            output.write(&SILENCE, stop)?;
            assert_eq!(output.submitted + output.skipped, before + i * frames);
            if let Some(played) = output.played_frames() {
                assert!(played <= output.submitted + output.skipped);
                if output.submitted >= sent + 30 * frames && played > sent + output.skipped {
                    return Ok(());
                }
            }
        }
        bail!("连续写入 5 秒静音样本后仍未收到新的播放时钟")
    }

    #[test]
    #[ignore = "需要可用的 PulseAudio、PipeWire Pulse 或 WSLg 默认输出设备"]
    fn pulse_silent_playback_and_cancellation() -> Result<()> {
        let stop = AtomicBool::new(false);
        let mut output = Output::new(&stop)?;
        assert!(output.write(&[0.], &stop).is_err());
        assert_eq!(output.played_frames(), None);
        play_silence(&mut output, &stop)?;
        // 会话暂停时解码线程停止喂入样本。缓冲耗尽后恢复写入，同一条流仍应推进。
        thread::sleep(Duration::from_millis(200));
        play_silence(&mut output, &stop)?;
        stop.store(true, Ordering::Release);
        let before = output.submitted;
        output.write(&SILENCE, &stop)?;
        assert_eq!(output.submitted, before);
        Ok(())
    }

    #[test]
    #[ignore = "需要可用的 PulseAudio、PipeWire Pulse 或 WSLg 默认输出设备"]
    fn pulse_repeated_disconnects_reopen_and_preserve_position() -> Result<()> {
        let stop = AtomicBool::new(false);
        let mut output = Output::new(&stop)?;
        play_silence(&mut output, &stop)?;
        for _ in 0..2 {
            output
                .device
                .as_mut()
                .unwrap()
                .connection
                .context
                .disconnect();
            play_silence(&mut output, &stop)?;
            assert!(!output.is_recovering());
        }
        // 仅挂起自己的静音流，模拟服务仍连接却不再主动取样的情形。
        let before = output.skipped;
        output.device.as_mut().unwrap().stream.cork(None);
        play_silence(&mut output, &stop)?;
        assert!(output.skipped > before);
        assert!(!output.is_recovering());
        Ok(())
    }
}
