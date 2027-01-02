use super::*;
use reqwest::Client;
use std::collections::HashMap;
use tokio::sync::mpsc::Sender;

type Table = HashMap<String, Asset>;
#[derive(Default)]
pub(super) struct Catalog {
    builtin: Table,
    global: Table,
    ambiguous: std::collections::HashSet<String>,
    fans: Table,
    room: Table,
    site: Option<Site>,
    room_id: u64,
}
impl Catalog {
    pub(super) fn new(site: Site, room_id: u64) -> Self {
        let mut table = Self {
            room_id,
            site: Some(site),
            ..Default::default()
        };
        if site == Site::Huya {
            for &(name, code) in builtin::HUYA {
                let Some(asset) = site.asset(&format!(
                    "https://a.msstatic.com/huya/main/emot_png/{code}.png"
                )) else {
                    continue;
                };
                table.builtin.insert(name.into(), asset.clone());
                table.builtin.insert(format!("/{{{code}"), asset);
            }
        } else if site == Site::Douyu {
            for &(name, url) in builtin::DOUYU {
                if let Some(asset) = site.asset(url) {
                    table.builtin.insert(name.into(), asset);
                }
            }
        }
        table
    }
    pub(super) fn in_room(&self, asset: &Asset) -> bool {
        asset.room_id.is_none_or(|id| id == self.room_id)
    }
    pub(super) fn get(&self, key: &str) -> Option<&Asset> {
        if self.site != Some(Site::Douyu) {
            return self.global.get(key).or_else(|| self.builtin.get(key));
        }
        let bare = key.strip_prefix("emot:dy").unwrap_or(key);
        if let Some(asset) = self.builtin.get(bare) {
            return Some(asset);
        }
        if self.ambiguous.contains(key) || self.ambiguous.contains(bare) {
            return None;
        }
        let global = self.global.get(key).or_else(|| self.global.get(bare));
        if bare != key {
            return global;
        }
        let local = self.fans.get(key).or_else(|| self.room.get(key));
        match (global, local) {
            (Some(a), Some(b)) if a != b => None,
            _ => global.or(local),
        }
    }
    // 房间表情也可能以裸词发送。全站表情和普通句子仍按原文处理。
    pub(super) fn bare_room_asset(&self, text: &str) -> Option<&Asset> {
        if self.site != Some(Site::Bili) || text.len() > 192 {
            return None;
        }
        self.global
            .get(text)
            .filter(|asset| asset.room && !self.ambiguous.contains(text))
    }
    pub(super) fn merge(&mut self, other: Self) {
        self.global.extend(
            other
                .global
                .into_iter()
                .filter(|(_, asset)| asset.room_id.is_none_or(|id| id == self.room_id)),
        );
        self.ambiguous.extend(other.ambiguous);
        self.fans.extend(other.fans);
        self.room.extend(other.room);
    }
    fn global_name(&mut self, key: &str, asset: Asset) {
        if key.is_empty() || key.len() > 192 || self.global.len() >= 2048 {
            return;
        }
        if self
            .global
            .insert(key.into(), asset.clone())
            .is_some_and(|old| old != asset)
        {
            self.ambiguous.insert(key.into());
        }
    }
}

fn enabled(value: &Value) -> bool {
    value.as_bool().unwrap_or_else(|| {
        value
            .as_i64()
            .or_else(|| value.as_str()?.parse().ok())
            .is_some_and(|n| n != 0)
    })
}
fn entries(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten().take(2048)
}
fn name(value: &str) -> &str {
    let raw = value.trim();
    raw.strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(raw)
}
fn collect(table: &mut Table, list: &Value, keys: &[&str], images: &[&str]) {
    for item in entries(list) {
        let Some(key) = keys.iter().find_map(|key| {
            item[key]
                .as_str()
                .map(name)
                .filter(|s| !s.is_empty() && s.len() <= 192)
        }) else {
            continue;
        };
        let Some(asset) = images
            .iter()
            .find_map(|field| Site::Douyu.asset(item[field].as_str()?))
        else {
            continue;
        };
        table.entry(key.into()).or_insert(asset);
    }
}

