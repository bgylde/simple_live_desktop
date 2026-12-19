use super::*;

// BGRA 像素常驻上限。每张 RenderImage 仅一帧，GPUI 图集的分配粒度由渲染器决定。
const PIXEL_LIMIT: usize = 24 * 1024 * 1024;
const ENTRY_LIMIT: usize = 1024;
const SOURCE_LIMIT: usize = 4 * 1024 * 1024;
const TTL: Duration = Duration::from_secs(300);
const FADE: Duration = Duration::from_millis(180);

struct Cached {
    image: Option<Image>,
    fade_start: Option<Instant>,
    target: Target,
    failed: bool,
    expires: Instant,
    used: Instant,
}

struct Visible {
    target: Target,
    budget: usize,
}

fn size(image: &Option<Image>) -> usize {
    image
        .as_ref()
        .and_then(|i| i.as_bytes(0))
        .map_or(0, <[u8]>::len)
}

#[derive(Default)]
pub(super) struct Cache {
    entries: HashMap<Arc<str>, Cached>,
    pending: HashMap<Arc<str>, oneshot::Sender<()>>,
    visible: HashMap<Arc<str>, Visible>,
    drawing: bool,
    frame_requested: bool,
    reserved: usize,
    bytes: usize,
    peak: usize,
    evictions: usize,
    decoded: usize,
    max_width: u32,
    max_height: u32,
}

impl Cache {
    // 同一帧中 GPUI 的测量和绘制可能多次索取一张图。到下一帧开始才更换保护集合。
    pub(super) fn begin_frame(&mut self) -> bool {
        if self.drawing {
            return false;
        }
        self.drawing = true;
        self.frame_requested = false;
        self.reserved = 0;
        self.visible.clear();
        true
    }

    pub(super) fn end_frame(&mut self) {
        self.drawing = false;
        self.pending.retain(|key, _| self.visible.contains_key(key));
    }

    pub(super) fn lookup(
        &mut self,
        url: &str,
        target: Target,
        now: Instant,
    ) -> (Option<Image>, bool) {
        let (image, bytes, fresh) = if let Some(entry) = self.entries.get_mut(url) {
            entry.used = now;
            let bytes = size(&entry.image);
            let fresh = now < entry.expires && (entry.failed || entry.target.serves(target, bytes));
            // 不把另一种裁切的旧图当占位，失败冷却期间也不能显示错误的构图。
            let image = if entry.target.compatible(target) {
                entry.image.clone()
            } else {
                None
            };
            (image, bytes, fresh)
        } else {
            (None, 0, false)
        };
        let pending = self.pending.get_key_value(url).map(|(key, _)| key);
        if !self.visible.contains_key(url) {
            let charge = if fresh {
                bytes
            } else {
                bytes.max(target.cost())
            };
            // 即便超大窗口一次可见数百张图，也不能让当前视口反复淘汰并重新请求自己。
            if self.reserved + charge > PIXEL_LIMIT || self.visible.len() >= ENTRY_LIMIT {
                return (None, false);
            }
            self.reserved += charge;
            let key = self
                .entries
                .get_key_value(url)
                .map(|(k, _)| k)
                .or(pending)
                .cloned()
                .unwrap_or_else(|| Arc::from(url));
            self.visible.insert(
                key,
                Visible {
                    target,
                    budget: charge,
                },
            );
        }
        (image, !fresh && pending.is_none())
    }

    // 计时跟随图片缓存而非虚拟行。仅可见图片参与，每帧最多通知窗口一次。
    pub(super) fn opacity(&mut self, key: &str, now: Instant, reduced: bool) -> (f32, bool) {
        let Some(entry) = self.entries.get_mut(key) else {
            return (1., false);
        };
        let Some(start) = entry.fade_start else {
            return (1., false);
        };
        let elapsed = now.saturating_duration_since(start);
        if reduced || elapsed >= FADE {
            entry.fade_start = None;
            return (1., false);
        }
        let opacity = gpui::ease_in_out(elapsed.as_secs_f32() / FADE.as_secs_f32());
        let schedule = !self.frame_requested;
        self.frame_requested = true;
        (opacity, schedule)
    }

    pub(super) fn queue(&mut self, url: &str) -> Ticket {
        let key = self
            .visible
            .get_key_value(url)
            .expect("queued visible image")
            .0
            .clone();
        let (stop, cancel) = oneshot::channel();
        self.pending.insert(key.clone(), stop);
        Ticket { key, cancel }
    }

