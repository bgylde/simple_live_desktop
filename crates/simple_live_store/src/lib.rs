//! Rust 客户端的独立 SQLite 库。调用者在后台线程打开和使用，不在 GPUI 绘制回调里做 I/O。
//! 无 UWP 数据目录发现逻辑。只处理显式选择的数据库或设置快照。
#![forbid(unsafe_code)]

mod exchange;
mod import;
mod player_defaults;
mod sync_state;
mod uwp_settings;
pub use exchange::{
    LegacyTvCounts, LegacyTvPreview, PREFERENCE_BYTES, PREFERENCES, Preview, read_keywords,
};
pub use import::{ImportIssue, ImportReport, UwpSnapshotPreview};
pub use player_defaults::{PlayerDefaults, PlayerSave};
pub use simple_live_exchange::{List, MAX_KEYWORDS, valid_keyword};
pub use sync_state::{
    SYNC_BUNDLE_VERSION, SyncBundle, SyncFavorite, SyncHistory, SyncKeyword, SyncScope,
    SyncStatusInfo, SyncTag, SyncTombstone, TOMBSTONE_MAX_AGE_MS, TOMBSTONE_MAX_COUNT, UndoInfo,
    now_ms, parse_time_ms,
};
pub use uwp_settings::{UwpSettings, UwpSettingsPreview};

use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags, OptionalExtension, Row, TransactionBehavior, params};
use std::{
    fs::{self, File},
    io::Read,
    path::Path,
    sync::Arc,
    time::Duration,
};

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Room {
    pub site: String,
    pub id: String,
    pub title: String,
    pub anchor: String,
    pub avatar: String,
    pub cover: String,
}

impl Room {
    fn values(&self) -> [&str; 6] {
        [
            &self.site,
            &self.id,
            &self.title,
            &self.anchor,
            &self.avatar,
            &self.cover,
        ]
    }

    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            site: row.get(0)?,
            id: row.get(1)?,
            title: row.get(2)?,
            anchor: row.get(3)?,
            avatar: row.get(4)?,
            cover: row.get(5)?,
        })
    }
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct Watch {
    pub room: Room,
    /// 新记录使用带 Z 的 UTC 时间。UWP 的 DateTime.Now 不含时区，按原样展示。
    pub watched_at: String,
    pub from_uwp: bool,
}

/// 同一个读取快照中的总数、实际页码和本页记录。关注没有观看时间。
pub struct LibraryPage {
    pub number: u32,
    pub total: usize,
    pub rows: Vec<(Room, Option<String>)>,
    /// 与本页同一快照的关注成员版本。历史页不参与跨页开播检查。
    pub favorite_version: Option<u64>,
}

pub struct Store {
    db: Connection,
    // SQLite 的 data_version 只能在同一连接内比较，旧预览不得迁移到新连接。
    session: Arc<()>,
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 512 && id.trim() == id && !id.chars().any(char::is_control)
}

fn validate(site: &str, id: &str) -> Result<()> {
    ensure!(
        matches!(site, "bilibili" | "huya" | "douyu" | "douyin"),
        "不支持的直播站点"
    );
    ensure!(valid_id(id), "无效的房间号");
    Ok(())
}

fn page(offset: usize, limit: usize) -> Result<[i64; 2]> {
    ensure!((1..=500).contains(&limit), "每页应为 1 至 500 条");
    Ok([limit as i64, offset.try_into()?])
}

// macOS、iOS 的系统路径和 Android 的主用户目录可能使用系统链接，SQLite NOFOLLOW 会拒绝这些路径。
// 仅展开系统根目录别名，不解析调用方路径中的其他链接，包括数据库文件本身。
#[cfg(any(target_os = "macos", target_os = "ios", target_os = "android", test))]
fn expand_system_alias(
    path: &Path,
    aliases: &[(&str, &str)],
    canonicalize: impl Fn(&Path) -> std::io::Result<std::path::PathBuf>,
) -> std::path::PathBuf {
    for (alias, real) in aliases {
        if let Ok(suffix) = path.strip_prefix(alias)
            && canonicalize(Path::new(alias)).is_ok_and(|p| p == Path::new(real))
        {
            return Path::new(real).join(suffix);
        }
    }
    path.to_owned()
}

