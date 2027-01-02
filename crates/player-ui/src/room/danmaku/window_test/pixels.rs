//! 读回 GPUI 弹幕场景。仅生成合成文字，不捕获桌面或视频。
use super::*;
use image::RgbaImage;
use simple_live_danmaku::{Kind, Style};
use std::{
    fs,
    io::{BufWriter, Write},
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

const AT: Duration = Duration::from_secs(1);
const BG: u32 = 0x343434;
const ROWS: [(&str, u32); 4] = [
    ("H  白色弹幕  H", 0xffffff),
    ("H  黑色弹幕  H", 0),
    ("H  彩色弹幕  H", 0x32d8ef),
    ("😀🌈🚀", 0xffffff),
];

fn fixture(rows: &[(&str, u32)]) -> Overlay {
    let overlay = Overlay::new(rows.len(), 42);
    let mut engine = Engine::default();
    engine.select(1);
    let batch: Vec<_> = rows
        .iter()
        .enumerate()
        .map(|(id, &(text, rgb))| Message {
            images: None,
            user: None,
            id: id as u64 + 1,
            generation: 1,
            at: AT,
            text: text.into(),
            kind: Kind::Top,
            style: Style {
                rgb,
                ..Default::default()
            },
            priority: 0,
        })
        .collect();
    assert_eq!(engine.ingest(AT, &batch), rows.len());
    overlay.0.borrow_mut().engine = engine;
    overlay
}

struct Frame {
    pixels: RgbaImage,
    stats: Stats,
    scale: f32,
    // id、x、y、行高。使用实际排版坐标，避免假定 DPI 和字体宽度。
    rows: Vec<(u64, f32, f32, f32)>,
}

type Frames = Rc<RefCell<Vec<anyhow::Result<Frame>>>>;

struct PixelProbe {
    overlay: Overlay,
    frames: Frames,
}

impl Render for PixelProbe {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let index = self.frames.borrow().len();
        let mut view = div().size_full().overflow_hidden().bg(rgb(BG));
        let Some(&effect) = Effect::ALL.get(index) else {
            return view;
        };
        let size = window.viewport_size();
        let scale = window.scale_factor();
        let layout = Layout::new(size.width.into(), size.height.into(), scale, 0., false);
        let settings = Settings {
            top: 96,
            scale: 180,
            effect,
            ..Settings::default()
        };
        view = view.child(self.overlay.paint(layout, AT, 1, true, settings));
        let frames = self.frames.clone();
        let state = self.overlay.0.clone();
        // render_to_image 读取上次已完成的场景，不能在 paint 内读到前一种样式。
        window.on_next_frame(move |window, cx| {
            let mut pending = frames.borrow_mut();
            if pending.len() != index {
                return;
            }
            let state = state.borrow();
            if !window.is_visible() || state.stats.painted == 0 {
                return;
            }
            let rows = state
                .engine
                .active()
                .iter()
                .map(|d| (d.message.id, d.x, d.y, d.line_height))
                .collect();
            pending.push(window.render_to_image().map(|pixels| Frame {
                pixels,
                stats: state.snapshot(),
                scale,
                rows,
            }));
            if pending.len() == Effect::ALL.len() || pending.last().is_some_and(Result::is_err) {
                cx.quit();
            }
        });
        window.request_animation_frame();
        view
    }
}

fn save(path: &Path, image: &RgbaImage) -> anyhow::Result<()> {
    let mut out = BufWriter::new(fs::File::create_new(path)?);
    let mut encoder = png::Encoder::new(&mut out, image.width(), image.height());
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(image.as_raw())?;
    writer.finish()?;
    out.flush()?;
    Ok(())
}

impl Frame {
    fn band(&self, index: usize) -> std::ops::Range<u32> {
        let &(id, _, y, h) = &self.rows[index];
        assert_eq!(id, index as u64 + 1);
        let band = (y * self.scale).round() as u32..((y + h) * self.scale).round() as u32;
        assert!(band.end <= self.pixels.height());
        band
    }

