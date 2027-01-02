//! 统一的同步界面：极简主流程（一键双向同步 + 撤销），仅破坏性覆盖与敏感凭据保留 1 步确认。
use super::*;
use gpui::{Div, Stateful, canvas, div, fill, point, rgb};
use qrcode::Color;
use simple_live_fluent::glyph;

fn row() -> Div {
    div().flex().flex_wrap().items_center().gap(px(8.))
}

fn platform_label(platform: &str) -> &str {
    match platform.to_ascii_lowercase().as_str() {
        "tv" => "TV",
        "android" => "Android",
        "ios" => "iOS",
        "windows" => "Windows",
        "macos" => "macOS",
        "linux" => "Linux",
        _ => platform,
    }
}

fn format_ts(ms: i64) -> String {
    if ms <= 0 {
        return "暂无".into();
    }
    let now = simple_live_store::now_ms();
    let diff = ((now - ms) / 1000).max(0);
    if diff < 60 {
        "刚刚".into()
    } else if diff < 3600 {
        format!("{} 分钟前", diff / 60)
    } else if diff < 86_400 {
        format!("{} 小时前", diff / 3600)
    } else {
        format!("{} 天前", diff / 86_400)
    }
}

impl Home {
    fn sync_btn(&self, name: &'static str, op: Command, cx: &Context<Self>) -> Stateful<Div> {
        self.button(name, name, Action::Remote(op), cx)
            .bg(self.palette.surface)
            .border_1()
            .border_color(if self.navigation.matches(&Action::Remote(op)) {
                self.palette.accent
            } else {
                self.palette.line
            })
            .child(name)
    }

    fn sync_primary_btn(
        &self,
        name: &'static str,
        op: Command,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        self.button(name, name, Action::Remote(op), cx)
            .bg(self.palette.accent)
            .text_color(rgb(0xffffff))
            .border_1()
            .border_color(self.palette.accent)
            .child(name)
    }

