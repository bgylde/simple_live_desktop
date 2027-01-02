//! 同一房间内合并进房快照与实时推送。列表不写入偏好、历史或日志。
use super::{Action, Choice, Div, Palette, Panel, Stateful, div, px};
use gpui::{Rgba, Role, ScrollHandle, SharedString, WeakEntity, prelude::*, rgba};
#[cfg(feature = "client")]
use simple_live_chat::Message;
#[cfg(feature = "client")]
mod avatars;

#[derive(Clone, Copy)]
struct Band {
    background: Rgba,
    foreground: Rgba,
}

impl Band {
    #[cfg(feature = "client")]
    fn new(color: u32) -> Self {
        // 只在新留言入列时计算一次。用线性 sRGB 亮度比较黑、白文字的对比度。
        fn linear(value: f32) -> f32 {
            if value <= 0.04045 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        }
        let background = gpui::rgb(color);
        let y = 0.2126 * linear(background.r)
            + 0.7152 * linear(background.g)
            + 0.0722 * linear(background.b);
        let black = (y + 0.05) / 0.05;
        let white = 1.05 / (y + 0.05);
        Self {
            background,
            foreground: gpui::rgb(if black >= white { 0 } else { 0xffffff }),
        }
    }

    fn apply(self, row: Div, p: Palette) -> Div {
        if p.high_contrast {
            row.bg(p.background).text_color(p.text)
        } else {
            row.bg(self.background).text_color(self.foreground)
        }
    }
}

#[cfg(feature = "client")]
fn sent_at(seconds: u64) -> SharedString {
    use windows::Win32::{
        Foundation::{FILETIME, SYSTEMTIME},
        System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTimeEx},
    };

    // Windows FILETIME 从 1601-01-01 起以 100 ns 计数。使用发送当日的本地时区规则。
    let local = seconds
        .checked_add(11_644_473_600)
        .and_then(|s| s.checked_mul(10_000_000))
        .and_then(|ticks| {
            let file = FILETIME {
                dwLowDateTime: ticks as u32,
                dwHighDateTime: (ticks >> 32) as u32,
            };
            let mut utc = SYSTEMTIME::default();
            let mut local = SYSTEMTIME::default();
            // SAFETY: 输入输出分别是本调用独占的栈变量。None 使用当前 Windows 时区。
            unsafe {
                FileTimeToSystemTime(&file, &mut utc).ok()?;
                SystemTimeToTzSpecificLocalTimeEx(None, &utc, &mut local).ok()?;
            }
            Some(local)
        });
    if let Some(t) = local {
        format!("{:02}:{:02}:{:02}", t.wHour, t.wMinute, t.wSecond).into()
    } else {
        let time = seconds % 86_400;
        format!(
            "UTC {:02}:{:02}:{:02}",
            time / 3600,
            time / 60 % 60,
            time % 60
        )
        .into()
    }
}

fn countdown(left: u64) -> SharedString {
    left.to_string().into()
}

struct Entry {
    // 房间内的临时卡片标识。无 ID 的快照补上平台 ID 后仍可命中原卡片。
    key: u64,
    #[cfg(feature = "client")]
    id: Option<u64>,
    #[cfg(feature = "client")]
    pinned_id: Option<String>,
    #[cfg(feature = "client")]
    start: u64,
    #[cfg(feature = "client")]
    avatar: Option<simple_live_chat::NoticeAvatar>,
    end: Option<u64>,
    user: SharedString,
    price: SharedString,
    sent: SharedString,
    remaining: Option<SharedString>,
    text: SharedString,
    header: Band,
    body: Band,
}

#[derive(Default)]
pub(in crate::room) struct Notices {
    pub(in crate::room) enabled: bool,
    pub(in crate::room) expire: bool,
    status: Option<&'static str>,
    entries: Vec<Entry>,
    #[cfg(feature = "client")]
    serial: u64,
    pub(super) scroll: ScrollHandle,
    heading: std::cell::OnceCell<SharedString>,
    #[cfg(feature = "client")]
    avatars: avatars::Avatars,
    now: Option<u64>,
    countdown_at: Option<u64>,
}

fn unix_time() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

impl Notices {
    pub(in crate::room) fn len(&self) -> usize {
        self.entries.len()
    }

