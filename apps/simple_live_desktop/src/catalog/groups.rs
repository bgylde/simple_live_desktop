//! 对应 CategoryPage 的 SemanticZoom。索引只保存分组序号，不持有原卡片，也不请求数据。
use super::*;
use crate::actions::Action;
use gpui::{ClickEvent, Div, FontWeight, ScrollStrategy, Stateful, div, uniform_list};
use simple_live_fluent::{Tip, button, indicator};

const HEIGHT: f32 = 48.;

pub(super) struct Index {
    cursor: usize,
    pub(super) scroll: UniformListScrollHandle,
}

impl Index {
    fn new(cursor: usize) -> Self {
        let scroll = UniformListScrollHandle::new();
        scroll.scroll_to_item(cursor, ScrollStrategy::Nearest);
        Self { cursor, scroll }
    }

    pub(super) fn move_cursor(&mut self, key: &str, count: usize) {
        let page = self.scroll.0.borrow().last_item_size.map_or(1, |size| {
            ((f32::from(size.item.height) / HEIGHT) as usize).max(1)
        });
        let last = count.saturating_sub(1);
        self.cursor = match key {
            "home" => 0,
            "end" => last,
            "left" | "up" => self.cursor.saturating_sub(1),
            "right" | "down" => self.cursor + 1,
            "pageup" => self.cursor.saturating_sub(page),
            "pagedown" => self.cursor + page,
            _ => return,
        }
        .min(last);
        self.scroll
            .scroll_to_item(self.cursor, ScrollStrategy::Nearest);
    }
}

impl Home {
    pub(crate) fn group_cursor(&self) -> Option<usize> {
        self.catalog.groups.as_ref().map(|index| index.cursor)
    }

    pub(crate) fn show_groups(&mut self, clicked: Option<usize>) {
        let grid = &self.entries.category_grid;
        let cursor = clicked.unwrap_or_else(|| grid.current_group(self.selected, &self.scroll));
        if self.page == Page::Categories
            && self.catalog.groups.is_none()
            && !self.loading.busy()
            && cursor < grid.headings.len()
        {
            self.catalog.pan = pan::Pan::Idle;
            self.catalog.groups = Some(Index::new(cursor));
        }
    }

    pub(crate) fn choose_group(&mut self, cursor: usize) {
        // 索引显示期间也可能调整窗口列数。只用当前布局取行号。
        if self.page == Page::Categories
            && let Some(heading) = self.entries.category_grid.headings.get(cursor)
            && self.catalog.groups.take().is_some()
        {
            self.catalog.pan = pan::Pan::Idle;
            self.selected = Some(heading.first);
            self.scroll
                .scroll_to_item_strict(heading.unit, ScrollStrategy::Top);
        }
    }

    pub(super) fn group_button(
        &self,
        group: usize,
        index: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let p = self.palette;
        let epoch = self.catalog.epoch;
        let first = self.entries.category_grid.headings[group].first;
        let name = &self.entries.categories[first].parent_name;
        let title = if name.is_empty() {
            "其他"
        } else {
            name.as_str()
        };
        let selected = index && self.group_cursor() == Some(group) && !self.navigation.focused();
        let id = if index { "group-item" } else { "group-heading" };
        button((id, group), "分类分组", p.hover, p.selected)
            .aria_label(title.to_owned())
            .relative()
            .w_full()
            .justify_start()
            .font_weight(FontWeight::BOLD)
            .text_size(px(20.))
            .when(!index, |el| {
                el.aria_keyshortcuts("Space")
                    .tooltip(|_, cx| cx.new(|_| Tip("查看全部分组（空格）")).into())
            })
            .when(index, |el| {
                el.aria_selected(selected).h(px(HEIGHT)).pl(px(12.))
            })
            .when(selected, |el| {
                el.bg(p.selected)
                    .border_1()
                    .border_color(p.accent)
                    .aria_active_descendant()
                    .child(indicator(p.accent))
            })
            .child(
                div()
                    .min_w_0()
                    .line_height(px(22.))
                    .overflow_hidden()
                    .line_clamp(if index { 2 } else { 1 })
                    .child(title.to_owned()),
            )
            .on_click(cx.listener(move |h, event: &ClickEvent, w, cx| {
                if h.catalog.epoch == epoch
                    && index == h.catalog.groups.is_some()
                    && h.catalog.permits_click(event)
                {
                    cx.stop_propagation();
                    let action = if index {
                        Action::ChooseGroup(group)
                    } else {
                        Action::Groups(Some(group))
                    };
                    h.handle(action, w, cx);
                }
            }))
    }

    pub(super) fn group_list(&self, cx: &Context<Self>) -> Div {
        let Some(index) = &self.catalog.groups else {
            return div();
        };
        let epoch = self.catalog.epoch;
        let list = uniform_list(
            ("category-groups", epoch),
            self.entries.category_grid.headings.len(),
            cx.processor(move |h, range: std::ops::Range<usize>, _, cx| {
                if h.catalog.epoch != epoch || h.catalog.groups.is_none() {
                    return Vec::new();
                }
                range.map(|i| h.group_button(i, true, cx)).collect()
            }),
        )
        .track_scroll(&index.scroll)
        .size_full();
        self.scroll_surface(div().size_full().py(px(12.)).child(list), cx)
    }
}

#[test]
fn index_selection_is_bounded_and_does_not_survive_catalog_reset() {
    let mut index = Index::new(1);
    index.scroll.0.borrow_mut().last_item_size = Some(gpui::ItemSize {
        item: size(px(720.), px(HEIGHT * 3.5)),
        contents: size(px(720.), px(HEIGHT * 8.)),
    });
    for (key, expected) in [
        ("up", 0),
        ("left", 0),
        ("down", 1),
        ("pagedown", 4),
        ("end", 7),
        ("right", 7),
        ("pageup", 4),
        ("home", 0),
    ] {
        index.move_cursor(key, 8);
        assert_eq!(index.cursor, expected);
        assert_eq!(
            index
                .scroll
                .0
                .borrow()
                .deferred_scroll_to_item
                .unwrap()
                .item_index,
            expected
        );
    }
    let mut catalog = Catalog {
        groups: Some(index),
        ..Default::default()
    };
    let before = catalog.epoch;
    catalog.reset();
    assert_ne!(catalog.epoch, before);
    assert!(catalog.groups.is_none());
}