    pub(crate) fn sync_tabs(&self, cx: &Context<Self>) -> Div {
        let p = self.palette;
        let mut tabs = row().mb(px(14.));
        for (mode, label) in [
            (Mode::File, "本地"),
            (Mode::Lan, "局域网同步"),
            (Mode::Dav, "WebDAV"),
        ] {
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

    fn sync_card(&self) -> Div {
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(14.))
            .bg(self.palette.surface)
            .rounded(px(6.))
            .border_1()
            .border_color(self.palette.line)
    }

    fn sync_hint(&self, text: impl Into<gpui::SharedString>) -> Div {
        div()
            .text_size(px(13.))
            .text_color(self.palette.dim)
            .child(text.into())
    }

    pub(crate) fn remote_view(&self, window: &Window, cx: &Context<Self>) -> Div {
        let r = &self.remote;
        let btn = |name, op| self.sync_btn(name, op, cx);
        let mut root = div().w_full().flex().flex_col().gap(px(12.)).pb(px(24.));
        if self.offline {
            return root.child(self.sync_hint("当前为离线模式，请使用本地文件或剪贴板传输。"));
        }
        if r.pending.busy() {
            return root.child(
                row()
                    .child(simple_live_fluent::progress_ring(
                        "sync-progress",
                        self.palette.accent,
                        20.,
                    ))
                    .child("正在同步…")
                    .child(btn("取消等待", Command::Cancel)),
            );
        }
        if !r.note.is_empty() {
            let mut banner = row().child(
                div()
                    .flex_1()
                    .text_color(self.palette.accent)
                    .child(r.note.clone()),
            );
            if r.can_undo_note {
                banner = banner.child(btn("撤销", Command::Undo));
            }
            root = root.child(banner);
        }
        if let Some(field) = r.field {
            let (title, hint, action) = match field {
                Field::Address => (
                    "连接其他设备",
                    "填写对方的局域网 IPv4 地址，例如 192.168.1.10（默认端口 23234）。",
                    "连接",
                ),
                Field::Url => (
                    "WebDAV 地址",
                    "支持 HTTPS 地址，或局域网内网 HTTP 地址（如 http://192.168.1.10:5244/dav）。",
                    "确定",
                ),
                Field::DavUser => ("WebDAV 用户名", "匿名访问请留空。", "确定"),
                Field::DavPass => (
                    "WebDAV 密码",
                    "密码将加密保存至本机，不写入日志或备份。",
                    "确定",
                ),
            };
            return root.child(
                self.sync_card()
                    .child(title)
                    .child(self.sync_hint(hint))
                    .child(
                        row()
                            .child(self.search_field(window, cx).flex_1().min_w(px(210.)))
                            .child(btn(action, Command::Submit))
                            .child(btn("取消", Command::Cancel)),
                    ),
            );
        }
        if let Some((note, _)) = &r.dav_legacy_confirm {
            return root.child(
                self.sync_card()
                    .child("发现旧版备份中的额外文件")
                    .child(self.sync_hint(note.clone()))
                    .child(
                        row()
                            .child(self.sync_primary_btn(
                                "继续同步并升级",
                                Command::DavConfirmLegacyExtra,
                                cx,
                            ))
                            .child(btn("另存旧版原件", Command::DavSaveOriginal))
                            .child(btn("取消", Command::Cancel)),
                    ),
            );
        }
        if let Some(cmd) = r.confirm {
            let bar = row();
            let (text, bar) = match cmd {
                Command::DavPushOverwrite => (
                    "用本机数据覆盖远端备份？远端独有记录将被替换为本机状态。".to_owned(),
                    bar.child(btn("确认覆盖云端", Command::DavPushOverwrite)),
                ),
                Command::DavPullOverwrite => (
                    "用远端备份覆盖本机数据？本机独有记录将被移除（可撤销）。".to_owned(),
                    bar.child(btn("确认覆盖本机", Command::DavPullOverwrite)),
                ),
                Command::DavClear => (
                    "清除本机保存的 WebDAV 地址与加密凭据？远端文件不会删除。".to_owned(),
                    bar.child(btn("确认清除", Command::DavClear)),
                ),
                Command::LanSyncV2(LanSyncMode::PushOverlay) => {
                    let Some(peer) = &r.peer else { return root };
                    (
                        format!(
                            "用本机所选数据覆盖 {}（{}）上的对应列表？",
                            peer.name, peer.address
                        ),
                        bar.child(btn(
                            "确认覆盖对方",
                            Command::LanSyncV2(LanSyncMode::PushOverlay),
                        )),
                    )
                }
                Command::SendAccount(site) => {
                    let Some(peer) = &r.peer else { return root };
                    (
                        format!(
                            "通过局域网明文 HTTP 向 {}（{}）发送当前{}账号？请确认处于可信局域网。",
                            peer.name,
                            peer.address,
                            site.display_name()
                        ),
                        bar.child(btn("确认发送账号", Command::DeliverAccount(site))),
                    )
                }
                Command::SendWebDavConfig => {
                    let Some(peer) = &r.peer else { return root };
                    (
                        format!(
                            "通过局域网明文 HTTP 将本机 WebDAV 地址与凭据推送给 {}（{}）？对方确认后将加密保存。",
                            peer.name, peer.address
                        ),
                        bar.child(btn("确认推送配置", Command::DeliverWebDavConfig)),
                    )
                }
                Command::Overlay => {
                    let Some(plan) = &r.plan else { return root };
                    (
                        format!(
                            "用收到的{}覆盖本机列表？将移除 {} 条记录（可撤销）。",
                            label(plan.kind),
                            plan.incoming.overlay_removals().unwrap_or(0)
                        ),
                        bar.child(btn("确认覆盖", cmd)),
                    )
                }
                _ => return root,
            };
            return root.child(
                self.sync_card()
                    .child(text)
                    .child(bar.child(btn("取消", Command::Cancel))),
            );
        }
        if let Some((source, session)) = &r.pending_account {
            let site_name = session.site().display_name();
            return root.child(
                self.sync_card()
                    .child(format!("{source} · {site_name}账号"))
                    .child(format!(
                        "收到{site_name}账号：{}。确认切换为当前登录账号并加密保存？",
                        session.name()
                    ))
                    .child(
                        row()
                            .child(self.sync_primary_btn(
                                "确认切换账号",
                                Command::AcceptAccount,
                                cx,
                            ))
                            .child(btn("取消", Command::Cancel)),
                    ),
            );
        }
        if let Some((source, cfg)) = &r.pending_webdav_cfg {
            return root.child(
                self.sync_card()
                    .child(format!("{source} · WebDAV 配置"))
                    .child(format!("地址：{}", cfg.url))
                    .when(!cfg.username.is_empty(), |el| {
                        el.child(self.sync_hint(format!("用户名：{}", cfg.username)))
                    })
                    .when(cfg.is_plain_http(), |el| {
                        el.child(
                            self.sync_hint(
                                "提示：该地址为内网明文 HTTP，仅建议在可信局域网内使用。",
                            ),
                        )
                    })
                    .child(
                        row()
                            .child(self.sync_primary_btn(
                                "确认并加密保存",
                                Command::AcceptWebDavConfig,
                                cx,
                            ))
                            .child(btn("取消", Command::Cancel)),
                    ),
            );
        }
        if let Some(plan) = &r.plan {
            let incoming = &plan.incoming;
            let box_view = self
                .sync_card()
                .child(format!("{} · {}", plan.source, label(plan.kind)))
                .when(plan.requested_replace, |el| {
                    el.child(self.sync_hint("发送方建议覆盖，你可以改为合并以保留本机记录。"))
                });
            let mut actions = row();
            if incoming.can_merge() && (incoming.added > 0 || incoming.conflicts > 0) {
                actions = actions.child(self.sync_primary_btn("合并", Command::Merge(true), cx));
            }
            if incoming.overlay_removals().is_some() {
                actions = actions.child(btn("覆盖本机", Command::Overlay));
            }
            return root.child(
                box_view
                    .child(exchange::preview_details(incoming))
                    .child(actions.child(btn("取消", Command::Cancel))),
            );
        }
        if r.mode == Mode::Dav {
            return root.child(self.dav_view(cx));
        }
        self.lan_view(root, cx)
    }

    fn lan_view(&self, mut root: Div, cx: &Context<Self>) -> Div {
        let r = &self.remote;
        let btn = |name, op| self.sync_btn(name, op, cx);
        let ask = r.lan_ask_before_write.load(Ordering::Acquire);

        if let Some(pull) = &r.lan_account_pull {
            let site_name = SiteId::parse(&pull.site)
                .map_or_else(|| pull.site.clone(), |s| s.display_name().to_owned());
            root = root.child(
                self.sync_card()
                    .child(format!("账号同步请求 · {}", pull.device_name))
                    .child(self.sync_hint(format!(
                        "{} 请求同步你的{site_name}账号，是否允许？",
                        pull.source
                    )))
                    .child(
                        row()
                            .child(self.sync_primary_btn(
                                "允许回传",
                                Command::ApproveAccountPull(true),
                                cx,
                            ))
                            .child(btn("拒绝", Command::ApproveAccountPull(false))),
                    ),
            );
        }

        if let Some(approval) = &r.lan_approval {
            let action_text = if approval.mode == LanSyncMode::PushOverlay {
                "请求用其数据覆盖本机对应列表"
            } else {
                "请求与本机双向同步"
            };
            root = root.child(
                self.sync_card()
                    .child(format!("同步请求 · {}", approval.device_name))
                    .child(self.sync_hint(format!("{} {action_text}", approval.source)))
                    .child(
                        row()
                            .child(self.sync_primary_btn(
                                "允许并同步",
                                Command::ApproveSync(true),
                                cx,
                            ))
                            .child(btn("拒绝", Command::ApproveSync(false))),
                    ),
            );
        }

        if let Some(item) = r.inbox.front() {
            root = root.child(
                self.sync_card()
                    .child(format!(
                        "收到来自 {} 的{}（{} 份待处理）",
                        item.source,
                        label(item.kind),
                        r.inbox.len()
                    ))
                    .child(
                        row()
                            .child(self.sync_primary_btn(
                                if item.kind.is_account() || item.kind == Kind::WebDavConfig {
                                    "查看并确认"
                                } else {
                                    "预览数据"
                                },
                                Command::Receive,
                                cx,
                            ))
                            .child(btn("忽略", Command::Decline)),
                    ),
            );
        }

        if let Some(peer) = &r.peer {
            let scope_btn = |name: &'static str, list: List, on: bool| {
                self.sync_btn(
                    if on {
                        match list {
                            List::Favorites => "✓ 关注与分组",
                            List::History => "✓ 观看历史",
                            List::Keywords => "✓ 屏蔽词",
                        }
                    } else {
                        name
                    },
                    Command::ToggleScope(list),
                    cx,
                )
            };
            let mut card = self
                .sync_card()
                .child(
                    row()
                        .child(
                            div()
                                .flex_1()
                                .truncate()
                                .child(format!("已连接：{}", peer.name)),
                        )
                        .child(btn("断开", Command::Disconnect)),
                )
                .child(self.sync_hint(format!(
                    "{} · {} · v{}{}",
                    peer.address,
                    platform_label(&peer.platform),
                    peer.version,
                    if peer.supports_v2() {
                        " · 支持双向同步"
                    } else {
                        " · 旧版兼容"
                    }
                )))
                .child(
                    row()
                        .child(scope_btn(
                            "关注与分组",
                            List::Favorites,
                            r.lan_scope.favorites,
                        ))
                        .child(scope_btn("观看历史", List::History, r.lan_scope.history))
                        .child(scope_btn("屏蔽词", List::Keywords, r.lan_scope.keywords)),
                )
                .child(
                    row()
                        .child(self.sync_primary_btn(
                            if peer.supports_v2() {
                                "一键双向同步"
                            } else {
                                "同步至旧版设备"
                            },
                            Command::LanSyncV2(LanSyncMode::Bidirectional),
                            cx,
                        ))
                        .child(btn(
                            if r.lan_more {
                                "收起更多"
                            } else {
                                "更多操作"
                            },
                            Command::ToggleLanMore,
                        )),
                );
            if r.lan_more {
                let mut more = row()
                    .child(btn(
                        "覆盖推送至对方",
                        Command::LanSyncV2(LanSyncMode::PushOverlay),
                    ))
                    .when(r.has_dav_config(), |el| {
                        el.child(btn("推送 WebDAV 配置", Command::SendWebDavConfig))
                    });
                for (site, send_label, pull_label) in [
                    (SiteId::Bilibili, "发送 B站账号", "拉取 B站账号"),
                    (SiteId::Douyu, "发送斗鱼账号", "拉取斗鱼账号"),
                    (SiteId::Huya, "发送虎牙账号", "拉取虎牙账号"),
                    (SiteId::Douyin, "发送抖音账号", "拉取抖音账号"),
                ] {
                    more = more
                        .child(btn(send_label, Command::SendAccount(site)))
                        .child(btn(pull_label, Command::PullAccount(site)));
                }
                card = card.child(more);
            }
            root = root.child(card);
        }

        let title = |icon, name: &'static str| row().child(glyph(icon, 16.)).child(name);
        let mut self_card = self.sync_card().child(
            row()
                .child(
                    div()
                        .flex_1()
                        .child(title("\u{ea6c}", "本机局域网服务（自动开启）")),
                )
                .child(btn(
                    if ask {
                        "写入前先询问：开"
                    } else {
                        "写入前先询问：关"
                    },
                    Command::ToggleAskBeforeWrite,
                )),
        );
        if let Some(session) = &r.session {
            let addresses = r.addresses();
            if session.receiving() && !addresses.is_empty() {
                self_card = self_card
                    .child(format!(
                        "本机地址：{}（端口 {}）",
                        addresses.join("、"),
                        lan::HTTP_PORT
                    ))
                    .child(
                        row()
                            .child(btn(
                                if r.qr.is_some() {
                                    "收起二维码"
                                } else {
                                    "显示二维码"
                                },
                                Command::Qr,
                            ))
                            .child(btn("复制地址", Command::Copy)),
                    )
                    .when_some(r.qr.clone(), |el, code| {
                        el.child(row().justify_center().child(address_qr(code)))
                    });
            } else if !session.receiving() {
                self_card = self_card
                    .child(self.sync_hint("接收端口 23234 被占用，仍可主动连接其他设备同步。"));
            } else {
                self_card = self_card.child(self.sync_hint("未检测到可用的局域网 IPv4 地址。"));
            }
        } else {
            self_card = self_card.child(self.sync_hint("正在启动局域网监听与发现…"));
        }
        root = root.child(self_card);

        if r.peer.is_none() {
            let mut devices = self.sync_card().child(
                row()
                    .child(div().flex_1().child(title("\u{e836}", "附近设备")))
                    .child(btn("刷新", Command::Refresh))
                    .child(btn("手动输入 IP", Command::Edit(Field::Address))),
            );
            if r.devices.is_empty() {
                devices =
                    devices.child(self.sync_hint(
                        "暂未发现设备。请确认对方也已打开「局域网同步」，或手动输入 IP。",
                    ));
            }
            for device in &r.devices {
                devices = devices.child(
                    row()
                        .id(("device", u32::from(device.address) as usize))
                        .child(div().flex_1().min_w_0().truncate().child(format!(
                            "{} · {} · {}",
                            device.name,
                            platform_label(&device.platform),
                            device.address
                        )))
                        .child(btn("连接", Command::Connect(device.address))),
                );
            }
            root = root.child(devices);
        }

        root.child(self.sync_hint(
            "离开此页面自动停止监听。默认直接合并无损同步并支持撤销；覆盖、账号与 WebDAV 配置仍需确认。",
        ))
    }

