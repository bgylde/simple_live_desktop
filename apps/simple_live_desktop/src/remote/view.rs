//! 同步页复用桌面 Fluent 按钮、输入框和列表预览。
use super::*;
use gpui::{Div, Stateful, canvas, div, fill, point, rgb};
use qrcode::Color;
use simple_live_fluent::glyph;

impl Home {
    pub(crate) fn center_sync(&self) -> bool {
        self.sync_mode() == Mode::Room && self.remote.room.is_none()
    }

    fn sync_button(&self, name: &'static str, op: Command, cx: &Context<Self>) -> Stateful<Div> {
        self.button(name, name, Action::Remote(op), cx)
            .bg(self.palette.surface)
            .border_1()
            .border_color(if self.navigation.matches(&Action::Remote(op)) {
                self.palette.accent
            } else {
                self.palette.line
            })
    }

    fn sync_landing(&self, compact: bool, cx: &Context<Self>) -> Div {
        let p = self.palette;
        let r = &self.remote;
        let tile = |join, icon, label: &'static str, detail| {
            // 离线时保留布局，但不登记点击、读屏激活或键盘命令。
            let card = if self.offline {
                div()
                    .id(label)
                    .role(gpui::Role::Label)
                    .aria_label(label)
                    .aria_description("离线不可用")
                    .flex()
                    .flex_none()
                    .rounded(px(4.))
                    .bg(p.surface)
                    .border_1()
                    .border_color(p.line)
                    .text_color(p.dim)
            } else {
                self.sync_button(label, Command::Connect(join), cx)
            };
            card.flex_col()
                .items_start()
                .justify_start()
                .p(px(if compact { 12. } else { 24. }))
                .w(px(180.))
                .h(px(if compact { 110. } else { 162. }))
                .gap_0()
                .child(glyph(icon, if compact { 26. } else { 36. }))
                .child(
                    div()
                        .mt(px(if compact { 8. } else { 24. }))
                        .text_size(px(18.))
                        .line_height(px(26.))
                        .child(label),
                )
                .child(
                    div()
                        .text_size(px(14.))
                        .line_height(px(22.))
                        .text_color(p.dim)
                        .child(detail),
                )
        };
        let panel = div()
            .flex()
            .flex_col()
            .w_full()
            .max_w(px(384.))
            .child(
                div()
                    .text_size(px(24.))
                    .line_height(px(34.))
                    .child("数据同步"),
            )
            .child(
                div()
                    .mb(px(12.))
                    .text_size(px(14.))
                    .text_color(p.dim)
                    .child("可以通过此功能与Simple Live等其他平台同步数据"),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(24.))
                    .child(tile(false, "\u{e836}", "创建房间", "创建一个新的房间"))
                    .child(tile(true, "\u{ea6c}", "加入房间", "加入一个现有房间")),
            )
            .child(
                div()
                    .mt(px(12.))
                    .h(px(32.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .when(self.offline, |e| e.text_color(p.dim).child("离线模式"))
                    .when(!self.offline, |e| {
                        e.child(
                            self.button(
                                "sync-address",
                                "服务地址",
                                Action::Remote(Command::Edit(Field::Url)),
                                cx,
                            )
                            .child(glyph("\u{e713}", 14.))
                            .child("服务地址"),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(p.dim)
                                .child(r.url.clone()),
                        )
                    }),
            )
            .child(self.sync_notice(cx));
        div()
            .w_full()
            .flex()
            .justify_center()
            .py(px(if compact { 4. } else { 12. }))
            .child(panel)
    }

    fn sync_connecting(&self, cx: &Context<Self>) -> Div {
        let spin = simple_live_fluent::progress_ring("sync-wait", self.palette.accent, 32.);
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(12.))
            .child(spin)
            .child("连接中…")
            .child(
                self.sync_button("取消", Command::Disconnect, cx)
                    .child("取消"),
            )
    }

    fn sync_notice(&self, cx: &Context<Self>) -> Div {
        let mut root = div();
        if !self.remote.note.is_empty() {
            root = root.child(
                div()
                    .my(px(8.))
                    .text_color(self.palette.accent)
                    .child(self.remote.note.clone()),
            );
        }
        if let Some((list, ..)) = self.remote.inbox {
            let label = match list {
                List::History => "预览收到的历史",
                List::Favorites => "预览收到的关注",
                List::Keywords => "预览收到的屏蔽词",
            };
            root = root.child(
                div()
                    .flex()
                    .gap(px(8.))
                    .my(px(8.))
                    .child(self.sync_button(label, Command::Receive, cx).child(label))
                    .child(self.sync_button("忽略", Command::Decline, cx).child("忽略")),
            );
        }
        root
    }

    fn room_details(&self, room: &str, cx: &Context<Self>) -> Div {
        let p = self.palette;
        let r = &self.remote;
        let row = || div().flex().items_center().flex_wrap().gap(px(8.));
        let card = || {
            row()
                .p(px(12.))
                .rounded(px(4.))
                .bg(p.surface)
                .border_1()
                .border_color(p.line)
        };
        let header = |label| div().mx(px(4.)).my(px(12.)).text_size(px(18.)).child(label);
        let mut body = div()
            .w_full()
            .max_w(px(800.))
            .pb(px(20.))
            .child(
                row()
                    .mb(px(8.))
                    .child(div().flex_1().pl(px(8.)).when_some(r.seconds, |el, n| {
                        el.child(format!("{n} 秒后房间将自动关闭"))
                    }))
                    .child(
                        self.sync_button("断开连接", Command::Disconnect, cx)
                            .child(glyph("\u{f71d}", 14.))
                            .child("断开连接"),
                    ),
            )
            .child(
                card()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(160.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(24.))
                                            .child(room.to_owned()),
                                    )
                                    .child(
                                        self.button(
                                            "copy-code",
                                            "复制连接码",
                                            Action::Remote(Command::Copy),
                                            cx,
                                        )
                                        .px(px(6.))
                                        .child(glyph("\u{e8c8}", 14.)),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(p.dim)
                                    .child("在其他设备输入以上连接码即可连接此设备"),
                            ),
                    )
                    .child(
                        self.sync_button("二维码", Command::Qr, cx)
                            .child(glyph("\u{ed14}", 16.))
                            .child(if r.qr.is_some() {
                                "收起二维码"
                            } else {
                                "二维码"
                            }),
                    ),
            )
            .when_some(r.qr.clone(), |el, code| {
                el.child(
                    div()
                        .mt(px(8.))
                        .flex()
                        .justify_center()
                        .child(room_qr(code)),
                )
            })
            .child(self.sync_notice(cx))
            .child(header("发送数据至其他设备"));
        let mut actions = row();
        for (list, label, icon) in [
            (List::Favorites, "关注列表", "\u{eb51}"),
            (List::History, "历史记录", "\u{e121}"),
            (List::Keywords, "屏蔽关键词", "\u{ea18}"),
        ] {
            actions = actions.child(
                self.sync_button(label, Command::Send(list), cx)
                    .flex_1()
                    .min_w(px(124.))
                    .when(r.users < 2, |e| e.text_color(p.dim))
                    .child(glyph(icon, 14.))
                    .child(label),
            );
        }
        body = body.child(actions).child(header("已连接设备"));
        if let Some(hub) = &r.hub {
            for peer in hub.participants() {
                let caption = peer.version.as_ref().map_or_else(
                    || peer.app.to_owned(),
                    |version| format!("{} - v{version}", peer.app),
                );
                body = body.child(
                    card()
                        .mb(px(4.))
                        .child(
                            div()
                                .flex_1()
                                .child(
                                    row()
                                        .child(
                                            div().text_size(px(20.)).child(peer.short_id.clone()),
                                        )
                                        .when(peer.is_creator, |e| e.child("创建者")),
                                )
                                .child(div().text_size(px(12.)).text_color(p.dim).child(caption)),
                        )
                        .when(peer.is_current, |e| e.child("本机")),
                );
            }
        }
        body
    }

    pub(crate) fn sync_tabs(&self, cx: &Context<Self>) -> Div {
        let p = self.palette;
        let mut tabs = div().flex().flex_wrap().gap(px(8.)).mb(px(12.));
        let items: &[_] = if self.offline {
            &[(Mode::File, "本地文件"), (Mode::Room, "同步房间")]
        } else {
            &[
                (Mode::Room, "同步房间"),
                (Mode::File, "本地文件"),
                (Mode::Dav, "WebDAV"),
            ]
        };
        for &(mode, label) in items {
            tabs = tabs.child(
                self.button(label, label, Action::Remote(Command::Mode(mode)), cx)
                    .aria_selected(self.sync_mode() == mode)
                    .when(self.sync_mode() == mode, |e| {
                        e.relative().child(
                            div()
                                .absolute()
                                .bottom_0()
                                .left(px(10.))
                                .right(px(10.))
                                .h(px(3.))
                                .bg(p.accent)
                                .rounded_full(),
                        )
                    })
                    .child(label),
            );
        }
        tabs
    }

    pub(crate) fn remote_view(&self, window: &Window, cx: &Context<Self>) -> Div {
        let p = self.palette;
        let r = &self.remote;
        let btn = |label, op| self.sync_button(label, op, cx).child(label);
        let group = || div().flex().flex_wrap().items_center().gap(px(8.));
        let mut root = div()
            .w_full()
            .max_w(px(800.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .pb(px(20.));
        let dav = self.sync_mode() == Mode::Dav;
        if !dav && r.field.is_none() && r.confirm.is_none() && r.plan.is_none() && !r.pending.busy()
        {
            if r.hub.is_none() {
                return self.sync_landing(window.viewport_size().height < px(400.), cx);
            }
            if let Some(room) = &r.room {
                return self.room_details(room, cx);
            }
            return self.sync_connecting(cx);
        }
        if !r.note.is_empty() {
            root = root.child(div().text_color(p.accent).child(r.note.clone()));
        }
        if r.pending.busy() {
            return root
                .child(group().child(btn("停止等待", Command::Cancel)))
                .child("已提交的写入可能仍会生效，请重新预览以确认结果。");
        }
        if let Some(field) = r.field {
            let submit = match (field, r.launch) {
                (Field::Url, Some(false)) => "创建房间",
                (Field::Url, Some(true)) => "下一步",
                (Field::Number, _) => "加入房间",
                _ => "确定",
            };
            return root
                .child(if field == Field::Url {
                    "服务地址"
                } else {
                    "同步房间号"
                })
                .child(
                    group()
                        .child(self.search_field(window, cx))
                        .child(btn(submit, Command::Submit))
                        .child(btn("取消", Command::Cancel)),
                );
        }
        if dav && !r.url.is_empty() {
            root = root.child(
                div()
                    .text_size(px(13.))
                    .text_color(p.dim)
                    .child(r.url.clone()),
            );
        }
        if let Some(op) = r.confirm {
            let msg = match op {
                Command::Upload => {
                    let Some(plan) = &r.plan else { return root };
                    let Some(file) = &plan.file else { return root };
                    let label = match plan.list {
                        List::Favorites => "关注",
                        List::History => "观看历史",
                        List::Keywords => "屏蔽词",
                    };
                    if file.remote.bytes().is_none() {
                        format!(
                            "确认在上方地址新建{label}文件，写入预览时的 {} 条记录？",
                            file.local_count
                        )
                    } else {
                        let (Some(count), Some(removed)) = (file.remote_count, file.removals)
                        else {
                            return root;
                        };
                        format!(
                            "用预览时的 {} 条本地{label}替换远端 {count} 条记录？将移除 {removed} 条远端记录（含重复项）。",
                            file.local_count
                        )
                    }
                }
                Command::Send(list) => {
                    let kind = match list {
                        List::Keywords => "屏蔽词表",
                        List::History => "观看历史",
                        List::Favorites => "关注列表",
                    };
                    format!(
                        "确认向当前房间的其他 {} 台设备发送完整{kind}？",
                        r.users.saturating_sub(1)
                    )
                }
                _ => return root,
            };
            return root.child(msg).child(
                group()
                    .child(btn("确认执行", op))
                    .child(btn("取消", Command::Cancel)),
            );
        }
        if let Some(plan) = &r.plan {
            root = root.child(match plan.list {
                List::History => "预览观看历史",
                List::Favorites => "预览关注列表",
                List::Keywords => "预览屏蔽词表",
            });
            let mut bar = group();
            if plan.requested_replace {
                root = root.child("对方请求覆盖。请在本机选择合并方式。");
            }
            if let Some(items) = &plan.incoming {
                root = root.child(exchange::preview_details(items));
                let words = items.keyword_lists().is_some();
                if plan.can_merge(false) {
                    bar = bar.child(btn("仅新增到本地", Command::Merge(false)));
                }
                if plan.can_merge(true) {
                    bar = bar.child(btn(
                        if words {
                            "替换本地词表"
                        } else {
                            "新增并替换本地冲突项"
                        },
                        Command::Merge(true),
                    ));
                }
            } else {
                root = root.child("未找到远端文件");
            }
            if let Some(file) = &plan.file {
                if file.remote_count.is_none() || file.removals.is_none() {
                    root = root.child("远端含未知或不匹配的记录，不能覆盖。");
                } else if file.local_count == 0 {
                    root = root.child("本地列表为空，不上传空列表");
                } else if file.upload_allowed() {
                    bar = bar.child(btn("上传本地列表", Command::Upload));
                } else {
                    root = root.child("远端未提供强 ETag，仅支持读取");
                }
            }
            return root.child(bar.child(btn("取消", Command::Cancel)));
        }
        if r.hub.is_none() {
            root = root.child(group().child(btn("填写服务地址", Command::Edit(Field::Url))));
        }
        if r.url.is_empty() {
            return root;
        }
        if dav {
            if let Ok(target) = webdav::credential_target(&r.url) {
                #[cfg(windows)]
                let (mode, details) = ("Windows 凭据", format!("Windows 凭据目标  {target}"));
                #[cfg(target_os = "macos")]
                let (mode, details) = (
                    "钥匙串",
                    format!(
                        "请在“钥匙串访问”中新建密码项目，名称为 {target}，账户填写 WebDAV 用户名。预览和上传时系统可能请求授权。"
                    ),
                );
                root = root
                    .child(group().child(btn(
                        if r.authenticated {
                            mode
                        } else {
                            "匿名访问"
                        },
                        Command::Credential,
                    )))
                    .when(r.authenticated, |el| {
                        el.child(div().text_size(px(12.)).text_color(p.dim).child(details))
                    });
            }
            return root.child(
                group()
                    .child(btn("预览关注", Command::Inspect(List::Favorites)))
                    .child(btn("预览历史", Command::Inspect(List::History)))
                    .child(btn("预览屏蔽词", Command::Inspect(List::Keywords))),
            );
        }
        root
    }
}

// 直接绘制连续黑色模块，不写图片文件或占用全局图片缓存。四格静区保持纯白。
fn room_qr(code: Arc<QrCode>) -> Div {
    div().size(px(192.)).bg(rgb(0xffffff)).child(
        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let modules = code.width();
                let scale = window.scale_factor();
                let side = f32::from(bounds.size.width) * scale;
                let step = (side / (modules + 8) as f32).floor().max(1.);
                let inset = (side - step * modules as f32) / 2.;
                let origin = |pos| (f32::from(pos) * scale + inset).round();
                let left = origin(bounds.left());
                let top = origin(bounds.top());
                for y in 0..modules {
                    let mut x = 0;
                    while x < modules {
                        if code[(x, y)] != Color::Dark {
                            x += 1;
                            continue;
                        }
                        let start = x;
                        while x < modules && code[(x, y)] == Color::Dark {
                            x += 1;
                        }
                        window.paint_quad(fill(
                            Bounds::new(
                                point(
                                    px((left + start as f32 * step) / scale),
                                    px((top + y as f32 * step) / scale),
                                ),
                                size(px((x - start) as f32 * step / scale), px(step / scale)),
                            ),
                            rgb(0),
                        ));
                    }
                }
            },
        )
        .size_full(),
    )
}
