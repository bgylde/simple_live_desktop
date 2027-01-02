//! GPUI 列表和弹幕共用一个全角占位，命中、复制和屏蔽继续使用原文偏移。
use gpui::{
    Bounds, LineLayout, Pixels, Point, RenderImage, SharedString, TextLayout, Window, canvas,
    point, prelude::*, px, size,
};
use simple_live_danmaku::InlineImage;
#[cfg(any(windows, test))]
use std::ops::Range;
use std::{cell::RefCell, collections::HashMap, sync::Arc};

const SPACE: char = '　';
thread_local! {
    // 进程内唯一资源编号，最多保留 128 张 64×64 的首帧，共 2 MiB。
    static IMAGES: RefCell<HashMap<u64, Arc<RenderImage>>> = RefCell::default();
    // 淘汰后的 RenderImage 延迟到持有 Window 的绘制回调中释放 GPU 图集槽位。
    static DROPPED: RefCell<Vec<Arc<RenderImage>>> = RefCell::default();
}

fn drain_dropped(window: &mut Window) {
    let stale = DROPPED.with_borrow_mut(std::mem::take);
    for image in stale {
        let _ = window.drop_image(image);
    }
}

fn render(image: &InlineImage) -> Option<Arc<RenderImage>> {
    if !(1..=64).contains(&image.width) || !(1..=64).contains(&image.height) {
        return None;
    }
    IMAGES.with_borrow_mut(|cache| {
        if let Some(found) = cache.get(&image.id) {
            return Some(found.clone());
        }
        let mut pixels = image.rgba.to_vec();
        if pixels.len() != (image.width * image.height * 4) as usize {
            return None;
        }
        for pixel in pixels.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        let data = image::RgbaImage::from_raw(image.width, image.height, pixels)?;
        let rendered = Arc::new(RenderImage::new([image::Frame::new(data)]));
        if cache.len() >= 128
            && let Some(id) = cache.keys().min().copied()
            && let Some(old) = cache.remove(&id)
        {
            DROPPED.with_borrow_mut(|queue| queue.push(old));
        }
        cache.insert(image.id, rendered.clone());
        Some(rendered)
    })
}

/// 访客预览沿用播放页的全角占位和同一份行布局，前缀包含昵称后的分隔空格。
#[cfg(feature = "client")]
pub fn chat_row_with_emotes(
    text: SharedString,
    prefix: usize,
    emotes: &simple_live_chat::Emotes,
    font_size: f32,
) -> (gpui::StyledText, Option<gpui::AnyElement>) {
    let (display, icons) = Icons::prepare(text, prefix, emotes.images.as_deref());
    let text = gpui::StyledText::new(display);
    let layer = icons.layer(text.layout().clone(), font_size);
    (text, layer)
}

// GPUI 在软换行处把插入点归给前一行。占位符末端则始终在图标实际所在行。
fn icon_origin(start: Point<Pixels>, end: Point<Pixels>, left: Pixels) -> Point<Pixels> {
    if end.y > start.y {
        point(left, end.y)
    } else {
        start
    }
}

struct Icon {
    #[cfg(any(windows, test))]
    source: Range<usize>,
    offset: usize,
    image: Arc<RenderImage>,
}

