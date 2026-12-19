//! LiveRoomPage.GridRight 的头像、昵称、站点与热度。站点图标和标题栏共享同一份图像。
use super::*;
use crate::room::popularity::flame;

pub(super) struct Heat {
    count: u64,
    label: gpui::SharedString,
    accessible: gpui::SharedString,
}

struct NameTip(gpui::SharedString);
impl Render for NameTip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        simple_live_fluent::tip_body()
            .max_w(px(320.))
            .child(self.0.clone())
    }
}

fn placeholder(p: Palette) -> Div {
    div()
        .size(px(48.))
        .flex_none()
        .rounded_full()
        .flex()
        .justify_center()
        .items_center()
        .bg(p.selected)
        .text_color(p.text)
        .child(simple_live_fluent::glyph("\u{e77b}", 24.))
}

fn host_card(p: Palette, title: gpui::SharedString, photo: Option<Div>, site: Div) -> Div {
    div()
        .w_full()
        .h(px(66.))
        .flex()
        .items_center()
        .flex_none()
        .gap(px(8.))
        .p(px(8.))
        .rounded(px(8.))
        .border_1()
        .border_color(p.line)
        .bg(surface::layer(p))
        .children(photo)
        .child(
            div()
                .min_w_0()
                .flex_1()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div()
                        .id("host-name")
                        .truncate()
                        .text_size(px(14.))
                        .line_height(px(20.))
                        .child(title.clone())
                        .when(!title.is_empty(), |el| {
                            el.tooltip(move |_, cx| cx.new(|_| NameTip(title.clone())).into())
                        }),
                )
                .child(site),
        )
}

#[cfg(feature = "client")]
pub(super) fn opening_host(p: Palette, anchor: &str) -> Div {
    host_card(
        p,
        anchor.to_owned().into(),
        Some(placeholder(p)),
        div().h(px(18.)),
    )
}

impl Panel {
    #[cfg(feature = "client")]
    pub(in crate::room) fn set_station(
        &mut self,
        badge: Option<(&'static str, Arc<Image>)>,
        host: &str,
        online: u64,
    ) {
        self.station = badge.map(|(label, icon)| (format!("{label}直播").into(), icon));
        self.host_name = host.to_owned().into();
        self.set_popularity(online);
    }

    #[cfg(feature = "client")]
    pub(in crate::room) fn set_popularity(&mut self, online: u64) {
        if self.online() != Some(online) {
            let label = crate::room::popularity::heat(online);
            self.popularity = Some(Heat {
                count: online,
                accessible: format!("热度 {label}").into(),
                label: label.into(),
            });
        }
    }

    pub(in crate::room) fn online(&self) -> Option<u64> {
        self.popularity.as_ref().map(|heat| heat.count)
    }

    pub(super) fn host(&self, frame: &mut AvatarFrame<'_>) -> Div {
        let p = self.palette;
        let photo = (self.width >= 160).then(|| {
            if self.station.is_some() || self.avatar.is_some() {
                frame
                    .draw(self.avatar.as_ref(), 48., placeholder(p))
                    .rounded_full()
                    .bg(p.surface)
            } else {
                div()
                    .size(px(48.))
                    .flex_none()
                    .child(img(self.logo.clone()).size_full())
            }
        });
        let heat = self
            .popularity
            .as_ref()
            .filter(|h| h.count > 0 && self.width >= 240);
        let mut site = div()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(4.))
            .text_size(px(12.))
            .line_height(px(18.))
            .text_color(p.dim);
        if let Some((label, logo)) = &self.station {
            site = site
                .child(img(logo.clone()).size(px(18.)).flex_none())
                .child(div().min_w_0().truncate().child(label.clone()));
        } else {
            site = site.child(div().min_w_0().truncate().child(if self.hls {
                "HLS"
            } else if self.decoder.is_some() {
                "HTTP-FLV"
            } else {
                "本地测试源"
            }));
        }
        host_card(p, self.host_name.clone(), photo, site).when_some(heat, |el, heat| {
            el.child(
                div()
                    .id("host-heat")
                    .flex()
                    .items_center()
                    .flex_none()
                    .aria_label(heat.accessible.clone())
                    .max_w(px(95.))
                    .gap(px(4.))
                    .child(flame(if p.high_contrast {
                        p.text
                    } else {
                        gpui::rgb(0xffa500)
                    }))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(13.))
                            .text_color(p.dim)
                            .child(heat.label.clone()),
                    ),
            )
        })
    }
}
