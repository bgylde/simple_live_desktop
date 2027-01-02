use crate::{
    Draw, Engine, Kind, MAX_BATCH, MAX_PENDING, Message, Style,
    tracks::{GAP, Geometry},
};
use std::time::Duration;

const SHORT: &[&str] = &[
    "落日",
    "好美",
    "风起了",
    "晚霞",
    "好耶",
    "水面",
    "好看",
    "好想去",
    "飞鸟",
    "晚安",
    "远山",
    "橙色",
    "松间月",
    "青山",
    "好温柔",
    "打卡",
    "出片",
    "星星",
    "好治愈",
    "开播啦",
    "Hi!",
    "Nice",
    "666",
    "Cafe\u{301}",
    "⭐",
    "夕阳",
    "蓝调",
    "湖光",
    "相逢",
    "再见",
    "风声",
    "好喜欢",
    "水波",
    "来了",
    "安静",
    "此刻",
    "小舟",
    "花火",
    "日落",
    "晴空",
];
const CHAT: &[&str] = &[
    "这片晚霞太美了",
    "远处还有飞鸟",
    "Simple Live · 弹幕测试",
    "画面很清楚",
    "等到星星出来吧",
    "好像一张明信片",
    "晚风吹过湖面",
    "天边有一抹金色",
    "今天也辛苦了",
    "好想去湖边散步",
    "Cafe\u{301} 的傍晚",
    "看见那只鸟了吗",
    "这里好安静",
    "等下一场日落",
    "晚霞 🌅",
    "See you!",
];
const COLORS: [u32; 8] = [
    0xffffff, 0xb8f4ff, 0xffedb4, 0xffffff, 0xffcddd, 0xffffff, 0xccffdb, 0xffffff,
];

/// 离线压力输入按序号独立取样，分批边界、刷新率和产生输入的线程不影响结果。
pub fn sample_message(seed: u64, id: u64) -> Message {
    let kind = match id % 16 {
        0 => Kind::Top,
        8 => Kind::Bottom,
        _ => Kind::Scroll,
    };
    Replay::new(0, seed).message(id, 1, kind, Duration::ZERO, false)
}

// 按槽位独立取样的 SplitMix64，回放与定时器频率无关。
fn mix(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e3779b97f4a7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d049bb133111eb);
    x ^ (x >> 31)
}

/// 每代只需保存可能被重排的固定槽位。独立聊天 ID 单调递增，不需留存。
#[derive(Default)]
pub(crate) struct Seen([u64; MAX_PENDING.div_ceil(64)]);

