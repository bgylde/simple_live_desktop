//! 仅在音频线程持有的 WASAPI 共享模式接口。设备发现与初始化不在填充回调中执行。

use crate::Format;
use anyhow::{Context, Result, bail, ensure};
use std::{
    marker::PhantomData,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    rc::Rc,
    slice,
};
use windows::{
    Win32::{
        Foundation::{HANDLE, WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT},
        Media::{
            Audio::*,
            KernelStreaming::{
                SPEAKER_FRONT_CENTER, SPEAKER_FRONT_LEFT, SPEAKER_FRONT_RIGHT,
                WAVE_FORMAT_EXTENSIBLE,
            },
            Multimedia::{KSDATAFORMAT_SUBTYPE_IEEE_FLOAT, WAVE_FORMAT_IEEE_FLOAT},
        },
        System::{
            Com::{
                CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
                CoUninitialize,
            },
            Threading::{
                CreateEventW, ResetEvent, SetEvent, WaitForMultipleObjects, WaitForSingleObject,
            },
        },
    },
    core::{Error, HSTRING},
};

/// 保证初始化和反初始化在同一线程，含已初始化时的 S_FALSE。
pub struct Com(PhantomData<Rc<()>>);

impl Com {
    pub fn init() -> Result<Self> {
        // SAFETY: 保留参数为空，每次成功调用都由不可跨线程的守卫配对释放。
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        }
        Ok(Self(PhantomData))
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: 本线程持有一次成功的 CoInitializeEx。
        unsafe {
            CoUninitialize();
        }
    }
}

fn enumerator() -> Result<IMMDeviceEnumerator> {
    // SAFETY: 所有调用点均已初始化本线程 COM，使用系统枚举器和对应接口。
    Ok(unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? })
}

fn device_id(device: &IMMDevice) -> Result<String> {
    // SAFETY: GetId 返回的 NUL 结尾字符串由调用方释放。先复制再释放，含转换失败路径。
    let id = unsafe {
        let raw = device.GetId()?;
        ensure!(!raw.is_null(), "WASAPI 未返回设备 ID");
        let result = raw.to_string();
        CoTaskMemFree(Some(raw.0.cast()));
        result
    };
    Ok(id?)
}

pub fn default_id() -> Result<String> {
    let _com = Com::init()?;
    // SAFETY: 在已初始化的 COM 线程查询系统当前的多媒体输出。
    let device = unsafe { enumerator()?.GetDefaultAudioEndpoint(eRender, eMultimedia)? };
    device_id(&device)
}

pub fn endpoints() -> Result<Vec<String>> {
    let _com = Com::init()?;
    let devices = enumerator()?;
    // SAFETY: 集合和元素在本线程持有，索引来自同一个集合。
    unsafe {
        let active = devices.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        let count = active.GetCount()?;
        let mut ids = Vec::with_capacity(count as usize);
        for index in 0..count {
            ids.push(device_id(&active.Item(index)?)?);
        }
        // 拔出最后一台设备时默认端点可能已不存在。
        if let Ok(default) = devices.GetDefaultAudioEndpoint(eRender, eMultimedia) {
            let default = device_id(&default)?;
            if let Some(index) = ids.iter().position(|id| *id == default) {
                ids.swap(0, index);
            }
        }
        Ok(ids)
    }
}

struct Mix(*mut WAVEFORMATEX);
impl Drop for Mix {
    fn drop(&mut self) {
        // SAFETY: 唯一所有者，GetMixFormat 返回的分配由 COM 任务分配器释放。
        unsafe {
            CoTaskMemFree(Some(self.0.cast()));
        }
    }
}

impl Mix {
    fn format(&self) -> Result<Format> {
        ensure!(!self.0.is_null(), "WASAPI 未返回混音格式");
        // SAFETY: Mix 只封装 GetMixFormat 的成功返回值，结构至少有 WAVEFORMATEX 头。
        let header = unsafe { *self.0 };
        let channels = header.nChannels;
        let rate = header.nSamplesPerSec;
        let mut mask = 0;
        let is_float = match header.wFormatTag as u32 {
            WAVE_FORMAT_IEEE_FLOAT => true,
            WAVE_FORMAT_EXTENSIBLE => {
                ensure!(
                    usize::from(header.cbSize)
                        >= size_of::<WAVEFORMATEXTENSIBLE>() - size_of::<WAVEFORMATEX>(),
                    "WASAPI 扩展格式头不完整"
                );
                // SAFETY: 标记及 cbSize 确认扩展体存在，packed 结构按值读取，不创建未对齐引用。
                let ext = unsafe { self.0.cast::<WAVEFORMATEXTENSIBLE>().read_unaligned() };
                mask = ext.dwChannelMask;
                let subformat = ext.SubFormat;
                subformat == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT
            }
            _ => false,
        };
        ensure!(
            is_float && header.wBitsPerSample == 32,
            "WASAPI 当前只支持交错 float32 混音格式"
        );
        ensure!(
            rate != 0 && (1..=32).contains(&channels) && header.nBlockAlign == channels * 4,
            "WASAPI 混音参数无效"
        );
        if mask == 0 {
            mask = match channels {
                1 => SPEAKER_FRONT_CENTER,
                2 => SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT,
                _ => bail!("WASAPI 多声道布局未知"),
            };
        }
        ensure!(
            mask.count_ones() == channels.into(),
            "WASAPI 声道掩码不匹配"
        );
        Ok(Format {
            rate,
            channels,
            mask,
        })
    }
}

