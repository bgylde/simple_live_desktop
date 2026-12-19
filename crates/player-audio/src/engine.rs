mod recovery;

use crate::{Format, output, pcm::Producer, wasapi};
use anyhow::Result;
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    sync::{
        Arc, Mutex,
        atomic::{
            AtomicBool, AtomicI64, AtomicU8, AtomicU32, AtomicU64,
            Ordering::{AcqRel, Acquire, Release},
        },
    },
    thread::{self, JoinHandle, Thread},
    time::{Duration, Instant},
};
use windows::{
    Win32::Foundation::ERROR_NOT_FOUND,
    core::{Error as WindowsError, HRESULT},
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Starting,
    Playing,
    Paused,
    Rebuilding,
    Ended,
    NoTrack,
    Unavailable,
    Failed,
}

impl State {
    pub fn name(self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::Playing => "playing",
            Self::Paused => "paused",
            Self::Rebuilding => "rebuilding",
            Self::Ended => "ended",
            Self::NoTrack => "no_track",
            Self::Unavailable => "unavailable",
            Self::Failed => "failed",
        }
    }
}

/// 同一输出上最近一次实际启播的间断。记录两端原始 PTS，供视频核对，
/// 避免把单独的音频乱序或暂停、换设备误判为共同跳变。
#[derive(Clone, Copy, Debug, Default)]
pub struct SegmentChange {
    pub serial: u64,
    pub end_us: i64,
    pub start_us: i64,
}

impl SegmentChange {
    pub fn accounted_us(self) -> i64 {
        if self.start_us.abs_diff(self.end_us) > 1_000_000 {
            self.start_us.saturating_sub(self.end_us)
        } else {
            0
        }
    }
}

/// 可覆盖的观测快照。position 保持设备原始读数，us 为映射后的媒体时间，
/// 包括采样可证实的 Stop 前跳纠正及恢复时的平台期内插。
#[derive(Clone, Copy, Debug)]
pub struct Snapshot {
    pub state: State,
    pub format: Option<Format>,
    pub endpoint: Option<u64>,
    pub capacity: u32,
    pub frequency: u64,
    pub latency_us: i64,
    pub switches: u32,
    /// 无活动端点，但管理线程尚在，视频可以按单调时钟继续。
    pub waiting_endpoint: bool,
    pub outages: u32,
    /// 无声阶段之后实际成功 Start 的次数。仅发现设备不计成功。
    pub recoveries: u32,
    pub(crate) recovery_pending: bool,
    pub underruns: u64,
    pub padded_frames: u64,
    /// 当前端点的生产端已生成、用于衔接直播 PTS 空隙的静音采样帧数。
    pub gap_frames: u64,
    pub submitted: u64,
    pub queued: u32,
    pub peak_queued: u32,
    pub padding: u32,
    pub peak_padding: u32,
    pub position: u64,
    pub us: Option<i64>,
    pub first_us: Option<i64>,
    /// 同一播放源内实际启播的 PCM 段之间累计的大幅时间戳跳变，可正可负。
    /// us 与各项暂停、恢复游标仍保留原始媒体时间。
    pub discontinuity_us: i64,
    pub last_change: SegmentChange,
    /// 实际完成的 Stop + GetPosition 次数。不计合并的请求及启动前暂停。
    pub pause_count: u64,
    /// 最近一次暂停后读回的媒体时间和同次原始设备位置，不随恢复播放而前进。
    pub pause_us: Option<i64>,
    pub pause_position: Option<u64>,
    /// Stop 调用前后用同一播放头换算的设备位置及其有符号差。暂停瞬间才采集。
    pub pause_before_us: Option<i64>,
    pub pause_advance_us: Option<i64>,
    /// 从同一个暂停请求起算，分别到调用 Stop 前、Stop 后取回设备位置。
    pub pause_wake_us: Option<u64>,
    pub pause_latency_us: Option<u64>,
    /// 与最近一次实际暂停配对的恢复请求至 Start 返回。尚未恢复时为空。
    pub resume_latency_us: Option<u64>,
    pub gain: f32,
    pub input_peak: f32,
    pub output_peak: f32,
    pub(crate) end: i64,
    pub(crate) restart_ceiling: Option<i64>,
    pub(crate) at: Instant,
}

