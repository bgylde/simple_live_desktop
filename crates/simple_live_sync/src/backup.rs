//! 与 Simple Live Flutter 的 backup.zip 互通。只在内存读写四个列表，不解压路径、账号或设置。
use crate::webdav;
use simple_live_exchange::{List, MISSING_ROOM_TEXT, backup_list, export_photo, valid_tags};
use simple_live_store::{
    SyncBundle, SyncFavorite, SyncHistory, SyncKeyword, SyncTag, SyncTombstone, parse_time_ms,
};
use std::collections::{BTreeMap, HashMap};
use std::io::{Cursor, Read, Write};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

pub const MAX_ARCHIVE: usize = 32 * 1024 * 1024;
const MAX_ENTRY: usize = 8 * 1024 * 1024;
const FOLLOWS: &str = "SimpleLive_follows.json";
const TAGS: &str = "SimpleLive_Tags.json";
const HISTORIES: &str = "SimpleLive_histories.json";
const WORDS: &str = "SimpleLive_blocked_word.json";
const SYNC_META: &str = "SimpleLive_sync_meta.json";
const INVALID: &str = "无法读取 Simple Live 备份，请检查 ZIP 文件和列表格式";
const CREATE: &str = "创建 Simple Live 备份失败";

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct SyncMetaDoc {
    version: u32,
    #[serde(default)]
    device_id: String,
    #[serde(default)]
    exported_at: i64,
    #[serde(default)]
    history_cleared_at: i64,
    #[serde(default)]
    favorites: BTreeMap<String, [i64; 2]>,
    #[serde(default)]
    tags: BTreeMap<String, i64>,
    #[serde(default)]
    keywords: BTreeMap<String, i64>,
    #[serde(default)]
    tombstones: Vec<SyncTombstone>,
}

// zip 4.6 的索引按文件名合并，len() 看不到重复条目。沿已定位的中央目录逐项跳过
// 文件名、扩展区与注释，核对去重前的条目数。ZIP64 的扩展字段同样由长度字段覆盖。
fn check_directory(data: &[u8], zip: &ZipArchive<Cursor<&[u8]>>) -> Result<(), &'static str> {
    const HEADER: &[u8] = b"PK\x01\x02";
    let offset = usize::try_from(zip.central_directory_start()).map_err(|_| INVALID)?;
    let mut directory = data.get(offset..).ok_or(INVALID)?;
    if zip.len() > 32 {
        return Err(INVALID);
    }
    for _ in 0..zip.len() {
        let (header, tail) = directory.split_at_checked(46).ok_or(INVALID)?;
        if !header.starts_with(HEADER) {
            return Err(INVALID);
        }
        let size = header[28..34]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&n| usize::from(u16::from_le_bytes(n)))
            .sum::<usize>();
        directory = tail.get(size..).ok_or(INVALID)?;
    }
    if directory.starts_with(HEADER) {
        return Err(INVALID);
    }
    Ok(())
}

#[derive(Default)]
pub struct Backup {
    pub favorites: Option<Vec<u8>>,
    pub tags: Option<Vec<u8>>,
    pub history: Option<Vec<u8>>,
    pub keywords: Option<Vec<u8>>,
    pub sync_meta: Option<Vec<u8>>,
    pub has_other_files: bool,
}

impl Backup {
    pub fn list(&self, list: List) -> Option<&[u8]> {
        match list {
            List::Favorites => self.favorites.as_deref(),
            List::History => self.history.as_deref(),
            List::Keywords => self.keywords.as_deref(),
        }
    }

    pub fn counts(&self) -> [Option<usize>; 3] {
        [List::Favorites, List::History, List::Keywords]
            .map(|k| self.list(k).and_then(|data| webdav::list_len(data, k)))
    }

