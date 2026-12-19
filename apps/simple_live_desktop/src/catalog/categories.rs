//! 分组标题占 36 DIP，图标行占 3 个等高单元。虚拟列表只构造可见的整行。
use super::*;
use crate::actions::Action;
use gpui::{ClickEvent, Div, Role, ScrollStrategy, div, uniform_list};
use simple_live_sites::Category;
use std::collections::HashMap;

const UNIT: f32 = 36.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Heading {
    pub(super) unit: usize,
    pub(super) first: usize,
}

#[derive(Default)]
pub(crate) struct CategoryGrid {
    columns: usize,
    pub(super) headings: Vec<Heading>,
    units: Vec<usize>,
    rows: Vec<(usize, Vec<usize>)>,
    position: Vec<(usize, usize)>,
}

impl CategoryGrid {
    fn build(items: &[Category], columns: usize) -> Self {
        let mut groups = Vec::<Vec<usize>>::new();
        let mut seen = HashMap::new();
        for (index, cat) in items.iter().enumerate() {
            let group = *seen
                .entry((&cat.parent_id, &cat.parent_name))
                .or_insert_with(|| {
                    groups.push(Vec::new());
                    groups.len() - 1
                });
            groups[group].push(index);
        }
        let mut grid = Self {
            columns,
            position: vec![(0, 0); items.len()],
            ..Default::default()
        };
        for group in groups {
            grid.headings.push(Heading {
                unit: grid.units.len(),
                first: group[0],
            });
            grid.units.push(grid.rows.len());
            for chunk in group.chunks(columns) {
                let row = grid.rows.len();
                for (col, &index) in chunk.iter().enumerate() {
                    grid.position[index] = (row, col);
                }
                grid.rows.push((grid.units.len(), chunk.to_vec()));
                grid.units.extend([row; 3]);
            }
        }
        grid
    }

    fn group_at(&self, unit: usize) -> usize {
        self.headings
            .partition_point(|h| h.unit <= unit)
            .saturating_sub(1)
    }

    fn visible_selection(
        &self,
        selected: Option<usize>,
        top: usize,
        visible: usize,
    ) -> Option<(usize, usize)> {
        let &(row, col) = self.position.get(selected?)?;
        let unit = self.rows[row].0;
        (unit + 3 > top && unit < top + visible).then_some((row, col))
    }

    pub(super) fn current_group(
        &self,
        selected: Option<usize>,
        scroll: &UniformListScrollHandle,
    ) -> usize {
        let (top, visible) = viewport(scroll);
        let unit = self
            .visible_selection(selected, top, visible)
            .map_or(top, |(row, _)| self.rows[row].0);
        self.group_at(unit)
    }

    fn reflow(&self, next: &Self, y: f32) -> f32 {
        let Some(&row) = self.units.get((y / UNIT) as usize) else {
            return 0.;
        };
        let (start, items) = &self.rows[row];
        let (target, _) = next.position[items[0]];
        (next.rows[target].0 as f32 * UNIT + (y - *start as f32 * UNIT)).max(0.)
    }

    fn move_to(
        &self,
        key: &str,
        selected: Option<usize>,
        top: usize,
        visible: usize,
    ) -> (usize, usize) {
        let first = self.units[top.min(self.units.len() - 1)];
        let last = self.rows.len() - 1;
        let current = self.visible_selection(selected, top, visible);
        let (row, col) = current.unwrap_or((first, 0));
        let step = (visible / 3).max(1);
        let (row, col) = match key {
            "home" => (0, 0),
            "end" => (last, usize::MAX),
            "pageup" => (row.saturating_sub(step), col),
            "pagedown" => ((row + step).min(last), col),
            _ if current.is_none() => (first, 0),
            "left" if col == 0 && row > 0 => (row - 1, usize::MAX),
            "left" => (row, col.saturating_sub(1)),
            "right" if col + 1 == self.rows[row].1.len() && row < last => (row + 1, 0),
            "right" => (row, col + 1),
            "up" => (row.saturating_sub(1), col),
            _ => ((row + 1).min(last), col),
        };
        let (unit, items) = &self.rows[row];
        (
            items[col.min(items.len() - 1)],
            if key == "home" {
                0
            } else if *unit < top {
                *unit
            } else {
                *unit + 2
            },
        )
    }
}

