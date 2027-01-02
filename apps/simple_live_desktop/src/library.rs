//! 本地关注与历史只读取客户端库。沿用目录的可见行虚拟化和有界图片缓存。
mod favorites;
mod menu;
mod probe;
use super::*;
use crate::actions::Action;
pub(crate) use favorites::{Command, Favorites};
use gpui::{
    ClickEvent, Div, MouseButton, MouseDownEvent, PromptButton, PromptLevel, Role, ScrollStrategy,
    SharedString, div, rgb, uniform_list,
};

/// 点击发生前，后台排序或本地刷新可能已替换旧下标所指的房间。
#[derive(Clone, PartialEq, Eq)]
pub(super) struct Target {
    history: bool,
    site: SharedString,
    id: SharedString,
}

impl Target {
    pub(super) fn new(history: bool, room: &simple_live_store::Room) -> Self {
        Self {
            history,
            site: SharedString::new(&room.site),
            id: SharedString::new(&room.id),
        }
    }

    fn index(&self, page: &Page, list: &simple_live_store::LibraryPage) -> Option<usize> {
        if !page.library() || self.history != (*page == Page::History) {
            return None;
        }
        list.rows
            .iter()
            .position(|(room, _)| room.site == self.site.as_str() && room.id == self.id.as_str())
    }
}

// 每次换窗或查询完成只保存首行锚点与选择状态。显示顺序会跨批变化，不能反推数据库偏移。
struct View {
    first: usize,
    anchor: Option<Target>,
    selected: Option<usize>,
    selected_visible: bool,
}

impl View {
    fn shift(
        &self,
        page: &Page,
        list: &simple_live_store::LibraryPage,
        fallback: isize,
        prepend: bool,
    ) -> isize {
        // 正停在顶端时应直接看到新排到开头的在播房间。向前补载则保留原首行。
        if *page == Page::Favorites && self.first == 0 && !prepend {
            return 0;
        }
        self.anchor
            .as_ref()
            .and_then(|target| target.index(page, list))
            .map_or(fallback, |next| next as isize - self.first as isize)
    }
}

impl Home {
    fn library_view(&self) -> View {
        let first = self.catalog.top_item(&self.scroll);
        let anchor = self
            .entries
            .library
            .as_ref()
            .and_then(|l| l.rows.get(first))
            .map(|(room, _)| Target::new(self.page == Page::History, room));
        View {
            first,
            anchor,
            selected: self.selected,
            selected_visible: self
                .selected
                .is_some_and(|i| self.catalog.visible(&self.scroll, i)),
        }
    }

    fn restore_library_view(
        &mut self,
        view: View,
        fallback: isize,
        prepend: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(list) = self.entries.library.as_ref() else {
            return;
        };
        if list.rows.is_empty() {
            self.scroll = Default::default();
            return;
        }
        let delta = view.shift(&self.page, list, fallback, prepend);
        self.catalog.shift(&self.scroll, delta);
        if view.selected != self.selected || delta != 0 {
            self.close_library_menu(cx);
            // 键盘焦点随房间移动；用户已经滚离选中项时不拉回旧位置。
            if view.selected_visible
                && let Some(i) = self.selected
                && !self.catalog.visible(&self.scroll, i)
            {
                self.scroll
                    .scroll_to_item(i / self.columns, ScrollStrategy::Nearest);
            }
        }
    }

    pub(super) fn replace_library(&mut self, entries: Entries, load: Load, cx: &mut Context<Self>) {
        let Some(list) = entries.library.as_ref() else {
            return;
        };
        if load == Load::Replace
            && self
                .favorites
                .keep_checking(self.entries.library.as_ref(), list)
        {
            // 只刷新标签时关注数量与版本可能相同，仍需更新当前卡片。
            self.entries.favorite_tags = entries.favorite_tags;
            return;
        }
        let view = self.library_view();
        let locate = |index| {
            let key = self.entries.room_key(index)?;
            list.rows
                .iter()
                .position(|(r, _)| (r.site.as_str(), r.id.as_str()) == key)
        };
        self.selected = self.selected.and_then(locate);
        let shift = (self.number as isize - list.number as isize) * LIBRARY_PAGE_SIZE as isize;
        self.number = list.number;
        self.catalog.received();
        self.entries = entries;
        if self.page == Page::Favorites && !self.favorites.scanning() {
            // 数据库顺序不含开播状态。先恢复上次的在播优先顺序，再定位要检查的批次。
            self.recall_page();
            let anchor = self
                .entries
                .library
                .as_ref()
                .and_then(|list| view.anchor.as_ref()?.index(&self.page, list));
            self.favorites.focus_batch(
                load,
                anchor.unwrap_or_else(|| view.first.saturating_add_signed(shift)),
                self.entries.len(),
            );
            self.check_favorites(None, cx);
        }
        self.restore_library_view(view, shift, load == Load::Earlier, cx);
    }

