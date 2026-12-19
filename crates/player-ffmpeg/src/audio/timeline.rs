//! 局部的 AAC 帧对齐无法证明前面没有 PTS 断点。每次断点都会重建重采样器，
//! 即使刚好跳过 1024 个输入采样，也必须以新段原点计算重采样相位。
use super::{at, micros, resume::unaligned};
use crate::{
    MediaError, av,
    decode::Packet,
    input::{Input, TrackInfo},
};
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

#[derive(Clone, Copy)]
struct Origin {
    start: i64,
    rate: u32,
}

#[derive(Default)]
pub(super) struct History {
    origins: [Option<Origin>; 8],
    last: Option<i64>,
    ambiguous: bool,
    restarting: bool,
}

impl History {
    pub fn begin_resume(&mut self) {
        self.restarting = true;
    }

    pub fn record(&mut self, start: i64, rate: u32, pts: i64) {
        if !std::mem::take(&mut self.restarting) && self.last.is_some_and(|last| pts < last) {
            self.ambiguous = true;
        }
        if self.origins[0].is_none_or(|s| s.start != start || s.rate != rate) {
            if let Some(old) = self
                .origins
                .iter()
                .position(|v| v.is_some_and(|s| s.start == start && s.rate == rate))
            {
                // 队列可能已预读下一个连续段，设备实际停止在前一段。
                self.origins[..old].fill(None);
                self.origins.rotate_left(old);
            } else {
                self.origins.rotate_right(1);
                self.origins[0] = Some(Origin { start, rate });
            }
        }
        self.last = Some(pts);
    }

    pub fn ambiguous(&self) -> bool {
        self.ambiguous
    }

    pub fn landing(&self, target: i64) -> Option<i64> {
        // 无声时钟可能已超出最后一批预读样本。从已确认的一段开始，只补解中间的缺口。
        let end = target.min(self.last?);
        self.origins
            .iter()
            .flatten()
            .any(|s| s.start <= end)
            .then_some(end)
    }

    pub fn accepts_jump(&self, expected: i64, next: i64) -> bool {
        next >= expected
            && (self.last.is_some_and(|last| expected >= last)
                || self.origins.iter().flatten().any(|s| s.start == next))
    }

    pub fn origin(&self, first: i64, rate: u32) -> Result<i64, MediaError> {
        self.origins
            .iter()
            .flatten()
            .find(|s| s.start <= first)
            .filter(|s| s.rate == rate)
            .map(|s| s.start)
            .ok_or_else(unaligned)
    }
}

const MAX_INDEX: i32 = 65_536;
const MAX_PACKETS: usize = 4096;
const MAX_BYTES: usize = 16 * 1024 * 1024;
const MAX_SCAN: Duration = Duration::from_millis(120);

struct Sequence {
    start: i64,
    rate: u32,
    samples: u64,
    priming: bool,
}

impl Sequence {
    fn observe(&mut self, stamp: i64, target: i64) -> Result<bool, MediaError> {
        if self.samples == 0
            && !self.priming
            && stamp < self.start.saturating_sub(2000)
            && at(stamp, 1024, self.rate)?.abs_diff(self.start) <= 2000
        {
            self.priming = true;
            return Ok(false);
        }
        let expected = at(self.start, self.samples, self.rate)?;
        if stamp < expected.saturating_sub(2000) && self.samples > 0 {
            return Err(super::resume::ambiguous());
        }
        if expected.abs_diff(stamp) > 2000 {
            return Err(unaligned());
        }
        self.samples += 1024;
        Ok(at(self.start, self.samples, self.rate)? >= target)
    }
}

