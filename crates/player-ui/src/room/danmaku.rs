//! 单个 GPUI Canvas 一次提交整个弹幕批次。半透明时按行分片合成后再交给 GPUI。
mod layers;
mod raster;
#[cfg(test)]
mod window_test;
use super::Layout;
use gpui::{
    AnyElement, LineLayout, Pixels, Point, TextRun, Window, canvas, div, font, point, prelude::*,
    px, rgb,
};
use simple_live_danmaku::{Effect, Engine, Message, Settings, Viewport};
use std::{
    cell::RefCell,
    collections::HashMap,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

impl Layout {
    fn danmaku_viewport(self) -> Viewport {
        // video_h 已经扣除了标题栏和常规命令栏，UWP 浮动控件覆盖在弹幕上方。
        // 显隐浮层不能使整屏弹幕重新排轨。
        Viewport {
            width: self.video_w,
            height: self.video_h,
            scale: self.scale,
        }
    }
}

const MAX_LINES: usize = 512;
pub(super) const DEFAULT_DENSITY: usize = 8;
const MAX_BYTES: usize = 8 * 1024 * 1024;
const BUCKET_US: u64 = 25;

#[derive(Default, Debug, Clone, Copy)]
pub(super) struct Stats {
    pub generation: u64,
    pub wrong_generation: u64,
    pub seed: u64,
    pub target: usize,
    pub painted: usize,
    pub active: usize,
    pub queued: usize,
    pub peak_visible: usize,
    pub frames: u64,
    pub target_frames: u64,
    pub drawn: u64,
    pub counts: simple_live_danmaku::Counts,
    pub keywords: usize,
    pub paint_errors: u64,
    pub applied: Settings,
    pub effect_frames: [u64; 4],
    pub edge_glyphs: u64,
    pub layers: layers::Counts,
    pub culled_glyphs: u64,
    pub wide_scroll_drawn: u64,
    pub cache_entries: usize,
    pub cache_peak_entries: usize,
    pub cache_bytes: usize,
    pub cache_peak_bytes: usize,
    pub cache_hits: u64,
    pub cache_misses: u64,
    pub missing_glyphs: u64,
    pub last_us: u64,
    last_layout_us: u64,
    last_misses: u64,
    pub total_us: u64,
    pub max_us: u64,
    pub layout_max_us: u64,
    pub paint_max_us: u64,
    pub peak_layout_us: u64,
    pub peak_misses: u64,
    pub peak_drawn: usize,
    pub peak_frame: u64,
    pub p50_us: u64,
    pub p95_us: u64,
}

#[derive(Clone, Hash, PartialEq, Eq)]
struct Key {
    images: Vec<(u64, std::ops::Range<usize>)>,
    text: Arc<str>,
    size: u16,
    bold: bool,
}

struct Line {
    icons: crate::emotes::Icons,
    id: u64,
    overhang: Pixels,
    layout: Arc<LineLayout>,
    bytes: usize,
    used: u64,
}

#[derive(Default)]
struct Cache {
    lines: HashMap<Key, Line>,
    bytes: usize,
    peak_bytes: usize,
    peak_entries: usize,
    hits: u64,
    misses: u64,
    missing_glyphs: u64,
}

/// GPUI 已做过字体回退。对仍为 .notdef 的字形，按 UTF-8 原文位置替换一次，
/// 不修改互动区文本。字形顺序可能与字节顺序不同，也可能共享同一位置。
fn fallback_text(
    source: &str,
    glyphs: impl Iterator<Item = (u32, usize)>,
) -> Option<(String, u64)> {
    let mut missing: Vec<_> = glyphs
        .filter_map(|(id, i)| {
            (id == 0 && i < source.len() && source.is_char_boundary(i)).then_some(i)
        })
        .collect();
    if missing.is_empty() {
        return None;
    }
    missing.sort_unstable();
    missing.dedup();
    let mut text = source.to_owned();
    for &i in missing.iter().rev() {
        let size = source[i..].chars().next().unwrap().len_utf8();
        text.replace_range(i..i + size, "□");
    }
    Some((text, missing.len() as u64))
}

impl Cache {
    fn get(&mut self, m: &Message, size: u16, p: Settings, window: &Window) -> &Line {
        let key = Key {
            images: m
                .images
                .as_deref()
                .unwrap_or_default()
                .iter()
                .map(|image| (image.id, image.range.clone()))
                .collect(),
            text: m.text.clone(),
            size,
            bold: p.bold,
        };
        if !self.lines.contains_key(&key) {
            self.misses += 1;
            let shape = |text: gpui::SharedString| {
                let family = font("Microsoft YaHei UI");
                let run = TextRun {
                    len: text.len(),
                    font: if p.bold { family.bold() } else { family },
                    ..Default::default()
                };
                window
                    .text_system()
                    .layout_line(text, px(f32::from(size)), &[run], None)
            };
            let (display, icons) =
                crate::emotes::Icons::prepare(m.text.clone().into(), 0, m.images.as_deref());
            let mut layout = shape(display.clone());
            let glyphs = layout
                .runs
                .iter()
                .flat_map(|run| &run.glyphs)
                .map(|g| (g.id.0, g.index));
            if let Some((fallback, n)) = fallback_text(&display, glyphs) {
                self.missing_glyphs += n;
                // 缺字替换会改变 UTF-8 偏移，保留图文行的原始排版位置。
                if m.images.is_none() {
                    layout = shape(fallback.into());
                }
            }
            // 颜色与效果在提交时处理。每条只持有一份字形布局，不计 GPUI 图集显存。
            let bytes = size_of::<Key>()
                + icons.bytes()
                + std::mem::size_of_val(key.images.as_slice())
                + size_of::<Line>()
                + size_of::<LineLayout>()
                + m.text.len()
                + layout
                    .runs
                    .iter()
                    .map(|run| size_of_val(run) + run.glyphs.len() * size_of::<gpui::ShapedGlyph>())
                    .sum::<usize>();
            while self.lines.len() >= MAX_LINES || self.bytes + bytes > MAX_BYTES {
                let Some(old) = self
                    .lines
                    .iter()
                    .min_by_key(|(_, v)| v.used)
                    .map(|(k, _)| k.clone())
                else {
                    break;
                };
                self.bytes -= self.lines.remove(&old).unwrap().bytes;
            }
            self.bytes += bytes;
            self.peak_bytes = self.peak_bytes.max(self.bytes);
            // 按回退字体实际外包框留出余量，再为描边和栅格化舍入留 2 DIP。
            // 字形位置可能非单调，不能按原文索引二分或在行首提前终止。
            let overhang = layout.runs.iter().fold(layout.font_size, |reach, run| {
                let bounds = window
                    .text_system()
                    .bounding_box(run.font_id, layout.font_size);
                reach.max(bounds.origin.x.abs()).max(bounds.right().abs())
            }) + px(2.);
            self.lines.insert(
                key.clone(),
                Line {
                    id: self.misses,
                    icons,
                    overhang,
                    layout,
                    bytes,
                    used: 0,
                },
            );
            self.peak_entries = self.peak_entries.max(self.lines.len());
        } else {
            self.hits += 1;
        }
        let line = self.lines.get_mut(&key).unwrap();
        line.used = self.hits + self.misses;
        line
    }
}

fn border_color(text: u32) -> u32 {
    let r = (text >> 16) & 255;
    let g = (text >> 8) & 255;
    let b = text & 255;
    if (r * 299 + g * 587 + b * 114) / 1000 <= 70 {
        0xffffff
    } else {
        0
    }
}

/// 每个偏移均为 DIP。描边模拟 2 DIP 描边再填字的外侧，阴影向下分散四个半透明采样。
fn edge_samples(effect: Effect) -> (&'static [(f32, f32)], f32) {
    match effect {
        Effect::Outline => (&[(-1., 0.), (1., 0.), (0., -1.), (0., 1.)], 1.),
        Effect::Shadow => (&[(-1., 1.), (1., 1.), (0., 1.), (0., 2.)], 0.32),
        Effect::Projection => (&[(1., 1.)], 1.),
        Effect::None => (&[], 0.),
    }
}

impl Line {
    fn baseline(&self, origin: Point<Pixels>, height: Pixels) -> Point<Pixels> {
        let l = &self.layout;
        origin + point(px(0.), (height - l.ascent - l.descent) / 2. + l.ascent)
    }

    /// 与 GPUI 单行左对齐排版使用同一基线。复用 GPUI 图集，先绘完整底字再填色，
    /// 避免相邻字形互相覆盖。彩色 emoji 只提交一次，不能当作可着色蒙版。
    fn paint(
        &self,
        base: Point<Pixels>,
        clip: std::ops::RangeInclusive<Pixels>,
        color: u32,
        effect: Effect,
        window: &mut Window,
    ) -> gpui::Result<(u64, u64)> {
        let l = &self.layout;
        let (samples, alpha) = edge_samples(effect);
        let mut edges = 0;
        let visible = (*clip.start() - self.overhang)..=(*clip.end() + self.overhang);
        if !samples.is_empty() {
            let edge = gpui::Hsla::from(rgb(border_color(color))).opacity(alpha);
            for run in &l.runs {
                for glyph in &run.glyphs {
                    if glyph.is_emoji || !visible.contains(&glyph.position.x) {
                        continue;
                    }
                    let pos = base + glyph.position;
                    for &(x, y) in samples {
                        window.paint_glyph(
                            pos + point(px(x), px(y)),
                            run.font_id,
                            glyph.id,
                            l.font_size,
                            edge,
                        )?;
                    }
                    edges += samples.len() as u64;
                }
            }
        }
        let paint_fill = |window: &mut Window| {
            let fill = rgb(color).into();
            let mut culled = 0;
            for run in &l.runs {
                for glyph in &run.glyphs {
                    if !visible.contains(&glyph.position.x) {
                        culled += 1;
                        continue;
                    }
                    let pos = base + glyph.position;
                    if glyph.is_emoji {
                        window.paint_emoji(pos, run.font_id, glyph.id, l.font_size)?;
                    } else {
                        window.paint_glyph(pos, run.font_id, glyph.id, l.font_size, fill)?;
                    }
                }
            }
            Ok((edges, culled))
        };
        // GPUI 会按图集页重排同层字形。滚动时正文和描边可能命中不同的亚像素
        // 变体，必须让正文在上层，避免另一页的描边反过来盖住正文。
        if edges > 0 {
            window.paint_layer(paint_fill)
        } else {
            paint_fill(window)
        }
    }
}

struct State {
    engine: Engine,
    cache: Cache,
    layers: layers::Layers,
    stats: Stats,
    histogram: Vec<u64>,
    #[cfg(feature = "client")]
    forced: Option<bool>,
}

impl State {
    fn record(&mut self, painted: usize, time: Duration, layout: Duration, misses: u64) {
        let s = &mut self.stats;
        s.painted = painted;
        s.frames += 1;
        s.effect_frames[s.applied.effect as usize] += 1;
        s.target_frames += u64::from(painted == s.target);
        s.drawn += painted as u64;
        s.peak_visible = s.peak_visible.max(painted);
        s.last_us = time.as_micros() as u64;
        s.total_us += s.last_us;
        // 阶段峰值不一定发生在同一帧。额外保留最慢帧自己的排版耗时和未命中数。
        let layout_us = layout.as_micros() as u64;
        s.last_layout_us = layout_us;
        s.last_misses = misses;
        s.layout_max_us = s.layout_max_us.max(layout_us);
        s.paint_max_us = s.paint_max_us.max(s.last_us.saturating_sub(layout_us));
        if s.frames == 1 || s.last_us > s.max_us {
            s.max_us = s.last_us;
            s.peak_layout_us = layout_us;
            s.peak_misses = misses;
            s.peak_drawn = painted;
            s.peak_frame = s.frames;
        }
        let i = (s.last_us.div_ceil(BUCKET_US) as usize).min(self.histogram.len() - 1);
        self.histogram[i] += 1;
    }

    fn snapshot(&self) -> Stats {
        let c = &self.cache;
        let mut s = self.stats;
        s.counts = self.engine.counts();
        s.queued = self.engine.queued();
        s.layers = self.layers.snapshot();
        s.cache_entries = c.lines.len();
        s.cache_peak_entries = c.peak_entries;
        s.cache_bytes = c.bytes;
        s.cache_peak_bytes = c.peak_bytes;
        s.cache_hits = c.hits;
        s.cache_misses = c.misses;
        s.missing_glyphs = c.missing_glyphs;
        let mut cumulative = 0;
        for (i, n) in self.histogram.iter().enumerate() {
            let before = cumulative;
            cumulative += *n;
            let us = if i + 1 == self.histogram.len() {
                s.max_us
            } else {
                (i as u64 * BUCKET_US).min(s.max_us)
            };
            if before * 2 < s.frames && cumulative * 2 >= s.frames {
                s.p50_us = us;
            }
            if cumulative * 100 >= s.frames * 95 {
                s.p95_us = us;
                break;
            }
        }
        s
    }
}

pub(super) struct Overlay(Rc<RefCell<State>>);

/// 最后一个画布在本轮弹幕之后读取，不复制缓存或扫描直方图。
pub(super) struct Monitor(Rc<RefCell<State>>, u64);

#[derive(Clone, Copy, Default)]
pub(super) struct Paint {
    pub us: u64,
    pub layout_us: u64,
    pub misses: u64,
    pub drawn: usize,
}

impl Monitor {
    pub fn measured(&self) -> Option<Paint> {
        let state = self.0.borrow();
        let stats = &state.stats;
        (stats.frames == self.1 + 1).then_some(Paint {
            us: stats.last_us,
            layout_us: stats.last_layout_us,
            misses: stats.last_misses,
            drawn: stats.painted,
        })
    }
}

impl Overlay {
    pub fn monitor(&self) -> Monitor {
        Monitor(self.0.clone(), self.0.borrow().stats.frames)
    }

    pub(super) fn new(density: usize, seed: u64) -> Self {
        Self(Rc::new(RefCell::new(State {
            engine: Engine::replay(
                if density == 0 {
                    DEFAULT_DENSITY
                } else {
                    density
                },
                seed,
            ),
            cache: Cache::default(),
            layers: layers::Layers::default(),
            stats: Stats {
                target: density,
                seed,
                ..Default::default()
            },
            histogram: vec![0; 2049],
            #[cfg(feature = "client")]
            forced: None,
        })))
    }

    /// 离线图案专用，与实际站点共用入场逻辑，不套用密度回放的循环与紧凑字体。
    pub(super) fn wide_fixture(&self, generation: u64) {
        use simple_live_danmaku::Kind;
        let mut state = self.0.borrow_mut();
        state.engine = Engine::default();
        state.engine.select(generation);
        let text: Arc<str> = format!("起点　{}　终点", "春夏秋冬山水之间".repeat(14)).into();
        let message = |id, kind, text| Message {
            images: None,
            user: None,
            id,
            generation,
            at: Duration::ZERO,
            text,
            kind,
            style: Default::default(),
            priority: 0,
        };
        let batch = [
            message(1, Kind::Top, "顶部固定".into()),
            message(2, Kind::Bottom, "底部固定".into()),
            message(3, Kind::Scroll, text.clone()),
            message(4, Kind::Bottom, text),
        ];
        let _ = state.engine.ingest(Duration::ZERO, &batch);
        println!("fixture=wide_scroll input=4");
    }

    /// 0 档启动时关闭画面。手动启用后沿用同一份互动历史和种子。
    pub(super) fn enable(&self) {
        let mut state = self.0.borrow_mut();
        #[cfg(feature = "client")]
        {
            state.forced = None;
        }
        if state.stats.target == 0 {
            state.stats.target = DEFAULT_DENSITY;
        }
    }

    /// 全局关闭只覆盖本次打开。窗口没有主动切换时，不能覆盖原有偏好。
    #[cfg(feature = "client")]
    pub(super) fn restore_enabled(&self, allowed: bool, preferred: bool) -> bool {
        self.0.borrow_mut().forced = (!allowed).then_some(preferred);
        allowed && preferred
    }

    #[cfg(feature = "client")]
    pub(super) fn saved_enabled(&self, visible: bool) -> bool {
        self.0.borrow().forced.unwrap_or(visible)
    }

    #[cfg(feature = "client")]
    pub(super) fn external(&self) {
        let mut state = self.0.borrow_mut();
        state.engine = Engine::default();
        state.stats.target = 1;
    }

    #[cfg(feature = "client")]
    pub(super) fn ingest(
        &self,
        now: Duration,
        generation: u64,
        messages: &[Message],
        screen: simple_live_danmaku::Screen,
    ) -> u64 {
        let mut state = self.0.borrow_mut();
        state.engine.select(generation);
        // 每条通过屏蔽和格式校验的消息只写入一次。列表满时，淘汰条数也要计入。
        let admitted = |engine: &Engine| engine.counts().chat_evicted + engine.chat().len() as u64;
        let before = admitted(&state.engine);
        let _ = state.engine.ingest_with_overlay(now, messages, screen);
        admitted(&state.engine) - before
    }

    pub(super) fn needs_frame(&self, at: Duration, generation: u64) -> bool {
        let state = self.0.borrow();
        // 屏蔽词或换代可在两次绘制之间删掉部分或全部固定弹幕。
        state.stats.target != 0
            && (state.stats.painted != state.engine.active().len()
                || state
                    .engine
                    .animation_due(at, generation, state.stats.applied))
    }

    pub(super) fn visible(&self) -> usize {
        self.0.borrow().stats.painted
    }
    /// 主动关闭、切换小窗与暂时遮挡分开处理。遮挡只重置可见计数。
    pub(super) fn clear_screen(&self) {
        self.0.borrow_mut().engine.clear_screen();
        self.clear_visible();
    }

    pub(super) fn clear_visible(&self) {
        let mut state = self.0.borrow_mut();
        state.stats.painted = 0;
        state.stats.active = 0;
    }
    pub(super) fn stats(&self) -> Stats {
        self.0.borrow().snapshot()
    }
    pub(super) fn chat_revision(&self) -> u64 {
        self.0.borrow().engine.chat_revision()
    }
    pub(super) fn set_chat_limit(&self, limit: usize) {
        self.0.borrow_mut().engine.set_chat_limit(limit);
    }
    #[cfg(feature = "client")]
    pub(super) fn chat_len(&self) -> usize {
        self.0.borrow().engine.chat().len()
    }
    pub(super) fn chat(&self) -> Vec<Message> {
        self.0.borrow().engine.chat().iter().cloned().collect()
    }
    pub(super) fn block(&mut self, keywords: &[String]) {
        let mut state = self.0.borrow_mut();
        state.engine.block_many(keywords);
        state.stats.keywords = keywords.len();
    }
    pub(super) fn advance_chat(&mut self, elapsed: Duration, generation: u64) {
        self.0.borrow_mut().engine.advance_chat(elapsed, generation);
    }

    pub(super) fn paint(
        &mut self,
        layout: Layout,
        elapsed: Duration,
        generation: u64,
        enabled: bool,
        prefs: Settings,
    ) -> AnyElement {
        let shared = self.0.clone();
        let prefs = prefs.normalized();
        self.clear_visible();
        {
            let mut state = self.0.borrow_mut();
            state.stats.generation = generation;
            state.stats.applied = prefs;
        }
        let overlay = canvas(
            |_, _, _| (),
            move |bounds, (), window, cx| {
                let start = Instant::now();
                let mut state = shared.borrow_mut();
                state.layers.begin(generation, prefs, enabled, window);
                if !enabled || !window.is_visible() || !state.engine.screen_due(elapsed, generation)
                {
                    return;
                }
                let fonts =
                    (prefs.opacity < 100).then(|| cx.global::<crate::GlyphSource>().0.as_ref());
                if state.stats.generation != generation || state.stats.target == 0 {
                    return;
                }
                let State {
                    engine,
                    cache,
                    layers,
                    stats,
                    ..
                } = &mut *state;
                let view = layout.danmaku_viewport();
                let misses_at_start = cache.misses;
                let batch = engine.frame(elapsed, generation, view, prefs, |m, size| {
                    f32::from(cache.get(m, size, prefs, window).layout.width)
                });
                let layout_time = start.elapsed();
                stats.active = batch.len();
                let mut painted = 0;
                window.paint_layer(|window| {
                    for item in batch {
                        if item.message.generation != generation {
                            stats.wrong_generation += 1;
                            continue;
                        }
                        if item.x >= view.width
                            || item.x + item.width <= 0.
                            || item.y + item.line_height > view.height
                        {
                            continue;
                        }
                        let line = cache.get(&item.message, item.size, prefs, window);
                        let origin = bounds.origin + point(px(item.x), px(item.y));
                        let color = item.screen_rgb(&prefs);
                        let clip = px(-item.x)..=px(view.width - item.x);
                        let baseline = line.baseline(origin, px(item.line_height));
                        let result = if let Some(fonts) = fonts {
                            layers.paint(
                                fonts,
                                layers::Request {
                                    line,
                                    baseline,
                                    clip: &clip,
                                    color,
                                    effect: prefs.effect,
                                },
                                window,
                            )
                        } else {
                            Ok(false)
                        };
                        match result.and_then(|grouped| {
                            if grouped {
                                Ok((0, 0))
                            } else {
                                line.paint(baseline, clip, color, prefs.effect, window)
                            }
                        }) {
                            Ok((edges, culled)) => {
                                line.icons.paint(&line.layout, baseline, window);
                                stats.culled_glyphs += culled;
                                stats.wide_scroll_drawn += u64::from(
                                    item.width > view.width
                                        && item.message.kind == simple_live_danmaku::Kind::Scroll,
                                );
                                stats.edge_glyphs += edges;
                                painted += 1;
                            }
                            Err(err) => {
                                if stats.paint_errors == 0 {
                                    eprintln!("弹幕绘制失败 {err}");
                                }
                                stats.paint_errors += 1;
                            }
                        }
                    }
                });
                layers.finish(window);
                let misses = cache.misses - misses_at_start;
                state.record(painted, start.elapsed(), layout_time, misses);
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        // GPUI 在 Div 上设置图元透明度，确保彩色 emoji 也能跟随透明度。
        if prefs.opacity == 100 {
            overlay.into_any_element()
        } else {
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .opacity(f32::from(prefs.opacity) / 100.)
                .child(overlay)
                .into_any_element()
        }
    }
}

#[cfg(test)]
mod tests;
