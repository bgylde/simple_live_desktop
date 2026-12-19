//! 正常不透明弹幕沿用 GPUI 字形图集。半透明时只为可见的行分片生成彩色图。
use super::{
    Line,
    raster::{self, Masks, Tile, WIDTH},
};
use gpui::{Bounds, Pixels, PlatformTextSystem, Point, RenderImage, Window, point, px, size};
use simple_live_danmaku::{Effect, Settings};
use std::{
    collections::HashMap,
    ops::RangeInclusive,
    sync::Arc,
    time::{Duration, Instant},
};

const MAX_TILES: usize = 512;
const MAX_PIXELS_BYTES: usize = 12 * 1024 * 1024;
// 每片开始前检查累计时间。滚动和透明度滑块不改变已有的物理像素。
const BUILD_BUDGET: Duration = Duration::from_millis(2);

#[derive(Default, Debug, Clone, Copy)]
pub(in crate::room) struct Counts {
    pub lines: u64,
    pub hits: u64,
    pub misses: u64,
    pub fallback: u64,
    pub errors: u64,
    pub bytes: usize,
    pub peak: usize,
    pub mask_bytes: usize,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Key {
    line: u64,
    color: u32,
    start: i32,
}

struct Entry {
    tile: Option<Tile>,
    frame: u64,
    submitted: bool,
}

#[derive(Default)]
struct Redraw {
    progress: bool,
    waiting: bool,
    upload_failed: bool,
    consecutive: usize,
}

impl Redraw {
    // 暂停时没有下一次媒体时钟回调。只为确实能推进的工作或切换回退路径补帧。
    fn take(&mut self) -> bool {
        let required = self.upload_failed || (self.progress && self.waiting);
        self.progress = false;
        self.waiting = false;
        self.upload_failed = false;
        if !required {
            self.consecutive = 0;
            return false;
        }
        if self.consecutive >= 4 {
            return false;
        }
        self.consecutive += 1;
        true
    }
}

#[derive(Default)]
pub(super) struct Layers {
    entries: HashMap<Key, Entry>,
    rejected: HashMap<Key, u64>,
    redraw: Redraw,
    masks: Masks,
    // Key 已包含每条消息的实际颜色。切换彩色不应清空仍在滚动的分片。
    style: Option<(u64, f32, Effect, bool, u16)>,
    frame: u64,
    spent: Duration,
    counts: Counts,
}

pub(super) struct Request<'a> {
    pub line: &'a Line,
    pub baseline: Point<Pixels>,
    pub clip: &'a RangeInclusive<Pixels>,
    pub color: u32,
    pub effect: Effect,
}

impl Layers {
    pub fn snapshot(&self) -> Counts {
        Counts {
            mask_bytes: self.masks.bytes,
            ..self.counts
        }
    }

    pub fn begin(&mut self, generation: u64, prefs: Settings, enabled: bool, window: &mut Window) {
        let style = (enabled && prefs.opacity < 100).then_some((
            generation,
            window.scale_factor(),
            prefs.effect,
            prefs.bold,
            prefs.scale,
        ));
        if self.style != style {
            for entry in self.entries.drain().map(|(_, e)| e) {
                if let Some(tile) = entry.tile {
                    let _ = window.drop_image(tile.image);
                }
            }
            self.counts.bytes = 0;
            self.rejected.clear();
            self.redraw = Redraw::default();
            if self.style.map(|s| s.1) != style.map(|s| s.1) || style.is_none() {
                self.masks = Masks::default();
            }
            self.style = style;
        }
        self.frame += 1;
        self.rejected.retain(|_, until| *until > self.frame);
        self.spent = Duration::ZERO;
    }

    pub fn finish(&mut self, window: &Window) {
        if self.redraw.take() {
            window.request_animation_frame();
        }
    }

    fn reject(&mut self, key: Key) {
        // 仅抑制同一分片的反复失败，仍可为后面的短消息分配。
        if self.rejected.len() < MAX_TILES {
            self.rejected.insert(key, self.frame + 8);
        }
    }

    fn discard_unsubmitted(&mut self, keys: impl Iterator<Item = Key>) {
        for key in keys {
            if self.entries.get(&key).is_some_and(|e| !e.submitted)
                && let Some(tile) = self.entries.remove(&key).unwrap().tile
            {
                // 从未上传的片只需要释放应用的 Arc。
                self.counts.bytes -= tile.bytes();
            }
        }
    }

