//! 只验证 GPUI 弹幕图元提交，不依赖视频交换链，也不声称画面已出现在屏幕上。
use super::*;
use gpui::{Bounds, Context, WindowBounds, WindowOptions, size};

#[cfg(feature = "ui-checks")]
mod pixels;

#[derive(Default)]
struct Report {
    frames: Vec<(u16, Stats)>,
    scale: f32,
}

struct Probe {
    overlay: Overlay,
    report: Rc<RefCell<Report>>,
}

const FRAMES: usize = 32;
const DENSITY: usize = 200;

#[test]
#[ignore = "需要 120 Hz 或更高刷新率的 Windows 桌面和 D3D11，保持窗口可见，单进程独立运行"]
fn high_refresh_danmaku_outpaces_the_60hz_pattern() -> anyhow::Result<()> {
    use std::time::{SystemTime, UNIX_EPOCH};

    // 经过真实 Room 调度，不能用 Probe 主动请求每一帧，否则会绕过播放器的限速逻辑。
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(format!("../../target/danmaku-refresh-{stamp}.jsonl"));
    crate::room::run(crate::cli::Options {
        seconds: Some(5),
        metrics: Some(path.clone()),
        no_activate: true,
        danmaku: Some(8),
        ..Default::default()
    })?;
    let data = std::fs::read_to_string(&path)?;
    std::fs::remove_file(path)?;
    let mut rows = data.lines();
    let first: serde_json::Value = serde_json::from_str(rows.next().unwrap())?;
    let summary: serde_json::Value = serde_json::from_str(rows.next_back().unwrap())?;
    assert_eq!(summary["kind"], "summary");
    assert_eq!(summary["danmaku_paint_errors"], 0);
    // 跳过首秒的窗口初始化和字形预热，容许少量桌面调度抖动。
    let delta = |key: &str| summary[key].as_f64().unwrap() - first[key].as_f64().unwrap();
    let fps = |key| delta(key) * 1000. / delta("elapsed_ms");
    let danmaku = fps("danmaku_frames");
    let pattern = fps("pattern_submits");
    println!("danmaku_fps={danmaku:.2} pattern_fps={pattern:.2}");
    assert!(danmaku >= 114.);
    assert!((55.0..=61.0).contains(&pattern));
    Ok(())
}

impl Render for Probe {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let n = self.report.borrow().frames.len();
        let settings = Settings {
            opacity: match n {
                0 | 31.. => 100,
                1..=8 => 10,
                _ => 50,
            },
            effect: match n {
                16..=20 => Effect::Shadow,
                21..=25 => Effect::Projection,
                26..=30 => Effect::None,
                _ => Effect::Outline,
            },
            ..Default::default()
        };
        let scale = window.scale_factor();
        let layout = Layout::new(1024., 576., scale, 0., false);
        let overlay = self.overlay.paint(
            layout,
            Duration::from_millis(n as u64 * 16),
            1,
            true,
            settings,
        );
        let shared = self.overlay.0.clone();
        let report = self.report.clone();
        window.request_animation_frame();
        div()
            .size_full()
            .overflow_hidden()
            .bg(rgb(0x353535))
            .child(overlay)
            .child(
                canvas(
                    |_, _, _| (),
                    move |_, (), window, _| {
                        let mut report = report.borrow_mut();
                        report.scale = scale;
                        if report.frames.len() < FRAMES {
                            report
                                .frames
                                .push((settings.opacity, shared.borrow().snapshot()));
                            if report.frames.len() == FRAMES {
                                window.on_next_frame(|_, cx| cx.quit());
                            }
                        }
                    },
                )
                .absolute()
                .size_full(),
            )
    }
}

