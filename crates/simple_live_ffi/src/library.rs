//! 同一连接拥有业务表及预览版本。传输、预览、确认各自独立。
use super::{LiveError, RoomInfo, RoomPage, SiteRequest};
use simple_live_store::{List, Preview, Room, Store};
use simple_live_sync::{backup, lan};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard};

#[derive(Clone, Copy, uniffi::Enum)]
pub enum Collection {
    Favorites,
    History,
    Keywords,
    Tags,
}

impl Collection {
    pub(super) fn list(self) -> Option<List> {
        match self {
            Self::Favorites => Some(List::Favorites),
            Self::History => Some(List::History),
            Self::Keywords => Some(List::Keywords),
            Self::Tags => None,
        }
    }
}

fn metadata(room: RoomInfo) -> Room {
    Room {
        site: room.site,
        id: room.id,
        title: room.title,
        anchor: room.anchor,
        avatar: room.avatar,
        cover: room.cover,
    }
}

fn stored_room(row: Room) -> RoomInfo {
    RoomInfo {
        site: row.site,
        id: row.id,
        anchor: row.anchor,
        title: row.title,
        avatar: row.avatar,
        cover: row.cover,
        online: 0,
        live: false,
    }
}

#[derive(uniffi::Record)]
pub struct WatchInfo {
    pub room: RoomInfo,
    pub watched_at: String,
}

#[derive(uniffi::Record)]
pub struct WatchPage {
    pub records: Vec<WatchInfo>,
    pub has_more: bool,
}

fn storage<T>(_: T) -> LiveError {
    LiveError::Storage
}

#[derive(uniffi::Object)]
pub struct LiveLibrary(Mutex<Store>);

impl LiveLibrary {
    pub(super) fn db(&self) -> Result<MutexGuard<'_, Store>, LiveError> {
        self.0.lock().map_err(storage)
    }

    pub(super) fn preview_bytes(
        &self,
        collection: Collection,
        data: &[u8],
    ) -> Result<ImportSummary, LiveError> {
        let db = self.db()?;
        let preview = match collection.list() {
            Some(list) => db.preview_list(data, list),
            None => db.preview_tags(data),
        }
        .map_err(|_| LiveError::Malformed)?;
        Ok(ImportSummary::new(collection, preview))
    }
}

/// 分块接收 SAF 文档，避免在 Kotlin 和绑定层反复复制整份压缩包。
#[derive(uniffi::Object)]
pub struct ZipImport(Mutex<ZipState>);

enum ZipState {
    Reading(Vec<u8>),
    Ready(backup::Backup),
    Closed,
}

pub(super) fn archived(backup: &backup::Backup, collection: Collection) -> Option<&[u8]> {
    match collection.list() {
        Some(list) => backup.list(list),
        None => backup.tags.as_deref(),
    }
}

#[uniffi::export]
impl ZipImport {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self(Mutex::new(ZipState::Reading(Vec::new()))))
    }

    pub fn append(&self, chunk: Vec<u8>) -> Result<(), LiveError> {
        let mut state = self.0.lock().map_err(storage)?;
        let ZipState::Reading(buffer) = &mut *state else {
            return Err(LiveError::Expired);
        };
        if chunk.len() > backup::MAX_ARCHIVE - buffer.len() {
            *state = ZipState::Closed;
            return Err(LiveError::InvalidInput);
        }
        buffer.extend_from_slice(&chunk);
        Ok(())
    }

    /// 仅保留白名单中的列表。账号、设置和其他条目均不解压。
    pub fn finish(&self) -> Result<Vec<Collection>, LiveError> {
        let mut state = self.0.lock().map_err(storage)?;
        let ZipState::Reading(bytes) = &*state else {
            return Err(LiveError::Expired);
        };
        let result = backup::Backup::decode(bytes);
        *state = ZipState::Closed;
        let backup = result.map_err(|_| LiveError::Malformed)?;
        let lists = [
            Collection::Favorites,
            Collection::Tags,
            Collection::History,
            Collection::Keywords,
        ]
        .into_iter()
        .filter(|&list| archived(&backup, list).is_some())
        .collect();
        *state = ZipState::Ready(backup);
        Ok(lists)
    }

    /// ZIP 只预览本次明确选择的单表，不自动附带其他表。
    pub fn preview(
        &self,
        library: &LiveLibrary,
        collection: Collection,
    ) -> Result<ImportSummary, LiveError> {
        let state = self.0.lock().map_err(storage)?;
        let ZipState::Ready(backup) = &*state else {
            return Err(LiveError::Expired);
        };
        let bytes = archived(backup, collection).ok_or(LiveError::InvalidInput)?;
        library.preview_bytes(collection, bytes)
    }
}

#[derive(uniffi::Object)]
pub struct ImportPlan(Mutex<Option<Preview>>);

/// 旧 TV 的三张列表共享单次确认句柄。没有覆盖入口。
#[derive(uniffi::Object)]
pub struct LegacyTvPlan(Mutex<Option<simple_live_store::LegacyTvPreview>>);

#[derive(uniffi::Record)]
pub struct LegacyTvSummary {
    pub favorites: i32,
    pub history: i32,
    pub updated_history: i32,
    pub keywords: i32,
    pub skipped: i32,
    pub conflicts: i32,
    pub unsupported: i32,
    pub plan: Arc<LegacyTvPlan>,
}

impl ImportPlan {
    fn take(&self) -> Result<Preview, LiveError> {
        self.0
            .lock()
            .map_err(storage)?
            .take()
            .ok_or(LiveError::Expired)
    }
}

/// 整表覆盖与普通合并使用不同的单次句柄。关闭确认框只释放预览。
#[derive(uniffi::Object)]
pub struct ReplacementPlan(ImportPlan);

#[uniffi::export]
impl ImportPlan {
    pub fn prepare_replacement(&self) -> Result<Arc<ReplacementPlan>, LiveError> {
        let mut pending = self.0.lock().map_err(storage)?;
        let preview = pending.as_ref().ok_or(LiveError::Expired)?;
        preview.overlay_removals().ok_or(LiveError::InvalidInput)?;
        Ok(Arc::new(ReplacementPlan(ImportPlan(Mutex::new(
            pending.take(),
        )))))
    }
}