    pub fn decode(data: &[u8]) -> Result<Self, &'static str> {
        if data.len() > MAX_ARCHIVE {
            return Err("备份文件超过 32 MiB");
        }
        let mut zip = ZipArchive::new(Cursor::new(data)).map_err(|_| INVALID)?;
        check_directory(data, &zip)?;
        let mut backup = Self::default();
        for i in 0..zip.len() {
            let name = zip.name_for_index(i).ok_or(INVALID)?;
            if name == SYNC_META {
                let mut entry = zip.by_index(i).map_err(|_| INVALID)?;
                let limit = MAX_ENTRY as u64;
                if backup.sync_meta.is_some() || !entry.is_file() || entry.size() > limit {
                    return Err(INVALID);
                }
                let mut bytes = Vec::new();
                entry
                    .by_ref()
                    .take(limit + 1)
                    .read_to_end(&mut bytes)
                    .map_err(|_| INVALID)?;
                if bytes.len() as u64 != entry.size() {
                    return Err(INVALID);
                }
                // 仅校验为合法的 JSON 对象，不因可选元数据字段版本演进而拒绝整包。
                let valid = serde_json::from_slice::<serde_json::Value>(&bytes)
                    .ok()
                    .is_some_and(|v| v.is_object());
                if !valid {
                    return Err(INVALID);
                }
                backup.sync_meta = Some(bytes);
                continue;
            }
            let slot = match name {
                FOLLOWS => &mut backup.favorites,
                TAGS => &mut backup.tags,
                HISTORIES => &mut backup.history,
                WORDS => &mut backup.keywords,
                _ => {
                    backup.has_other_files = true;
                    continue;
                }
            };
            let mut entry = zip.by_index(i).map_err(|_| INVALID)?;
            let limit = (MAX_ENTRY + 64) as u64;
            if slot.is_some() || !entry.is_file() || entry.size() > limit {
                return Err(INVALID);
            }
            let mut bytes = Vec::new();
            entry
                .by_ref()
                .take(limit + 1)
                .read_to_end(&mut bytes)
                .map_err(|_| INVALID)?;
            if bytes.len() as u64 != entry.size() {
                return Err(INVALID);
            }
            // 先借用原始 JSON，交由存储层有界逐行解析。配置和 Cookie 不进入预览。
            let list = backup_list(&bytes).ok_or(INVALID)?;
            if list.len() > MAX_ENTRY {
                return Err(INVALID);
            }
            *slot = Some(list.as_bytes().to_vec());
        }
        if backup.favorites.is_none() && backup.history.is_none() && backup.keywords.is_none() {
            return Err(INVALID);
        }
        Ok(backup)
    }

    /// 对不认识的列表结构仅允许用户部分恢复，禁止整包覆盖。
    pub fn recognized(&self) -> bool {
        [List::Favorites, List::History, List::Keywords]
            .into_iter()
            .all(|k| {
                self.list(k)
                    .is_none_or(|data| webdav::list_len(data, k).is_some())
            })
            && self.tags.as_deref().is_none_or(valid_tags)
    }

    pub fn encode(&self) -> Result<Vec<u8>, &'static str> {
        if !self.recognized() {
            return Err("本地列表包含无法备份的记录");
        }
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        for (name, list) in [
            (FOLLOWS, &self.favorites),
            (TAGS, &self.tags),
            (HISTORIES, &self.history),
            (WORDS, &self.keywords),
        ] {
            let Some(list) = list else { continue };
            if list.len() > MAX_ENTRY {
                return Err(CREATE);
            }
            zip.start_file(
                name,
                SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated),
            )
            .map_err(|_| CREATE)?;
            zip.write_all(br#"{"data":"#)
                .and_then(|_| zip.write_all(list))
                .and_then(|_| zip.write_all(b"}"))
                .map_err(|_| CREATE)?;
        }
        if let Some(meta) = &self.sync_meta {
            if meta.len() > MAX_ENTRY {
                return Err(CREATE);
            }
            zip.start_file(
                SYNC_META,
                SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated),
            )
            .map_err(|_| CREATE)?;
            zip.write_all(meta).map_err(|_| CREATE)?;
        }
        let bytes = zip.finish().map_err(|_| CREATE)?.into_inner();
        if bytes.len() > MAX_ARCHIVE {
            return Err("备份文件超过 32 MiB");
        }
        Ok(bytes)
    }

    /// 将统一的 SyncBundle 编码为兼容旧版 Flutter 的 Backup（含可选 SimpleLive_sync_meta.json）。
    pub fn from_bundle(bundle: &SyncBundle) -> Result<Self, &'static str> {
        let mut fav_rows = Vec::with_capacity(bundle.favorites.len());
        let mut fav_meta = BTreeMap::new();
        for fav in &bundle.favorites {
            let id = format!("{}_{}", fav.site, fav.room_id);
            let mut row = serde_json::json!({
                "siteId": fav.site,
                "id": id,
                "roomId": fav.room_id,
                "userName": if fav.anchor.is_empty() { MISSING_ROOM_TEXT } else { &fav.anchor },
                "face": export_photo(Some(&fav.avatar)),
                "addTime": fav.added_at,
                "tag": fav.tag.as_deref().filter(|t| !t.is_empty()).unwrap_or("全部"),
            });
            if row["userName"].is_null() {
                row["userName"] = MISSING_ROOM_TEXT.into();
            }
            fav_meta.insert(id, [fav.updated_at_ms, fav.tag_updated_at_ms]);
            fav_rows.push(row);
        }

        let mut tag_rows = Vec::with_capacity(bundle.tags.len());
        let mut tag_meta = BTreeMap::new();
        for tag in &bundle.tags {
            tag_rows.push(serde_json::json!({
                "id": tag.id,
                "tag": tag.tag,
                "userId": tag.members,
            }));
            tag_meta.insert(tag.tag.clone(), tag.updated_at_ms);
        }

        let mut hist_rows = Vec::with_capacity(bundle.history.len());
        for hist in &bundle.history {
            let id = format!("{}_{}", hist.site, hist.room_id);
            hist_rows.push(serde_json::json!({
                "siteId": hist.site,
                "id": id,
                "roomId": hist.room_id,
                "userName": if hist.anchor.is_empty() { MISSING_ROOM_TEXT } else { &hist.anchor },
                "face": export_photo(Some(&hist.avatar)),
                "updateTime": hist.watched_at,
            }));
        }

        let mut kw_rows = Vec::with_capacity(bundle.keywords.len());
        let mut kw_meta = BTreeMap::new();
        for kw in &bundle.keywords {
            kw_rows.push(kw.word.clone());
            kw_meta.insert(kw.word.clone(), kw.updated_at_ms);
        }

        let meta = SyncMetaDoc {
            version: simple_live_store::SYNC_BUNDLE_VERSION,
            device_id: bundle.device_id.clone(),
            exported_at: bundle.exported_at_ms,
            history_cleared_at: bundle.history_cleared_at_ms,
            favorites: fav_meta,
            tags: tag_meta,
            keywords: kw_meta,
            tombstones: bundle.tombstones.clone(),
        };

        Ok(Self {
            favorites: Some(serde_json::to_vec(&fav_rows).map_err(|_| CREATE)?),
            tags: Some(serde_json::to_vec(&tag_rows).map_err(|_| CREATE)?),
            history: Some(serde_json::to_vec(&hist_rows).map_err(|_| CREATE)?),
            keywords: Some(serde_json::to_vec(&kw_rows).map_err(|_| CREATE)?),
            sync_meta: Some(serde_json::to_vec(&meta).map_err(|_| CREATE)?),
            has_other_files: false,
        })
    }

    /// 将 Backup 解析为 SyncBundle；不含 SimpleLive_sync_meta.json 时标记 has_meta = false（降级为保守合并）。
    pub fn to_bundle(&self, fallback_now_ms: i64) -> Result<SyncBundle, &'static str> {
        let meta: Option<SyncMetaDoc> = self
            .sync_meta
            .as_deref()
            .and_then(|bytes| serde_json::from_slice::<SyncMetaDoc>(bytes).ok())
            .filter(|m| m.version == simple_live_store::SYNC_BUNDLE_VERSION);
        let has_meta = meta.is_some();

        let mut favorites = Vec::new();
        if let Some(raw) = self.favorites.as_deref() {
            let rows: Vec<serde_json::Value> =
                serde_json::from_slice(raw.strip_prefix(b"\xef\xbb\xbf").unwrap_or(raw))
                    .map_err(|_| INVALID)?;
            let mut seen = HashMap::new();
            for row in rows {
                let Some(site) = row["siteId"].as_str() else {
                    continue;
                };
                let room_id = match &row["roomId"] {
                    serde_json::Value::String(s) => s.clone(),
                    serde_json::Value::Number(n) => n.to_string(),
                    _ => continue,
                };
                if !matches!(site, "bilibili" | "huya" | "douyu" | "douyin") || room_id.is_empty() {
                    continue;
                }
                let id = format!("{site}_{room_id}");
                if seen.insert(id.clone(), ()).is_some() {
                    continue;
                }
                let anchor = row["userName"]
                    .as_str()
                    .filter(|s| *s != MISSING_ROOM_TEXT)
                    .unwrap_or("")
                    .to_owned();
                let avatar = row["face"]
                    .as_str()
                    .and_then(simple_live_exchange::exchange_photo)
                    .unwrap_or("")
                    .to_owned();
                let added_at = row["addTime"].as_str().unwrap_or("").to_owned();
                let tag = row["tag"]
                    .as_str()
                    .filter(|t| !t.is_empty() && *t != "全部")
                    .map(str::to_owned);
                let fallback_ts = {
                    let ts = parse_time_ms(&added_at);
                    if ts > 0 { ts } else { fallback_now_ms }
                };
                let (updated_at_ms, tag_updated_at_ms) = meta
                    .as_ref()
                    .and_then(|m| m.favorites.get(&id))
                    .map(|&[u, tu]| (u.max(1), tu.max(1)))
                    .unwrap_or((fallback_ts, fallback_ts));
                favorites.push(SyncFavorite {
                    site: site.to_owned(),
                    room_id,
                    anchor,
                    avatar,
                    added_at,
                    tag,
                    updated_at_ms,
                    tag_updated_at_ms,
                });
            }
        }

        let mut tags: Vec<SyncTag> = Vec::new();
        if let Some(raw) = self.tags.as_deref() {
            let rows: Vec<serde_json::Value> =
                serde_json::from_slice(raw.strip_prefix(b"\xef\xbb\xbf").unwrap_or(raw))
                    .map_err(|_| INVALID)?;
            let mut by_name: HashMap<String, usize> = HashMap::new();
            for row in rows {
                let (Some(id), Some(name), Some(members)) = (
                    row["id"].as_str(),
                    row["tag"].as_str(),
                    row["userId"].as_array(),
                ) else {
                    continue;
                };
                if !simple_live_exchange::valid_tag_name(name) {
                    continue;
                }
                let updated_at_ms = meta
                    .as_ref()
                    .and_then(|m| m.tags.get(name))
                    .copied()
                    .unwrap_or(fallback_now_ms)
                    .max(1);
                let idx = *by_name.entry(name.to_owned()).or_insert_with(|| {
                    tags.push(SyncTag {
                        id: id.to_owned(),
                        tag: name.to_owned(),
                        members: Vec::new(),
                        updated_at_ms,
                    });
                    tags.len() - 1
                });
                for m in members.iter().filter_map(|v| v.as_str()) {
                    if !tags[idx].members.iter().any(|existing| existing == m) {
                        tags[idx].members.push(m.to_owned());
                    }
                }
            }
        }

        let mut history: Vec<SyncHistory> = Vec::new();
        if let Some(raw) = self.history.as_deref() {
            let rows: Vec<serde_json::Value> =
                serde_json::from_slice(raw.strip_prefix(b"\xef\xbb\xbf").unwrap_or(raw))
                    .map_err(|_| INVALID)?;
            let mut by_key: HashMap<String, usize> = HashMap::new();
            for row in rows {
                let Some(site) = row["siteId"].as_str() else {
                    continue;
                };
                let room_id = match &row["roomId"] {
                    serde_json::Value::String(s) => s.clone(),
                    serde_json::Value::Number(n) => n.to_string(),
                    _ => continue,
                };
                let Some(watched_at) = row["updateTime"].as_str() else {
                    continue;
                };
                if !matches!(site, "bilibili" | "huya" | "douyu" | "douyin") || room_id.is_empty() {
                    continue;
                }
                let key = format!("{site}_{room_id}");
                let watched_at_ms = parse_time_ms(watched_at);
                let anchor = row["userName"]
                    .as_str()
                    .filter(|s| *s != MISSING_ROOM_TEXT)
                    .unwrap_or("")
                    .to_owned();
                let avatar = row["face"]
                    .as_str()
                    .and_then(simple_live_exchange::exchange_photo)
                    .unwrap_or("")
                    .to_owned();
                let entry = SyncHistory {
                    site: site.to_owned(),
                    room_id,
                    anchor,
                    avatar,
                    watched_at: watched_at.to_owned(),
                    watched_at_ms,
                };
                if let Some(&idx) = by_key.get(&key) {
                    if entry.watched_at_ms > history[idx].watched_at_ms {
                        history[idx] = entry;
                    }
                } else {
                    by_key.insert(key, history.len());
                    history.push(entry);
                }
            }
        }

        let mut keywords = Vec::new();
        if let Some(raw) = self.keywords.as_deref()
            && let Some(parsed) = simple_live_exchange::decode_keywords(raw)
        {
            for word in parsed.words {
                let updated_at_ms = meta
                    .as_ref()
                    .and_then(|m| m.keywords.get(&word))
                    .copied()
                    .unwrap_or(fallback_now_ms)
                    .max(1);
                keywords.push(SyncKeyword {
                    word,
                    updated_at_ms,
                });
            }
        }

        let (device_id, exported_at_ms, history_cleared_at_ms, tombstones) = match meta {
            Some(m) => (
                m.device_id,
                m.exported_at,
                m.history_cleared_at,
                m.tombstones,
            ),
            None => (String::new(), fallback_now_ms, 0, Vec::new()),
        };

        Ok(SyncBundle {
            version: simple_live_store::SYNC_BUNDLE_VERSION,
            device_id,
            exported_at_ms,
            history_cleared_at_ms,
            has_meta,
            favorites,
            tags,
            history,
            keywords,
            tombstones,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_directory_names_cannot_silently_replace_a_list() {
        // 写入器本身拒绝重复名。构造两个等长的不同名称，再只更改名称所在的字节。
        let alias = "SimpleLive_followX.json";
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        writer.set_comment("Simple Live 样例");
        for (name, list) in [(FOLLOWS, "[]"), (alias, "[{}]")] {
            writer
                .start_file(name, SimpleFileOptions::default().large_file(true))
                .unwrap();
            write!(writer, "{{\"data\":{list}}}").unwrap();
        }
        let mut bytes = writer.finish().unwrap().into_inner();
        let backup = Backup::decode(&bytes).unwrap();
        assert!(backup.has_other_files);
        assert_eq!(backup.favorites.as_deref(), Some(b"[]".as_slice()));
        let offsets: Vec<_> = bytes
            .windows(alias.len())
            .enumerate()
            .filter_map(|(index, name)| (name == alias.as_bytes()).then_some(index))
            .collect();
        assert_eq!(offsets.len(), 2);
        for offset in offsets {
            bytes[offset..offset + alias.len()].copy_from_slice(FOLLOWS.as_bytes());
        }
        assert!(Backup::decode(&bytes).is_err());
    }

    #[test]
    fn non_root_entries_never_become_lists_and_directory_limits_apply_to_unknown_files() {
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        for name in [
            "../SimpleLive_follows.json",
            "folder/SimpleLive_follows.json",
            "SimpleLive_Settings.json",
        ] {
            writer
                .start_file(name, SimpleFileOptions::default())
                .unwrap();
            writer.write_all(br#"{"data":[]}"#).unwrap();
        }
        assert!(Backup::decode(&writer.finish().unwrap().into_inner()).is_err());
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        writer
            .start_file(WORDS, SimpleFileOptions::default())
            .unwrap();
        writer.write_all(br#"{"data":["example"]}"#).unwrap();
        for n in 0..32 {
            writer
                .start_file(format!("other{n}"), SimpleFileOptions::default())
                .unwrap();
        }
        assert!(Backup::decode(&writer.finish().unwrap().into_inner()).is_err());
    }

    #[test]
    fn reads_flutter_archive_without_extracting_settings_or_accounts() {
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        for (name, data) in [
            ("SimpleLive_follows.json", r#"{"data":[]}"#),
            ("SimpleLive_Tags.json", r#"{"data":[]}"#),
            ("SimpleLive_histories.json", r#"{"data":[]}"#),
            ("SimpleLive_blocked_word.json", r#"{"data":["广告"]}"#),
            ("SimpleLive_Settings.json", "ignored"),
            ("SimpleLive_bilibili_account.json", "ignored"),
            ("../SimpleLive_follows.json", "ignored"),
        ] {
            zip.start_file(name, SimpleFileOptions::default()).unwrap();
            zip.write_all(data.as_bytes()).unwrap();
        }
        let backup = Backup::decode(&zip.finish().unwrap().into_inner()).unwrap();
        assert!(backup.has_other_files);
        assert_eq!(backup.counts(), [Some(0), Some(0), Some(1)]);
        let new = backup.encode().unwrap();
        let result = Backup::decode(&new).unwrap();
        assert!(!result.has_other_files);
        assert_eq!(result.keywords, backup.keywords);
        assert_eq!(result.tags.unwrap(), b"[]");
        let mut archive = ZipArchive::new(Cursor::new(&new)).unwrap();
        assert_eq!(archive.len(), 4);
        let mut text = String::new();
        archive
            .by_name(WORDS)
            .unwrap()
            .read_to_string(&mut text)
            .unwrap();
        assert_eq!(text, r#"{"data":["广告"]}"#);
    }

    #[test]
    fn rejects_broken_wrappers_and_compressed_oversized_data() {
        for contents in [
            b"[]".to_vec(),
            b"[[]]".to_vec(),
            br#"{"data":[],"data":[]}"#.to_vec(),
            br#"{"d\u0061ta":[1],"data":[]}"#.to_vec(),
            br#"{"data":{}}"#.to_vec(),
            vec![b' '; MAX_ENTRY + 128],
        ] {
            let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
            zip.start_file(FOLLOWS, SimpleFileOptions::default())
                .unwrap();
            zip.write_all(&contents).unwrap();
            assert!(Backup::decode(&zip.finish().unwrap().into_inner()).is_err());
        }
    }
}
