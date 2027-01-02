//! 互动连接由房间持有，换清晰度或线路时不重连。消息仅在窗口内保留。
use crate::{Palette, Station};
use gpui::{
    App, Bounds, ClipboardItem, ContentMask, Div, FollowMode, LineLayout, ListAlignment, ListState,
    Pixels, SharedString, StyledText, TextRun, Window, canvas, div, font, list, point, prelude::*,
    px, rgb,
};
use simple_live_chat::{Chat, Message, Placement, State};
use simple_live_danmaku::{
    Effect, Engine, Kind, MAX_BATCH, Message as Comment, Settings, Style, Viewport,
};
use simple_live_fluent::Icon;
use simple_live_sites::Interaction;
use simple_live_store::PlayerDefaults;
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, VecDeque},
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub(super) struct Panel {
    chat: Option<Chat>,
    state: Option<State>,
    transcript: Transcript,
}

struct Transcript {
    block_emotes: bool,
    prefs: PlayerDefaults,
    list: ListState,
    rows: Rc<RefCell<VecDeque<Row>>>,
    checked_at: u64,
    serial: u64,
    selection: Rc<Cell<Option<u64>>>,
    popularity: Option<u32>,
    overlay: Option<Rc<RefCell<Overlay>>>,
}

struct Row {
    images: Option<Arc<[simple_live_danmaku::InlineImage]>>,
    id: u64,
    text: SharedString,
    prefix: usize,
    paid_until: Option<u64>,
    pinned_id: Option<String>,
}

impl Panel {
    pub(super) fn font_size(&self) -> u16 {
        self.transcript.prefs.font_size
    }

    pub(super) fn set_font_size(&mut self, size: u16) {
        let view = &mut self.transcript;
        let size = size.clamp(10, 64);
        if view.prefs.font_size != size {
            view.prefs.font_size = size;
            let follow = view.list.is_following_tail();
            let position = view.list.logical_scroll_top();
            view.list.reset(view.rows.borrow().len());
            if follow {
                view.list.set_follow_mode(FollowMode::Tail);
            } else {
                view.list.scroll_to(position);
            }
        }
    }

    pub(super) fn set_style(&mut self, style: Settings) {
        self.transcript.block_emotes = style.block_emotes;
        if let Some(screen) = &self.transcript.overlay {
            screen.borrow_mut().style = style;
        }
    }

    pub(super) fn key(&self, key: &str, command: bool, cx: &mut App) -> bool {
        let view = &self.transcript;
        if command {
            if key != "c" {
                return false;
            }
            let Some(text) = view.selected_text() else {
                return false;
            };
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            return true;
        }
        let list = &view.list;
        match key {
            "home" if list.item_count() > 0 => {
                list.pause_following_tail();
                list.scroll_to_reveal_item(0);
            }
            "end" => view.latest(),
            "pageup" | "pagedown" if list.item_count() > 0 => {
                let page = list.viewport_bounds().size.height.max(px(30.));
                if key == "pageup" {
                    list.pause_following_tail();
                    if list.logical_scroll_top().item_ix == list.item_count() {
                        list.scroll_by(-page);
                    }
                    list.scroll_by(-page + px(24.));
                } else if -list.scroll_px_offset_for_scrollbar().y + page
                    >= list.max_offset_for_scrollbar().y
                {
                    view.latest();
                } else {
                    list.scroll_by(page - px(24.));
                }
            }
            "escape" if view.selection.take().is_some() => {}
            _ => return false,
        }
        true
    }

