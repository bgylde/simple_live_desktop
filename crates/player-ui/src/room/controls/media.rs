//! 右键或 I 显示当前播放代的媒体信息。只用已交付的视频尺寸和选流快照。
use super::*;
use gpui::{SharedString, StyledText, TextLayout};
use player_ffmpeg::live::TrackInfo;
use std::fmt::Write;

fn codec(name: &str) -> &str {
    match name {
        "h264" => "H.264",
        "aac" => "AAC",
        "hevc" => "HEVC",
        other => other,
    }
}

fn bitrate(text: &mut String, bps: Option<u64>) {
    if let Some(rate) = bps.filter(|&v| v > 0) {
        let _ = write!(text, "   {:.1} kb/s", rate as f64 / 1000.);
    }
}

fn video_line(size: [u32; 2], name: &str, tracks: Option<TrackInfo>) -> String {
    let mut line = format!("视频    {}   {} × {}", codec(name), size[0], size[1]);
    if let Some(t) = tracks {
        if let Some(fps) = t.fps {
            let _ = write!(line, "   {fps:.2} fps");
        }
        bitrate(&mut line, t.video_bps);
    }
    line
}

fn audio_line(tracks: Option<TrackInfo>, output: &str) -> String {
    let mut line = String::from("音频    ");
    if let Some(t) = tracks
        && let Some(name) = t.audio_codec
    {
        line.push_str(codec(name));
        if let Some(hz) = t.sample_rate {
            let _ = write!(line, "   {hz} Hz");
        }
        if let Some(n) = t.channels {
            let _ = write!(line, "   {n} 声道");
        }
        bitrate(&mut line, t.audio_bps);
        line.push_str("   ");
    }
    line.push_str(output);
    line
}

// 选取时锁定这份可见文字。同一行的帧数仍在变化，字节下标不能跨快照或跨房间复用。
pub(in crate::room) struct Selection {
    generation: u64,
    text: SharedString,
    anchor: usize,
    cursor: usize,
    dragging: bool,
}

impl Selection {
    fn range(&self) -> std::ops::Range<usize> {
        self.anchor.min(self.cursor)..self.anchor.max(self.cursor)
    }

    fn selected(&self, generation: u64) -> Option<&str> {
        if self.generation != generation || self.cursor == self.anchor {
            return None;
        }
        self.text.get(self.range())
    }
}

fn hit(layout: &TextLayout, point: gpui::Point<gpui::Pixels>, text: &str) -> usize {
    let pos = layout
        .index_for_position(point)
        .unwrap_or_else(|nearest| nearest);
    text.floor_char_boundary(pos)
}

