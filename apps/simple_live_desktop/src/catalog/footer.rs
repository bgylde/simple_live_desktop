use super::*;
use crate::actions::Action;
use gpui::{Div, Role, div};

#[derive(Debug, PartialEq, Eq)]
enum Footer<'a> {
    Loading,
    Error(&'a str),
}

fn footer<'a>(page: &Page, count: usize, busy: bool, error: Option<&'a str>) -> Option<Footer<'a>> {
    if count == 0 || matches!(page, Page::Settings | Page::Sync) {
        // 首次加载和空态由 Home::empty 负责。
        None
    } else if busy {
        Some(Footer::Loading)
    } else {
        error.map(Footer::Error)
    }
}

impl Home {
    pub(crate) fn list_footer(&self, cx: &Context<Self>) -> Option<Div> {
        let state = footer(
            &self.page,
            self.entries.len(),
            self.loading.busy(),
            self.error.as_deref(),
        )?;
        let p = self.palette;
        // 不参与虚拟列表排版，不能因正在加载而改变滚动边界、触发下一轮请求。
        let base = div()
            .absolute()
            .bottom(px(10.))
            .left(px(12.))
            .right(px(12.))
            .flex()
            .items_center()
            .justify_center();
        let panel = div()
            .flex()
            .occlude()
            .items_center()
            .justify_center()
            .bg(p.surface)
            .border_1()
            .border_color(p.line)
            .shadow_sm();
        Some(match state {
            Footer::Loading => {
                let ring = simple_live_fluent::progress_ring("list-loading", p.accent, 24.);
                base.child(
                    panel
                        .id("list-progress")
                        .role(Role::ProgressIndicator)
                        .aria_label("加载中")
                        .size(px(36.))
                        .rounded_full()
                        .child(ring),
                )
            }
            Footer::Error(message) => {
                let retry = self
                    .button(
                        "retry-list",
                        "重试",
                        Action::RetryList(self.catalog.epoch),
                        cx,
                    )
                    .text_color(p.accent)
                    .child(simple_live_fluent::glyph("\u{e72c}", 14.))
                    .child("重试");
                base.right(px(72.)).child(
                    panel
                        .min_w_0()
                        .rounded(px(6.))
                        .pl(px(10.))
                        .pr(px(2.))
                        .gap(px(6.))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(13.))
                                .child(message.to_owned()),
                        )
                        .child(retry),
                )
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn existing_lists_show_progress_and_errors_including_local_pages() {
        for page in [
            Page::Favorites,
            Page::History,
            Page::Home,
            Page::Search("模拟".into()),
        ] {
            assert_eq!(footer(&page, 0, true, None), None);
            assert_eq!(footer(&page, 0, false, Some("失败")), None);
            assert_eq!(footer(&page, 60, true, Some("失败")), Some(Footer::Loading));
            assert_eq!(
                footer(&page, 60, false, Some("失败")),
                Some(Footer::Error("失败"))
            );
            assert_eq!(footer(&page, 120, false, None), None);
        }
        for page in [Page::Settings, Page::Sync] {
            assert_eq!(footer(&page, 60, true, None), None);
        }
    }
}