    pub(super) fn new(station: &Station, prefs: PlayerDefaults) -> Self {
        let room = &station.room;
        let connection = match (room.site.as_str(), station.chat_params.as_ref()) {
            ("bilibili", Some(Interaction::Bilibili(auth))) => {
                Some(Chat::bilibili_auth(&room.id, auth))
            }
            ("bilibili", _) => Some(Chat::connect(&room.id)),
            ("douyu", _) => Some(Chat::douyu(&room.id)),
            ("huya", Some(Interaction::HuyaWithPresenter { channel, presenter })) => Some(
                Chat::huya_with_presenter(&room.id, *channel, Some(*presenter)),
            ),
            ("huya", Some(Interaction::Huya(channel))) => {
                Some(Chat::huya_channel(&room.id, *channel))
            }
            ("huya", _) => Some(Chat::huya(&room.id)),
            ("douyin", Some(Interaction::Douyin(endpoint))) => Some(Chat::douyin_guest(endpoint)),
            ("douyin", Some(Interaction::DouyinFetch(guest))) => Some(Chat::douyin_fetch(guest)),
            _ => None,
        };
        let (chat, state) = match connection {
            Some(Ok(chat)) => (Some(chat), Some(State::Connecting)),
            Some(Err(error)) => (None, Some(State::Failed(error))),
            None => (None, None),
        };
        Self {
            chat,
            state,
            transcript: Transcript::new(prefs),
        }
    }

    pub(super) fn poll(&mut self) -> bool {
        let Some(chat) = &self.chat else { return false };
        let state = chat.state();
        let changed = self.state.replace(state) != Some(state);
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        self.transcript
            .receive(std::iter::from_fn(|| chat.try_recv()), now)
            || changed
    }

    /// 暂停、换源和关闭弹幕都释放旧轨道。侧栏继续接收，恢复时不回放历史。
    pub(super) fn enable_overlay(&mut self, enabled: bool) {
        let overlay = &mut self.transcript.overlay;
        if enabled {
            overlay.get_or_insert_with(Overlay::new);
        } else {
            *overlay = None;
        }
    }

    pub(super) fn overlay(&self, aspect: f32, frame_at: Instant, cx: &App) -> Div {
        let layer = div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .overflow_hidden();
        let Some(screen) = &self.transcript.overlay else {
            return layer;
        };
        let (elapsed, opacity) = {
            let mut state = screen.borrow_mut();
            state.reduced_motion = cx.reduce_motion();
            let Some(elapsed) = state.frame_time(frame_at) else {
                return layer;
            };
            (elapsed, f32::from(state.style.opacity) / 100.)
        };
        // 旧帧的绘制回调不能延长已关闭弹幕层的寿命。
        let weak = Rc::downgrade(screen);
        layer.opacity(opacity).child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    let Some(screen) = weak.upgrade() else { return };
                    let clip = super::video_bounds(bounds, aspect);
                    if clip.size.width <= px(1.) || clip.size.height <= px(1.) {
                        return;
                    }
                    window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
                        screen.borrow_mut().paint(elapsed, clip, window);
                    });
                },
            )
            .size_full(),
        )
    }

    pub(super) fn render(&self, palette: Palette) -> Div {
        let transcript = &self.transcript;
        let empty = transcript.list.item_count() == 0;
        let status: Option<SharedString> = match self.state {
            None => Some("当前房间未提供公开互动入口".into()),
            Some(State::Connecting) => Some("正在连接互动服务…".into()),
            Some(State::Reconnecting) => Some("连接中断，正在重连…".into()),
            Some(State::Failed(err)) => Some(err.to_string().into()),
            Some(State::Connected) if empty => Some("已连接，等待新消息".into()),
            Some(State::Connected) => None,
        };
        let selected = transcript.selected_text();
        let header = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(5.))
            .px(px(12.))
            .h(px(40.))
            .border_b_1()
            .border_color(palette.line)
            .child("实时互动")
            .child(div().flex_1())
            .when(
                selected.is_none() && transcript.list.is_following_tail(),
                |el| {
                    if let Some(heat) = transcript.popularity {
                        el.child(
                            div()
                                .text_size(px(12.))
                                .text_color(palette.dim)
                                .child(format!("热度 {heat}")),
                        )
                    } else if status.is_none() {
                        el.child(
                            div()
                                .text_size(px(12.))
                                .text_color(palette.dim)
                                .child("已连接"),
                        )
                    } else {
                        el
                    }
                },
            )
            .when_some(selected, |bar, text| {
                bar.child(
                    simple_live_fluent::button(
                        "chat-copy",
                        "复制选中消息",
                        palette.hover,
                        palette.selected,
                    )
                    .w(px(28.))
                    .px_0()
                    .tooltip(|_, cx| {
                        cx.new(|_| {
                            simple_live_fluent::Tip(if cfg!(target_os = "macos") {
                                "复制消息  ⌘C"
                            } else {
                                "复制消息  Ctrl+C"
                            })
                        })
                        .into()
                    })
                    .child(Icon::Copy.glyph(15.))
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                    }),
                )
            })
            .when(!empty && !transcript.list.is_following_tail(), |bar| {
                let list = transcript.list.clone();
                let selection = transcript.selection.clone();
                bar.child(
                    simple_live_fluent::button(
                        "mac-chat-tail",
                        "回到最新",
                        palette.hover,
                        palette.selected,
                    )
                    .text_size(px(12.))
                    .text_color(palette.accent)
                    .child("回到最新 ↓")
                    .on_click(move |_, window, _| {
                        selection.set(None);
                        list.set_follow_mode(FollowMode::Tail);
                        window.refresh();
                    }),
                )
            });
        div()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .font_family(simple_live_fluent::UI_FONT)
            .text_size(px(14.))
            .text_color(palette.text)
            .bg(palette.surface)
            .border_l_1()
            .border_color(palette.line)
            .child(header)
            .when_some(status, |pane, description| {
                pane.child(
                    div()
                        .flex_none()
                        .flex()
                        .justify_center()
                        .py(px(12.))
                        .text_size(px(13.))
                        .text_color(palette.dim)
                        .child(description),
                )
            })
            .when(!empty, |pane| pane.child(transcript.view(palette)))
    }
}

