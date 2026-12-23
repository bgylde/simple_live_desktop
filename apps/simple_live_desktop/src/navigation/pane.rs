//! UWP 左侧栏折叠 48 DIP、展开 260 DIP。放不下两列卡片时，展开不改变列表宽度。
use super::*;

const CLOSED: f32 = 48.;
const OPEN: f32 = 260.;
const BODY_PADDING: f32 = 25.;
const TWO_CARDS: f32 = 2. * 219. - 8.;

// 顶部 NavigationView 与左栏共享六个入口。窄窗先缩小间距，再只显示图标。
#[derive(Clone, Copy)]
pub(crate) struct TopBar {
    pub item: f32,
    pub gap: f32,
    pub labels: bool,
    pub search: bool,
}

impl TopBar {
    pub const SEARCH_WIDTH: f32 = 232.;
    pub const MARGIN: f32 = 12.;
    pub const BUTTON: f32 = 36.;

    fn layout(width: f32, can_show_field: bool) -> Self {
        let room = width - 2. * Self::MARGIN;
        let n = PAGES.len() as f32;
        let full = n * (76. + 4.);
        let compact = room < full + Self::BUTTON;
        let labels = room >= n * (66. + 2.) + Self::BUTTON;
        Self {
            item: if !labels {
                40.
            } else if compact {
                66.
            } else {
                76.
            },
            gap: if compact { 2. } else { 4. },
            labels,
            search: can_show_field && room >= full + Self::SEARCH_WIDTH + 12.,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Pane {
    pub overlay: bool,
    pub width: f32,
    pub compact: bool,
    pub content: f32,
}

impl Pane {
    fn focus(self, current: Option<Target>, editing: bool, page: usize) -> Option<Target> {
        if !self.overlay || editing || matches!(current, Some(Target::Page(_))) {
            current
        } else {
            Some(Target::Page(page))
        }
    }

    fn layout(width: f32, height: f32, top: bool, open: bool) -> Self {
        let overlay = !top && open && width < OPEN + BODY_PADDING + TWO_CARDS;
        let rail = if top {
            0.
        } else if open {
            OPEN
        } else {
            CLOSED
        };
        let inset = if overlay { CLOSED } else { rail };
        Self {
            overlay,
            width: rail,
            compact: height < 380.,
            content: (width - inset - BODY_PADDING).max(120.),
        }
    }
}

impl Home {
    // 拖小窗口不会经过 Action::Menu。正文的延迟弹出层排在遮罩之后绘制，
    // 必须在绘制及下一次键盘分发前收起；不动输入法、草稿和已选择的导航项。
    pub(crate) fn sync_pane(&mut self, window: &Window, cx: &mut Context<Self>) -> Pane {
        let pane = self.pane(window);
        if pane.overlay {
            self.options = None;
            self.close_library_menu(cx);
            let current = self.navigation.focus;
            self.navigation.focus = pane.focus(
                current,
                self.input.focus.is_focused(window),
                self.nav_index(),
            );
            if current.is_none() && self.navigation.focus.is_some() {
                self.navigation.implicit = true;
            }
        } else if self.navigation.implicit {
            self.navigation.clear();
        }
        pane
    }

    pub(crate) fn top_bar(&self, window: &Window) -> TopBar {
        // 编辑器同时只交给一个控件。结果页有自己的关键词框，Ctrl+F 可切回房间跳转。
        let available = !self.page.detail()
            && !self.form.editing()
            && self.remote.field.is_none()
            && !self.account.cookie_editing();
        TopBar::layout(window.viewport_size().width.into(), available)
    }

    pub(crate) fn pane(&self, window: &Window) -> Pane {
        let viewport = window.viewport_size();
        Pane::layout(
            viewport.width.into(),
            viewport.height.into(),
            self.prefs.top_nav || self.page.detail(),
            self.expanded,
        )
    }

    pub(crate) fn close_pane(&mut self) {
        self.expanded = false;
        self.navigation.clear();
        if self.notice.as_deref() == Some(crate::entry::EMPTY_QUERY) {
            self.notice = None;
        }
        // 两个查找框复用同一编辑器。放弃导航中的草稿后，结果页要显示已提交的关键字。
        if let Page::Search(query) = &self.page {
            self.input.replace_value(query);
        }
    }

    pub(crate) fn pane_key(
        &mut self,
        event: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let overlay = self.sync_pane(w, cx).overlay;
        let editing = self.input.focus.is_focused(w);
        if self.page.detail() {
            let mods = event.keystroke.modifiers;
            if event.keystroke.key != "tab"
                || mods.control
                || mods.alt
                || mods.platform
                || self.input.composing()
                || self.editing_list
            {
                return false;
            }
            if !event.is_held {
                self.detail_tab(editing, mods.shift, w, cx);
            }
            return true;
        }
        if !overlay {
            if self.prefs.top_nav
                && self.expanded
                && editing
                && !self.input.composing()
                && event.keystroke.key == "tab"
            {
                if !event.is_held {
                    self.close_pane();
                    self.focus.focus(w, cx);
                    self.select_navigation(Some(Target::Page(self.nav_index())), cx);
                }
                return true;
            }
            return false;
        }
        let mods = event.keystroke.modifiers;
        let key = event.keystroke.key.as_str();
        if editing && self.input.composing() {
            return false;
        }
        if key == "escape" || (key == "left" && mods.alt && !editing) {
            if !event.is_held {
                self.handle(Action::Menu, w, cx);
            }
            return true;
        }
        if key == "tab" {
            if event.is_held {
                return true;
            }
            if editing {
                self.focus.focus(w, cx);
                self.select_navigation(Some(Target::Page(self.nav_index())), cx);
            } else {
                self.handle(Action::Search, w, cx);
            }
            return true;
        }
        if editing
            || Page::shortcut(key, mods.secondary(cx), self.offline).is_some()
            || (mods.secondary(cx) && key == "f")
            || (self.offline && key == "f6")
        {
            return false;
        }
        let selected = match self.navigation.focus {
            Some(Target::Page(i)) => i,
            _ => self.nav_index(),
        };
        let next = match key {
            "home" => 0,
            "end" => PAGES.len() - 1,
            "up" | "down" => cycle(selected, key == "up", PAGES.len()),
            "enter" | "space" => {
                if !event.is_held {
                    self.handle(Action::Page(PAGES[selected].clone()), w, cx);
                }
                return true;
            }
            // 弹层打开时，禁止方向、删除和刷新继续传给下方的列表和设置。
            _ => return true,
        };
        self.select_navigation(Some(Target::Page(next)), cx);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn top_bar_preserves_search_and_six_navigation_targets_within_the_client() {
        for width in [320., 464., 468., 480., 539., 540., 747., 748., 1030., 1440.] {
            for allowed in [true, false] {
                let layout = TopBar::layout(width, allowed);
                let search = if layout.search {
                    TopBar::SEARCH_WIDTH
                } else {
                    TopBar::BUTTON
                };
                let required =
                    2. * TopBar::MARGIN + PAGES.len() as f32 * (layout.item + layout.gap) + search;
                assert!(required <= width);
                assert_eq!(layout.search, allowed && width >= 748.);
                assert_eq!(layout.labels, width >= 468.);
            }
        }
    }

    #[test]
    fn resize_retargets_body_navigation_but_keeps_typing_and_page_focus() {
        let narrow = Pane::layout(714., 320., false, true);
        let docked = Pane::layout(715., 320., false, true);
        assert!(matches!(
            docked.focus(Some(Target::Refresh), false, 2),
            Some(Target::Refresh)
        ));
        assert!(matches!(
            narrow.focus(Some(Target::Refresh), false, 2),
            Some(Target::Page(2))
        ));
        assert!(matches!(
            narrow.focus(None, false, 2),
            Some(Target::Page(2))
        ));
        assert!(matches!(
            narrow.focus(Some(Target::Page(3)), false, 2),
            Some(Target::Page(3))
        ));
        assert!(narrow.focus(None, true, 2).is_none());
    }

    #[test]
    fn overlay_does_not_resize_cards_or_settings() {
        for scale in [1f32, 1.25, 1.5, 1.75, 2.] {
            for width in [480., 520., 640., 714.] {
                let client = (width * scale).round() / scale;
                let open = Pane::layout(client, 320., false, true);
                let closed = Pane::layout(client, 320., false, false);
                assert!(open.overlay && !closed.overlay && open.compact);
                assert_eq!((open.width, closed.width), (260., 48.));
                assert_eq!(open.content, closed.content);
            }
        }
    }

    #[test]
    fn two_columns_allow_docking_and_top_never_uses_a_side_pane() {
        let min = Pane::layout(715., 620., false, true);
        assert!(!min.overlay && !min.compact);
        assert_eq!(min.content, 430.);
        let reference = Pane::layout(1030., 620., false, false);
        assert_eq!(reference.content, 957.);
        for open in [false, true] {
            let pane = Pane::layout(480., 320., true, open);
            assert!(!pane.overlay);
            assert_eq!((pane.width, pane.content), (0., 455.));
        }
    }
}