fn viewport(scroll: &UniformListScrollHandle) -> (usize, usize) {
    let state = scroll.0.borrow();
    let top = (-f32::from(state.base_handle.offset().y) / UNIT) as usize;
    let visible = state
        .last_item_size
        .map_or(1, |s| (f32::from(s.item.height) / UNIT).ceil() as usize);
    (top, visible)
}

impl Home {
    #[cfg(windows)]
    pub(crate) fn first_category_row(&self) -> bool {
        if self.page != Page::Categories || self.catalog.groups.is_some() {
            return false;
        }
        let (top, visible) = viewport(&self.scroll);
        self.entries
            .category_grid
            .visible_selection(self.selected, top, visible)
            .is_some_and(|(row, _)| row == 0)
    }

    #[cfg(windows)]
    pub(crate) fn at_left_edge(&self) -> bool {
        self.selected.is_none_or(|i| {
            if self.page == Page::Categories {
                self.entries
                    .category_grid
                    .position
                    .get(i)
                    .is_some_and(|&(_, col)| col == 0)
            } else {
                i.is_multiple_of(self.columns)
            }
        })
    }

    pub(super) fn category_cursor(&mut self, key: &str, cx: &mut Context<Self>) {
        let grid = &self.entries.category_grid;
        if grid.units.is_empty() {
            return;
        }
        if let Some(index) = self.catalog.groups.as_mut() {
            index.move_cursor(key, grid.headings.len());
            cx.notify();
            return;
        }
        let (top, visible) = viewport(&self.scroll);
        let (index, unit) = grid.move_to(key, self.selected, top, visible);
        self.selected = Some(index);
        self.scroll.scroll_to_item(unit, ScrollStrategy::Nearest);
        cx.notify();
    }

    pub(crate) fn category_cards(&mut self, cx: &Context<Self>) -> Div {
        let grid = &mut self.entries.category_grid;
        let handle = self.scroll.0.borrow().base_handle.clone();
        if grid.columns != self.columns {
            let next = CategoryGrid::build(&self.entries.categories, self.columns);
            let y = grid.reflow(&next, -f32::from(handle.offset().y));
            handle.set_offset(point(px(0.), px(-y)));
            *grid = next;
        }
        if self.catalog.groups.is_some() {
            return self.group_list(cx);
        }
        let epoch = self.catalog.epoch;
        let top = (-f32::from(handle.offset().y) / UNIT) as usize;
        let list = uniform_list(
            ("categories", epoch),
            grid.units.len(),
            cx.processor(move |h, range: std::ops::Range<usize>, window, cx| {
                if h.catalog.epoch != epoch || h.catalog.groups.is_some() {
                    return Vec::new();
                }
                let first = range.start;
                let p = h.palette;
                range
                    .map(|unit| {
                        let grid = &h.entries.category_grid;
                        let block = div().relative().w_full().h(px(UNIT));
                        let (start, items) = &grid.rows[grid.units[unit]];
                        if unit < *start {
                            let group = grid.group_at(unit);
                            return block
                                .child(h.group_button(group, false, cx).h(px(UNIT)).pl(px(4.)));
                        }
                        // 顶部被裁掉半行时，从第一个可见单元补画这行，列表裁剪掉超出视口的部分。
                        if unit != *start && unit != first {
                            return block;
                        }
                        let mut line = div()
                            .absolute()
                            .top(px(4. - (unit - *start) as f32 * UNIT))
                            .left_0()
                            .flex()
                            .gap(px(8.));
                        for &i in items {
                            let cat = &h.entries.categories[i];
                            let icon = h
                                .covers
                                .as_mut()
                                .and_then(|c| c.icon(&cat.icon, 48., window, cx));
                            let icon = covers::paint(
                                div().size(px(48.)),
                                icon,
                                &h.icons[h.prefs.site],
                                covers::Shape::Category,
                            );
                            let selected = h.selected == Some(i) && !h.navigation.focused();
                            line = line.child(
                                div()
                                    .id(("category", i))
                                    .role(Role::Button)
                                    .aria_label(format!("{} {}", cat.parent_name, cat.name))
                                    .when(cat.name.chars().count() > 6, |el| {
                                        let name = gpui::SharedString::from(cat.name.clone());
                                        el.tooltip(move |_, cx| {
                                            cx.new(|_| simple_live_fluent::LabelTip(name.clone()))
                                                .into()
                                        })
                                    })
                                    .aria_selected(selected)
                                    .size(px(100.))
                                    .flex_shrink_0()
                                    .flex()
                                    .flex_col()
                                    .items_center()
                                    .justify_center()
                                    .gap(px(8.))
                                    .rounded(px(6.))
                                    .border_1()
                                    .border_color(if selected { p.accent } else { p.line })
                                    .bg(if selected { p.selected } else { p.surface })
                                    .cursor_pointer()
                                    .hover(move |el| el.bg(p.hover).border_color(p.accent))
                                    .child(icon)
                                    .child(div().max_w(px(90.)).truncate().child(cat.name.clone()))
                                    .on_click(cx.listener(move |h, event: &ClickEvent, w, cx| {
                                        if h.catalog.epoch == epoch
                                            && h.catalog.groups.is_none()
                                            && h.catalog.permits_click(event)
                                        {
                                            h.handle(Action::Open(i), w, cx)
                                        }
                                    })),
                            );
                        }
                        block.child(line)
                    })
                    .collect()
            }),
        )
        .with_width_from_item(Some(top))
        .track_scroll(&self.scroll)
        .size_full();
        self.scroll_surface(list, cx)
    }
}