impl Transcript {
    fn new(prefs: PlayerDefaults) -> Self {
        let list = ListState::new(0, ListAlignment::Top, px(60.));
        list.set_follow_mode(FollowMode::Tail);
        Self {
            overlay: prefs.danmaku.then(Overlay::new),
            block_emotes: false,
            prefs,
            list,
            rows: Rc::default(),
            checked_at: 0,
            selection: Rc::default(),
            serial: 0,
            popularity: None,
        }
    }

    fn selected_text(&self) -> Option<String> {
        let id = self.selection.get()?;
        self.rows
            .borrow()
            .iter()
            .find(|row| row.id == id)
            .map(|row| row.text.to_string())
    }

    fn latest(&self) {
        self.selection.set(None);
        self.list.set_follow_mode(FollowMode::Tail);
    }

    fn receive(&mut self, messages: impl Iterator<Item = Message>, now: u64) -> bool {
        let mut rows = self.rows.borrow_mut();
        let before = rows.len();
        let popularity = self.popularity;
        if !self.prefs.keep_super_chat && self.checked_at != now {
            self.checked_at = now;
            for i in (0..rows.len()).rev() {
                if rows[i].paid_until.is_some_and(|end| end <= now) {
                    rows.remove(i);
                    self.list.splice(i..i + 1, 0);
                }
            }
        }
        let old = rows.len();
        let limit = usize::from(self.prefs.limit);
        let mut added = 0;
        let mut updated = false;
        let mut overlay = self.overlay.as_ref().map(|screen| screen.borrow_mut());
        let mut batch = Vec::new();
        // 热度更新和被屏蔽的消息也占用轮询预算，避免高峰时阻塞视频刷新。
        for event in messages.take(MAX_BATCH) {
            let (user, text, paid, images) = match &event {
                Message::Popularity(n) => {
                    self.popularity = Some(*n);
                    continue;
                }
                Message::Danmaku {
                    user, text, emotes, ..
                } => {
                    if self.block_emotes && emotes.blockable {
                        continue;
                    }
                    (user, text, None, emotes.images.clone())
                }
                Message::SuperChat {
                    user,
                    text,
                    price,
                    end_time,
                    ..
                } => {
                    if !self.prefs.keep_super_chat && *end_time <= now {
                        continue;
                    }
                    (
                        user,
                        text,
                        Some((Some(format!("¥{price}")), Some(*end_time))),
                        None,
                    )
                }
                Message::Pinned(card) => {
                    if !self.prefs.keep_super_chat && card.end_time.is_some_and(|end| end <= now) {
                        continue;
                    }
                    (
                        &card.user,
                        &card.text,
                        Some((card.amount.price_label(), card.end_time)),
                        None,
                    )
                }
            };
            if limit == 0
                || self
                    .prefs
                    .keywords
                    .iter()
                    .any(|word| user.contains(word) || text.contains(word))
            {
                continue;
            }
            if let Some(screen) = &mut overlay
                && let Message::Danmaku {
                    placement, color, ..
                } = &event
            {
                let mut comment = screen.comment(text, *placement, *color);
                comment.images = images.clone();
                batch.push(comment);
            }
            let mut line = match paid {
                Some((Some(ref price), _)) => format!("{price}  {user}  "),
                Some((None, _)) => format!("{user}  "),
                None if !user.is_empty() => format!("{user}  "),
                None => String::new(),
            };
            let prefix = line.len();
            line.push_str(text);
            let paid_until = paid.and_then(|(_, end)| end);
            let mut pinned_id = None;
            if let Message::Pinned(card) = event {
                pinned_id = card.id;
                if let Some(id) = &pinned_id
                    && let Some(row) = rows
                        .iter_mut()
                        .find(|row| row.pinned_id.as_ref() == Some(id))
                {
                    if !card.placeholder {
                        row.text = line.into();
                        row.prefix = prefix;
                        row.paid_until = paid_until;
                        updated = true;
                    }
                    continue;
                }
            }
            if rows.len() == limit {
                rows.pop_front();
            }
            self.serial += 1;
            rows.push_back(Row {
                images,
                id: self.serial,
                text: line.into(),
                prefix,
                paid_until,
                pinned_id,
            });
            added += 1;
        }
        if let Some(screen) = &mut overlay
            && !batch.is_empty()
        {
            let elapsed = screen.started.elapsed();
            let _ = screen.engine.ingest(elapsed, &batch);
        }
        if self
            .selection
            .get()
            .is_some_and(|id| !rows.iter().any(|r| r.id == id))
        {
            self.selection.set(None);
        }
        if updated {
            let follow = self.list.is_following_tail();
            let position = self.list.logical_scroll_top();
            self.list.reset(rows.len());
            if follow {
                self.list.set_follow_mode(FollowMode::Tail);
            } else {
                self.list.scroll_to(position);
            }
            return true;
        }
        if added == 0 {
            return before != old || self.popularity != popularity;
        }
        // 一轮收到的消息可能比上限还多。只为最终保留的新增行计算高度。
        let retained = rows.len().saturating_sub(added);
        if retained < old {
            self.list.splice(0..old - retained, 0);
        }
        self.list.splice(retained..retained, rows.len() - retained);
        true
    }

