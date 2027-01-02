//! 半透明弹幕在正文填色完成后再调透明度。只处理文字，永远不读取视频或窗口像素。
mod coverage;

use super::{Line, border_color, edge_samples};
use anyhow::{Result, ensure};
use gpui::{PlatformTextSystem, RenderGlyphParams, RenderImage};
use simple_live_danmaku::Effect;
use std::{collections::HashMap, sync::Arc};

pub(super) const WIDTH: i32 = 512;
const MASK_LIMIT: usize = 2 * 1024 * 1024;

#[derive(Default)]
pub(super) struct Masks {
    entries: HashMap<RenderGlyphParams, Arc<Mask>>,
    pub bytes: usize,
}

struct Mask {
    left: i32,
    top: i32,
    width: i32,
    height: i32,
    emoji: bool,
    pixels: Vec<u8>,
}

impl Masks {
    fn get(
        &mut self,
        fonts: &dyn PlatformTextSystem,
        params: RenderGlyphParams,
    ) -> Result<Arc<Mask>> {
        if let Some(mask) = self.entries.get(&params) {
            return Ok(mask.clone());
        }
        let rect = fonts.glyph_raster_bounds(&params)?;
        let (width, height) = (rect.size.width.0, rect.size.height.0);
        ensure!((0..=WIDTH).contains(&width) && (0..=WIDTH).contains(&height));
        let pixels = if width * height == 0 {
            Vec::new()
        } else {
            let (size, pixels) = fonts.rasterize_glyph(&params, rect)?;
            let channels = if params.is_emoji { 4 } else { 1 };
            ensure!(size == rect.size && pixels.len() == (width * height * channels) as usize);
            pixels
        };
        let mask = Arc::new(Mask {
            left: rect.origin.x.0,
            top: rect.origin.y.0,
            width,
            height,
            emoji: params.is_emoji,
            pixels,
        });
        if self.entries.len() >= 2048 || self.bytes + mask.pixels.len() > MASK_LIMIT {
            self.entries.clear();
            self.bytes = 0;
        }
        self.bytes += mask.pixels.len();
        self.entries.insert(params, mask.clone());
        Ok(mask)
    }
}

pub(super) struct Tile {
    pub x: i32,
    pub y: i32,
    pub image: Arc<RenderImage>,
}

impl Tile {
    pub fn bytes(&self) -> usize {
        self.image.as_bytes(0).unwrap().len()
    }
}

// DirectWrite 彩色字形与 GPUI RenderImage 均使用非预乘 BGRA。
// 用未量化的权重做 source-over，仅在存入目标时舍入。
fn over(pixel: &mut [u8], color: &[u8], alpha: u8) {
    if alpha == 0 {
        return;
    }
    if alpha == 255 || pixel[3] == 0 {
        pixel[..3].copy_from_slice(&color[..3]);
        pixel[3] = alpha;
        return;
    }
    let src = u32::from(alpha) * 255;
    let dst = u32::from(pixel[3]) * (255 - u32::from(alpha));
    let sum = src + dst;
    if pixel[..3] != color[..3] {
        for i in 0..3 {
            pixel[i] =
                ((u32::from(color[i]) * src + u32::from(pixel[i]) * dst + sum / 2) / sum) as u8;
        }
    }
    pixel[3] = ((sum + 127) / 255) as u8;
}

struct Stamp {
    x: i32,
    y: i32,
    mask: Arc<Mask>,
}

struct Buffer {
    left: i32,
    top: i32,
    width: i32,
    pixels: Vec<u8>,
}

