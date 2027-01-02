//! 预览消息使用与播放页相同的变高虚拟列表。ListState 只在窗口线程创建，
//! 不进入站点后台线程返回的 Details，也不额外保留消息副本。
use super::*;
use gpui::{FollowMode, ListAlignment, ListState, list};
use std::{cell::Cell, rc::Rc};

pub(crate) struct Transcript {
    list: ListState,
    received: u64,
    unread: usize,
    trace: Option<Rc<Trace>>,
}

struct Trace {
    offline: bool,
    shown: Cell<bool>,
    scroll: bool,
}

fn splice_counts(old: usize, current: usize, added: u64) -> (usize, usize) {
    let appended = added.min(current as u64) as usize;
    let retained = current - appended;
    (old.saturating_sub(retained), appended)
}

impl Transcript {
    pub(in crate::offair) fn new(offline: bool, cx: &Context<Home>) -> Self {
        let list = ListState::new(0, ListAlignment::Top, px(60.));
        list.set_follow_mode(FollowMode::Tail);
        let owner = cx.weak_entity();
        list.set_scroll_handler(move |event, _, cx| {
            if event.is_following_tail {
                let _ = owner.update(cx, |home, cx| {
                    if let Some(view) = home.preview_list.as_mut()
                        && view.unread != 0
                    {
                        view.unread = 0;
                        cx.notify();
                    }
                });
            }
        });
        let trace = std::env::var_os("SIMPLE_LIVE_DESKTOP_CHECK_OFFAIR")
            .is_some()
            .then(|| {
                Rc::new(Trace {
                    offline,
                    shown: Cell::new(false),
                    scroll: offline
                        && std::env::var_os("SIMPLE_LIVE_DESKTOP_CHECK_GUEST_SCROLL").is_some(),
                })
            });
        Self {
            list,
            received: 0,
            unread: 0,
            trace,
        }
    }

    pub(in crate::offair) fn sync(&mut self, guest: &Guest) {
        if self.received == guest.received {
            return;
        }
        let old = self.list.item_count();
        let count = guest.rows.len();
        let (remove, add) = splice_counts(old, count, guest.received - self.received);
        if !self.list.is_following_tail() {
            self.unread = (self.unread + add).min(count);
        }
        self.list.splice(0..remove, 0);
        let tail = old - remove;
        self.list.splice(tail..tail, add);
        self.received = guest.received;
    }

    pub(in crate::offair) fn key(&mut self, key: &str) -> bool {
        if self.list.item_count() == 0 {
            return false;
        }
        match key {
            "home" => {
                self.list.pause_following_tail();
                self.list.scroll_to_reveal_item(0);
            }
            "end" => {
                self.unread = 0;
                self.list.set_follow_mode(FollowMode::Tail);
            }
            "up" | "down" | "pageup" | "pagedown" => {
                let height = self.list.viewport_bounds().size.height;
                let step = if key.starts_with("page") {
                    (height - px(24.)).max(px(24.))
                } else {
                    px(28.)
                };
                let delta = if key.ends_with("up") { -step } else { step };
                let max = self.list.max_offset_for_scrollbar().y;
                let current = -self.list.scroll_px_offset_for_scrollbar().y;
                let target = (current + delta).clamp(px(0.), max);
                if target == max {
                    self.key("end");
                } else if target != current {
                    self.list.pause_following_tail();
                    if self.list.logical_scroll_top().item_ix == self.list.item_count() {
                        self.list.scroll_by(-height);
                    }
                    self.list.scroll_by(target - current);
                }
            }
            _ => return false,
        }
        true
    }