    pub(super) fn edit_library(&mut self, action: Action, w: &mut Window, cx: &mut Context<Self>) {
        self.close_library_menu(cx);
        if self.editing_list || self.loading.busy() {
            return;
        }
        let Some(list) = self.entries.library.as_ref() else {
            return;
        };
        let history = self.page == Page::History;
        let (item, dialog) = match action {
            Action::Remove(target) => {
                let Some(i) = target.index(&self.page, list) else {
                    return;
                };
                (Some(list.rows[i].0.clone()), None)
            }
            Action::Clear if history && list.total > 0 => {
                let dialog = w.prompt(
                    PromptLevel::Warning,
                    "清空全部观看历史？",
                    Some("将删除全部本地观看记录，且无法撤销。关注列表不受影响。"),
                    &[PromptButton::cancel("取消"), PromptButton::new("清空历史")],
                    cx,
                );
                (None, Some(dialog))
            }
            _ => return,
        };
        let db = self.db.clone();
        self.editing_list = true;
        // 即使取消对话框后页码、总数都没变，也要重新发出本次操作的就绪事件。
        self.library_trace = None;
        cx.spawn(async move |this, cx| {
            // 只有明确选择第二个按钮才允许清空。Esc、关闭窗口或系统对话框失败均不写库。
            if let Some(dialog) = dialog
                && !matches!(dialog.await, Ok(1))
            {
                let _ = this.update(cx, |h, cx| {
                    h.editing_list = false;
                    cx.notify();
                });
                return;
            }
            let ok = cx
                .background_executor()
                .spawn(async move {
                    db.lock().is_ok_and(|s| match (history, item) {
                        (false, Some(room)) => s.set_favorite(&room, false).is_ok(),
                        (true, Some(room)) => s.remove_history(&room.site, &room.id).is_ok(),
                        (true, None) => s.clear_history().is_ok(),
                        (false, None) => false,
                    })
                })
                .await;
            let _ = this.update(cx, |h, cx| {
                h.editing_list = false;
                if !ok {
                    h.notice = Some("无法更新本地列表，请刷新后重试".into());
                } else if h.page == Page::Favorites && !history && h.favorites.scanning() {
                    h.favorite_command(Command::All, cx);
                } else if h.page.library() && (h.page == Page::History) == history {
                    h.refresh(cx);
                }
                if ok {
                    h.schedule_auto_sync(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn library_cards(&mut self, width: f32, cx: &Context<Self>) -> Div {
        if self.page == Page::Favorites
            && let Some(list) = &self.entries.library
        {
            self.favorites.report_visible_order(list);
        }
        let preview_cards = self.page == Page::Favorites && self.prefs.favorite_preview_cards;
        let cols = self.columns;
        let rows = self.entries.len().div_ceil(cols);
        let cell = ((width + 8.) / cols as f32).floor() - 8.;
        let cover_height = (cell * 9. / 16.).round().max(90.);
        let card_height = if preview_cards {
            cover_height + 64.
        } else {
            72.
        };
        let row_height = card_height + 8.;
        let epoch = self.catalog.epoch;
        let top = self.catalog.layout(&self.scroll, cols, row_height);
        let list = uniform_list(
            SharedString::from(format!("library-{epoch}-{}", u8::from(preview_cards))),
            rows,
            cx.processor(move |h, range: std::ops::Range<usize>, window, cx| {
                range
                    .map(|row| {
                        let mut line = div().flex().w_full().h(px(row_height)).gap(px(8.));
                        let Some(list) = &h.entries.library else {
                            return line;
                        };
                        let p = h.palette;
                        for (i, (room, time)) in
                            list.rows.iter().enumerate().skip(row * cols).take(cols)
                        {
                            let site = platform(&room.site).unwrap_or(h.prefs.site);
                            let platform = SITES[site].1;
                            let name = if room.anchor.trim().is_empty() {
                                &room.id
                            } else {
                                &room.anchor
                            };
                            let selected = h.selected == Some(i) && !h.navigation.focused();
                            let target = Target::new(time.is_some(), room);
                            let open_target = target.clone();
                            let menu_target = target.clone();
                            let watched = time.as_deref().map(watch_label).map(SharedString::from);
                            let status = time.is_none().then(|| h.favorites.shown(i, room));
                            let tag = h.entries.favorite_tag(room);
                            let subtitle = watched.clone().unwrap_or_else(|| match tag {
                                Some(tag) => SharedString::from(format!("{platform} · {tag}")),
                                None => SharedString::from(platform),
                            });
                            if preview_cards {
                                let preview = h.favorites.preview(room);
                                let live_title = preview
                                    .and_then(|pv| pv.title.as_deref())
                                    .filter(|t| !t.trim().is_empty())
                                    .map(str::to_owned)
                                    .or_else(|| {
                                        (!room.title.trim().is_empty()).then(|| room.title.clone())
                                    })
                                    .unwrap_or_else(|| name.clone());
                                let online_text = preview
                                    .and_then(|pv| pv.online)
                                    .filter(|_| status == Some(probe::Status::Live))
                                    .map(heat)
                                    .unwrap_or_default();
                                let transient = simple_live_sites::Room {
                                    site: room.site.clone(),
                                    id: room.id.clone(),
                                    cover: preview
                                        .and_then(|pv| pv.cover.clone())
                                        .filter(|c| !c.is_empty())
                                        .unwrap_or_else(|| room.cover.clone()),
                                    directory_cover: preview
                                        .and_then(|pv| pv.directory_cover.clone()),
                                    ..Default::default()
                                };
                                let image = h.covers.as_mut().and_then(|c| {
                                    c.card(&transient, [cell, cover_height], window, cx)
                                });
                                let frame = div()
                                    .w_full()
                                    .h(px(cover_height))
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .overflow_hidden()
                                    .rounded_tl(px(6.))
                                    .rounded_tr(px(6.))
                                    .bg(p.background);
                                let mut cover = covers::paint(
                                    frame,
                                    image,
                                    &h.icons[site],
                                    covers::Shape::Card,
                                );
                                if let Some(status) = status {
                                    cover = cover.child(
                                        div()
                                            .absolute()
                                            .top(px(6.))
                                            .left(px(6.))
                                            .px(px(6.))
                                            .py(px(2.))
                                            .rounded(px(4.))
                                            .bg(gpui::rgba(0x000000aa))
                                            .text_size(px(11.))
                                            .text_color(if status == probe::Status::Live {
                                                rgb(0x70db8c)
                                            } else {
                                                rgb(0xdddddd)
                                            })
                                            .child(status.label()),
                                    );
                                }
                                if !online_text.is_empty() {
                                    cover = cover.child(
                                        div()
                                            .absolute()
                                            .bottom(px(6.))
                                            .right(px(6.))
                                            .px(px(6.))
                                            .py(px(2.))
                                            .rounded(px(4.))
                                            .bg(gpui::rgba(0x000000aa))
                                            .text_size(px(11.))
                                            .text_color(rgb(0xffffff))
                                            .child(online_text),
                                    );
                                }
                                let card = div()
                                    .id(SharedString::from(format!(
                                        "{}:pv:{}:{}",
                                        h.page.key(),
                                        room.site,
                                        room.id
                                    )))
                                    .group("library-card")
                                    .flex()
                                    .flex_col()
                                    .w(px(cell))
                                    .h(px(card_height))
                                    .rounded(px(7.))
                                    .border_1()
                                    .border_color(if selected { p.accent } else { p.line })
                                    .bg(if selected { p.selected } else { p.surface })
                                    .overflow_hidden()
                                    .cursor_pointer()
                                    .hover(move |s| s.border_color(p.accent).bg(p.hover))
                                    .on_mouse_down(
                                        MouseButton::Right,
                                        cx.listener(move |h, e: &MouseDownEvent, w, cx| {
                                            cx.stop_propagation();
                                            h.open_library_menu(
                                                menu_target.clone(),
                                                e.position,
                                                w,
                                                cx,
                                            );
                                        }),
                                    )
                                    .on_click(cx.listener(move |h, event: &ClickEvent, w, cx| {
                                        if h.catalog.permits_click(event)
                                            && let Some(list) = &h.entries.library
                                            && let Some(index) = open_target.index(&h.page, list)
                                        {
                                            h.handle(Action::Open(index), w, cx);
                                        }
                                    }))
                                    .child(cover)
                                    .child(
                                        div()
                                            .flex()
                                            .flex_1()
                                            .min_h_0()
                                            .items_center()
                                            .px(px(8.))
                                            .gap(px(6.))
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .flex_1()
                                                    .flex()
                                                    .flex_col()
                                                    .gap(px(2.))
                                                    .child(
                                                        div()
                                                            .truncate()
                                                            .text_size(px(13.))
                                                            .child(live_title),
                                                    )
                                                    .child(
                                                        div()
                                                            .truncate()
                                                            .text_size(px(11.))
                                                            .text_color(p.dim)
                                                            .child(format!("{name} · {subtitle}")),
                                                    ),
                                            )
                                            .child(
                                                simple_live_fluent::button(
                                                    "more", "更多", p.hover, p.selected,
                                                )
                                                .aria_label(format!("更多，{platform} {name}"))
                                                .px(px(5.))
                                                .text_color(p.dim)
                                                .child(simple_live_fluent::glyph("\u{e712}", 15.))
                                                .on_click(cx.listener(
                                                    move |h, event: &ClickEvent, w, cx| {
                                                        cx.stop_propagation();
                                                        if event.click_count() == 1
                                                            && h.catalog.permits_click(event)
                                                        {
                                                            h.open_library_menu(
                                                                target.clone(),
                                                                event.position(),
                                                                w,
                                                                cx,
                                                            );
                                                        }
                                                    },
                                                )),
                                            ),
                                    );
                                line = line.child(card);
                                continue;
                            }
                            let mut open = div()
                                .id("open")
                                .role(Role::Button)
                                .aria_label(format!("打开 {platform} {name}"))
                                .when_some(watched, |el, text| el.aria_description(text))
                                .when_some(status, |el, status| match tag {
                                    Some(tag) => el.aria_description(format!(
                                        "{}，标签 {tag}",
                                        status.label()
                                    )),
                                    None => el.aria_description(status.label()),
                                })
                                .when(selected && !h.library_menu_open(), |el| {
                                    el.aria_active_descendant().aria_keyshortcuts("Enter")
                                })
                                .flex()
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .gap(px(8.))
                                .items_center()
                                .cursor_pointer()
                                .on_click(cx.listener(move |h, event: &ClickEvent, w, cx| {
                                    if h.catalog.permits_click(event)
                                        && let Some(list) = &h.entries.library
                                        && let Some(index) = open_target.index(&h.page, list)
                                    {
                                        h.handle(Action::Open(index), w, cx);
                                    }
                                }));
                            if cell >= 215. {
                                let avatar = h
                                    .covers
                                    .as_mut()
                                    .and_then(|c| c.cover(&room.avatar, [48.; 2], window, cx));
                                open = open.child(covers::paint(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .size(px(48.))
                                        .flex_shrink_0()
                                        .rounded_full()
                                        .overflow_hidden()
                                        .bg(p.background),
                                    avatar,
                                    &h.icons[site],
                                    covers::Shape::Avatar(26.),
                                ));
                            }
                            let label = div()
                                .min_w_0()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .gap(px(4.))
                                .child(div().truncate().child(name.clone()))
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(12.))
                                        .text_color(p.dim)
                                        .child(subtitle),
                                );
                            let card = div()
                                // 排序时保留房间自身的点击状态，避免误删原位置的新条目。
                                .id(SharedString::from(format!(
                                    "{}:{}:{}",
                                    h.page.key(),
                                    room.site,
                                    room.id
                                )))
                                .group("library-card")
                                .flex()
                                .items_center()
                                .w(px(cell))
                                .h(px(72.))
                                .pl(px(8.))
                                .pr(px(6.))
                                .gap(px(4.))
                                .rounded(px(7.))
                                .border_1()
                                .border_color(if selected { p.accent } else { p.line })
                                .bg(if selected { p.selected } else { p.surface })
                                .hover(move |s| s.border_color(p.accent).bg(p.hover))
                                .on_mouse_down(
                                    MouseButton::Right,
                                    cx.listener(move |h, e: &MouseDownEvent, w, cx| {
                                        cx.stop_propagation();
                                        h.open_library_menu(menu_target.clone(), e.position, w, cx);
                                    }),
                                )
                                .child(open.child(label).when_some(status, |el, status| {
                                    el.child(status_badge(p, status))
                                }))
                                .child(
                                    simple_live_fluent::button("more", "更多", p.hover, p.selected)
                                        .aria_label(format!("更多，{platform} {name}"))
                                        .when(selected, |el| el.aria_keyshortcuts("Shift+F10"))
                                        .when(
                                            !selected
                                                && !window.last_input_was_touch()
                                                && !p.high_contrast,
                                            |el| {
                                                el.invisible()
                                                    .group_hover("library-card", |s| s.visible())
                                            },
                                        )
                                        .px(px(7.))
                                        .text_color(p.dim)
                                        .when(h.editing_list || h.loading.busy(), |e| {
                                            e.opacity(0.55)
                                        })
                                        .child(simple_live_fluent::glyph("\u{e712}", 16.))
                                        .on_click(cx.listener(
                                            move |h, event: &ClickEvent, w, cx| {
                                                cx.stop_propagation();
                                                if event.click_count() == 1
                                                    && h.catalog.permits_click(event)
                                                {
                                                    h.open_library_menu(
                                                        target.clone(),
                                                        event.position(),
                                                        w,
                                                        cx,
                                                    );
                                                }
                                            },
                                        )),
                                );
                            line = line.child(card);
                        }
                        line
                    })
                    .collect()
            }),
        )
        .with_width_from_item(Some(top))
        .track_scroll(&self.scroll)
        .size_full();
        self.scroll_surface(list, cx)
            .when_some(self.library_menu(cx), |el, menu| el.child(menu))
    }
}

fn status_badge(palette: Palette, status: probe::Status) -> Div {
    let badge = div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(4.))
        .text_size(px(12.));
    if status != probe::Status::Live {
        return badge.text_color(palette.dim).child(status.label());
    }
    let green = if palette.high_contrast {
        palette.text
    } else if palette.dark {
        rgb(0x70db8c)
    } else {
        rgb(0x008000)
    };
    badge
        .text_color(green)
        .child(div().rounded_full().size(px(8.)).bg(green))
        .child(status.label())
}

fn watch_label(value: &str) -> String {
    // Store 已在后台按本机时区转换。保留无法转换的 UTC 尾缀，原 UWP 时间直接显示。
    if let Some(utc) = value.strip_suffix('Z') {
        let seconds = utc.split('.').next().unwrap_or(utc).replace('T', " ");
        format!("观看于 {seconds} UTC")
    } else {
        format!("观看于 {value}")
    }
}

#[test]
fn queued_card_actions_follow_the_room_and_never_cross_lists() {
    use simple_live_store::{LibraryPage, Room};
    let mut list = LibraryPage {
        number: 1,
        total: 2,
        rows: ["huya", "douyu"]
            .into_iter()
            .map(|site| {
                (
                    Room {
                        site: site.into(),
                        id: "8".into(),
                        ..Room::default()
                    },
                    None,
                )
            })
            .collect(),
        favorite_version: Some(1),
    };
    let target = Target::new(false, &list.rows[0].0);
    list.rows.swap(0, 1);
    assert_eq!(target.index(&Page::Favorites, &list), Some(1));
    assert_eq!(target.index(&Page::History, &list), None);
    assert_eq!(target.index(&Page::Home, &list), None);
    list.rows[1].0.id = "9".into();
    assert_eq!(target.index(&Page::Favorites, &list), None);
}

#[test]
fn watch_time_retains_zone_and_naive_uwp_time() {
    assert_eq!(
        watch_label("2026-12-01T03:04:05.678Z"),
        "观看于 2026-12-01 03:04:05 UTC"
    );
    assert_eq!(
        watch_label("2026-12-01 03:04:05"),
        "观看于 2026-12-01 03:04:05"
    );
    assert_eq!(
        watch_label("2026-12-01T03:04:05+08:00"),
        "观看于 2026-12-01T03:04:05+08:00"
    );
}