    fn view(&self, palette: Palette) -> impl IntoElement {
        let rows = self.rows.clone();
        let size = f32::from(self.prefs.font_size);
        let selection = self.selection.clone();
        let history = self.list.clone();
        list(self.list.clone(), move |index, _, _| {
            let rows = rows.borrow();
            let Some(row) = rows.get(index) else {
                return div().into_any_element();
            };
            let paid = row.paid_until.is_some() || row.pinned_id.is_some();
            let color = if paid { palette.accent } else { palette.dim };
            let (display, icons) =
                crate::emotes::Icons::prepare(row.text.clone(), row.prefix, row.images.as_deref());
            let mut text = StyledText::new(display);
            if row.prefix > 0 {
                text = text.with_highlights([(0..row.prefix, color.into())]);
            }
            let layer = icons.layer(text.layout().clone(), size);
            let id = row.id;
            let selected = selection.get() == Some(id);
            let selected_row = selection.clone();
            let scroll = history.clone();
            div()
                .id(("message", id))
                .cursor_pointer()
                .hover(move |style| style.bg(palette.hover))
                .w_full()
                .px(px(12.))
                .py(px(4.))
                .text_size(px(size))
                .line_height(px((size * 1.45).ceil()))
                .whitespace_normal()
                .when(paid || selected, |el| el.bg(palette.selected))
                .when(selected, |el| {
                    el.border_l_2().border_color(palette.accent).pl(px(10.))
                })
                .on_click(move |_, w, _| {
                    selected_row.set((!selected).then_some(id));
                    if !selected {
                        scroll.pause_following_tail();
                    }
                    w.refresh();
                })
                .child(text)
                .children(layer)
                .into_any_element()
        })
        .w_full()
        .flex_1()
        .min_h_0()
    }
}

