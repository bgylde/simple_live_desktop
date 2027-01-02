//! 表情随订阅存活。保留 UTF-8 原文，只有通过本站 CDN 校验且成功解码的片段参与替换。
mod builtin;
mod catalog;
mod loader;
#[cfg(test)]
mod tests;

use crate::client::{Target, Transport};
use crate::{Events, Message};
use catalog::Catalog;
pub(crate) use loader::render;
use serde_json::Value;
use simple_live_danmaku::InlineImage;
use std::{ops::Range, sync::Arc};

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Emotes {
    pending: Vec<Marker>,
    pub images: Option<Arc<[InlineImage]>>,
    pub blockable: bool,
}

#[derive(Clone, PartialEq, Eq)]
struct Marker {
    range: Range<usize>,
    asset: Asset,
}
#[derive(Clone, PartialEq, Eq)]
struct Asset {
    url: Arc<str>,
    room: bool,
    room_id: Option<u64>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Site {
    Bili,
    Douyu,
    Huya,
    Douyin,
}

pub(crate) struct Source {
    site: Site,
    room: u64,
    auth: Option<reqwest::header::HeaderValue>,
}
impl Source {
    pub(crate) fn new(transport: &Transport) -> Self {
        let (site, room, auth) = match transport {
            Transport::Socket(Target::Bilibili(id, auth)) => (
                Site::Bili,
                *id,
                auth.as_ref().and_then(|a| a.header_value()),
            ),
            Transport::Socket(Target::Douyu(id)) | Transport::DouyuHost(id, _) => {
                (Site::Douyu, *id, None)
            }
            Transport::Socket(Target::Huya(id, _)) => (Site::Huya, *id, None),
            Transport::Socket(Target::Douyin(_)) | Transport::DouyinFetch(_) => {
                (Site::Douyin, 0, None)
            }
        };
        Self { site, room, auth }
    }
}

impl Site {
    fn asset(self, raw: &str) -> Option<Asset> {
        if raw.len() > 1024 {
            return None;
        }
        let raw = raw.trim();
        let address = raw
            .strip_prefix("https://")
            .or_else(|| raw.strip_prefix("http://"))
            .or_else(|| raw.strip_prefix("//"))?;
        let url = reqwest::Url::parse(&format!("https://{address}")).ok()?;
        let host = url.domain()?;
        let allowed = match self {
            Self::Bili => host.ends_with(".hdslb.com") && url.path().starts_with("/bfs/"),
            Self::Douyu => host.ends_with(".douyucdn.cn"),
            Self::Huya => host.ends_with(".msstatic.com") || host.ends_with(".huya.com"),
            Self::Douyin => [
                ".douyinpic.com",
                ".douyincdn.com",
                ".byteimg.com",
                ".douyinstatic.com",
                ".bytedance.com",
                ".pstatp.com",
            ]
            .iter()
            .any(|suffix| host.ends_with(suffix)),
        };
        if !allowed
            || url.port().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.fragment().is_some()
            || url.path() == "/"
            || url.path().to_ascii_lowercase().ends_with(".zip")
        {
            return None;
        }
        Some(Asset {
            url: Arc::from(url.as_str()),
            room: false,
            room_id: None,
        })
    }
}

fn bili_room(item: &Value) -> bool {
    item["emoticon_unique"]
        .as_str()
        .is_some_and(|id| id.starts_with("room_"))
}
fn bili_asset(item: &Value) -> Option<Asset> {
    let mut asset = Site::Bili.asset(item["url"].as_str()?)?;
    asset.room = bili_room(item);
    asset.room_id = item["emoticon_unique"]
        .as_str()
        .and_then(|s| s.strip_prefix("room_"))
        .and_then(|s| s.split_once('_'))
        .and_then(|(id, _)| id.parse().ok());
    Some(asset)
}

const MAX_MARKERS: usize = 24;

pub(crate) fn bilibili(head: &Value, text: &str) -> Emotes {
    let mut emotes = Emotes {
        blockable: bili_room(&head[13]),
        ..Default::default()
    };
    if let Some(asset) = bili_asset(&head[13]) {
        emotes.pending.push(Marker {
            range: 0..text.len(),
            asset,
        });
        return emotes;
    }
    let extra = &head[15]["extra"];
    let parsed;
    let extra = if let Some(raw) = extra.as_str() {
        if raw.len() > 32 * 1024 {
            return emotes;
        }
        let Ok(value) = serde_json::from_str::<Value>(raw) else {
            return emotes;
        };
        parsed = value;
        &parsed
    } else {
        extra
    };
    if let Some(items) = extra["emots"].as_object() {
        let mut entries = Vec::new();
        for (key, item) in items.iter().take(64) {
            if key.is_empty() || key.len() > 192 || !text.contains(key) {
                continue;
            }
            if let Some(asset) = bili_asset(item) {
                entries.push((key, asset));
            }
        }
        entries.sort_by_key(|(key, _)| std::cmp::Reverse(key.len()));
        let mut end = 0;
        for (at, _) in text.char_indices() {
            if at < end {
                continue;
            }
            if let Some((key, asset)) = entries
                .iter()
                .find(|(key, _)| text[at..].starts_with(key.as_str()))
            {
                end = at + key.len();
                emotes.pending.push(Marker {
                    range: at..end,
                    asset: asset.clone(),
                });
                if emotes.pending.len() == MAX_MARKERS {
                    break;
                }
            }
        }
    }
    emotes
}

impl Emotes {
    pub(crate) fn has_markers(&self) -> bool {
        !self.pending.is_empty()
    }
    pub(crate) fn douyin_image(&mut self, range: Range<usize>, url: &str) -> bool {
        if self.pending.len() < MAX_MARKERS
            && let Some(asset) = Site::Douyin.asset(url)
        {
            self.pending.push(Marker { range, asset });
            return true;
        }
        false
    }