    fn dav_view(&self, cx: &Context<Self>) -> Div {
        let r = &self.remote;
        let btn = |name, op| self.sync_btn(name, op, cx);

        if !r.has_dav_config() || r.dav_editing {
            let is_http = webdav::is_plain_http(&r.dav_draft_url);
            let pw_label = if r.dav_draft_pw.is_empty() {
                "密码（可选，留空匿名）".to_owned()
            } else {
                format!("密码（已输入 {} 位）", r.dav_draft_pw.chars().count())
            };
            return self
                .sync_card()
                .child("配置 WebDAV")
                .child(self.sync_hint(
                    "支持 HTTPS 地址，或局域网内网 HTTP 地址（如 http://192.168.1.10:5244/dav）。根目录默认读写 simple_live_app/backup.zip。",
                ))
                .when(is_http, |el| {
                    el.child(self.sync_hint("提示：当前为内网明文 HTTP，仅建议在可信家庭局域网内使用。"))
                })
                .child(
                    row()
                        .child(div().flex_1().truncate().child(if r.dav_draft_url.is_empty() {
                            "地址：未填写".into()
                        } else {
                            format!("地址：{}", r.dav_draft_url)
                        }))
                        .child(btn("编辑地址", Command::Edit(Field::Url))),
                )
                .child(
                    row()
                        .child(div().flex_1().truncate().child(if r.dav_draft_user.is_empty() {
                            "用户名：匿名".into()
                        } else {
                            format!("用户名：{}", r.dav_draft_user)
                        }))
                        .child(btn("编辑用户名", Command::Edit(Field::DavUser))),
                )
                .child(
                    row()
                        .child(div().flex_1().child(pw_label))
                        .child(btn("输入密码", Command::Edit(Field::DavPass))),
                )
                .child(
                    row()
                        .child(self.sync_primary_btn("测试并保存", Command::SaveDavForm, cx))
                        .when(r.has_dav_config(), |el| {
                            el.child(btn("取消", Command::CancelDavEdit))
                        }),
                );
        }

        let is_http = webdav::is_plain_http(&r.dav_config.url);
        let mut card = self
            .sync_card()
            .child("WebDAV 云端双向同步")
            .child(self.sync_hint(r.dav_config.url.clone()))
            .when(is_http, |el| el.child(self.sync_hint("内网 HTTP 明文传输")))
            .child(self.sync_hint(format!(
                "上次同步：{}{}",
                format_ts(r.dav_config.last_sync_at_ms),
                if r.dav_config.last_sync_summary.is_empty() {
                    String::new()
                } else {
                    format!(" · {}", r.dav_config.last_sync_summary)
                }
            )))
            .child(
                row()
                    .child(self.sync_primary_btn("立即双向同步", Command::DavSyncNow, cx))
                    .child(btn(
                        if r.dav_config.auto_on_start {
                            "启动时自动同步：开"
                        } else {
                            "启动时自动同步：关"
                        },
                        Command::DavToggleStart,
                    ))
                    .child(btn(
                        if r.dav_config.auto_on_change {
                            "变更后自动同步：开"
                        } else {
                            "变更后自动同步：关"
                        },
                        Command::DavToggleChange,
                    ))
                    .child(btn(
                        if r.dav_more {
                            "收起更多"
                        } else {
                            "更多操作"
                        },
                        Command::DavToggleMore,
                    )),
            );

        if r.dav_more {
            card = card.child(
                row()
                    .child(btn("用本机覆盖云端", Command::DavPushOverwrite))
                    .child(btn("用云端覆盖本机", Command::DavPullOverwrite))
                    .child(btn("另存远端备份", Command::DavDownloadZip))
                    .child(btn("修改配置", Command::EditDav))
                    .child(btn("清除配置", Command::DavClear)),
            );
        }
        card
    }
}

fn address_qr(code: Arc<QrCode>) -> Div {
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