#[derive(uniffi::Record)]
pub struct ImportSummary {
    pub collection: Collection,
    pub source_ip: Option<String>,
    pub requested_overlay: bool,
    pub overlay_removals: Option<i32>,
    pub tag_count: Option<i32>,
    pub added: i32,
    pub conflicts: i32,
    pub skipped: i32,
    pub duplicates: i32,
    pub unchanged: i32,
    pub invalid: i32,
    pub unsupported: i32,
    pub local_times: i32,
    pub normalized: i32,
    /// 需要人工核对的来源行号，从 1 开始。不传出未经确认的房号或链接。
    pub review_rows: Vec<i32>,
    /// 普通合并实际更新的冲突键，已经包含在 conflicts 中。
    pub merge_updates: i32,
    pub can_merge: bool,
    pub has_merge_changes: bool,
    pub has_overlay_changes: bool,
    pub plan: Arc<ImportPlan>,
}

impl ImportSummary {
    fn new(collection: Collection, preview: Preview) -> Self {
        Self {
            collection,
            source_ip: None,
            requested_overlay: false,
            overlay_removals: preview.overlay_removals().map(|n| n as i32),
            tag_count: preview.tag_count().map(|n| n as i32),
            added: preview.added as i32,
            conflicts: preview.conflicts as i32,
            skipped: preview.skipped as i32,
            duplicates: preview.duplicates() as i32,
            unchanged: preview.unchanged() as i32,
            invalid: preview.invalid() as i32,
            unsupported: preview.unsupported() as i32,
            local_times: preview.local_times() as i32,
            normalized: preview.normalized() as i32,
            review_rows: preview.review_rows().iter().map(|&n| n as i32).collect(),
            merge_updates: preview.merge_updates() as i32,
            can_merge: preview.can_merge(),
            has_merge_changes: preview.has_merge_changes(),
            has_overlay_changes: preview.has_overlay_changes(),
            plan: Arc::new(ImportPlan(Mutex::new(Some(preview)))),
        }
    }
}

#[uniffi::export]
impl LiveLibrary {
    #[uniffi::constructor]
    pub fn new(path: String) -> Result<Arc<Self>, LiveError> {
        let store = Store::open(path).map_err(storage)?;
        Ok(Arc::new(Self(Mutex::new(store))))
    }

    pub fn rooms(&self, history: bool, page: i32) -> Result<RoomPage, LiveError> {
        let number = super::page_number(page)?;
        let window = self
            .db()?
            .library_page(history, number, 48)
            .map_err(storage)?;
        Ok(RoomPage {
            has_more: window.number as usize * 48 < window.total,
            rooms: window
                .rows
                .into_iter()
                .map(|(row, _)| stored_room(row))
                .collect(),
        })
    }

    pub fn watch_history(&self, page: i32) -> Result<WatchPage, LiveError> {
        let number = super::page_number(page)?;
        let window = self
            .db()?
            .library_display_window(true, number, 1, 120)
            .map_err(storage)?;
        Ok(WatchPage {
            has_more: window.number as usize * 120 < window.total,
            records: window
                .rows
                .into_iter()
                .map(|(row, time)| WatchInfo {
                    room: stored_room(row),
                    watched_at: time.unwrap_or_default(),
                })
                .collect(),
        })
    }

    pub fn clear_history(&self) -> Result<(), LiveError> {
        self.db()?.clear_history().map_err(storage)
    }

    pub fn save_favorite_tags(&self, expected: Vec<u8>, data: Vec<u8>) -> Result<(), LiveError> {
        self.db()?
            .save_local_tags(&expected, &data)
            .map_err(storage)
    }

    pub fn follow(&self, room: RoomInfo, enabled: bool) -> Result<(), LiveError> {
        self.db()?
            .set_favorite(&metadata(room), enabled)
            .map_err(storage)
    }

    pub fn followed(&self, site: String, id: String) -> Result<bool, LiveError> {
        self.db()?.is_favorite(&site, &id).map_err(storage)
    }

    pub fn watched(&self, room: RoomInfo) -> Result<(), LiveError> {
        self.db()?.record_watch(&metadata(room)).map_err(storage)
    }

    pub fn forget(&self, site: String, id: String) -> Result<(), LiveError> {
        self.db()?.remove_history(&site, &id).map_err(storage)
    }

    pub fn keywords(&self) -> Result<Vec<String>, LiveError> {
        simple_live_exchange::decode_keywords(&self.export_list(Collection::Keywords)?)
            .map(|list| list.words)
            .ok_or(LiveError::Storage)
    }

    /// 本机明确编辑词表，导入流程只接受预览句柄。
    pub fn save_keywords(&self, data: Vec<u8>) -> Result<(), LiveError> {
        let mut db = self.db()?;
        let plan = db
            .preview_list(&data, List::Keywords)
            .map_err(|_| LiveError::InvalidInput)?;
        // 只接受严格解析出的空数组。备份、局域网和文件导入不经过此入口。
        if let Some((local, [])) = plan.keyword_lists() {
            return db.clear_keywords(local).map_err(storage);
        }
        db.apply_exchange(plan, true).map(|_| ()).map_err(storage)
    }

    pub fn export_list(&self, collection: Collection) -> Result<Vec<u8>, LiveError> {
        let db = self.db()?;
        match collection.list() {
            Some(list) => db.export_list(list),
            None => db.export_tags(),
        }
        .map_err(storage)
    }

    pub fn preview(
        &self,
        collection: Collection,
        data: Vec<u8>,
    ) -> Result<ImportSummary, LiveError> {
        self.preview_bytes(collection, &data)
    }

    pub fn merge(&self, plan: Arc<ImportPlan>) -> Result<i32, LiveError> {
        let preview = plan.take()?;
        if !preview.can_merge() {
            return Err(LiveError::InvalidInput);
        }
        self.db()?
            .apply_sync(preview, false)
            .map(|n| n as i32)
            .map_err(storage)
    }

