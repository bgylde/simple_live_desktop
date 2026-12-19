use crate::{
    engine::{Decode, Shared, Snapshot, State, elapsed_us},
    pcm::{self, Consumer, Fill},
    playhead::{Playhead, Restart},
    wasapi::{Endpoint, RenderDevice, Wake},
};
use anyhow::{Result, ensure};
use std::{
    sync::{
        Arc,
        atomic::{
            AtomicBool,
            Ordering::{Acquire, Release},
        },
    },
    thread::{self, JoinHandle},
    time::Instant,
};

pub(crate) fn run(
    s: &Shared,
    id: &str,
    tag: u64,
    source: Arc<Decode>,
    stop: Arc<AtomicBool>,
) -> Result<()> {
    run_on(s, &mut Endpoint::open(id)?, tag, source, stop)
}

pub(crate) fn run_on(
    s: &Shared,
    device: &mut impl RenderDevice,
    tag: u64,
    source: Arc<Decode>,
    stop: Arc<AtomicBool>,
) -> Result<()> {
    let format = device.format();
    ensure!((8000..=384000).contains(&format.rate), "不支持该输出采样率");
    ensure!(
        device.capacity() <= format.rate * 80 / 1000,
        "设备队列超过 80 ms，无法满足总 PCM 预算"
    );
    let previous = s.get();
    let mut report = Snapshot {
        endpoint: Some(tag),
        format: Some(format),
        capacity: device.capacity(),
        frequency: device.frequency(),
        latency_us: device.latency_us(),
        switches: previous.switches + u32::from(previous.endpoint.is_some()),
        queued: 0,
        padding: 0,
        position: 0,
        peak_queued: 0,
        gap_frames: 0,
        peak_padding: 0,
        ..previous
    };
    s.store(report);
    let (mut sink, mut pcm) = pcm::pair(format, stop.clone(), previous.us);
    let cancel = stop.clone();
    let decoder = thread::Builder::new()
        .name("audio-decode".into())
        .spawn(move || {
            let result = source(&mut sink, &cancel);
            if result.is_ok() {
                sink.flush();
            }
            result
        })?;
    let result = pump(s, device, &mut pcm, &mut report, &decoder, &stop);
    // 换端点时在 pump 内用同一播放头及 Stop 前后 padding 计算最终位置。
    // 若设备已丢失无法读取，保留最后一次可信的媒体时间。
    if result.is_err() {
        let _ = device.stop();
    }
    stop.store(true, Release);
    decoder.thread().unpark();
    let decoded = decoder
        .join()
        .map_err(|_| anyhow::anyhow!("音频解码线程异常退出"))?;
    if let Ok(terminal) = result.as_ref()
        && *terminal
    {
        report.state = match decoded {
            Ok(true) => State::Ended,
            Ok(false) => State::NoTrack,
            Err(e) => {
                eprintln!("audio decode failed: {e:#}");
                State::Failed
            }
        };
    } else {
        // 旧生产者和输出都已退出。重开前仅保留最后可信的媒体位置和历史统计，
        // 不让已经丢弃的 PCM、设备 padding 或旧 Start 平台期继续推进播放头。
        report.queued = 0;
        report.padding = 0;
        report.restart_ceiling = None;
        report.end = report.us.unwrap_or_default();
    }
    s.store(report);
    result.map(|_| ())
}

// 前导静音覆盖视频先到或设备重开后已被跳过的 AAC 包，避免视频播放头突跳。
// 原始 PTS 已在生产端过滤。若首样本位于基准之前，不在这里再次补偿。
fn lead_frames(first: i64, base: Option<i64>, rate: u32) -> Result<usize> {
    let Some(base) = base else { return Ok(0) };
    let offset = first.saturating_sub(base).max(0);
    ensure!(offset <= 60_000_000, "音视频起点相差超过 60 秒");
    Ok((offset * i64::from(rate) / 1_000_000) as usize)
}

fn update_buffer(q: &Consumer, r: &mut Snapshot) {
    r.gap_frames = q.gap_frames();
    r.queued = q.buffered() as u32;
    r.peak_queued = r.peak_queued.max(r.queued);
}

