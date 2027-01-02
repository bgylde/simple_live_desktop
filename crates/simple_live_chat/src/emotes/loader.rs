use super::*;
use futures_util::{StreamExt, stream::FuturesUnordered};
use std::{
    collections::{HashMap, VecDeque},
    sync::{
        Weak,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::time::Instant;

pub(super) async fn body(request: reqwest::RequestBuilder, limit: usize) -> Option<Vec<u8>> {
    let mut response = request.send().await.ok()?;
    if response.status() != 200 || response.content_length().is_some_and(|n| n > limit as u64) {
        return None;
    }
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if chunk.len() > limit - data.len() {
            return None;
        }
        data.extend_from_slice(&chunk);
    }
    Some(data)
}

pub(super) fn decode(data: Vec<u8>) -> Option<InlineImage> {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let mut reader = image::ImageReader::new(std::io::Cursor::new(data))
        .with_guessed_format()
        .ok()?;
    if !matches!(
        reader.format()?,
        image::ImageFormat::Png
            | image::ImageFormat::Jpeg
            | image::ImageFormat::Gif
            | image::ImageFormat::WebP
    ) {
        return None;
    }
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(1024);
    limits.max_image_height = Some(1024);
    limits.max_alloc = Some(16 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().ok()?;
    let image = if image.width() > 64 || image.height() > 64 {
        image.thumbnail(64, 64)
    } else {
        image
    };
    let (width, height) = (image.width(), image.height());
    if width == 0 || height == 0 || width > height * 4 || height > width * 4 {
        return None;
    }
    Some(InlineImage {
        range: 0..0,
        id: NEXT.fetch_add(1, Ordering::Relaxed),
        width,
        height,
        rgba: image.into_rgba8().into_raw().into(),
    })
}

async fn fetch(client: reqwest::Client, url: Arc<str>) -> (Arc<str>, Option<InlineImage>) {
    let request = client.get(url.as_ref()).timeout(Duration::from_secs(3));
    let image = match body(request, 512 * 1024).await {
        Some(bytes) => tokio::task::spawn_blocking(move || decode(bytes))
            .await
            .ok()
            .flatten(),
        None => None,
    };
    (url, image)
}

#[derive(Default)]
struct Cache {
    // 成功项与短暂失败共享同一个淘汰上限；失败值记录下次允许请求的时间。
    entries: HashMap<Arc<str>, Result<InlineImage, Instant>>,
    order: VecDeque<Arc<str>>,
    live: Vec<Weak<[u8]>>,
}
impl Cache {
    fn contains(&mut self, url: &Arc<str>, now: Instant) -> bool {
        match self.entries.get(url) {
            Some(Err(retry_at)) if now >= *retry_at => {
                self.entries.remove(url);
                self.order.retain(|key| key != url);
                false
            }
            Some(_) => true,
            None => false,
        }
    }

    fn put(&mut self, url: Arc<str>, image: Option<InlineImage>) {
        if self.entries.len() >= 128
            && let Some(old) = self.order.pop_front()
        {
            self.entries.remove(&old);
        }
        if let Some(image) = &image {
            self.live.push(Arc::downgrade(&image.rgba));
        }
        self.order.push_back(url.clone());
        self.entries.insert(
            url,
            image.ok_or_else(|| Instant::now() + Duration::from_secs(2)),
        );
    }
    fn finish(&self, mut message: Message) -> Message {
        if let Message::Danmaku { emotes, .. } = &mut message
            && !emotes.pending.is_empty()
        {
            let mut images = Vec::new();
            for marker in emotes.pending.drain(..) {
                if let Some(Ok(image)) = self.entries.get(&marker.asset.url) {
                    images.push(InlineImage {
                        range: marker.range,
                        ..image.clone()
                    });
                }
            }
            if !images.is_empty() {
                emotes.images = Some(images.into());
            }
        }
        message
    }
}

// 同一间房中，冷缓存只短暂等待队首，超时按原顺序发出文字。图片可供后续消息复用。
pub(crate) async fn render(
    source: Source,
    events: &Events,
    mut receive: tokio::sync::mpsc::Receiver<Message>,
) {
    let Ok(client) = crate::client::public_client() else {
        while let Some(msg) = receive.recv().await {
            events.deliver(msg);
        }
        return;
    };
    let site = source.site;
    run(
        site,
        Catalog::new(site, source.room),
        events,
        receive,
        |send| {
            tokio::spawn(catalog::load(client.clone(), source, send));
        },
        |url| fetch(client.clone(), url),
    )
    .await;
}

pub(super) async fn run<F: Future<Output = (Arc<str>, Option<InlineImage>)>>(
    site: Site,
    mut catalog: Catalog,
    events: &Events,
    mut receive: tokio::sync::mpsc::Receiver<Message>,
    load: impl FnOnce(tokio::sync::mpsc::Sender<Catalog>),
    fetch_image: impl Fn(Arc<str>) -> F,
) {
    let (send, mut updates) = tokio::sync::mpsc::channel(4);
    // B 站房间专属表情可能完全没有线上的标记，随订阅预取目录，不阻塞普通消息。
    let mut load = if site == Site::Bili {
        load(send);
        None
    } else {
        Some((load, send))
    };
    let mut loading = true;
    let mut pending = VecDeque::<(Instant, Message)>::new();
    let mut cache = Cache::default();
    let mut requests = FuturesUnordered::new();
    let mut active = std::collections::HashSet::new();
    loop {
        while let Some((deadline, msg)) = pending.front_mut() {
            if let Message::Danmaku { text, emotes, .. } = msg {
                let unresolved = emotes.resolve(site, text, &catalog);
                let mut waiting = unresolved && loading;
                let now = Instant::now();
                for marker in &emotes.pending {
                    let url = &marker.asset.url;
                    if cache.contains(url, now) {
                        continue;
                    }
                    if active.len() < 4 && !active.contains(url) {
                        cache.live.retain(|weak| weak.strong_count() > 0);
                        if cache.live.len() + active.len() < 256 {
                            active.insert(url.clone());
                            requests.push(fetch_image(url.clone()));
                        }
                    }
                    waiting |= active.contains(url);
                }
                if waiting && now < *deadline {
                    break;
                }
            }
            let (_, msg) = pending.pop_front().unwrap();
            events.deliver(cache.finish(msg));
        }
        let deadline = pending.front().map(|(deadline, _)| *deadline);
        tokio::select! {
            update = updates.recv(), if loading => match update {
                Some(table) => catalog.merge(table),
                None => loading = false,
            },
            Some((url, image)) = requests.next(), if !requests.is_empty() => {
                active.remove(&url);
                cache.put(url, image);
            },
            _ = async { tokio::time::sleep_until(deadline.unwrap()).await }, if deadline.is_some() => {},
            next = receive.recv(), if pending.len() < 64 => {
                let Some(msg) = next else { return };
                let candidate = matches!(&msg, Message::Danmaku { text, emotes, .. } if
                    emotes.has_markers() || text.contains('[') || (site == Site::Huya && text.contains("/{"))
                        || emotes.blockable || catalog.bare_room_asset(text).is_some());
                if candidate && let Some((start, send)) = load.take() {
                    start(send);
                }
                if !candidate && pending.is_empty() {
                    events.deliver(msg);
                    continue;
                }
                let wait = if candidate { Duration::from_millis(400) } else { Duration::ZERO };
                pending.push_back((Instant::now() + wait, msg));
            }
        }
    }
}

#[test]
fn retry_deadline_expires_once_and_releases_the_eviction_slot() {
    let mut cache = Cache::default();
    let url: Arc<str> = "test".into();
    cache.put(url.clone(), None);
    let Err(retry_at) = cache.entries[&url] else {
        panic!()
    };
    assert!(cache.contains(&url, retry_at - Duration::from_millis(1)));
    assert!(!cache.contains(&url, retry_at));
    assert!(cache.entries.is_empty() && cache.order.is_empty());
}