    /// 宿主传入同一应用的私有 app_flutter 目录。只接受旧 TV 专用盒子。
    pub fn preview_legacy_tv(&self, directory: String) -> Result<LegacyTvSummary, LiveError> {
        let directory = std::path::Path::new(&directory);
        if !directory.is_absolute() {
            return Err(LiveError::InvalidInput);
        }
        #[cfg(target_os = "android")]
        if directory.file_name().is_none_or(|s| s != "app_flutter") {
            return Err(LiveError::InvalidInput);
        }
        let preview = self
            .db()?
            .preview_legacy_tv(directory)
            .map_err(|_| LiveError::Malformed)?
            .ok_or(LiveError::NotFound)?;
        let counts = preview.counts();
        Ok(LegacyTvSummary {
            favorites: counts.favorites as i32,
            history: counts.history as i32,
            updated_history: counts.updated_history as i32,
            keywords: counts.keywords as i32,
            skipped: counts.skipped as i32,
            conflicts: counts.conflicts as i32,
            unsupported: counts.unsupported as i32,
            plan: Arc::new(LegacyTvPlan(Mutex::new(Some(preview)))),
        })
    }

    pub fn merge_legacy_tv(&self, plan: Arc<LegacyTvPlan>) -> Result<i32, LiveError> {
        let preview = plan
            .0
            .lock()
            .map_err(storage)?
            .take()
            .ok_or(LiveError::Expired)?;
        self.db()?
            .merge_legacy_tv(preview)
            .map(|count| count as i32)
            .map_err(storage)
    }

    /// 仅在本机第二次明确确认后调用。Store 仍会复核完整性、数据库和快照版本。
    pub fn replace(&self, plan: Arc<ReplacementPlan>) -> Result<i32, LiveError> {
        self.db()?
            .apply_sync(plan.0.take()?, true)
            .map(|n| n as i32)
            .map_err(storage)
    }

    pub fn undo(&self) -> Result<i32, LiveError> {
        self.db()?
            .undo_exchange()
            .map(|n| n as i32)
            .map_err(storage)
    }
}

/// 仅在收发页显式创建。队列和原生会话同时关闭，不等待 SQLite 解析完成。
#[derive(uniffi::Object)]
pub struct LanReceiver(Mutex<Option<Receiver>>);

struct Receiver {
    session: lan::Session,
    queue: VecDeque<lan::Incoming>,
}

impl Receiver {
    // 与桌面收件箱一致，最多暂存四份。传输层也有独立上限。
    fn collect(&mut self) {
        while self.queue.len() < 4 {
            let Some(item) = self.session.try_recv() else {
                break;
            };
            self.queue.push_back(item);
        }
    }
}

#[derive(uniffi::Record)]
pub struct LanStatus {
    pub receiving: bool,
    pub discovering: bool,
    pub devices: i32,
    pub pending: i32,
    pub addresses: Vec<String>,
}

/// Flutter 手机端按顺序发送关注和分组。仅配对同一来源且意图一致的相邻两份。
fn take_next(queue: &mut VecDeque<lan::Incoming>) -> Option<(lan::Incoming, Option<Vec<u8>>)> {
    let item = queue.pop_front()?;
    let paired = item.kind == lan::Kind::Favorites
        && queue.front().is_some_and(|next| {
            next.kind == lan::Kind::Tags
                && next.source == item.source
                && next.overlay == item.overlay
        });
    let tags = if paired {
        queue.pop_front().map(|t| t.data)
    } else {
        None
    };
    Some((item, tags))
}

fn incoming(
    library: &LiveLibrary,
    item: lan::Incoming,
    tags: Option<Vec<u8>>,
) -> Result<ImportSummary, LiveError> {
    let collection = match item.kind {
        lan::Kind::Favorites => Collection::Favorites,
        lan::Kind::History => Collection::History,
        lan::Kind::Keywords => Collection::Keywords,
        lan::Kind::Tags => Collection::Tags,
    };
    let mut summary = if let Some(tags) = tags {
        let plan = library
            .db()?
            .preview_favorites_with_tags(&item.data, &tags)
            .map_err(|_| LiveError::Malformed)?;
        ImportSummary::new(collection, plan)
    } else {
        library.preview(collection, item.data)?
    };
    summary.source_ip = Some(item.source.to_string());
    summary.requested_overlay = item.overlay;
    Ok(summary)
}

#[derive(uniffi::Object)]
pub struct LanPeer(lan::Device);

#[uniffi::export]
impl LanPeer {
    pub fn label(&self) -> String {
        // 对端可自由填写设备名。限制长度及格式，连接地址始终来自实际报文。
        let clean = |text: &str| {
            text.chars()
                .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.'))
                .take(32)
                .collect::<String>()
        };
        format!(
            "{}　{} · {}",
            self.0.address,
            clean(&self.0.name),
            clean(&self.0.platform)
        )
    }
}

fn identify(discovered: &lan::Device, current: lan::Device) -> Result<Arc<LanPeer>, LiveError> {
    if discovered.address != current.address
        || discovered.id != current.id
        || discovered.platform != current.platform
        || current.version.is_empty()
    {
        return Err(LiveError::Expired);
    }
    Ok(Arc::new(LanPeer(current)))
}

fn network(err: lan::Error) -> LiveError {
    match err {
        lan::Error::InvalidAddress | lan::Error::InvalidData => LiveError::InvalidInput,
        lan::Error::DeviceChanged => LiveError::Expired,
        lan::Error::Cancelled => LiveError::Cancelled,
        lan::Error::Timeout => LiveError::Timeout,
        _ => LiveError::Network,
    }
}

#[uniffi::export]
impl SiteRequest {
    pub fn peer(&self, address: String) -> Result<Arc<LanPeer>, LiveError> {
        let device = lan::connect(&address, &self.cancel).map_err(network)?;
        Ok(Arc::new(LanPeer(device)))
    }

