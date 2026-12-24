//! 搜索、设置和同步表单共用的单行编辑框。各页面负责提交与取消。
use gpui::{Context, Div, KeyDownEvent, Stateful, Window, prelude::*, px};
use simple_live_fluent::text_field::FieldOwner;
pub(super) use simple_live_fluent::text_field::TextField as Search;

use crate::Home;
use crate::entry::EMPTY_QUERY;

impl FieldOwner for Home {
    fn field(&mut self) -> &mut Search {
        &mut self.input
    }
    fn field_pressed(&mut self, window: &Window, _: &mut Context<Self>) {
        self.navigation.clear();
        if self.toolbar_search() {
            self.options = None;
        } else if self.prefs.top_nav && self.top_bar(window).search {
            self.expanded = true;
            self.options = None;
        }
    }
    fn field_changed(&mut self) {
        self.account.clear_cookie_error();
    }
}

impl Home {
    // 搜索、设置和同步共用输入法状态，同一帧只能有一个编辑框挂到窗口上。
    pub(super) fn toolbar_search(&self) -> bool {
        cfg!(not(windows))
            && !self.prefs.top_nav
            && !self.page.detail()
            && self.offair.is_none()
            && self.opening.is_none()
            && !self.form.editing()
            && self.remote.field.is_none()
            && !self.account.cookie_editing()
    }

    pub(super) fn edit_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.edit_field_key(event, window, cx)
    }

    pub(super) fn search_field(&self, window: &Window, cx: &Context<Self>) -> Stateful<Div> {
        // 窄窗遮住正文提示。用原有输入框的占位区，不增加侧栏高度。
        let invalid = self.pane(window).overlay && self.notice.as_deref() == Some(EMPTY_QUERY);
        let placeholder = match self.remote.field {
            _ if invalid => EMPTY_QUERY,
            Some(crate::remote::Field::Url) => "https:// 或内网 http://192.168.x.x",
            Some(crate::remote::Field::DavUser) => "WebDAV 用户名（匿名留空）",
            Some(crate::remote::Field::DavPass) => "WebDAV 密码（加密保存）",
            Some(crate::remote::Field::Address) => "对方设备的局域网 IPv4 地址",
            None if self.account.cookie_site().is_some() => {
                match self.account.cookie_site().unwrap() {
                    simple_live_sites::SiteId::Bilibili => "粘贴或输入哔哩哔哩 Cookie",
                    simple_live_sites::SiteId::Douyu => "粘贴或输入斗鱼 Cookie",
                    simple_live_sites::SiteId::Huya => "粘贴或输入虎牙 Cookie",
                    simple_live_sites::SiteId::Douyin => "粘贴或输入抖音 Cookie 或 ttwid",
                }
            }
            None if self.form.editing() => self.form.placeholder(),
            None if matches!(self.page, crate::Page::Search(_)) && !self.expanded => {
                "输入关键字搜索直播间"
            }
            None if self.toolbar_search() && window.viewport_size().width < px(605.) => {
                "搜索或进房"
            }
            None if self.toolbar_search() => "搜索直播或输入房间号",
            None => "链接跳转或关键字搜索",
        };
        self.input
            .element(
                "desktop-search",
                placeholder,
                self.palette.into(),
                window,
                cx,
            )
            // 输入全为空白时控件不绘制占位符，保留空白和原选区并在框内提示。
            .when(invalid && !self.input.value().is_empty(), |field| {
                field.child(gpui::div().flex_none().child(EMPTY_QUERY))
            })
            .w(px(232.))
    }
}
