//! 仅 --offline 且 SIMPLE_LIVE_DESKTOP_CHECK_CATALOG=1 时使用的合成目录。
//! 不访问站点、不输出查询词或正式首页指标。显式指定 SIMPLE_LIVE_DESKTOP_CHECK_VIDEO 时才播放本地测试文件。
use super::*;
use gpui::KeyDownEvent;
use simple_live_sites::{Category, Room};
use std::sync::{OnceLock, atomic::AtomicU64};

// 每个离线验收进程只启动一个主窗口。按键序号把已投递的命令与应用收到的按键、
// 本次渲染和下一帧回调关联起来。只记录预定义的导航键，不输出字符、查询词或地址。
static KEYS: AtomicU64 = AtomicU64::new(0);
static FRAMES: AtomicU64 = AtomicU64::new(0);

fn elapsed_ms() -> u128 {
    static FIRST: OnceLock<Instant> = OnceLock::new();
    FIRST.get_or_init(Instant::now).elapsed().as_millis()
}

impl Catalog {
    pub(crate) fn fixture_entries(
        site: usize,
        page: Page,
        n: u32,
        stop: &AtomicBool,
    ) -> Result<Entries, String> {
        if stop.load(Ordering::Acquire) {
            return Err("已取消".into());
        }
        // 离屏测试用异步等待及空结果。正式版本不引入额外延迟。
        #[cfg(feature = "ui-checks")]
        if std::env::var_os("SIMPLE_LIVE_DESKTOP_CHECK_EMPTY").is_some_and(|v| v == "1")
            && site != 0
        {
            return Entries::directory(
                simple_live_sites::Page {
                    rooms: Vec::new(),
                    has_more: false,
                },
                n,
            );
        }
        if page == Page::Categories {
            return Ok(Entries {
                categories: (1..=72)
                    .map(|i| Category {
                        id: i.to_string(),
                        parent_id: ((i - 1) % 3).to_string(),
                        parent_name: format!("离线分组 {}", (i - 1) % 3),
                        name: format!("模拟分区 {i}"),
                        ..Default::default()
                    })
                    .collect(),
                ..Default::default()
            });
        }
        let pages = match page {
            Page::Home => 12,
            Page::Search(_) | Page::Area(_) => 3,
            _ => return Err("不支持的样本页".into()),
        };
        println!("catalog_fixture_fetch number={n}");
        // 相邻源页故意重叠一间，窗口用例可验证跨页去重和页码推进。
        let start = 31 * (n - 1);
        Entries::directory(
            simple_live_sites::Page {
                rooms: (start..start + 32)
                    .map(|id| Room {
                        site: SITES[site].0.into(),
                        id: format!("fixture-{id}"),
                        title: if id % 5 == 1 {
                            format!("离线样本 · 房间 {id} · 这是一段用于验证长标题自动省略的文字")
                        } else {
                            format!("离线样本 · 房间 {id}")
                        },
                        online: if id % 4 == 3 {
                            0
                        } else {
                            356 + 164592 * u64::from(id)
                        },
                        anchor: "模拟主播".into(),
                        ..Default::default()
                    })
                    .collect(),
                has_more: n < pages,
            },
            n,
        )
    }
}

impl Home {
    pub(crate) fn trace_account_card(&self, focused: bool) {
        if self.offline && self.catalog.fixture && self.account.demo {
            println!(
                "account_fixture seq={} focused={} button={:?} confirming={}",
                KEYS.load(Ordering::Relaxed),
                focused as u8,
                self.account.selected(),
                self.account.can_cancel() as u8
            );
        }
    }

