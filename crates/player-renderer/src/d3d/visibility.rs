//! 只在真实 Present 报告遮挡或显式注入之后测试交换链。测试不绘制、不消费帧配额。
use super::*;
use windows::Win32::Foundation::S_OK;

const INTERVAL: Duration = Duration::from_millis(90);

/// 低频可见性快照。计数在 Renderer 的生命周期内累计，交换链重建后不沿用未完成的恢复。
/// 不并入逐帧复制的 GpuStats。成功提交仍不代表显示器已扫描输出。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VisibilityStats {
    /// 四类未恢复状态及故障数。另加 GpuStats::visibility_recoveries 即为实际 TEST 次数。
    pub occluded: u64,
    pub busy: u64,
    pub held: u64,
    pub other: u64,
    pub errors: u64,
    pub last_hresult: Option<i32>,
    pub last_result: Option<&'static str>,
    pub last_probe_us: Option<u64>,
    pub max_probe_us: Option<u64>,
    /// 最近一次实际 TEST 返回时，距本次遮挡或注入开始的时间。
    pub last_occlusion_us: Option<u64>,
    /// 同一交换链上，TEST 恢复后首次真正 Present 返回 S_OK 的次数和最近一次等待时间。
    pub recovery_presents: u64,
    pub last_recovery_present_us: Option<u64>,
    pub recovery_pending: bool,
}

fn elapsed_us(since: Instant, now: Instant) -> u64 {
    now.saturating_duration_since(since)
        .as_micros()
        .min(u128::from(u64::MAX)) as u64
}

// 遮挡属于交换链，重建设备时自动丢弃；累计计数和注入次数属于 Renderer。
#[derive(Default)]
pub(super) enum Visibility {
    #[default]
    Visible,
    Recovered(Instant),
    Occluded {
        since: Instant,
        last_check: Instant,
        hold_until: Option<Instant>,
    },
}

impl Visibility {
    fn snapshot(&self, detail: VisibilityStats) -> VisibilityStats {
        VisibilityStats {
            recovery_pending: matches!(self, Self::Recovered(_)),
            ..detail
        }
    }

    pub(super) fn occluded(&self) -> bool {
        matches!(self, Self::Occluded { .. })
    }

    pub(super) fn observe(&mut self, detail: &mut VisibilityStats, code: HRESULT, now: Instant) {
        if code == DXGI_STATUS_OCCLUDED {
            *self = Self::Occluded {
                since: now,
                last_check: now,
                hold_until: None,
            };
        } else if let Self::Recovered(at) = self
            && code == S_OK
        {
            detail.recovery_presents += 1;
            detail.last_recovery_present_us = Some(elapsed_us(*at, now));
            *self = Self::Visible;
        }
    }

    fn inject(&mut self, stats: &mut GpuStats, now: Instant, duration: Duration) -> bool {
        if self.occluded() || stats.occlusion_injections != 0 || duration.is_zero() {
            return false;
        }
        let Some(until) = now.checked_add(duration) else {
            return false;
        };
        stats.occlusion_injections += 1;
        *self = Self::Occluded {
            since: now,
            last_check: now,
            hold_until: Some(until),
        };
        true
    }

    fn probe(
        &mut self,
        stats: &mut GpuStats,
        detail: &mut VisibilityStats,
        mut clock: impl FnMut() -> Instant,
        test: impl FnOnce() -> HRESULT,
    ) -> Result<bool> {
        let Self::Occluded {
            since,
            last_check,
            hold_until,
        } = self
        else {
            return Ok(true);
        };
        let now = clock();
        if now.saturating_duration_since(*last_check) < INTERVAL {
            stats.visibility_deferred += 1;
            return Ok(false);
        }
        *last_check = now;
        stats.visibility_probes += 1;
        let code = test();
        let end = clock();
        detail.last_hresult = Some(code.0);
        detail.last_probe_us = Some(elapsed_us(now, end));
        detail.max_probe_us = detail.max_probe_us.max(detail.last_probe_us);
        detail.last_occlusion_us = Some(elapsed_us(*since, end));
        let result = match code {
            // 仍忙不代表窗口可见。注入的最短遮挡时间到期后，也必须收到真实 S_OK。
            DXGI_STATUS_OCCLUDED => {
                detail.occluded += 1;
                "occluded"
            }
            DXGI_ERROR_WAS_STILL_DRAWING => {
                detail.busy += 1;
                "busy"
            }
            S_OK if hold_until.is_none_or(|until| now >= until) => {
                *self = Self::Recovered(end);
                stats.visibility_recoveries += 1;
                "recovered"
            }
            S_OK => {
                detail.held += 1;
                "held"
            }
            other if other.is_err() => {
                detail.errors += 1;
                "error"
            }
            _ => {
                detail.other += 1;
                "other"
            }
        };
        detail.last_result = Some(result);
        // 先留存原始失败证据。忙状态可重试，未知的成功类状态不能证明已恢复。
        if code != DXGI_ERROR_WAS_STILL_DRAWING {
            code.ok().context("DXGI Present(TEST)")?;
        }
        Ok(!self.occluded())
    }
}