    fn pixels_in(&self, index: usize) -> impl Iterator<Item = (u32, u32, [u8; 4])> + '_ {
        self.band(index).flat_map(move |y| {
            self.pixels
                .rows()
                .nth(y as usize)
                .unwrap()
                .enumerate()
                .map(move |(x, p)| (x as u32, y, p.0))
        })
    }
}

// 对黑色正文，边缘应为亮色。用无边版测量字形实际边界，按四个方向统计越界的亮像素。
fn edges(plain: &Frame, sample: &Frame) -> [usize; 4] {
    let mut bounds = [u32::MAX, 0, u32::MAX, 0];
    for (x, y, [r, _, _, _]) in plain.pixels_in(1) {
        if r < 45 {
            bounds = [
                bounds[0].min(x),
                bounds[1].max(x),
                bounds[2].min(y),
                bounds[3].max(y),
            ];
        }
    }
    let [left, right, top, bottom] = bounds;
    assert!(left < right && top < bottom);
    let mut counts = [0; 4];
    for (x, y, [r, _, _, _]) in sample.pixels_in(1) {
        if r > 72 {
            for (n, outside) in counts
                .iter_mut()
                .zip([x < left, x > right, y < top, y > bottom])
            {
                *n += usize::from(outside);
            }
        }
    }
    counts
}

fn check(frames: &[Frame]) {
    assert_eq!(frames.len(), 4);
    let plain = &frames[Effect::None as usize];
    for (i, frame) in frames.iter().enumerate() {
        let effect = Effect::ALL[i];
        assert_eq!(frame.stats.applied.effect, effect);
        assert_eq!(
            (
                frame.stats.painted,
                frame.stats.paint_errors,
                frame.stats.missing_glyphs
            ),
            (4, 0, 0)
        );
        assert_eq!(frame.rows.len(), ROWS.len());
        assert_eq!(frame.rows, plain.rows);
        assert_eq!(frame.scale, plain.scale);
        assert_eq!(frame.pixels.dimensions(), plain.pixels.dimensions());
        assert_eq!(frame.pixels.get_pixel(8, 8).0, [52, 52, 52, 255]);
        let white = frame
            .pixels_in(0)
            .filter(|(_, _, [r, g, b, _])| *r > 240 && *g > 240 && *b > 240)
            .count();
        let black = frame
            .pixels_in(1)
            .filter(|(_, _, [r, g, b, _])| *r < 12 && *g < 12 && *b < 12)
            .count();
        let cyan = frame
            .pixels_in(2)
            .filter(|(_, _, [r, g, b, _])| *r < 85 && *g > 180 && *b > 200)
            .count();
        let emoji = frame
            .pixels_in(3)
            .filter(|(_, _, [r, g, b, _])| r.max(g).max(b) - r.min(g).min(b) > 70)
            .count();
        let sides = edges(plain, frame);
        println!(
            "effect={} body={white},{black},{cyan} emoji={emoji} left_right_top_bottom={sides:?}",
            effect.key()
        );
        assert!(white > 100 && black > 100 && cyan > 100 && emoji > 100);
        // 彩色 Emoji 不应因重复着色或偏移出现重影。
        assert!(frame.pixels_in(3).eq(plain.pixels_in(3)));
        let [l, r, t, b] = sides;
        match effect {
            Effect::Outline => assert!(l > 0 && r > 0 && t > 0 && b > 0),
            Effect::Shadow => assert!(l > 0 && r > 0 && t == 0 && b > 0),
            Effect::Projection => assert!(l == 0 && r > 0 && t == 0 && b > 0),
            Effect::None => assert_eq!(sides, [0; 4]),
        }
        for other in &frames[..i] {
            let delta = frame
                .pixels
                .pixels()
                .zip(other.pixels.pixels())
                .filter(|(a, b)| a[0].abs_diff(b[0]) > 12)
                .count();
            assert!(delta > 100, "两种效果未明显区分");
        }
    }
}

