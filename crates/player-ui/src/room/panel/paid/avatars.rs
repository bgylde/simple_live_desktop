//! 同一房间的侧栏和手柄视图共享一份头像。只在留言视图打开时按新到旧加载。
use super::{Entry, Notices, Palette};
use crate::room::{
    client::NoticeLoader,
    panel::{AvatarFrame, Panel, face::Avatar},
};
use gpui::{Context, Div, RenderImage, Task, div, prelude::*, px};
use simple_live_chat::NoticeAvatar;
use std::{collections::HashMap, sync::Arc};

type Image = Arc<RenderImage>;

fn thumbnail(image: &Image) -> bool {
    let size = image.size(0);
    image.frame_count() == 1
        && (1..=100).contains(&size.width.0)
        && (1..=100).contains(&size.height.0)
        && image
            .as_bytes(0)
            .is_some_and(|bytes| bytes.len() <= 100 * 100 * 4)
}

#[derive(Default)]
pub(super) struct Avatars {
    loader: Option<NoticeLoader>,
    // 只缓存仍有留言引用的键（最多 60 个），None 为失败缓存。每个房间至多一项在途。
    images: HashMap<NoticeAvatar, Option<Avatar>>,
    active: Option<(NoticeAvatar, Task<()>)>,
    pub(super) changed: bool,
    waiting: bool,
}

impl Avatars {
    fn reconcile(&mut self, entries: &[Entry], mut release: impl FnMut(Image)) {
        if !self.changed {
            return;
        }
        self.changed = false;
        self.waiting = true;
        let present = |key: &NoticeAvatar| entries.iter().any(|e| e.avatar.as_ref() == Some(key));
        if self.active.as_ref().is_some_and(|(key, _)| !present(key)) {
            self.active = None;
        }
        self.images.retain(|key, image| {
            if present(key) {
                return true;
            }
            if let Some(img) = image.take() {
                release(img.image);
            }
            false
        });
    }

    fn next(&mut self, entries: &[Entry], shown: bool) -> Option<NoticeAvatar> {
        if !shown {
            // 任务释放同时取消后台 Future，下载器通过一次性通道立即中止网络请求。
            self.active = None;
            return None;
        }
        if self.active.is_some() || !self.waiting {
            return None;
        }
        let next = entries
            .iter()
            .filter_map(|e| e.avatar.as_ref())
            .find(|key| !self.images.contains_key(*key))
            .cloned();
        self.waiting = next.is_some();
        next
    }

    pub(super) fn header(
        &self,
        item: &Entry,
        text: Div,
        p: Palette,
        frame: &mut AvatarFrame<'_>,
    ) -> Div {
        let face = item
            .avatar
            .as_ref()
            .and_then(|key| self.images.get(key)?.as_ref());
        let icon = frame.draw(
            face,
            32.,
            div()
                .size(px(32.))
                .rounded_full()
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(p.surface)
                .text_color(p.dim)
                .when(p.high_contrast, |v| {
                    v.border_1().border_color(p.text).text_color(p.text)
                })
                .child(simple_live_fluent::glyph("\u{e77b}", 17.)),
        );
        // 窄侧栏允许头像和文字分行，避免挤掉金额与倒计时。
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .pl(px(8.))
            .gap(px(4.))
            .child(icon)
            .child(text.flex_1().min_w(px(60.)))
    }
}

impl Panel {
    pub(in crate::room) fn attach_notice_avatars(
        &mut self,
        loader: NoticeLoader,
        cx: &Context<Self>,
    ) {
        self.paid.avatars.loader = Some(loader);
        cx.on_release(|panel, cx| {
            let avatars = &mut panel.paid.avatars;
            avatars.active = None;
            for image in avatars.images.drain().filter_map(|(_, image)| image) {
                cx.drop_image(image.image, None);
            }
        })
        .detach();
    }
}