impl Gpu {
    pub(super) fn probe_visibility(
        &mut self,
        stats: &mut GpuStats,
        detail: &mut VisibilityStats,
    ) -> Result<bool> {
        let was_occluded = self.visibility.occluded();
        let visible = self.visibility.probe(stats, detail, Instant::now, || {
            // SAFETY: 仅窗口线程访问此交换链。TEST 不翻转后缓冲；
            // 此路径单独使用 TEST，与 DO_NOT_WAIT 组合会返回 DXGI_ERROR_INVALID_CALL。
            unsafe { self.swap.Present(0, DXGI_PRESENT_TEST) }
        })?;
        if was_occluded
            && visible
            && let Some(gate) = &mut self.gate
        {
            // 遮挡的空闲时长不能触发帧延迟门控的超时回退。已预留的信号继续有效。
            gate.stalled = None;
        }
        Ok(visible)
    }
}

impl Renderer {
    /// 仅在指标采样时取快照，常规 Present 不增加取时或分配。
    pub fn visibility_stats(&self) -> VisibilityStats {
        self.gpu.as_ref().map_or(self.visibility_stats, |gpu| {
            gpu.visibility.snapshot(self.visibility_stats)
        })
    }

    /// 当前交换链是否在等候可见性确认。窗口最小化、未激活与 GPU 忙不单独触发此状态。
    pub fn occluded(&self) -> bool {
        self.gpu
            .as_ref()
            .is_some_and(|gpu| gpu.visibility.occluded())
    }

    /// 正常播放直接返回 true。遮挡时每 90 ms 至多调用一次非阻塞 TEST；
    /// true 仅允许继续检查时钟和帧配额，不能据此释放待呈现帧或上报首帧。
    /// 设备错误交给宿主，避免仍有解码器共享设备时在探测中重建。
    pub fn probe_visibility(&mut self) -> Result<bool> {
        self.gpu
            .as_mut()
            .context("D3D11 设备不可用")?
            .probe_visibility(&mut self.stats, &mut self.visibility_stats)
    }

