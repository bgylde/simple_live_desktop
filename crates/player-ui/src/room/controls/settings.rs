use super::{Action, Layout, Room};
use gpui::{Context, Div, MouseButton, Role, Stateful, div, prelude::*, px, rgba};
use simple_live_danmaku::{Effect, Settings};
use simple_live_fluent::{combo_face, glyph, toggle};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Setting {
    Top,
    Area,
    Scale,
    Speed,
    Opacity,
    Style,
    Bold,
    Color,
    BlockEmotes,
}

fn name(effect: Effect) -> &'static str {
    match effect {
        Effect::Outline => "描边",
        Effect::Shadow => "阴影",
        Effect::Projection => "投影",
        Effect::None => "无边",
    }
}

impl Setting {
    pub(crate) const ALL: [Self; 9] = [
        Self::Top,
        Self::Area,
        Self::Scale,
        Self::Speed,
        Self::Opacity,
        Self::Style,
        Self::Bold,
        Self::Color,
        Self::BlockEmotes,
    ];

    pub(in crate::room) fn action(self) -> Action {
        if self == Self::Style {
            Action::EffectMenu
        } else {
            Action::Adjust(self, 1)
        }
    }

    pub(in crate::room) fn label(self) -> &'static str {
        match self {
            Self::Top => "弹幕顶部距离",
            Self::Area => "弹幕显示区域",
            Self::Scale => "弹幕缩放",
            Self::Speed => "弹幕速度",
            Self::Opacity => "弹幕透明度",
            Self::Style => "弹幕样式",
            Self::Bold => "字体加粗",
            Self::Color => "彩色弹幕",
            Self::BlockEmotes => "屏蔽图片表情",
        }
    }

    pub(in crate::room) fn display(self, s: &Settings) -> String {
        if let Some((value, ..)) = self.range(s) {
            return match self {
                Self::Top => format!("{value} DIP"),
                Self::Speed => format!("{value} 秒"),
                _ => format!("{value}%"),
            };
        }
        if self == Self::Style {
            return name(s.effect).into();
        }
        let enabled = if self == Self::Bold {
            s.bold
        } else if self == Self::BlockEmotes {
            s.block_emotes
        } else {
            s.colored
        };
        if enabled { "开" } else { "关" }.into()
    }

    /// 数值、最小值、最大值及按键/拖动步长，与桌面 XAML Slider 一致。
    pub(in crate::room) fn range(self, s: &Settings) -> Option<(u16, u16, u16, u16)> {
        Some(match self {
            Self::Top => (s.top, 0, 100, 4),
            Self::Area => (s.area, 10, 100, 10),
            Self::Scale => (s.scale, 10, 200, 5),
            Self::Speed => (s.duration, 1, 25, 1),
            Self::Opacity => (s.opacity, 10, 100, 10),
            _ => return None,
        })
    }

    // LiveRoomVM 的 Xbox 列表。保留原有顺序和单位，尤其是桌面滑块无法选中的 75% 与 25%。
    fn presets(self) -> &'static [(u16, &'static str)] {
        match self {
            Self::Area => &[(100, ""), (75, ""), (50, ""), (25, "")],
            Self::Opacity => &[
                (100, ""),
                (90, ""),
                (80, ""),
                (70, ""),
                (60, ""),
                (50, ""),
                (40, ""),
                (30, ""),
                (20, ""),
                (10, ""),
            ],
            Self::Speed => &[
                (2, "极快"),
                (4, "很快"),
                (6, "较快"),
                (8, "快"),
                (10, "正常"),
                (12, "慢"),
                (14, "较慢"),
                (16, "很慢"),
                (18, "极慢"),
            ],
            Self::Scale => &[
                (20, "极小"),
                (60, "很小"),
                (80, "较小"),
                (90, "小"),
                (100, "正常"),
                (110, "大"),
                (120, "较大"),
                (140, "很大"),
                (180, "极大"),
                (200, "特大"),
            ],
            _ => &[],
        }
    }

    // 自定义值放在首行并选中。进入菜单、返回或直接确认均不能让旧值吸附到邻近预设。
    fn choices(self, settings: &Settings) -> impl Iterator<Item = (u16, &'static str)> + use<> {
        let rows = self.presets();
        let custom = self
            .range(settings)
            .filter(|(value, ..)| !rows.is_empty() && !rows.iter().any(|(v, _)| v == value))
            .map(|(value, ..)| (value, "自定义"));
        custom.into_iter().chain(rows.iter().copied())
    }

    pub(in crate::room) fn preset_count(self, settings: &Settings) -> usize {
        self.choices(settings).count()
    }

    pub(in crate::room) fn preset_entry(
        self,
        settings: &Settings,
        i: usize,
    ) -> Option<(String, bool, Action)> {
        let (value, name) = self.choices(settings).nth(i)?;
        let current = self.range(settings)?.0;
        let unit = if self == Self::Speed { " 秒" } else { "%" };
        let text = if name.is_empty() {
            format!("{value}{unit}")
        } else {
            format!("{name} · {value}{unit}")
        };
        Some((text, value == current, Action::Preset(self, value)))
    }

    pub(in crate::room) fn apply_preset(self, settings: &mut Settings, value: u16) -> bool {
        if !self.choices(settings).any(|(v, _)| v == value) {
            return false;
        }
        self.assign(settings, value);
        true
    }

    fn assign(self, s: &mut Settings, value: u16) {
        match self {
            Self::Top => s.top = value,
            Self::Area => s.area = value,
            Self::Scale => s.scale = value,
            Self::Speed => s.duration = value,
            Self::Opacity => s.opacity = value,
            _ => {}
        }
    }

    pub(crate) fn drag(self, s: &mut Settings, fraction: f32) {
        if let Some((_, min, max, step)) = self.range(s) {
            let steps = f32::from((max - min) / step);
            self.assign(
                s,
                min + step * (fraction.clamp(0., 1.) * steps).round() as u16,
            );
        }
    }

    pub(crate) fn adjust(self, s: &mut Settings, direction: i8) {
        if let Some((value, min, max, step)) = self.range(s) {
            let n = value.saturating_add_signed(i16::from(direction) * step as i16);
            self.assign(s, n.clamp(min, max));
            return;
        }
        match self {
            Self::Style => {
                let i = (s.effect as isize + isize::from(direction))
                    .rem_euclid(Effect::ALL.len() as isize);
                s.effect = Effect::ALL[i as usize];
            }
            Self::Bold => s.bold = !s.bold,
            Self::Color => s.colored = !s.colored,
            Self::BlockEmotes => s.block_emotes = !s.block_emotes,
            _ => {}
        }
    }
}

