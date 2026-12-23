//! 各传输方式复用同一预览和确认流程。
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
            return root
                .child(
                    row()
                        .child(simple_live_fluent::progress_ring(
                            "sync-progress",
                            self.palette.accent,
                            20.,
                        ))
                        .child("正在处理…")
                        .child(btn("停止等待", Command::Cancel)),
                )
                .child(self.sync_hint("已提交的写入可能仍会生效，请重新预览以确认结果。"));
        }
        if !r.note.is_empty() {
            root = root.child(div().text_color(self.palette.accent).child(r.note.clone()));
        }
        if let Some(field) = r.field {
            let dav = field == Field::Url;
            let prompt = if dav {
                "填写 HTTPS 根目录或完整的 ZIP、JSON 文件地址。请勿在地址中填写账号和密码。"
            } else {
                "填写对方的局域网 IPv4 地址，例如 192.168.1.10。默认使用 23234 端口。"
            };
            let controls = row()
                .child(self.search_field(window, cx).flex_1().min_w(px(210.)))
                .child(btn(if dav { "确定" } else { "连接" }, Command::Submit))
                .child(btn("取消", Command::Cancel));
            return root.child(
                self.sync_card()
                    .child(if dav {
                        "WebDAV 地址"
                    } else {
                        "连接其他设备"
                    })
                    .child(self.sync_hint(prompt))
                    .child(controls),
            );
        }
        if r.mode == Mode::Dav && !r.url.is_empty() {
            root = root.child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(self.palette.dim)
                    .child(r.url.clone()),
            );
        }
        if let Some(cmd) = r.confirm {
            let bar = row();
            let (text, bar) = match cmd {
                Command::Send(list) => {
                    let Some(peer) = &r.peer else { return root };
                    let name = if list == List::Favorites && peer.platform == "tv" {
                        "关注列表（电视端不含标签）"
                    } else {
                        label(kind(list))
                    };
                    (
                        format!(
                            "向 {}（{}）发送{name}？合并会保留对方的其他记录。覆盖可能清空对方原列表，部分客户端收到后会立即执行。",
                            peer.name, peer.address
                        ),
                        bar.child(btn("发送并合并", Command::Deliver(list, false)))
                            .child(btn("发送并覆盖", Command::Deliver(list, true))),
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
                Command::Upload => {
                    let Some(upload) = &r.upload else { return root };
                    (upload.summary.clone(), bar.child(btn("确认上传", cmd)))
                }
                Command::Overlay => {
                    let Some(plan) = &r.plan else { return root };
                    (
                        format!(
                            "用收到的{}替换本机列表？将移除 {} 条本地记录。",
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
                        "收到{site_name}账号：{}。确认切换为当前登录账号并自动加密保存到本机？",
                        session.name()
                    ))
                    .child(
                        row()
                            .child(btn("确认切换账号", Command::AcceptAccount))
                            .child(btn("取消", Command::Cancel)),
                    ),
            );
        }
        if let Some(plan) = &r.plan {
            let incoming = &plan.incoming;
            let mut box_view =
                self.sync_card()
                    .child(format!("{} · {}", plan.source, label(plan.kind)));
            if plan.requested_replace {
                box_view = box_view
                    .child(self.sync_hint("发送方请求覆盖。你可以保留本机数据，改为合并。"));
            }
            let mut actions = row();
            if incoming.added > 0 && incoming.can_merge() && plan.kind != Kind::Tags {
                actions = actions.child(btn("仅新增", Command::Merge(false)));
            }
            if incoming.can_merge()
                && (incoming.conflicts > 0
                    || plan.kind == Kind::Tags
                    || incoming.tag_count().is_some())
                && plan.kind != Kind::Keywords
            {
                actions = actions.child(btn(
                    if plan.kind == Kind::History {
                        "合并并保留较新历史"
                    } else {
                        "合并并更新冲突项"
                    },
                    Command::Merge(true),
                ));
            }
            if incoming.overlay_removals().is_some() {
                actions = actions.child(btn("覆盖本机列表", Command::Overlay));
            }
            if r.archive.is_none() && r.upload.is_some() {
                actions = actions.child(btn("上传本地列表", Command::Upload));
            }
            return root.child(
                box_view
                    .child(exchange::preview_details(incoming))
                    .child(actions.child(btn("取消", Command::Cancel))),
            );
        }
        if r.archive.is_some() || r.upload.is_some() {
            let mut card = self.sync_card();
            if let Some(archive) = &r.archive {
                card = card
                    .child("从 WebDAV 备份中恢复")
                    .child(self.sync_hint("选择一类数据预览并恢复。不会导入账号和 Flutter 设置。"));
                for ((list, title), count) in exchange::RESTORE.into_iter().zip(archive.counts) {
                    if archive.backup.list(list).is_some() {
                        card = card.child(row().child(btn(title, Command::Restore(list))).child(
                            self.sync_hint(
                                count.map_or("含未识别记录".into(), |n| format!("{n} 条")),
                            ),
                        ));
                    }
                }
            } else {
                card = card.child("远端文件不存在，可以新建。");
            }
            let mut actions = row();
            if r.upload.is_some() {
                actions = actions.child(btn(
                    if r.is_zip() {
                        "上传本机备份"
                    } else {
                        "上传本地列表"
                    },
                    Command::Upload,
                ));
            }
            return root.child(card.child(actions.child(btn("返回", Command::Cancel))));
        }
        if r.mode == Mode::Dav {
            return root.child(self.dav_view(cx));
        }
        self.lan_view(root, cx)
    }

    fn lan_view(&self, mut root: Div, cx: &Context<Self>) -> Div {
        let r = &self.remote;
        let btn = |name, op| self.sync_btn(name, op, cx);
        if let Some(item) = r.inbox.front() {
            root = root.child(
                self.sync_card()
                    .child(format!(
                        "收到来自 {} 的{} · {} 份待处理",
                        item.source,
                        label(item.kind),
                        r.inbox.len()
                    ))
                    .child(
                        row()
                            .child(btn(
                                if item.kind.is_account() {
                                    "核验并确认"
                                } else {
                                    "预览收到的数据"
                                },
                                Command::Receive,
                            ))
                            .child(btn("忽略", Command::Decline)),
                    ),
            );
        }
        if let Some(peer) = &r.peer {
            let mut send = row();
            for (list, name) in [
                (
                    List::Favorites,
                    if peer.platform == "tv" {
                        "关注列表"
                    } else {
                        "关注与标签"
                    },
                ),
                (List::History, "观看历史"),
                (List::Keywords, "屏蔽词"),
            ] {
                send = send.child(btn(name, Command::Send(list)));
            }
            for (site, name) in [
                (SiteId::Bilibili, "哔哩哔哩账号"),
                (SiteId::Douyu, "斗鱼账号"),
                (SiteId::Huya, "虎牙账号"),
                (SiteId::Douyin, "抖音账号"),
            ] {
                send = send.child(btn(name, Command::SendAccount(site)));
            }
            root = root.child(
                self.sync_card()
                    .child(
                        row()
                            .child(
                                div()
                                    .flex_1()
                                    .truncate()
                                    .child(format!("发送到 {}", peer.name)),
                            )
                            .child(btn("断开连接", Command::Disconnect)),
                    )
                    .child(self.sync_hint(format!(
                        "{} · {} · v{}",
                        peer.address,
                        platform_label(&peer.platform),
                        peer.version
                    )))
                    .child(send),
            );
        }
        let title = |icon, name: &'static str| row().child(glyph(icon, 16.)).child(name);
        let mut card = self
            .sync_card()
            .child(title("\u{ea6c}", "本机接收与设备发现"));
        if let Some(session) = &r.session {
            let addresses = r.addresses();
            if session.receiving() {
                if addresses.is_empty() {
                    card = card.child(self.sync_hint(
                        "接收已开启，未检测到可用的局域网 IPv4 地址。请检查网络并重新开启。",
                    ));
                } else {
                    let hint = "在另一台设备的 Simple Live 中打开「局域网同步」，扫码或输入本机地址即可发送。";
                    card = card
                        .child(format!(
                            "本机地址　{}　端口 {}",
                            addresses.join("、"),
                            lan::HTTP_PORT
                        ))
                        .child(self.sync_hint(hint));
                }
            } else {
                card = card.child(self.sync_hint(
                    "接收端口 23234 不可用。请关闭占用端口的客户端后重试，仍可主动发送。",
                ));
            }
            let mut controls = row();
            if !addresses.is_empty() {
                controls = controls
                    .child(btn(
                        if r.qr.is_some() {
                            "收起二维码"
                        } else {
                            "显示二维码"
                        },
                        Command::Qr,
                    ))
                    .child(btn(
                        if addresses.len() > 1 {
                            "复制首个地址"
                        } else {
                            "复制地址"
                        },
                        Command::Copy,
                    ));
            }
            card = card
                .child(controls.child(btn("停止接收与发现", Command::Stop)))
                .when_some(r.qr.clone(), |el, code| {
                    el.child(row().justify_center().child(address_qr(code)))
                });
        } else {
            let hint =
                "与同一网络下的 Simple Live 互传数据。开启后可被附近设备发现，离开此页即停止接收。";
            card = card
                .child(self.sync_hint(hint))
                .child(row().child(btn("开启接收与发现", Command::Start)));
        }
        root = root.child(card);
        if r.peer.is_none() {
            let mut devices = self.sync_card().child(
                row()
                    .child(div().flex_1().child(title("\u{e836}", "发送到其他设备")))
                    .when(r.session.as_ref().is_some_and(Session::discovering), |el| {
                        el.child(btn("刷新设备", Command::Refresh))
                    })
                    .child(btn("输入 IP 连接", Command::Edit(Field::Address))),
            );
            if r.devices.is_empty() {
                devices = devices.child(self.sync_hint(match r.session.as_ref() {
                    Some(s) if !s.discovering() => "发现端口 23235 不可用，可手动输入对方 IP。",
                    Some(_) => "暂未发现设备。请确认对方已开启接收，或手动输入 IP。",
                    None => "已知对方的 IP 时，可直接连接并选择要发送的列表。",
                }));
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
            "局域网传输使用明文 HTTP，请仅在可信网络中使用。收到的数据需在本机确认才会写入。",
        ))
    }

    fn dav_view(&self, cx: &Context<Self>) -> Div {
        let r = &self.remote;
        let btn = |name, op| self.sync_btn(name, op, cx);
        let hint = "填写 HTTPS 根目录即可使用 Flutter 版的 simple_live_app/backup.zip。也可以填写单个 JSON 文件地址。";
        let saved = r
            .saved
            .as_ref()
            .is_some_and(|(url, auth)| url == &r.url && *auth == r.authenticated);
        let actions = row()
            .child(btn(
                if r.url.is_empty() {
                    "填写 WebDAV 地址"
                } else {
                    "修改地址"
                },
                Command::Edit(Field::Url),
            ))
            .when(!r.url.is_empty() && !saved, |el| {
                el.child(btn("记住地址与访问方式", Command::SaveDav))
            })
            .when(r.saved.is_some(), |el| {
                el.child(btn("忘记已存地址", Command::ForgetDav))
            });
        let mut card = self
            .sync_card()
            .child("WebDAV 备份与恢复")
            .child(self.sync_hint(hint))
            .child(actions);
        let Ok(target) = webdav::credential_target(&r.url) else {
            return card;
        };
        #[cfg(windows)]
        let (mode, details) = (
            "Windows 凭据",
            format!(
                "请在 Windows 凭据管理器中添加普通凭据，地址为 {target}，并填写 WebDAV 用户名与密码。"
            ),
        );
        #[cfg(target_os = "macos")]
        let (mode, details) = (
            "钥匙串",
            format!("请在「钥匙串访问」中新建密码项目，名称为 {target}，账户填写 WebDAV 用户名。"),
        );
        #[cfg(target_os = "linux")]
        let (mode, details) = (
            "系统密钥环",
            format!(
                "请用 secret-tool 在已解锁的默认密钥环中创建唯一条目。service 填「{target}」，username 填 WebDAV 用户名，按提示输入密码。"
            ),
        );
        card = card
            .child(
                row()
                    .child(if r.authenticated {
                        format!("当前使用{mode}")
                    } else {
                        "当前为匿名访问".into()
                    })
                    .child(btn(
                        if r.authenticated {
                            "切换到匿名访问"
                        } else {
                            "使用系统凭据"
                        },
                        Command::Credential,
                    )),
            )
            .when(r.authenticated, |el| {
                el.child(self.sync_hint(details))
                    .child(row().child(btn("复制凭据名称", Command::CopyTarget)))
            });
        if r.is_zip() {
            let details = "上传前将显示现有备份和本地数量。备份包含关注、标签、历史与屏蔽词，不含账号和密码。";
            card.child(self.sync_hint(details))
                .child(row().child(btn("预览云端备份", Command::Backup)))
        } else {
            card.child(
                row()
                    .child(btn("预览关注", Command::Inspect(List::Favorites)))
                    .child(btn("预览历史", Command::Inspect(List::History)))
                    .child(btn("预览屏蔽词", Command::Inspect(List::Keywords))),
            )
        }
    }
}

// 直接绘制连续黑色模块，不写图片文件或占用全局图片缓存。四格静区保持纯白。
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
