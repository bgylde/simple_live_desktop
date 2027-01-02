//! 单生产者和单消费者。两条固定容量的环形队列交换块的所有权，
//! 解码端在无空块时休眠，渲染端不等待解码。
use crate::Format;
use concurrent_queue::ConcurrentQueue;
use std::{
    sync::{
        Arc,
        atomic::{
            AtomicBool, AtomicUsize,
            Ordering::{Acquire, Relaxed, Release},
        },
    },
    thread::{self, Thread},
    time::Duration,
};

// 直播缓冲由 120ms 提高到 320ms，降低 CDN 突发分包抖动引发的频繁 WASAPI 启停。
const BLOCKS: usize = 32;

struct Block {
    data: Box<[f32]>,
    frames: usize,
    pts: i64,
}

struct Ring {
    spare: ConcurrentQueue<Block>,
    ready: ConcurrentQueue<Block>,
    frames: AtomicUsize,
    gap_frames: AtomicUsize,
    format: Format,
}

pub struct Producer {
    ring: Arc<Ring>,
    block: Option<Block>,
    stop: Arc<AtomicBool>,
    resume: Option<i64>,
    origin: Option<i64>,
    frames: i64,
}

pub(crate) struct Consumer {
    ring: Arc<Ring>,
    current: Option<Block>,
    offset: usize,
}

pub(crate) fn pair(
    format: Format,
    stop: Arc<AtomicBool>,
    resume: Option<i64>,
) -> (Producer, Consumer) {
    // 12 个最多 10 ms 的 PCM 块，包含正在填充和部分消费的块。
    let spare = ConcurrentQueue::bounded(BLOCKS);
    let samples = (format.rate as usize / 100) * format.channels as usize;
    for _ in 0..BLOCKS {
        let block = Block {
            data: vec![0.; samples].into_boxed_slice(),
            frames: 0,
            pts: 0,
        };
        assert!(spare.push(block).is_ok());
    }
    let ring = Arc::new(Ring {
        spare,
        ready: ConcurrentQueue::bounded(BLOCKS),
        frames: AtomicUsize::new(0),
        gap_frames: AtomicUsize::new(0),
        format,
    });
    (
        Producer {
            ring: ring.clone(),
            block: None,
            stop,
            resume,
            origin: None,
            frames: 0,
        },
        Consumer {
            ring,
            current: None,
            offset: 0,
        },
    )
}

pub(crate) fn micros(frames: i64, rate: u32) -> i64 {
    frames.saturating_mul(1_000_000) / i64::from(rate)
}

impl Producer {
    /// 将恢复位置（媒体微秒）交给支持按样本定位的本地解码器。
    /// 取出后由解码器负责裁剪，避免将微秒时间戳再次舍入为采样帧。
    pub fn take_resume_us(&mut self) -> Option<i64> {
        self.resume.take()
    }

    pub fn format(&self) -> Format {
        self.ring.format
    }

    pub(crate) fn flush(&mut self) {
        if let Some(block) = self.block.take() {
            self.ring.frames.fetch_add(block.frames, Release);
            // 所有块的总数等于容量，生产者独占当前块，因此必有空位。
            assert!(self.ring.ready.push(block).is_ok());
        }
    }

    /// 从解码线程写入。设备重开时从原媒体时间跳过已消费样本，保留声道边界。
    /// 返回 false 表示收到取消请求。
    pub fn push(&mut self, pts: i64, data: &[f32]) -> bool {
        self.write(pts, data, false)
    }

    /// 直播中的短正向 PTS 空隙按实际时长插入静音，避免每次接缝都停止并重启设备。
    /// 此段在媒体时间线上有明确起止点，与设备欠载时临时补零分开计数。
    pub fn push_live(&mut self, pts: i64, data: &[f32]) -> bool {
        self.write(pts, data, true)
    }