    fn reserve(&mut self, bytes: usize, drop_image: &mut impl FnMut(Arc<RenderImage>)) -> bool {
        while self.entries.len() >= MAX_TILES || self.counts.bytes + bytes > MAX_PIXELS_BYTES {
            // 不驱逐本帧或上帧仍在显示的分片，避免密集弹幕每帧反复上传。
            let Some(key) = self
                .entries
                .iter()
                .filter(|(_, e)| e.frame + 1 < self.frame)
                .min_by_key(|(_, e)| e.frame)
                .map(|(key, _)| *key)
            else {
                return false;
            };
            if let Some(tile) = self.entries.remove(&key).unwrap().tile {
                self.counts.bytes -= tile.bytes();
                drop_image(tile.image);
            }
        }
        true
    }

    fn prepare(
        &mut self,
        fonts: &dyn PlatformTextSystem,
        key: Key,
        req: &Request<'_>,
        scale: f32,
        drop_image: &mut impl FnMut(Arc<RenderImage>),
    ) -> bool {
        if let Some(entry) = self.entries.get_mut(&key) {
            self.counts.hits += 1;
            entry.frame = self.frame;
            return true;
        }
        if self.spent >= BUILD_BUDGET {
            self.redraw.waiting = true;
            return false;
        }
        let start = Instant::now();
        self.counts.misses += 1;
        let result = raster::compose(
            fonts,
            &mut self.masks,
            req.line,
            key.start,
            scale,
            key.color,
            req.effect,
        );
        self.spent += start.elapsed();
        let Ok(tile) = result else {
            self.counts.errors += 1;
            self.reject(key);
            return false;
        };
        let bytes = tile.as_ref().map_or(0, Tile::bytes);
        if !self.reserve(bytes, drop_image) {
            self.reject(key);
            return false;
        }
        self.redraw.progress = true;
        self.counts.bytes += bytes;
        self.counts.peak = self.counts.peak.max(self.counts.bytes);
        self.entries.insert(
            key,
            Entry {
                tile,
                frame: self.frame,
                submitted: false,
            },
        );
        true
    }

