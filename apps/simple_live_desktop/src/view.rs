use super::*;
use crate::actions::Action;
use gpui::{
    ClickEvent, Div, KeyDownEvent, ObjectFit, Role, Stateful, div, img, rgb, rgba, uniform_list,
};

use gpui::{linear_color_stop, linear_gradient};
use navigation::{PAGES, TopBar};
use simple_live_fluent::{Tip, caption::resize_handles, indicator};

// 与原版 MainPage 的 NavigationViewItem 顺序、名称、Segoe Fluent 字形一致。
const LINKS: [(&str, &str); PAGES.len()] = [
    ("推荐", "\u{e10f}"),
    ("分类", "\u{e74c}"),
    ("关注", "\u{eb51}"),
    ("历史", "\u{e121}"),
    ("同步", "\u{ea6c}"),
    ("设置", "\u{e115}"),
];

const FIND_SHORTCUT: &str = if cfg!(target_os = "macos") {
    "Meta+F"
} else {
    "Control+F"
};

fn glyph(code: &'static str) -> Div {
    simple_live_fluent::glyph(code, 16.)
}

impl Home {
    // 共用输入框的设置项和同步表单不能带搜索按钮。
    fn find_box(&self, w: &Window, cx: &Context<Self>) -> Stateful<Div> {
        let clear =
            self.input.focus.is_focused(w) && self.input.has_text() && !self.input.composing();
        self.search_field(w, cx)
            .w_full()
            .pr(px(2.))
            .when(clear, |field| {
                field.child(
                    simple_live_fluent::button(
                        "clear-query",
                        "清空搜索框",
                        self.palette.hover,
                        self.palette.selected,
                    )
                    .size(px(28.))
                    .px_0()
                    .text_color(self.palette.dim)
                    .tooltip(|_, cx| cx.new(|_| Tip("清空搜索框")).into())
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|h, _: &ClickEvent, w, cx| {
                        cx.stop_propagation();
                        if !h.input.focus.is_focused(w) || h.input.composing() {
                            return;
                        }
                        h.input.replace_value("");
                        if h.notice.as_deref() == Some(entry::EMPTY_QUERY) {
                            h.notice = None;
                        }
                        w.notify_text_selection_changed(&h.input.focus);
                        cx.notify();
                    }))
                    .child(simple_live_fluent::glyph("\u{e711}", 12.)),
                )
            })
            .child(
                self.button("submit-query", "查找", Action::SubmitQuery, cx)
                    .size(px(30.))
                    .px_0()
                    .aria_keyshortcuts("Enter")
                    .tooltip(|_, cx| cx.new(|_| Tip("查找")).into())
                    // 鼠标按下不能传到文本选区处理器或唤出触摸键盘。
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(glyph("\u{e721}")),
            )
    }

    pub(super) fn button(
        &self,
        id: &'static str,
        title: &'static str,
        a: Action,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let p = self.palette;
        if matches!(self.page, Page::Sync | Page::Favorites) {
            self.navigation.record_command(&a);
        }
        simple_live_fluent::button(id, title, p.hover, p.selected)
            .when(self.page == Page::Sync, |el| {
                el.when_some(self.navigation.sync_button_handle(&a), |el, handle| {
                    el.track_scroll(&handle)
                })
            })
            .when(self.navigation.matches(&a), |el| {
                el.aria_active_descendant()
                    .when(!self.navigation.implicit, |el| {
                        el.border_2().border_color(p.accent)
                    })
            })
            .on_click(cx.listener(move |h, event: &ClickEvent, w, cx| {
                cx.stop_propagation();
                // 删除后的下一项可能补到相同位置，双击时不能连删两条。
                if matches!(
                    a,
                    Action::Remove(_)
                        | Action::Account(_)
                        | Action::Setting(settings::Command::Activate(settings::Row::DouyuCookie))
                        | Action::Setting(settings::Command::ForgetDouyuCookie)
                        | Action::OffAir(_)
                        | Action::Append(_)
                        | Action::RetryList(_)
                        | Action::Remote(_)
                        | Action::Transfer(_)
                ) && event.click_count() > 1
                {
                    return;
                }
                h.handle(a.clone(), w, cx)
            }))
    }
    fn rail(&self, layout: navigation::Pane, w: &Window, cx: &Context<Self>) -> Div {
        let p = self.palette;
        let nav = |name, code, action: Action| {
            let active = matches!(&action,Action::Page(page) if page.key()==self.page.key());
            let show_text = self.expanded && !matches!(action, Action::Menu);
            self.button(name, name, action, cx)
                .mx(px(4.))
                .px_0()
                .h(px(if layout.compact { 32. } else { 36. }))
                .justify_start()
                .gap_0()
                .relative()
                .aria_selected(active)
                .when(!show_text, |el| {
                    el.tooltip(move |_, cx| cx.new(|_| Tip(name)).into())
                })
                .when(active, |el| {
                    el.bg(if p.high_contrast {
                        p.selected
                    } else if p.dark {
                        rgba(0xffffff12)
                    } else {
                        rgba(0x0000000a)
                    })
                    .when(cfg!(windows), |el| el.child(indicator(p.accent)))
                    .when(cfg!(not(windows)), |el| {
                        el.text_color(p.accent).rounded(px(9.))
                    })
                })
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .w(px(40.))
                        .items_center()
                        .justify_center()
                        .child(glyph(code)),
                )
                .when(show_text, |el| el.child(name))
        };
        let link = |i: usize| nav(LINKS[i].0, LINKS[i].1, Action::Page(PAGES[i].clone()));
        div()
            .w(px(layout.width))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .pt(px(if layout.compact { 4. } else { 5. }))
            .pb(px(if layout.compact { 4. } else { 6. }))
            .gap(px(if layout.compact { 1. } else { 4. }))
            .when(cfg!(windows), |el| {
                el.child(nav("菜单", "\u{e700}", Action::Menu).aria_expanded(self.expanded))
            })
            .when(cfg!(windows) && !self.expanded, |el| {
                el.child(nav("搜索", "\u{e721}", Action::Search))
            })
            .when(cfg!(windows) && self.expanded, |el| {
                el.child(div().mx(px(10.)).py(px(2.)).child(self.find_box(w, cx)))
            })
            .child(div().h(px(4.)))
            .children((0..LINKS.len() - 1).map(link))
            .child(div().flex_1())
            .child(link(LINKS.len() - 1))
    }

    fn top_nav(&self, w: &Window, cx: &Context<Self>) -> Div {
        let p = self.palette;
        let bar = self.top_bar(w);
        let mut row = div()
            .flex()
            .flex_none()
            .h(px(46.))
            .px(px(TopBar::MARGIN))
            .gap(px(bar.gap))
            .items_center();
        for ((name, code), page) in LINKS.into_iter().zip(PAGES) {
            let active = self.page.key() == page.key();
            row = row.child(
                self.button(name, name, Action::Page(page), cx)
                    .relative()
                    .aria_selected(active)
                    .px_0()
                    .gap(px(if bar.item < 76. { 6. } else { 8. }))
                    .w(px(bar.item))
                    .h(px(38.))
                    .child(glyph(code))
                    .when(bar.labels, |el| el.child(name))
                    .when(!bar.labels, |el| {
                        el.tooltip(move |_, cx| cx.new(|_| Tip(name)).into())
                    })
                    .when(active, |el| {
                        el.when(p.high_contrast, |el| el.bg(p.selected)).child(
                            indicator(p.accent)
                                .left(px((bar.item - 16.) / 2.))
                                .bottom_0()
                                .w(px(16.))
                                .h(px(3.)),
                        )
                    }),
            );
        }
        // 搜索框与收起按钮互斥，缩放窗口时保留同一输入法、选区和草稿。
        let end = if bar.search {
            div()
                .flex_none()
                .w(px(TopBar::SEARCH_WIDTH))
                .child(self.find_box(w, cx))
        } else {
            let (name, icon, action) = if self.expanded {
                ("关闭搜索", "\u{e711}", Action::Menu)
            } else {
                ("搜索", "\u{e721}", Action::Search)
            };
            div().flex_none().child(
                self.button("toggle-search", name, action, cx)
                    .aria_expanded(self.expanded)
                    .aria_keyshortcuts(FIND_SHORTCUT)
                    .w(px(TopBar::BUTTON))
                    .px_0()
                    .tooltip(move |_, cx| cx.new(|_| Tip(name)).into())
                    .child(glyph(icon)),
            )
        };
        div()
            .flex_none()
            .flex()
            .flex_col()
            .child(row.child(end.ml_auto()))
            .border_b_1()
            .border_color(p.line)
            .when(self.expanded && !bar.search, |el| {
                el.child(div().px(px(12.)).pb(px(8.)).child(self.find_box(w, cx)))
            })
    }

    #[cfg(not(windows))]
    fn site_tabs(&self, width: f32, cx: &Context<Self>) -> Div {
        let p = self.palette;
        let labels = width >= 350.;
        let mut control = div()
            .flex()
            .items_center()
            .h(px(34.))
            .rounded(px(10.))
            .p(px(3.))
            .bg(p.selected)
            .gap(px(2.));
        for (i, name) in ["哔哩哔哩", "斗鱼", "虎牙", "抖音"].into_iter().enumerate() {
            let selected = i == self.prefs.site;
            control = control.child(
                self.button(name, name, Action::Site(i), cx)
                    .role(Role::Tab)
                    .aria_selected(selected)
                    .h(px(28.))
                    .rounded(px(8.))
                    .gap(px(6.))
                    .text_size(px(13.))
                    .px(px(if labels { 12. } else { 6. }))
                    .text_color(if selected { p.text } else { p.dim })
                    .child(
                        img(self.icons[i].clone())
                            .size(px(17.))
                            .object_fit(ObjectFit::Contain),
                    )
                    .when(labels, |el| el.child(name))
                    .when(!labels, |el| {
                        el.tooltip(move |_, cx| cx.new(|_| Tip(name)).into())
                    })
                    .when(selected, |el| {
                        el.bg(p.surface)
                            .shadow_sm()
                            .when(p.high_contrast, |el| el.border_1().border_color(p.accent))
                    }),
            );
        }
        div()
            .flex()
            .w_full()
            .flex_none()
            .h(px(56.))
            .items_center()
            .child(control)
    }

    fn header(&self, width: f32, cx: &Context<Self>) -> Div {
        #[cfg(not(windows))]
        {
            self.site_tabs(width, cx)
        }
        #[cfg(windows)]
        {
            let p = self.palette;
            let mut row = div()
                .flex()
                .h(px(56.))
                .w_full()
                .flex_none()
                .items_center()
                .pb(px(7.))
                .gap(px(if width >= 460. { 22. } else { 8. }));
            for (i, label) in ["哔哩哔哩直播", "斗鱼直播", "虎牙直播", "抖音直播"]
                .into_iter()
                .enumerate()
            {
                let selected = i == self.prefs.site;
                let show = width >= 460. || (selected && width >= 248.);
                row = row.child(
                    self.button(label, label, Action::Site(i), cx)
                        .role(Role::Tab)
                        .aria_selected(selected)
                        .relative()
                        .h(px(44.))
                        .gap(px(8.))
                        .px_0()
                        .min_w(px(28.))
                        .text_color(if selected { p.text } else { p.dim })
                        .child(
                            img(self.icons[i].clone())
                                .size(px(20.))
                                .object_fit(ObjectFit::Contain),
                        )
                        .when(show, |el| el.child(label))
                        .when(!show, |el| {
                            el.tooltip(move |_, cx| cx.new(|_| Tip(label)).into())
                        })
                        .when(selected, |el| {
                            el.child(
                                div()
                                    .absolute()
                                    .left_0()
                                    .bottom_0()
                                    .h(px(3.))
                                    .w_full()
                                    .rounded_full()
                                    .bg(p.accent),
                            )
                        }),
                );
            }
            row
        }
    }

    fn cards(&mut self, width: f32, cx: &Context<Self>) -> Div {
        if self.page == Page::Categories {
            return self.category_cards(cx);
        }
        let count = self.entries.rooms.len();
        let cols = self.columns;
        let card_width = ((width + 8.) / cols as f32).floor() - 8.;
        // ValueDictionary.GridViewItemHeight 用于推荐、搜索和分区详情。
        // 与 RoomItemTemplate 一致。两侧边框各 1 DIP，两个文本行各 24 DIP。
        // 固定行高使同列数内缩放不必重排滚动锚点或重新计算目标封面高度。
        let height = 196.;
        let cover_height = height - 2. * 24. - 2.;
        let cover_size = [card_width - 2., cover_height];
        let rows = count.div_ceil(cols);
        let top = self.catalog.layout(&self.scroll, cols, height + 8.);
        let epoch = self.catalog.epoch;
        let items = uniform_list(
            ("rooms", epoch),
            rows,
            cx.processor(move |h, range: std::ops::Range<usize>, window, cx| {
                if h.catalog.epoch != epoch {
                    return Vec::new();
                }
                range
                    .map(|row| {
                        let mut item = div().flex().gap(px(8.)).h(px(height + 8.)).w_full();
                        let p = h.palette;
                        for i in row * cols..((row + 1) * cols).min(count) {
                            let card = div()
                                .id(("room", i))
                                .flex()
                                .flex_col()
                                .w(px(card_width))
                                .h(px(height))
                                .overflow_hidden()
                                .bg(p.surface)
                                .border_1()
                                .border_color(if h.selected == Some(i) && !h.navigation.focused() {
                                    p.accent
                                } else {
                                    p.line
                                })
                                .rounded(px(8.))
                                .cursor_pointer()
                                .hover(move |s| s.border_color(p.accent).bg(p.hover))
                                .on_click(cx.listener(move |h, event: &ClickEvent, w, cx| {
                                    if h.catalog.epoch == epoch && h.catalog.permits_click(event) {
                                        h.handle(Action::Open(i), w, cx)
                                    }
                                }));
                            let room = &h.entries.rooms[i];
                            let index = platform(&room.site).unwrap_or(h.prefs.site);
                            let image = h
                                .covers
                                .as_mut()
                                .and_then(|c| c.card(room, cover_size, window, cx));
                            let online = heat(room.online);
                            let frame = div()
                                .w_full()
                                .h(px(cover_height))
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .overflow_hidden()
                                .rounded_tl(px(4.))
                                .rounded_tr(px(4.))
                                .bg(p.background);
                            let mut cover =
                                covers::paint(frame, image, &h.icons[index], covers::Shape::Card);
                            if !online.is_empty() {
                                cover = cover.child(
                                    div()
                                        .absolute()
                                        .bottom_0()
                                        .left_0()
                                        .w_full()
                                        .flex()
                                        .items_center()
                                        .p(px(8.))
                                        .gap(px(4.))
                                        .bg(linear_gradient(
                                            180.,
                                            linear_color_stop(rgba(0x00000000), 0.),
                                            linear_color_stop(rgba(0x00000566), 0.993),
                                        ))
                                        .text_size(px(12.))
                                        .text_color(rgb(0xffffff))
                                        .child(
                                            img(h.hot.clone())
                                                .size(px(14.))
                                                .object_fit(ObjectFit::Contain),
                                        )
                                        .child(div().mt(px(2.)).child(online)),
                                );
                            }
                            let title = gpui::SharedString::from(if room.title.trim().is_empty() {
                                format!("{} · {}", SITES[index].1, room.id)
                            } else {
                                room.title.clone()
                            });
                            let user = gpui::SharedString::from(if room.anchor.trim().is_empty() {
                                room.id.clone()
                            } else {
                                room.anchor.clone()
                            });
                            let selected = h.selected == Some(i) && !h.navigation.focused();
                            let card = card
                                .role(Role::Button)
                                .aria_label(title.clone())
                                .aria_description(user.clone())
                                .when(selected, |el| {
                                    el.aria_active_descendant().aria_keyshortcuts("Enter")
                                });
                            // 上界筛掉明确能容纳的短文字，避免每次滚动都重新布局标题。
                            let width = card_width - 10.;
                            let title_long = title.chars().count() as f32 * 14. > width;
                            let user_long = user.chars().count() as f32 * 12. > width;
                            let card = card.when(title_long || user_long, |el| {
                                let name = user.clone();
                                let title = title.clone();
                                el.tooltip(move |_, cx| {
                                    let text = match (title_long, user_long) {
                                        (true, true) => format!("{title} · {name}").into(),
                                        (true, _) => title.clone(),
                                        _ => name.clone(),
                                    };
                                    cx.new(|_| simple_live_fluent::LabelTip(text)).into()
                                })
                            });
                            item = item.child(
                                card.child(cover)
                                    .child(
                                        div()
                                            .h(px(24.))
                                            .px(px(4.))
                                            .pt(px(4.))
                                            .line_height(px(20.))
                                            .truncate()
                                            .child(title),
                                    )
                                    .child(
                                        div()
                                            .h(px(24.))
                                            .px(px(4.))
                                            .pb(px(4.))
                                            .line_height(px(20.))
                                            .text_size(px(12.))
                                            .text_color(p.dim)
                                            .truncate()
                                            .child(user),
                                    ),
                            );
                        }
                        item
                    })
                    .collect()
            }),
        )
        .with_width_from_item(Some(top))
        .track_scroll(&self.scroll)
        .size_full();
        self.scroll_surface(items, cx)
    }
}