    pub(in crate::room) fn heading(&self) -> SharedString {
        self.heading
            .get_or_init(|| match self.len() {
                0 => "醒目留言".into(),
                n => format!("醒目留言 ({n})").into(),
            })
            .clone()
    }

    pub(super) fn toggle(&mut self) {
        if self.enabled {
            self.expire = !self.expire;
            self.tick(unix_time());
        }
    }

    fn tick(&mut self, now: u64) -> bool {
        self.tick_at(now, true)
    }

    fn tick_at(&mut self, now: u64, shown: bool) -> bool {
        let stamp = self.expire.then_some(now);
        let refresh = (shown || !self.expire) && self.countdown_at != stamp;
        if self.now == stamp && !refresh {
            return false;
        }
        self.now = stamp;
        let before = self.len();
        if self.expire {
            self.entries.retain(|e| e.end.is_none_or(|end| end > now));
        }
        if before != self.len() {
            self.heading.take();
            #[cfg(feature = "client")]
            {
                self.avatars.changed = true;
            }
        }
        // 不可见时仍移除到期留言，但无需每秒格式化全部倒计时。
        // 恢复显示的第一次轮询即同步，包含同一秒内再次打开的情况。
        if refresh {
            self.countdown_at = stamp;
            for entry in &mut self.entries {
                entry.remaining = stamp
                    .zip(entry.end)
                    .map(|(t, end)| countdown(end.saturating_sub(t)));
            }
        }
        before != self.len() || (refresh && shown)
    }

    pub(in crate::room) fn key(&self, index: usize) -> Option<u64> {
        self.entries.get(index).map(|e| e.key)
    }

    pub(in crate::room) fn index(&self, key: u64) -> Option<usize> {
        self.entries.iter().position(|e| e.key == key)
    }

    pub(in crate::room) fn content(&self, key: u64) -> Option<(SharedString, SharedString)> {
        let item = self.entries.get(self.index(key)?)?;
        Some((item.user.clone(), item.text.clone()))
    }

    pub(in crate::room) fn child_index(&self, index: usize) -> usize {
        index + usize::from(self.status.is_some())
    }

    pub(in crate::room) fn list(
        &self,
        p: Palette,
        owner: WeakEntity<Panel>,
        focus: Option<u64>,
        _frame: &mut super::AvatarFrame<'_>,
    ) -> Stateful<Div> {
        let mut pane = div()
            .id("super-chat")
            .size_full()
            .overflow_y_scroll()
            .p(px(8.));
        if let Some(note) = self.status.or_else(|| {
            self.entries.is_empty().then_some(if self.enabled {
                "当前没有醒目留言"
            } else {
                "当前播放源不支持醒目留言"
            })
        }) {
            pane = pane.child(div().p(px(4.)).text_color(p.dim).child(note));
        }
        pane.children(self.entries.iter().map(|item| {
            let key = item.key;
            let owner = owner.clone();
            let dim = if p.high_contrast {
                p.text
            } else {
                item.header.foreground.alpha(0.72)
            };
            // 对应原版 Grid。金额与时间分列，只有容纳不下的极窄侧栏才折行。
            let header = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(4.))
                .px(px(8.))
                .py(px(8.))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(48.))
                        .child(
                            div()
                                .truncate()
                                .text_size(px(14.))
                                .line_height(px(18.))
                                .child(item.user.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .line_height(px(16.))
                                .text_color(dim)
                                .child(item.price.clone()),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .text_color(dim)
                        .text_size(px(12.))
                        .child(item.remaining.as_ref().unwrap_or(&item.sent).clone()),
                );
            #[cfg(feature = "client")]
            let header = self.avatars.header(item, header, p, _frame);
            let body = div()
                .p(px(8.))
                .whitespace_normal()
                .text_size(px(14.))
                .line_height(px(21.))
                .when(p.high_contrast, |el| el.border_t_1().border_color(p.line))
                .child(item.text.clone());
            div()
                .id(("notice", key))
                .role(Role::Button)
                .aria_label(item.user.clone())
                .aria_description(item.text.clone())
                .cursor_pointer()
                .w_full()
                .min_w_0()
                .rounded(px(4.))
                .overflow_hidden()
                .mb(px(8.))
                .border_2()
                .border_color(if p.high_contrast { p.line } else { rgba(0) })
                .hover(|el| el.border_color(p.accent))
                .when(focus == Some(key), |el| {
                    el.aria_active_descendant().border_color(p.accent)
                })
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    let _ = owner.update(cx, |_, cx| cx.emit(Action::Panel(Choice::Notice(key))));
                })
                .child(item.header.apply(header, p))
                .child(item.body.apply(body, p))
        }))
    }
}

