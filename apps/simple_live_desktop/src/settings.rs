use super::*;
use simple_live_store::PlayerDefaults;
mod cards;
mod editor;
mod keywords;
mod migration;
mod writer;
use crate::actions::Action;
use gpui::{ClickEvent, Div, Role, Stateful, anchored, deferred, div};
use simple_live_fluent::{combo_face, indicator, toggle};
pub(crate) use writer::Writer;

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Field {
    Theme,
    #[cfg(windows)]
    Material,
    Navigation,
    Decoder,
    AutoSwitchInterval,
}

const SWITCH_INTERVALS: [u16; 6] = [0, 5, 10, 15, 30, 60];
const SWITCH_LABELS: [&str; 6] = ["关闭", "5 分钟", "10 分钟", "15 分钟", "30 分钟", "60 分钟"];
const SWITCH_VALUES: [&str; 6] = ["0", "5", "10", "15", "30", "60"];

const THEMES: [(Theme, &str); 4] = [
    (Theme::System, "跟随系统"),
    (Theme::Light, "浅色"),
    (Theme::Dark, "深色"),
    (Theme::Contrast, "高对比度"),
];
#[cfg(windows)]
const MATERIALS: [Material; 3] = [Material::Mica, Material::Alt, Material::Solid];

impl Field {
    fn choices(self) -> &'static [&'static str] {
        #[cfg(windows)]
        const LABELS: [&str; 3] = [
            MATERIALS[0].label(),
            MATERIALS[1].label(),
            MATERIALS[2].label(),
        ];
        match self {
            Self::Theme => &[THEMES[0].1, THEMES[1].1, THEMES[2].1, THEMES[3].1],
            #[cfg(windows)]
            Self::Material => &LABELS,
            Self::Navigation => &["左侧", "顶部"],
            Self::Decoder if cfg!(target_os = "macos") => &["自动", "VideoToolbox", "软件解码"],
            Self::Decoder => &["自动", "硬件解码", "软件解码"],
            Self::AutoSwitchInterval => &SWITCH_LABELS,
        }
    }
    pub(super) fn current(self, home: &Home) -> usize {
        let p = &home.prefs;
        match self {
            Self::Theme => THEMES
                .iter()
                .position(|&(v, _)| v == p.theme)
                .unwrap_or_default(),
            #[cfg(windows)]
            Self::Material => MATERIALS
                .iter()
                .position(|&v| v == p.material)
                .unwrap_or_default(),
            Self::Navigation => usize::from(p.top_nav),
            Self::Decoder => DECODERS
                .iter()
                .position(|&d| d == home.form.player.decoder)
                .unwrap_or_default(),
            Self::AutoSwitchInterval => SWITCH_INTERVALS
                .iter()
                .position(|&m| m == p.auto_switch_minutes)
                .unwrap_or_default(),
        }
    }
}

const DECODERS: [&str; 3] = ["auto", "hardware", "software"];

impl Home {
    pub(super) fn choose_setting(&mut self, field: Field, index: usize, cx: &mut Context<Self>) {
        if index >= field.choices().len() {
            return;
        }
        self.select_setting(Some(Row::Combo(field)));
        let (key, value) = match field {
            Field::Theme => {
                self.prefs.theme = THEMES[index].0;
                ("theme", ["system", "light", "dark", "contrast"][index])
            }
            #[cfg(windows)]
            Field::Material => {
                self.prefs.material = MATERIALS[index];
                ("material", self.prefs.material.key())
            }
            Field::Navigation => {
                self.prefs.top_nav = index == 1;
                self.expanded = false;
                (
                    "navigation",
                    if self.prefs.top_nav { "top" } else { "left" },
                )
            }
            Field::Decoder => {
                self.edit_defaults(
                    PlayerDefaults {
                        decoder: DECODERS[index],
                        ..self.form.player.clone()
                    },
                    cx,
                );
                return;
            }
            Field::AutoSwitchInterval => {
                self.prefs.auto_switch_minutes = SWITCH_INTERVALS[index];
                ("auto_switch_minutes", SWITCH_VALUES[index])
            }
        };
        self.save_setting(key, value, cx);
    }

