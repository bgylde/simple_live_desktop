//! 将同源、未加密的 HLS 清单逐片映射到单一 AVIO。不会向 libavformat 交付网络地址。
//! 沿用输入线程的 HTTP 客户端、超时和取消令牌。只保留清单和一个正在读取的 HTTP 响应。
mod guard;
mod playlist;
#[cfg(test)]
mod tests;

use crate::{Container, INVALID, LiveStream, NetError, stream};
use bytes::Bytes;
use guard::{Guard, Kind};
use playlist::{ByteRange, Media, Playlist};
use reqwest::{Client, Response, Url, header};
use std::{
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

const MAX_PLAYLIST: usize = 512 * 1024;
const TIMEOUT: NetError = NetError::new("timeout", None);
const NETWORK: NetError = NetError::new("network", None);

#[derive(PartialEq, Eq)]
struct Object {
    url: Url,
    range: Option<ByteRange>,
}

impl Object {
    fn resolve(
        source: &LiveStream,
        base: &Url,
        path: &str,
        range: Option<ByteRange>,
    ) -> Result<Self, NetError> {
        // HLS 禁用站点的跨域 FLV 跳转特例，显式检查原始源，防止凭据随子清单泄漏。
        let url = source.redirect(base, path).map_err(|_| INVALID)?;
        if url.origin() != source.url.origin() {
            return Err(INVALID);
        }
        Ok(Self { url, range })
    }
}

struct Transfer {
    response: Response,
    guard: Guard,
}

pub(crate) struct Hls {
    client: Client,
    source: LiveStream,
    // 每次刷新都访问原清单入口。分片 URI 相对于本次实际返回清单的地址解析。
    playlist: Url,
    base: Url,
    media: Media,
    next: usize,
    refresh: Instant,
    container: Container,
    init: Option<Object>,
    timeline: Option<u64>,
    transfer: Option<Transfer>,
}

async fn transport<T>(f: impl Future<Output = Result<T, NetError>>) -> Result<T, NetError> {
    tokio::time::timeout(Duration::from_secs(5), f)
        .await
        .map_err(|_| TIMEOUT)?
}

fn identity(response: &Response) -> Result<(), NetError> {
    if response
        .headers()
        .get_all(header::CONTENT_ENCODING)
        .iter()
        .all(|value| value.as_bytes().eq_ignore_ascii_case(b"identity"))
    {
        Ok(())
    } else {
        Err(INVALID)
    }
}

async fn manifest(
    client: &Client,
    source: &LiveStream,
    url: Url,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<(Url, Playlist), NetError> {
    let mut response =
        transport(stream::request(client, source, url, None, cancel, deadline)).await?;
    identity(&response)?;
    let len = response.content_length().unwrap_or(0);
    if len > MAX_PLAYLIST as u64 {
        return Err(INVALID);
    }
    let mut data = Vec::with_capacity(len as usize);
    while let Some(bytes) = transport(stream::chunk(&mut response)).await? {
        if bytes.len() > MAX_PLAYLIST - data.len() {
            return Err(INVALID);
        }
        data.extend_from_slice(&bytes);
    }
    Ok((response.url().clone(), playlist::parse(&data)?))
}

fn bounds(range: ByteRange) -> Result<(u64, u64), NetError> {
    Ok((
        range.offset,
        range
            .offset
            .checked_add(range.len.checked_sub(1).ok_or(INVALID)?)
            .ok_or(INVALID)?,
    ))
}

fn check_range(value: &str, range: ByteRange) -> Result<(), NetError> {
    let (unit, values) = value.split_once(' ').ok_or(INVALID)?;
    let (pos, total) = values.split_once('/').ok_or(INVALID)?;
    let (start, end) = bounds(range)?;
    if !unit.eq_ignore_ascii_case("bytes")
        || pos != format!("{start}-{end}")
        || (total != "*" && !total.parse::<u64>().is_ok_and(|n| n > end))
    {
        return Err(INVALID);
    }
    Ok(())
}

fn initial_index(media: &Media) -> Result<usize, NetError> {
    let edge = media.segments.last().ok_or(INVALID)?;
    // 新代从最新时间轴与初始化资源开始。已结束的多段点播不能靠重连跨越中间断点。
    let start = media
        .segments
        .iter()
        .rposition(|s| s.timeline != edge.timeline || s.init != edge.init)
        .map_or(0, |index| index + 1);
    if media.ended {
        return if start == 0 {
            Ok(0)
        } else {
            Err(NetError::new("unsupported_codec", None))
        };
    }
    Ok(start.max(media.segments.len().saturating_sub(3)))
}

fn check_timeline(previous: Option<u64>, current: u64) -> Result<(), NetError> {
    if previous.is_some_and(|old| old != current) {
        Err(NETWORK)
    } else {
        Ok(())
    }
}

fn refresh_at(media: &Media) -> Instant {
    let delay = media
        .segments
        .last()
        .map_or(media.target_ms, |s| s.duration_ms.min(media.target_ms));
    Instant::now() + Duration::from_millis((delay / 2).clamp(200, 5000))
}

impl Hls {
    pub(crate) async fn open(
        client: Client,
        source: &LiveStream,
        cancel: &AtomicBool,
        deadline: Instant,
    ) -> Result<Self, NetError> {
        let mut playlist = source.url.clone();
        let (mut base, mut snapshot) =
            manifest(&client, source, playlist.clone(), cancel, deadline).await?;
        if let Playlist::Master(variants) = snapshot {
            let variant = variants.first().ok_or(INVALID)?;
            playlist = Object::resolve(source, &base, &variant.uri, None)?.url;
            (base, snapshot) =
                manifest(&client, source, playlist.clone(), cancel, deadline).await?;
        }
        let Playlist::Media(media) = snapshot else {
            return Err(INVALID);
        };
        let next = initial_index(&media)?;
        let first = media.segments.get(next).ok_or(INVALID)?;
        let container = if first.init.is_some() {
            Container::FragmentedMp4
        } else {
            Container::MpegTs
        };
        Ok(Self {
            client,
            source: source.clone(),
            playlist,
            base,
            refresh: refresh_at(&media),
            media,
            next,
            container,
            init: None,
            timeline: None,
            transfer: None,
        })
    }

    pub(crate) fn container(&self) -> Container {
        self.container
    }

    pub(crate) fn idle_timeout(&self) -> Duration {
        // 长分片可能要等到下一次清单更新。单个 HTTP 操作仍受 5 秒上限约束。
        Duration::from_millis((self.media.target_ms * 2 + 1000).clamp(5000, 30000))
    }

    async fn reload(&mut self, cancel: &AtomicBool, deadline: Instant) -> Result<(), NetError> {
        let expected = self
            .media
            .sequence
            .checked_add(self.next as u64)
            .ok_or(INVALID)?;
        tokio::time::sleep_until(self.refresh.into()).await;
        let (base, snapshot) = manifest(
            &self.client,
            &self.source,
            self.playlist.clone(),
            cancel,
            deadline,
        )
        .await?;
        let Playlist::Media(media) = snapshot else {
            return Err(INVALID);
        };
        self.refresh = refresh_at(&media);
        if media.sequence < self.media.sequence {
            return Ok(());
        } // CDN 返回了较旧的快照。
        let next = expected.checked_sub(media.sequence).ok_or(NETWORK)?;
        if next > media.segments.len() as u64 {
            return Ok(());
        }
        self.media = media;
        self.base = base;
        self.next = next as usize;
        Ok(())
    }

    fn object(&mut self) -> Result<(Object, Kind), NetError> {
        let seg = &self.media.segments[self.next];
        let media = Object::resolve(&self.source, &self.base, &seg.uri, seg.range)?;
        let init = seg
            .init
            .as_ref()
            .map(|r| Object::resolve(&self.source, &self.base, &r.uri, r.range))
            .transpose()?;
        // 断点标记可能已滑出窗口，比较绝对断点序号。
        check_timeline(self.timeline, seg.timeline)?;
        if self.timeline.is_some() && self.init != init {
            // 已有解码器不能跨初始化数据或断点复用。由会话层按原上限创建新代。
            return Err(NETWORK);
        }
        if self.timeline.is_none()
            && self.init.is_none()
            && let Some(init) = init
        {
            self.init = Some(Object {
                url: init.url.clone(),
                range: init.range,
            });
            return Ok((init, Kind::Init));
        }
        self.timeline = Some(seg.timeline);
        self.next += 1;
        let kind = if self.init.is_some() {
            Kind::Fragment
        } else {
            Kind::Ts
        };
        Ok((media, kind))
    }

    async fn begin(
        &mut self,
        cancel: &AtomicBool,
        deadline: Instant,
    ) -> Result<Transfer, NetError> {
        let (item, kind) = self.object()?;
        let response = transport(stream::request(
            &self.client,
            &self.source,
            item.url,
            item.range.map(bounds).transpose()?,
            cancel,
            deadline,
        ))
        .await?;
        identity(&response)?;
        let mut ranges = response.headers().get_all(header::CONTENT_RANGE).iter();
        let mut len = response.content_length();
        if let Some(range) = item.range {
            let raw = ranges.next().and_then(|s| s.to_str().ok()).ok_or(INVALID)?;
            check_range(raw, range)?;
            if len.is_some_and(|n| n != range.len) {
                return Err(INVALID);
            }
            len = Some(range.len);
        }
        if ranges.next().is_some() {
            return Err(INVALID);
        }
        Ok(Transfer {
            response,
            guard: Guard::new(kind, len)?,
        })
    }

    pub(crate) async fn chunk(
        &mut self,
        cancel: &AtomicBool,
        deadline: Instant,
    ) -> Result<Option<Bytes>, NetError> {
        loop {
            if let Some(transfer) = &mut self.transfer {
                if let Some(data) = transport(stream::chunk(&mut transfer.response)).await? {
                    transfer.guard.feed(&data)?;
                    return Ok(Some(data));
                }
                transfer.guard.finish()?;
                self.transfer = None;
            }
            while self.next == self.media.segments.len() {
                if self.media.ended {
                    return Ok(None);
                }
                self.reload(cancel, deadline).await?;
            }
            self.transfer = Some(self.begin(cancel, deadline).await?);
        }
    }
}