#[cfg(feature = "client")]
impl Notices {
    pub(in crate::room) fn begin(&mut self) {
        self.enabled = true;
        self.status = Some("正在加载进房前的留言…");
    }

    pub(in crate::room) fn complete(
        &mut self,
        result: Result<Vec<Message>, simple_live_chat::Error>,
    ) {
        match result {
            Ok(events) => {
                self.status = None;
                self.receive(events);
            }
            Err(_) => self.status = Some("暂时无法加载进房前的留言"),
        }
    }

    // 复用房间已有的互动轮询。仅倒计时显示或留言数变化时通知视图。
    pub(in crate::room) fn advance(&mut self, visible: bool) -> bool {
        if !self.expire || self.entries.is_empty() {
            return false;
        }
        let now = unix_time();
        self.tick_at(now, visible)
    }

    pub(in crate::room) fn receive(&mut self, events: Vec<Message>) {
        if !events.is_empty() {
            self.merge(events, unix_time());
        }
    }

    fn merge_pinned(&mut self, card: simple_live_chat::PinnedMessage, now: u64) {
        if self.expire && card.end_time.is_some_and(|end| end <= now) {
            return;
        }
        let remaining = self
            .expire
            .then_some(now)
            .zip(card.end_time)
            .map(|(now, end)| countdown(end - now));
        let price = card.amount.price_label().unwrap_or_default().into();
        if let Some(id) = &card.id
            && let Some(entry) = self
                .entries
                .iter_mut()
                .find(|entry| entry.pinned_id.as_ref() == Some(id))
        {
            if !card.placeholder {
                entry.user = card.user.into();
                entry.text = card.text.into();
                entry.price = price;
                entry.end = card.end_time;
                entry.remaining = remaining;
            }
            return;
        }
        let index = self
            .entries
            .partition_point(|entry| entry.start > card.display_from);
        if index >= 60 {
            return;
        }
        self.serial += 1;
        self.entries.insert(
            index,
            Entry {
                key: self.serial,
                id: None,
                pinned_id: card.id,
                avatar: None,
                start: card.display_from,
                end: card.end_time,
                user: card.user.into(),
                price,
                sent: SharedString::default(),
                remaining,
                text: card.text.into(),
                header: Band::new(card.color),
                body: Band::new(card.bottom_color),
            },
        );
        self.entries.truncate(60);
        self.heading.take();
    }

    fn merge(&mut self, events: Vec<Message>, now: u64) {
        self.tick(now);
        for message in events {
            if let Message::Pinned(card) = message {
                self.merge_pinned(card, now);
                continue;
            }
            let Message::SuperChat {
                id,
                avatar,
                user,
                text,
                price,
                start_time,
                end_time,
                color,
                bottom_color,
            } = message
            else {
                continue;
            };
            if end_time <= start_time || (self.expire && end_time <= now) {
                continue;
            }
            let amount = format!("¥{price}");
            if let Some(found) = self.entries.iter_mut().find(|e| match (e.id, id) {
                (Some(a), Some(b)) => a == b,
                _ => {
                    e.start == start_time
                        && e.end == Some(end_time)
                        && e.user.as_str() == user
                        && e.price.as_str() == amount
                        && e.text.as_str() == text
                }
            }) {
                // 无 ID 快照命中后补齐 ID，避免合并后续同秒同文的不同留言。
                found.id = found.id.or(id);
                if found.avatar.is_none() && avatar.is_some() {
                    found.avatar = avatar;
                    self.avatars.changed = true;
                }
                continue;
            }
            let index = self.entries.partition_point(|e| e.start > start_time);
            if index < 60 {
                self.serial += 1;
                self.avatars.changed = true;
                if self.len() == 60 {
                    self.entries.pop();
                } else {
                    self.heading.take();
                }
                self.entries.insert(
                    index,
                    Entry {
                        key: self.serial,
                        id,
                        avatar,
                        start: start_time,
                        pinned_id: None,
                        end: Some(end_time),
                        user: user.into(),
                        price: amount.into(),
                        sent: sent_at(start_time),
                        remaining: self.expire.then(|| countdown(end_time - now)),
                        text: text.into(),
                        header: Band::new(color),
                        body: Band::new(bottom_color),
                    },
                );
            }
        }
    }
}