impl Buffer {
    fn stamp(&mut self, glyph: &Stamp, offset: (i32, i32), color: [u8; 4], alpha: &[u8; 256]) {
        let m = &glyph.mask;
        let x = glyph.x + offset.0 - self.left;
        let y = glyph.y + offset.1 - self.top;
        // 同一字形可延伸至相邻分片，每个物理像素只在所属分片画一次。
        let start = 0.max(-x);
        let end = m.width.min(self.width - x);
        if start >= end {
            return;
        }
        for row in 0..m.height {
            let from = (row * m.width + start) as usize;
            let dest = ((row + y) * self.width + x + start) as usize * 4;
            let count = (end - start) as usize;
            let output = self.pixels[dest..dest + count * 4]
                .as_chunks_mut::<4>()
                .0
                .iter_mut();
            if m.emoji {
                for (pixel, src) in output.zip(m.pixels[from * 4..].as_chunks::<4>().0.iter()) {
                    over(pixel, src, src[3]);
                }
            } else {
                for (pixel, &mask) in output.zip(&m.pixels[from..]) {
                    over(pixel, &color, alpha[usize::from(mask)]);
                }
            }
        }
    }
}

fn physical(dip: f32, scale: f32) -> i32 {
    (dip * scale).round() as i32
}

/// 按实际采样位置和原点的并集留边。阴影只向下，投影只向右下。
fn margins(samples: &[(f32, f32)], scale: f32) -> [i32; 4] {
    samples.iter().fold([0; 4], |[l, t, r, b], &(x, y)| {
        let (x, y) = (physical(x, scale), physical(y, scale));
        [l.max(-x), t.max(-y), r.max(x), b.max(y)]
    })
}