struct Overlay {
    started: Instant,
    serial: u64,
    reduced_motion: bool,
    style: Settings,
    engine: Engine,
    lines: HashMap<u64, CachedLine>,
}

struct CachedLine {
    icons: crate::emotes::Icons,
    layout: Arc<LineLayout>,
    visible: bool,
}

impl Overlay {
    fn new() -> Rc<RefCell<Self>> {
        let mut engine = Engine::default();
        // 侧栏已单独保留完整消息，排轨引擎只需画面队列。
        engine.set_chat_limit(1);
        Rc::new(RefCell::new(Self {
            started: Instant::now(),
            serial: 0,
            reduced_motion: false,
            style: Settings::default(),
            engine,
            lines: HashMap::new(),
        }))
    }

    fn comment(&mut self, text: &str, placement: Placement, rgb: u32) -> Comment {
        self.serial += 1;
        Comment {
            images: None,
            user: None,
            id: self.serial,
            generation: 0,
            at: self.started.elapsed(),
            text: text.into(),
            kind: match placement {
                Placement::Scroll if !self.reduced_motion => Kind::Scroll,
                Placement::Top | Placement::Scroll => Kind::Top,
                Placement::Bottom => Kind::Bottom,
            },
            style: Style {
                rgb,
                ..Default::default()
            },
            priority: 0,
        }
    }

    fn frame_time(&self, frame_at: Instant) -> Option<Duration> {
        // 同一帧的入场判断和位置计算共用时间。重开弹幕层可能发生在本帧取样之后。
        let elapsed = frame_at.saturating_duration_since(self.started);
        self.engine.screen_due(elapsed, 0).then_some(elapsed)
    }