#[derive(Clone, Copy)]
pub(super) enum Directory {
    Bili,
    Shark,
    Fans,
    Room,
    Douyin,
    Huya,
}
impl Directory {
    pub(super) fn parse(self, value: &Value) -> Catalog {
        let mut table = Catalog::default();
        let data = &value["data"];
        let parsed = data
            .as_str()
            .and_then(|s| serde_json::from_str::<Value>(s).ok());
        let data = parsed.as_ref().unwrap_or(data);
        match self {
            Self::Bili if value["code"] == 0 => {
                for package in entries(&data["data"]) {
                    for item in entries(&package["emoticons"]) {
                        if let (Some(key), Some(asset)) = (item["emoji"].as_str(), bili_asset(item))
                        {
                            table.global_name(name(key), asset);
                        }
                    }
                }
            }
            Self::Douyin if !enabled(&value["status_code"]) => {
                for item in entries(&value["emoji_list"]) {
                    let image = &item["emoji_url"];
                    let urls = image.get("url_list").unwrap_or(image);
                    let asset = urls
                        .as_str()
                        .and_then(|s| Site::Douyin.asset(s))
                        .or_else(|| entries(urls).find_map(|u| Site::Douyin.asset(u.as_str()?)));
                    if let (Some(key), Some(asset)) = (item["display_name"].as_str(), asset) {
                        table.global_name(name(key), asset);
                    }
                }
            }
            Self::Shark if value["status_code"] == 200 || value["status_code"] == "200" => {
                for package in entries(&value["emotion"]) {
                    if enabled(&package["is_deleted"]) {
                        continue;
                    }
                    let Some(items) = package["em"].as_object() else {
                        continue;
                    };
                    for (alias, item) in items.iter().take(2048) {
                        if item["is_deleted"] != 0 {
                            continue;
                        }
                        let Some(asset) =
                            item["img_url"].as_str().and_then(|s| Site::Douyu.asset(s))
                        else {
                            continue;
                        };
                        table.global_name(alias, asset.clone());
                        if let Some(key) = item["simple_name"].as_str() {
                            table.global_name(name(key), asset);
                        }
                    }
                }
            }
            Self::Fans => {
                if enabled(&data["allSwitch"]) {
                    for list in ["commEmoList", "emoList"] {
                        collect(
                            &mut table.fans,
                            &data[list],
                            &["text", "name", "title"],
                            &["pic", "bigPic", "url"],
                        );
                    }
                }
                let popular = &data["popularEmojis"];
                if enabled(&popular["showEntry"]) {
                    collect(
                        &mut table.fans,
                        &popular["list"],
                        &["name", "text", "title"],
                        &["webPic", "appPic", "pic"],
                    );
                }
            }
            Self::Room if data.is_array() || enabled(&data["show"]) => {
                collect(
                    &mut table.room,
                    data.get("emoList").unwrap_or(data),
                    &["eid", "name", "text", "title"],
                    &["pic", "url", "bigPic", "webPic"],
                );
            }
            _ => {}
        }
        table
    }
    async fn fetch(self, request: reqwest::RequestBuilder, send: &Sender<Catalog>) {
        let Some(bytes) = loader::body(request, 2 * 1024 * 1024).await else {
            return;
        };
        let result = tokio::task::spawn_blocking(move || {
            if matches!(self, Self::Huya) {
                let mut table = Catalog::default();
                for (key, url) in crate::huya::emoticons(&bytes)? {
                    if let Some(asset) = Site::Huya.asset(&url) {
                        table.global.entry(key).or_insert(asset);
                    }
                }
                return Some(table);
            }
            Some(self.parse(&serde_json::from_slice(&bytes).ok()?))
        })
        .await;
        if let Ok(Some(table)) = result {
            let _ = send.send(table).await;
        }
    }
}

pub(super) async fn load(client: Client, source: Source, send: Sender<Catalog>) {
    let room = source.room;
    match source.site {
        Site::Bili => {
            let mut req = client
                .get("https://api.live.bilibili.com/xlive/web-ucenter/v2/emoticon/GetEmoticons")
                .query(&[("room_id", room.to_string()), ("platform", "pc".into())])
                .header("Referer", format!("https://live.bilibili.com/{room}"));
            if let Some(header) = source.auth {
                req = req.header(reqwest::header::COOKIE, header);
            }
            Directory::Bili.fetch(req, &send).await;
        }
        Site::Douyu => {
            let room_request = |path: &str| {
                client
                    .get(format!("https://www.douyu.com/japi/{path}?rid={room}"))
                    .header("Referer", format!("https://www.douyu.com/{room}"))
            };
            let global = client
                .get("https://msg.douyu.com/wbapi/web/emotion")
                .header("Referer", "https://www.douyu.com/");
            tokio::join!(
                Directory::Shark.fetch(global, &send),
                Directory::Fans.fetch(room_request("interact/comm/dfans/emojis"), &send),
                Directory::Room.fetch(room_request("livebiznc/web/roomemoji/list"), &send),
            );
        }
        Site::Douyin => {
            let request = client
                .get("https://www.douyin.com/aweme/v1/web/emoji/list/")
                .query(&[
                    ("aid", "6383"),
                    ("device_platform", "web"),
                    ("channel", "channel_pc_web"),
                    ("pc_client_type", "1"),
                    ("version_code", "170400"),
                    ("version_name", "17.4.0"),
                    ("platform", "PC"),
                ])
                .header("Referer", "https://www.douyin.com/");
            Directory::Douyin.fetch(request, &send).await;
        }
        Site::Huya => {
            let request = client
                .post("https://wup.huya.com/")
                .header("Content-Type", "application/octet-stream")
                .body(crate::huya::emoticon_request());
            Directory::Huya.fetch(request, &send).await;
        }
    }
}
