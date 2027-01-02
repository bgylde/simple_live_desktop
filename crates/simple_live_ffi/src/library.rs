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
pub struct LiveLibrary(Arc<Mutex<Store>>);

impl LiveLibrary {
    pub(super) fn store_arc(&self) -> &Arc<Mutex<Store>> {
        &self.0
    }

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

    /// 一键合并（或覆盖）ZIP 中的全部列表，单事务写入并生成单一撤销点。
    pub fn apply_all(
        &self,
        library: &LiveLibrary,
        overlay: bool,
    ) -> Result<crate::webdav::SyncReportFfi, LiveError> {
        let mut state = self.0.lock().map_err(storage)?;
        let ZipState::Ready(backup) = &*state else {
            return Err(LiveError::Expired);
        };
        let bytes = backup.encode().map_err(|_| LiveError::Malformed)?;
        *state = ZipState::Closed;
        drop(state);
        library.import_zip_all(bytes, overlay)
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
        Ok(Arc::new(Self(Arc::new(Mutex::new(store)))))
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

#[derive(uniffi::Record)]
pub struct QrMatrix {
    pub side: i32,
    pub modules: Vec<u8>,
}

/// 生成带四格白边静区的二维码点阵。仅用于局域网地址等非敏感显示内容。
#[uniffi::export]
pub fn encode_qr(text: String) -> Result<QrMatrix, LiveError> {
    if text.is_empty() || text.len() > 1024 || text.chars().any(char::is_control) {
        return Err(LiveError::InvalidInput);
    }
    let (side, modules) = crate::login::qr_matrix(text.as_bytes())?;
    Ok(QrMatrix { side, modules })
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
        queue.pop_front().map(|mut t| std::mem::take(&mut t.data))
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
        lan::Kind::BiliAccount
        | lan::Kind::DouyuAccount
        | lan::Kind::HuyaAccount
        | lan::Kind::DouyinAccount
        | lan::Kind::WebDavConfig => return Err(LiveError::Malformed),
    };
    let mut summary = if let Some(tags) = tags {
        let plan = library
            .db()?
            .preview_favorites_with_tags(&item.data, &tags)
            .map_err(|_| LiveError::Malformed)?;
        ImportSummary::new(collection, plan)
    } else {
        library.preview(collection, item.data.clone())?
    };
    summary.source_ip = Some(item.source.to_string());
    summary.requested_overlay = item.overlay;
    Ok(summary)
}

#[derive(uniffi::Record)]
pub struct LanDeviceInfo {
    pub id: String,
    pub name: String,
    pub platform: String,
    pub address: String,
    pub version: String,
}

#[derive(uniffi::Object)]
pub struct LanBiliAccount {
    source_ip: String,
    cookie: Mutex<Option<Vec<u8>>>,
}

impl Drop for LanBiliAccount {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.cookie.lock()
            && let Some(bytes) = guard.as_mut()
        {
            bytes.fill(0);
        }
    }
}

#[uniffi::export]
impl LanBiliAccount {
    pub fn source_ip(&self) -> String {
        self.source_ip.clone()
    }
}

#[derive(uniffi::Record)]
pub struct LanPendingInfo {
    pub source_ip: String,
    pub kind_label: String,
    pub overlay: bool,
    pub count: i32,
}

#[derive(uniffi::Object)]
pub struct LanAccount {
    site: String,
    source_ip: String,
    cookie: Mutex<Option<Vec<u8>>>,
}

impl Drop for LanAccount {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.cookie.lock()
            && let Some(bytes) = guard.as_mut()
        {
            bytes.fill(0);
        }
    }
}

#[uniffi::export]
impl LanAccount {
    pub fn site(&self) -> String {
        self.site.clone()
    }

    pub fn source_ip(&self) -> String {
        self.source_ip.clone()
    }
}

#[derive(uniffi::Enum)]
pub enum LanIncoming {
    List { summary: ImportSummary },
    BiliAccount { account: Arc<LanBiliAccount> },
}

#[derive(uniffi::Enum)]
pub enum LanIncomingV2 {
    List { summary: ImportSummary },
    Account { account: Arc<LanAccount> },
}

#[derive(Clone, Copy, uniffi::Enum)]
pub enum LanSyncModeFfi {
    Bidirectional,
    PushMerge,
    PushOverlay,
}