    pub(super) fn complete(
        &mut self,
        (mut ticket, target, image): Ready,
        now: Instant,
        mut release: impl FnMut(Image),
    ) {
        // 下载完成消息可能已在回程队列中。不能让它覆盖同 URL 的新请求或写入失败冷却。
        if !matches!(
            ticket.cancel.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ) {
            return;
        }
        let key = ticket.key;
        self.pending.remove(&key);
        let bytes = size(&image);
        let Some(visible) = self.visible.get_mut(&key) else {
            return;
        };
        // 下载期间缩小窗口，仍可复用的在途图片按真实大小补足预算。
        if bytes > visible.budget {
            let extra = bytes - visible.budget;
            if self.reserved + extra > PIXEL_LIMIT || !target.serves(visible.target, bytes) {
                return;
            }
            self.reserved += extra;
            visible.budget = bytes;
        }
        let success = image.is_some();
        let previous = self.entries.remove(&key);
        let target = if success {
            target
        } else {
            previous.as_ref().map_or(target, |old| old.target)
        };
        // 同图缩放、跨屏重解或过期刷新沿用原进度，只有从占位图切入才淡入。
        let fade_start = match &previous {
            Some(old) if old.image.is_some() && old.target.compatible(target) => old.fade_start,
            _ => success.then_some(now),
        };
        let previous = previous.and_then(|v| v.image);
        self.bytes -= size(&previous);
        let image = if success {
            if let Some(old) = previous {
                release(old);
            }
            self.decoded += 1;
            let [w, h] = target.bounds();
            self.max_width = self.max_width.max(w);
            self.max_height = self.max_height.max(h);
            image
        } else {
            // 尺寸切换期间网络失败，短期沿用已有缩略图，禁止逐帧重试。
            previous
        };
        let bytes = size(&image);
        while self.entries.len() >= ENTRY_LIMIT || self.bytes + bytes > PIXEL_LIMIT {
            let oldest = self
                .entries
                .iter()
                .filter(|(key, _)| !self.visible.contains_key(*key))
                .min_by_key(|(_, e)| (e.expires > now, e.used))
                .map(|(k, _)| k.clone());
            let Some(oldest) = oldest else {
                return;
            };
            if let Some(old) = self.entries.remove(&oldest).and_then(|v| v.image) {
                self.bytes -= old.as_bytes(0).map_or(0, <[u8]>::len);
                release(old);
            }
            self.evictions += 1;
        }
        self.bytes += bytes;
        self.peak = self.peak.max(self.bytes);
        let ttl = if success {
            TTL
        } else {
            Duration::from_secs(60)
        };
        self.entries.insert(
            key,
            Cached {
                image,
                fade_start,
                target,
                failed: !success,
                expires: now + ttl,
                used: now,
            },
        );
    }

    pub(super) fn clear(&mut self, mut release: impl FnMut(Image)) {
        if std::env::var_os("SIMPLE_LIVE_DESKTOP_CHECK_COVERS").is_some_and(|v| v == "1") {
            println!(
                "covers_summary decoded={} retained={} bgra_bytes={} peak_bgra_bytes={} evictions={} max_target_width={} max_target_height={} ready={}",
                self.decoded,
                self.entries.len(),
                self.bytes,
                self.peak,
                self.evictions,
                self.max_width,
                self.max_height,
                self.entries.values().filter(|e| e.image.is_some()).count()
            );
        }
        for (_, entry) in self.entries.drain() {
            if let Some(image) = entry.image {
                release(image);
            }
        }
        self.bytes = 0;
        self.visible.clear();
        self.pending.clear();
    }
}

struct Original {
    bytes: Arc<[u8]>,
    expires: Instant,
    used: Instant,
}

// 缩放或跨屏时复用短期压缩源。仅在工作线程访问，不持有锁等待网络或解码。
#[derive(Default)]
pub(super) struct Originals {
    entries: HashMap<Arc<str>, Original>,
    bytes: usize,
}

impl Originals {
    pub(super) fn get(&mut self, key: &str, now: Instant) -> Option<Arc<[u8]>> {
        let Original {
            bytes,
            expires,
            used,
        } = self.entries.get_mut(key)?;
        if now >= *expires {
            return None;
        }
        *used = now;
        Some(bytes.clone())
    }

    pub(super) fn put(&mut self, key: Arc<str>, bytes: Arc<[u8]>, now: Instant) {
        if bytes.len() > 256 * 1024 {
            return;
        }
        if let Some(Original { bytes: old, .. }) = self.entries.remove(&key) {
            self.bytes -= old.len();
        }
        while self.entries.len() >= 96 || self.bytes + bytes.len() > SOURCE_LIMIT {
            let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, item)| (item.expires > now, item.used))
                .map(|(url, _)| url.clone())
            else {
                return;
            };
            if let Some(Original { bytes: old, .. }) = self.entries.remove(&oldest) {
                self.bytes -= old.len();
            }
        }
        self.bytes += bytes.len();
        self.entries.insert(
            key,
            Original {
                bytes,
                expires: now + TTL,
                used: now,
            },
        );
    }
}

#[cfg(test)]
mod tests;
