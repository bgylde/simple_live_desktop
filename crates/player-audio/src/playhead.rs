//! 设备位置单位来自 IAudioClock。暂停或换设备后重新配对，
//! 未提交、欠载补零的样本以及已排空的尾部都不推进媒体位置。
use crate::pcm::micros;
use std::time::Instant;

/// 部分共享设备 Stop 时报告混音器已读取的位置，Start 后停在该值，
/// 直到实际播放头追上。只在这段平台期内插，不能越过原始播放位置。
#[derive(Default)]
pub(crate) struct Restart(Option<(Instant, i64, i64)>);

impl Restart {
    pub fn new(at: Instant, held: i64, raw: i64) -> Self {
        Self((held < raw).then_some((at, held, raw)))
    }

    pub fn at(&mut self, raw: i64, now: Instant) -> i64 {
        if let Some((start, held, stop)) = self.0 {
            if raw == stop {
                let elapsed = now.saturating_duration_since(start).as_micros();
                return held
                    .saturating_add(elapsed.min(i64::MAX as u128) as i64)
                    .min(raw);
            }
            self.0 = None;
        }
        raw
    }

    pub fn ceiling(&self) -> Option<i64> {
        self.0.map(|(_, _, raw)| raw)
    }
}

pub(crate) struct Playhead {
    pts: i64,
    position: u64,
    frequency: u64,
    rate: u32,
    start: i64,
    written: i64,
}

impl Playhead {
    pub fn new(start: i64, position: u64, frequency: u64, rate: u32) -> Self {
        Self {
            pts: start,
            position,
            frequency,
            rate,
            start,
            written: 0,
        }
    }
    pub fn submit(&mut self, frames: usize) {
        self.written = self.written.saturating_add(frames as i64);
    }
    pub fn end(&self) -> i64 {
        self.start.saturating_add(micros(self.written, self.rate))
    }
    pub fn at(&self, position: u64) -> i64 {
        let ticks = position.saturating_sub(self.position);
        let us = u128::from(ticks) * 1_000_000 / u128::from(self.frequency);
        self.pts
            .saturating_add(us.min(i64::MAX as u128) as i64)
            .min(self.end())
    }
    pub fn resume(&mut self, pts: i64, position: u64) {
        self.pts = pts;
        self.position = position;
    }
    /// 仅在 Stop 后位置等于混音器已取帧数时采用前后 padding 差值作为上限。
    /// 两个独立的整除换算最多引入 1 微秒偏差。绝不把整个 padding 再扣一次。
    pub fn pause_limit(&self, before: i64, raw: i64, old_padding: u32, new_padding: u32) -> i64 {
        let Some(consumed) = old_padding.checked_sub(new_padding) else {
            return raw;
        };
        if i64::from(old_padding) > self.written {
            return raw;
        }
        let mixed = self
            .start
            .saturating_add(micros(self.written - i64::from(new_padding), self.rate));
        if raw.abs_diff(mixed) > 1 {
            return raw;
        }
        raw.min(before.saturating_add(micros(i64::from(consumed), self.rate)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn stop_at_mixed_boundary_may_only_advance_by_consumed_samples() {
        let mut h = Playhead::new(0, 0, 352800, 44100);
        h.submit(4410 + 970);
        let before = h.at(21408);
        let raw = h.at(35280);
        assert_eq!((before, raw), (60_680, 100_000));
        assert_eq!(h.pause_limit(before, raw, 970, 970), before);
        assert_eq!(h.pause_limit(before, 110_000, 970, 529), before + 10_000);
        assert_eq!(h.pause_limit(before, raw, 529, 970), raw);
        assert_eq!(h.pause_limit(before, raw, 9999, 970), raw);
        assert_eq!(h.pause_limit(before, before + 300, 970, 970), before + 300);
        assert_eq!(h.pause_limit(raw + 100, raw, 970, 970), raw);
    }

    #[test]
    fn stalled_restart_never_outruns_clock_or_accumulates_an_offset() {
        let t = Instant::now();
        let mut r = Restart::new(t, 60_680, 100_000);
        assert_eq!(r.at(100_000, t), 60_680);
        assert_eq!(r.at(100_000, t + Duration::from_millis(20)), 80_680);
        assert_eq!(r.at(100_000, t + Duration::from_millis(40)), 100_000);
        assert_eq!(r.ceiling(), Some(100_000));
        assert_eq!(r.at(106_825, t + Duration::from_millis(41)), 106_825);
        assert_eq!(r.ceiling(), None);
        assert_eq!(r.at(116_825, t + Duration::from_millis(51)), 116_825);
        assert_eq!(Restart::new(t, -12_000, -12_000).ceiling(), None);
    }

    #[test]
    fn negative_origin_and_non_sample_device_ticks() {
        let mut h = Playhead::new(-21_333, 12345, 384000, 48000);
        h.submit(48000 * 121);
        assert_eq!(h.at(12345 + 384000 * 120), 119_978_667);
        assert_eq!(h.at(u64::MAX), 120_978_667);
    }
    #[test]
    fn starvation_caps_position_and_resume_reanchors() {
        let mut h = Playhead::new(12_000, 0, 10_000_000, 48000);
        h.submit(480);
        assert_eq!(h.at(50_000), 17_000);
        h.resume(17_000, 234);
        assert_eq!(h.at(234), 17_000);
        assert_eq!(h.at(50_234), 22_000);
        assert_eq!(h.at(60_000_000), 22_000);
        let mut replacement = Playhead::new(22_000, 5432, 44100, 44100);
        replacement.submit(441);
        assert_eq!(replacement.at(5432 + 441), 32_000);
    }
}