impl Default for Snapshot {
    fn default() -> Self {
        Self {
            state: State::Starting,
            format: None,
            endpoint: None,
            capacity: 0,
            frequency: 0,
            latency_us: 0,
            switches: 0,
            waiting_endpoint: false,
            outages: 0,
            recoveries: 0,
            recovery_pending: false,
            underruns: 0,
            padded_frames: 0,
            gap_frames: 0,
            submitted: 0,
            queued: 0,
            peak_queued: 0,
            padding: 0,
            peak_padding: 0,
            position: 0,
            us: None,
            first_us: None,
            discontinuity_us: 0,
            last_change: SegmentChange::default(),
            pause_count: 0,
            pause_us: None,
            pause_position: None,
            pause_before_us: None,
            pause_advance_us: None,
            pause_wake_us: None,
            pause_latency_us: None,
            resume_latency_us: None,
            gain: 0.,
            input_peak: 0.,
            output_peak: 0.,
            end: 0,
            restart_ceiling: None,
            at: Instant::now(),
        }
    }
}

impl Snapshot {
    /// 直播在等待首包时要继续消耗视频，避免队列已满阻塞复用连接上的音频。
    pub fn waiting_first_pcm(&self) -> bool {
        self.state == State::Rebuilding && self.recovery_pending && self.queued == 0
    }

    /// 两次设备事件之间只内插到已提交的有效 PCM 末端。暂停和设备重开时禁止外推。
    pub fn media_us(&self) -> Option<i64> {
        let us = self.us?;
        Some(if self.state == State::Playing {
            us.saturating_add(self.at.elapsed().as_micros().min(i64::MAX as u128) as i64)
                .min(self.restart_ceiling.unwrap_or(self.end))
        } else {
            us
        })
    }

    pub(crate) fn paused_at(
        &mut self,
        request: Instant,
        before_stop: Instant,
        stopped: Instant,
        raw: (i64, i64),
        position: u64,
        us: i64,
    ) {
        self.state = State::Paused;
        self.pause_count = self.pause_count.saturating_add(1);
        self.position = position;
        self.pause_position = Some(position);
        self.at = stopped;
        self.us = Some(us);
        self.pause_us = Some(us);
        self.pause_before_us = Some(raw.0);
        self.pause_advance_us = Some(raw.1.saturating_sub(raw.0));
        self.pause_wake_us = Some(elapsed_us(request, before_stop));
        self.pause_latency_us = Some(elapsed_us(request, stopped));
        self.resume_latency_us = None;
    }
}

pub(crate) fn elapsed_us(start: Instant, end: Instant) -> u64 {
    end.saturating_duration_since(start)
        .as_micros()
        .min(u128::from(u64::MAX)) as u64
}

/// 一次原子读取同时取得期望状态和对应请求的时间。事件本身可以合并，
/// 无需请求队列。仅在意图改变时读取请求时间。
pub(crate) struct Commands {
    pub event: wasapi::Event,
    epoch: Instant,
    // 低位表示暂停，高 63 位为相对创建时刻的纳秒。
    intent: AtomicU64,
}

impl Commands {
    fn new() -> Result<Self> {
        Ok(Self {
            event: wasapi::Event::new()?,
            epoch: Instant::now(),
            intent: AtomicU64::new(0),
        })
    }

    fn request(&self, paused: bool) {
        let mut prev = self.intent.load(Acquire);
        while (prev & 1 != 0) != paused {
            let nanos = self
                .epoch
                .elapsed()
                .as_nanos()
                .min(u128::from(u64::MAX >> 1)) as u64;
            let value = (nanos << 1) | u64::from(paused);
            match self
                .intent
                .compare_exchange_weak(prev, value, AcqRel, Acquire)
            {
                Ok(_) => {
                    self.event.signal();
                    break;
                }
                Err(actual) => prev = actual,
            }
        }
    }

    pub fn pause_request(&self) -> Option<Instant> {
        let intent = self.intent.load(Acquire);
        (intent & 1 != 0).then(|| self.epoch + Duration::from_nanos(intent >> 1))
    }

    /// 暂停时只有恢复或管理线程的停止命令可唤醒，不消费设备事件。
    pub fn wait_running(&self, stop: &AtomicBool) -> Result<Option<Instant>> {
        loop {
            if stop.load(Acquire) {
                return Ok(None);
            }
            let intent = self.intent.load(Acquire);
            if intent & 1 == 0 {
                return Ok(Some(self.epoch + Duration::from_nanos(intent >> 1)));
            }
            self.event.wait(u32::MAX)?;
        }
    }
}

