//! 与 Simple Live Flutter 的 backup.zip 互通。只在内存读写四个列表，不解压路径、账号或设置。
use crate::webdav;
use simple_live_exchange::{List, backup_list, valid_tags};
use std::io::{Cursor, Read, Write};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

pub const MAX_ARCHIVE: usize = 32 * 1024 * 1024;
const MAX_ENTRY: usize = 8 * 1024 * 1024;
const FOLLOWS: &str = "SimpleLive_follows.json";
const TAGS: &str = "SimpleLive_Tags.json";
const HISTORIES: &str = "SimpleLive_histories.json";
const WORDS: &str = "SimpleLive_blocked_word.json";
const INVALID: &str = "无法读取 Simple Live 备份，请检查 ZIP 文件和列表格式";
const CREATE: &str = "创建 Simple Live 备份失败";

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
        let bytes = zip.finish().map_err(|_| CREATE)?.into_inner();
        if bytes.len() > MAX_ARCHIVE {
            return Err("备份文件超过 32 MiB");
        }
        Ok(bytes)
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