    fn write(&mut self, mut pts: i64, mut data: &[f32], live: bool) -> bool {
        let Format { rate, channels, .. } = self.format();
        let channels = channels as usize;
        assert!(data.len().is_multiple_of(channels));
        if let Some(at) = self.resume {
            let skip = at
                .saturating_sub(pts)
                .max(0)
                .saturating_mul(i64::from(rate))
                .saturating_add(500_000)
                / 1_000_000;
            if skip as usize >= data.len() / channels {
                return !self.stop.load(Acquire);
            }
            data = &data[skip as usize * channels..];
            pts = pts.saturating_add(micros(skip, rate));
            self.resume = None;
        }
        let expected = self
            .origin
            .get_or_insert(pts)
            .saturating_add(micros(self.frames, rate));
        // 保留 2 ms 容器舍入容差。直播允许正向 80ms 补静音与负向 40ms 轻微抖动连续输出，
        // 避免手机户外推流的毫秒级抖动频繁触发 WASAPI Stop/Reset 冻结画面。
        let delta = pts.saturating_sub(expected);
        let mut gap = 0;
        let max_forward = if live { 80_000 } else { 2_000 };
        let max_backward = if live { -40_000 } else { -2_000 };
        if live && (2_001..=max_forward).contains(&delta) {
            gap = ((delta * i64::from(rate) + 500_000) / 1_000_000) as usize;
        } else if delta > max_forward || delta < max_backward {
            self.flush();
            self.origin = Some(pts);
            self.frames = 0;
        }
        while !data.is_empty() || gap > 0 {
            if self.stop.load(Acquire) {
                return false;
            }
            if self.block.is_none() {
                let Ok(mut block) = self.ring.spare.pop() else {
                    thread::park_timeout(Duration::from_millis(50));
                    continue;
                };
                block.pts = self
                    .origin
                    .unwrap()
                    .saturating_add(micros(self.frames, rate));
                block.frames = 0;
                self.block = Some(block);
            }
            let block = self.block.as_mut().unwrap();
            let start = block.frames * channels;
            let available = block.data.len() - start;
            let n = if gap > 0 {
                let frames = gap.min(available / channels);
                block.data[start..start + frames * channels].fill(0.);
                gap -= frames;
                self.ring.gap_frames.fetch_add(frames, Relaxed);
                frames * channels
            } else {
                let n = available.min(data.len());
                block.data[start..start + n].copy_from_slice(&data[..n]);
                data = &data[n..];
                n
            };
            block.frames += n / channels;
            self.frames += (n / channels) as i64;
            if start + n == block.data.len() {
                self.flush();
            }
        }
        true
    }
}

#[derive(Default, Debug)]
pub(crate) struct Fill {
    pub frames: usize,
    pub input_peak: f32,
    pub output_peak: f32,
    pub discontinuity: bool,
}

impl Consumer {
    pub fn gap_frames(&self) -> u64 {
        self.ring.gap_frames.load(Relaxed) as u64
    }
    pub fn full(&self) -> bool {
        // 检查时间戳会将第一块移出 ready。只有整块消费后才归还 spare，
        // 此前生产端没有空位，短块不足预缓冲时仍须允许启动。
        self.ring.ready.len() + usize::from(self.current.is_some()) == BLOCKS
    }
    pub fn buffered(&self) -> usize {
        self.ring.frames.load(Acquire)
    }

    pub fn head(&mut self) -> Option<i64> {
        if self.current.is_none() {
            self.current = self.ring.ready.pop().ok();
        }
        self.current.as_ref().map(|b| {
            b.pts
                .saturating_add(micros(self.offset as i64, self.ring.format.rate))
        })
    }

    fn consume(&mut self, frames: usize, producer: &Thread) {
        self.offset += frames;
        self.ring.frames.fetch_sub(frames, Release);
        if self.offset == self.current.as_ref().unwrap().frames {
            self.offset = 0;
            let returned = self.ring.spare.push(self.current.take().unwrap());
            debug_assert!(returned.is_ok());
            producer.unpark();
        }
    }