/// 内核自动重置事件。命令事件由共享状态持有，设备事件只归输出线程所有。
pub(crate) struct Event(OwnedHandle);

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Wake {
    Command,
    Device,
    Timeout,
}

impl Event {
    pub fn new() -> Result<Self> {
        // SAFETY: 成功取得匿名、不可继承的事件，唯一一次将其所有权交给 OwnedHandle。
        let owned =
            unsafe { OwnedHandle::from_raw_handle(CreateEventW(None, false, false, None)?.0) };
        Ok(Self(owned))
    }

    fn raw(&self) -> HANDLE {
        HANDLE(self.0.as_raw_handle())
    }

    pub fn signal(&self) {
        // SAFETY: 事件在整个调用期间存活，由 CreateEventW 以可设置信号权限创建。
        let _ = unsafe { SetEvent(self.raw()) };
    }

    pub fn wait(&self, ms: u32) -> Result<bool> {
        // SAFETY: 等待期间持有事件借用，不能关闭其句柄。
        match unsafe { WaitForSingleObject(self.raw(), ms) } {
            WAIT_OBJECT_0 => Ok(true),
            WAIT_TIMEOUT => Ok(false),
            WAIT_FAILED => Err(Error::from_thread().into()),
            _ => bail!("WASAPI 事件等待返回意外状态"),
        }
    }

    fn wait_for_device(&self, device: &Event, ms: u32) -> Result<Wake> {
        // SAFETY: 两个不同的有效句柄在等待期间均被借用。命令排在前面，
        // 同时就绪时优先读取最新意图，未消费的设备事件仍保持有信号。
        match unsafe { WaitForMultipleObjects(&[self.raw(), device.raw()], false, ms) } {
            WAIT_OBJECT_0 => Ok(Wake::Command),
            event if event.0 == WAIT_OBJECT_0.0 + 1 => Ok(Wake::Device),
            WAIT_TIMEOUT => Ok(Wake::Timeout),
            WAIT_FAILED => Err(Error::from_thread().into()),
            _ => bail!("WASAPI 组合等待返回意外状态"),
        }
    }
}

/// 声音服务接口先于客户端释放，随后关闭事件，最后归还本线程的 COM 引用。
pub struct Endpoint {
    render: IAudioRenderClient,
    clock: IAudioClock,
    client: IAudioClient,
    event: Event,
    format: Format,
    capacity: u32,
    frequency: u64,
    latency_us: i64,
    _com: Com,
}

impl Endpoint {
    pub fn open(id: &str) -> Result<Self> {
        ensure!(!id.is_empty() && !id.contains('\0'), "音频设备 ID 无效");
        let com = Com::init()?;
        let devices = enumerator()?;
        // SAFETY: 当前线程完成 COM 初始化。事件先于客户端创建，失败路径也保证逆序释放。
        // 共享、事件驱动模式的时长和周期均为 0，由音频引擎选择实际帧数。
        unsafe {
            let event = Event::new()?;
            let device = devices.GetDevice(&HSTRING::from(id))?;
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            let mix = Mix(client.GetMixFormat()?);
            let format = mix.format()?;
            client
                .Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    AUDCLNT_STREAMFLAGS_EVENTCALLBACK | AUDCLNT_STREAMFLAGS_NOPERSIST,
                    0,
                    0,
                    mix.0,
                    None,
                )
                .context("WASAPI Initialize")?;
            client.SetEventHandle(event.raw())?;
            let capacity = client.GetBufferSize()?;
            let latency_us = client.GetStreamLatency()? / 10;
            let render = client.GetService()?;
            let clock: IAudioClock = client.GetService()?;
            let frequency = clock.GetFrequency()?;
            ensure!(
                capacity > 0
                    && (capacity as usize)
                        <= isize::MAX as usize / format.channels as usize / size_of::<f32>()
                    && frequency != 0,
                "WASAPI 缓冲区或时钟频率无效"
            );
            Ok(Self {
                render,
                clock,
                client,
                event,
                format,
                capacity,
                frequency,
                latency_us,
                _com: com,
            })
        }
    }
}