    pub fn paint(
        &mut self,
        fonts: &dyn PlatformTextSystem,
        req: Request<'_>,
        window: &mut Window,
    ) -> gpui::Result<bool> {
        let scale = window.scale_factor();
        let x = (f32::from(req.baseline.x) * scale).round();
        let y = (f32::from(req.baseline.y) * scale).round();
        let pad = (f32::from(req.line.overhang) * scale).ceil() as i32;
        let first = -pad;
        let end = (f32::from(req.line.layout.width) * scale).ceil() as i32 + pad;
        let left = (f32::from(*req.clip.start()) * scale).floor() as i32 - 1;
        let right = (f32::from(*req.clip.end()) * scale).ceil() as i32 + 1;
        let start = first + (left - first).max(0) / WIDTH * WIDTH;
        let keys = (start..end.min(right))
            .step_by(WIDTH as usize)
            .map(|start| Key {
                line: req.line.id,
                color: req.color,
                start,
            });
        // 先准备整行的可见部分，再一次提交。预算不足时整行走原路径，避免重绘半行。
        if !self.rejected.is_empty() && keys.clone().any(|key| self.rejected.contains_key(&key)) {
            self.counts.fallback += 1;
            return Ok(false);
        }
        for key in keys.clone() {
            if !self.prepare(fonts, key, &req, scale, &mut |image| {
                let _ = window.drop_image(image);
            }) {
                if self.rejected.contains_key(&key) {
                    self.discard_unsubmitted(keys);
                }
                self.counts.fallback += 1;
                return Ok(false);
            }
        }
        for key in keys {
            let entry = self.entries.get_mut(&key).unwrap();
            if let Some(tile) = &entry.tile {
                let dim = tile.image.size(0);
                let bounds = Bounds::new(
                    point(
                        px((x + tile.x as f32) / scale),
                        px((y + tile.y as f32) / scale),
                    ),
                    size(
                        px(dim.width.0 as f32 / scale),
                        px(dim.height.0 as f32 / scale),
                    ),
                );
                if let Err(e) = window.paint_image(
                    bounds,
                    bounds,
                    Default::default(),
                    tile.image.clone(),
                    0,
                    false,
                ) {
                    // 前片已经进入场景，当前帧不能整行重画。下帧整行走直接字形路径。
                    self.counts.errors += 1;
                    self.reject(key);
                    self.redraw.upload_failed = true;
                    return Err(e);
                }
            }
            entry.submitted = true;
        }
        self.counts.lines += 1;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protects_visible_tiles_and_releases_oldest_bytes() {
        let mut layers = Layers {
            frame: 7,
            ..Default::default()
        };
        let key = |line| Key {
            line,
            color: 0,
            start: 0,
        };
        for (line, frame) in [(1, 5), (2, 6), (3, 7)] {
            let image = Arc::new(RenderImage::new([image::Frame::new(
                image::RgbaImage::new(2, 2),
            )]));
            layers.entries.insert(
                key(line),
                Entry {
                    tile: Some(Tile { x: 0, y: 0, image }),
                    frame,
                    submitted: true,
                },
            );
            layers.counts.bytes += 16;
        }
        let mut dropped = Vec::new();
        assert!(layers.reserve(MAX_PIXELS_BYTES - 32, &mut |i| dropped.push(i)));
        assert_eq!(dropped.len(), 1);
        assert_eq!(layers.counts.bytes, 32);
        assert!(!layers.entries.contains_key(&key(1)));
        assert!(!layers.reserve(MAX_PIXELS_BYTES, &mut |_| panic!()));
        layers.frame += 2;
        assert!(layers.reserve(MAX_PIXELS_BYTES, &mut |i| dropped.push(i)));
        assert!(layers.entries.is_empty());
        assert_eq!(dropped.len(), 3);
        assert_eq!(layers.counts.bytes, 0);
    }

    #[test]
    fn redraw_stops_after_progress_stalls_or_four_consecutive_requests() {
        let mut refresh = Redraw {
            waiting: true,
            ..Default::default()
        };
        assert!(!refresh.take());
        for expected in [true, true, true, true, false, false] {
            refresh.progress = true;
            refresh.waiting = true;
            assert_eq!(refresh.take(), expected);
        }
        assert!(!refresh.take());
        refresh.upload_failed = true;
        assert!(refresh.take());
        assert!(!refresh.take());
    }

    #[test]
    fn rejected_tail_discards_unseen_prefix_and_keeps_shared_tiles() {
        let mut layers = Layers {
            frame: 2,
            ..Default::default()
        };
        let keys = (0..3).map(|start| Key {
            line: 1,
            color: 0,
            start,
        });
        for key in keys.clone().take(2) {
            let image = Arc::new(RenderImage::new([image::Frame::new(
                image::RgbaImage::new(2, 2),
            )]));
            layers.entries.insert(
                key,
                Entry {
                    tile: Some(Tile { x: 0, y: 0, image }),
                    frame: 2,
                    submitted: key.start == 0,
                },
            );
            layers.counts.bytes += 16;
        }
        assert!(!layers.reserve(MAX_PIXELS_BYTES - 16, &mut |_| panic!()));
        let tail = keys.clone().next_back().unwrap();
        layers.reject(tail);
        layers.discard_unsubmitted(keys.clone());
        assert_eq!(layers.counts.bytes, 16);
        assert_eq!(layers.entries.len(), 1);
        assert!(layers.entries.contains_key(&keys.clone().next().unwrap()));
        assert!(layers.reserve(MAX_PIXELS_BYTES - 16, &mut |_| panic!()));
        assert_eq!(layers.rejected.get(&tail), Some(&10));
    }

    #[test]
    fn blank_tiles_also_count_toward_the_limit() {
        let mut layers = Layers {
            frame: 8,
            ..Default::default()
        };
        for start in 0..MAX_TILES as i32 {
            layers.entries.insert(
                Key {
                    line: 1,
                    color: 0,
                    start,
                },
                Entry {
                    tile: None,
                    frame: 8,
                    submitted: false,
                },
            );
        }
        assert!(!layers.reserve(0, &mut |_| panic!()));
        layers.frame = 10;
        assert!(layers.reserve(0, &mut |_| panic!()));
        assert_eq!(layers.entries.len(), MAX_TILES - 1);
    }
}