#[derive(Clone, uniffi::Record)]
pub struct LanSyncedEventFfi {
    pub source_ip: String,
    pub device_name: String,
    pub report: crate::webdav::SyncReportFfi,
}

#[derive(Clone, uniffi::Record)]
pub struct LanApprovalInfoFfi {
    pub source_ip: String,
    pub device_name: String,
    pub mode: LanSyncModeFfi,
    pub scope: crate::webdav::SyncScopeFfi,
}

#[derive(Clone, uniffi::Record)]
pub struct LanAccountPullInfoFfi {
    pub source_ip: String,
    pub device_name: String,
    pub site: String,
}

#[derive(uniffi::Object)]
pub struct LanWebDavConfig {
    source_ip: String,
    url: String,
    username: String,
    is_plain_http: bool,
    password: Mutex<Option<Vec<u8>>>,
}

impl Drop for LanWebDavConfig {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.password.lock()
            && let Some(bytes) = guard.as_mut()
        {
            bytes.fill(0);
        }
    }
}

#[uniffi::export]
impl LanWebDavConfig {
    pub fn source_ip(&self) -> String {
        self.source_ip.clone()
    }

    pub fn url(&self) -> String {
        self.url.clone()
    }

    pub fn username(&self) -> String {
        self.username.clone()
    }

    pub fn is_plain_http(&self) -> bool {
        self.is_plain_http
    }

    /// 一次性取出密码字节供宿主加密保存，随后内部缓冲清零。
    pub fn take_password(&self) -> Result<Vec<u8>, LiveError> {
        self.password
            .lock()
            .map_err(storage)?
            .take()
            .ok_or(LiveError::Expired)
    }
}

#[derive(uniffi::Enum)]
pub enum LanIncomingV3 {
    List { summary: ImportSummary },
    Account { account: Arc<LanAccount> },
    WebDavConfig { config: Arc<LanWebDavConfig> },
}

#[derive(uniffi::Object)]
pub struct LanPeer(lan::Device);

fn clean_peer_text(text: &str, max_len: usize) -> String {
    text.chars()
        .filter(|c| !c.is_control() && *c != '\u{202e}')
        .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.'))
        .take(max_len)
        .collect::<String>()
        .trim()
        .to_owned()
}

#[uniffi::export]
impl LanPeer {
    pub fn label(&self) -> String {
        // 对端可自由填写设备名。限制长度及格式，连接地址始终来自实际报文。
        format!(
            "{}　{} · {}",
            self.0.address,
            clean_peer_text(&self.0.name, 32),
            clean_peer_text(&self.0.platform, 32)
        )
    }

    pub fn info(&self) -> LanDeviceInfo {
        LanDeviceInfo {
            id: clean_peer_text(&self.0.id, 32),
            name: {
                let name = clean_peer_text(&self.0.name, 48);
                if name.is_empty() {
                    "Simple Live".into()
                } else {
                    name
                }
            },
            platform: clean_peer_text(&self.0.platform, 24).to_ascii_lowercase(),
            address: self.0.address.to_string(),
            version: clean_peer_text(&self.0.version, 24),
        }
    }