impl Room {
    pub(in crate::room) fn media_shortcut(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let generation = self.session.generation();
        match key {
            "a" => {
                let Some(layout) = self.last_layout else {
                    return false;
                };
                if self
                    .live
                    .as_ref()
                    .is_some_and(|l| l.message(self.session.state()).is_some())
                {
                    return false;
                }
                let text = self.media_text(layout);
                self.ui.media_selection = Some(Selection {
                    generation,
                    anchor: 0,
                    cursor: text.len(),
                    text,
                    dragging: false,
                });
                self.trace_media_selection("all");
                cx.notify();
            }
            "c" => {
                let Some(selected) = self
                    .ui
                    .media_selection
                    .as_ref()
                    .and_then(|s| s.selected(generation))
                else {
                    return false;
                };
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                    selected.replace('\n', "\r\n"),
                ));
            }
            _ => return false,
        }
        true
    }

    fn trace_media_selection(&self, action: &str) {
        if self.is_pattern
            && let Some(s) = &self.ui.media_selection
        {
            println!(
                "media_selection={action} start={} end={} bytes={} total={}",
                s.anchor,
                s.cursor,
                s.selected(self.session.generation()).map_or(0, str::len),
                s.text.len()
            );
        }
    }

    fn extend_media_selection(
        &mut self,
        layout: &TextLayout,
        pos: gpui::Point<gpui::Pixels>,
        finish: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(s) = self.ui.media_selection.as_mut() else {
            return;
        };
        if !s.dragging || s.generation != self.session.generation() {
            return;
        }
        let cursor = hit(layout, pos, &s.text);
        if cursor != s.cursor || finish {
            s.cursor = cursor;
            if finish {
                s.dragging = false;
                if s.anchor == cursor {
                    self.ui.media_selection = None;
                }
                self.trace_media_selection("drag");
            }
            cx.notify();
        }
    }

    pub(super) fn media_info(&self, layout: Layout, inset: f32, cx: &Context<Self>) -> Div {
        let generation = self.session.generation();
        let selection = self
            .ui
            .media_selection
            .as_ref()
            .filter(|s| s.generation == generation);
        let text = selection
            .map(|s| s.text.clone())
            .unwrap_or_else(|| self.media_text(layout));
        let p = self.palette;
        let mut styled = StyledText::new(text.clone());
        if let Some(range) = selection.map(Selection::range).filter(|r| !r.is_empty()) {
            styled = styled.with_highlights([(
                range,
                gpui::HighlightStyle {
                    background_color: Some(p.accent.into()),
                    color: Some(p.background.into()),
                    ..Default::default()
                },
            )]);
        }
        let start = styled.layout().clone();
        let drag = start.clone();
        let end = start.clone();
        let content = div()
            .id(("media-text", generation))
            .w_full()
            .max_h(px((layout.video_h - inset - 92.).max(28.)))
            .overflow_y_scroll()
            .cursor_text()
            .child(styled)
            .on_click(|_, _, cx| cx.stop_propagation())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |room, e: &gpui::MouseDownEvent, window, cx| {
                    if room.session.generation() != generation || !room.ui.diagnostics {
                        return;
                    }
                    let at = hit(&start, e.position, &text);
                    room.focus.focus(window, cx);
                    room.clear_focus(cx);
                    let whole = e.click_count >= 2;
                    room.ui.media_selection = Some(Selection {
                        generation,
                        text: text.clone(),
                        dragging: !whole,
                        anchor: if whole { 0 } else { at },
                        cursor: if whole { text.len() } else { at },
                    });
                    if whole {
                        room.trace_media_selection("double");
                    }
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(move |room, e: &gpui::MouseMoveEvent, _, cx| {
                if e.dragging() {
                    room.extend_media_selection(&drag, e.position, false, cx);
                }
            }))
            // 弹层的 click 会阻止事件冒泡，先在捕获阶段固定选区端点。
            .capture_any_mouse_up(cx.listener(move |room, e: &gpui::MouseUpEvent, _, cx| {
                if e.button == MouseButton::Left {
                    room.extend_media_selection(&end, e.position, true, cx);
                }
            }))
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|room, _, _, cx| {
                    if let Some(s) = &mut room.ui.media_selection
                        && s.dragging
                    {
                        s.dragging = false;
                        if s.range().is_empty() {
                            room.ui.media_selection = None;
                        }
                        cx.notify();
                    }
                }),
            );
        simple_live_fluent::tip_body()
            .absolute()
            .top(px(12. + inset))
            .left(px(14.))
            .w(px((layout.video_w - 28.).clamp(1., 400.)))
            .text_size(px(13.))
            .line_height(px(21.))
            .when(p.high_contrast, |d| {
                d.bg(p.background)
                    .text_color(p.text)
                    .border_1()
                    .border_color(p.text)
            })
            .child(content)
    }

    fn media_text(&self, layout: Layout) -> SharedString {
        let mut lines = Vec::with_capacity(6);
        let Some(local) = &self.local else {
            let test = if cfg!(feature = "dpi-test") {
                "TEST "
            } else {
                ""
            };
            return format!(
                "D3D11   /   GPUI   {:.0} × {:.0} DIP    {test}{:.0}%     #{:06}",
                layout.width,
                layout.height,
                layout.scale * 100.,
                self.submitted
            )
            .into();
        };
        let counts = local.snapshot();
        let generation = self.session.generation();
        let tracks = self.live.as_ref().and_then(|live| live.tracks(generation));
        if let Some((quality, index, _)) = self.station_labels() {
            lines.push(format!("清晰度    {quality}   ·   线路 {index}"));
        }
        if let (Some(size), Some(name)) = (counts.visible_size, counts.presented_codec) {
            lines.push(video_line(size, name, tracks));
            if self.metrics.is_some()
                && let Some(t) = tracks
                && self.ui.media_trace.replace(Some(generation)) != Some(generation)
            {
                // 仅输出库内静态短名和数值，禁止输出标题、线路、URL 或 HTTP 信息。
                println!(
                    "media_info generation={generation} width={} height={} video={} audio={} rate={} channels={}",
                    size[0],
                    size[1],
                    t.video_codec,
                    t.audio_codec.unwrap_or("none"),
                    t.sample_rate.unwrap_or(0),
                    t.channels.unwrap_or(0)
                );
            }
        }
        use player_audio::State;
        let output = match self.sound().map(|s| s.control.snapshot().state) {
            Some(State::NoTrack) => "无音轨",
            Some(State::Unavailable) => "设备不可用",
            Some(State::Failed) => "解码失败",
            Some(State::Starting | State::Rebuilding) => "缓冲中",
            Some(State::Ended) => "已结束",
            Some(_) if self.session.muted() => "静音",
            Some(_) => "WASAPI",
            None => "音频关闭",
        };
        let backend = match counts.format {
            Some("d3d11") => "D3D11VA",
            Some(_) if counts.fallback.is_some() => "软件解码（回退）",
            Some(_) => "软件解码",
            None => "正在打开",
        };
        lines.push(audio_line(tracks, output));
        lines.push(format!(
            "解码    {backend}   {}",
            counts.surface.or(counts.format).unwrap_or("")
        ));
        if let Some(name) = self
            .adapter
            .as_deref()
            .and_then(|id| id.split(" LUID=").next())
        {
            lines.push(format!("显卡    {name}"));
        }
        lines.push(format!(
            "复制 {}    回读 {}    迟到 {}    已提交 {}",
            counts.gpu.gpu_copies, counts.gpu.readbacks, counts.late, counts.presented
        ));
        lines.join("\n").into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reverse_selection_uses_the_displayed_bytes_only_in_its_generation() {
        let text = "视频\nH.264  1280 × 720";
        let mut selection = Selection {
            generation: 4,
            text: text.into(),
            anchor: text.len(),
            cursor: "视频\n".len(),
            dragging: false,
        };
        assert_eq!(selection.selected(4), Some("H.264  1280 × 720"));
        assert_eq!(selection.selected(5), None);
        selection.cursor = 2;
        assert_eq!(selection.selected(4), None);
        selection.cursor = text.len();
        assert_eq!(selection.selected(4), None);
    }

    #[test]
    fn displays_only_reported_source_parameters() {
        let tracks = Some(TrackInfo {
            video_codec: "h264",
            audio_codec: Some("aac"),
            video_bps: Some(3_000_000),
            audio_bps: None,
            sample_rate: Some(44100),
            channels: Some(2),
            fps: Some(59.94),
        });
        let v = video_line([1920, 1080], "h264", tracks);
        assert!(v.contains("1920 × 1080") && v.contains("59.94 fps") && v.contains("3000.0 kb/s"));
        let a = audio_line(tracks, "静音");
        assert!(
            a.contains("AAC")
                && a.contains("44100 Hz")
                && a.contains("2 声道")
                && a.contains("静音")
        );
        assert!(!a.contains("kb/s"));
        assert_eq!(audio_line(None, "无音轨"), "音频    无音轨");
        let local = video_line([640, 480], "hevc", None);
        assert!(local.contains("HEVC") && !local.contains("fps") && !local.contains("H.264"));
    }
}