fn show<T: Render + 'static>(view: T) {
    crate::run_application(move |cx| {
        let bounds = Bounds::centered(None, size(px(1024.), px(576.)), cx);
        let opening = cx.open_window(
            WindowOptions {
                focus: false,
                inactive_frame_interval: None,
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            move |_, cx| cx.new(|_| view),
        );
        cx.spawn(async move |cx| {
            if opening.await.is_err() {
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
        cx.spawn(async move |cx| {
            cx.background_executor()
                .timer(Duration::from_secs(10))
                .await;
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
}

#[test]
#[ignore = "创建不抢焦点的 GPUI 短测窗口，单进程独立运行"]
fn translucent_gpui_window() {
    let result = Rc::new(RefCell::new(Report::default()));
    let output = result.clone();
    show(Probe {
        overlay: Overlay::new(DENSITY, 42),
        report: output,
    });
    let report = result.borrow();
    let frames = &report.frames;
    println!("window_frames={} scale={}", frames.len(), report.scale);
    let mut previous = Stats::default();
    for (index, &(opacity, s)) in frames.iter().enumerate() {
        let d = s.layers;
        println!(
            "n={index} opacity={opacity} style={} drawn={} groups={} fallback={} misses={} hits={} cpu_us={} bytes={} masks={}",
            s.applied.effect.key(),
            s.painted,
            d.lines - previous.layers.lines,
            d.fallback - previous.layers.fallback,
            d.misses - previous.layers.misses,
            d.hits - previous.layers.hits,
            s.last_us,
            d.bytes,
            d.mask_bytes
        );
        previous = s;
    }
    assert_eq!(frames.len(), FRAMES);
    let last = frames.last().unwrap().1;
    assert_eq!(last.frames, FRAMES as u64);
    assert_eq!((last.layers.errors, last.paint_errors), (0, 0));
    assert!(last.layers.peak > 0 && last.layers.peak <= 12 * 1024 * 1024);
    for &(opacity, stats) in frames {
        assert_eq!(stats.painted, DENSITY);
        if opacity == 100 {
            assert_eq!((stats.layers.bytes, stats.layers.mask_bytes), (0, 0));
        }
    }
    for n in [8, 9, 15, 20, 25, 30] {
        let prev = frames[n - 1].1.layers;
        let d = frames[n].1.layers;
        assert_eq!(d.lines - prev.lines, DENSITY as u64);
        assert_eq!(d.fallback, prev.fallback);
        assert!(d.hits > prev.hits);
    }
    // 10% 到 50% 无需重新制作相同的文字。
    assert_eq!(frames[8].1.layers.misses, frames[9].1.layers.misses);
}

#[cfg(feature = "client")]
mod idle {
    use super::*;

    type Samples = Rc<RefCell<Vec<(bool, u64, usize, u64)>>>;

    struct External {
        overlay: Overlay,
        samples: Samples,
    }

    impl Render for External {
        fn render(&mut self, w: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let n = self.samples.borrow().len();
            let at = Duration::from_secs(if n < 4 { n as u64 } else { n as u64 + 11 });
            if matches!(n, 0 | 2 | 6 | 8) {
                let m = Message {
                    images: None,
                    user: None,
                    id: n as u64,
                    generation: 1,
                    at,
                    text: if n == 6 { "临时屏蔽" } else { "滚动" }.into(),
                    kind: simple_live_danmaku::Kind::Scroll,
                    style: Default::default(),
                    priority: 0,
                };
                // 第 0 条仅写互动区。其余三条测试正常入场、移除和恢复。
                self.overlay
                    .ingest(at, 1, &[m], simple_live_danmaku::Screen::new(n != 0, true));
            } else if n == 7 {
                self.overlay.block(&["临时屏蔽".into()]);
            }
            let due = self.overlay.needs_frame(at, 1);
            let layer = self.overlay.paint(
                Layout::new(1024., 576., w.scale_factor(), 0., false),
                at,
                1,
                true,
                Settings::default(),
            );
            let report = self.samples.clone();
            let state = self.overlay.0.clone();
            // 测试父窗口强制失效，验证没有弹幕时即使父窗口更新也跳过引擎绘制。
            w.request_animation_frame();
            div()
                .size_full()
                .overflow_hidden()
                .bg(rgb(0x353535))
                .child(layer)
                .child(
                    canvas(
                        |_, _, _| (),
                        move |_, (), window, _| {
                            let mut rows = report.borrow_mut();
                            if rows.len() < 9 {
                                let s = state.borrow().snapshot();
                                rows.push((due, s.frames, s.painted, s.paint_errors));
                                if rows.len() == 9 {
                                    window.on_next_frame(|_, cx| cx.quit());
                                }
                            }
                        },
                    )
                    .absolute()
                    .size_full(),
                )
        }
    }

    #[test]
    #[ignore = "Windows GPUI 实际窗口，单进程单独执行"]
    fn external_idle_window() {
        let samples = Samples::default();
        let overlay = Overlay::new(0, 42);
        overlay.external();
        show(External {
            overlay,
            samples: samples.clone(),
        });
        let actual = samples.borrow();
        println!("idle_overlay={actual:?}");
        assert_eq!(
            actual.as_slice(),
            [
                (false, 0, 0, 0),
                (false, 0, 0, 0),
                (true, 1, 1, 0),
                (true, 2, 1, 0),
                (true, 3, 0, 0),
                (false, 3, 0, 0),
                (true, 4, 1, 0),
                (true, 4, 0, 0),
                (true, 5, 1, 0)
            ]
        );
    }
}
