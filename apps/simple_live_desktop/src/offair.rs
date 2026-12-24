//! 未开播时补取详情。直播预览只展示站点已返回的资料，不创建播放器和观看记录。
use super::*;
use crate::actions::Action;
use gpui::{Div, FontWeight, KeyDownEvent, div};
use simple_live_sites::{LiveSite, Room, SiteError};

mod guest;
use guest::Guest;
pub(super) use guest::Transcript;

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Command {
    Retry,
    Follow,
    Chat,
    Browser,
    Back,
}

const BUTTONS: [Command; 4] = [
    Command::Retry,
    Command::Follow,
    Command::Browser,
    Command::Back,
];
const PREVIEW_BUTTONS: [Command; 5] = [
    Command::Retry,
    Command::Follow,
    Command::Chat,
    Command::Browser,
    Command::Back,
];

pub(super) struct Details {
    site: usize,
    room: Room,
    favorite: bool,
    selected: Command,
    announced: bool,
    guest: Option<Guest>,
}

// 只向显式启动的短测报告有限状态，不输出站点响应和房间信息。
pub(super) fn marker(event: &'static str) {
    if std::env::var_os("SIMPLE_LIVE_DESKTOP_CHECK_OFFAIR").is_some() {
        println!("{event}");
    }
}

fn check(stop: &AtomicBool) -> anyhow::Result<()> {
    anyhow::ensure!(!stop.load(Ordering::Acquire), SiteError::Cancelled);
    Ok(())
}

pub(super) fn lookup(
    db: &Database,
    site: usize,
    id: &str,
    service: &dyn LiveSite,
    stop: &AtomicBool,
) -> anyhow::Result<Resolution> {
    check(stop)?;
    let room = service.room_detail(id, stop)?;
    details(db, site, room, false, stop)
}

pub(super) fn preview_fixture(
    db: &Database,
    site: usize,
    stop: &AtomicBool,
) -> anyhow::Result<Resolution> {
    preview(
        db,
        site,
        Room {
            site: "douyu".into(),
            id: "321".into(),
            live: true,
            title: "离线测试直播间".into(),
            anchor: "模拟主播".into(),
            online: 888,
            ..Default::default()
        },
        stop,
    )
}

pub(super) fn preview(
    db: &Database,
    site: usize,
    room: Room,
    stop: &AtomicBool,
) -> anyhow::Result<Resolution> {
    anyhow::ensure!(
        room.site == "douyu"
            && room.live
            && !room.id.starts_with('0')
            && room.id.bytes().all(|c| c.is_ascii_digit())
            && room.id.parse::<u64>().is_ok(),
        SiteError::Malformed
    );
    details(db, site, room, true, stop)
}

fn details(
    db: &Database,
    site: usize,
    room: Room,
    browse: bool,
    stop: &AtomicBool,
) -> anyhow::Result<Resolution> {
    check(stop)?;
    // 短号和分享链接可指向另一规范房间号。关注、刷新和浏览器均用站点确认后的 ID。
    anyhow::ensure!(
        platform(&room.site) == Some(site) && valid_room(&room.id),
        SiteError::Malformed
    );
    let store = db.lock().map_err(|_| anyhow::anyhow!("本地数据库不可用"))?;
    check(stop)?;
    let favorite = store
        .is_favorite(&room.site, &room.id)
        .map_err(|_| anyhow::anyhow!("读取关注状态失败，请重试"))?;
    let guest = browse.then(|| Guest::new(store.player_defaults().ok()));
    check(stop)?;
    Ok(Resolution::OffAir(Box::new(Details {
        site,
        room,
        favorite,
        selected: Command::Retry,
        announced: false,
        guest,
    })))
}

impl Details {
    fn saved(&self) -> simple_live_store::Room {
        let r = &self.room;
        simple_live_store::Room {
            site: r.site.clone(),
            id: r.id.clone(),
            anchor: r.anchor.clone(),
            title: r.title.clone(),
            avatar: r.avatar.clone(),
            cover: r.cover.clone(),
        }
    }

    fn step(&mut self, backwards: bool) {
        let buttons: &[Command] = if self.guest.is_some() {
            &PREVIEW_BUTTONS
        } else {
            &BUTTONS
        };
        let i = buttons
            .iter()
            .position(|&c| c == self.selected)
            .unwrap_or(0);
        let delta = if backwards { buttons.len() - 1 } else { 1 };
        self.selected = buttons[(i + delta) % buttons.len()];
    }
}

fn save(db: &Database, room: &simple_live_store::Room, enable: bool, stop: &AtomicBool) -> bool {
    // 离开时取消尚在等待数据库锁的请求。已提交的修改由返回后的列表刷新反映。
    db.lock().is_ok_and(|store| {
        !stop.load(Ordering::Acquire) && store.set_favorite(room, enable).is_ok()
    })
}