    pub(in crate::offair) fn view(&self, home: &Home, cx: &Context<Home>) -> Div {
        let owner = cx.weak_entity();
        let palette = home.palette;
        let trace = self.trace.clone();
        let body = list(self.list.clone(), move |i, _, cx| {
            let Some(owned) = owner.upgrade() else {
                return div().into_any_element();
            };
            let Some(guest) = owned
                .read(cx)
                .offair
                .as_ref()
                .and_then(|d| d.guest.as_ref())
            else {
                return div().into_any_element();
            };
            let Some(row) = guest.rows.get(i) else {
                return div().into_any_element();
            };
            let size = guest
                .preferences
                .as_ref()
                .map_or(14., |p| f32::from(p.font_size));
            let (mut text, layer) = player_ui::chat_row_with_emotes(
                row.text.clone(),
                row.name_end + 2,
                &row.emotes,
                size,
            );
            if row.name_end > 0 {
                text = text.with_highlights([(0..row.name_end, palette.dim.into())]);
            }
            let height = (size * 1.45).ceil().max(24.);
            div()
                .w_full()
                .px(px(8.))
                .py(px(2.))
                .text_size(px(size))
                .line_height(px(height))
                .when_some(trace.clone(), |el, trace| {
                    el.on_children_prepainted(move |bounds, window, _| {
                        let mask = window.content_mask().bounds;
                        let Some(row) = bounds.first() else { return };
                        if row.bottom() <= mask.top()
                            || row.top() >= mask.bottom()
                            || row.right() <= mask.left()
                            || row.left() >= mask.right()
                        {
                            return;
                        }
                        if !trace.shown.replace(true) {
                            let offline = trace.offline;
                            window.on_next_frame(move |_, _| {
                                marker(if offline {
                                    "preview_chat_fixture"
                                } else {
                                    "preview_chat_visible"
                                })
                            });
                        }
                        if trace.scroll {
                            let wrapped = row.size.height > px(height + 1.);
                            println!("preview_row index={i} wrapped={}", wrapped as u8);
                        }
                    })
                })
                .child(text)
                .children(layer)
                .into_any_element()
        })
        .flex_1()
        .min_h_0()
        .w_full();
        div()
            .flex()
            .flex_col()
            .min_h_0()
            .flex_1()
            .w_full()
            .child(body)
            .when(self.unread > 0, |el| {
                el.child(
                    simple_live_fluent::button(
                        "preview-latest",
                        "回到底部",
                        palette.hover,
                        palette.selected,
                    )
                    .aria_keyshortcuts("End")
                    .text_color(palette.accent)
                    .child(format!("↓ {} 条新消息", self.unread))
                    .on_click(cx.listener(|home, _, _, cx| {
                        if let Some(list) = home.preview_list.as_mut() {
                            list.key("end");
                            cx.notify();
                        }
                    })),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reading_history_counts_only_new_accepted_rows_until_end() {
        let mut guest = Guest::new(Some(PlayerDefaults {
            limit: 40,
            keywords: vec!["过滤".into()],
            ..Default::default()
        }));
        let line = |n: &str| Message::Danmaku {
            emotes: Default::default(),
            user: "样本".into(),
            text: n.into(),
            color: 0xffffff,
            placement: Default::default(),
        };
        let list = ListState::new(0, ListAlignment::Top, px(60.));
        list.set_follow_mode(FollowMode::Tail);
        let mut view = Transcript {
            list,
            received: 0,
            unread: 0,
            trace: None,
        };
        for _ in 0..40 {
            assert!(guest.push(line("一")));
        }
        view.sync(&guest);
        assert_eq!(view.list.item_count(), 40);
        assert_eq!(view.unread, 0);
        assert!(view.key("home"));
        assert!(!guest.push(line("过滤")));
        assert!(guest.push(line("二")));
        view.sync(&guest);
        view.sync(&guest);
        assert_eq!(view.list.item_count(), 40);
        assert_eq!(view.unread, 1);
        assert!(view.key("end"));
        assert!(view.list.is_following_tail());
        assert_eq!(view.unread, 0);
    }

    #[test]
    fn preserve_retained_rows_even_when_a_whole_batch_was_cropped() {
        assert_eq!(splice_counts(0, 1, 1), (0, 1));
        assert_eq!(splice_counts(39, 40, 3), (2, 3));
        assert_eq!(splice_counts(40, 40, 64), (40, 40));
    }
}
