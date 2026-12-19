//! 首页按需加载封面。所有网络、解码、缩放和颜色转换均在 GPUI 线程外。
use crate::Home;
use gpui::{
    Context, Div, ObjectFit, ParentElement, RenderImage, Styled, StyledImage, Task, Window, img, px,
};
use image::{DynamicImage, Frame, ImageDecoder, ImageFormat, ImageReader, Limits, imageops};
use reqwest::{Client, redirect, retry};
use simple_live_sites::{DirectoryCover, Room};
use std::{
    cell::RefCell,
    collections::HashMap,
    io::Cursor,
    rc::Rc,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::{Semaphore, mpsc, oneshot};
use url::Url;

mod avatars;
pub(crate) use avatars::AvatarPool;
mod cache;
mod resize;
use cache::{Cache, Originals};
use resize::Resize;

const CONCURRENCY: usize = 4;
const MAX_DOWNLOAD: usize = 3 * 1024 * 1024;
const AVATAR: Target = Target::Contain([100, 100]);
const TIMEOUT: Duration = Duration::from_secs(6);

type Image = Arc<RenderImage>;

pub(super) struct Picture {
    image: Image,
    opacity: f32,
}

#[derive(Clone, Copy)]
pub(super) enum Shape {
    Card,
    Category,
    Avatar(f32),
}

/// 保持原有图片框、圆角及裁切，过渡只影响两张图，不影响文字、热度和命中范围。
pub(super) fn paint(
    frame: Div,
    picture: Option<Picture>,
    fallback: &Arc<gpui::Image>,
    shape: Shape,
) -> Div {
    let mut frame = frame.relative();
    let opacity = picture.as_ref().map_or(0., |p| p.opacity);
    if opacity < 1. {
        let side = match shape {
            Shape::Card => 34.,
            Shape::Category => 48.,
            Shape::Avatar(side) => side,
        };
        frame = frame.child(
            img(fallback.clone())
                .size(px(side))
                .object_fit(ObjectFit::Contain)
                .opacity(1. - opacity),
        );
    }
    if let Some(picture) = picture {
        let photo = img(picture.image)
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .opacity(opacity);
        frame = frame.child(match shape {
            Shape::Card => photo
                .rounded_tl(px(4.))
                .rounded_tr(px(4.))
                .object_fit(ObjectFit::Cover),
            Shape::Category => photo.object_fit(ObjectFit::Contain),
            Shape::Avatar(_) => photo.rounded_full().object_fit(ObjectFit::Cover),
        });
    }
    frame
}

enum Download {
    Public(Url),
    Directory(DirectoryCover),
    #[cfg(test)]
    Stalled(oneshot::Sender<()>),
    #[cfg(test)]
    Sample(Arc<[u8]>),
}

// 一个接收端对应一次排队。页面移除发送端就取消该次下载，滚回同一地址会得到新的一对。
struct Ticket {
    key: Arc<str>,
    cancel: oneshot::Receiver<()>,
}
type Job = (Ticket, Download, Target);
type Ready = (Ticket, Target, Option<Image>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    Cover([u32; 2]),
    Contain([u32; 2]),
}

impl Target {
    fn pixels([width, height]: [f32; 2], dpi: f32) -> Option<[u32; 2]> {
        if [width, height, dpi]
            .iter()
            .any(|v| !v.is_finite() || *v <= 0.)
        {
            return None;
        }
        // 布局使用 DIP。独立限制异常窗口缩放，保持宽高比和实际物理像素向上取整。
        let scale = dpi.min(1024. / width.max(height));
        Some([width, height].map(|v| (v * scale).ceil().clamp(1., 1024.) as u32))
    }

    fn bounds(self) -> [u32; 2] {
        match self {
            Self::Cover(size) | Self::Contain(size) => size,
        }
    }

    fn cost(self) -> usize {
        let [w, h] = self.bounds();
        (4 * w * h) as usize
    }

    // GPUI 会按 UniformToFill 再次居中裁切。拖动中容许少量 DIP 取整误差，
    // 但不能在横图、方图或不同填充方式间套用旧裁切。
    fn compatible(self, next: Self) -> bool {
        if std::mem::discriminant(&self) != std::mem::discriminant(&next) {
            return false;
        }
        let [w, h] = self.bounds();
        let [x, y] = next.bounds();
        let error = (w * y).abs_diff(h * x);
        error * 50 <= (w * y).min(h * x)
    }

    fn serves(self, next: Self, bytes: usize) -> bool {
        if self == next {
            return true;
        }
        // 过大的旧图会挤掉当前可见卡片。至多保留两倍所需的像素内存。
        if bytes > 2 * next.cost() || !self.compatible(next) {
            return false;
        }
        let [w, h] = self.bounds();
        let [x, y] = next.bounds();
        // 稳定后至多容许投影到新尺寸的一像素偏差，小图还需低于 1%。
        let delta = (w * y).abs_diff(h * x);
        if delta > w.max(h) || delta * 100 > (w * y).min(h * x) {
            return false;
        }
        // Cover 裁切后仅在原图小于请求时不满目标，重解也不会增加细节。
        // Contain 有留白，不能从像素数推断已达原图尺寸。
        (w >= x && h >= y) || (matches!(self, Self::Cover(_)) && bytes < self.cost())
    }
}

pub(super) struct Covers {
    // 先通知网络线程取消，再让 GPUI 释放接收任务。退出不等待 DNS 和正在解码的单张图片。
    _stop: oneshot::Sender<()>,
    _pump: Task<()>,
    jobs: mpsc::Sender<Job>,
    queue_wake: Option<Task<()>>,
    cache: Rc<RefCell<Cache>>,
    resize: Resize,
}

impl Covers {
    pub(super) fn new(cx: &mut Context<Home>) -> Self {
        let (stop, cancel) = oneshot::channel();
        let (jobs, input) = mpsc::channel(16);
        let (output, mut ready) = mpsc::channel(CONCURRENCY);
        // 启动失败时请求端自动关闭，页面仍可显示文本和占位图。
        let _ = std::thread::Builder::new()
            .name("simple_live_covers".into())
            .spawn(move || worker(input, output, cancel));
        let cache = Rc::new(RefCell::new(Cache::default()));
        let on_release = cache.clone();
        cx.on_release(move |_, cx| {
            on_release
                .borrow_mut()
                .clear(|image| cx.drop_image(image, None));
        })
        .detach();
        let completed = cache.clone();
        let pump = cx.spawn(async move |this, cx| {
            while let Some(first) = ready.recv().await {
                let result = this.update(cx, |home, cx| {
                    let mut cache = completed.borrow_mut();
                    let now = Instant::now();
                    let batch = std::iter::once(first)
                        .chain(std::iter::from_fn(|| ready.try_recv().ok()))
                        .take(CONCURRENCY);
                    for item in batch {
                        cache.complete(item, now, |old| cx.drop_image(old, None));
                    }
                    if home.player.is_none() {
                        cx.notify();
                    }
                });
                if result.is_err() {
                    break;
                }
            }
        });
        Self {
            _stop: stop,
            _pump: pump,
            jobs,
            queue_wake: None,
            cache,
            resize: Resize::default(),
        }
    }

    /// 无图页面也要提交空视口，避免切到设置或播放器后继续下载上一页。
    pub(super) fn begin_frame(&self, window: &mut Window, cx: &mut Context<Home>) {
        if self.cache.borrow_mut().begin_frame() {
            let cache = self.cache.clone();
            window.defer(cx, move |_, _| cache.borrow_mut().end_frame());
        }
    }

    /// 只为当前页面需要绘制的卡片调用。失败和等待中的图片显示占位图。
    pub(super) fn cover(
        &mut self,
        url: &str,
        dip: [f32; 2],
        window: &mut Window,
        cx: &mut Context<Home>,
    ) -> Option<Picture> {
        let size = Target::pixels(dip, window.scale_factor())?;
        self.get(url, None, Target::Cover(size), window, cx)
    }

    /// 仅站点目录卡片持有临时封面。收藏、历史、头像继续使用无查询参数的普通图片入口。
    pub(super) fn card(
        &mut self,
        room: &Room,
        dip: [f32; 2],
        window: &mut Window,
        cx: &mut Context<Home>,
    ) -> Option<Picture> {
        let size = Target::pixels(dip, window.scale_factor())?;
        let temporary = room
            .directory_cover
            .as_ref()
            .filter(|_| room.site == "douyin" && room.cover.is_empty());
        let target = Target::Cover(size);
        self.resize.observe(target, Instant::now());
        self.get(&room.cover, temporary, target, window, cx)
    }

    pub(super) fn icon(
        &mut self,
        url: &str,
        side: f32,
        window: &mut Window,
        cx: &mut Context<Home>,
    ) -> Option<Picture> {
        let size = Target::pixels([side; 2], window.scale_factor())?;
        self.get(url, None, Target::Contain(size), window, cx)
    }

    fn get(
        &mut self,
        url: &str,
        temporary: Option<&DirectoryCover>,
        target: Target,
        window: &mut Window,
        cx: &mut Context<Home>,
    ) -> Option<Picture> {
        let key = temporary.map_or(url, DirectoryCover::cache_key);
        if key.is_empty() || key.len() > 2048 {
            return None;
        }
        self.begin_frame(window, cx);
        let mut cache = self.cache.borrow_mut();
        let now = Instant::now();
        let (image, request) = cache.lookup(key, target, now);
        let image = image.map(|image| {
            let (opacity, schedule) = cache.opacity(key, now, cx.reduce_motion());
            if schedule {
                window.request_animation_frame();
            }
            Picture { image, opacity }
        });
        if request && image.is_some() && self.resize.defer(target, cx) {
            return image;
        }
        // 换屏/缩放期间沿用旧图，直到替换图就绪；跨帧同一地址始终只发一个请求。
        if request {
            match self.jobs.try_reserve() {
                Ok(permit) => {
                    let download = match temporary {
                        Some(request) => Download::Directory(request.clone()),
                        None => Download::Public(cover_url(url)?),
                    };
                    permit.send((cache.queue(key), download, target));
                }
                // 旧队列可能整批被取消，没有图片完成事件。只登记一个空间通知，
                // 醒来后按当时视口重新取图，不保留已离屏的地址和 GPUI 元素。
                Err(mpsc::error::TrySendError::Full(_)) if self.queue_wake.is_none() => {
                    let jobs = self.jobs.clone();
                    self.queue_wake = Some(cx.spawn(async move |home, cx| {
                        let available = jobs.reserve().await.is_ok();
                        let _ = home.update(cx, |home, cx| {
                            if let Some(covers) = &mut home.covers {
                                covers.queue_wake = None;
                                if available && home.player.is_none() {
                                    cx.notify();
                                }
                            }
                        });
                    }));
                }
                Err(_) => {}
            }
        }
        image
    }
}

fn cover_url(input: &str) -> Option<Url> {
    if input.len() > 2048 || input.chars().any(char::is_control) || input.contains('\\') {
        return None;
    }
    // 与站点目录解析保持一致。仅允许站点的公开图片 CDN，HTTP 地址升级到 TLS。
    let mut url = Url::parse(input).ok()?;
    let host = url.host_str()?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || ![
            ".hdslb.com",
            ".msstatic.com",
            ".douyucdn.cn",
            ".douyinpic.com",
        ]
        .iter()
        .any(|suffix| host.ends_with(suffix))
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    url.set_scheme("https").ok()?;
    Some(url)
}

fn worker(jobs: mpsc::Receiver<Job>, output: mpsc::Sender<Ready>, cancel: oneshot::Receiver<()>) {
    run_worker(CONCURRENCY, async {
        tokio::select! {
            biased;
            _ = cancel => {}
            _ = serve(jobs, output) => {}
        }
    });
}

fn run_worker(limit: usize, task: impl Future<Output = ()>) {
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .max_blocking_threads(limit)
        .enable_all()
        .build()
    else {
        return;
    };
    rt.block_on(task);
    rt.shutdown_background();
}

fn image_client() -> Option<Client> {
    Client::builder()
        .https_only(true)
        .no_proxy()
        .redirect(redirect::Policy::none())
        .retry(retry::never())
        .timeout(TIMEOUT)
        .pool_max_idle_per_host(2)
        .pool_idle_timeout(Duration::from_secs(20))
        .user_agent(concat!("simple_live_desktop/", env!("CARGO_PKG_VERSION")))
        .build()
        .ok()
}

async fn serve(mut jobs: mpsc::Receiver<Job>, output: mpsc::Sender<Ready>) {
    let Some(client) = image_client() else {
        return;
    };
    let network = Arc::new(Semaphore::new(CONCURRENCY));
    let decode = Arc::new(Semaphore::new(1));
    let originals = Arc::new(Mutex::new(Originals::default()));
    while let Some((mut ticket, source, target)) = jobs.recv().await {
        let slot = tokio::select! {
            biased;
            _ = &mut ticket.cancel => continue,
            permit = network.clone().acquire_owned() => match permit {
                Ok(slot) => slot,
                Err(_) => return,
            },
        };
        let client = client.clone();
        let output = output.clone();
        let decode = decode.clone();
        let originals = originals.clone();
        tokio::spawn(async move {
            let _slot = slot;
            let image = tokio::select! {
                biased;
                _ = &mut ticket.cancel => return,
                image = load(&client, source, &decode, target, Some((&originals, &ticket.key))) => image,
            };
            let _ = output.send((ticket, target, image)).await;
        });
    }
}

async fn download(client: &Client, url: Url) -> Option<Arc<[u8]>> {
    let mut response = client.get(url).send().await.ok()?;
    if response.status() != reqwest::StatusCode::OK
        || response
            .content_length()
            .is_some_and(|len| len > MAX_DOWNLOAD as u64)
    {
        return None;
    }
    let mut bytes = Vec::with_capacity(response.content_length().unwrap_or(0) as usize);
    while let Some(chunk) = response.chunk().await.ok()? {
        if chunk.len() > MAX_DOWNLOAD - bytes.len() {
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    Some(bytes.into())
}

async fn load(
    client: &Client,
    source: Download,
    decode: &Arc<Semaphore>,
    target: Target,
    originals: Option<(&Mutex<Originals>, &Arc<str>)>,
) -> Option<Image> {
    let saved = originals.and_then(|(store, key)| store.lock().ok()?.get(key, Instant::now()));
    let fresh = saved.is_none();
    let bytes = match saved {
        Some(bytes) => bytes,
        None => match source {
            #[cfg(test)]
            Download::Stalled(started) => {
                let _ = started.send(());
                std::future::pending().await
            }
            #[cfg(test)]
            Download::Sample(bytes) => bytes,
            Download::Public(url) => download(client, url).await?,
            Download::Directory(request) => request.download(client, MAX_DOWNLOAD).await?,
        },
    };
    // 取消外层 future 无法中止已开始的 CPU 解码。名额随实际解码任务一起退出。
    let permit = decode.clone().acquire_owned().await.ok()?;
    let data = bytes.clone();
    let image = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        thumbnail(&data, target)
    })
    .await
    .ok()??;
    if fresh
        && let Some((store, key)) = originals
        && let Ok(mut cache) = store.lock()
    {
        cache.put(key.clone(), bytes, Instant::now());
    }
    Some(image)
}

fn thumbnail(bytes: &[u8], target: Target) -> Option<Image> {
    let format = image::guess_format(bytes).ok()?;
    if !matches!(
        format,
        ImageFormat::Jpeg | ImageFormat::Png | ImageFormat::WebP
    ) {
        return None;
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(2560);
    limits.max_image_height = Some(2560);
    limits.max_alloc = Some(32 * 1024 * 1024);
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(limits);
    // 单帧，避免隐式枚举动画。部分解码器仅将 max_alloc 视作提示，另查目标像素字节数。
    let mut decoder = reader.into_decoder().ok()?;
    let (w, h) = decoder.dimensions();
    if w == 0
        || h == 0
        || w > 2560
        || h > 2560
        || w * h > 4 * 1024 * 1024
        || decoder.total_bytes() > 16 * 1024 * 1024
    {
        return None;
    }
    let orientation = decoder.orientation().ok()?;
    let mut img = DynamicImage::from_decoder(decoder).ok()?;
    img.apply_orientation(orientation);
    let [width, height] = target.bounds();
    let mut bgra = match target {
        Target::Contain(_) => {
            if img.width() > width || img.height() > height {
                img = img.thumbnail(width, height);
            }
            img.into_rgba8()
        }
        Target::Cover(_) => {
            // 与 GPUI ObjectFit::Cover 一样居中裁切。先取视图再缩小，长图不能先按短边放大。
            let src = img.into_rgba8();
            let (w, h) = src.dimensions();
            let crop_w = w.min(((h * width + height / 2) / height).max(1));
            let crop_h = h.min(((w * height + width / 2) / width).max(1));
            let crop = imageops::crop_imm(&src, (w - crop_w) / 2, (h - crop_h) / 2, crop_w, crop_h);
            if crop_w > width || crop_h > height {
                imageops::thumbnail(&*crop, width, height)
            } else if crop_w == w && crop_h == h {
                src
            } else {
                crop.to_image()
            }
        }
    };
    for pixel in bgra.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Some(Arc::new(RenderImage::new([Frame::new(bgra)])))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_public_cdn_https_urls() {
        let url = cover_url("http://i0.hdslb.com/sample.webp").unwrap();
        assert_eq!(url.scheme(), "https");
        assert!(cover_url("https://live-cover.msstatic.com/test.jpg").is_some());
        assert!(cover_url("https://image.douyucdn.cn/test.jpg").is_some());
        assert!(cover_url("https://image.douyinpic.com/test.jpg").is_some());
        for invalid in [
            "file:///sample",
            "http://127.0.0.1",
            "https://i0.hdslb.com.example",
            "https://live-cover.msstatic.com.example",
            "https://example.com/x",
            "https://i0.hdslb.com:9000/x",
            "https://example@i0.hdslb.com/x",
            "https://i0.hdslb.com/x?q=y",
            "https://image.douyinpic.com/i.webp?x-signature=fixture",
        ] {
            assert!(cover_url(invalid).is_none());
        }
    }

    fn sample(width: u32, height: u32) -> Vec<u8> {
        let image = image::RgbaImage::from_pixel(width, height, image::Rgba([1, 2, 3, 255]));
        let mut output = Cursor::new(Vec::new());
        image.write_to(&mut output, ImageFormat::Png).unwrap();
        output.into_inner()
    }

    #[test]
    fn scrolling_cancels_stalled_downloads_and_skips_obsolete_waiters() {
        run_worker(CONCURRENCY, async {
            let (jobs, requests) = mpsc::channel(16);
            let (output, mut ready) = mpsc::channel(CONCURRENCY);
            let server = tokio::spawn(serve(requests, output));
            let target = Target::Cover([48, 48]);
            let mut cache = Cache::default();
            cache.begin_frame();
            let mut probes = Vec::new();
            // 四个已进入下载的任务，另有八个还在等待名额。
            for index in 0..12 {
                let key = index.to_string();
                let (entered, signal) = oneshot::channel();
                assert!(cache.lookup(&key, target, Instant::now()).1);
                jobs.send((cache.queue(&key), Download::Stalled(entered), target))
                    .await
                    .unwrap();
                if index < CONCURRENCY {
                    tokio::time::timeout(Duration::from_secs(1), signal)
                        .await
                        .unwrap()
                        .unwrap();
                } else {
                    probes.push(signal);
                }
            }
            cache.end_frame();
            cache.begin_frame();
            assert!(cache.lookup("new", target, Instant::now()).1);
            jobs.send((
                cache.queue("new"),
                Download::Sample(sample(72, 72).into()),
                target,
            ))
            .await
            .unwrap();
            cache.end_frame();
            let item = tokio::time::timeout(Duration::from_millis(500), ready.recv())
                .await
                .expect("离屏的四个下载仍占满并发名额")
                .unwrap();
            cache.complete(item, Instant::now(), |_| panic!());
            cache.begin_frame();
            let (image, fetch) = cache.lookup("new", target, Instant::now());
            assert!(!fetch && image.is_some());
            for probe in probes {
                assert!(probe.await.is_err());
            }
            server.abort();
        });
    }

    #[test]
    fn decoded_thumbnail_is_bounded_static_bgra() {
        let bounds = Target::Contain([320, 200]);
        assert!(thumbnail(b"<svg/>", bounds).is_none());
        assert!(thumbnail(&sample(2561, 1), bounds).is_none());
        let image = thumbnail(&sample(640, 320), bounds).unwrap();
        assert_eq!(image.frame_count(), 1);
        let bytes = image.as_bytes(0).unwrap();
        assert_eq!(bytes.len(), 320 * 160 * 4);
        assert_eq!(&bytes[..4], &[3, 2, 1, 255]);
    }

    #[test]
    fn avatar_is_send_bounded_and_rejects_bad_urls_without_tokio() {
        use std::task::{Context, Poll, Waker};
        fn assert_send<T: Send>(_: &T) {}
        let mut cx = Context::from_waker(Waker::noop());
        for bad in [
            "",
            "https://i0.hdslb.com.invalid/a",
            "https://x.msstatic.com/a?q=s",
        ] {
            let pending = AvatarPool::default().session().fetch(bad.to_owned());
            assert_send(&pending);
            let result = std::pin::pin!(pending).poll(&mut cx);
            assert_send(&result);
            assert!(matches!(result, Poll::Ready(None)));
        }
        let frame = thumbnail(&sample(180, 180), AVATAR).unwrap();
        assert_eq!(frame.as_bytes(0).unwrap().len(), 100 * 100 * 4);
        let portrait = thumbnail(&sample(120, 240), AVATAR).unwrap();
        assert_eq!(portrait.as_bytes(0).unwrap().len(), 50 * 100 * 4);
    }

    #[test]
    fn physical_targets_match_dpi_and_stay_bounded() {
        for (scale, side) in [(1., 48), (1.25, 60), (1.5, 72), (1.75, 84), (2., 96)] {
            assert_eq!(Target::pixels([48.; 2], scale), Some([side; 2]));
        }
        assert_eq!(Target::pixels([233., 149.], 1.75), Some([408, 261]));
        assert_eq!(Target::pixels([2048., 1024.], 2.), Some([1024, 512]));
        for invalid in [0., -1., f32::NAN, f32::INFINITY] {
            assert!(Target::pixels([invalid, 50.], 1.).is_none());
            assert!(Target::pixels([50.; 2], invalid).is_none());
        }
    }

    #[test]
    fn reuse_preserves_physical_resolution_crop_and_existing_native_limit() {
        for scale in [1., 1.25, 1.5, 1.75, 2.] {
            let normal = Target::Cover(Target::pixels([231., 149.], scale).unwrap());
            let wide = Target::Cover(Target::pixels([219., 141.], scale).unwrap());
            assert!(normal.serves(wide, normal.cost()));
            assert!(!wide.serves(normal, wide.cost()));
        }
        let cover = Target::Cover([408, 261]);
        assert!(!cover.serves(Target::Cover([408, 262]), cover.cost()));
        assert!(!cover.serves(Target::Cover([400, 240]), cover.cost()));
        assert!(!cover.serves(Target::Cover([204, 130]), cover.cost()));
        assert!(!cover.serves(Target::Contain([408, 261]), cover.cost()));
        let larger = Target::Cover([816, 522]);
        let native = thumbnail(&sample(120, 120), cover).unwrap();
        assert!(cover.serves(larger, native.as_bytes(0).unwrap().len()));
        assert!(!Target::Contain([100; 2]).serves(Target::Contain([200; 2]), 100 * 50 * 4));
    }

    #[test]
    fn cover_center_crops_before_resampling_and_never_enlarges_a_long_strip() {
        let target = Target::Cover([408, 261]);
        let cover = thumbnail(&sample(720, 720), target).unwrap();
        assert_eq!(cover.as_bytes(0).unwrap().len(), 408 * 261 * 4);
        for (w, h) in [(2560, 1), (1, 2560)] {
            let strip = thumbnail(&sample(w, h), Target::Cover([96, 96])).unwrap();
            assert_eq!(strip.as_bytes(0).unwrap().len(), 4);
        }
        let mut src = image::RgbaImage::from_pixel(13, 5, image::Rgba([255, 0, 0, 255]));
        for x in 4..9 {
            for y in 0..5 {
                src.put_pixel(x, y, image::Rgba([0, 255, 0, 255]));
            }
        }
        let mut output = Cursor::new(Vec::new());
        src.write_to(&mut output, ImageFormat::Png).unwrap();
        let square = thumbnail(output.get_ref(), Target::Cover([5, 5])).unwrap();
        assert!(
            square
                .as_bytes(0)
                .unwrap()
                .as_chunks::<4>()
                .0
                .iter()
                .all(|p| *p == [0, 255, 0, 255])
        );
    }
}