impl Home {
    pub(super) fn offair_command(&mut self, command: Command, cx: &mut Context<Self>) {
        let Some(detail) = self.offair.as_mut() else {
            return;
        };
        detail.selected = command;
        match command {
            Command::Back => {
                self.resolving.cancel();
                self.preview_list = None;
                self.offair = None;
                self.notice = None;
                marker("offair_back");
                self.resume_catalog(cx);
                if self.page == Page::Favorites {
                    self.refresh(cx);
                }
            }
            Command::Browser => {
                if !self.offline {
                    cx.open_url(&web(detail.site, &detail.room.id));
                }
            }
            _ if self.resolving.busy() => {}
            Command::Chat => {
                if let Some(guest) = detail.guest.as_mut().filter(|g| g.enabled()) {
                    self.notice = None;
                    guest.toggle(&detail.room.id, self.offline, cx);
                    self.preview_list = guest.showing().then(|| Transcript::new(self.offline, cx));
                }
            }
            Command::Retry => {
                if let Some(guest) = detail.guest.as_mut() {
                    self.preview_list = None;
                    guest.invalidate();
                }
                let (site, id) = (detail.site, detail.room.id.clone());
                self.play(site, id, cx);
            }
            Command::Follow => {
                let room = detail.saved();
                let enable = !detail.favorite;
                let db = self.db.clone();
                let token = self.resolving.begin();
                let stop = token.clone();
                self.notice = Some("正在保存关注状态…".into());
                cx.spawn(async move |this, cx| {
                    let ok = cx
                        .background_executor()
                        .spawn(async move { save(&db, &room, enable, &stop) })
                        .await;
                    let _ = this.update(cx, |h, cx| {
                        if !h.resolving.finish(&token) {
                            return;
                        }
                        let Some(detail) = h.offair.as_mut() else {
                            return;
                        };
                        h.notice = Some(
                            if ok {
                                detail.favorite = enable;
                                if enable {
                                    marker("offair_followed");
                                    "已关注"
                                } else {
                                    marker("offair_unfollowed");
                                    "已取消关注"
                                }
                            } else {
                                marker("offair_save_failed");
                                "保存失败，关注状态未更改"
                            }
                            .into(),
                        );
                        if ok {
                            h.schedule_auto_sync(cx);
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
        }
        cx.notify();
    }

    pub(super) fn offair_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(detail) = self.offair.as_mut() else {
            return;
        };
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;
        if let Some(list) = self.preview_list.as_mut()
            && list.key(key)
        {
            cx.stop_propagation();
            cx.notify();
            return;
        }
        let command = match key {
            "escape" => Command::Back,
            "[" if cfg!(target_os = "macos") && mods.platform && !event.is_held => Command::Back,
            "f5" if !event.is_held => Command::Retry,
            "r" if mods.secondary(cx) && !event.is_held => Command::Retry,
            "enter" | "space" if !event.is_held => detail.selected,
            "tab" | "left" | "right" => {
                detail.step(key == "left" || (key == "tab" && mods.shift));
                cx.stop_propagation();
                cx.notify();
                return;
            }
            _ => return,
        };
        cx.stop_propagation();
        self.handle(Action::OffAir(command), window, cx);
    }

    pub(super) fn offair_view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let detail = self.offair.as_mut().unwrap();
        if !detail.announced {
            marker(if detail.guest.is_some() {
                if detail.favorite {
                    "preview_ready favorite=true"
                } else {
                    "preview_ready favorite=false"
                }
            } else if detail.room.live {
                "offair_live"
            } else if detail.favorite {
                "offair_ready favorite=true"
            } else {
                "offair_ready favorite=false"
            });
            detail.announced = true;
        }
        if let Some(guest) = detail.guest.as_ref()
            && let Some(list) = self.preview_list.as_mut()
        {
            list.sync(guest);
        }
        let detail = self.offair.as_ref().unwrap();
        let p = self.palette;
        let room = &detail.room;
        // 接近最小高度时优先留出阅读空间，按钮尺寸和互动字号不变。
        let compact = window.viewport_size().height < px(440.);
        let portrait = if compact { 44. } else { 60. };
        let photo = self
            .covers
            .as_mut()
            .and_then(|c| c.cover(&room.avatar, [portrait; 2], window, cx));
        let anchor = if room.anchor.is_empty() {
            "直播间"
        } else {
            &room.anchor
        };
        let caption = format!("{}  ·  房间号 {}", SITES[detail.site].1, room.id);
        // 两次查站点之间可能刚好开播。等待用户主动刷新，不擅自发起第三次请求。
        let preview = detail.guest.as_ref();
        let status = if preview.is_some_and(Guest::stale) {
            "状态待刷新".into()
        } else if preview.is_some() && room.online > 0 {
            format!("直播中 · {}", heat(room.online))
        } else if preview.is_some() {
            "直播中".into()
        } else if room.live {
            "可能已开播".into()
        } else {
            "暂未开播".into()
        };
        let tip = match (preview, &self.notice) {
            (Some(guest), _) if guest.showing() && !self.resolving.busy() => guest.status(),
            (_, Some(notice)) => notice.clone(),
            (Some(guest), None) => guest.status(),
            _ => String::new(),
        };
        let button = |id, label, command| {
            let selected = command == detail.selected;
            self.button(id, label, Action::OffAir(command), cx)
                .border_1()
                .when(preview.is_some(), |el| el.px(px(6.)))
                .border_color(if selected { p.accent } else { p.line })
                .when(selected, |el| el.aria_active_descendant())
                .when(command == Command::Retry, |el| {
                    el.bg(p.selected)
                        .text_color(p.accent)
                        .aria_keyshortcuts("F5")
                })
                .when(command == Command::Back, |el| {
                    el.aria_keyshortcuts("Escape")
                })
                .when(
                    self.resolving.busy()
                        && matches!(command, Command::Follow | Command::Retry | Command::Chat)
                        || self.offline && command == Command::Browser
                        || command == Command::Chat && preview.is_some_and(|g| !g.enabled()),
                    |el| el.opacity(0.55),
                )
                .child(label)
        };
        div()
            .track_focus(&self.focus)
            .size_full()
            .font_family(simple_live_fluent::UI_FONT)
            .text_size(px(14.))
            .text_color(p.text)
            // 父级已根据 DWM 返回值设置系统材质或实色回退。
            .flex()
            .items_center()
            .justify_center()
            .p(px(if compact { 8. } else { 16. }))
            .on_key_down(cx.listener(Self::offair_key))
            .child(
                div()
                    .w_full()
                    .max_w(px(620.))
                    .max_h_full()
                    .flex()
                    .flex_col()
                    .p(px(if compact { 10. } else { 18. }))
                    .gap(px(if compact { 6. } else { 14. }))
                    .bg(p.surface)
                    .rounded(px(10.))
                    .border_1()
                    .border_color(p.line)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .flex_shrink_0()
                            .child(covers::paint(
                                div()
                                    .size(px(portrait))
                                    .bg(p.background)
                                    .overflow_hidden()
                                    .rounded_full()
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .justify_center(),
                                photo,
                                &self.icons[detail.site],
                                covers::Shape::Avatar(32.),
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(18.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(anchor.to_owned()),
                                    )
                                    .child(div().truncate().text_color(p.dim).child(caption)),
                            )
                            .child(
                                div()
                                    .rounded(px(5.))
                                    .px(px(8.))
                                    .py(px(4.))
                                    .bg(p.background)
                                    .text_color(p.dim)
                                    .child(status),
                            ),
                    )
                    .child(
                        div()
                            .id("offair-text")
                            .min_h_0()
                            .when(self.preview_list.is_none(), |el| {
                                el.max_h(px(200.)).overflow_y_scroll()
                            })
                            .when(self.preview_list.is_some(), |el| {
                                el.flex().flex_col().h(px(260.)).overflow_hidden()
                            })
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .when(self.preview_list.is_some(), |el| {
                                        el.flex_none().truncate()
                                    })
                                    .child(room.title.clone()),
                            )
                            .when_some(self.preview_list.as_ref(), |el, list| {
                                el.child(list.view(self, cx))
                            })
                            .when(
                                !room.introduction.is_empty()
                                    && !preview.is_some_and(Guest::showing),
                                |el| {
                                    el.child(
                                        div()
                                            .mt(px(6.))
                                            .text_color(p.dim)
                                            .child(room.introduction.clone()),
                                    )
                                },
                            ),
                    )
                    .when(!tip.is_empty(), |el| {
                        el.child(div().flex_shrink_0().text_color(p.dim).child(tip))
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_shrink_0()
                            .gap(px(8.))
                            .child(button(
                                "retry",
                                if preview.is_some() {
                                    "刷新"
                                } else {
                                    "刷新并播放"
                                },
                                Command::Retry,
                            ))
                            .child(button(
                                "follow",
                                if detail.favorite {
                                    "取消关注"
                                } else {
                                    "关注主播"
                                },
                                Command::Follow,
                            ))
                            .when_some(preview, |el, guest| {
                                el.child(button("chat", guest.label(), Command::Chat))
                            })
                            .child(button("browser", "打开原站", Command::Browser))
                            .child(div().flex_1())
                            .child(button("back", "返回", Command::Back)),
                    ),
            )
    }
}