    /// 仅供显式本地回归。一个 Renderer 至多注入一次，最短持续 duration；
    /// 不覆盖实际遮挡，不伪造 Present 结果，也不影响窗口本身或其他应用。
    pub fn inject_occlusion_once(&mut self, duration: Duration) -> bool {
        self.gpu.as_mut().is_some_and(|gpu| {
            gpu.visibility
                .inject(&mut self.stats, Instant::now(), duration)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::S_FALSE;

    #[test]
    fn visible_and_busy_frames_never_probe() -> Result<()> {
        let mut visibility = Visibility::default();
        let mut stats = GpuStats::default();
        let mut detail = VisibilityStats::default();
        for code in [S_OK, DXGI_ERROR_WAS_STILL_DRAWING, S_OK] {
            visibility.observe(&mut detail, code, Instant::now());
            assert!(visibility.probe(
                &mut stats,
                &mut detail,
                || unreachable!(),
                || unreachable!()
            )?);
        }
        assert_eq!(stats, GpuStats::default());
        assert_eq!(detail, VisibilityStats::default());
        Ok(())
    }

    #[test]
    fn only_confirmed_test_success_resumes_without_counting_a_frame() -> Result<()> {
        let start = Instant::now();
        let mut visibility = Visibility::default();
        let mut stats = GpuStats::default();
        let mut detail = VisibilityStats::default();
        assert!(!stats.record_present(true, Duration::from_micros(15), DXGI_STATUS_OCCLUDED)?);
        visibility.observe(&mut detail, DXGI_STATUS_OCCLUDED, start);
        assert!(visibility.occluded());
        assert!(!visibility.inject(&mut stats, start, INTERVAL));
        let before = stats;
        for (i, code) in [
            DXGI_STATUS_OCCLUDED,
            DXGI_ERROR_WAS_STILL_DRAWING,
            S_FALSE,
            S_OK,
        ]
        .into_iter()
        .enumerate()
        {
            let due = start + INTERVAL * (i as u32 + 1);
            let prior = detail;
            assert!(!visibility.probe(
                &mut stats,
                &mut detail,
                || due - Duration::from_millis(1),
                || unreachable!()
            )?);
            assert_eq!(detail, prior);
            let mut times = [due, due + Duration::from_micros(17 - i as u64)].into_iter();
            assert_eq!(
                visibility.probe(&mut stats, &mut detail, || times.next().unwrap(), || code)?,
                code == S_OK
            );
            assert_eq!(detail.last_hresult, Some(code.0));
            assert_eq!(
                detail.last_result,
                Some(["occluded", "busy", "other", "recovered"][i])
            );
            assert_eq!(visibility.occluded(), code != S_OK);
        }
        assert!(visibility.probe(
            &mut stats,
            &mut detail,
            || unreachable!(),
            || unreachable!()
        )?);
        assert_eq!(
            (
                detail.occluded,
                detail.busy,
                detail.other,
                detail.held,
                detail.errors
            ),
            (1, 1, 1, 0, 0)
        );
        assert_eq!(
            (detail.last_probe_us, detail.max_probe_us),
            (Some(14), Some(17))
        );
        assert_eq!(detail.last_occlusion_us, Some(360_014));
        assert!(visibility.snapshot(detail).recovery_pending);
        assert_eq!(detail.recovery_presents, 0);
        let at = start + Duration::from_micros(360_014);
        visibility.observe(&mut detail, DXGI_ERROR_WAS_STILL_DRAWING, at);
        assert!(visibility.snapshot(detail).recovery_pending);
        visibility.observe(&mut detail, S_OK, at + Duration::from_millis(8));
        visibility.observe(&mut detail, S_OK, at + Duration::from_millis(20));
        assert!(!visibility.snapshot(detail).recovery_pending);
        assert_eq!(
            (detail.recovery_presents, detail.last_recovery_present_us),
            (1, Some(8_000))
        );
        assert_eq!(
            stats,
            GpuStats {
                visibility_probes: 4,
                visibility_recoveries: 1,
                visibility_deferred: 4,
                ..before
            }
        );
        Ok(())
    }

    #[test]
    fn probe_propagates_device_loss_and_preserves_the_idle_state() {
        let mut visibility = Visibility::default();
        let mut stats = GpuStats::default();
        let start = Instant::now();
        let mut detail = VisibilityStats::default();
        visibility.observe(&mut detail, DXGI_STATUS_OCCLUDED, start);
        let err = visibility
            .probe(
                &mut stats,
                &mut detail,
                || start + INTERVAL,
                || DXGI_ERROR_DEVICE_REMOVED,
            )
            .unwrap_err();
        assert_eq!(
            err.downcast_ref::<windows::core::Error>().unwrap().code(),
            DXGI_ERROR_DEVICE_REMOVED
        );
        assert!(visibility.occluded());
        assert_eq!(stats.visibility_probes, 1);
        assert_eq!(stats.visibility_recoveries, 0);
        assert_eq!(detail.errors, 1);
        assert_eq!(detail.last_result, Some("error"));
        assert_eq!(detail.last_hresult, Some(DXGI_ERROR_DEVICE_REMOVED.0));
        assert_eq!(detail.last_occlusion_us, Some(90_000));
    }

    #[test]
    fn injection_expires_once_and_still_needs_a_visible_swap_chain() -> Result<()> {
        let mut visibility = Visibility::default();
        let mut stats = GpuStats::default();
        let start = Instant::now();
        let mut detail = VisibilityStats::default();
        assert!(!visibility.inject(&mut stats, start, Duration::ZERO));
        assert!(visibility.inject(&mut stats, start, Duration::from_millis(240)));
        assert!(!visibility.inject(&mut stats, start, INTERVAL));
        for n in [1, 2] {
            assert!(!visibility.probe(
                &mut stats,
                &mut detail,
                || start + INTERVAL * n,
                || S_OK
            )?);
            assert_eq!(detail.last_result, Some("held"));
            assert_eq!(detail.last_hresult, Some(S_OK.0));
            assert!(!visibility.snapshot(detail).recovery_pending);
        }
        assert!(!visibility.probe(
            &mut stats,
            &mut detail,
            || start + INTERVAL * 3,
            || DXGI_STATUS_OCCLUDED
        )?);
        assert!(visibility.probe(&mut stats, &mut detail, || start + INTERVAL * 4, || S_OK)?);
        assert_eq!((detail.held, detail.occluded), (2, 1));
        assert!(!visibility.occluded());
        assert!(!visibility.inject(&mut stats, start, INTERVAL));
        // 即使换了交换链，注入预算仍属于同一 Renderer。
        assert!(!Visibility::default().inject(&mut stats, start, INTERVAL));
        assert_eq!(
            stats,
            GpuStats {
                visibility_probes: 4,
                visibility_recoveries: 1,
                occlusion_injections: 1,
                ..Default::default()
            }
        );
        Ok(())
    }

    #[test]
    fn rebuilding_or_reoccluding_does_not_carry_a_pending_present_to_another_recovery() -> Result<()>
    {
        let start = Instant::now();
        let mut stats = GpuStats::default();
        let mut detail = VisibilityStats::default();
        let mut visibility = Visibility::default();
        for n in [0, 2, 4] {
            visibility.observe(&mut detail, DXGI_STATUS_OCCLUDED, start + INTERVAL * n);
            assert!(!visibility.snapshot(detail).recovery_pending);
            assert!(visibility.probe(
                &mut stats,
                &mut detail,
                || start + INTERVAL * (n + 1),
                || S_OK
            )?);
            assert!(visibility.snapshot(detail).recovery_pending);
            if n == 2 {
                visibility = Visibility::default();
                assert!(!visibility.snapshot(detail).recovery_pending);
                visibility.observe(&mut detail, S_OK, start + INTERVAL * 4);
                assert_eq!(detail.recovery_presents, 0);
                assert_eq!(detail.last_result, Some("recovered"));
            }
        }
        visibility.observe(&mut detail, S_OK, start + INTERVAL * 6);
        assert_eq!(
            (stats.visibility_recoveries, detail.recovery_presents),
            (3, 1)
        );
        Ok(())
    }
}
