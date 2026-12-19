//! 两条轨道共用一个预算和等待条件。网络 I/O、实际解码和下游回调均不持锁。
use super::{Diagnostic, MediaError, Packet, QueueStats, network};
use crate::{av, input::TrackInfo};
use player_core::pts_micros;
use std::{
    collections::VecDeque,
    sync::{
        Arc, Condvar, Mutex, MutexGuard, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

pub(super) const MAX_BYTES: usize = 8 * 1024 * 1024;
const MAX_PACKETS: usize = 256;
const MAX_SPAN_US: u64 = 2_000_000;
const BACKPRESSURE: Duration = Duration::from_secs(2);
const POLL_CANCEL: Duration = Duration::from_millis(20);
const STARTUP_SYNC_LIMIT: Duration = Duration::from_secs(5);

impl Diagnostic {
    /// 只在 TS 直播接入点等待首个可随机访问的视频包。之后即使参考帧损坏，
    /// 也不重置等待状态或吞掉解码错误。包已在入队前完成完整性检查。
    fn accept_video(&mut self, mpegts: bool, key: bool, bytes: u32) -> Result<bool, MediaError> {
        self.video_packets += 1;
        self.key_packets += u64::from(key);
        self.first_video_key.get_or_insert(key);
        self.last_packet_bytes = bytes;
        if mpegts && self.key_packets == 0 {
            if self.startup_skipped >= MAX_PACKETS as u64 {
                return Err(sync_error());
            }
            self.startup_skipped += 1;
            return Ok(false);
        }
        Ok(true)
    }
}

fn sync_error() -> MediaError {
    MediaError::new("decode", "invalid_data", "MPEG-TS 起始处未找到视频关键帧")
}

struct Entry {
    packet: Packet,
    bytes: usize,
    begin: i64,
    end: i64,
    anchored: bool,
}

impl Entry {
    fn new(
        packet: Packet,
        base: av::AVRational,
        fallback: Option<i64>,
        start: i64,
    ) -> Result<Self, MediaError> {
        let p = packet.data()?;
        let mut bytes = p.size.max(0) as usize;
        // SAFETY: av_read_frame 返回的引用计数包仍由本线程独占，附加数据数组长度由包头给定。
        unsafe {
            if let Some(buffer) = p.buf.as_ref() {
                bytes = bytes.max(buffer.size);
            }
            for i in 0..p.side_data_elems {
                bytes = bytes.saturating_add((*p.side_data.add(i as usize)).size);
            }
        }
        if bytes > MAX_BYTES {
            return Err(network("packet_too_large", "单个压缩包超过队列限额"));
        }
        let micros = |v: i64| {
            pts_micros(
                (v != av::AV_NOPTS_VALUE).then_some(v),
                base.num as u32,
                base.den as u32,
            )
            .map_err(|_| network("invalid_input", "直播时间戳超出范围"))
        };
        let stamp = if p.dts == av::AV_NOPTS_VALUE {
            p.pts
        } else {
            p.dts
        };
        let begin = match micros(stamp)?.or(fallback) {
            Some(time) => time,
            None => micros(start)?.unwrap_or_default(),
        };
        let duration = micros(p.duration.max(0))?.unwrap_or_default();
        if duration.unsigned_abs() > MAX_SPAN_US {
            return Err(network("invalid_input", "单个直播包时长超过限制"));
        }
        let end = begin
            .checked_add(duration)
            .ok_or_else(|| network("invalid_input", "直播时间戳超出范围"))?;
        Ok(Self {
            packet,
            bytes,
            begin,
            end,
            anchored: stamp != av::AV_NOPTS_VALUE
                || (fallback.is_none() && start != av::AV_NOPTS_VALUE),
        })
    }
}

#[derive(Default)]
struct State {
    tracks: Option<[Result<TrackInfo, MediaError>; 2]>,
    lanes: [VecDeque<Entry>; 2],
    // 仅用于压缩包预算。出队不代表时间归零，不修改送入解码器的 PTS/DTS。
    next_us: [Option<i64>; 2],
    anchored: bool,
    closed: Option<Result<(), MediaError>>,
    stats: QueueStats,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Lane {
    Video,
    Audio(u64),
}

impl State {
    fn next(&self, lane: usize) -> Option<i64> {
        self.next_us[lane].or(self.next_us[1 - lane])
    }

    fn prepare(
        &self,
        lane: usize,
        packet: Packet,
        base: av::AVRational,
        start: i64,
    ) -> Result<Entry, MediaError> {
        // 双缺时间戳时延续同轨。音轨恢复后不能使用停用前的旧游标，
        // 优先参考正在播放的另一轨；两轨都还没有数据时才参考轨道起点。
        let fallback = if !self.anchored && start != av::AV_NOPTS_VALUE {
            None
        } else {
            self.next(lane)
        };
        Entry::new(packet, base, fallback, start)
    }

    fn clear_lane(&mut self, lane: usize) -> VecDeque<Entry> {
        self.next_us[lane] = None;
        if self.next_us.iter().all(Option::is_none) {
            self.anchored = false;
        }
        let old = std::mem::take(&mut self.lanes[lane]);
        self.stats.packets -= old.len();
        self.stats.bytes -= old.iter().map(|p| p.bytes).sum::<usize>();
        self.stats.span_us = self.span(None);
        old
    }

    fn span(&self, pending: Option<(i64, i64)>) -> u64 {
        let mut all = self
            .lanes
            .iter()
            .flatten()
            .map(|e| (e.begin, e.end))
            .chain(pending);
        let Some(first) = all.next() else {
            return 0;
        };
        let (lo, hi) = all.fold(first, |(lo, hi), (begin, end)| (lo.min(begin), hi.max(end)));
        hi.abs_diff(lo)
    }

    fn admit(&mut self, lane: usize, item: Entry) -> Result<(), Entry> {
        // 开头两轨都没有绝对时间时，先在相对轴上检查预算。只有首个可靠时戳
        // 成功入队，才平移这些估计值一次。其后真实的前跳和回退都不能绕过跨度上限。
        let relative = !self.anchored && item.anchored;
        let begin = if relative {
            self.next(lane).unwrap_or(item.begin)
        } else {
            item.begin
        };
        let Some(end) = begin.checked_add(item.end - item.begin) else {
            return Err(item);
        };
        let span = self.span(Some((begin, end)));
        let stats = &mut self.stats;
        if stats.packets >= MAX_PACKETS
            || item.bytes > MAX_BYTES - stats.bytes
            || span > MAX_SPAN_US
        {
            return Err(item);
        }
        if begin != item.begin {
            let translate = |time| {
                i64::try_from(i128::from(item.begin) + i128::from(time) - i128::from(begin)).ok()
            };
            if self
                .lanes
                .iter()
                .flatten()
                .any(|e| translate(e.begin).is_none() || translate(e.end).is_none())
            {
                return Err(item);
            }
            for entry in self.lanes.iter_mut().flatten() {
                entry.begin = translate(entry.begin).unwrap();
                entry.end = translate(entry.end).unwrap();
            }
            for next in &mut self.next_us {
                *next = next.and_then(translate);
            }
        }
        self.anchored |= item.anchored;
        stats.packets += 1;
        stats.bytes += item.bytes;
        stats.span_us = span;
        stats.peak_packets = stats.peak_packets.max(stats.packets);
        stats.peak_bytes = stats.peak_bytes.max(stats.bytes);
        stats.peak_span_us = stats.peak_span_us.max(span);
        self.next_us[lane] = Some(item.end);
        self.lanes[lane].push_back(item);
        Ok(())
    }

    fn take(&mut self, lane: usize) -> Option<Packet> {
        let item = self.lanes[lane].pop_front()?;
        self.stats.packets -= 1;
        self.stats.bytes -= item.bytes;
        self.stats.span_us = self.span(None);
        Some(item.packet)
    }
}

pub(crate) struct Shared {
    pub(super) stop: Arc<AtomicBool>,
    hls: bool,
    pub(super) container: OnceLock<&'static str>,
    pub(super) metadata: OnceLock<super::TrackInfo>,
    disabled: [AtomicBool; 2],
    // 偶数可投递，奇数暂时停用。写入与清队列共用 state 锁，读取不阻塞解封装。
    audio_epoch: AtomicU64,
    pub(super) received: AtomicU64,
    pub(crate) video_frames: AtomicU64,
    state: Mutex<State>,
    changed: Condvar,
}

impl Shared {
    pub(super) fn new(stop: Arc<AtomicBool>, hls: bool) -> Self {
        Self {
            stop,
            hls,
            container: OnceLock::new(),
            metadata: OnceLock::new(),
            disabled: Default::default(),
            audio_epoch: AtomicU64::new(0),
            received: AtomicU64::new(0),
            video_frames: AtomicU64::new(0),
            state: Mutex::default(),
            changed: Condvar::new(),
        }
    }

    pub fn stopped(&self, audio: bool) -> bool {
        self.stop.load(Ordering::Acquire)
            || self.disabled[usize::from(audio)].load(Ordering::Acquire)
            || (audio && self.audio_epoch.load(Ordering::Acquire) & 1 != 0)
    }

    pub(super) fn audio_lane(&self) -> Option<Lane> {
        let epoch = self.audio_epoch.load(Ordering::Acquire);
        (epoch & 1 == 0 && !self.disabled[1].load(Ordering::Acquire)).then_some(Lane::Audio(epoch))
    }

    fn accepting(&self, lane: Lane) -> bool {
        !self.stopped(false) && (lane == Lane::Video || self.audio_lane() == Some(lane))
    }

    pub(super) fn suspend_audio(&self) {
        let mut state = self.lock();
        let epoch = self.audio_epoch.load(Ordering::Relaxed);
        if epoch & 1 != 0 {
            return;
        }
        self.audio_epoch.store(epoch | 1, Ordering::Release);
        let old = state.clear_lane(1);
        drop(state);
        // 唤醒因预算不足而等待的投递者。FFmpeg 引用计数释放留在锁外。
        self.changed.notify_all();
        drop(old);
    }

    pub(super) fn resume_audio(&self, cancelled: &AtomicBool) {
        let state = self.lock();
        let epoch = self.audio_epoch.load(Ordering::Relaxed);
        if epoch & 1 != 0
            && state.closed.is_none()
            && !self.stopped(false)
            && !self.disabled[1].load(Ordering::Acquire)
            && !cancelled.load(Ordering::Acquire)
        {
            self.audio_epoch
                .store(epoch.wrapping_add(1), Ordering::Release);
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn wait<'a>(&self, state: MutexGuard<'a, State>) -> MutexGuard<'a, State> {
        self.changed
            .wait_timeout(state, POLL_CANCEL)
            .unwrap_or_else(|e| e.into_inner())
            .0
    }

    pub(super) fn snapshot(&self) -> QueueStats {
        let mut stats = self.lock().stats;
        stats.container = self.container.get().copied();
        stats.received_bytes = self.received.load(Ordering::Relaxed);
        stats.diagnostic.video_frames = self.video_frames.load(Ordering::Relaxed);
        stats
    }

    pub(crate) fn failure_at(&self, stage: &'static str, error: &MediaError) {
        if matches!(error.kind, "cancelled" | "eof") {
            return;
        }
        let mut state = self.lock();
        let d = &mut state.stats.diagnostic;
        if d.stage.is_none() {
            d.stage = Some(stage);
            d.native_code = error.native_code;
        }
    }

    pub(super) fn publish(&self, video: TrackInfo, audio: Result<TrackInfo, MediaError>) {
        // 每次 channel 都有独立的 Shared。先发布纯值快照，解码线程才可取得轨道。
        let tracks = self
            .metadata
            .get_or_init(|| super::TrackInfo::selected(&video, audio.as_ref().ok()));
        let mut state = self.lock();
        let d = &mut state.stats.diagnostic;
        d.video_codec = Some(tracks.video_codec);
        d.width = video.params().width.max(0) as u32;
        d.height = video.params().height.max(0) as u32;
        d.extradata_bytes = video.params().extradata_size.max(0) as u32;
        state.tracks = Some([Ok(video), audio]);
        drop(state);
        self.changed.notify_all();
    }

    pub(super) fn close(&self, result: Result<(), MediaError>) {
        let mut state = self.lock();
        state.closed.get_or_insert(result);
        if self.stopped(false) && self.stopped(true) {
            state.tracks = None;
        }
        self.changed.notify_all();
    }

    pub fn failure(&self) -> Option<MediaError> {
        self.lock().closed.and_then(Result::err)
    }

    pub(super) fn disable(&self, audio: bool) {
        let lane = usize::from(audio);
        if self.disabled[lane].swap(true, Ordering::AcqRel) {
            return;
        }
        let mut state = self.lock();
        // 视频消费者已离开时，解封装线程不会再投递。它可能正阻塞在 HLS 清单刷新或
        // 分片读取内部，无法返回 AVIO 检查 disabled。唤醒网络层原有的取消检查即可。
        // 已关闭的输入仍需保留真实结束原因，允许音频独立排空。
        let stale_audio = if !audio && self.hls && state.closed.is_none() {
            self.stop.store(true, Ordering::Release);
            // 取消后音频消费者也不会再取包，不能等到持有它的设备线程退出时才释放。
            Some(state.clear_lane(1))
        } else {
            None
        };
        if state.closed.is_some() && self.stopped(false) && self.stopped(true) {
            state.tracks = None;
        }
        let old = state.clear_lane(lane);
        drop(state);
        self.changed.notify_all();
        drop((old, stale_audio));
    }

    pub fn track(&self, audio: bool, cancel: &AtomicBool) -> Result<TrackInfo, MediaError> {
        let mut state = self.lock();
        while !self.stopped(audio) && !cancel.load(Ordering::Acquire) {
            if let Some(tracks) = &state.tracks {
                return tracks[usize::from(audio)]
                    .as_ref()
                    .map_err(|e| *e)?
                    .duplicate();
            }
            if let Some(result) = state.closed {
                result?;
                break;
            }
            state = self.wait(state);
        }
        Err(network("cancelled", "直播轨道等待已取消"))
    }

    pub(super) fn push(&self, input: Lane, packet: Packet) -> Result<(), MediaError> {
        let lane = usize::from(input != Lane::Video);
        let mut state = self.lock();
        if !self.accepting(input) || state.closed.is_some() {
            return Ok(());
        }
        let tracks = state
            .tracks
            .as_ref()
            .ok_or_else(|| network("invalid_input", "直播尚未探测"))?;
        let track = tracks[lane].as_ref().map_err(|e| *e)?;
        let mut pending = state.prepare(lane, packet, track.time_base, track.start_time)?;
        let start = Instant::now();
        loop {
            pending = match state.admit(lane, pending) {
                Ok(()) => {
                    self.changed.notify_all();
                    return Ok(());
                }
                Err(pending) => pending,
            };
            if start.elapsed() >= BACKPRESSURE {
                return Err(network(
                    "queue_stalled",
                    "压缩包队列持续积压，需重新打开直播",
                ));
            }
            state = self.wait(state);
            // 条件变量等待期间可能先停用又恢复，旧代持有的包同样作废。
            if !self.accepting(input) || state.closed.is_some() {
                return Ok(());
            }
        }
    }

    pub fn pop(&self, audio: bool, cancel: &AtomicBool) -> Result<Option<Packet>, MediaError> {
        let mut state = self.lock();
        let mut waiting: Option<Instant> = None;
        while !self.stopped(audio) && !cancel.load(Ordering::Acquire) {
            if waiting.is_some_and(|start| start.elapsed() >= STARTUP_SYNC_LIMIT) {
                return Err(sync_error());
            }
            if let Some(packet) = state.take(usize::from(audio)) {
                self.changed.notify_all();
                if !audio {
                    let data = packet.data()?;
                    let key = data.flags & av::AV_PKT_FLAG_KEY != 0;
                    let d = &mut state.stats.diagnostic;
                    let mpegts =
                        d.key_packets == 0 && self.container.get().copied() == Some("mpegts");
                    if !d.accept_video(mpegts, key, data.size.max(0) as u32)? {
                        waiting.get_or_insert_with(Instant::now);
                        drop(state);
                        drop(packet);
                        state = self.lock();
                        continue;
                    }
                }
                return Ok(Some(packet));
            }
            if let Some(result) = state.closed {
                if waiting.is_some() && result.err().is_none_or(|e| e.kind == "eof") {
                    // 保留 EOF 的重连语义，同时记录这次关闭没有等到随机访问点。
                    state.stats.diagnostic.stage.get_or_insert("video_sync");
                }
                break;
            }
            state = self.wait(state);
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests;