    /// 发现信息只供选择。先从来源 IP 读取 /info，核对同一设备后再让用户确认。
    pub fn verify_peer(&self, peer: &LanPeer) -> Result<Arc<LanPeer>, LiveError> {
        let device = lan::connect(&peer.0.address.to_string(), &self.cancel).map_err(network)?;
        identify(&peer.0, device)
    }

    pub fn send_list(
        &self,
        peer: &LanPeer,
        library: &LiveLibrary,
        collection: Collection,
    ) -> Result<(), LiveError> {
        if peer.0.version.is_empty() {
            return Err(LiveError::Expired);
        }
        // 旧 Flutter TV 的同步路由没有独立分组接口。
        if matches!(collection, Collection::Tags) && peer.0.platform == "tv" {
            return Err(LiveError::Unsupported);
        }
        let kind = match collection {
            Collection::Favorites => lan::Kind::Favorites,
            Collection::History => lan::Kind::History,
            Collection::Tags => lan::Kind::Tags,
            Collection::Keywords => lan::Kind::Keywords,
        };
        let data = library.export_list(collection)?;
        if data == b"[]" {
            return Err(LiveError::InvalidInput);
        }
        lan::send(&peer.0, kind, data, false, &self.cancel).map_err(network)
    }
}

#[uniffi::export]
impl LanReceiver {
    #[uniffi::constructor]
    pub fn new() -> Result<Arc<Self>, LiveError> {
        let session = lan::Session::start().map_err(|_| LiveError::Network)?;
        Ok(Arc::new(Self(Mutex::new(Some(Receiver {
            session,
            queue: VecDeque::new(),
        })))))
    }

    pub fn stop(&self) {
        let closed = self.0.lock().unwrap_or_else(|e| e.into_inner()).take();
        drop(closed);
    }

    pub fn status(&self) -> Result<LanStatus, LiveError> {
        let mut guard = self.0.lock().map_err(storage)?;
        let receiver = guard.as_mut().ok_or(LiveError::Cancelled)?;
        receiver.collect();
        let session = &receiver.session;
        Ok(LanStatus {
            receiving: session.receiving(),
            discovering: session.discovering(),
            devices: session.devices().len() as i32,
            pending: receiver.queue.len() as i32,
            addresses: session
                .addresses()
                .iter()
                .map(ToString::to_string)
                .collect(),
        })
    }

    pub fn devices(&self) -> Result<Vec<Arc<LanPeer>>, LiveError> {
        let guard = self.0.lock().map_err(storage)?;
        let session = &guard.as_ref().ok_or(LiveError::Cancelled)?.session;
        Ok(session
            .devices()
            .into_iter()
            .map(|d| Arc::new(LanPeer(d)))
            .collect())
    }

    pub fn refresh(&self) -> Result<(), LiveError> {
        let guard = self.0.lock().map_err(storage)?;
        guard
            .as_ref()
            .ok_or(LiveError::Cancelled)?
            .session
            .refresh();
        Ok(())
    }

    pub fn receive(&self, library: Arc<LiveLibrary>) -> Result<Option<ImportSummary>, LiveError> {
        let next = {
            let mut guard = self.0.lock().map_err(storage)?;
            let receiver = guard.as_mut().ok_or(LiveError::Cancelled)?;
            receiver.collect();
            take_next(&mut receiver.queue)
        };
        next.map(|(item, tags)| incoming(&library, item, tags))
            .transpose()
    }
}

#[cfg(test)]
mod tests {
    mod legacy_zip;

    use super::*;
    use std::net::Ipv4Addr;

    const FAVORITE: &str = r#"{"siteId":"huya","id":"huya_123","roomId":"123","userName":"甲","face":"","tag":"游戏","addTime":"2026-01-18 12:00:00.100Z"}"#;
    const TAGS: &str =
        r#"[{"id":"1","tag":"游戏","userId":["huya_123"]},{"id":"2","tag":"空组","userId":[]}]"#;

    fn packet(kind: lan::Kind, data: &str, overlay: bool) -> lan::Incoming {
        lan::Incoming {
            source: Ipv4Addr::LOCALHOST,
            kind,
            data: data.as_bytes().to_vec(),
            overlay,
        }
    }

    #[test]
    fn legacy_tv_preview_is_single_use_and_rejects_changed_or_corrupt_boxes() {
        // tools/fixtures/legacy_tv_test.dart 生成的单个 🍀 帧（含原 Hive CRC）。
        const LEAF: &[u8] =
            b"\x17\0\0\0\x01\x04\xf0\x9f\x8d\x80\x04\x04\0\0\0\xf0\x9f\x8d\x80\0\xcb\x9c\xb7";
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("app_flutter");
        let file = root.join("tvdanmushield.hive");
        let db = LiveLibrary::new(dir.path().join("client.db").to_string_lossy().into()).unwrap();
        let preview = || db.preview_legacy_tv(root.to_string_lossy().into());
        assert!(matches!(
            db.preview_legacy_tv("relative".into()),
            Err(LiveError::InvalidInput)
        ));
        assert!(matches!(preview(), Err(LiveError::NotFound)));
        std::fs::create_dir(&root).unwrap();
        std::fs::write(&file, LEAF).unwrap();
        let stale = preview().unwrap();
        assert_eq!(stale.keywords, 1);
        std::fs::write(&file, &LEAF[..LEAF.len() - 1]).unwrap();
        assert_eq!(
            db.merge_legacy_tv(stale.plan.clone()),
            Err(LiveError::Storage)
        );
        assert_eq!(db.merge_legacy_tv(stale.plan), Err(LiveError::Expired));
        assert!(matches!(preview(), Err(LiveError::Malformed)));
        std::fs::write(&file, LEAF).unwrap();
        let plan = preview().unwrap().plan;
        assert!(db.keywords().unwrap().is_empty());
        assert_eq!(db.merge_legacy_tv(plan.clone()), Ok(1));
        assert_eq!(db.merge_legacy_tv(plan), Err(LiveError::Expired));
        assert_eq!(db.keywords().unwrap(), ["🍀"]);
        assert_eq!(db.undo(), Ok(1));
    }