impl Home {
    fn empty(&self, cx: &Context<Self>) -> Div {
        let p = self.palette;
        let empty = div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .text_color(p.dim);
        if self.loading.busy() {
            return empty.child(
                div()
                    .id("first-load")
                    .role(Role::ProgressIndicator)
                    .aria_label("加载中")
                    .child(simple_live_fluent::progress_ring(
                        "catalog-loading",
                        p.accent,
                        24.,
                    )),
            );
        }
        let msg = self.error.as_deref().unwrap_or_else(|| match self.page {
            Page::Favorites if self.favorites.scanning() => self.favorites.empty_message(),
            Page::Search(_) => "什么都没有找到~",
            Page::Categories | Page::Home | Page::Area(_) => "什么都没有~",
            _ => "这里还什么都没有~",
        });
        empty.child(msg.to_owned()).when(
            self.error.is_some() && !self.offline && !self.page.local(),
            |el| {
                el.child(
                    self.button(
                        "original",
                        "打开原站",
                        Action::Web(web(self.prefs.site, "")),
                        cx,
                    )
                    .text_color(p.accent)
                    .child("打开原站"),
                )
            },
        )
    }

    #[cfg(not(windows))]
    fn toolbar(&self, w: &Window, cx: &Context<Self>) -> Div {
        use simple_live_fluent::{Icon, caption::toolbar};
        let (back, clear, refresh) = if cfg!(target_os = "macos") {
            ("Meta+[", "Meta+Shift+Delete", "Meta+R")
        } else {
            ("Alt+ArrowLeft", "Control+Shift+Delete", "Control+R")
        };
        let p = self.palette;
        let room = self.opening.is_some() || self.offair.is_some();
        let sidebar = !room && !self.page.detail() && !self.prefs.top_nav;
        let heading = if let Some(page) = &self.opening {
            page.caption.heading()
        } else if self.offair.is_some() {
            "直播间".into()
        } else if self.page.detail() {
            self.caption.heading()
        } else {
            PAGES
                .iter()
                .position(|page| *page == self.page)
                .map_or(APP_NAME, |i| LINKS[i].0)
                .into()
        };
        let tool = |id, name: &'static str, icon: Icon, action| {
            self.button(id, name, action, cx)
                .size(px(32.))
                .px_0()
                .rounded(px(9.))
                .text_color(p.text)
                .tooltip(move |_, cx| cx.new(|_| Tip(name)).into())
                .child(icon.glyph(17.))
        };
        let mut leading = div().flex().flex_none().items_center().gap(px(2.));
        if sidebar {
            leading = leading.child(
                tool("sidebar", "切换侧边栏", Icon::Sidebar, Action::Menu)
                    .aria_expanded(self.expanded),
            );
        }
        if self.can_go_back() && !(self.page == Page::Home && self.expanded && sidebar) {
            leading = leading.child(
                tool("title-back", "返回", Icon::Back, Action::Back).aria_keyshortcuts(back),
            );
        }
        let mut trailing = div().flex().items_center().flex_none().gap(px(6.));
        if !room {
            if self.page == Page::History
                && self.entries.len() > 0
                && !self.editing_list
                && !self.loading.busy()
            {
                trailing = trailing.child(
                    tool("clear-history", "清空历史", Icon::Trash, Action::Clear)
                        .aria_keyshortcuts(clear),
                );
            }
            if !matches!(self.page, Page::Settings | Page::Sync)
                && !self.loading.busy()
                && !(self.page == Page::Favorites && self.favorites.checking())
            {
                trailing = trailing.child(
                    tool("reload", "刷新", Icon::Retry, Action::Refresh).aria_keyshortcuts(refresh),
                );
            }
            if self.toolbar_search() {
                let width = if cfg!(target_os = "linux")
                    && matches!(w.window_decorations(), gpui::Decorations::Client { .. })
                    && w.viewport_size().width < px(520.)
                {
                    // 窄窗同时显示清空历史、刷新和三枚窗口按钮，给页面标题保留空间。
                    144.
                } else if w.viewport_size().width < px(605.) {
                    170.
                } else {
                    236.
                };
                trailing = trailing.child(
                    div()
                        .flex_none()
                        .w(px(width))
                        .on_key_down(cx.listener(|h, e: &KeyDownEvent, w, cx| h.key(e, w, cx)))
                        .child(
                            self.find_box(w, cx)
                                .rounded(px(10.))
                                .aria_keyshortcuts(FIND_SHORTCUT),
                        ),
                );
            } else if sidebar && !self.expanded {
                trailing = trailing.child(
                    tool(
                        "toolbar-search",
                        "搜索直播或打开房间",
                        Icon::Search,
                        Action::Search,
                    )
                    .aria_keyshortcuts(FIND_SHORTCUT),
                );
            }
        }
        toolbar(
            w,
            p.text,
            p.dim,
            heading,
            Some(leading.into_any_element()),
            Some(trailing.into_any_element()),
        )
        .border_b_1()
        .border_color(p.line)
    }

    #[cfg(windows)]
    fn floating(
        &self,
        name: &'static str,
        code: &'static str,
        action: Action,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let p = self.palette;
        let mut fill = p.surface;
        if !p.high_contrast && !p.opaque {
            fill.a = 0.86;
        }
        let keyboard = self.navigation.matches(&action);
        self.button(name, name, action, cx)
            .absolute()
            .right(px(12.))
            .bottom(px(12.))
            .size(px(48.))
            .px_0()
            .rounded_full()
            .bg(fill)
            .border_1()
            .border_color(if keyboard { p.accent } else { p.line })
            .shadow_sm()
            .tooltip(move |_, cx| cx.new(|_| Tip(name)).into())
            .child(simple_live_fluent::glyph(code, 20.))
    }
}
impl Render for Home {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(covers) = &self.covers {
            covers.begin_frame(window, cx);
        }
        self.sync_pad(window, cx);
        if let Some(player) = &self.player {
            return div().size_full().child(player.clone());
        }
        self.palette = Palette::new(self.prefs.theme, window);
        let p = self.palette;
        let material = self
            .backdrop
            .apply(window, self.prefs.material, p.dark, p.high_contrast);
        if self.material_state != Some((self.prefs.material, material)) {
            self.material_state = Some((self.prefs.material, material));
            if self.offline {
                println!(
                    "material_requested={} material_applied={} dpi={}",
                    self.prefs.material.key(),
                    material.material.key(),
                    material.dpi
                );
            }
        }
        #[cfg(windows)]
        let back = self.can_go_back().then(|| {
            self.button("title-back", "返回", Action::Back, cx)
                .aria_keyshortcuts("Alt+ArrowLeft")
                .w(px(36.))
                .h(px(28.))
                .child(simple_live_fluent::glyph("\u{e72b}", 12.))
                .into_any_element()
        });
        let frame = div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(material.background(p.background))
            .capture_any_mouse_down(cx.listener(Self::mouse_back));
        #[cfg(not(windows))]
        let frame = frame.child(self.toolbar(window, cx));
        #[cfg(target_os = "linux")]
        let frame = frame.on_action(|_: &player_ui::CloseWindow, w, cx| {
            cx.stop_propagation();
            w.remove_window();
        });
        #[cfg(windows)]
        let frame = frame.child(
            self.opening
                .as_ref()
                .map_or(&self.caption, |page| &page.caption)
                .draw(window, p.text, p.dim, p.dark, p.high_contrast, back),
        );
        #[cfg(target_os = "macos")]
        let frame = frame
            .on_action(cx.listener(|h, _: &player_ui::GoBack, w, cx| h.handle(Action::Back, w, cx)))
            .when(self.opening.is_none() && self.offair.is_none(), |bar| {
                bar.on_action(
                    cx.listener(|h, _: &player_ui::FindRoom, w, cx| {
                        h.handle(Action::Search, w, cx)
                    }),
                )
                .on_action(cx.listener(
                    |h, _: &player_ui::ShowPreferences, w, cx| {
                        h.handle(Action::Page(Page::Settings), w, cx)
                    },
                ))
            });
        let reduced = cx.reduce_motion();
        let trace_motion = self.catalog.fixture;
        if self.opening.is_some() || self.offair.is_some() {
            let room = if self.opening.is_some() {
                self.opening_view(window, cx)
            } else {
                div()
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .child(self.offair_view(window, cx))
            };
            return frame
                .overflow_hidden()
                .child(self.transition.draw(room, window, reduced, trace_motion))
                .children(resize_handles(window));
        }
        self.show_update_if_ready(window, cx);
        let pane = self.sync_pane(window, cx);
        if self.expanded
            && self.notice.as_deref() == Some(entry::EMPTY_QUERY)
            && !self.input.value().trim().is_empty()
        {
            self.notice = None;
        }
        let detail = self.page.detail();
        let top = self.prefs.top_nav && !detail;
        let width = pane.content;
        self.columns = ((width + 8.)
            / match self.page {
                Page::Categories => 108.,
                Page::Favorites | Page::History => 400.,
                _ => 219.,
            })
        .floor()
        .max(1.) as usize;
        let state = (
            self.page.key(),
            self.expanded,
            self.input.focus.is_focused(window),
        );
        if self.trace.is_none_or(|last| last.0 != state.0) {
            self.form.record(state.0);
        }
        if self.trace != Some(state) && self.offline {
            println!(
                "desktop_page={} search={} focused={}",
                state.0, state.1, state.2
            );
        }
        self.trace = Some(state);
        // 离线验收只记录分页和选择位置，不写入站点、房间号、主播或其他用户数据。
        if self.offline
            && !self.loading.busy()
            && !self.editing_list
            && let Some(list) = &self.entries.library
        {
            let position = self.selected.map_or(0, |i| i + 1);
            let ready = (
                list.number,
                list.total,
                position,
                self.columns,
                list.rows.len(),
            );
            if self.library_trace != Some(ready) {
                self.library_trace = Some(ready);
                println!(
                    "library_ready page={} number={} total={} selected={} columns={} loaded={}",
                    self.page.key(),
                    list.number,
                    list.total,
                    position,
                    self.columns,
                    list.rows.len()
                );
            }
        }
        let surface = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .relative()
            .flex()
            .flex_col()
            .px(px(12.))
            .overflow_hidden()
            .when(cfg!(windows), |el| el.border_t_1().rounded_tl(px(8.)))
            .border_l_1()
            .border_color(p.line)
            .bg(if p.high_contrast {
                p.surface
            } else if p.dark {
                rgba(0xffffff0d)
            } else {
                rgba(0xffffff80)
            })
            .when(
                detail && (self.expanded || matches!(self.page, Page::Search(_))),
                |el| {
                    el.child(
                        div()
                            .flex()
                            .flex_none()
                            .h(px(48.))
                            .items_center()
                            .border_b_1()
                            .border_color(p.line)
                            .child(self.find_box(window, cx)),
                    )
                },
            )
            .when(self.page.has_platforms(), |el| {
                el.child(self.header(width, cx))
            })
            .when(matches!(self.page, Page::Area(_)), |el| el.pt(px(8.)))
            .when(self.page.local() && self.page != Page::Settings, |el| {
                el.pt(px(if self.page == Page::Favorites {
                    8.
                } else {
                    12.
                }))
            });
        let mut body = div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .w_full();
        if self.page == Page::Favorites {
            self.navigation.begin_commands();
            body = body.child(self.favorite_files(width, cx));
            self.navigation.finish_commands();
        }
        if let Some(text) = &self.notice
            && !(pane.overlay && text == entry::EMPTY_QUERY)
        {
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .w_full()
                    .rounded(px(6.))
                    .bg(p.selected)
                    .px(px(8.))
                    .mb(px(8.))
                    .child(div().flex_1().min_w_0().truncate().child(text.clone()))
                    .child(
                        self.button("dismiss", "取消或关闭", Action::Dismiss, cx)
                            .child(glyph("\u{e711}")),
                    ),
            );
        }
        body = if self.page == Page::Settings {
            body.child(self.settings(width, window, cx))
        } else if self.page == Page::Sync {
            self.navigation.begin_commands();
            let view = self.exchange_view(window, cx);
            self.navigation.finish_commands();
            body.child(view)
        } else if self.entries.len() == 0 {
            let empty = self.empty(cx);
            if self.favorites.scanning() || self.page.has_platforms() {
                // 空结果也可切站。本批没有在播房间时，继续纵向拖动或滚轮检查。
                body.child(self.scroll_surface(empty.size_full(), cx))
            } else {
                body.child(empty)
            }
        } else if self.page.library() {
            body.child(self.library_cards(width, cx))
        } else {
            body.child(self.cards(width, cx))
        };
        if let Some(footer) = self.list_footer(cx) {
            body = body.child(footer);
        }
        if !matches!(self.page, Page::Settings | Page::Sync) && !self.loading.busy() {
            if self.page == Page::Favorites && self.favorites.checking() {
                body = body.child(
                    div()
                        .id("favorite-progress")
                        .role(Role::ProgressIndicator)
                        .aria_label("检查开播状态")
                        .absolute()
                        .right(px(12.))
                        .bottom(px(12.))
                        .size(px(48.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .bg(p.surface)
                        .border_1()
                        .border_color(p.line)
                        .shadow_sm()
                        .occlude()
                        .child(simple_live_fluent::progress_ring(
                            "favorites-loading",
                            p.accent,
                            24.,
                        )),
                );
            } else {
                #[cfg(windows)]
                {
                    body = body.child(
                        self.floating("刷新", "\u{e72c}", Action::Refresh, cx)
                            .aria_keyshortcuts("Control+R"),
                    );
                }
            }
            #[cfg(windows)]
            if self.page == Page::History && self.entries.len() > 0 && !self.editing_list {
                body = body.child(
                    self.floating("清空历史", "\u{e74d}", Action::Clear, cx)
                        .bottom(px(72.))
                        .aria_keyshortcuts("Control+Shift+Delete"),
                );
            }
        }
        if self.catalog.fixture {
            self.catalog_trace(window, cx);
        } else if self.catalog.online_trace {
            self.trace_online_catalog(window);
        }
        let frame = frame.child(
            div()
                .track_focus(&self.focus)
                .w_full()
                .flex_1()
                .min_h_0()
                .flex()
                .font_family(simple_live_fluent::UI_FONT)
                .text_size(px(14.))
                .text_color(p.text)
                .on_key_down(cx.listener(|h, e: &KeyDownEvent, w, cx| h.key(e, w, cx)))
                .relative()
                .when(top, |el| el.flex_col().child(self.top_nav(window, cx)))
                .when(!detail && !top && !pane.overlay, |el| {
                    el.child(self.rail(pane, window, cx))
                })
                .when(pane.overlay, |el| el.child(div().flex_none().w(px(48.))))
                .child(surface.min_h_0().child(self.transition.draw(
                    body,
                    window,
                    reduced,
                    trace_motion,
                )))
                .when(pane.overlay, |el| {
                    // 点击遮罩时关闭，禁止穿透到房间卡片或设置控件。
                    el.child(
                        div()
                            .absolute()
                            .inset_0()
                            .id("navigation-dismiss")
                            .occlude()
                            .on_click(cx.listener(|h, _: &ClickEvent, w, cx| {
                                cx.stop_propagation();
                                if h.pane(w).overlay {
                                    h.handle(Action::Menu, w, cx);
                                }
                            })),
                    )
                    .child(
                        self.rail(pane, window, cx)
                            .absolute()
                            .left_0()
                            .top_0()
                            .bg(p.background)
                            .rounded_tr(px(8.))
                            .border_r_1()
                            .border_color(p.line)
                            .when(!p.high_contrast, |el| el.shadow_md())
                            .occlude(),
                    )
                }),
        );
        frame.children(resize_handles(window))
    }
}