impl Seen {
    pub(crate) fn first(&mut self, id: u64) -> bool {
        if id >= MAX_PENDING as u64 {
            return true;
        }
        let word = &mut self.0[id as usize / 64];
        let mask = 1u64 << (id % 64);
        let fresh = *word & mask == 0;
        *word |= mask;
        fresh
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Replay {
    pub density: usize,
    pub next_chat: u64,
    seed: u64,
}

impl Replay {
    // V09 的非零两档应共用字号、文本池与颜色，避免密度变化时同时更换字体。
    pub fn compact(self) -> bool {
        self.density >= 50
    }

    pub fn new(density: usize, seed: u64) -> Self {
        Self {
            density: density.min(MAX_PENDING),
            next_chat: 0,
            seed,
        }
    }

    fn message(&self, id: u64, generation: u64, kind: Kind, at: Duration, chat: bool) -> Message {
        let pool = if self.compact() && !chat { SHORT } else { CHAT };
        let index = if chat || self.density <= CHAT.len() {
            // 短序列做无放回回放，避免低密度默认画面内重复同一句。
            let cycle = id / CHAT.len() as u64;
            let first = mix(self.seed.wrapping_add(cycle)) as usize;
            let slot = id as usize % CHAT.len();
            first.wrapping_add(slot * 5) % CHAT.len()
        } else {
            mix(self.seed.wrapping_add(id)) as usize % pool.len()
        };
        // 低密度时聊天与画面复用同一批消息；两者独立取样时分开 ID 空间。
        let id = if chat && self.density > CHAT.len() {
            id + MAX_PENDING as u64
        } else {
            id
        };
        Message {
            images: None,
            user: None,
            id,
            generation,
            at,
            kind,
            text: pool[index].into(),
            style: Style {
                rgb: COLORS[index % COLORS.len()],
                ..Style::default()
            },
            priority: u8::from(kind != Kind::Scroll),
        }
    }
}

impl Engine {
    /// 互动列表有独立节奏。隐藏画面不停止聊天，长时间后台后只补最近一个批次。
    pub fn advance_chat(&mut self, now: Duration, generation: u64) {
        if generation < self.generation {
            return;
        }
        self.select(generation);
        let Some(mut replay) = self.replay else {
            return;
        };
        let end = 16 + now.as_millis().min(u128::from(u64::MAX)) as u64 / 750;
        let first = replay.next_chat.max(end.saturating_sub(MAX_BATCH as u64));
        for i in first..end {
            let at = Duration::from_millis(i.saturating_sub(15).saturating_mul(750));
            let m = replay.message(i, generation, Kind::Scroll, at, true);
            if self.accept(&m, true) {
                self.remember(m);
            }
        }
        replay.next_chat = replay.next_chat.max(end);
        self.replay = Some(replay);
    }

    pub(crate) fn build_replay(
        &mut self,
        r: Replay,
        g: Geometry,
        measure: &mut impl FnMut(&Message, u16) -> f32,
    ) {
        if r.density == 0 {
            return;
        }
        if g.rows == 0 || g.width < GAP {
            for id in 0..r.density {
                self.counts.no_track += u64::from(self.replay_limited.first(id as u64));
            }
            return;
        }
        let fixed = usize::from(r.density >= 4 && g.rows >= 3);
        let scrolling = r.density - 2 * fixed;
        let rows = (g.rows - 2 * fixed).min(scrolling);
        let mut id = 0;
        for row in 0..rows + 2 * fixed {
            let (kind, desired) = if fixed > 0 && row == 0 {
                (Kind::Top, 1)
            } else if fixed > 0 && row == rows + 1 {
                (Kind::Bottom, 1)
            } else {
                (
                    Kind::Scroll,
                    scrolling / rows + usize::from(row - fixed < scrolling % rows),
                )
            };
            let start = self.active.len();
            let mut widest = 0_f32;
            for _ in 0..desired {
                let m = r.message(id, self.generation, kind, Duration::ZERO, false);
                id += 1;
                if !self.accept(&m, true) {
                    continue;
                }
                let width = measure(&m, g.size);
                if width > g.width || width <= 0. || !width.is_finite() {
                    self.counts.too_wide += u64::from(self.replay_limited.first(m.id));
                    continue;
                }
                widest = widest.max(width);
                let mut draw = Draw::new(m, width, g, 0.);
                draw.place(
                    if kind == Kind::Bottom {
                        g.rows - 1
                    } else {
                        row
                    },
                    g,
                );
                self.active.push(draw);
            }
            // 同一轨道等周期、等相位间隔。长消息速度更高。相邻间距下界为
            // (W - 2 + widest) / n - widest，覆盖整个周期和循环后的追尾。
            let capacity = if kind == Kind::Scroll {
                (((g.width - 2. + widest) / (widest + GAP)).floor() as usize).max(1)
            } else {
                1
            };
            let n = (self.active.len() - start).min(capacity);
            for item in &self.active[start + n..] {
                self.counts.no_track += u64::from(self.replay_limited.first(item.message.id));
            }
            self.active.truncate(start + n);
            let offset = (mix(r.seed ^ row as u64) >> 11) as f64 / (1u64 << 53) as f64;
            for (i, item) in self.active[start..].iter_mut().enumerate() {
                item.repeating = true;
                item.phase = (i as f64 + offset) / n as f64;
                item.advance(self.motion, g.width);
            }
        }
    }
}
