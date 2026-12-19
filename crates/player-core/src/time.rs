use std::time::{Duration, Instant};

/// 所有读数均相对于同一会话起点。测试可传入读取虚拟时钟的闭包。
pub trait Clock {
    fn now(&self) -> Duration;
}

impl<F: Fn() -> Duration> Clock for F {
    fn now(&self) -> Duration {
        self()
    }
}

pub struct MonotonicClock(Instant);

impl Default for MonotonicClock {
    fn default() -> Self {
        Self(Instant::now())
    }
}

impl Clock for MonotonicClock {
    fn now(&self) -> Duration {
        self.0.elapsed()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimestampError {
    InvalidTimeBase,
    Overflow,
}

/// 输入以 numerator / denominator 秒为单位。四舍五入，恰好半微秒时远离零。
pub fn pts_micros(
    pts: Option<i64>,
    numerator: u32,
    denominator: u32,
) -> Result<Option<i64>, TimestampError> {
    if numerator == 0 || denominator == 0 {
        return Err(TimestampError::InvalidTimeBase);
    }
    let Some(pts) = pts else { return Ok(None) };
    // i64 × u32 × 10^6 加上舍入偏移仍在 i128 范围内。
    let scaled = i128::from(pts) * i128::from(numerator) * 1_000_000;
    let divisor = i128::from(denominator);
    let rounded = (scaled + scaled.signum() * (divisor / 2)) / divisor;
    i64::try_from(rounded)
        .map(Some)
        .map_err(|_| TimestampError::Overflow)
}
