//! 只读 Hive 2.2.3 子集。每帧先验证完整性和字段类型，按键重放写入与删除。
use super::{LIMIT, MAX_ROW_BYTES, MAX_ROWS};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Datelike, Utc};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{ErrorKind, Read},
    path::Path,
    str,
};

const INVALID: &str = "旧版 TV 盒子不完整或格式不支持";
pub(super) const MAX_FRAMES: usize = 200_000;
pub(super) const FOLLOW: &str = "tvfollowuser.hive";
// 保留旧 TVHostiry 的原始拼写。
pub(super) const HISTORY: &str = "tvhostiry.hive";
pub(super) const SHIELD: &str = "tvdanmushield.hive";
pub(super) type Fingerprints = [Option<[u8; 32]>; 3];

/// 同一盒子最多驻留 8 MiB 原始字节。缺少文件与存在空文件是不同的快照。
pub(super) fn scan(
    root: &Path,
    mut consume: impl FnMut(&str, &[u8]) -> Result<()>,
) -> Result<Fingerprints> {
    ensure!(
        root.is_absolute()
            && !root
                .components()
                .any(|c| c == std::path::Component::ParentDir),
        INVALID
    );
    let mut result = [None; 3];
    match fs::symlink_metadata(root) {
        Ok(info) => ensure!(info.is_dir(), INVALID),
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(result),
        Err(_) => anyhow::bail!(INVALID),
    }
    for (i, name) in [FOLLOW, HISTORY, SHIELD].into_iter().enumerate() {
        let path = root.join(name);
        // 中断的压缩需要原应用自行处理，绝不改名、删除或修复旧数据。
        ensure!(
            matches!(fs::symlink_metadata(path.with_extension("hivec")),
            Err(e) if e.kind() == ErrorKind::NotFound),
            INVALID
        );
        let info = match fs::symlink_metadata(&path) {
            Ok(info) => info,
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(_) => anyhow::bail!(INVALID),
        };
        ensure!(info.is_file() && info.len() <= LIMIT, INVALID);
        let file = File::open(&path).context(INVALID)?;
        let actual = file.metadata()?;
        ensure!(actual.is_file() && actual.len() == info.len(), INVALID);
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            ensure!(
                actual.dev() == info.dev() && actual.ino() == info.ino() && actual.nlink() == 1,
                INVALID
            );
        }
        let mut bytes = Vec::with_capacity(info.len() as usize);
        file.take(LIMIT + 1).read_to_end(&mut bytes)?;
        ensure!(bytes.len() as u64 == info.len(), INVALID);
        result[i] = Some(Sha256::digest(&bytes).into());
        consume(name, &bytes)?;
    }
    Ok(result)
}

struct Cursor<'a>(&'a [u8]);

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(n).context(INVALID)?;
        self.0 = rest;
        Ok(head)
    }

    fn byte(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    fn string(&mut self) -> Result<&'a str> {
        ensure!(self.byte()? == 4, INVALID);
        let size = u32::from_le_bytes(self.take(4)?.try_into()?) as usize;
        Ok(str::from_utf8(self.take(size)?)?)
    }

    fn date(&mut self) -> Result<DateTime<Utc>> {
        // 两个 Hive 适配器均以 IEEE 754 double 保存 Unix 毫秒，18 另有 isUtc。
        let adapter = self.byte()?;
        ensure!(matches!(adapter, 16 | 18), INVALID);
        let n = f64::from_le_bytes(self.take(8)?.try_into()?);
        ensure!(n.is_finite() && n.fract() == 0.0, INVALID);
        if adapter == 18 {
            ensure!(self.byte()? <= 1, INVALID);
        }
        DateTime::from_timestamp_millis(n as i64)
            .filter(|t| (1..=9999).contains(&t.year()))
            .context(INVALID)
    }

    fn room(&mut self, key: &str, adapter: u8) -> Result<Room<'a>> {
        // 用户类型号在 Hive 磁盘格式中偏移 32。仅接收原 TV 的六个必需字段。
        ensure!(self.byte()? == adapter && self.byte()? == 6, INVALID);
        let mut fields = [None; 5];
        let mut stamp = None;
        for _ in 0..6 {
            match self.byte()? {
                i @ 0..=4 => ensure!(
                    fields[i as usize].replace(self.string()?).is_none(),
                    INVALID
                ),
                5 => ensure!(stamp.replace(self.date()?).is_none(), INVALID),
                _ => anyhow::bail!(INVALID),
            }
        }
        let [Some(id), Some(room), Some(site), Some(anchor), Some(avatar)] = fields else {
            anyhow::bail!(INVALID)
        };
        ensure!(
            id == key && id.strip_prefix(site).and_then(|s| s.strip_prefix('_')) == Some(room),
            INVALID
        );
        Ok(Room {
            site,
            room,
            anchor,
            avatar,
            stamp: stamp.context(INVALID)?,
        })
    }
}

pub(super) struct Room<'a> {
    pub site: &'a str,
    pub room: &'a str,
    pub anchor: &'a str,
    pub avatar: &'a str,
    pub stamp: DateTime<Utc>,
}

fn frames<'a, T>(
    mut bytes: &'a [u8],
    mut read: impl FnMut(&mut Cursor<'a>, &'a str) -> Result<T>,
) -> Result<BTreeMap<&'a str, T>> {
    let mut rows = BTreeMap::new();
    for _ in 0..MAX_FRAMES {
        if bytes.is_empty() {
            break;
        }
        let length = u32::from_le_bytes(*bytes.first_chunk().context(INVALID)?) as usize;
        ensure!((11..=MAX_ROW_BYTES).contains(&length), INVALID);
        let (frame, tail) = bytes.split_at_checked(length).context(INVALID)?;
        let (data, crc) = frame.split_at(length - 4);
        ensure!(
            crc32fast::hash(data) == u32::from_le_bytes(crc.try_into()?),
            INVALID
        );
        let mut input = Cursor(&data[4..]);
        ensure!(input.byte()? == 1, INVALID);
        let size = input.byte()? as usize;
        let key = str::from_utf8(input.take(size)?)?;
        ensure!(!key.is_empty(), INVALID);
        if input.0.is_empty() {
            rows.remove(key);
        } else {
            let item = read(&mut input, key)?;
            ensure!(input.0.is_empty(), INVALID);
            rows.insert(key, item);
            ensure!(rows.len() <= MAX_ROWS, INVALID);
        }
        bytes = tail;
    }
    ensure!(bytes.is_empty(), INVALID);
    Ok(rows)
}

pub(super) fn rooms(data: &[u8], history: bool) -> Result<Vec<Room<'_>>> {
    let rows = frames(data, |input, key| {
        input.room(key, if history { 34 } else { 33 })
    })?;
    let mut rooms: Vec<_> = rows.into_values().collect();
    rooms.sort_by_key(|room| room.stamp);
    Ok(rooms)
}

pub(super) fn words(data: &[u8]) -> Result<Vec<&str>> {
    let rows = frames(data, |input, key| {
        ensure!(input.string()? == key, INVALID);
        Ok(())
    })?;
    Ok(rows.into_keys().collect())
}