#[test]
#[ignore = "需要 GPUI Windows 可见短测窗口，独立进程读取合成场景"]
fn paused_effect_pixels() -> anyhow::Result<()> {
    assert_eq!(Settings::default().effect, Effect::Outline);
    let frames = Frames::default();
    show(PixelProbe {
        overlay: fixture(&ROWS),
        frames: frames.clone(),
    });
    let frames = frames
        .take()
        .into_iter()
        .collect::<anyhow::Result<Vec<_>>>()?;
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap()
        .join("target/ui-checks");
    fs::create_dir_all(&root)?;
    let millis = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
    let dir = root.join(format!("danmaku-pixels-{millis}-{}", std::process::id()));
    fs::create_dir(&dir)?;
    println!("captures={} output={}", frames.len(), dir.display());
    for frame in &frames {
        save(
            &dir.join(format!("{}.png", frame.stats.applied.effect.key())),
            &frame.pixels,
        )?;
    }
    check(&frames);
    Ok(())
}

struct AtlasProbe {
    overlay: Overlay,
    frames: Rc<RefCell<Vec<anyhow::Result<RgbaImage>>>>,
}

impl Render for AtlasProbe {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        const SCALE: f32 = 1.75;
        window.set_scale_factor(SCALE);
        let n = self.frames.borrow().len();
        // 居中弹幕的起点每两帧左移 1/4 物理像素，依次比较无描边和有描边的同一字形。
        let width = 320. - (n / 2) as f32 * 0.5 / SCALE;
        let layout = Layout::new(width, 180., SCALE, 0., false);
        let settings = Settings {
            effect: if n.is_multiple_of(2) {
                Effect::None
            } else {
                Effect::Outline
            },
            top: 48,
            ..Default::default()
        };
        let overlay = self.overlay.paint(layout, AT, 1, true, settings);
        let state = self.overlay.0.clone();
        let frames = self.frames.clone();
        window.on_next_frame(move |window, cx| {
            let mut frames = frames.borrow_mut();
            if frames.len() != n || !window.is_visible() || state.borrow().stats.painted == 0 {
                return;
            }
            frames.push(window.render_to_image());
            if frames.len() == 8 {
                cx.quit();
            }
        });
        window.request_animation_frame();
        let mut view = div()
            .size_full()
            .overflow_hidden()
            .bg(rgb(BG))
            .child(overlay);
        if n == 0 {
            // 先缓存正文，再用屏外大字填满首张 1024² 图集，使左右描边落到新页。
            let state = self.overlay.0.clone();
            view = view.child(
                canvas(
                    |_, _, _| (),
                    move |_, (), window, _| {
                        let state = state.borrow();
                        let Some(line) = state.cache.lines.values().next() else {
                            return;
                        };
                        let run = &line.layout.runs[0];
                        for size in 110..150 {
                            window
                                .paint_glyph(
                                    point(px(-512.), px(-512.)),
                                    run.font_id,
                                    run.glyphs[0].id,
                                    px(size as f32),
                                    rgb(0xffffff).into(),
                                )
                                .unwrap();
                        }
                    },
                )
                .absolute()
                .size_full(),
            );
        }
        view
    }
}

#[test]
#[ignore = "Windows GPUI 跨图集页字形覆盖测试，独立进程运行"]
fn scrolling_fill_stays_above_outline_across_atlas_pages() -> anyhow::Result<()> {
    let frames = Rc::default();
    show(AtlasProbe {
        overlay: fixture(&[("忘", 0xffffff)]),
        frames: Rc::clone(&frames),
    });
    let frames = frames
        .take()
        .into_iter()
        .collect::<anyhow::Result<Vec<_>>>()?;
    assert_eq!(frames.len(), 8);
    for (phase, [plain, outlined]) in frames.as_chunks::<2>().0.iter().enumerate() {
        let mut body = 0;
        let mut covered = 0;
        let mut edge = 0;
        for (plain, outlined) in plain.pixels().zip(outlined.pixels()) {
            if plain.0[..3].iter().all(|&channel| channel >= 250) {
                body += 1;
                covered += usize::from(outlined.0[..3].iter().any(|&channel| channel < 240));
            }
            edge += usize::from(plain[0] == 52 && outlined[0] < 12);
        }
        println!("phase={phase} body={body} covered={covered} edge={edge}");
        assert!(body > 50 && edge > 50);
        assert_eq!(covered, 0);
    }
    Ok(())
}