// 渲染循环只依赖这些设备操作。生产使用静态分派，测试可独立驱动设备时钟和队列。
pub(crate) trait RenderDevice {
    fn format(&self) -> Format;
    fn capacity(&self) -> u32;
    fn frequency(&self) -> u64;
    fn latency_us(&self) -> i64;
    fn padding(&self) -> Result<u32>;
    fn position(&self) -> Result<u64>;
    fn wait(&self, command: &Event, ms: u32) -> Result<Wake>;
    fn start(&self) -> Result<()>;
    fn stop(&self) -> Result<()>;
    fn reset(&self) -> Result<()>;
    fn write(&mut self, frames: u32, fill: impl FnOnce(&mut [f32])) -> Result<()>;
}

impl RenderDevice for Endpoint {
    fn format(&self) -> Format {
        self.format
    }
    fn capacity(&self) -> u32 {
        self.capacity
    }
    fn frequency(&self) -> u64 {
        self.frequency
    }
    /// 引擎报告的流延迟上界。不要再次从设备播放位置中扣除。
    fn latency_us(&self) -> i64 {
        self.latency_us
    }

    fn padding(&self) -> Result<u32> {
        // SAFETY: 客户端在本线程上已初始化，查询不会转移所有权。
        Ok(unsafe { self.client.GetCurrentPadding()? })
    }

    /// 返回原始设备位置。单位由 frequency 决定，不能假设等于音频帧数。
    fn position(&self) -> Result<u64> {
        let mut position = 0;
        // SAFETY: 本线程持有时钟服务，位置输出可写，不请求 QPC 时间戳。
        unsafe {
            self.clock.GetPosition(&mut position, None)?;
        }
        Ok(position)
    }

    fn wait(&self, command: &Event, ms: u32) -> Result<Wake> {
        command.wait_for_device(&self.event, ms)
    }

    fn start(&self) -> Result<()> {
        // SAFETY: 初始化完成且已关联事件，当前没有未释放的包。
        unsafe { self.client.Start()? }
        Ok(())
    }

    fn stop(&self) -> Result<()> {
        // SAFETY: 客户端未被其他线程访问，不会与 write 重入。
        unsafe { self.client.Stop()? }
        Ok(())
    }

    fn reset(&self) -> Result<()> {
        // SAFETY: 由拥有者先 Stop。Reset 成功后清除旧事件信号。
        unsafe {
            self.client.Reset()?;
            ResetEvent(self.event.raw())?;
        }
        Ok(())
    }

    fn write(&mut self, frames: u32, fill: impl FnOnce(&mut [f32])) -> Result<()> {
        if frames == 0 {
            return Ok(());
        }
        ensure!(frames <= self.capacity, "写入帧数大于 WASAPI 缓冲区");
        let count = frames as usize * self.format.channels as usize;
        // SAFETY: 成功时独占 frames 个交错 float32 帧。Packet 覆盖所有返回路径。
        let raw = unsafe { self.render.GetBuffer(frames)? }.cast::<f32>();
        let packet = Packet {
            render: &self.render,
            frames,
        };
        ensure!(
            !raw.is_null() && raw.is_aligned(),
            "WASAPI 返回未对齐的缓冲区"
        );
        // SAFETY: 已验证块字节数、容量及指针对齐。先写静音再构造已初始化的切片，
        // 调用方只在 ReleaseBuffer 之前借用。闭包是 Rust 调用，不跨 FFI 展开。
        let samples = unsafe {
            raw.write_bytes(0, count);
            slice::from_raw_parts_mut(raw, count)
        };
        fill(samples);
        packet.commit()
    }
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        let _ = self.stop();
        let _ = self.reset();
    }
}

struct Packet<'a> {
    render: &'a IAudioRenderClient,
    frames: u32,
}

impl Packet<'_> {
    fn commit(mut self) -> Result<()> {
        let frames = std::mem::take(&mut self.frames);
        // SAFETY: 已填写恰好 GetBuffer 请求的帧数，同一线程仅归还一次。
        unsafe { self.render.ReleaseBuffer(frames, 0)? }
        Ok(())
    }
}

