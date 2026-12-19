//! 在原窗口切换紧凑布局。窗口位置和置顶由 Linux 窗口管理器决定。
use super::*;
use gpui::{Pixels, Size};

pub(super) struct MiniWindow {
    previous: Size<Pixels>,
    pub(super) hovered: bool,
}

impl Player {
    pub(super) fn exit_mini(&mut self, w: &mut Window, _: &App) {
        if let Some(mini) = self.mini.take() {
            w.resize(mini.previous);
        }
    }

    pub(super) fn toggle_mini(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.mini.is_some() {
            self.exit_mini(w, cx);
            return;
        }
        // 最大化、全屏窗口由合成器管理，先退出对应模式再请求调整尺寸。
        if w.is_fullscreen() {
            w.toggle_fullscreen();
        } else if w.is_maximized() {
            w.zoom_window();
        }
        let previous = w.window_bounds().get_bounds().size;
        self.mini = Some(MiniWindow {
            previous,
            hovered: true,
        });
        let aspect = self.picture.as_ref().map_or(16. / 9., |p| p.aspect);
        w.resize(size(px(512.), px((512. / aspect).clamp(320., 720.))));
    }
}