pub(crate) struct Shared {
    pub snapshot: Mutex<Snapshot>,
    pub commands: Commands,
    pub gain: AtomicU32,
    pub video: AtomicI64,
    pub(crate) silent_cursor: AtomicI64,
    quit: AtomicBool,
    output: Arc<OutputPreference>,
}

impl Shared {
    pub(crate) fn publish(&self, data: Snapshot) {
        // 设备线程从不等待 UI，锁忙时保留上次快照。
        if let Ok(mut slot) = self.snapshot.try_lock() {
            *slot = data;
        }
    }
    pub(crate) fn get(&self) -> Snapshot {
        *self.snapshot.lock().unwrap()
    }
    pub(crate) fn store(&self, data: Snapshot) {
        *self.snapshot.lock().unwrap() = data;
    }
}

pub struct Control {
    shared: Arc<Shared>,
    manager: Thread,
}

impl Control {
    pub fn snapshot(&self) -> Snapshot {
        self.shared.get()
    }
    pub fn video_ready(&self, pts: i64) {
        self.shared.video.store(pts.max(i64::MIN + 1), Release);
        self.shared.commands.event.signal();
    }
    /// 无声阶段由调度端传入当前媒体位置。重开时跳过已由单调时钟覆盖的部分。
    pub fn silent_position(&self, pts: i64) {
        self.shared
            .silent_cursor
            .store(pts.max(i64::MIN + 1), Release);
    }
    pub fn pause(&self, paused: bool) {
        self.shared.commands.request(paused);
    }
    pub fn volume(&self, value: f32, muted: bool) {
        let gain = if muted || !value.is_finite() {
            0.
        } else {
            value.clamp(0., 1.)
        };
        self.shared.gain.store(gain.to_bits(), Release);
    }
    /// 只切换此播放器的输出，不更改 Windows 默认设备。
    pub fn switch(&self, next: bool) {
        self.shared.output.request(next);
        self.manager.unpark();
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        self.shared.quit.store(true, Release);
        self.manager.unpark();
    }
}

pub(crate) type Decode = dyn Fn(&mut Producer, &AtomicBool) -> Result<bool> + Send + Sync;

/// 每次成功打开新端点后，在新的解码线程上调用 decode。无音轨时返回 Ok(false)。
/// 丢弃 Control 仅请求停止，调用方应在离开 UI 事件循环后 join。
pub fn spawn(
    decode: impl Fn(&mut Producer, &AtomicBool) -> Result<bool> + Send + Sync + 'static,
) -> Result<(Control, JoinHandle<()>)> {
    spawn_with_output(Arc::default(), decode)
}

/// 直播重建时只沿用同一播放器的输出选择。启动前应先回收上一代的设备线程。
pub fn spawn_with_output(
    output: Arc<OutputPreference>,
    decode: impl Fn(&mut Producer, &AtomicBool) -> Result<bool> + Send + Sync + 'static,
) -> Result<(Control, JoinHandle<()>)> {
    spawn_inner(output, None, decode)
}

type Suspend = dyn Fn() -> Result<()> + Send;

/// 对可暂停音频分流的来源启用端点恢复。旧解码线程退出后才调用 suspend。
/// 同一来源可多次 suspend 和启动。直播必须在 suspend 中取消音频背压。
pub fn spawn_recoverable(
    output: Arc<OutputPreference>,
    suspend: impl Fn() -> Result<()> + Send + 'static,
    decode: impl Fn(&mut Producer, &AtomicBool) -> Result<bool> + Send + Sync + 'static,
) -> Result<(Control, JoinHandle<()>)> {
    spawn_inner(output, Some(Box::new(suspend)), decode)
}