    // 返回是否仍有格式完整、尚待目录匹配的片段。已知图片可以同时开始下载。
    fn resolve(&mut self, site: Site, text: &str, catalog: &Catalog) -> bool {
        let mut unresolved = false;
        if site == Site::Bili && !self.pending.is_empty() {
            self.pending.retain(|m| catalog.in_room(&m.asset));
            if self.pending.is_empty() {
                self.blockable = false;
            }
        }
        if self.pending.is_empty()
            && let Some(asset) = catalog.bare_room_asset(text)
        {
            self.pending.push(Marker {
                range: 0..text.len(),
                asset: asset.clone(),
            });
        }
        if text.contains('[') || (site == Site::Huya && text.contains("/{")) {
            let mut end = 0;
            for (at, ch) in text.char_indices() {
                if self.pending.len() >= MAX_MARKERS {
                    break;
                }
                if at < end {
                    continue;
                }
                let tail = &text[at..];
                let (key, len) = if ch == '[' {
                    let Some(close) = tail.find(']') else {
                        break;
                    };
                    if close <= 1 || close > 193 || tail[1..close].contains('[') {
                        continue;
                    }
                    (&tail[1..close], close + 1)
                } else if site == Site::Huya && tail.starts_with("/{") {
                    let n = 2 + tail[2..]
                        .bytes()
                        .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
                        .count();
                    (&tail[..n], n + usize::from(tail[n..].starts_with('}')))
                } else {
                    continue;
                };
                end = at + len;
                if self
                    .pending
                    .iter()
                    .any(|m| m.range.start < end && m.range.end > at)
                {
                    continue;
                }
                if let Some(asset) = catalog.get(key) {
                    self.pending.push(Marker {
                        range: at..end,
                        asset: asset.clone(),
                    });
                } else if !key.is_empty() && key != "/{" {
                    unresolved = true;
                }
            }
        }
        if self.pending.is_empty() {
            return unresolved || (site == Site::Bili && self.blockable);
        }
        self.pending.sort_by_key(|m| m.range.start);
        let mut cursor = 0;
        let only = self.pending.iter().all(|m| {
            let gap = &text[cursor..m.range.start];
            cursor = m.range.end;
            gap.trim().is_empty() && (site != Site::Bili || m.asset.room)
        }) && text[cursor..].trim().is_empty();
        self.blockable |= only && site != Site::Douyin;
        unresolved
    }
}