impl Drop for Packet<'_> {
    fn drop(&mut self) {
        if self.frames != 0 {
            // SAFETY: 异常返回或填充闭包展开时归还已获取的包，以静音丢弃未完成的内容。
            unsafe {
                let _ = self
                    .render
                    .ReleaseBuffer(self.frames, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn parse(mut wave: WAVEFORMATEXTENSIBLE) -> Result<Format> {
        // 测试结构位于栈上，不能调用 Mix 的 CoTaskMemFree。
        let mix = std::mem::ManuallyDrop::new(Mix(&raw mut wave.Format));
        mix.format()
    }

    #[test]
    fn command_precedes_device_and_both_events_are_consumed_once() -> Result<()> {
        let command = Event::new()?;
        let device = Event::new()?;
        device.signal();
        command.signal();
        command.signal();
        assert_eq!(command.wait_for_device(&device, 0)?, Wake::Command);
        assert_eq!(command.wait_for_device(&device, 0)?, Wake::Device);
        assert_eq!(command.wait_for_device(&device, 0)?, Wake::Timeout);
        Ok(())
    }

    #[test]
    fn mix_format_validation() -> Result<()> {
        let mut wave = WAVEFORMATEXTENSIBLE {
            Format: WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_EXTENSIBLE as u16,
                nChannels: 6,
                nSamplesPerSec: 48_000,
                nBlockAlign: 24,
                wBitsPerSample: 32,
                cbSize: 22,
                ..Default::default()
            },
            dwChannelMask: 0x3f,
            SubFormat: KSDATAFORMAT_SUBTYPE_IEEE_FLOAT,
            ..Default::default()
        };
        assert_eq!(
            parse(wave)?,
            Format {
                rate: 48_000,
                channels: 6,
                mask: 0x3f
            }
        );
        wave.dwChannelMask = 3;
        assert!(parse(wave).is_err());
        wave.dwChannelMask = 0x3f;
        wave.Format.cbSize = 20;
        assert!(parse(wave).is_err());
        wave.Format.cbSize = 22;
        wave.SubFormat = Default::default();
        assert!(parse(wave).is_err());
        wave.Format.wFormatTag = WAVE_FORMAT_IEEE_FLOAT as u16;
        wave.Format.nChannels = 2;
        assert!(parse(wave).is_err());
        wave.Format.nBlockAlign = 8;
        assert_eq!(parse(wave)?.mask, 3);
        Ok(())
    }

    #[test]
    #[ignore = "仅默认设备数字静音，记录暂停前后真实播放头"]
    fn silent_clock_transition() -> Result<()> {
        let mut e = Endpoint::open(&default_id()?)?;
        let capacity = e.capacity();
        let rate = e.format().rate;
        let frequency = e.frequency();
        let mut submitted = capacity;
        e.write(capacity, |s| s.fill(0.))?;
        e.start()?;
        let at = Instant::now();
        let probe = |e: &Endpoint, step: &str, submitted: u32| -> Result<()> {
            let position = e.position()?;
            let padding = e.padding()?;
            let rendered_us = position * 1_000_000 / frequency;
            let consumed_us = u64::from(submitted - padding) * 1_000_000 / u64::from(rate);
            println!(
                "step={step} t={}us tick={position} media={rendered_us}us pad={padding} consumed={consumed_us}us",
                at.elapsed().as_micros()
            );
            Ok(())
        };
        for i in 0..18 {
            ensure!(e.event.wait(100)?);
            let frames = capacity - e.padding()?;
            e.write(frames, |s| s.fill(0.))?;
            submitted += frames;
            if i >= 7 {
                probe(&e, "play", submitted)?;
            }
            if i == 9 {
                std::thread::sleep(Duration::from_millis(3));
                probe(&e, "before", submitted)?;
                e.stop()?;
                probe(&e, "stop", submitted)?;
                std::thread::sleep(Duration::from_millis(35));
                probe(&e, "held", submitted)?;
                e.start()?;
                probe(&e, "resume", submitted)?;
            }
        }
        Ok(())
    }

    #[test]
    #[ignore = "需要活动的 WASAPI 输出设备，只提交全零 PCM"]
    fn silent_endpoints() -> Result<()> {
        let _com = Com::init()?;
        let ids = endpoints()?;
        eprintln!("active wasapi endpoints={}", ids.len());
        assert_eq!(ids.first(), Some(&default_id()?));
        for (i, id) in ids.iter().enumerate() {
            let mut e = Endpoint::open(id)?;
            eprintln!(
                "endpoint[{i}] format={:?} capacity={} frequency={} latency_us={}",
                e.format(),
                e.capacity(),
                e.frequency(),
                e.latency_us()
            );
            let channels = usize::from(e.format().channels);
            let capacity = e.capacity();
            e.write(capacity, |samples| {
                assert_eq!(samples.len(), capacity as usize * channels);
                samples.fill(0.);
            })?;
            let start = e.position()?;
            e.start()?;
            let deadline = Instant::now() + Duration::from_secs(2);
            let mut ticks = 0;
            while ticks < 10 && Instant::now() < deadline {
                if e.event.wait(50)? {
                    e.write(capacity - e.padding()?, |s| s.fill(0.))?;
                    ticks += 1;
                }
            }
            e.stop()?;
            let end = e.position()?;
            eprintln!("events={ticks} raw_clock={start}..{end}");
            assert_eq!(ticks, 10);
            assert!(end > start);
            e.reset()?;
            assert_eq!(e.padding()?, 0);
        }
        Ok(())
    }
}