/// 仅用于单独调用或从未解码过目标位置的情况。优先使用已存在的每包索引，
/// 无法确认连续性时只读有上限的压缩包头。失败后原解封装器必须整体丢弃。
pub(super) fn verify(
    file: &mut Input,
    track: &TrackInfo,
    start: i64,
    target: i64,
    cancel: &AtomicBool,
) -> Result<(), MediaError> {
    let rate = track.params().sample_rate;
    if !(7350..=384000).contains(&rate) {
        return Err(unaligned());
    }
    let sequence = || Sequence {
        start,
        rate: rate as u32,
        samples: 0,
        priming: false,
    };
    let limit = Instant::now() + MAX_SCAN;
    let check = || {
        if cancel.load(Ordering::Acquire) || Instant::now() >= limit {
            return Err(unaligned());
        }
        Ok(())
    };
    let stream = file.stream(track.index as usize)?;
    // SAFETY: 成功探测的本地流，查询索引时没有读取、定位或并发访问。
    let count = unsafe { av::avformat_index_get_entries_count(stream) };
    let mut index = sequence();
    for i in 0..count.min(MAX_INDEX) {
        if i % 256 == 0 {
            check()?;
        }
        // SAFETY: 该只读查询的 C 形参未标 const。立即拷贝时间戳，不跨下一次库调用持有指针。
        let Some(entry) = (unsafe {
            av::avformat_index_get_entry(std::ptr::from_ref(stream).cast_mut(), i).as_ref()
        }) else {
            break;
        };
        let Some(stamp) = micros(entry.timestamp, track.time_base)? else {
            break;
        };
        match index.observe(stamp, target) {
            Ok(true) => return Ok(()),
            Ok(false) => {}
            Err(_) => break, // 可能是稀疏索引，按实际包复核。
        }
    }
    let mut sequence = sequence();
    let mut remaining = MAX_BYTES;
    let packet = Packet::allocate()?;
    for _ in 0..MAX_PACKETS {
        check()?;
        // SAFETY: 输入和包头均由当前解码线程独占，前一包已解除引用。
        if unsafe { av::av_read_frame(file.format, packet.0) } < 0 {
            return Err(unaligned());
        }
        let p = packet.data()?;
        remaining = remaining
            .checked_sub(p.size.max(0) as usize)
            .ok_or_else(unaligned)?;
        if p.stream_index == track.index && p.size > 0 {
            let stamp = micros(p.pts, track.time_base)?.ok_or_else(unaligned)?;
            if sequence.observe(stamp, target)? {
                check()?;
                return Ok(());
            }
        }
        // SAFETY: 当前包未移交给解码器，借用已经结束，复用同一包头。
        unsafe { av::av_packet_unref(packet.0) };
    }
    Err(unaligned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pts_wraps_are_ambiguous_but_explicit_resume_may_rewind_prefetch() {
        let mut h = History::default();
        h.record(-21_333, 48_000, 0);
        h.record(100_000, 48_000, 120_000);
        assert_eq!(h.origin(0, 48_000).unwrap(), -21_333);
        assert_eq!(h.origin(120_000, 48_000).unwrap(), 100_000);
        assert!(h.origin(120_000, 44_100).is_err());
        assert_eq!(h.landing(4_000_000), Some(120_000));
        h.begin_resume();
        h.record(-21_333, 48_000, -100);
        assert!(!h.ambiguous());
        h.record(-21_333, 48_000, 80_000);
        h.record(-21_333, 48_000, -21_333);
        assert!(h.ambiguous());
    }

    #[test]
    fn bounded_history_does_not_invent_evicted_origins() {
        let mut h = History::default();
        for i in 0..40 {
            h.record(i * 1_000_000, 48_000, i * 1_000_000 + 500_000);
        }
        assert!(h.origin(31_000_000, 48_000).is_err());
        assert_eq!(h.landing(31_000_000), None);
        assert_eq!(h.origin(32_100_000, 48_000).unwrap(), 32_000_000);
    }

    #[test]
    fn one_whole_missing_frame_cannot_pass_by_landing_on_the_global_sample_grid() {
        let mut s = Sequence {
            start: 0,
            rate: 48_000,
            samples: 0,
            priming: false,
        };
        for pts in [-21_333, 0, 21_333] {
            assert!(!s.observe(pts, 1_000_000).unwrap());
        }
        assert_eq!(s.observe(64_000, 1_000_000).unwrap_err().kind, "seek");
        assert_eq!(s.observe(0, 1_000_000).unwrap_err().kind, "seek_ambiguous");
    }
}
