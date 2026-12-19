//! 只读取当前会话的轨道和计数，不重复打开媒体，也不展示文件路径或直播地址。
use super::{CONTROL_HEIGHT, Player, Source, VideoMode, session::OUTPUT};
use gpui::{
    Context, Div, FontWeight, MouseButton, SharedString, Window, div, prelude::*, px, rgb, rgba,
};
use player_core::DecoderMode;
use player_ffmpeg::live;
use simple_live_fluent::{Icon, button, caption};
use std::{
    sync::atomic::Ordering,
    time::{Duration, Instant},
};

#[derive(Clone, Copy)]
struct Sample {
    decoded: u64,
    submitted: u64,
    received: Option<u64>,
}

#[derive(Clone, Copy)]
struct Rates {
    decoded: f64,
    submitted: f64,
    incoming_bps: Option<f64>,
}

/// 暂停、长时间关闭面板和切换播放源后重新采样。首个区间内不能把未知速率显示为零。
#[derive(Default)]
pub(super) struct Meter {
    previous: Option<(Instant, Sample)>,
    rates: Option<Rates>,
}

impl Meter {
    fn update(
        &mut self,
        now: Instant,
        running: bool,
        read: impl FnOnce() -> Sample,
    ) -> Option<Rates> {
        if !running {
            *self = Self::default();
            return None;
        }
        if let Some((time, _)) = self.previous
            && now.duration_since(time) < Duration::from_secs(1)
        {
            return self.rates;
        }
        let sample = read();
        self.rates = self
            .previous
            .replace((now, sample))
            .and_then(|(time, old)| {
                let seconds = now.duration_since(time).as_secs_f64();
                if seconds > 3. {
                    return None;
                }
                Some(Rates {
                    decoded: sample.decoded.checked_sub(old.decoded)? as f64 / seconds,
                    submitted: sample.submitted.checked_sub(old.submitted)? as f64 / seconds,
                    incoming_bps: sample
                        .received
                        .zip(old.received)
                        .and_then(|(n, prev)| n.checked_sub(prev))
                        .map(|bytes| bytes as f64 * 8. / seconds),
                })
            });
        self.rates
    }
}

fn codec(name: &str) -> &str {
    match name {
        "h264" => "H.264",
        "hevc" => "HEVC",
        "aac" => "AAC",
        _ => name,
    }
}

fn bitrate(bits: f64) -> String {
    if bits >= 1_000_000. {
        format!("{:.2} Mb/s", bits / 1_000_000.)
    } else {
        format!("{:.1} kb/s", bits / 1_000.)
    }
}

fn row(label: &'static str, value: impl Into<SharedString>) -> Div {
    let value = value.into();
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .child(div().flex_none().text_color(rgb(0xb6c1d2)).child(label))
        .child(div().min_w_0().truncate().child(value))
}

struct Layout {
    compact: bool,
    margin: f32,
    width: f32,
    height: f32,
}

impl Layout {
    fn new(mode: VideoMode, width: f32, height: f32) -> Self {
        let title = if mode.shows_toolbar() {
            caption::HEIGHT
        } else {
            0.
        };
        let available = height - title - CONTROL_HEIGHT;
        let compact = mode == VideoMode::Mini || available < 310.;
        let margin = if compact { 4. } else { 10. };
        Self {
            compact,
            margin,
            width: (width - 2. * margin).clamp(0., if compact { 268. } else { 298. }),
            height: (available - 2. * margin).max(40.),
        }
    }
}

impl Player {
    fn audio_output(&self) -> String {
        if self.playback.options.no_audio {
            return "已关闭".into();
        }
        if self.silent {
            return "无音频或输出不可用".into();
        }
        if self.playback.state.samples.load(Ordering::Relaxed) == 0 {
            return if self.ended {
                "无音频输出"
            } else {
                "等待音频"
            }
            .into();
        }
        let muted = if self.muted || self.volume == 0 {
            " · 静音"
        } else {
            ""
        };
        format!("{} Hz · {} 声道{muted}", OUTPUT.rate, OUTPUT.channels)
    }