#[test]
fn interleaved_groups_keep_original_indices_and_skip_headers() {
    let items: Vec<_> = (0..9)
        .map(|id| Category {
            parent_id: (id % 2).to_string(),
            ..Default::default()
        })
        .collect();
    let grid = CategoryGrid::build(&items, 3);
    assert_eq!(grid.rows[0].1, [0, 2, 4]);
    assert_eq!(grid.move_to("down", Some(4), 0, 12).0, 8);
    assert_eq!(grid.move_to("right", Some(8), 0, 12).0, 1);
    let next = CategoryGrid::build(&items, 2);
    assert_eq!(grid.reflow(&next, 8. * UNIT + 5.), 11. * UNIT + 5.);
}

#[test]
fn group_heads_follow_first_seen_order_across_reflow() {
    let items: Vec<_> = (0..72)
        .map(|i| Category {
            parent_id: (i % 3).to_string(),
            ..Default::default()
        })
        .collect();
    let wide = CategoryGrid::build(&items, 8);
    let narrow = CategoryGrid::build(&items, 6);
    for i in 0..3 {
        assert_eq!(
            wide.headings[i],
            Heading {
                first: i,
                unit: i * 10
            }
        );
        assert_eq!(
            narrow.headings[i],
            Heading {
                first: i,
                unit: i * 13
            }
        );
        let y = wide.headings[i].unit as f32 * UNIT;
        assert_eq!(
            wide.reflow(&narrow, y),
            narrow.headings[i].unit as f32 * UNIT
        );
    }
    assert_eq!(wide.group_at(9), 0);
    assert_eq!(wide.group_at(10), 1);
    let scroll = UniformListScrollHandle::new();
    scroll.0.borrow_mut().last_item_size = Some(gpui::ItemSize {
        item: size(px(960.), px(528.)),
        contents: size(px(960.), px(1080.)),
    });
    // 同时可见两个分组时按选中项定位。滚走后用视口顶部的组，不跳回离屏选择。
    assert_eq!(wide.current_group(Some(1), &scroll), 1);
    assert_eq!(wide.current_group(Some(2), &scroll), 0);
    scroll
        .0
        .borrow()
        .base_handle
        .set_offset(point(px(0.), px(-360.)));
    assert_eq!(wide.current_group(Some(0), &scroll), 1);
    assert_eq!(wide.current_group(Some(2), &scroll), 2);
    assert_eq!(wide.current_group(None, &scroll), 1);
    assert_eq!(wide.current_group(Some(72), &scroll), 1);
}

#[test]
fn headings_use_both_parent_fields_and_ignore_empty_groups() {
    let items = [
        ("1", ""),
        ("2", "同名"),
        ("2", "异名"),
        ("1", ""),
        ("3", "同名"),
    ]
    .map(|(id, name)| Category {
        parent_id: id.to_owned(),
        parent_name: name.to_owned(),
        ..Default::default()
    });
    let grid = CategoryGrid::build(&items, 1);
    assert_eq!(
        grid.headings.iter().map(|h| h.first).collect::<Vec<_>>(),
        [0, 1, 2, 4]
    );
    assert_eq!(grid.group_at(6), 0);
    assert_eq!(grid.group_at(7), 1);
    assert!(CategoryGrid::build(&[], 1).headings.is_empty());
}