/// 以行基线为原点，裁掉每片透明留白。边界两侧均查找可能贡献描边的字形。
pub(super) fn compose(
    fonts: &dyn PlatformTextSystem,
    masks: &mut Masks,
    line: &Line,
    start: i32,
    scale: f32,
    color: u32,
    effect: Effect,
) -> Result<Option<Tile>> {
    let end = start + WIDTH;
    let reach = (f32::from(line.overhang) * scale).ceil() as i32;
    let (samples, opacity) = edge_samples(effect);
    let pad = margins(samples, scale);
    let (mut left, mut top, mut right, mut bottom) = (end, i32::MAX, start, i32::MIN);
    let mut stamps = Vec::new();
    for run in &line.layout.runs {
        for glyph in &run.glyphs {
            let x = physical(glyph.position.x.into(), scale);
            if x + reach < start || x - reach >= end {
                continue;
            }
            let mask = masks.get(
                fonts,
                RenderGlyphParams {
                    font_id: run.font_id,
                    glyph_id: glyph.id,
                    font_size: line.layout.font_size,
                    subpixel_variant: Default::default(),
                    scale_factor: scale,
                    is_emoji: glyph.is_emoji,
                    subpixel_rendering: false,
                    dilation: 0,
                },
            )?;
            let x = x + mask.left;
            let [l, t, r, b] = if mask.emoji { [0; 4] } else { pad };
            if x + mask.width + r <= start || x - l >= end || mask.pixels.is_empty() {
                continue;
            }
            let y = physical(glyph.position.y.into(), scale) + mask.top;
            left = left.min(x - l).max(start);
            right = right.max(x + mask.width + r).min(end);
            top = top.min(y - t);
            bottom = bottom.max(y + mask.height + b);
            stamps.push(Stamp { x, y, mask });
        }
    }
    if stamps.is_empty() {
        return Ok(None);
    }
    let (width, height) = (right - left, bottom - top);
    ensure!((1..=WIDTH).contains(&height) && (1..=WIDTH).contains(&width));
    let mut buf = Buffer {
        left,
        top,
        width,
        pixels: vec![0; (width * height * 4) as usize],
    };
    if !samples.is_empty() {
        let edge = border_color(color);
        let alpha = coverage::table(edge, opacity);
        for glyph in stamps.iter().filter(|g| !g.mask.emoji) {
            for &(x, y) in samples {
                buf.stamp(
                    glyph,
                    (physical(x, scale), physical(y, scale)),
                    edge.to_le_bytes(),
                    &alpha,
                );
            }
        }
    }
    let alpha = coverage::table(color, 1.);
    for glyph in &stamps {
        buf.stamp(glyph, (0, 0), color.to_le_bytes(), &alpha);
    }
    let data = image::RgbaImage::from_raw(width as u32, height as u32, buf.pixels).unwrap();
    let image = Arc::new(RenderImage::new([image::Frame::new(data)]));
    Ok(Some(Tile {
        x: left,
        y: top,
        image,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{FontRun, font, px};

    #[test]
    fn fractional_dpi_margins_include_only_painted_directions() {
        let at = |effect| margins(edge_samples(effect).0, 1.75);
        assert_eq!(at(Effect::Outline), [2, 2, 2, 2]);
        assert_eq!(at(Effect::Shadow), [2, 0, 2, 4]);
        assert_eq!(at(Effect::Projection), [0, 0, 2, 2]);
        assert_eq!(at(Effect::None), [0; 4]);
    }

    #[test]
    fn opaque_fill_hides_all_edge_samples_before_opacity() {
        let mut pixel = [0u8; 4];
        for _ in 0..4 {
            over(&mut pixel, &[0; 3], 255);
        }
        over(&mut pixel, &[255; 3], 255);
        assert_eq!(pixel, [255; 4]);
        for opacity in [10, 50, 100] {
            let final_alpha = (u32::from(pixel[3]) * opacity + 50) / 100;
            assert_eq!(final_alpha, (255 * opacity + 50) / 100);
        }
        over(&mut pixel, &[255, 0, 0], 128);
        assert_eq!(pixel, [255, 127, 127, 255]);
    }

    #[test]
    fn shadow_and_translucent_emoji_use_straight_bgra() {
        let mut pixel = [0; 4];
        over(&mut pixel, &[0; 3], 82);
        over(&mut pixel, &[0; 3], 82);
        assert_eq!(pixel, [0, 0, 0, 138]);
        over(&mut pixel, &[10, 20, 240], 128);
        assert_eq!(pixel, [7, 13, 156, 197]);
        over(&mut pixel, &[255; 3], 0);
        assert_eq!(pixel, [7, 13, 156, 197]);
    }

    #[test]
    #[ignore = "Windows DirectWrite 实际灰度蒙版，不创建窗口，使用 --test-threads=1"]
    fn directwrite_edges_match_gpui_grayscale_shader() {
        let platform = gpui_platform::current_platform(false);
        let fonts = platform.text_system();
        let font_id = fonts.font_id(&font("Microsoft YaHei UI")).unwrap();
        let text = "幕";
        let layout = fonts.layout_line(
            text,
            px(25.),
            &[FontRun {
                font_id,
                len: text.len(),
            }],
        );
        let line = Line {
            id: 1,
            icons: Default::default(),
            layout: Arc::new(layout),
            overhang: px(96.),
            bytes: 0,
            used: 0,
        };
        let mut masks = Masks::default();
        let mut edges = 0;
        let mut adjusted = 0;
        let mut mismatches = 0;
        for scale in [1., 1.25, 1.5, 1.75, 2.] {
            for color in [0x000000, 0xffffff, 0x169bdb] {
                let tile = compose(
                    fonts.as_ref(),
                    &mut masks,
                    &line,
                    -128,
                    scale,
                    color,
                    Effect::None,
                )
                .unwrap()
                .unwrap();
                let mask = masks
                    .entries
                    .iter()
                    .find(|(k, _)| k.scale_factor == scale)
                    .unwrap()
                    .1;
                let image = tile.image.as_bytes(0).unwrap();
                let coverage = coverage::shader_reference(color);
                assert_eq!(image.len(), mask.pixels.len() * 4);
                for (pixel, &gray) in image.as_chunks::<4>().0.iter().zip(&mask.pixels) {
                    let expected = coverage[gray as usize];
                    edges += usize::from(gray > 0 && gray < 255);
                    adjusted += usize::from(expected != gray);
                    mismatches += usize::from(pixel[3] != expected);
                    if pixel[3] != 0 {
                        assert_eq!(pixel[..3], color.to_le_bytes()[..3]);
                    }
                }
            }
        }
        println!("directwrite_edges={edges} adjusted={adjusted} mismatches={mismatches}");
        assert!(edges > 0);
        assert_eq!(mismatches, 0);
    }

    #[test]
    #[ignore = "需要 Windows DirectWrite 和 GPUI 平台初始化，使用 --test-threads=1"]
    fn directwrite_tiles_are_independent_of_split_position() {
        use std::hash::{DefaultHasher, Hasher};
        // Windows headless 平台用的是空字体系统。只初始化真实平台，不创建窗口。
        let platform = gpui_platform::current_platform(false);
        let fonts = platform.text_system();
        let mut masks = Masks::default();
        let mut comparisons = 0;
        let mut emoji = 0;
        let mut max_width = 0;
        let mut tile_bytes = 0;
        let mut checksum = DefaultHasher::new();
        for bold in [false, true] {
            let text = "组合 e\u{301} 弹幕🙂 弹幕测试 ABC白色投影边界".repeat(3);
            let family = font("Microsoft YaHei UI");
            let font_id = fonts
                .font_id(&if bold { family.bold() } else { family })
                .unwrap();
            let layout = fonts.layout_line(
                &text,
                px(25.),
                &[FontRun {
                    font_id,
                    len: text.len(),
                }],
            );
            emoji += layout
                .runs
                .iter()
                .flat_map(|r| &r.glyphs)
                .filter(|g| g.is_emoji)
                .count();
            let line = Line {
                id: 1,
                icons: Default::default(),
                layout: Arc::new(layout),
                overhang: px(96.),
                bytes: 0,
                used: 0,
            };
            for scale in [1., 1.5, 1.75, 2.] {
                let width = (f32::from(line.layout.width) * scale).ceil() as i32 + 256;
                max_width = max_width.max(width);
                let mut sizes = Vec::new();
                for effect in Effect::ALL {
                    let mut render = |offset| {
                        let mut pixels = vec![0u8; (width * 256 * 4) as usize];
                        for start in (-128 - offset..width - 128).step_by(WIDTH as usize) {
                            let Some(tile) = compose(
                                fonts.as_ref(),
                                &mut masks,
                                &line,
                                start,
                                scale,
                                0x11dcee,
                                effect,
                            )
                            .unwrap() else {
                                continue;
                            };
                            if offset == 0 {
                                tile_bytes += tile.bytes();
                            }
                            let w = tile.image.size(0).width.0 as usize;
                            assert!(w <= WIDTH as usize);
                            for (dy, row) in tile
                                .image
                                .as_bytes(0)
                                .unwrap()
                                .chunks_exact(w * 4)
                                .enumerate()
                            {
                                let to = ((tile.y + 128 + dy as i32) * width + tile.x + 128)
                                    as usize
                                    * 4;
                                pixels[to..to + row.len()].copy_from_slice(row);
                            }
                        }
                        pixels
                    };
                    let a = render(0);
                    let b = render(173);
                    assert!(a == b, "接缝 {effect:?} {scale} {bold}");
                    checksum.write(&a);
                    assert!(a.as_chunks::<4>().0.contains(&[0xee, 0xdc, 0x11, 255]));
                    sizes.push(a.as_chunks::<4>().0.iter().filter(|p| p[3] > 0).count());
                    comparisons += 1;
                }
                assert!(sizes[..3].iter().all(|&pixels| pixels > sizes[3]));
            }
        }
        assert!(emoji > 0);
        assert!(masks.bytes <= MASK_LIMIT);
        println!(
            "tile_checks={comparisons} max_width_px={max_width} emoji_glyphs={emoji} masks_bytes={} tile_bytes_total={tile_bytes} pixel_hash={:016x}",
            masks.bytes,
            checksum.finish()
        );
    }
}