fn spawn_inner(
    output: Arc<OutputPreference>,
    suspend: Option<Box<Suspend>>,
    decode: impl Fn(&mut Producer, &AtomicBool) -> Result<bool> + Send + Sync + 'static,
) -> Result<(Control, JoinHandle<()>)> {
    let shared = Arc::new(Shared {
        snapshot: Mutex::new(Snapshot::default()),
        commands: Commands::new()?,
        gain: AtomicU32::new(0),
        video: AtomicI64::new(i64::MIN),
        silent_cursor: AtomicI64::new(i64::MIN),
        quit: AtomicBool::new(false),
        output,
    });
    let service = shared.clone();
    let handle = thread::Builder::new()
        .name("audio-device".into())
        .spawn(move || {
            if let Err(error) = manage(&service, Arc::new(decode), suspend.as_deref()) {
                eprintln!("audio unavailable: {error:#}");
                let mut snapshot = service.snapshot.lock().unwrap();
                snapshot.waiting_endpoint = false;
                snapshot.state = State::Unavailable;
            }
        })?;
    Ok((
        Control {
            shared,
            manager: handle.thread().clone(),
        },
        handle,
    ))
}

fn tag(id: &str) -> u64 {
    let mut hash = DefaultHasher::new();
    id.hash(&mut hash);
    hash.finish()
}

/// 单个播放器的选择和待处理请求。端点 ID 仅在内存中保存，不进入快照或日志。
#[derive(Default)]
pub struct OutputPreference {
    pinned: Mutex<Option<String>>,
    change: AtomicU8,
}

impl OutputPreference {
    fn request(&self, next: bool) {
        self.change.store(if next { 1 } else { 2 }, Release);
    }

    fn follow_default(&self) {
        *self.pinned.lock().unwrap() = None;
    }

    // 在设备管理线程消费请求。若按键后立即暂停，下一代首次打开前仍会消费该请求。
    fn select(
        &self,
        current: Option<&str>,
        default: impl FnOnce() -> Result<String>,
        endpoints: impl FnOnce() -> Result<Vec<String>>,
    ) -> Result<String> {
        let change = self.change.swap(0, AcqRel);
        if change == 2 {
            self.follow_default();
        }
        let id = if change == 1
            && let Some(current) = current
        {
            current.to_owned()
        } else {
            let pinned = self.pinned.lock().unwrap().clone();
            pinned.map_or_else(default, Ok)?
        };
        if change == 1
            && let Ok(ids) = endpoints()
            && !ids.is_empty()
        {
            // 手选输出被拔出后，用户仍能用“下一设备”切到第一个活动端点。
            let next = ids[ids
                .iter()
                .position(|d| d == &id)
                .map_or(0, |i| (i + 1) % ids.len())]
            .clone();
            *self.pinned.lock().unwrap() = Some(next.clone());
            return Ok(next);
        }
        Ok(id)
    }
}

// 直播的两条轨道共用压缩包预算。只给已播放端点短暂重新出现的机会，
// 时间从旧输出结束起算，包含管理线程收到通知前的延迟。首次打开不走等待。
const REOPEN_LIMIT: Duration = Duration::from_millis(750);
const REOPEN_STEP: Duration = Duration::from_millis(100);
const REOPEN_RETRIES: usize = 6;

fn reopen_endpoint(
    quit: &AtomicBool,
    ended: Option<Instant>,
    mut select: impl FnMut() -> Result<String>,
    now: impl Fn() -> Instant,
    mut wait: impl FnMut(Duration),
) -> Result<Option<String>> {
    let deadline = ended.map(|at| at + REOPEN_LIMIT);
    let mut retries = REOPEN_RETRIES;
    loop {
        if quit.load(Acquire) {
            return Ok(None);
        }
        let result = select();
        if quit.load(Acquire) {
            return Ok(None);
        }
        let error = match result {
            Ok(_) if retries < REOPEN_RETRIES && deadline.is_some_and(|limit| now() >= limit) => {
                return Err(
                    WindowsError::from_hresult(HRESULT::from_win32(ERROR_NOT_FOUND.0)).into(),
                );
            }
            Ok(next) => return Ok(Some(next)),
            Err(e) => e,
        };
        // GetDefaultAudioEndpoint 在暂时没有活动渲染设备时返回 E_NOTFOUND。
        // COM 初始化、权限和其他故障不重试。
        let missing = recovery::missing(&error);
        let Some(limit) = deadline.filter(|_| missing && retries > 0) else {
            return Err(error);
        };
        if limit.saturating_duration_since(now()) <= REOPEN_STEP {
            return Err(error);
        }
        // Control::switch 和 Drop 均会 unpark 管理线程，唤醒后重新读取最新选择。
        retries -= 1;
        wait(REOPEN_STEP);
        if now() >= limit && !quit.load(Acquire) {
            return Err(error);
        }
    }
}