    // 设备打开期间无声直播仍在推进。只裁掉本次已排队且早于游标的完整采样帧，
    // 不追赶并发写入的生产者，限制一次工作量为环形缓冲容量。
    // 仅实际看到可用的队首才返回 true。刚发布的帧数不保证块已进入 ready。
    pub(crate) fn trim_before(&mut self, cursor: i64, producer: &Thread) -> bool {
        let mut remaining = self.buffered();
        while remaining > 0 {
            let Some(head) = self.head() else { break };
            let skip = cursor
                .saturating_sub(head)
                .max(0)
                .saturating_mul(i64::from(self.ring.format.rate))
                .saturating_add(500_000)
                / 1_000_000;
            if skip == 0 {
                return true;
            }
            let n = (skip as usize)
                .min(remaining)
                .min(self.current.as_ref().unwrap().frames - self.offset);
            self.consume(n, producer);
            if self.current.is_some() {
                // 块内裁剪已按最近采样定位，不能再由整数微秒反算第二次。
                return true;
            }
            remaining -= n;
        }
        false
    }

    /// 输出切片可能跨越多个 PCM 块。仅有效样本推进媒体时钟。
    pub fn fill(&mut self, out: &mut [f32], gain: f32, pts: i64, producer: &Thread) -> Fill {
        let Format { rate, channels, .. } = self.ring.format;
        let channels = channels as usize;
        let mut result = Fill::default();
        while result.frames * channels < out.len() {
            let Some(head) = self.head() else { break };
            if pts
                .saturating_add(micros(result.frames as i64, rate))
                .abs_diff(head)
                > 2_000
            {
                result.discontinuity = true;
                break;
            }
            let b = self.current.as_ref().unwrap();
            let frames = (out.len() / channels - result.frames).min(b.frames - self.offset);
            let samples = &b.data[self.offset * channels..(self.offset + frames) * channels];
            for (d, &s) in out[result.frames * channels..].iter_mut().zip(samples) {
                result.input_peak = result.input_peak.max(s.abs());
                *d = if gain == 0. || !s.is_finite() {
                    0.
                } else {
                    (s * gain).clamp(-1., 1.)
                };
                result.output_peak = result.output_peak.max(d.abs());
            }
            result.frames += frames;
            self.consume(frames, producer);
        }
        out[result.frames * channels..].fill(0.);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn queue(at: Option<i64>) -> (Producer, Consumer) {
        pair(
            Format {
                rate: 48000,
                channels: 2,
                mask: 3,
            },
            Arc::default(),
            at,
        )
    }
    #[test]
    fn returning_device_trims_whole_frames_across_blocks_and_recycles_them() {
        let (mut p, mut c) = queue(None);
        let data = (0..1440)
            .flat_map(|n| [n as f32 / 2048., -0.5])
            .collect::<Vec<_>>();
        assert!(p.push_live(2_000_000, &data));
        let here = thread::current();
        assert!(c.trim_before(2_012_500, &here));
        assert_eq!(c.head(), Some(2_012_500));
        assert_eq!(c.buffered(), 840);
        let mut pair = [0.; 2];
        assert_eq!(c.fill(&mut pair, 1., 2_012_500, &here).frames, 1);
        assert_eq!(pair, [600. / 2048., -0.5]);
        assert!(!c.trim_before(i64::MAX, &here));
        assert_eq!(c.buffered(), 0);
        assert_eq!(c.ring.spare.len(), BLOCKS);
    }

    #[test]
    fn inspecting_a_short_head_must_not_hide_a_full_recovery_queue() {
        let (mut p, mut c) = queue(None);
        // 连续的小段由容器 PTS 跳变分隔，预缓冲不能等到 60 ms 才归还第一块。
        for n in 0..BLOCKS {
            assert!(p.push_live(n as i64 * 100_000, &[0.25; 192]));
        }
        p.flush();
        assert_eq!(c.buffered(), BLOCKS * 96);
        assert!(c.full());
        assert_eq!(c.head(), Some(0));
        assert!(p.ring.spare.is_empty());
        assert!(c.full(), "读出块头并未向生产端归还块");
        let thread = thread::current();
        assert_eq!(c.fill(&mut [0.; 192], 1., 0, &thread).frames, 96);
        assert!(!c.full());
    }

    #[test]
    fn live_gap_keeps_both_segments_on_one_timeline() {
        let (mut p, mut c) = queue(None);
        // 每段 5 ms，之间有 11 ms 缺口。静音跨两个预分配块。
        assert!(p.push_live(12_000, &[0.25; 480]));
        assert!(p.push_live(28_000, &[0.5; 480]));
        p.flush();
        let mut out = [1.; 2016];
        let fill = c.fill(&mut out, 1., 12_000, &thread::current());
        assert_eq!(
            (fill.frames, c.gap_frames(), fill.discontinuity),
            (1008, 528, false)
        );
        assert_eq!(out[..480], [0.25; 480]);
        assert_eq!(out[480..1536], [0.; 1056]);
        assert_eq!(out[1536..], [0.5; 480]);
        assert_eq!(c.buffered(), 0);
    }

    #[test]
    fn live_gap_is_bounded_and_does_not_change_file_timing() {
        for (live, delta, planned, jump) in [
            (true, 2000, 0, false),
            (true, -5_000, 0, false),
            (true, 80_000, 3840, false),
            (true, 80_001, 0, true),
            (true, -40_001, 0, true),
            (false, 11_000, 0, true),
        ] {
            let (mut p, mut c) = queue(None);
            assert!(p.write(0, &[1.; 480], live));
            assert!(p.write(5_000 + delta, &[1.; 480], live));
            p.flush();
            let mut out = [1.; 9600];
            let fill = c.fill(&mut out, 1., 0, &thread::current());
            assert_eq!((c.gap_frames(), fill.discontinuity), (planned, jump));
            assert_eq!(fill.frames, if jump { 240 } else { 480 + planned as usize });
        }
    }

    #[test]
    fn split_gain_mute_and_underrun() {
        let (mut p, mut c) = queue(None);
        assert!(p.push(-1_000, &[0.5; 1200]));
        p.flush();
        assert_eq!(c.head(), Some(-1_000));
        let mut out = [1.; 1000];
        let f = c.fill(&mut out, 0.25, -1_000, &thread::current());
        assert_eq!(f.frames, 500);
        assert_eq!(out, [0.125; 1000]);
        let f = c.fill(&mut out, 0., 9_416, &thread::current());
        assert_eq!(f.frames, 100);
        assert_eq!(f.input_peak, 0.5);
        assert_eq!(out, [0.; 1000]);
        assert_eq!(c.buffered(), 0);
    }
    #[test]
    fn decoder_takes_resume_once_and_first_frame_is_not_trimmed_twice() {
        let (mut p, mut c) = queue(Some(15_000));
        assert_eq!(p.take_resume_us(), Some(15_000));
        assert_eq!(p.take_resume_us(), None);
        assert!(p.push(14_989, &[0.25, 0.5]));
        p.flush();
        assert_eq!(c.head(), Some(14_989));
        assert_eq!(c.buffered(), 1);
    }
    #[test]
    fn trim_played_frames_and_detect_discontinuity() {
        let (mut p, mut c) = queue(Some(15_000));
        p.push(0, &[1.; 960]);
        p.push(10_000, &[0.5; 960]);
        p.push(2_000_000, &[1.; 960]);
        p.flush();
        assert_eq!(c.head(), Some(15_000));
        let f = c.fill(&mut [0.; 960], 1., 15_000, &thread::current());
        assert_eq!(f.frames, 240);
        assert!(f.discontinuity);
        assert_eq!(c.head(), Some(2_000_000));
    }
    #[test]
    fn bounded_producer_can_be_cancelled() {
        let (mut p, c) = queue(None);
        for i in 0..BLOCKS {
            p.push(i as i64 * 10_000, &[1.; 960]);
        }
        assert_eq!(c.buffered(), BLOCKS * 480);
        let stop = p.stop.clone();
        let handle = thread::spawn(move || p.push(BLOCKS as i64 * 10_000, &[1.; 960]));
        stop.store(true, Release);
        handle.thread().unpark();
        assert!(!handle.join().unwrap());
    }
}