#[cfg(all(test, feature = "client"))]
mod tests {
    use super::*;

    fn row(id: Option<u64>, start: u64) -> Message {
        Message::SuperChat {
            id,
            avatar: None,
            start_time: start,
            end_time: start + 60,
            price: 30,
            user: "甲".into(),
            text: "内容".into(),
            color: 0xfff1bf,
            bottom_color: 0x185198,
        }
    }

    #[test]
    fn pinned_cards_update_in_place_and_untimed_history_has_no_countdown() {
        use simple_live_chat::{PinnedAmount, PinnedMessage};
        let mut list = Notices {
            expire: true,
            ..Default::default()
        };
        let mut card = PinnedMessage {
            id: Some("007".into()),
            user: "访客".into(),
            text: "语音".into(),
            amount: PinnedAmount::DouyuCents(None),
            placeholder: true,
            display_from: 100,
            end_time: None,
            color: 0xaabbcc,
            bottom_color: 0x123456,
        };
        list.merge(vec![Message::Pinned(card.clone())], 100);
        let key = list.key(0).unwrap();
        assert!(list.entries[0].price.is_empty() && list.entries[0].remaining.is_none());
        card.placeholder = false;
        card.text = "正文".into();
        card.amount = PinnedAmount::DouyuCents(Some(125));
        list.merge(vec![Message::Pinned(card.clone())], 101);
        assert_eq!(list.content(key).unwrap().1.as_ref(), "正文");
        assert_eq!(list.entries[0].price.as_ref(), "¥1.25");
        card.id = Some("7".into());
        card.amount = PinnedAmount::HuyaHundredths(Some(150));
        card.end_time = Some(125);
        list.merge(vec![Message::Pinned(card)], 105);
        assert_eq!(list.len(), 2);
        assert_eq!(list.entries[0].price.as_ref(), "1.5虎牙币");
        assert!(list.tick_at(125, false));
        assert_eq!(list.key(0), Some(key));
        assert!(list.entries[0].remaining.is_none());
    }

    #[test]
    fn header_and_body_choose_their_own_text_color() {
        let mut list = Notices::default();
        list.merge(vec![row(None, 100)], 111);
        let item = &list.entries[0];
        assert_eq!(item.header.background, gpui::rgb(0xfff1bf));
        assert_eq!(item.header.foreground, gpui::rgb(0));
        assert_eq!(item.body.background, gpui::rgb(0x185198));
        assert_eq!(item.body.foreground, gpui::rgb(0xffffff));
        // 同等 sRGB 数值下，绿色的相对亮度远高于蓝色。
        assert_eq!(Band::new(0x00ff00).foreground, gpui::rgb(0));
        assert_eq!(Band::new(0x0000ff).foreground, gpui::rgb(0xffffff));
    }

    #[test]
    fn switching_retention_restores_the_cached_local_time() {
        let mut list = Notices::default();
        let start = 1_700_000_000;
        list.merge(vec![row(Some(1), start)], start);
        let sent = list.entries[0].sent.clone();
        assert_eq!(sent.len(), 8);
        assert!(sent.ends_with(":20"));
        assert!(list.entries[0].remaining.is_none());
        list.expire = true;
        list.tick(start);
        assert_eq!(list.entries[0].remaining.as_deref(), Some("60"));
        list.tick(start + 55);
        assert_eq!(list.entries[0].remaining.as_deref(), Some("5"));
        list.expire = false;
        list.tick(start + 55);
        assert!(list.entries[0].remaining.is_none());
        assert_eq!(list.entries[0].sent, sent);
        assert!(sent_at(u64::MAX).starts_with("UTC "));
    }

