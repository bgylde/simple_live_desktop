use super::{Engine, Kind, MAX_BATCH, MAX_PENDING, Message, Settings};
use std::time::Duration;

pub(crate) const GAP: f32 = 12.;

/// 宿主先扣除底部控制条。宽高都是 DIP，设备缩放只参与缓存失效。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Viewport {
    pub width: f32,
    pub height: f32,
    pub scale: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Geometry {
    pub width: f32,
    pub rows: usize,
    pub size: u16,
    top: f32,
    line: f32,
    dpi: f32,
    bold: bool,
}

impl Geometry {
    fn new(v: Viewport, p: Settings, compact: bool) -> Self {
        // NSDanmaku 直播基准 25 DIP。两档压力回放共用 16 DIP 紧凑字。
        let size = ((if compact { 16 } else { 25 }) * p.scale + 50) / 100;
        let top = f32::from(p.top);
        let line = (f32::from(size) * 1.4).ceil() + 2.;
        // NSDanmaku 先计行，再遍历 row < 行数 × DanmakuArea。只从视频
        // 能完整容纳的行里按比例向上取整，避免小窗选 10% 后一条也看不到。
        let full_rows = if v.height.is_finite() {
            ((v.height - top).max(0.) / line) as usize
        } else {
            0
        };
        let rows = full_rows
            .saturating_mul(usize::from(p.area))
            .div_ceil(100)
            .min(MAX_PENDING);
        Self {
            width: if v.width.is_finite() {
                v.width.max(0.)
            } else {
                0.
            },
            rows,
            size,
            top,
            line,
            dpi: v.scale,
            bold: p.bold,
        }
    }
}

/// 已排版的绘制批次条目。宿主直接遍历切片，不为消息创建 UI 元素。
#[derive(Debug)]
pub struct Draw {
    pub message: Message,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub line_height: f32,
    pub size: u16,
    row: usize,
    pub(crate) phase: f64,
    pub(crate) repeating: bool,
    period: f64,
}

impl Draw {
    /// 实时条目刚入场时，宿主以 x 为起点，在与 Engine 相同的运动时钟上
    /// 线性插值至终点。固定弹幕只有到期时才需要下一次唤醒。
    pub fn trajectory(&self) -> (f32, Duration) {
        let end = if self.message.kind == Kind::Scroll {
            1. - self.width
        } else {
            self.x
        };
        (
            end,
            Duration::try_from_secs_f64(self.period).unwrap_or(Duration::MAX),
        )
    }

    /// 只有压测回放循环复用同一批绘制项，实时消息已在入队时确定颜色。
    pub fn screen_rgb(&self, settings: &Settings) -> u32 {
        if self.repeating && !settings.colored {
            0xffffff
        } else {
            self.message.style.rgb & 0xffffff
        }
    }

    fn period(message: &Message, width: f32, viewport: f32) -> f64 {
        if message.kind != Kind::Scroll {
            return 4.;
        }
        let normal = 1000. / f64::from(message.style.speed.clamp(50, 300));
        if width > viewport && viewport > 1. {
            // 和 advance 一样，首尾各保留 1 DIP。超过一屏只延长通过时间，
            // 线速度与同样速度设置下恰好一屏宽的弹幕相同。
            let full_distance = 2. * (f64::from(viewport) - 1.);
            normal * (f64::from(viewport) + f64::from(width) - 2.) / full_distance
        } else {
            normal
        }
    }

    pub(crate) fn new(message: Message, width: f32, g: Geometry, motion: f64) -> Self {
        let period = Self::period(&message, width, g.width);
        Self {
            message,
            width,
            x: 0.,
            y: g.top,
            line_height: g.line,
            size: g.size,
            row: 0,
            phase: -motion / period,
            repeating: false,
            period,
        }
    }
    fn remeasure(&mut self, width: f32, viewport: f32, motion: f64) {
        self.width = width;
        let period = Self::period(&self.message, width, viewport);
        if period != self.period {
            // 先用旧周期取得当前进度，再用新周期反推相位，不重播也不提前结束。
            let progress = self.progress(motion);
            self.phase = progress - motion / period;
            self.period = period;
        }
    }
    pub(crate) fn place(&mut self, row: usize, g: Geometry) {
        self.row = row;
        self.y = g.top + row as f32 * g.line;
        self.size = g.size;
        self.line_height = g.line;
    }
    fn progress(&self, motion: f64) -> f64 {
        self.phase + motion / self.period
    }
    pub(crate) fn advance(&mut self, time: f64, width: f32) -> bool {
        let p = self.progress(time);
        if !self.repeating && p >= 1. {
            return false;
        }
        self.x = if self.message.kind == Kind::Scroll {
            // 循环时首尾保留 1 DIP 在裁剪区域内。
            width - 1. - p.max(0.).fract() as f32 * (width + self.width - 2.)
        } else {
            (width - self.width) / 2.
        };
        true
    }
    fn speed(&self, w: f32) -> f32 {
        (f64::from(w + self.width - 2.) / self.period) as f32
    }
    fn follows(&self, old: &Self, width: f32) -> bool {
        if old.repeating || old.message.kind != Kind::Scroll || self.message.kind != Kind::Scroll {
            return false;
        }
        let tail = old.x + old.width;
        let room = self.x - tail - GAP;
        let speed = old.speed(width);
        let closing = self.speed(width) - speed;
        // 入场已有足够余量，且在前一条完全离开前不会追尾。
        room >= 0. && (closing <= 0. || room * speed >= tail * closing)
    }
}