const SLIDER_HEIGHT: f32 = 48.;
const STYLE_HEIGHT: f32 = 62.;
const TOGGLE_HEIGHT: f32 = 38.;

impl Setting {
    fn height(self) -> f32 {
        match self {
            Self::Style => STYLE_HEIGHT,
            Self::Bold | Self::Color | Self::BlockEmotes => TOGGLE_HEIGHT,
            _ => SLIDER_HEIGHT,
        }
    }
}

struct MenuLayout {
    height: f32,
    padding: f32,
    footer: f32,
}

impl MenuLayout {
    fn fit(video_height: f32) -> Self {
        let available = (video_height - 64.).clamp(98., 484.);
        if available >= 484. {
            return Self {
                height: 484.,
                padding: 10.,
                footer: 40.,
            };
        }
        // 保留 2 DIP 边框和完整操作栏。打开时按整行收口，避免底栏截断滑块。
        let padding = 4.;
        let footer = 36.;
        let mut height = padding * 2. + footer + 2.;
        for setting in Setting::ALL {
            let next = height + setting.height();
            if next > available {
                break;
            }
            height = next;
        }
        Self {
            height: (height + 4.).min(available),
            padding,
            footer,
        }
    }
}

impl Room {
    pub(in crate::room) fn setting_row(
        &self,
        s: Setting,
        left: f32,
        width: f32,
        cx: &Context<Self>,
    ) -> Div {
        let p = self.palette;
        let label = s.label();
        let action = s.action();
        let row = div().w_full().flex_none().flex().flex_col();
        if s == Setting::Style {
            let current = name(self.settings.effect);
            return row.h(px(s.height())).gap(px(4.)).child(label).child(
                self.button(action, label, cx)
                    .role(Role::ComboBox)
                    .aria_value(current)
                    .aria_expanded(self.menu && self.ui.effect_open)
                    .w_full()
                    .h(px(36.))
                    .px_0()
                    .child(
                        combo_face(current, p.text, p.surface, p.line)
                            .w_full()
                            .hover(|el| el.bg(p.hover)),
                    ),
            );
        }
        let Some((value, min, max, _)) = s.range(&self.settings) else {
            let on = if s == Setting::Bold {
                self.settings.bold
            } else if s == Setting::BlockEmotes {
                self.settings.block_emotes
            } else {
                self.settings.colored
            };
            return row.h(px(s.height())).child(
                self.button(action, label, cx)
                    .role(Role::Switch)
                    .aria_toggled(on.into())
                    .w_full()
                    .h(px(34.))
                    .justify_between()
                    .aria_label(format!("{label} {}", if on { "开" } else { "关" }))
                    .child(label)
                    .child(toggle(on, p.accent, p.text)),
            );
        };
        let value_text = s.display(&self.settings);
        let progress = f32::from(value - min) / f32::from(max - min);
        row.h(px(s.height()))
            .child(
                div()
                    .w_full()
                    .flex()
                    .justify_between()
                    .child(label)
                    .child(div().text_color(p.dim).child(value_text.clone())),
            )
            .child(
                div()
                    .id(label)
                    .role(Role::Slider)
                    .aria_label(label)
                    .aria_value(value_text)
                    .relative()
                    .w_full()
                    .h(px(26.))
                    .cursor_pointer()
                    .border_1()
                    .border_color(if self.keyboard_focus == Some(action) {
                        p.accent
                    } else {
                        rgba(0)
                    })
                    .rounded(px(4.))
                    .child(simple_live_fluent::slider_rail(
                        width, progress, p.dim, p.accent, p.surface,
                    ))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |room, event: &gpui::MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            room.focus.focus(window, cx);
                            let station = room.station_labels().is_some();
                            if let Some(drawer) = room.ui.drawer.as_mut() {
                                drawer.focus_setting(s, room.live.is_some(), station, room.mode);
                            } else {
                                room.keyboard_focus = Some(action);
                            }
                            room.ui.effect_open = false;
                            room.ui.slider = Some((s, left, width));
                            room.set_slider(f32::from(event.position.x), cx);
                            cx.notify();
                        }),
                    ),
            )
    }

    pub(in crate::room) fn popup(&self, layout: Layout, cx: &Context<Self>) -> Stateful<Div> {
        let p = self.palette;
        // 桌面 XAML 的 240 DIP 内容区。窄窗仍允许滚动和键盘逐项调节。
        let width = (layout.video_w - 16.).clamp(160., 270.);
        // 齿轮中心在 x=70，上方对齐视频左边距，避免遮住右侧互动栏。
        let left = 8.;
        let MenuLayout {
            height,
            padding,
            footer,
        } = MenuLayout::fit(layout.video_h);
        let button = |action, label| {
            self.button(action, label, cx)
                .w(px(match action {
                    Action::MenuToggle if width >= 228. => 122.,
                    Action::MenuToggle => 52.,
                    Action::Reset => 32.,
                    _ => 44.,
                }))
                .h(px(32.))
                .px(px(4.))
        };
        self.flyout("popup", cx)
            .left(px(left))
            .bottom(px(layout.height - layout.video_h + 56.))
            .w(px(width))
            .h(px(height))
            .rounded(px(8.))
            .border_1()
            .border_color(p.line)
            .bg(p.surface)
            .when(!p.opaque, |s| s.shadow_lg())
            .px(px(14.))
            .py(px(padding))
            .flex()
            .flex_col()
            .text_size(px(14.))
            .child(
                div()
                    .id("comment-settings")
                    .min_h_0()
                    .flex_1()
                    .overflow_y_scroll()
                    .track_scroll(&self.ui.scroll)
                    .children(
                        Setting::ALL.map(|s| self.setting_row(s, left + 24., width - 48., cx)),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .h(px(footer))
                    .border_t_1()
                    .border_color(p.line)
                    .child(
                        button(Action::MenuToggle, "弹幕开关")
                            .role(Role::Switch)
                            .aria_toggled(self.enabled.into())
                            .aria_label(if self.enabled {
                                "关闭弹幕"
                            } else {
                                "开启弹幕"
                            })
                            .gap(px(7.))
                            .when(width >= 228., |el| el.child("弹幕开关"))
                            .child(toggle(self.enabled, p.accent, p.text)),
                    )
                    .child(button(Action::Reset, "恢复默认").child(glyph("\u{e777}", 15.)))
                    .child(
                        button(Action::Menu, "完成")
                            .text_color(p.accent)
                            .child("完成"),
                    ),
            )
            .when(self.ui.effect_open, |root| {
                let line_h = ((height - 10.) / 4.).min(34.);
                root.child(
                    div()
                        .id("dismiss-danmaku-effect")
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .occlude()
                        .on_click(cx.listener(|room, _, window, cx| {
                            cx.stop_propagation();
                            room.activate(Action::EffectMenu, window, cx);
                        })),
                )
                .child(
                    div()
                        .id("danmaku-effect-list")
                        .role(Role::ListBox)
                        .aria_label(Setting::Style.label())
                        .absolute()
                        .occlude()
                        .left(px(9.))
                        .right(px(9.))
                        .bottom(px((height - line_h * 4. - 10.).clamp(0., 124.)))
                        .p(px(4.))
                        .border_1()
                        .border_color(p.line)
                        .rounded(px(6.))
                        .bg(p.surface)
                        .when(!p.opaque, |s| s.shadow_md())
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .children(Effect::ALL.map(|effect| {
                            let active = effect == self.settings.effect;
                            self.button(Action::Effect(effect), name(effect), cx)
                                .role(Role::ListBoxOption)
                                .aria_selected(active)
                                .w_full()
                                .h(px(line_h))
                                .px(px(8.))
                                .justify_between()
                                .when(active, |el| el.bg(p.selected))
                                .child(name(effect))
                                .when(active, |el| {
                                    el.child(glyph("\u{e73e}", 13.).text_color(p.accent))
                                })
                        })),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_menu_leaves_full_slider_rows_above_the_footer() {
        for (video, count) in [(182., 1), (212., 2), (260., 3), (472., 7), (600., 9)] {
            let menu = MenuLayout::fit(video);
            let body = menu.height - 2. * menu.padding - 2. - menu.footer;
            let rows = Setting::ALL[..count]
                .iter()
                .map(|s| s.height())
                .sum::<f32>();
            assert!((0. ..=6.).contains(&(body - rows)));
            assert!(menu.height <= video - 64.);
        }
    }

    #[test]
    fn settings_keyboard_and_pointer_steps_are_identical() {
        let mut s = Settings::default();
        for k in Setting::ALL {
            if let Some((_, min, max, step)) = k.range(&s) {
                k.drag(&mut s, -1.);
                assert_eq!(k.range(&s).unwrap().0, min);
                k.adjust(&mut s, 1);
                assert_eq!(k.range(&s).unwrap().0, min + step);
                k.drag(&mut s, 2.);
                assert_eq!(k.range(&s).unwrap().0, max);
                k.adjust(&mut s, 1);
                assert_eq!(k.range(&s).unwrap().0, max);
            }
        }
        assert_eq!(
            [s.top, s.area, s.scale, s.duration, s.opacity],
            [100, 100, 200, 25, 100]
        );
        Setting::Top.drag(&mut s, 0.51);
        assert_eq!(s.top, 52);
    }

    #[test]
    fn xbox_presets_keep_uwp_order_and_only_commit_the_chosen_field() {
        let initial = Settings::default();
        for (setting, values) in [
            (Setting::Area, &[100, 75, 50, 25][..]),
            (Setting::Opacity, &[100, 90, 80, 70, 60, 50, 40, 30, 20, 10]),
            (Setting::Speed, &[2, 4, 6, 8, 10, 12, 14, 16, 18]),
            (
                Setting::Scale,
                &[20, 60, 80, 90, 100, 110, 120, 140, 180, 200],
            ),
        ] {
            assert_eq!(setting.preset_count(&initial), values.len());
            assert!(setting.preset_entry(&initial, values.len()).is_none());
            for (i, &value) in values.iter().enumerate() {
                let (_, active, action) = setting.preset_entry(&initial, i).unwrap();
                assert_eq!(active, value == setting.range(&initial).unwrap().0);
                assert_eq!(action, Action::Preset(setting, value));
                let mut result = initial;
                assert!(setting.apply_preset(&mut result, value));
                assert_eq!(setting.range(&result).unwrap().0, value);
                assert_eq!(result, result.normalized());
                setting.assign(&mut result, setting.range(&initial).unwrap().0);
                assert_eq!(result, initial);
            }
        }
        for setting in [Setting::Top, Setting::Color, Setting::Bold, Setting::Style] {
            assert_eq!(setting.preset_count(&initial), 0);
        }
    }

    #[test]
    fn custom_slider_value_remains_selected_until_a_different_preset_is_confirmed() {
        let mut settings = Settings {
            area: 60,
            duration: 7,
            scale: 115,
            ..Settings::default()
        };
        let initial = settings;
        for setting in [Setting::Area, Setting::Speed, Setting::Scale] {
            let (name, active, action) = setting.preset_entry(&settings, 0).unwrap();
            assert!(active && name.starts_with("自定义"));
            let Action::Preset(_, value) = action else {
                panic!("expected preset")
            };
            assert!(setting.apply_preset(&mut settings, value));
            assert!(!setting.apply_preset(&mut settings, 0));
            assert_eq!(initial, settings);
        }
        assert!(Setting::Area.apply_preset(&mut settings, 75));
        assert_eq!(Setting::Area.preset_count(&settings), 4);
        assert_eq!(Setting::Area.preset_entry(&settings, 1).unwrap().0, "75%");
        assert!(!Setting::Area.apply_preset(&mut settings, 60));
        assert_eq!(settings.area, 75);
    }

    #[test]
    fn effect_menu_wraps_without_altering_switches() {
        let mut s = Settings::default();
        Setting::Style.adjust(&mut s, -1);
        assert_eq!(s.effect, Effect::None);
        for effect in Effect::ALL {
            Setting::Style.adjust(&mut s, 1);
            assert_eq!(s.effect, effect);
        }
        assert!(!s.bold && s.colored);
    }
}