    fn paint(&mut self, elapsed: Duration, clip: Bounds<Pixels>, window: &mut Window) {
        let view = Viewport {
            width: clip.size.width.into(),
            height: clip.size.height.into(),
            scale: window.scale_factor(),
        };
        let settings = self.style;
        let lines = &mut self.lines;
        let batch = self.engine.frame(elapsed, 0, view, settings, |msg, size| {
            // 仅在入场和几何变化时排版，轨道计算与实际绘制共用同一份字形。
            let (display, icons) =
                crate::emotes::Icons::prepare(msg.text.clone().into(), 0, msg.images.as_deref());
            let run = TextRun {
                len: display.len(),
                font: if settings.bold {
                    font(simple_live_fluent::UI_FONT).bold()
                } else {
                    font(simple_live_fluent::UI_FONT)
                },
                ..Default::default()
            };
            let layout =
                window
                    .text_system()
                    .layout_line(display, px(f32::from(size)), &[run], None);
            let width = layout.width;
            lines.insert(
                msg.id,
                CachedLine {
                    icons,
                    layout,
                    visible: false,
                },
            );
            width.into()
        });
        // GPUI 会在同层按图集重排。先绘制轮廓，再提交正文，彩色 emoji 只画一次。
        let offsets: &[(f32, f32)] = match settings.effect {
            Effect::Outline => &[(-1., 0.), (1., 0.), (0., -1.), (0., 1.)],
            Effect::Shadow => &[(-1., 1.), (1., 1.), (0., 1.), (0., 2.)],
            Effect::Projection => &[(1., 1.)],
            Effect::None => &[],
        };
        for outline in [true, false] {
            if outline && offsets.is_empty() {
                continue;
            }
            window.paint_layer(|window| {
                for item in batch {
                    let Some(line) = lines.get_mut(&item.message.id) else {
                        continue;
                    };
                    line.visible = true;
                    let layout = &line.layout;
                    let baseline = (px(item.line_height) - layout.ascent - layout.descent) * 0.5
                        + layout.ascent;
                    let origin = clip.origin + point(px(item.x), px(item.y) + baseline);
                    let fill = rgb(if settings.colored {
                        item.screen_rgb(&settings)
                    } else {
                        0xffffff
                    });
                    let edge = if fill.r * 0.299 + fill.g * 0.587 + fill.b * 0.114 < 0.28 {
                        rgb(0xffffff)
                    } else {
                        rgb(0)
                    };
                    let edge =
                        gpui::Hsla::from(edge).opacity(if settings.effect == Effect::Shadow {
                            0.32
                        } else {
                            1.
                        });
                    if !outline {
                        line.icons.paint(layout, origin, window);
                    }
                    let slack = layout.font_size * 2.;
                    for run in &layout.runs {
                        for glyph in &run.glyphs {
                            let pos = origin + glyph.position;
                            if pos.x < clip.left() - slack || pos.x > clip.right() + slack {
                                continue;
                            }
                            if glyph.is_emoji {
                                if !outline {
                                    let _ = window.paint_emoji(
                                        pos,
                                        run.font_id,
                                        glyph.id,
                                        layout.font_size,
                                    );
                                }
                            } else if outline {
                                for &(x, y) in offsets {
                                    let _ = window.paint_glyph(
                                        pos + point(px(x), px(y)),
                                        run.font_id,
                                        glyph.id,
                                        layout.font_size,
                                        edge,
                                    );
                                }
                            } else {
                                let _ = window.paint_glyph(
                                    pos,
                                    run.font_id,
                                    glyph.id,
                                    layout.font_size,
                                    fill.into(),
                                );
                            }
                        }
                    }
                }
            });
        }
        lines.retain(|_, line| std::mem::take(&mut line.visible));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(user: &str, text: String) -> Message {
        Message::Danmaku {
            emotes: Default::default(),
            user: user.into(),
            text,
            color: 0xffffff,
            placement: Default::default(),
        }
    }

    #[test]
    fn selection_tracks_a_message_not_its_changing_row_index() {
        let mut view = Transcript::new(PlayerDefaults {
            limit: 40,
            ..Default::default()
        });
        view.receive((0..40).map(|n| line("观众", format!("消息 {n}"))), 1);
        let id = view.rows.borrow()[1].id;
        view.selection.set(Some(id));
        view.receive(std::iter::once(line("其他用户", "消息 40".into())), 2);
        assert_eq!(view.selected_text().as_deref(), Some("观众  消息 1"));
        view.receive(std::iter::once(line("其他用户", "消息 41".into())), 3);
        assert_eq!(view.selection.get(), None);
        assert_eq!(view.selected_text(), None);
    }

    #[test]
    fn text_resize_does_not_change_the_transcript_or_reenable_following() {
        let mut panel = Panel {
            chat: None,
            state: None,
            transcript: Transcript::new(PlayerDefaults::default()),
        };
        panel
            .transcript
            .receive(std::iter::once(line("主播", "测试".into())), 1);
        panel.transcript.list.pause_following_tail();
        panel.set_font_size(100);
        assert_eq!(panel.font_size(), 64);
        assert_eq!(panel.transcript.list.item_count(), 1);
        assert!(!panel.transcript.list.is_following_tail());
        panel.transcript.latest();
        assert!(panel.transcript.list.is_following_tail());
    }

    #[test]
    fn overlay_clips_to_video_and_never_extends_into_controls() {
        use crate::playback::video_bounds;
        use gpui::size;
        let bounds = Bounds::new(point(px(10.), px(50.)), size(px(600.), px(400.)));
        assert_eq!(video_bounds(bounds, 1.5), bounds);
        assert_eq!(
            video_bounds(bounds, 2.),
            Bounds::new(point(px(10.), px(100.)), size(px(600.), px(300.)))
        );
        assert_eq!(
            video_bounds(bounds, 0.5),
            Bounds::new(point(px(210.), px(50.)), size(px(200.), px(400.)))
        );
    }

    #[test]
    fn scrolling_tracks_each_display_frame_at_the_same_speed() {
        let mut transcript = Transcript::new(PlayerDefaults::default());
        transcript.receive(std::iter::once(line("甲", "滚动".into())), 1);
        let mut screen = transcript.overlay.as_ref().unwrap().borrow_mut();
        let view = Viewport {
            width: 1002.,
            height: 540.,
            scale: 1.,
        };
        let start = Instant::now();
        let mut position = |at| {
            let elapsed = screen.frame_time(at).unwrap();
            screen
                .engine
                .frame(elapsed, 0, view, Settings::default(), |_, _| 200.)[0]
                .x
        };
        // 路程 1200 DIP，默认 10 秒穿屏。更换刷新率时每秒仍前进 120 DIP。
        let mut x = position(start);
        for (second, hz) in [60, 120, 144].into_iter().enumerate() {
            let base = start + Duration::from_secs(second as u64);
            assert_eq!(position(base), x);
            for frame in 1..=hz {
                let at = base + Duration::from_secs_f64(f64::from(frame) / f64::from(hz));
                let next = position(at);
                assert!((x - next - 120. / hz as f32).abs() < 0.001);
                x = next;
            }
        }
    }

    #[test]
    fn overlay_uses_filtered_live_positions_and_never_replays_disabled_messages() {
        let mut panel = Panel {
            chat: None,
            state: None,
            transcript: Transcript::new(PlayerDefaults {
                keywords: vec!["屏蔽".into()],
                ..Default::default()
            }),
        };
        let comment = |placement| Message::Danmaku {
            emotes: Default::default(),
            user: "主播".into(),
            text: "新消息".into(),
            color: 0xffaabb,
            placement,
        };
        let events = [
            line("甲", "屏蔽".into()),
            line("屏蔽", "乙".into()),
            comment(Placement::Top),
            comment(Placement::Bottom),
            comment(Placement::Scroll),
        ];
        panel.transcript.receive(events.into_iter(), 1);
        let previous = Rc::downgrade(panel.transcript.overlay.as_ref().unwrap());
        panel.enable_overlay(true);
        {
            let shared = previous.upgrade().unwrap();
            let mut overlay = shared.borrow_mut();
            assert_eq!(overlay.engine.queued(), 3);
            let view = Viewport {
                width: 640.,
                height: 360.,
                scale: 2.,
            };
            let at = overlay.started.elapsed();
            let settings = Settings::default();
            let frame = overlay.engine.frame(at, 0, view, settings, |_, _| 80.);
            assert_eq!(frame.len(), 3);
            assert!(frame[0].y < frame[1].y);
            assert_eq!(frame[0].x, frame[1].x);
            assert_eq!(frame[2].screen_rgb(&settings), 0xffaabb);
            let start = frame[2].x;
            let at = at + Duration::from_secs(1);
            let frame = overlay.engine.frame(at, 0, view, settings, |_, _| 80.);
            assert!(frame[2].x < start);
        }
        panel.enable_overlay(false);
        assert!(previous.upgrade().is_none());
        panel
            .transcript
            .receive(std::iter::once(comment(Placement::Scroll)), 2);
        panel.enable_overlay(true);
        assert_eq!(panel.transcript.list.item_count(), 4);
        let overlay = panel.transcript.overlay.as_ref().unwrap().borrow();
        assert_eq!(overlay.engine.queued(), 0);
        assert!(overlay.engine.active().is_empty());
    }

    #[test]
    fn budget_includes_skipped_events_and_retains_latest_accepted_rows() {
        let mut view = Transcript::new(PlayerDefaults {
            limit: 40,
            keywords: vec!["屏蔽".into()],
            ..Default::default()
        });
        let mut events = (0..MAX_BATCH)
            .map(|i| match i % 3 {
                0 => Message::Popularity(12),
                1 => line("屏蔽", i.to_string()),
                _ => line("用户", "屏蔽词".into()),
            })
            .chain((0..70).map(|i| line("用户", i.to_string())));
        assert!(view.receive(&mut events, 1));
        assert_eq!(view.popularity, Some(12));
        assert_eq!(view.list.item_count(), 0);
        assert!(view.receive(&mut events, 1));
        assert!(view.list.is_following_tail());
        view.list.pause_following_tail();
        assert!(view.receive(events, 2));
        assert!(!view.list.is_following_tail());
        let rows = view.rows.borrow();
        assert_eq!(view.list.item_count(), 40);
        assert_eq!(rows.len(), 40);
        assert_eq!(&rows[0].text[rows[0].prefix..], "30");
        assert_eq!(&rows[39].text[rows[39].prefix..], "69");
    }

    #[test]
    fn transcription_keeps_selection_and_does_not_reset_expiry() {
        let mut view = Transcript::new(PlayerDefaults {
            keep_super_chat: false,
            ..Default::default()
        });
        let mut card = simple_live_chat::PinnedMessage {
            id: Some("007".into()),
            user: "甲".into(),
            text: "语音".into(),
            amount: simple_live_chat::PinnedAmount::DouyuCents(Some(125)),
            placeholder: true,
            display_from: 2,
            end_time: Some(10),
            color: 0,
            bottom_color: 0,
        };
        assert!(view.receive([Message::Pinned(card.clone())].into_iter(), 3));
        view.selection.set(Some(view.rows.borrow()[0].id));
        card.text = "正文".into();
        card.placeholder = false;
        assert!(view.receive([Message::Pinned(card)].into_iter(), 5));
        assert_eq!(view.list.item_count(), 1);
        assert_eq!(view.selected_text().as_deref(), Some("¥1.25  甲  正文"));
        assert!(view.receive(std::iter::empty(), 10));
        assert!(view.rows.borrow().is_empty());
    }

    #[test]
    fn paid_messages_follow_filter_and_expire_without_new_traffic() {
        let mut view = Transcript::new(PlayerDefaults {
            keep_super_chat: false,
            keywords: vec!["忽略".into()],
            ..Default::default()
        });
        let paid = |user: &str| Message::SuperChat {
            id: None,
            avatar: None,
            user: user.into(),
            text: "留言".into(),
            price: 30,
            start_time: 1,
            end_time: 10,
            color: 0,
            bottom_color: 0,
        };
        let events = [paid("忽略"), paid("甲"), line("乙", "弹幕".into())];
        assert!(view.receive(events.into_iter(), 9));
        assert_eq!(view.list.item_count(), 2);
        assert!(view.receive(std::iter::empty(), 10));
        assert_eq!(view.list.item_count(), 1);
        assert!(view.rows.borrow()[0].text.ends_with("弹幕"));
        assert!(!view.receive(std::iter::once(paid("甲")), 11));
    }
}