/// 返回 true 表示整条音轨已经排空，false 表示外部要求停止此端点。
fn pump(
    s: &Shared,
    device: &mut impl RenderDevice,
    q: &mut Consumer,
    r: &mut Snapshot,
    decoder: &JoinHandle<Result<bool>>,
    stop: &AtomicBool,
) -> Result<bool> {
    let format = device.format();
    let threshold = format.rate * 60 / 1000;
    let commands = &s.commands;
    let mut timeouts = 0;
    // 仅重开的首段需要对齐旧媒体时间。欠载后的分段按实际新时间戳重锚。
    let decoder_resume = r.us;
    let mut resume = decoder_resume;
    let mut aligning = r.recovery_pending;
    // 只对同一端点中实际排空的相邻段比较。换端点时首段从恢复游标接续，
    // 用户暂停、无设备期间的单调时钟推进都不是媒体跳变。
    let mut drained_end = None;
    while !stop.load(Acquire) {
        if aligning && q.buffered() != 0 {
            let cursor = s.silent_cursor.load(Acquire);
            if cursor != i64::MIN && decoder_resume.is_none_or(|at| cursor > at) {
                let at = resume.map_or(cursor, |old| old.max(cursor));
                aligning = !q.trim_before(at, decoder.thread());
                resume = Some(at);
                r.us = resume;
            } else {
                // 本地解码器或 Producer 已按端点打开时的游标裁过一次。
                // 只有无声播放继续推进时才需要再裁掉新旧游标之间的 PCM。
                aligning = q.head().is_none();
            }
        }
        update_buffer(q, r);
        let done = decoder.is_finished();
        if done && q.buffered() == 0 {
            return Ok(true);
        }
        let first_video = s.video.load(Acquire);
        if commands.pause_request().is_some() {
            s.publish(*r);
            if commands.wait_running(stop)?.is_none() {
                return Ok(false);
            }
            continue;
        }
        // 直播视频可能领先已停用的音轨。若待补的时间已覆盖预缓冲，
        // 应立即启动计划内静音，释放压缩视频配额以便同一连接继续读音频。
        let enough_lead = r.recovery_pending
            && resume.is_some_and(|at| {
                q.head()
                    .is_some_and(|head| head.saturating_sub(at) >= 60_000)
            });
        if aligning
            || first_video == i64::MIN
            || (r.queued < threshold && !q.full() && !done && !enough_lead)
        {
            s.publish(*r);
            // 只在首帧或 PCM 尚未到达时限时复查；暂停/首帧/退出可提前唤醒。
            commands.event.wait(5)?;
            continue;
        }
        let Some(first) = q.head() else { continue };
        let base = resume
            .take()
            .or_else(|| r.first_us.is_none().then_some(first_video));
        let mut lead = lead_frames(first, base, format.rate)?;
        let start = first.saturating_sub(pcm::micros(lead as i64, format.rate));
        let mut clock = Playhead::new(start, device.position()?, r.frequency, format.rate);
        let mut restart = Restart::default();
        let mut started = false;
        let mut draining = false;
        let mut drain_polls = 0;
        loop {
            let stopping = stop.load(Acquire);
            if stopping && !started {
                return Ok(false);
            }
            let request = commands.pause_request();
            if started && (stopping || request.is_some()) {
                let before_padding = device.padding()?;
                let before_raw = clock.at(device.position()?);
                let before_stop = Instant::now();
                device.stop()?;
                let position = device.position()?;
                let stopped = Instant::now();
                let raw = clock.at(position);
                r.padding = device.padding()?;
                let before_us = restart.at(before_raw, before_stop);
                let us = if draining {
                    raw
                } else {
                    clock.pause_limit(before_us, raw, before_padding, r.padding)
                };
                // 换端点和暂停采用相同的 Stop 跳变校正。切换不计作暂停。
                let Some(request) = request.filter(|_| !stopping) else {
                    r.position = position;
                    r.us = Some(us);
                    r.at = stopped;
                    r.end = us;
                    r.restart_ceiling = None;
                    return Ok(false);
                };
                r.paused_at(
                    request,
                    before_stop,
                    stopped,
                    (before_raw, raw),
                    position,
                    us,
                );
                s.store(*r);
                let Some(resume) = commands.wait_running(stop)? else {
                    return Ok(false);
                };
                // 原始锚不能永久扣除 Stop 时的跳变，设备会在恢复后短暂停在此处。
                clock.resume(raw, device.position()?);
                device.start()?;
                let started_at = Instant::now();
                restart = Restart::new(started_at, us, raw);
                r.resume_latency_us = Some(elapsed_us(resume, started_at));
                r.state = State::Playing;
            }
            let padding = device.padding()?;
            r.position = device.position()?;
            r.at = Instant::now();
            let media = restart.at(clock.at(r.position), r.at);
            if started {
                r.us = Some(media);
            }
            r.restart_ceiling = restart.ceiling();
            if draining && padding == 0 {
                // GetCurrentPadding 归零仅表示末包已交给混音器。实测此时播放头
                // 仍可落后约两个设备周期。等待有效 PCM 末尾，不能截断尾音。
                if clock.at(r.position) < clock.end() {
                    r.padding = 0;
                    s.publish(*r);
                    drain_polls += 1;
                    ensure!(drain_polls <= 50, "WASAPI 排空时播放头没有到达末尾");
                    device.wait(&commands.event, 20)?;
                    continue;
                }
                device.stop()?;
                device.reset()?;
                r.state = State::Starting;
                r.us = Some(clock.end());
                drained_end = r.us;
                r.padding = 0;
                update_buffer(q, r);
                s.store(*r);
                break;
            }
            let free = device.capacity().saturating_sub(padding) as usize;
            let mut written = 0;
            if !draining && free > 0 {
                let done = decoder.is_finished();
                let size = if done {
                    free.min(q.buffered() + lead)
                } else {
                    free
                };
                if size > 0 {
                    let prefix = lead.min(size);
                    lead -= prefix;
                    clock.submit(prefix);
                    let gain = f32::from_bits(s.gain.load(Acquire));
                    if gain != r.gain {
                        r.gain = gain;
                        r.input_peak = 0.;
                        r.output_peak = 0.;
                    }
                    let mut fill = Fill::default();
                    device.write(size as u32, |out| {
                        let (silence, media) = out.split_at_mut(prefix * format.channels as usize);
                        silence.fill(0.);
                        fill = q.fill(media, gain, clock.end(), decoder.thread());
                    })?;
                    written = size as u32;
                    r.input_peak = r.input_peak.max(fill.input_peak);
                    r.output_peak = r.output_peak.max(fill.output_peak);
                    r.submitted += fill.frames as u64;
                    clock.submit(fill.frames);
                    if fill.frames + prefix != size {
                        // 补零只在本次请求内发生，排尽该段再预缓冲，不把补零纳入播放头。
                        r.padded_frames += (size - prefix - fill.frames) as u64;
                        if !fill.discontinuity && !decoder.is_finished() {
                            r.underruns += 1;
                        }
                        draining = true;
                    }
                }
                if done && q.buffered() == 0 && lead == 0 {
                    draining = true;
                }
            }
            r.end = clock.end();
            r.padding = padding + written;
            r.peak_padding = r.peak_padding.max(r.padding);
            update_buffer(q, r);
            if !started {
                // 首次填充时收到暂停，不启动端点，也不将其计为运行中的 Stop。
                if commands.wait_running(stop)?.is_none() {
                    return Ok(false);
                }
                r.at = Instant::now();
                device.start()?;
                started = true;
                // 首次填充失败或切换输出时仍须保留视频先到的前导静音。
                // 只有 Start 成功后才把首个 PCM 时间戳交给下一次设备重建。
                r.first_us.get_or_insert(first);
                // 同视频的大幅间断规则，保留原始 PTS。首段未 Start、被取消或
                // Start 失败时沿用上一次实际播放的位置和偏移。
                if let Some(end) = drained_end.take()
                    && start.abs_diff(end) > 2_000
                {
                    r.last_change = crate::SegmentChange {
                        serial: r.last_change.serial.saturating_add(1),
                        end_us: end,
                        start_us: start,
                    };
                    r.discontinuity_us = r
                        .discontinuity_us
                        .saturating_add(r.last_change.accounted_us());
                }
                r.us = Some(media);
                if std::mem::take(&mut r.recovery_pending) {
                    r.recoveries = r.recoveries.saturating_add(1);
                }
                r.state = State::Playing;
            }
            s.publish(*r);
            match device.wait(&commands.event, 30)? {
                Wake::Device => timeouts = 0,
                Wake::Command => {}
                Wake::Timeout => {
                    timeouts += 1;
                    ensure!(timeouts < 10, "WASAPI 无设备事件");
                }
            }
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_reopen_fills_only_the_gap_from_the_new_cursor() {
        // 断开 5 秒，重新启用音频轨道时下一包领先当前画面 120 ms。
        for rate in [44_100, 48_000] {
            let lead = lead_frames(5_120_000, Some(5_000_000), rate).unwrap();
            assert_eq!(pcm::micros(lead as i64, rate), 120_000);
            assert_eq!(lead_frames(4_990_000, Some(5_000_000), rate).unwrap(), 0);
            assert_eq!(lead_frames(5_120_000, None, rate).unwrap(), 0);
            assert!(lead_frames(i64::MAX, Some(-1), rate).is_err());
        }
    }
}