/// 枚举、默认设备检测、加入旧线程都与填充 PCM 的实时路径隔离。
fn manage(s: &Arc<Shared>, decode: Arc<Decode>, suspend: Option<&Suspend>) -> Result<()> {
    let _com = wasapi::Com::init()?;
    let select = |current: Option<&str>| {
        s.output
            .select(current, wasapi::default_id, wasapi::endpoints)
    };
    let wait = |current: Option<&str>, error| {
        recovery::wait(
            s,
            suspend,
            error,
            || {
                let id = select(current)?;
                // 手选目标可能已被拔出。只在休眠期间检查选择的设备是否真的存在。
                if s.output.pinned.lock().unwrap().is_some() && !wasapi::endpoints()?.contains(&id)
                {
                    return Ok(None);
                }
                Ok(Some(id))
            },
            thread::park_timeout,
        )
    };
    let mut id = match select(None) {
        Ok(id) => id,
        Err(e) if recovery::missing(&e) => {
            let Some(id) = wait(None, e)? else {
                return Ok(());
            };
            id
        }
        Err(e) => return Err(e),
    };
    let mut retried = false;
    while !s.quit.load(Acquire) {
        let stop = Arc::new(AtomicBool::new(false));
        let cancel = stop.clone();
        let source = decode.clone();
        let shared = s.clone();
        let target = id.clone();
        let manager = thread::current();
        let handle = thread::Builder::new()
            .name("wasapi-output".into())
            .spawn(move || {
                let result = output::run(&shared, &target, tag(&target), source, cancel.clone());
                let ended = Instant::now();
                // unpark 可能先于 JoinHandle::is_finished 变为 true，避免再等一轮 350ms。
                cancel.store(true, Release);
                manager.unpark();
                (result, ended)
            })?;
        let mut switch = None;
        loop {
            thread::park_timeout(Duration::from_millis(350));
            if s.quit.load(Acquire) || stop.load(Acquire) || handle.is_finished() {
                break;
            }
            if let Ok(next) = select(Some(&id))
                && next != id
            {
                switch = Some(next);
                break;
            }
        }
        stop.store(true, Release);
        // 即使输出停在没有设备回调的 Paused，也能在 join 前离开等待。
        // 旧线程退出后才启动下一端点，单个自动重置事件始终只有一个消费者。
        s.commands.event.signal();
        let (result, ended) = handle
            .join()
            .map_err(|_| anyhow::anyhow!("音频输出线程异常"))?;
        if s.quit.load(Acquire) {
            break;
        }
        if switch.is_none() && result.is_ok() {
            break;
        }
        let mut snapshot = s.get();
        let was_playing = snapshot.us.is_some();
        // 端点完成实际播放后，下一次设备变动是独立故障。连续打开失败仍只重开一次。
        if snapshot.position > 0 && matches!(snapshot.state, State::Playing | State::Paused) {
            retried = false;
        }
        // 等待期间冻结上次已播放的媒体位置，保持同一解码闭包和音频队列所有权。
        snapshot.state = State::Rebuilding;
        s.store(snapshot);
        if let Some(next) = switch {
            retried = false;
            id = next;
        } else if let Err(e) = result {
            if retried {
                // 只有确认端点已消失才长期监听。格式错误、访问被拒不能反复打开。
                if wasapi::endpoints().is_ok_and(|ids| !ids.contains(&id)) {
                    let Some(next) = wait(Some(&id), e)? else {
                        break;
                    };
                    id = next;
                    retried = false;
                    continue;
                }
                return Err(e);
            }
            eprintln!("audio device error, reopening selected output: {e:#}");
            retried = true;
            // 手选设备失效时保留手选目标，只有用户显式要求才改回跟随默认。
            let next = match reopen_endpoint(
                &s.quit,
                was_playing.then_some(ended),
                || select(Some(&id)),
                Instant::now,
                thread::park_timeout,
            ) {
                Ok(next) => next,
                Err(e) if recovery::missing(&e) => {
                    retried = false;
                    wait(Some(&id), e)?
                }
                Err(e) => return Err(e),
            };
            let Some(next) = next else { break };
            id = next;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