    #[test]
    fn snapshot_after_push_does_not_duplicate_or_displace_newer_rows() {
        let mut list = Notices::default();
        list.begin();
        list.receive(vec![row(Some(4), 100), row(None, 99)]);
        list.complete(Ok(vec![
            row(Some(3), 99),
            row(Some(4), 100),
            row(Some(2), 99),
        ]));
        assert_eq!(list.len(), 3);
        assert_eq!(list.entries[0].id, Some(4));
        assert!(list.entries.iter().all(|e| e.id.is_some()));
        list.complete(Err(simple_live_chat::Error::Denied));
        assert!(list.status.is_some());
        assert_eq!(list.len(), 3);
    }

    #[test]
    fn hidden_countdowns_skip_layout_updates_but_still_expire() {
        let mut list = Notices {
            expire: true,
            ..Default::default()
        };
        list.merge(vec![row(Some(1), 100), row(Some(2), 110)], 111);
        assert_eq!(list.entries[0].remaining.as_deref(), Some("59"));
        assert!(!list.tick_at(143, false));
        assert_eq!(list.entries[0].remaining.as_deref(), Some("59"));
        assert!(list.tick_at(160, false));
        assert_eq!(list.len(), 1);
        assert!(!list.tick_at(160, false));
        assert!(list.tick_at(160, true));
        assert_eq!(list.entries[0].remaining.as_deref(), Some("10"));
        assert!(!list.tick_at(160, true));
    }

    #[test]
    fn paid_heading_tracks_insert_deduplication_expiration_and_removal() {
        let mut list = Notices::default();
        assert_eq!(list.heading().as_ref(), "醒目留言");
        list.merge(vec![row(Some(1), 100), row(Some(1), 100)], 100);
        assert_eq!(list.heading().as_ref(), "醒目留言 (1)");
        list.merge(vec![row(Some(2), 101)], 101);
        assert_eq!(list.heading().as_ref(), "醒目留言 (2)");
        list.expire = true;
        assert!(list.tick(160));
        assert_eq!(list.heading().as_ref(), "醒目留言 (1)");
        assert!(list.tick(161));
        assert_eq!(list.heading().as_ref(), "醒目留言");
    }

    #[test]
    fn expiration_respects_retention_and_exact_boundary() {
        let mut list = Notices::default();
        list.merge(vec![row(None, 100), row(None, 101)], 160);
        assert_eq!(list.len(), 2);
        list.expire = true;
        assert!(list.tick(160));
        assert_eq!(list.len(), 1);
        list.merge(vec![row(None, 100)], 161);
        assert_eq!(list.len(), 0);
    }

    #[test]
    fn local_card_key_survives_snapshot_and_prepend_without_using_a_server_id() {
        let mut list = Notices::default();
        list.begin();
        list.merge(vec![row(None, 100)], 101);
        let key = list.key(0).unwrap();
        assert_eq!(list.child_index(0), 1);
        list.complete(Ok(vec![row(Some(504), 100), row(Some(505), 102)]));
        assert_eq!(list.index(key), Some(1));
        assert_eq!(list.child_index(1), 1);
        assert_eq!(list.entries[1].id, Some(504));
        assert_ne!(list.key(0), Some(key));
        assert_eq!(list.content(key).unwrap().0.as_ref(), "甲");
    }

    #[test]
    fn reading_retains_only_opened_text_after_expiry_and_ignores_late_clicks() {
        let mut list = Notices {
            expire: true,
            ..Default::default()
        };
        let mut first = row(Some(7), 100);
        if let Message::SuperChat { text, .. } = &mut first {
            *text = "测试长句🌅\n第二行".to_owned();
        }
        list.merge(vec![first], 100);
        let key = list.key(0).unwrap();
        let (_, opened) = list.content(key).unwrap();
        list.merge(vec![row(Some(8), 160)], 160);
        assert!(list.content(key).is_none());
        assert_eq!(opened.as_ref(), "测试长句🌅\n第二行");
        assert_eq!(
            list.content(list.key(0).unwrap()).unwrap().1.as_ref(),
            "内容"
        );
        assert_eq!(list.entries[0].remaining.as_deref(), Some("60"));
    }

    #[test]
    fn newest_sixty_survive_late_snapshot() {
        let mut list = Notices::default();
        list.merge((1..=100).map(|i| row(Some(i), i)).collect(), 100);
        list.merge(vec![row(None, 10)], 101);
        assert_eq!(list.len(), 60);
        assert_eq!(list.entries[59].start, 41);
    }
}
