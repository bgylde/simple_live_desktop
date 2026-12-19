//! 主播与醒目留言共用一个按需启动的下载线程。主窗只保存弱引用，最后一个使用者
//! 退出时发送端关闭，后台放弃尚未完成的请求。独立播放窗口可晚于主窗退出。
use super::{AVATAR, Download, Image, TIMEOUT, cover_url, image_client, load, run_worker};
use std::{
    sync::{Arc, OnceLock, Weak},
    time::Instant,
};
use tokio::sync::{Semaphore, mpsc, oneshot};

struct Request {
    url: url::Url,
    expires: Instant,
    reply: oneshot::Sender<Option<Image>>,
}
type Queue = OnceLock<mpsc::Sender<Request>>;

#[derive(Default)]
pub(crate) struct AvatarPool(Weak<Queue>);

#[derive(Clone)]
pub(crate) struct Session(Arc<Queue>);

impl AvatarPool {
    pub(crate) fn session(&mut self) -> Session {
        let queue = self.0.upgrade().unwrap_or_else(|| {
            let queue = Arc::new(OnceLock::new());
            self.0 = Arc::downgrade(&queue);
            queue
        });
        Session(queue)
    }
}

impl Session {
    pub(crate) async fn fetch(self, url: String) -> Option<Image> {
        let url = cover_url(&url)?;
        let jobs = self.0.get_or_init(|| {
            let (send, receive) = mpsc::channel(8);
            // 在 GPUI 后台执行器首次轮询时创建。启动失败会关闭接收端，回到本地占位。
            let _ = std::thread::Builder::new()
                .name("simple_live_avatars".into())
                .spawn(move || run_worker(2, serve(receive)));
            send
        });
        let (reply, result) = oneshot::channel();
        let job = Request {
            url,
            expires: Instant::now() + TIMEOUT,
            reply,
        };
        jobs.try_send(job).ok()?;
        result.await.ok().flatten()
    }
}

async fn serve(mut queue: mpsc::Receiver<Request>) {
    let Some(client) = image_client() else { return };
    let network = Arc::new(Semaphore::new(2));
    let decode = Arc::new(Semaphore::new(1));
    while let Some(Request {
        url,
        expires,
        mut reply,
    }) = queue.recv().await
    {
        let slot = tokio::select! {
            biased;
            _ = reply.closed() => continue,
            result = network.clone().acquire_owned() => match result {
                Ok(slot) => slot,
                Err(_) => return,
            },
        };
        if expires <= Instant::now() {
            continue;
        }
        let client = client.clone();
        let decode = decode.clone();
        tokio::spawn(async move {
            let _slot = slot;
            let result = tokio::select! {
                biased;
                _ = reply.closed() => return,
                result = tokio::time::timeout_at(expires.into(), load(&client, Download::Public(url), &decode, AVATAR, None)) => result.ok().flatten(),
            };
            let _ = reply.send(result);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "手动提供公开的 SIMPLE_LIVE_DESKTOP_PROBE_ROOM，下载一张公开主播头像，不落盘"]
    fn public_room_avatar() {
        use simple_live_sites::{Bilibili, LiveSite};
        let room = std::env::var("SIMPLE_LIVE_DESKTOP_PROBE_ROOM").expect("需要房间号");
        let detail = Bilibili
            .room_detail(&room, &false.into())
            .expect("无法取得公开详情");
        let mut pool = AvatarPool::default();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let image = runtime
            .block_on(async {
                tokio::time::timeout(
                    TIMEOUT + std::time::Duration::from_secs(1),
                    pool.session().fetch(detail.avatar),
                )
                .await
            })
            .expect("下载超时")
            .expect("未能加载公开头像");
        assert_eq!(image.frame_count(), 1);
        let bytes = image.as_bytes(0).unwrap().len();
        assert!((4..=100 * 100 * 4).contains(&bytes));
        assert!(pool.0.upgrade().is_none());
        println!("avatar_bytes={bytes}");
    }

    #[tokio::test]
    async fn rooms_reuse_the_queue_and_release_it_after_cancellation() {
        tokio::time::timeout(std::time::Duration::from_secs(2), check_lifetime())
            .await
            .expect("头像队列未随最后一个请求关闭");
    }

    async fn check_lifetime() {
        let mut pool = AvatarPool::default();
        let first = pool.session();
        let second = pool.session();
        assert!(Arc::ptr_eq(&first.0, &second.0));
        assert!(first.0.get().is_none());
        let (tx, mut rx) = mpsc::channel(1);
        assert!(first.0.set(tx).is_ok());
        let url = "https://i0.hdslb.com/example.jpg";
        let fetch = tokio::spawn(first.fetch(url.into()));
        let mut job = rx.recv().await.unwrap();
        fetch.abort();
        assert!(matches!(fetch.await, Err(e) if e.is_cancelled()));
        job.reply.closed().await;
        assert!(pool.0.upgrade().is_some());
        let fetch = tokio::spawn(second.fetch(url.into()));
        let job = rx.recv().await.unwrap();
        assert!(job.reply.send(None).is_ok());
        assert!(fetch.await.unwrap().is_none());
        assert!(rx.recv().await.is_none());
        assert!(pool.0.upgrade().is_none());
        assert!(pool.session().0.get().is_none());
    }
}