    fn info_rows(&self) -> (&'static str, Vec<Div>) {
        let state = &self.playback.state;
        let live = matches!(self.playback.source, Source::Live(_));
        let paused = state.paused.load(Ordering::Acquire);
        let status = if self.ended {
            "已停止"
        } else if paused {
            "已暂停"
        } else if live {
            "直播"
        } else {
            "本地"
        };
        let (video, skipped) = {
            let pending = state.playback.lock().unwrap();
            (pending.video, pending.skipped)
        };
        let metrics = state.metrics.get();
        let tracks = metrics.and_then(live::Metrics::tracks);
        // 队列快照只在采样时取，且此时已释放画面锁。提交量取 GPUI 实际拿走的帧数。
        let running = !self.ended && !paused;
        let rate = state
            .meter
            .lock()
            .unwrap()
            .update(Instant::now(), running, || Sample {
                decoded: state.decoded.load(Ordering::Relaxed),
                submitted: self.submitted,
                received: metrics.map(|m| m.snapshot().received_bytes),
            });
        let waiting = if running { "采样中…" } else { status };
        let mut rows = Vec::with_capacity(10);
        if let Some(v) = video {
            rows.push(row(
                "视频",
                format!("{} · {} × {}", codec(v.codec), v.width, v.height),
            ));
            let decoder = if let Some(backend) = v.hardware {
                super::hardware_label(backend)
            } else if self.fallback || self.playback.options.decoder == DecoderMode::Auto {
                "软件解码 · 自动回退"
            } else {
                "软件解码"
            };
            rows.push(row("解码器", decoder));
            #[cfg(target_os = "linux")]
            if let Some(gpu) = &self.gpu {
                let kind = if gpu.is_software_emulated {
                    "软件"
                } else {
                    "GPU"
                };
                rows.push(row("渲染", format!("{kind} · {}", gpu.device_name)));
            }
            // 直播探测额外过滤了过高的时间基频率，不能用未过滤的值替代。
            let fps = if live {
                tracks.and_then(|t| t.fps)
            } else {
                v.source_fps
            };
            if let Some(fps) = fps {
                rows.push(row("源帧率", format!("{fps:.2} fps")));
            } else if v.duration_us > 0 {
                // 可变帧率文件的单帧时长不代表整条轨道的平均帧率。
                rows.push(row(
                    "当前帧时长",
                    format!("{:.2} ms", v.duration_us as f64 / 1000.),
                ));
            }
        } else {
            rows.push(row(
                "视频",
                if self.ended {
                    "无画面"
                } else {
                    "等待首帧"
                },
            ));
        }
        rows.push(row(
            "解码 / 提交",
            rate.map_or_else(
                || waiting.to_owned(),
                |r| format!("{:.1} / {:.1} fps", r.decoded, r.submitted),
            ),
        ));
        rows.push(row("跳过画面", format!("{skipped} 帧")));
        if let Some(t) = tracks {
            if let Some(bits) = t.video_bps {
                rows.push(row("视频码率", bitrate(bits as f64)));
            }
            if let Some(name) = t.audio_codec {
                let mut audio = codec(name).to_owned();
                if let Some(hz) = t.sample_rate {
                    audio.push_str(&format!(" · {hz} Hz"));
                }
                if let Some(n) = t.channels {
                    audio.push_str(&format!(" · {n} 声道"));
                }
                rows.push(row("源音频", audio));
                if let Some(bits) = t.audio_bps {
                    rows.push(row("音频码率", bitrate(bits as f64)));
                }
            }
        }
        rows.push(row("音频输出", self.audio_output()));
        if live {
            rows.push(row(
                "实时接收",
                rate.and_then(|r| r.incoming_bps)
                    .map_or_else(|| waiting.to_owned(), bitrate),
            ));
        }
        (status, rows)
    }