    #[test]
    #[ignore = "先运行 python tools/android-legacy-fixture.py，在旧 TV 隔离副本中生成 Hive 2.2.3 样本"]
    fn legacy_tv_dart_hive_roundtrip() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/android/legacy-tv-fixture/boxes")
            .canonicalize()
            .unwrap();
        let source = || {
            ["tvfollowuser.hive", "tvhostiry.hive", "tvdanmushield.hive"]
                .map(|name| std::fs::read(root.join(name)).unwrap())
        };
        let before = source();
        let dir = tempfile::tempdir().unwrap();
        let open =
            || LiveLibrary::new(dir.path().join("client.db").to_string_lossy().into()).unwrap();
        let db = open();
        let p = db.preview_legacy_tv(root.to_string_lossy().into()).unwrap();
        assert_eq!(
            (
                p.favorites,
                p.history,
                p.updated_history,
                p.keywords,
                p.skipped,
                p.conflicts,
                p.unsupported
            ),
            (2, 1, 0, 2, 0, 0, 1)
        );
        assert_eq!(db.merge_legacy_tv(p.plan), Ok(5));
        let favorites = db.rooms(false, 1).unwrap().rooms;
        assert_eq!(favorites.len(), 2);
        assert!(
            favorites
                .iter()
                .any(|r| r.id == "519001" && r.anchor == "合成关注甲🌙")
        );
        assert!(
            favorites
                .iter()
                .any(|r| r.id == "519002" && r.anchor == "合成关注乙")
        );
        assert_eq!(db.keywords().unwrap(), ["测试屏蔽", "🍀"]);
        let kinds = [
            Collection::Favorites,
            Collection::History,
            Collection::Keywords,
        ];
        let exports = kinds.map(|kind| db.export_list(kind).unwrap());
        assert!(String::from_utf8_lossy(&exports[0]).contains("2025-02-03T04:05:06.789Z"));
        assert!(String::from_utf8_lossy(&exports[1]).contains("2025-02-03T04:47:06.789Z"));
        let mut desktop = Store::open(dir.path().join("desktop.db")).unwrap();
        let mobile =
            LiveLibrary::new(dir.path().join("mobile.db").to_string_lossy().into()).unwrap();
        for (kind, bytes) in kinds.into_iter().zip(exports) {
            let list = kind.list().unwrap();
            let plan = desktop.preview_list(&bytes, list).unwrap();
            desktop.apply_exchange(plan, false).unwrap();
            let returned = desktop.export_list(list).unwrap();
            assert_eq!(returned, bytes);
            let p = mobile.preview(kind, returned).unwrap();
            assert_eq!(mobile.merge(p.plan), Ok(p.added));
            assert_eq!(mobile.export_list(kind).unwrap(), bytes);
        }
        legacy_zip::roundtrip(&desktop, dir.path());
        drop(db);
        let db = open();
        let again = db.preview_legacy_tv(root.to_string_lossy().into()).unwrap();
        assert_eq!((again.skipped, again.unsupported), (5, 1));
        assert_eq!(db.merge_legacy_tv(again.plan), Ok(0));
        assert_eq!(db.undo(), Ok(5));
        assert!(
            db.rooms(false, 1).unwrap().rooms.is_empty()
                && db.rooms(true, 1).unwrap().rooms.is_empty()
        );
        assert!(db.keywords().unwrap().is_empty());
        assert_eq!(source(), before);
    }

    #[test]
    fn zip_preview_is_scoped_to_one_list_and_does_not_consume_the_last_undo() {
        let dir = tempfile::tempdir().unwrap();
        let db = LiveLibrary::new(dir.path().join("sample.db").to_string_lossy().into()).unwrap();
        let data = backup::Backup {
            favorites: Some(format!("[{FAVORITE}]").into_bytes()),
            tags: Some(TAGS.as_bytes().to_vec()),
            keywords: Some(r#"["示例","🎤"]"#.as_bytes().to_vec()),
            ..Default::default()
        }
        .encode()
        .unwrap();
        let zip = ZipImport::new();
        assert!(matches!(
            zip.preview(&db, Collection::Keywords),
            Err(LiveError::Expired)
        ));
        for chunk in data.chunks(17) {
            zip.append(chunk.to_vec()).unwrap();
        }
        assert!(matches!(
            zip.finish().unwrap().as_slice(),
            [
                Collection::Favorites,
                Collection::Tags,
                Collection::Keywords
            ]
        ));
        assert!(matches!(zip.finish(), Err(LiveError::Expired)));
        assert_eq!(zip.append(vec![0]), Err(LiveError::Expired));
        assert!(matches!(
            zip.preview(&db, Collection::History),
            Err(LiveError::InvalidInput)
        ));
        let plan = zip.preview(&db, Collection::Keywords).unwrap();
        assert!(db.keywords().unwrap().is_empty());
        db.merge(plan.plan).unwrap();
        let duplicate = zip.preview(&db, Collection::Keywords).unwrap();
        assert_eq!((duplicate.added, duplicate.skipped), (0, 2));
        assert_eq!((duplicate.unchanged, duplicate.duplicates), (2, 0));
        assert!(duplicate.can_merge && !duplicate.has_merge_changes);
        assert_eq!(duplicate.overlay_removals, Some(0));
        assert!(!duplicate.has_overlay_changes);
        assert_eq!(db.merge(duplicate.plan), Ok(0));
        assert_eq!(db.keywords().unwrap(), ["示例", "🎤"]);
        assert!(db.rooms(false, 1).unwrap().rooms.is_empty());
        assert_eq!(db.export_list(Collection::Tags).unwrap(), b"[]");
        assert!(db.undo().unwrap() > 0);
        assert!(db.keywords().unwrap().is_empty());
        let favorites = zip.preview(&db, Collection::Favorites).unwrap();
        assert!(favorites.tag_count.is_none());
        db.merge(favorites.plan).unwrap();
        assert_eq!(db.db().unwrap().favorite_tags().unwrap().len(), 1);
        db.undo().unwrap();
        assert!(db.rooms(false, 1).unwrap().rooms.is_empty());
        let tags = zip.preview(&db, Collection::Tags).unwrap();
        assert_eq!(tags.tag_count, Some(2));
        db.merge(tags.plan).unwrap();
        assert!(db.rooms(false, 1).unwrap().rooms.is_empty());
        assert_eq!(db.db().unwrap().favorite_tags().unwrap().len(), 2);
        // 兼容仍会提交无变化计划的宿主，保留上次实际写入的撤销资格。
        let merge = || db.merge(zip.preview(&db, Collection::Keywords).unwrap().plan);
        assert_eq!(merge(), Ok(2));
        assert_eq!(merge(), Ok(0));
        assert_eq!(db.keywords().unwrap(), ["示例", "🎤"]);
        assert_eq!(db.undo(), Ok(2));
        assert!(db.keywords().unwrap().is_empty());
        assert_eq!(db.undo(), Ok(0));
    }

    #[test]
    fn share_links_are_classified_offline_and_only_row_numbers_need_review() {
        let dir = tempfile::tempdir().unwrap();
        let db = LiveLibrary::new(dir.path().join("sample.db").to_string_lossy().into()).unwrap();
        let rows = r#"[
            {"siteId":"虎牙直播","roomId":"https://www.huya.com/123?x=example"},
            {"siteId":"bilibili","roomId":"https://b23.tv/Test123"}
        ]"#;
        let preview = db
            .preview(Collection::Favorites, rows.as_bytes().to_vec())
            .unwrap();
        assert_eq!((preview.normalized, preview.added), (1, 1));
        assert_eq!((preview.unsupported, preview.skipped), (1, 1));
        assert_eq!(preview.review_rows, [2]);
        assert_eq!(preview.overlay_removals, None);
        assert_eq!(db.merge(preview.plan), Ok(1));
        let rows = db.rooms(false, 1).unwrap().rooms;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].site, "huya");
        assert_eq!(rows[0].id, "123");
        let data = db.export_list(Collection::Favorites).unwrap();
        assert!(!String::from_utf8_lossy(&data).contains("https://"));
    }

    #[test]
    fn favorite_preview_distinguishes_skipped_rows_and_overlay_only_time_changes() {
        let dir = tempfile::tempdir().unwrap();
        let db = LiveLibrary::new(dir.path().join("sample.db").to_string_lossy().into()).unwrap();
        let other = FAVORITE.replace("huya", "other");
        let rows = format!("[{FAVORITE},{FAVORITE},{{}},{other}]");
        let mixed = incoming(&db, packet(lan::Kind::Favorites, &rows, true), None).unwrap();
        assert_eq!((mixed.added, mixed.conflicts, mixed.skipped), (1, 0, 3));
        assert_eq!((mixed.duplicates, mixed.unchanged), (1, 0));
        assert_eq!((mixed.invalid, mixed.unsupported), (1, 1));
        assert_eq!((mixed.local_times, mixed.normalized), (0, 0));
        assert_eq!(mixed.review_rows, [4]);
        assert!(mixed.has_merge_changes && mixed.requested_overlay);
        assert_eq!(mixed.overlay_removals, None);
        assert_eq!(db.merge(mixed.plan), Ok(1));

        let preview = |row: &str| {
            db.preview(Collection::Favorites, format!("[{row}]").into_bytes())
                .unwrap()
        };
        let export = || db.export_list(Collection::Favorites).unwrap();
        let stale = preview(FAVORITE);
        assert_eq!((stale.unchanged, stale.skipped), (1, 1));
        assert!(!stale.has_merge_changes && !stale.has_overlay_changes);
        let changed = FAVORITE.replace('甲', "乙").replace("2026-", "2025-");
        let update = preview(&changed);
        assert_eq!((update.conflicts, update.merge_updates), (1, 1));
        assert!(update.has_merge_changes && update.has_overlay_changes);
        assert_eq!(db.merge(update.plan), Ok(1));
        assert_eq!(db.merge(stale.plan), Err(LiveError::Storage));
        let merged = export();
        let text = String::from_utf8_lossy(&merged);
        assert!(text.contains('乙') && text.contains("2026-01-18 12:00:00.100Z"));
        let time_only = preview(&changed);
        assert_eq!((time_only.conflicts, time_only.merge_updates), (1, 0));
        assert!(!time_only.has_merge_changes && time_only.has_overlay_changes);
        assert_eq!(time_only.overlay_removals, Some(0));
        assert_eq!(db.merge(time_only.plan), Ok(0));
        assert_eq!(export(), merged);
        let plan = preview(&changed).plan.prepare_replacement().unwrap();
        assert_eq!(db.replace(plan), Ok(1));
        assert!(String::from_utf8_lossy(&export()).contains("2025-01-18 12:00:00.100Z"));
        let again = preview(&changed);
        assert!(!again.has_merge_changes && !again.has_overlay_changes);
        assert_eq!(db.replace(again.plan.prepare_replacement().unwrap()), Ok(0));
        assert_eq!(db.undo(), Ok(1));
        assert_eq!(export(), merged);
    }

    #[test]
    fn history_counts_local_times_and_only_updates_newer_conflicts() {
        let dir = tempfile::tempdir().unwrap();
        let db = LiveLibrary::new(dir.path().join("sample.db").to_string_lossy().into()).unwrap();
        let row = |id: u8, time: &str| {
            format!(r#"{{"siteId":"huya","id":"huya_{id}","roomId":"{id}","updateTime":"{time}"}}"#)
        };
        let first = row(1, "2025-02-03T04:55:00.000001Z");
        let local = row(2, "2025-02-03 12:45:00.1");
        let invalid = row(3, "2025-02-30 12:45:00.1");
        let preview = |rows: &str| {
            db.preview(Collection::History, format!("[{rows}]").into_bytes())
                .unwrap()
        };
        let mixed = preview(&format!("{first},{local},{invalid}"));
        assert_eq!((mixed.added, mixed.local_times, mixed.invalid), (2, 1, 1));
        assert_eq!(db.merge(preview(&first).plan), Ok(1));
        let older = preview(&row(1, "2025-02-03T12:55:00+08:00"));
        assert_eq!((older.conflicts, older.merge_updates), (1, 0));
        assert!(older.can_merge && !older.has_merge_changes && older.has_overlay_changes);
        assert_eq!(db.merge(older.plan), Ok(0));
        let newer = preview(&row(1, "2025-02-03T12:55:00.000002+08:00"));
        assert_eq!((newer.conflicts, newer.merge_updates), (1, 1));
        assert!(newer.has_merge_changes);
        assert_eq!(db.merge(newer.plan), Ok(1));
        assert_eq!(db.undo(), Ok(1));
        assert_eq!(preview(&first).unchanged, 1);
    }

    #[test]
    fn invalid_or_oversized_zip_cannot_be_reused() {
        let zip = ZipImport::new();
        let mut bytes = backup::Backup {
            history: Some(b"[]".to_vec()),
            ..Default::default()
        }
        .encode()
        .unwrap();
        bytes.truncate(bytes.len() / 2);
        zip.append(bytes).unwrap();
        assert!(matches!(zip.finish(), Err(LiveError::Malformed)));
        assert_eq!(zip.append(vec![0]), Err(LiveError::Expired));
        let zip = ZipImport::new();
        assert_eq!(
            zip.append(vec![0; backup::MAX_ARCHIVE + 1]),
            Err(LiveError::InvalidInput)
        );
        assert!(matches!(zip.finish(), Err(LiveError::Expired)));
    }

    #[test]
    fn queue_pairs_only_adjacent_favorites_and_tags_with_matching_sender_and_intent() {
        let favorites = || packet(lan::Kind::Favorites, "[]", true);
        let mut other = packet(lan::Kind::Tags, TAGS, true);
        other.source = Ipv4Addr::new(192, 168, 0, 2);
        let mut queue = VecDeque::from([
            favorites(),
            other,
            favorites(),
            packet(lan::Kind::Tags, TAGS, false),
            favorites(),
            packet(lan::Kind::History, "[]", true),
            packet(lan::Kind::Tags, TAGS, true),
            favorites(),
            packet(lan::Kind::Tags, TAGS, true),
        ]);
        for _ in 0..7 {
            assert!(take_next(&mut queue).unwrap().1.is_none());
        }
        assert_eq!(
            take_next(&mut queue).unwrap().1.as_deref(),
            Some(TAGS.as_bytes())
        );
        assert!(queue.is_empty());
    }

    #[test]
    fn save_keywords_can_explicitly_clear_the_last_word_and_undo() {
        let dir = tempfile::tempdir().unwrap();
        let db = LiveLibrary::new(dir.path().join("sample.db").to_string_lossy().into()).unwrap();
        db.save_keywords(r#"[" 示例 ","示例"]"#.as_bytes().to_vec())
            .unwrap();
        assert_eq!(db.keywords().unwrap(), ["示例"]);
        for invalid in [b"".as_slice(), b"[", b"null", b"[false]", br#"[" "]"#] {
            assert_eq!(
                db.save_keywords(invalid.to_vec()),
                Err(LiveError::InvalidInput)
            );
            assert_eq!(db.keywords().unwrap(), ["示例"]);
        }
        db.save_keywords(b"[]".to_vec()).unwrap();
        assert!(db.keywords().unwrap().is_empty());
        db.save_keywords(b" [ ]\n".to_vec()).unwrap();
        assert_eq!(db.undo(), Ok(1));
        assert_eq!(db.keywords().unwrap(), ["示例"]);
        assert_eq!(db.undo(), Ok(0));
    }

    #[test]
    fn keyword_backups_cannot_clear_the_local_list() {
        let dir = tempfile::tempdir().unwrap();
        let db = LiveLibrary::new(dir.path().join("sample.db").to_string_lossy().into()).unwrap();
        db.save_keywords(br#"["local"]"#.to_vec()).unwrap();
        let empty = backup::Backup {
            keywords: Some(b"[]".to_vec()),
            ..Default::default()
        }
        .encode()
        .unwrap();
        let broken = ZipImport::new();
        broken.append(empty[..empty.len() / 2].to_vec()).unwrap();
        assert!(matches!(broken.finish(), Err(LiveError::Malformed)));
        assert_eq!(db.keywords().unwrap(), ["local"]);
        let zip = ZipImport::new();
        zip.append(empty).unwrap();
        zip.finish().unwrap();
        for preview in [
            zip.preview(&db, Collection::Keywords).unwrap(),
            db.preview(Collection::Keywords, b"[]".to_vec()).unwrap(),
        ] {
            assert_eq!(preview.overlay_removals, None);
            assert!(matches!(
                preview.plan.prepare_replacement(),
                Err(LiveError::InvalidInput)
            ));
            assert_eq!(db.keywords().unwrap(), ["local"]);
        }
        assert_eq!(
            db.merge(zip.preview(&db, Collection::Keywords).unwrap().plan),
            Ok(0)
        );
        assert_eq!(db.keywords().unwrap(), ["local"]);
    }

    #[test]
    fn requested_overlay_does_not_replace_on_merge_or_when_confirmation_is_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let db = LiveLibrary::new(dir.path().join("sample.db").to_string_lossy().into()).unwrap();
        db.save_keywords(br#"["local"]"#.to_vec()).unwrap();
        let preview =
            || incoming(&db, packet(lan::Kind::Keywords, r#"["new"]"#, true), None).unwrap();
        let summary = preview();
        assert_eq!(summary.source_ip.as_deref(), Some("127.0.0.1"));
        assert!(summary.requested_overlay);
        assert_eq!(summary.overlay_removals, Some(1));
        drop(summary.plan.prepare_replacement().unwrap());
        assert_eq!(db.merge(summary.plan), Err(LiveError::Expired));
        assert_eq!(db.keywords().unwrap(), ["local"]);
        db.merge(preview().plan).unwrap();
        assert_eq!(db.keywords().unwrap(), ["local", "new"]);
        let stale = preview().plan.prepare_replacement().unwrap();
        db.save_keywords(br#"["changed"]"#.to_vec()).unwrap();
        assert_eq!(db.replace(stale), Err(LiveError::Storage));
        assert_eq!(db.keywords().unwrap(), ["changed"]);
    }

    #[test]
    fn replacement_requires_complete_data_and_undo_restores_both_lists_after_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let open =
            || LiveLibrary::new(dir.path().join("sample.db").to_string_lossy().into()).unwrap();
        let db = open();
        db.follow(
            RoomInfo::from(simple_live_sites::Room {
                site: "huya".into(),
                id: "old".into(),
                anchor: "旧".into(),
                ..Default::default()
            }),
            true,
        )
        .unwrap();
        let before = db.export_list(Collection::Favorites).unwrap();
        let before_tags = db.export_list(Collection::Tags).unwrap();
        for data in [
            "[]".to_string(),
            format!("[{FAVORITE},{{}}]"),
            format!("[{FAVORITE},{FAVORITE}]"),
        ] {
            let preview = db
                .preview(Collection::Favorites, data.into_bytes())
                .unwrap();
            assert_eq!(preview.overlay_removals, None);
            assert!(matches!(
                preview.plan.prepare_replacement(),
                Err(LiveError::InvalidInput)
            ));
        }
        let item = packet(lan::Kind::Favorites, &format!("[{FAVORITE}]"), true);
        let summary = incoming(&db, item, Some(TAGS.as_bytes().to_vec())).unwrap();
        assert_eq!(summary.tag_count, Some(2));
        assert_eq!(summary.overlay_removals, Some(1));
        let pending = summary.plan.prepare_replacement().unwrap();
        assert_eq!(db.export_list(Collection::Favorites).unwrap(), before);
        assert!(matches!(
            summary.plan.prepare_replacement(),
            Err(LiveError::Expired)
        ));
        assert!(db.replace(pending.clone()).unwrap() > 0);
        assert_eq!(db.replace(pending), Err(LiveError::Expired));
        assert_eq!(db.rooms(false, 1).unwrap().rooms[0].id, "123");
        assert_eq!(db.db().unwrap().favorite_tags().unwrap().len(), 2);
        drop(db);
        let db = open();
        assert!(db.undo().unwrap() > 0);
        assert_eq!(db.export_list(Collection::Favorites).unwrap(), before);
        assert_eq!(db.export_list(Collection::Tags).unwrap(), before_tags);
        assert_eq!(db.undo(), Ok(0));
    }

    #[test]
    fn discovery_checks_identity_and_cannot_send_without_http_verification() {
        let seen = lan::Device {
            id: "one".into(),
            name: "TV\u{202e}设备".into(),
            platform: "tv".into(),
            address: Ipv4Addr::LOCALHOST,
            version: String::new(),
        };
        let mut reply = seen.clone();
        reply.version = "1".into();
        let legacy = identify(&seen, reply.clone()).unwrap();
        assert_eq!(legacy.label(), "127.0.0.1　TV设备 · tv");
        reply.id = "two".into();
        assert!(matches!(identify(&seen, reply), Err(LiveError::Expired)));
        let dir = tempfile::tempdir().unwrap();
        let db = LiveLibrary::new(dir.path().join("sample.db").to_string_lossy().into()).unwrap();
        let request = SiteRequest::new();
        assert_eq!(
            request.send_list(&legacy, &db, Collection::Tags),
            Err(LiveError::Unsupported)
        );
        let peer = LanPeer(seen);
        assert_eq!(
            request.send_list(&peer, &db, Collection::Favorites),
            Err(LiveError::Expired)
        );
        request.cancel();
        assert!(matches!(
            request.verify_peer(&peer),
            Err(LiveError::Cancelled)
        ));
        let stopped = LanReceiver(Mutex::new(None));
        stopped.stop();
        assert_eq!(stopped.refresh(), Err(LiveError::Cancelled));
        assert!(matches!(stopped.receive(db), Err(LiveError::Cancelled)));
    }

    #[test]
    fn preview_is_bound_to_snapshot_and_can_only_be_applied_once() {
        let dir = tempfile::tempdir().unwrap();
        let db = LiveLibrary::new(dir.path().join("sample.db").to_string_lossy().into()).unwrap();
        let preview = || {
            db.preview(Collection::Keywords, br#"["word","word"]"#.to_vec())
                .unwrap()
        };
        let a = preview();
        let b = preview();
        assert_eq!((a.added, a.skipped), (1, 1));
        assert!(db.keywords().unwrap().is_empty());
        assert_eq!(db.merge(a.plan.clone()), Ok(1));
        assert_eq!(db.merge(a.plan), Err(LiveError::Expired));
        assert_eq!(db.merge(b.plan), Err(LiveError::Storage));
        assert_eq!(db.keywords().unwrap(), ["word"]);
        assert_eq!(preview().added, 0);
        db.undo().unwrap();
        assert!(db.keywords().unwrap().is_empty());
    }

    #[test]
    fn watch_and_follow_are_independent_and_restart_safe() {
        let dir = tempfile::tempdir().unwrap();
        let open =
            || LiveLibrary::new(dir.path().join("sample.db").to_string_lossy().into()).unwrap();
        let db = open();
        let row = RoomInfo::from(simple_live_sites::Room {
            site: "huya".into(),
            id: "123".into(),
            anchor: "测试".into(),
            ..Default::default()
        });
        db.follow(row.clone(), true).unwrap();
        db.watched(row.clone()).unwrap();
        drop(db);
        let db = open();
        assert_eq!(db.rooms(false, 1).unwrap().rooms.len(), 1);
        let records = db.watch_history(1).unwrap().records;
        assert_eq!(records[0].room.id, row.id);
        assert!(!records[0].watched_at.is_empty());
        db.forget(row.site.clone(), row.id.clone()).unwrap();
        assert!(db.rooms(true, 1).unwrap().rooms.is_empty());
        db.watched(row.clone()).unwrap();
        db.clear_history().unwrap();
        assert!(db.watch_history(1).unwrap().records.is_empty());
        assert!(db.followed(row.site, row.id).unwrap());
    }
}