    pub fn supports_v2(&self) -> bool {
        self.0.supports_v2()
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

fn pending_label(queue: &VecDeque<lan::Incoming>) -> Option<LanPendingInfo> {
    let front = queue.front()?;
    let paired = front.kind == lan::Kind::Favorites
        && queue.get(1).is_some_and(|next| {
            next.kind == lan::Kind::Tags
                && next.source == front.source
                && next.overlay == front.overlay
        });
    let kind_label = match front.kind {
        lan::Kind::Favorites if paired => "关注与标签",
        lan::Kind::Favorites => "关注列表",
        lan::Kind::Tags => "关注标签",
        lan::Kind::History => "观看记录",
        lan::Kind::Keywords => "弹幕屏蔽词",
        lan::Kind::BiliAccount => "哔哩哔哩账号",
        lan::Kind::DouyuAccount => "斗鱼账号",
        lan::Kind::HuyaAccount => "虎牙账号",
        lan::Kind::DouyinAccount => "抖音账号",
        lan::Kind::WebDavConfig => "WebDAV 配置",
    };
    Some(LanPendingInfo {
        source_ip: front.source.to_string(),
        kind_label: kind_label.into(),
        overlay: front.overlay,
        count: queue.len() as i32,
    })
}

/// 按宿主提供的设备身份启动局域网接收与发现。
#[uniffi::export]
pub fn start_lan_receiver(
    name: String,
    platform: String,
    version: String,
) -> Result<Arc<LanReceiver>, LiveError> {
    let session = lan::Session::start_with(lan::Profile {
        name,
        platform,
        version,
    })
    .map_err(|_| LiveError::Network)?;
    Ok(Arc::new(LanReceiver(Mutex::new(Some(Receiver {
        session,
        queue: VecDeque::new(),
    })))))
}

/// 启动绑定本地数据库的 V2 局域网双向同步会话。
#[uniffi::export]
pub fn start_lan_receiver_v2(
    library: Arc<LiveLibrary>,
    name: String,
    platform: String,
    version: String,
    ask_before_write: bool,
) -> Result<Arc<LanReceiver>, LiveError> {
    let session = lan::Session::start_with_store(
        lan::Profile {
            name,
            platform,
            version,
        },
        Arc::clone(library.store_arc()),
        Arc::new(std::sync::atomic::AtomicBool::new(ask_before_write)),
    )
    .map_err(|_| LiveError::Network)?;
    Ok(Arc::new(LanReceiver(Mutex::new(Some(Receiver {
        session,
        queue: VecDeque::new(),
    })))))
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
        self.send_list_with_overlay(peer, library, collection, false)
    }

    pub fn send_list_with_overlay(
        &self,
        peer: &LanPeer,
        library: &LiveLibrary,
        collection: Collection,
        overlay: bool,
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
        lan::send(&peer.0, kind, data, overlay, &self.cancel).map_err(network)
    }

    /// 对齐 Flutter 端 syncFollowAndTag：先发关注列表，非 TV 对端紧接着发送分组标签。
    pub fn send_follow_and_tags(
        &self,
        peer: &LanPeer,
        library: &LiveLibrary,
        overlay: bool,
    ) -> Result<(), LiveError> {
        if peer.0.version.is_empty() {
            return Err(LiveError::Expired);
        }
        let favorites = library.export_list(Collection::Favorites)?;
        if favorites == b"[]" {
            return Err(LiveError::InvalidInput);
        }
        let tags = if peer.0.platform != "tv" {
            Some(library.export_list(Collection::Tags)?)
        } else {
            None
        };
        lan::send(
            &peer.0,
            lan::Kind::Favorites,
            favorites,
            overlay,
            &self.cancel,
        )
        .map_err(network)?;
        if let Some(tags) = tags {
            lan::send(&peer.0, lan::Kind::Tags, tags, overlay, &self.cancel).map_err(network)?;
        }
        Ok(())
    }

    /// 仅在用户显式确认明文局域网发送后调用。
    pub fn send_bili_account(&self, peer: &LanPeer) -> Result<(), LiveError> {
        self.send_site_account(peer, "bilibili".into())
    }

    /// 仅在用户显式确认明文局域网发送后调用，支持全部四平台。
    pub fn send_site_account(&self, peer: &LanPeer, site: String) -> Result<(), LiveError> {
        if peer.0.version.is_empty() {
            return Err(LiveError::Expired);
        }
        let site_id = simple_live_sites::SiteId::parse(&site).ok_or(LiveError::InvalidInput)?;
        let kind = lan::Kind::account_kind(site_id.as_str()).ok_or(LiveError::InvalidInput)?;
        let session = crate::login::hub_session(site_id).ok_or(LiveError::NotFound)?;
        let cookie = session.sync_cookie().map_err(LiveError::from)?;
        lan::send_account(&peer.0, kind, &cookie, &self.cancel).map_err(network)
    }

    /// 请求从对端拉取指定平台账号（需对端用户确认后回传，返回待确认账号句柄）。
    pub fn pull_site_account(
        &self,
        peer: &LanPeer,
        site: String,
        local_name: String,
    ) -> Result<Arc<LanAccount>, LiveError> {
        if peer.0.version.is_empty() {
            return Err(LiveError::Expired);
        }
        let site_id = simple_live_sites::SiteId::parse(&site).ok_or(LiveError::InvalidInput)?;
        let kind = lan::Kind::account_kind(site_id.as_str()).ok_or(LiveError::InvalidInput)?;
        let cookie =
            lan::pull_account(&peer.0, kind, &local_name, &self.cancel).map_err(network)?;
        let mut bytes = Vec::with_capacity(cookie.len());
        bytes.extend_from_slice(cookie.as_bytes());
        Ok(Arc::new(LanAccount {
            site: site_id.as_str().to_owned(),
            source_ip: peer.0.address.to_string(),
            cookie: Mutex::new(Some(bytes)),
        }))
    }

    /// 发起局域网 V2 双向/批量同步；对端为旧版时自动降级为顺序 V1 推送。
    #[allow(clippy::too_many_arguments)]
    pub fn lan_sync_v2(
        &self,
        peer: &LanPeer,
        library: &LiveLibrary,
        scope: crate::webdav::SyncScopeFfi,
        mode: LanSyncModeFfi,
        local_name: String,
        local_platform: String,
        local_version: String,
    ) -> Result<crate::webdav::SyncReportFfi, LiveError> {
        if peer.0.version.is_empty() {
            return Err(LiveError::Expired);
        }
        let lan_mode = match mode {
            LanSyncModeFfi::Bidirectional => lan::LanSyncMode::Bidirectional,
            LanSyncModeFfi::PushMerge => lan::LanSyncMode::PushMerge,
            LanSyncModeFfi::PushOverlay => lan::LanSyncMode::PushOverlay,
        };
        let profile = lan::Profile {
            name: local_name,
            platform: local_platform,
            version: local_version,
        };
        let report = lan::exchange_v2(
            &peer.0,
            library.store_arc(),
            scope.into(),
            lan_mode,
            &profile,
            &self.cancel,
        )
        .map_err(network)?;
        Ok(report.into())
    }

    /// 推送 WebDAV 配置至对端（接收端需用户 1 次确认后加密保存）。
    pub fn send_webdav_config(
        &self,
        peer: &LanPeer,
        url: String,
        username: String,
        password: Vec<u8>,
    ) -> Result<(), LiveError> {
        if peer.0.version.is_empty() {
            return Err(LiveError::Expired);
        }
        lan::send_webdav_config(&peer.0, &url, &username, &password, &self.cancel).map_err(network)
    }

    /// 核验收到的局域网哔哩哔哩账号，仅返回待用户确认的临时登录句柄。
    pub fn verify_lan_bili_account(
        &self,
        account: &LanBiliAccount,
    ) -> Result<Arc<crate::login::BiliLogin>, LiveError> {
        super::check(&self.cancel)?;
        let bytes = account
            .cookie
            .lock()
            .map_err(storage)?
            .take()
            .ok_or(LiveError::Expired)?;
        let session = simple_live_sites::account::Session::from_cookie(
            simple_live_sites::SiteId::Bilibili,
            bytes,
            &self.cancel,
        )
        .map_err(LiveError::from)?;
        super::check(&self.cancel)?;
        Ok(crate::login::BiliLogin::pending(session))
    }

    /// 核验收到的任意平台局域网账号，返回待确认并自动保存的句柄。
    pub fn verify_lan_account(
        &self,
        account: &LanAccount,
    ) -> Result<Arc<crate::login::PendingLanAccount>, LiveError> {
        super::check(&self.cancel)?;
        let site_id =
            simple_live_sites::SiteId::parse(&account.site).ok_or(LiveError::InvalidInput)?;
        let bytes = account
            .cookie
            .lock()
            .map_err(storage)?
            .take()
            .ok_or(LiveError::Expired)?;
        let session =
            simple_live_sites::account::AccountSession::from_cookie(site_id, bytes, &self.cancel)
                .map_err(LiveError::from)?;
        super::check(&self.cancel)?;
        Ok(crate::login::PendingLanAccount::new(
            account.source_ip.clone(),
            session,
        ))
    }
}

#[uniffi::export]
impl LanReceiver {
    #[uniffi::constructor]
    pub fn new() -> Result<Arc<Self>, LiveError> {
        start_lan_receiver(
            "Simple Live".into(),
            std::env::consts::OS.into(),
            env!("CARGO_PKG_VERSION").into(),
        )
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

    pub fn peek_pending(&self) -> Result<Option<LanPendingInfo>, LiveError> {
        let mut guard = self.0.lock().map_err(storage)?;
        let receiver = guard.as_mut().ok_or(LiveError::Cancelled)?;
        receiver.collect();
        Ok(pending_label(&receiver.queue))
    }

    pub fn ignore_next(&self) -> Result<bool, LiveError> {
        let mut guard = self.0.lock().map_err(storage)?;
        let receiver = guard.as_mut().ok_or(LiveError::Cancelled)?;
        receiver.collect();
        Ok(take_next(&mut receiver.queue).is_some())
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

    pub fn receive_next(
        &self,
        library: Arc<LiveLibrary>,
    ) -> Result<Option<LanIncoming>, LiveError> {
        let next = {
            let mut guard = self.0.lock().map_err(storage)?;
            let receiver = guard.as_mut().ok_or(LiveError::Cancelled)?;
            receiver.collect();
            take_next(&mut receiver.queue)
        };
        let Some((item, tags)) = next else {
            return Ok(None);
        };
        if item.kind == lan::Kind::BiliAccount {
            let cookie = lan::extract_bili_cookie(&item.data).ok_or(LiveError::Malformed)?;
            let mut bytes = Vec::with_capacity(cookie.len());
            bytes.extend_from_slice(&cookie);
            return Ok(Some(LanIncoming::BiliAccount {
                account: Arc::new(LanBiliAccount {
                    source_ip: item.source.to_string(),
                    cookie: Mutex::new(Some(bytes)),
                }),
            }));
        }
        incoming(&library, item, tags).map(|summary| Some(LanIncoming::List { summary }))
    }

    pub fn receive_next_v2(
        &self,
        library: Arc<LiveLibrary>,
    ) -> Result<Option<LanIncomingV2>, LiveError> {
        let next = {
            let mut guard = self.0.lock().map_err(storage)?;
            let receiver = guard.as_mut().ok_or(LiveError::Cancelled)?;
            receiver.collect();
            take_next(&mut receiver.queue)
        };
        let Some((item, tags)) = next else {
            return Ok(None);
        };
        if item.kind.is_account() {
            let site = item.kind.account_site().ok_or(LiveError::Malformed)?;
            let cookie =
                lan::extract_account_cookie(item.kind, &item.data).ok_or(LiveError::Malformed)?;
            let mut bytes = Vec::with_capacity(cookie.len());
            bytes.extend_from_slice(&cookie);
            return Ok(Some(LanIncomingV2::Account {
                account: Arc::new(LanAccount {
                    site: site.to_owned(),
                    source_ip: item.source.to_string(),
                    cookie: Mutex::new(Some(bytes)),
                }),
            }));
        }
        incoming(&library, item, tags).map(|summary| Some(LanIncomingV2::List { summary }))
    }

    pub fn set_ask_before_write(&self, ask: bool) -> Result<(), LiveError> {
        let guard = self.0.lock().map_err(storage)?;
        guard
            .as_ref()
            .ok_or(LiveError::Cancelled)?
            .session
            .set_ask_before_write(ask);
        Ok(())
    }

    pub fn poll_synced_events(&self) -> Result<Vec<LanSyncedEventFfi>, LiveError> {
        let guard = self.0.lock().map_err(storage)?;
        let session = &guard.as_ref().ok_or(LiveError::Cancelled)?.session;
        Ok(session
            .poll_synced_events()
            .into_iter()
            .map(|ev| LanSyncedEventFfi {
                source_ip: ev.source.to_string(),
                device_name: ev.device_name,
                report: ev.report.into(),
            })
            .collect())
    }

    pub fn peek_account_pull(&self) -> Result<Option<LanAccountPullInfoFfi>, LiveError> {
        let guard = self.0.lock().map_err(storage)?;
        let session = &guard.as_ref().ok_or(LiveError::Cancelled)?.session;
        Ok(session
            .peek_account_pull()
            .map(|info| LanAccountPullInfoFfi {
                source_ip: info.source.to_string(),
                device_name: info.device_name,
                site: info.site,
            }))
    }

    /// 响应对端发起的账号拉取请求；允许时自动读取当前已登录凭证回传，不向 UI 暴露明文 Cookie。
    pub fn respond_account_pull(&self, allow: bool) -> Result<bool, LiveError> {
        let guard = self.0.lock().map_err(storage)?;
        let session = &guard.as_ref().ok_or(LiveError::Cancelled)?.session;
        if !allow {
            return Ok(session.respond_account_pull(None));
        }
        let Some(info) = session.peek_account_pull() else {
            return Ok(false);
        };
        let Some(site_id) = simple_live_sites::SiteId::parse(&info.site) else {
            return Ok(session.respond_account_pull(None));
        };
        let cookie = crate::login::hub_session(site_id).and_then(|s| s.sync_cookie().ok());
        let sent = cookie.is_some();
        session.respond_account_pull(cookie);
        Ok(sent)
    }

    pub fn peek_approval(&self) -> Result<Option<LanApprovalInfoFfi>, LiveError> {
        let guard = self.0.lock().map_err(storage)?;
        let session = &guard.as_ref().ok_or(LiveError::Cancelled)?.session;
        Ok(session.peek_approval().map(|info| LanApprovalInfoFfi {
            source_ip: info.source.to_string(),
            device_name: info.device_name,
            mode: match info.mode {
                lan::LanSyncMode::Bidirectional => LanSyncModeFfi::Bidirectional,
                lan::LanSyncMode::PushMerge => LanSyncModeFfi::PushMerge,
                lan::LanSyncMode::PushOverlay => LanSyncModeFfi::PushOverlay,
            },
            scope: crate::webdav::SyncScopeFfi {
                favorites: info.scope.favorites,
                history: info.scope.history,
                keywords: info.scope.keywords,
            },
        }))
    }

    pub fn respond_approval(&self, allow: bool) -> Result<bool, LiveError> {
        let guard = self.0.lock().map_err(storage)?;
        let session = &guard.as_ref().ok_or(LiveError::Cancelled)?.session;
        Ok(session.respond_approval(allow))
    }

    pub fn receive_next_v3(
        &self,
        library: Arc<LiveLibrary>,
    ) -> Result<Option<LanIncomingV3>, LiveError> {
        let next = {
            let mut guard = self.0.lock().map_err(storage)?;
            let receiver = guard.as_mut().ok_or(LiveError::Cancelled)?;
            receiver.collect();
            take_next(&mut receiver.queue)
        };
        let Some((item, tags)) = next else {
            return Ok(None);
        };
        if item.kind == lan::Kind::WebDavConfig {
            let cfg = lan::extract_webdav_config(&item.data).ok_or(LiveError::Malformed)?;
            let is_plain_http = cfg.is_plain_http();
            let mut bytes = Vec::with_capacity(cfg.password.len());
            bytes.extend_from_slice(&cfg.password);
            return Ok(Some(LanIncomingV3::WebDavConfig {
                config: Arc::new(LanWebDavConfig {
                    source_ip: item.source.to_string(),
                    url: cfg.url,
                    username: cfg.username,
                    is_plain_http,
                    password: Mutex::new(Some(bytes)),
                }),
            }));
        }
        if item.kind.is_account() {
            let site = item.kind.account_site().ok_or(LiveError::Malformed)?;
            let cookie =
                lan::extract_account_cookie(item.kind, &item.data).ok_or(LiveError::Malformed)?;
            let mut bytes = Vec::with_capacity(cookie.len());
            bytes.extend_from_slice(&cookie);
            return Ok(Some(LanIncomingV3::Account {
                account: Arc::new(LanAccount {
                    site: site.to_owned(),
                    source_ip: item.source.to_string(),
                    cookie: Mutex::new(Some(bytes)),
                }),
            }));
        }
        incoming(&library, item, tags).map(|summary| Some(LanIncomingV3::List { summary }))
    }
}

#[cfg(test)]
mod tests {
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
        // 单个 🍀 帧（含原 Hive CRC）。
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
            protocol: 1,
            capabilities: vec![],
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

    #[test]
    fn lan_helpers_cover_qr_device_info_pending_label_and_bili_account_guards() {
        let qr = encode_qr("192.168.1.10;10.0.0.5".into()).unwrap();
        assert_eq!(qr.modules.len(), (qr.side as usize) * (qr.side as usize));
        assert_eq!(encode_qr("".into()).err(), Some(LiveError::InvalidInput));
        assert_eq!(
            encode_qr("192.168.1.10\n".into()).err(),
            Some(LiveError::InvalidInput)
        );

        let raw_device = lan::Device {
            id: "dev1".into(),
            name: "客厅\u{202e}电视".into(),
            platform: "TV".into(),
            address: Ipv4Addr::new(192, 168, 1, 8),
            version: "1.0.2".into(),
            protocol: 2,
            capabilities: vec!["bidirectional".into()],
        };
        let peer = LanPeer(raw_device);
        let info = peer.info();
        assert_eq!(info.id, "dev1");
        assert_eq!(info.name, "客厅电视");
        assert_eq!(info.platform, "tv");
        assert_eq!(info.address, "192.168.1.8");
        assert_eq!(info.version, "1.0.2");

        let mut queue = VecDeque::from([
            packet(lan::Kind::Favorites, "[]", true),
            packet(lan::Kind::Tags, TAGS, true),
            packet(
                lan::Kind::BiliAccount,
                r#"{"cookie":"SESSDATA=sample; DedeUserID=1"}"#,
                false,
            ),
        ]);
        let first = pending_label(&queue).unwrap();
        assert_eq!(first.kind_label, "关注与标签");
        assert!(first.overlay);
        assert_eq!(first.count, 3);
        let _ = take_next(&mut queue).unwrap();
        let second = pending_label(&queue).unwrap();
        assert_eq!(second.kind_label, "哔哩哔哩账号");
        assert!(!second.overlay);
        assert_eq!(second.count, 1);

        let dir = tempfile::tempdir().unwrap();
        let db = LiveLibrary::new(dir.path().join("acct.db").to_string_lossy().into()).unwrap();
        assert!(matches!(
            incoming(&db, take_next(&mut queue).unwrap().0, None),
            Err(LiveError::Malformed)
        ));

        let req = SiteRequest::new();
        assert_eq!(req.send_bili_account(&peer), Err(LiveError::NotFound));
        let account = LanBiliAccount {
            source_ip: "192.168.1.8".into(),
            cookie: Mutex::new(Some(b"SESSDATA=sample".to_vec())),
        };
        assert_eq!(account.source_ip(), "192.168.1.8");
        let cancelled = SiteRequest::new();
        cancelled.cancel();
        assert!(matches!(
            cancelled.verify_lan_bili_account(&account),
            Err(LiveError::Cancelled)
        ));
        assert!(account.cookie.lock().unwrap().is_some());
        let stopped = LanReceiver(Mutex::new(None));
        stopped.stop();
        assert!(matches!(stopped.peek_pending(), Err(LiveError::Cancelled)));
        assert_eq!(stopped.ignore_next(), Err(LiveError::Cancelled));
        assert!(matches!(
            stopped.receive_next(db.clone()),
            Err(LiveError::Cancelled)
        ));
        assert!(matches!(
            stopped.receive_next_v2(db.clone()),
            Err(LiveError::Cancelled)
        ));

        let mut v2_queue = VecDeque::from([
            packet(lan::Kind::DouyuAccount, "acf_uid=1; acf_auth=x", false),
            packet(lan::Kind::HuyaAccount, "yyuid=1; udb_passdata=x", false),
            packet(lan::Kind::DouyinAccount, "sessionid=x", false),
        ]);
        assert_eq!(pending_label(&v2_queue).unwrap().kind_label, "斗鱼账号");
        let _ = take_next(&mut v2_queue);
        assert_eq!(pending_label(&v2_queue).unwrap().kind_label, "虎牙账号");
        let _ = take_next(&mut v2_queue);
        assert_eq!(pending_label(&v2_queue).unwrap().kind_label, "抖音账号");
        assert!(matches!(
            incoming(&db, take_next(&mut v2_queue).unwrap().0, None),
            Err(LiveError::Malformed)
        ));

        assert_eq!(
            req.send_site_account(&peer, "unknown".into()),
            Err(LiveError::InvalidInput)
        );
        assert_eq!(
            req.send_site_account(&peer, "douyu".into()),
            Err(LiveError::NotFound)
        );
        let lan_acct = LanAccount {
            site: "douyu".into(),
            source_ip: "192.168.1.8".into(),
            cookie: Mutex::new(Some(b"acf_uid=1; acf_auth=x".to_vec())),
        };
        assert_eq!(lan_acct.site(), "douyu");
        assert_eq!(lan_acct.source_ip(), "192.168.1.8");
        assert!(matches!(
            cancelled.verify_lan_account(&lan_acct),
            Err(LiveError::Cancelled)
        ));
        assert!(lan_acct.cookie.lock().unwrap().is_some());
    }
}