    pub(super) fn info_panel(&self, w: &Window, cx: &Context<Self>) -> Div {
        let size = w.viewport_size();
        let layout = Layout::new(self.mode, size.width.into(), size.height.into());
        let compact = layout.compact;
        let (status, rows) = self.info_rows();
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .h(px(if compact { 28. } else { 39. }))
            .pl(px(if compact { 8. } else { 13. }))
            .pr(px(if compact { 3. } else { 6. }))
            .gap(px(8.))
            .border_b_1()
            .border_color(rgba(0xffffff24))
            .child(
                div()
                    .text_size(px(if compact { 12. } else { 14. }))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("播放信息"),
            )
            .child(div().text_color(rgb(0xaaccff)).child(status))
            .child(div().flex_1())
            .child(
                button(
                    "close-info",
                    "关闭播放信息",
                    rgba(0xffffff20),
                    rgba(0xffffff36),
                )
                .size(px(if compact { 24. } else { 28. }))
                .px_0()
                .child(Icon::Close.glyph(14.))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.action("info", window, cx);
                    cx.stop_propagation();
                })),
            );
        div()
            .absolute()
            .top(px(layout.margin))
            .left(px(layout.margin))
            .w(px(layout.width))
            .max_h(px(layout.height))
            .flex()
            .flex_col()
            .overflow_hidden()
            .occlude()
            .bg(rgba(0x101621f2))
            .rounded(px(10.))
            .border_1()
            .border_color(rgba(0xffffff30))
            .text_color(rgb(0xffffff))
            .text_size(px(if compact { 11. } else { 12. }))
            .line_height(px(if compact { 15. } else { 18. }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .child(header)
            .child(
                div()
                    .id("playback-info-rows")
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .px(px(if compact { 8. } else { 13. }))
                    .py(px(if compact { 4. } else { 10. }))
                    .gap(px(if compact { 0. } else { 5. }))
                    .children(rows),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_fill_reserves_the_toolbar_once() {
        for mode in [
            VideoMode::Normal,
            VideoMode::WindowFill,
            VideoMode::Fullscreen,
        ] {
            let layout = Layout::new(mode, 1030., 620.);
            let title = if mode == VideoMode::Fullscreen {
                0.
            } else {
                caption::HEIGHT
            };
            assert_eq!(
                title + 2. * layout.margin + layout.height + CONTROL_HEIGHT,
                620.
            );
        }
    }

    #[test]
    fn mini_panel_has_no_titlebar_and_clears_the_controls() {
        for (w, h) in [(448., 252.), (256., 144.)] {
            let layout = Layout::new(VideoMode::Mini, w, h);
            assert!(layout.compact);
            assert!(layout.margin + layout.width < w);
            assert!(layout.margin + layout.height <= h - CONTROL_HEIGHT);
            assert!(layout.height >= 28. + 3. * 15. + 10.);
        }
    }

    #[test]
    fn rates_use_elapsed_time_and_newly_received_bytes_only() {
        let mut meter = Meter::default();
        let now = Instant::now();
        let start = Sample {
            decoded: 10,
            submitted: 9,
            received: Some(1_000_000),
        };
        assert!(meter.update(now, true, || start).is_none());
        assert!(
            meter
                .update(now + Duration::from_millis(500), true, || unreachable!())
                .is_none()
        );
        let rates = meter
            .update(now + Duration::from_secs(2), true, || Sample {
                decoded: 70,
                submitted: 67,
                received: Some(1_500_000),
            })
            .unwrap();
        assert_eq!((rates.decoded, rates.submitted), (30., 29.));
        assert_eq!(
            rates.incoming_bps.map(bitrate).as_deref(),
            Some("2.00 Mb/s")
        );
    }

    #[test]
    fn rates_restart_after_inactivity_pause_and_counter_reset() {
        let mut meter = Meter::default();
        let now = Instant::now();
        let sample = || Sample {
            decoded: 10,
            submitted: 8,
            received: None,
        };
        assert!(meter.update(now, true, sample).is_none());
        assert!(
            meter
                .update(now + Duration::from_secs(5), true, sample)
                .is_none()
        );
        assert!(
            meter
                .update(now + Duration::from_secs(6), false, sample)
                .is_none()
        );
        assert!(
            meter
                .update(now + Duration::from_secs(7), true, sample)
                .is_none()
        );
        assert!(
            meter
                .update(now + Duration::from_secs(8), true, || Sample {
                    submitted: 0,
                    ..sample()
                })
                .is_none()
        );
    }
}