#[cfg(any(target_os = "macos", target_os = "ios", target_os = "android"))]
fn sqlite_path(path: &Path) -> std::path::PathBuf {
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    let aliases = [("/var", "/private/var"), ("/tmp", "/private/tmp")];
    #[cfg(target_os = "android")]
    let aliases = [("/data/user/0", "/data/data")];
    expand_system_alias(path, &aliases, |p| fs::canonicalize(p))
}

#[cfg(all(test, any(target_os = "macos", target_os = "ios")))]
#[test]
fn system_tmp_alias_does_not_allow_links_to_a_client_database() -> Result<()> {
    let dir = tempfile::Builder::new().tempdir_in("/tmp")?;
    let file = dir.path().join("client.db");
    drop(Store::open(&file)?);
    let link = dir.path().join("alias.db");
    std::os::unix::fs::symlink(&file, &link)?;
    assert!(Store::open(link).is_err());
    let nested = dir.path().join("alias");
    std::os::unix::fs::symlink(dir.path(), &nested)?;
    assert!(Store::open(nested.join("client.db")).is_err());
    Ok(())
}

#[test]
fn apple_system_alias_expands_var_and_tmp_only_when_canonical_matches() {
    let aliases = [("/var", "/private/var"), ("/tmp", "/private/tmp")];
    let apple_map = |p: &Path| match p.to_str() {
        Some("/var") => Ok(std::path::PathBuf::from("/private/var")),
        Some("/tmp") => Ok(std::path::PathBuf::from("/private/tmp")),
        _ => Err(std::io::Error::from(std::io::ErrorKind::NotFound)),
    };
    let mobile = Path::new(
        "/var/mobile/Containers/Data/Application/UUID/Library/Application Support/SimpleLive/library.db",
    );
    assert_eq!(
        expand_system_alias(mobile, &aliases, apple_map),
        Path::new(
            "/private/var/mobile/Containers/Data/Application/UUID/Library/Application Support/SimpleLive/library.db"
        )
    );
    assert_eq!(
        expand_system_alias(Path::new("/tmp/sl/library.db"), &aliases, apple_map),
        Path::new("/private/tmp/sl/library.db")
    );
    let mismatch = |p: &Path| match p.to_str() {
        Some("/var") => Ok(std::path::PathBuf::from("/other/var")),
        _ => Err(std::io::Error::from(std::io::ErrorKind::NotFound)),
    };
    assert_eq!(expand_system_alias(mobile, &aliases, mismatch), mobile);
    let custom = Path::new("/custom/container/library.db");
    assert_eq!(expand_system_alias(custom, &aliases, apple_map), custom);
}

#[cfg(all(test, unix))]
#[test]
fn open_rejects_symlink_database_and_parent_directory() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let real_dir = dir.path().join("real");
    fs::create_dir(&real_dir)?;
    let file = real_dir.join("client.db");
    drop(Store::open(&file)?);
    let db_link = real_dir.join("alias.db");
    std::os::unix::fs::symlink(&file, &db_link)?;
    assert!(Store::open(db_link).is_err());
    let dir_link = dir.path().join("alias_dir");
    std::os::unix::fs::symlink(&real_dir, &dir_link)?;
    assert!(Store::open(dir_link.join("client.db")).is_err());
    Ok(())
}