    /// 仅限离线合成目录。真实文件沿用 Room，禁止通过此入口联网或写入观看历史。
    pub(crate) fn mount_fixture(
        &mut self,
        path: std::path::PathBuf,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<gpui::AnyView> {
        #[cfg(windows)]
        use std::path::{Component, Prefix};
        #[cfg(windows)]
        let local = path.is_absolute()
            && matches!(path.components().next(), Some(Component::Prefix(p))
                if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)));
        #[cfg(target_os = "macos")]
        let local = path.is_absolute() && path.is_file();
        if !self.offline || !self.catalog.fixture || !local || self.player.is_some() {
            anyhow::bail!("无效的离线测试文件");
        }
        let home = cx.weak_entity();
        self.backdrop.apply(
            w,
            Material::Solid,
            self.palette.dark,
            self.palette.high_contrast,
        );
        self.host.embed_local(
            Options {
                theme: self.prefs.theme,
                input: Some(path),
                metrics: self.metrics.take(),
                muted: true,
                no_danmaku: true,
                gamepad: self.prefs.gamepad,
                mouse_back: self.prefs.mouse_back,
                ..Default::default()
            },
            (cfg!(feature = "ui-checks")
                && std::env::var_os("SIMPLE_LIVE_DESKTOP_CHECK_SCENES").is_some_and(|v| v == "1"))
            .then(|| {
                (
                    SITES[self.prefs.site].1,
                    self.icons[self.prefs.site].clone(),
                )
            }),
            w,
            cx,
            move |w, cx| {
                let _ = home.update(cx, |h, cx| h.return_from_player(w, cx));
            },
        )
    }

    // 仅在线翻页检查使用。只输出聚合计数，绝不输出用户输入、房间 ID 或 HTTP 数据。
    pub(crate) fn trace_online_catalog(&self, window: &Window) {
        let inspect =
            std::env::var_os("SIMPLE_LIVE_DESKTOP_CHECK_GUEST_EXIT").is_some_and(|s| s == "1");
        let probe = inspect.then(|| {
            let live = self
                .entries
                .rooms
                .iter()
                .enumerate()
                .filter(|(_, room)| room.live)
                .max_by_key(|(_, room)| room.online)
                .map_or(0, |(i, _)| i + 1);
            format!(
                "catalog_focus input={} filled={} live={live} resolving={}",
                self.input.focus.is_focused(window) as u8,
                self.input.has_text() as u8,
                self.resolving.busy() as u8
            )
        });
        let unique = self
            .entries
            .rooms
            .iter()
            .map(|r| (&r.site, &r.id))
            .collect::<std::collections::HashSet<_>>()
            .len();
        let state = format!(
            "catalog_online page={} site={} epoch={} first={} last={} rows={} unique={unique} selected={} cols={} append={} busy={} error={}",
            self.page.key(),
            self.prefs.site,
            self.catalog.epoch,
            self.number,
            self.entries.last_page,
            self.entries.len(),
            self.selected.map_or(0, |i| i + 1),
            self.columns,
            self.entries.more as u8,
            self.loading.busy() as u8,
            self.error.is_some() as u8
        );
        let scroll = self.scroll.clone();
        window.on_next_frame(move |_, _| {
            let offset = -f32::from(scroll.0.borrow().base_handle.offset().y);
            if let Some(line) = probe {
                println!("{line}");
            }
            println!("{state} offset={}", offset.round() as usize);
        });
    }

    pub(crate) fn catalog_key(&self, event: &KeyDownEvent, window: &Window) {
        let vk = match event.keystroke.key.as_str() {
            "tab" => 9,
            "enter" => 13,
            "escape" => 27,
            "space" => 32,
            "end" => 35,
            "home" => 36,
            "left" => 37,
            "up" => 38,
            "right" => 39,
            "down" => 40,
            "delete" => 46,
            "f1" => 112,
            "f2" => 113,
            "f5" => 116,
            "f6" => 117,
            "f8" => 119,
            _ => return,
        };
        let m = event.keystroke.modifiers;
        let modifiers = u8::from(m.shift)
            | (u8::from(m.control) << 1)
            | (u8::from(m.alt) << 2)
            | (u8::from(m.platform) << 3);
        let seq = KEYS.fetch_add(1, Ordering::Relaxed) + 1;
        println!(
            "catalog_key seq={seq} vk={vk} modifiers={modifiers} held={} active={} root={} input={} composing={} options={} epoch={} ms={}",
            event.is_held as u8,
            window.is_window_active() as u8,
            self.focus.is_focused(window) as u8,
            self.input.focus.is_focused(window) as u8,
            self.input.composing() as u8,
            self.options.is_some() as u8,
            self.catalog.epoch,
            elapsed_ms(),
        );
    }

    pub(crate) fn catalog_trace(&self, window: &Window, _cx: &mut Context<Self>) {
        let seq = KEYS.load(Ordering::Relaxed);
        let frame = FRAMES.fetch_add(1, Ordering::Relaxed) + 1;
        let epoch = self.catalog.epoch;
        let page = if matches!(self.page, Page::Area(_)) {
            "area"
        } else {
            self.page.key()
        };
        println!(
            "catalog_render seq={seq} frame={frame} epoch={epoch} ms={}",
            elapsed_ms()
        );
        let pane = self.pane(window);
        let state = format!(
            "catalog_fixture page={page} seq={seq} frame={frame} epoch={epoch} site={} first={} last={} rows={} selected={} cols={} append={} busy={} error={} side={} input={} group={} pane={} overlay={} compact={} nav={} client={} height={} content={} scan={} checked={} checking={} tool={} syncy={} coasting={} typed={}",
            self.prefs.site,
            self.number,
            self.entries.last_page,
            self.entries.len(),
            self.selected.map_or(0, |i| i + 1),
            self.columns,
            self.entries.more as u8,
            self.loading.busy() as u8,
            self.error.is_some() as u8,
            self.prefs.mouse_back as u8,
            (self.expanded && self.input.focus.is_focused(window)) as u8,
            self.group_cursor().map_or(0, |i| i + 1),
            self.expanded as u8,
            pane.overlay as u8,
            pane.compact as u8,
            self.navigation.page_focus(),
            f32::from(window.viewport_size().width).round() as usize,
            f32::from(window.viewport_size().height).round() as usize,
            pane.content.round() as usize,
            self.favorites.scanning() as u8,
            self.favorites.checked_count(),
            self.favorites.checking() as u8,
            self.navigation.tool_focus(),
            self.navigation.sync_offset(),
            self.catalog.motion.running() as u8,
            self.input.has_text() as u8,
        );
        let scroll = self.scroll.clone();
        let focus = self.focus.clone();
        // defer 只保证 GPUI 当前 effect 已处理，不保证布局完成。下一帧回调读取
        // 实际滚动句柄，并明确区分较早渲染与后续按键。这里没有 DWM 呈现时间。
        window.on_next_frame(move |w, _| {
            let offset = -f32::from(scroll.0.borrow().base_handle.offset().y);
            println!(
                "{state} offset={} active={} root={} current={} ms={}",
                offset.round() as usize,
                w.is_window_active() as u8,
                focus.is_focused(w) as u8,
                KEYS.load(Ordering::Relaxed),
                elapsed_ms(),
            );
        });
    }
}