impl Engine {
    fn insert(&mut self, mut item: Draw, g: Geometry) {
        // 这里只接收真实消息。固定位置必须放得下整条，滚动轨道允许首尾分时进入。
        // 循环回放有独立的宽度限制和槽位容量计算。
        let fits = match item.message.kind {
            Kind::Top | Kind::Bottom => item.width <= g.width,
            Kind::Scroll => {
                let distance = g.width + item.width - 2.;
                g.width > 1. && distance.is_finite() && distance > 0.
            }
        };
        if !item.width.is_finite() || item.width <= 0. || !fits {
            self.counts.too_wide += 1;
            return;
        }
        if self.active.len() >= MAX_PENDING {
            self.counts.overflow += 1;
            return;
        }
        if !item.advance(self.motion, g.width) {
            return;
        }
        for i in 0..g.rows {
            let row = if item.message.kind == Kind::Bottom {
                g.rows - 1 - i
            } else {
                i
            };
            if self
                .active
                .iter()
                .all(|d| d.row != row || item.follows(d, g.width))
            {
                item.place(row, g);
                self.active.push(item);
                return;
            }
        }
        self.counts.no_track += 1;
    }

    fn motion_at(&self, now: Duration, prefs: Settings) -> f64 {
        self.motion
            + now.saturating_sub(self.elapsed).as_secs_f64() * 10. / f64::from(prefs.duration)
    }

    /// 宿主能复用上一帧时，只有固定弹幕且尚未到期就无需主动重绘。
    /// 窗口失效仍使用 screen_due，保证静止的文字也会重新提交。
    pub fn animation_due(&self, now: Duration, generation: u64, settings: Settings) -> bool {
        if generation != self.generation || self.active.is_empty() || self.replay.is_some() {
            return self.screen_due(now, generation);
        }
        let motion = self.motion_at(now, settings.normalized());
        self.active
            .iter()
            .any(|d| d.message.kind == Kind::Scroll || d.progress(motion) >= 1.)
            || self.pending_messages().any(|m| m.at <= now)
    }

    /// 媒体时钟暂停时不移动。调速只改变后续路程，窗口变化按新宽度重新检查碰撞。
    pub fn frame(
        &mut self,
        now: Duration,
        generation: u64,
        view: Viewport,
        settings: Settings,
        mut measure: impl FnMut(&Message, u16) -> f32,
    ) -> &[Draw] {
        if generation < self.generation {
            return &[];
        }
        self.advance_chat(now, generation);
        let prefs = settings.normalized();
        self.motion = self.motion_at(now, prefs);
        self.elapsed = self.elapsed.max(now);
        let compact = self.replay.is_some_and(|r| r.compact());
        let g = Geometry::new(view, prefs, compact);
        self.active.retain_mut(|d| d.advance(self.motion, g.width));
        if self.geometry != Some(g) {
            self.geometry = Some(g);
            let old = std::mem::take(&mut self.active);
            if let Some(replay) = self.replay {
                self.build_replay(replay, g, &mut measure);
            }
            for mut item in old.into_iter().filter(|d| !d.repeating) {
                item.remeasure(measure(&item.message, g.size), g.width, self.motion);
                self.insert(item, g);
            }
        }
        if self.pending.entries.is_empty() {
            return &self.active;
        }
        self.expire(now);
        for _ in 0..MAX_BATCH {
            let Some((i, _)) = self
                .pending
                .entries
                .iter()
                .enumerate()
                .filter(|(_, m)| m.at <= now)
                .min_by_key(|(_, m)| (std::cmp::Reverse(m.priority), m.at))
            else {
                break;
            };
            let m = self.pending.remove(i);
            let width = measure(&m, g.size);
            self.insert(Draw::new(m, width, g, self.motion), g);
        }
        &self.active
    }
}