#[derive(Default, Clone)]
pub(crate) struct Icons(Option<Arc<[Icon]>>);
impl Icons {
    pub fn prepare(
        text: SharedString,
        prefix: usize,
        images: Option<&[InlineImage]>,
    ) -> (SharedString, Self) {
        let Some(images) = images else {
            return (text, Self::default());
        };
        let mut display = String::with_capacity(text.len());
        let mut icons = Vec::new();
        let mut cursor = 0;
        for image in images {
            let range = &image.range;
            if range.start >= range.end || range.end > text.len().saturating_sub(prefix) {
                continue;
            }
            let source = prefix + range.start..prefix + range.end;
            let Some(gap) = text.get(cursor..source.start) else {
                continue;
            };
            if !text.is_char_boundary(source.end) {
                continue;
            }
            let Some(rendered) = render(image) else {
                continue;
            };
            display.push_str(gap);
            cursor = source.end;
            icons.push(Icon {
                #[cfg(any(windows, test))]
                source,
                offset: display.len(),
                image: rendered,
            });
            display.push(SPACE);
        }
        if icons.is_empty() {
            return (text, Self::default());
        }
        display.push_str(&text[cursor..]);
        (display.into(), Self(Some(icons.into())))
    }
    fn icons(&self) -> &[Icon] {
        self.0.as_deref().unwrap_or_default()
    }
    #[cfg(windows)]
    pub fn bytes(&self) -> usize {
        std::mem::size_of_val(self.icons())
            + self
                .icons()
                .iter()
                .map(|i| i.image.as_bytes(0).map_or(0, <[u8]>::len))
                .sum::<usize>()
    }
    #[cfg(any(windows, test))]
    pub fn original(&self, index: usize) -> usize {
        for icon in self.icons().iter().rev() {
            if index > icon.offset {
                return icon.source.end + index.saturating_sub(icon.offset + SPACE.len_utf8());
            }
        }
        index
    }
    #[cfg(any(windows, test))]
    pub fn displayed(&self, index: usize) -> usize {
        for icon in self.icons().iter().rev() {
            if index >= icon.source.end {
                return icon.offset + SPACE.len_utf8() + index - icon.source.end;
            }
            if index >= icon.source.start {
                return icon.offset;
            }
        }
        index
    }
    pub fn layer(self, layout: TextLayout, font_size: f32) -> Option<gpui::AnyElement> {
        let icons = self.0?;
        Some(
            canvas(
                |_, _, _| (),
                move |_, (), window, _| {
                    drain_dropped(window);
                    for icon in icons.iter() {
                        if let Some(start) = layout.position_for_index(icon.offset)
                            && let Some(end) =
                                layout.position_for_index(icon.offset + SPACE.len_utf8())
                        {
                            let origin = icon_origin(start, end, layout.bounds().left());
                            icon.paint(
                                origin + point(px(0.), layout.line_height() / 2.),
                                px(font_size),
                                window,
                            );
                        }
                    }
                },
            )
            .absolute()
            .size_full()
            .into_any_element(),
        )
    }
    pub fn paint(&self, layout: &LineLayout, baseline: Point<Pixels>, window: &mut Window) {
        drain_dropped(window);
        for icon in self.icons() {
            let x = layout.x_for_index(icon.offset);
            let width = layout.x_for_index(icon.offset + SPACE.len_utf8()) - x;
            icon.paint(
                baseline + point(x, (layout.descent - layout.ascent) / 2.),
                width,
                window,
            );
        }
    }
}
impl Icon {
    fn paint(&self, origin: Point<Pixels>, side: Pixels, window: &mut Window) {
        let image = self.image.size(0);
        let scale = side / image.width.0.max(image.height.0) as f32;
        let width = scale * image.width.0 as f32;
        let height = scale * image.height.0 as f32;
        let bounds = Bounds::new(
            origin + point((side - width) / 2., -height / 2.),
            size(width, height),
        );
        if bounds.intersects(&window.content_mask().bounds) {
            let _ = window.paint_image(
                bounds,
                bounds,
                Default::default(),
                self.image.clone(),
                0,
                false,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn first_icon_on_each_wrapped_line_starts_at_left_edge() {
        use gpui::{FontId, GlyphId, ShapedGlyph, ShapedRun, WrapBoundary, WrappedLineLayout};
        for scale in [1., 1.5, 2.] {
            let side = px(16. * scale);
            let height = px(24. * scale);
            let glyphs = (0..5)
                .map(|n| ShapedGlyph {
                    id: GlyphId(1),
                    position: point(side * n as f32, px(0.)),
                    index: n * 3,
                    is_emoji: false,
                })
                .collect();
            let line = WrappedLineLayout {
                unwrapped_layout: Arc::new(LineLayout {
                    font_size: side,
                    width: side * 5.,
                    ascent: side,
                    descent: px(0.),
                    runs: vec![ShapedRun {
                        font_id: FontId(0),
                        glyphs,
                    }],
                    len: 15,
                }),
                wrap_boundaries: [2, 4]
                    .into_iter()
                    .map(|glyph_ix| WrapBoundary {
                        run_ix: 0,
                        glyph_ix,
                    })
                    .collect(),
                wrap_width: Some(side * 2.),
            };
            for i in 0..5 {
                let start = line.position_for_index(i * 3, height).unwrap();
                let end = line.position_for_index((i + 1) * 3, height).unwrap();
                let origin = icon_origin(start, end, px(0.));
                assert_eq!(
                    origin,
                    point(side * (i % 2) as f32, height * (i / 2) as f32)
                );
            }
        }
    }
    #[test]
    fn preview_keeps_the_nickname_and_two_spaces_before_mixed_content() {
        let image = InlineImage {
            range: 4..12,
            id: 500,
            width: 1,
            height: 1,
            rgba: [0, 255, 0, 255].into(),
        };
        let text = "昵称  🙂[比心]尾";
        let (display, icons) = Icons::prepare(text.into(), "昵称  ".len(), Some(&[image]));
        assert_eq!(&*display, "昵称  🙂　尾");
        let end = "昵称  🙂　".len();
        assert_eq!(&text[..icons.original(end)], "昵称  🙂[比心]");
    }

    #[test]
    fn adjacent_icons_map_selection_to_the_original_unicode_text() {
        let images = [4..9, 9..14, 19..20].map(|range| InlineImage {
            range,
            id: 99,
            width: 1,
            height: 1,
            rgba: [10, 20, 30, 255].into(),
        });
        let (display, icons) = Icons::prepare("甲：🙂[笑][笑]尾".into(), 6, Some(&images));
        assert_eq!(&*display, "甲：🙂　　尾");
        for index in [0, 6, 10, 15, 20, 23] {
            assert_eq!(icons.original(icons.displayed(index)), index);
        }
        assert_eq!(
            icons.icons()[0].image.as_bytes(0).unwrap(),
            [30, 20, 10, 255]
        );
        assert!(Arc::ptr_eq(
            &icons.icons()[0].image,
            &icons.icons()[1].image
        ));
    }

    #[test]
    fn evicted_images_are_queued_for_window_drop() {
        IMAGES.with_borrow_mut(HashMap::clear);
        DROPPED.with_borrow_mut(Vec::clear);
        for id in 10_000..10_130_u64 {
            let image = InlineImage {
                range: 0..1,
                id,
                width: 1,
                height: 1,
                rgba: [1, 2, 3, 255].into(),
            };
            assert!(render(&image).is_some());
        }
        assert_eq!(IMAGES.with_borrow(HashMap::len), 128);
        assert_eq!(DROPPED.with_borrow(Vec::len), 2);
        IMAGES.with_borrow_mut(HashMap::clear);
        DROPPED.with_borrow_mut(Vec::clear);
    }
}