    pub(super) fn handle_options(
        &mut self,
        key: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((field, index)) = self.options else {
            return false;
        };
        let n = field.choices().len();
        match key {
            "escape" | "tab" => self.options = None,
            "up" => self.options = Some((field, (index + n - 1) % n)),
            "down" => self.options = Some((field, (index + 1) % n)),
            "enter" | "space" => self.handle(Action::Choose(field, index), w, cx),
            _ => return false,
        }
        cx.notify();
        true
    }

    fn options(&self, name: &'static str, field: Field, cx: &Context<Self>) -> Div {
        let p = self.palette;
        let current = field.current(self);
        let choices = field.choices();
        let selected = self.options.filter(|(f, _)| *f == field).map(|(_, i)| i);
        let face = self
            .button(name, name, Action::Options(field), cx)
            .px_0()
            .role(Role::ComboBox)
            .aria_expanded(selected.is_some())
            .aria_value(choices[current])
            .child(combo_face(choices[current], p.text, p.surface, p.line));
        let wrap = div().relative().child(face);
        let Some(focus) = selected else { return wrap };
        let mut menu = div()
            .id("open-settings")
            .role(Role::ListBox)
            .occlude()
            .w(px(136.))
            .p(px(4.))
            .rounded(px(8.))
            .border_1()
            .border_color(p.line)
            .bg(p.surface)
            .shadow_md()
            .on_mouse_down_out(cx.listener(|h, _, _, cx| {
                h.options = None;
                cx.notify();
            }));
        for (i, &choice) in choices.iter().enumerate() {
            menu = menu.child(
                simple_live_fluent::button(("setting-choice", i), choice, p.hover, p.selected)
                    .w_full()
                    .justify_start()
                    .role(Role::ListBoxOption)
                    .aria_selected(i == current)
                    .relative()
                    .when(i == focus, |e| e.bg(p.selected).aria_active_descendant())
                    .when(i == current, |e| e.child(indicator(p.accent)))
                    .child(choice)
                    .on_click(cx.listener(move |h, _: &ClickEvent, w, cx| {
                        cx.stop_propagation();
                        h.handle(Action::Choose(field, i), w, cx);
                    })),
            );
        }
        wrap.child(div().absolute().left_0().top_0().child(deferred(
            anchored().snap_to_window_with_margin(px(6.)).child(menu),
        )))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Row {
    Combo(Field),
    MouseBack,
    #[cfg(windows)]
    Gamepad,
    NewWindow,
    Muted,
    AutoSwitchOffline,
    Account,
    Danmaku,
    SuperChat,
    FontSize,
    Limit,
    Keywords,
    About,
    CheckUpdates,
    AutoUpdateCheck,
    Import,
    Report,
}

// 同一份顺序用于焦点导航、布局和 ScrollHandle 的子项索引。
const ROWS: &[Row] = &[
    Row::Combo(Field::Theme),
    #[cfg(windows)]
    Row::Combo(Field::Material),
    Row::Combo(Field::Navigation),
    Row::MouseBack,
    #[cfg(windows)]
    Row::Gamepad,
    Row::NewWindow,
    Row::Combo(Field::Decoder),
    Row::Muted,
    Row::AutoSwitchOffline,
    Row::Combo(Field::AutoSwitchInterval),
    Row::Account,
    Row::Danmaku,
    Row::SuperChat,
    Row::FontSize,
    Row::Limit,
    Row::Keywords,
    Row::About,
    Row::CheckUpdates,
    Row::AutoUpdateCheck,
    Row::Import,
    Row::Report,
];

fn rows(hide_account: bool) -> impl DoubleEndedIterator<Item = Row> + Clone {
    ROWS.iter()
        .copied()
        .filter(|&r| cfg!(windows) || !matches!(r, Row::Import | Row::Report))
        .filter(move |&r| !hide_account || r != Row::Account)
}

impl Home {
    fn settings_rows(&self) -> impl DoubleEndedIterator<Item = Row> + Clone + use<> {
        rows(self.hide_account())
    }
}

impl Row {
    fn caption(self) -> (&'static str, &'static str) {
        match self {
            Self::Combo(Field::Theme) => ("显示模式", "切换深色与浅色模式"),
            #[cfg(windows)]
            Self::Combo(Field::Material) => ("背景材质", ""),
            Self::Combo(Field::Navigation) => ("导航栏位置", "首页导航栏位置"),
            Self::MouseBack => ("鼠标侧键返回", "按鼠标侧键返回上一页"),
            #[cfg(windows)]
            Self::Gamepad => ("手柄操作", "切换鼠标或手柄操作"),
            Self::NewWindow => ("新窗口播放", "使用新窗口打开直播间"),
            Self::Combo(Field::Decoder) if cfg!(target_os = "macos") => {
                ("视频解码器", "自动模式优先使用 VideoToolbox 硬件解码")
            }
            Self::Combo(Field::Decoder) if cfg!(target_os = "linux") => {
                ("视频解码器", "自动模式优先使用 NVDEC 或 VA-API 硬件解码")
            }
            Self::Combo(Field::Decoder) => ("视频解码器", "播放失败可尝试修改此选项"),
            Self::Muted => ("默认静音", ""),
            Self::AutoSwitchOffline => (
                "下播后自动换台",
                "当前主播确认下播时自动切换至下一个在播关注",
            ),
            Self::Combo(Field::AutoSwitchInterval) => {
                ("定时自动换台", "按固定间隔自动切换至下一个在播关注")
            }
            Self::Account => ("账号管理", ""),
            Self::Danmaku => ("弹幕", "默认开启弹幕"),
            Self::SuperChat => ("保留醒目留言", "开启后不自动清理到期醒目留言"),
            Self::FontSize => ("互动文字大小", "互动聊天字体大小"),
            Self::Limit => ("互动自动清理", "互动聊天到指定条数自动清理"),
            Self::Keywords => ("屏蔽关键字", ""),
            Self::About => (
                APP_NAME,
                concat!(
                    "版本 ",
                    env!("CARGO_PKG_VERSION"),
                    " · ",
                    env!("CARGO_PKG_LICENSE")
                ),
            ),
            Self::CheckUpdates => ("版本更新", "检查 GitHub 上的最新正式版"),
            Self::AutoUpdateCheck => ("启动时自动检查更新", "发现新版本时提醒我"),
            Self::Import => ("导入 UWP 数据", ""),
            Self::Report => ("UWP 导入记录", ""),
        }
    }

    fn action(self) -> Action {
        match self {
            Self::Combo(field) => Action::Options(field),
            Self::Report => Action::ImportReport,
            Self::Import => Action::Import,
            _ => Action::Setting(Command::Activate(self)),
        }
    }
}

#[derive(Clone)]
pub(super) enum Command {
    Activate(Row),
    Step(Row, i32),
    Commit,
    Remove(String),
    Project,
    Releases,
}

pub(super) struct Form {
    pub(super) writer: Writer,
    player: PlayerDefaults,
    revision: u64,
    waiting_for_save: bool,
    show_log: bool,
    start: std::time::Instant,
    events: std::collections::VecDeque<(u64, &'static str)>,
    scroll: gpui::ScrollHandle,
    keyword_scroll: gpui::ScrollHandle,
    keyword_focus: keywords::KeywordFocus,
    active: Option<Row>,
    editor: Option<(Row, search::Search)>,
}
impl Form {
    pub(super) fn new(player: PlayerDefaults, writer: Writer) -> Self {
        Self {
            player,
            writer,
            waiting_for_save: false,
            show_log: false,
            events: Default::default(),
            start: std::time::Instant::now(),
            revision: 0,
            active: None,
            scroll: Default::default(),
            keyword_scroll: Default::default(),
            keyword_focus: Default::default(),
            editor: None,
        }
    }
    pub(super) fn for_room(&self) -> Self {
        Self::new(PlayerDefaults::default(), self.writer.clone())
    }

    pub(super) fn record(&mut self, event: &'static str) {
        if self.events.len() >= 48 {
            self.events.pop_front();
        }
        self.events
            .push_back((self.start.elapsed().as_secs(), event));
    }
    pub(super) fn editing(&self) -> bool {
        self.editor.is_some()
    }
    pub(super) fn placeholder(&self) -> &'static str {
        match self.editor.as_ref().map(|(row, _)| row) {
            Some(Row::FontSize) => "文字大小",
            Some(Row::Limit) => "清理条数",
            _ => "输入关键字",
        }
    }
}