impl Notices {
    pub(in crate::room::panel) fn tick_avatars(&mut self, shown: bool, cx: &mut Context<Panel>) {
        let avatars = &mut self.avatars;
        if avatars.loader.is_none() {
            return;
        }
        avatars.reconcile(&self.entries, |image| cx.drop_image(image, None));
        let Some(key) = avatars.next(&self.entries, shown) else {
            return;
        };
        let Some(loader) = &avatars.loader else {
            return;
        };
        let load = cx.background_executor().spawn(loader(key.url().to_owned()));
        let id = key.clone();
        let task = cx.spawn(async move |panel, cx| {
            let image = load.await.filter(thumbnail);
            let _ = panel.update(cx, |panel, cx| {
                let paid = &mut panel.paid;
                let pool = &mut paid.avatars;
                if pool.active.as_ref().is_none_or(|(k, _)| k != &id) {
                    return;
                }
                pool.active = None;
                if paid.entries.iter().any(|e| e.avatar.as_ref() == Some(&id)) {
                    let ready = image.is_some();
                    pool.images
                        .insert(id, image.map(|i| Avatar::new(i, cx.reduce_motion())));
                    if ready {
                        cx.notify();
                    }
                }
            });
        });
        avatars.active = Some((key, task));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use simple_live_chat::Message;

    fn face(shard: u64) -> NoticeAvatar {
        NoticeAvatar::parse(&format!(
            "https://i{shard}.hdslb.com/bfs/face/0123456789abcdef0123456789abcdef01234567.png"
        ))
        .unwrap()
    }

    fn row(id: u64, avatar: Option<NoticeAvatar>) -> Message {
        Message::SuperChat {
            id: Some(id),
            avatar,
            user: "合成昵称".into(),
            text: "离线留言".into(),
            price: 30,
            start_time: 100 + id,
            end_time: 160 + id,
            color: 0xffffff,
            bottom_color: 0x0,
        }
    }

    #[test]
    fn snapshot_enriches_live_entry_without_duplicate_or_untrusted_replacement() {
        let mut paid = Notices::default();
        paid.receive(vec![row(1, None)]);
        paid.complete(Ok(vec![row(1, Some(face(0)))]));
        paid.receive(vec![row(1, Some(face(1)))]);
        assert_eq!(paid.len(), 1);
        assert_eq!(paid.entries[0].avatar, Some(face(0)));
        paid.complete(Ok(vec![row(2, None)]));
        paid.receive(vec![row(2, Some(face(1)))]);
        assert_eq!(paid.len(), 2);
        assert_eq!(paid.entries[0].avatar, Some(face(1)));
    }

    #[test]
    fn only_one_visible_request_cancel_on_hide_and_cache_failures() {
        let mut paid = Notices::default();
        paid.merge(
            vec![
                row(1, Some(face(0))),
                row(2, Some(face(1))),
                row(3, Some(face(1))),
            ],
            101,
        );
        let pool = &mut paid.avatars;
        pool.reconcile(&paid.entries, |_| unreachable!());
        assert!(pool.next(&paid.entries, false).is_none());
        assert_eq!(pool.next(&paid.entries, true), Some(face(1)));
        pool.active = Some((face(1), Task::ready(())));
        assert!(pool.next(&paid.entries, true).is_none());
        assert!(pool.next(&paid.entries, false).is_none());
        assert!(pool.active.is_none());
        assert_eq!(pool.next(&paid.entries, true), Some(face(1)));
        pool.images.insert(face(1), None);
        assert_eq!(pool.next(&paid.entries, true), Some(face(0)));
        pool.images.insert(face(0), None);
        assert!(pool.next(&paid.entries, true).is_none());
    }

    #[test]
    fn release_only_after_last_reference_and_cancel_evicted_job() {
        let mut paid = Notices {
            expire: true,
            ..Default::default()
        };
        paid.merge(
            vec![
                row(1, Some(face(0))),
                row(2, Some(face(0))),
                row(3, Some(face(1))),
            ],
            101,
        );
        // 仅用 GPUI 空图测试所有权。空图本身不能进入实际显示路径。
        let image = Arc::new(RenderImage::new(Vec::new()));
        assert!(!thumbnail(&image));
        paid.avatars
            .images
            .insert(face(0), Some(Avatar::new(image.clone(), false)));
        paid.avatars.active = Some((face(1), Task::ready(())));
        paid.tick(161);
        paid.avatars.reconcile(&paid.entries, |_| unreachable!());
        assert!(paid.avatars.images.contains_key(&face(0)));
        let mut released = 0;
        paid.tick(162);
        paid.avatars.reconcile(&paid.entries, |entry| {
            assert!(Arc::ptr_eq(&entry, &image));
            released += 1;
        });
        assert_eq!(released, 1);
        assert!(paid.avatars.active.is_some());
        paid.merge((4..=64).map(|i| row(i, None)).collect(), 162);
        paid.avatars.reconcile(&paid.entries, |_| unreachable!());
        assert_eq!(paid.len(), 60);
        assert!(paid.avatars.active.is_none() && paid.avatars.images.is_empty());
    }
}
