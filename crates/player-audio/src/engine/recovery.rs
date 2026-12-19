//! 没有活动端点时退出短暂的冻结期。仅保留原管理线程，停止生产音频包。
//! 下一次枚举位于后台，关闭和手动选择可以提前唤醒。同一时刻不会有两个输出。
use super::*;

const PROBE_INTERVAL: Duration = Duration::from_secs(1);

pub(super) fn missing(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<WindowsError>()
        .is_some_and(|e| e.code() == HRESULT::from_win32(ERROR_NOT_FOUND.0))
}

fn advance_silent(report: &mut Snapshot, cursor: i64) {
    if cursor != i64::MIN {
        let resume = report.us.map_or(cursor, |old| old.max(cursor));
        report.us = Some(resume);
        report.end = resume;
    }
}

pub(super) fn wait(
    shared: &Shared,
    suspend: Option<&Suspend>,
    cause: anyhow::Error,
    mut probe: impl FnMut() -> Result<Option<String>>,
    mut park: impl FnMut(Duration),
) -> Result<Option<String>> {
    let Some(suspend) = suspend else {
        return Err(cause);
    };
    if shared.quit.load(Acquire) {
        return Ok(None);
    }
    suspend()?;
    // 新端点在 Start 前再次消失时，直播可能还在按无声时钟消费视频。
    // 接续这段已走过的媒体时间。成功启播后只认设备位置，旧游标不可跨段沿用。
    let mut previous = shared.get();
    let cursor = shared.silent_cursor.swap(i64::MIN, AcqRel);
    if previous.recovery_pending {
        advance_silent(&mut previous, cursor);
    }
    shared.store(Snapshot {
        state: State::Unavailable,
        waiting_endpoint: true,
        recovery_pending: false,
        outages: previous.outages.saturating_add(1),
        padding: 0,
        queued: 0,
        restart_ceiling: None,
        ..previous
    });
    while !shared.quit.load(Acquire) {
        park(PROBE_INTERVAL);
        if shared.quit.load(Acquire) {
            break;
        }
        let id = match probe() {
            Ok(Some(id)) => id,
            Ok(None) => continue,
            Err(e) if missing(&e) => continue,
            Err(e) => return Err(e),
        };
        if shared.quit.load(Acquire) {
            break;
        }
        let mut report = shared.get();
        advance_silent(&mut report, shared.silent_cursor.load(Acquire));
        report.state = State::Rebuilding;
        report.waiting_endpoint = false;
        report.recovery_pending = true;
        shared.store(report);
        return Ok(Some(id));
    }
    Ok(None)
}

#[cfg(test)]
mod tests;