impl Store {
    /// 只允许新路径或本客户端创建的库。已存在的其他 SQLite 文件不会交给可写连接。
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        ensure!(path.file_name().is_some(), "缺少客户端数据库文件名");
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "android"))]
        let path = sqlite_path(path);
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "android"))]
        let path = path.as_path();
        if path.try_exists()? {
            let mut header = [0; 72];
            File::open(path)?
                .read_exact(&mut header)
                .context("客户端数据库头不完整")?;
            ensure!(
                &header[..16] == b"SQLite format 3\0" && &header[68..] == b"ALRS",
                "拒绝写入其他数据库，请为 Rust 客户端选择独立路径"
            );
        } else if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut db = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_CREATE
                | OpenFlags::SQLITE_OPEN_NO_MUTEX
                | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        db.busy_timeout(Duration::from_secs(2))?;
        db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA trusted_schema=OFF;")?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let app: i64 = tx.query_row("PRAGMA application_id", [], |r| r.get(0))?;
        let version: i64 = tx.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if app == 0 && version == 0 {
            let empty: bool =
                tx.query_row("SELECT NOT EXISTS(SELECT 1 FROM sqlite_schema)", [], |r| {
                    r.get(0)
                })?;
            ensure!(empty, "拒绝覆盖其他数据库");
            tx.execute_batch(include_str!("schema.sql"))?;
        } else {
            ensure!(
                app == 0x414C5253 && version == 1,
                "不支持的客户端数据库版本"
            );
        }
        tx.execute_batch(include_str!("favorite_version.sql"))?;
        exchange::migrate(&tx)?;
        sync_state::migrate(&tx)?;
        tx.commit()?;
        Ok(Self {
            db,
            session: Arc::new(()),
        })
    }

    pub fn set_favorite(&self, room: &Room, enabled: bool) -> Result<()> {
        validate(&room.site, &room.id)?;
        if enabled {
            self.db.execute(
                "INSERT INTO favorites(site,room_id,title,anchor,avatar,cover) VALUES(?,?,?,?,?,?)
                 ON CONFLICT(site,room_id) DO UPDATE SET title=excluded.title,anchor=excluded.anchor,
                 avatar=excluded.avatar,cover=excluded.cover",
                room.values(),
            )?;
        } else {
            self.db.execute(
                "DELETE FROM favorites WHERE site=? AND room_id=?",
                [&room.site, &room.id],
            )?;
        }
        Ok(())
    }

    pub fn is_favorite(&self, site: &str, id: &str) -> Result<bool> {
        validate(site, id)?;
        Ok(self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM favorites WHERE site=? AND room_id=?)",
            [site, id],
            |r| r.get(0),
        )?)
    }

    pub fn favorites(&self, offset: usize, limit: usize) -> Result<Vec<Room>> {
        let mut query = self.db.prepare_cached(
            "SELECT site,room_id,title,anchor,avatar,cover FROM favorites ORDER BY seq DESC LIMIT ? OFFSET ?",
        )?;
        Ok(query
            .query_map(page(offset, limit)?, Room::read)?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn record_watch(&self, room: &Room) -> Result<()> {
        validate(&room.site, &room.id)?;
        // 新 seq 在同毫秒内仍然确定先后。回看时用客户端数据覆盖已导入的旧记录。
        self.db.execute(
            "INSERT OR REPLACE INTO history(site,room_id,title,anchor,avatar,cover,watched_at)
             VALUES(?,?,?,?,?,?,strftime('%Y-%m-%dT%H:%M:%fZ','now'))",
            room.values(),
        )?;
        Ok(())
    }

    pub fn history(&self, offset: usize, limit: usize) -> Result<Vec<Room>> {
        Ok(self
            .history_entries(offset, limit)?
            .into_iter()
            .map(|w| w.room)
            .collect())
    }

    pub fn history_entries(&self, offset: usize, limit: usize) -> Result<Vec<Watch>> {
        self.read_history(offset, limit, false)
    }

    fn read_history(&self, offset: usize, limit: usize, display: bool) -> Result<Vec<Watch>> {
        // localtime 必须用于有明确时区的时间。UWP 快照和无时区 JSON 值均按原文展示。
        // ORDER BY 使用原始列和原索引，跨日、夏令时切换时各批次仍按原有顺序拼接。
        let [limit, offset] = page(offset, limit)?;
        let mut query = self.db.prepare_cached(
            "SELECT site,room_id,title,anchor,avatar,cover,
                    CASE WHEN ?3 AND imported_by IS NULL AND
                              (watched_at GLOB '*[Zz]' OR
                               substr(watched_at,-6) GLOB '[+-][0-9][0-9]:[0-9][0-9]')
                         THEN coalesce(datetime(watched_at, 'localtime'), watched_at)
                         ELSE watched_at END,
                    imported_by IS NOT NULL
             FROM history ORDER BY (imported_by IS NULL) DESC, history.watched_at DESC, seq DESC
             LIMIT ?1 OFFSET ?2",
        )?;
        let rows = query.query_map(params![limit, offset, display], |r| {
            Ok(Watch {
                room: Room::read(r)?,
                watched_at: r.get(6)?,
                from_uwp: r.get(7)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// 短时跨页检查的版本校验。网络请求期间无需持有数据库事务。
    pub fn favorite_version(&self) -> Result<u64> {
        Ok(self.db.query_row(
            "SELECT version FROM favorite_version WHERE id = 1",
            [],
            |r| r.get(0),
        )?)
    }

    /// 刷新、删除或清空后自动返回最后一个有效页，空列表始终为第一页。
    pub fn library_page(&self, history: bool, number: u32, size: usize) -> Result<LibraryPage> {
        self.library_window(history, number, 1, size)
    }

    /// 一次读事务覆盖相邻批次。追加或删除时不会拼接两个版本，也不需要读出整个库。
    /// number 是窗口内首批序号。到达末尾时尽量保留既有窗口长度。
    pub fn library_window(
        &self,
        history: bool,
        number: u32,
        batches: usize,
        size: usize,
    ) -> Result<LibraryPage> {
        self.read_library(history, number, batches, size, false)
    }

    /// 仅供桌面显示。显式带时区的观看时间在读事务中转为本机时间，精确到秒。
    /// 原始时间仍可通过 library_window 或 history_entries 获取。
    pub fn library_display_window(
        &self,
        history: bool,
        number: u32,
        batches: usize,
        size: usize,
    ) -> Result<LibraryPage> {
        self.read_library(history, number, batches, size, true)
    }

    fn read_library(
        &self,
        history: bool,
        number: u32,
        batches: usize,
        size: usize,
        display: bool,
    ) -> Result<LibraryPage> {
        let limit = batches.checked_mul(size).context("列表读取数量溢出")?;
        page(0, limit)?;
        let tx = self.db.unchecked_transaction()?;
        let count = if history {
            "SELECT count(*) FROM history"
        } else {
            "SELECT count(*) FROM favorites"
        };
        let total: usize = tx.query_row(count, [], |row| row.get(0))?;
        let favorite_version = if history {
            None
        } else {
            Some(self.favorite_version()?)
        };
        let number =
            (number.max(1) as usize).min(total.div_ceil(size).saturating_sub(batches) + 1) as u32;
        let offset = (number as usize - 1) * size;
        let rows = if history {
            self.read_history(offset, limit, display)?
                .into_iter()
                .map(|w| (w.room, Some(w.watched_at)))
                .collect()
        } else {
            self.favorites(offset, limit)?
                .into_iter()
                .map(|room| (room, None))
                .collect()
        };
        tx.commit()?;
        Ok(LibraryPage {
            number,
            total,
            rows,
            favorite_version,
        })
    }

    pub fn remove_history(&self, site: &str, id: &str) -> Result<()> {
        validate(site, id)?;
        self.db
            .execute("DELETE FROM history WHERE site=? AND room_id=?", [site, id])?;
        Ok(())
    }

    pub fn clear_history(&self) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        sync_state::record_history_clear(&tx)?;
        tx.commit()?;
        Ok(())
    }

    /// 只存界面和播放偏好。凭据需交给系统凭据服务，禁止经此接口保存。
    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        ensure!(
            !key.trim().is_empty() && key.len() <= 128 && value.len() <= 65536,
            "无效的偏好设置"
        );
        let normalized = key.to_ascii_lowercase();
        ensure!(
            ![
                "cookie",
                "token",
                "password",
                "secret",
                "authorization",
                "credential"
            ]
            .iter()
            .any(|part| normalized.contains(part)),
            "设置库不保存凭据"
        );
        self.db.execute(
            "INSERT INTO settings(key,value) VALUES(?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    /// 一次性核对并写入配置预览。任何字段已发生变化或未通过偏好校验时整体回滚。
    pub fn compare_and_set_settings(&self, changes: &[(&str, Option<&str>, &str)]) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        for &(key, old, new) in changes {
            ensure!(
                self.setting(key)?.as_deref() == old,
                "配置已改变，请重新预览"
            );
            self.set_setting(key, new)?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn setting(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .db
            .query_row("SELECT value FROM settings WHERE key=?", [key], |r| {
                r.get(0)
            })
            .optional()?)
    }
}
