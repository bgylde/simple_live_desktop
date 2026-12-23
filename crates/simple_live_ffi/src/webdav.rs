//! WebDAV 只允许提交用户刚刚预览的快照，读取、恢复和上传均在宿主工作线程运行。
use super::{
    LiveError, SiteRequest, check,
    library::{Collection, ImportSummary, LiveLibrary, archived},
};
use simple_live_exchange::FollowTag;
use simple_live_store::{List, Store, SyncScope};
use simple_live_sync::{
    backup::Backup,
    engine::{
        self, SyncReport,
        webdav::{WebDavSyncMode, WebDavSyncOutcome},
    },
    webdav,
};
use std::sync::{Arc, Mutex};

const READ_ONLY: &str = "远端没有强 ETag，只能下载。";
const UNRECOGNIZED: &str = "远端含无法核对的记录，不能上传覆盖。";
const EMPTY: &str = "本机列表为空，不上传空数据。";
const TAGS_ONLY: &str =
    "本机仅有分组，不能整包覆盖远端的其他列表。请先合并需要保留的数据，或换新地址创建备份。";

fn error(value: webdav::Error) -> LiveError {
    use webdav::Error::*;
    match value {
        InvalidAddress | Credential => LiveError::InvalidInput,
        Unauthorized | Redirect => LiveError::Forbidden,
        Conflict | NoStrongEtag => LiveError::Expired,
        TooLarge | InvalidArchive | InvalidJson => LiveError::Malformed,
        Cancelled => LiveError::Cancelled,
        Timeout => LiveError::Timeout,
        Network | Server => LiveError::Network,
    }
}

fn snapshot(store: &Store) -> Result<Backup, LiveError> {
    let export = |list| {
        store
            .export_list(list)
            .map(Some)
            .map_err(|_| LiveError::Storage)
    };
    Ok(Backup {
        favorites: export(List::Favorites)?,
        tags: Some(store.export_tags().map_err(|_| LiveError::Storage)?),
        history: export(List::History)?,
        keywords: export(List::Keywords)?,
        sync_meta: None,
        has_other_files: false,
    })
}

/// 仅向用户选择的文档写出重新编码的白名单列表，绝不透传下载到的原始压缩包。
#[derive(uniffi::Object)]
pub struct ListBackup(Mutex<std::io::Cursor<Vec<u8>>>);

impl ListBackup {
    fn encode(data: Backup) -> Result<Arc<Self>, LiveError> {
        let bytes = data.encode().map_err(|_| LiveError::Malformed)?;
        Ok(Arc::new(Self(Mutex::new(std::io::Cursor::new(bytes)))))
    }
}

#[uniffi::export]
impl ListBackup {
    pub fn read_chunk(&self) -> Result<Vec<u8>, LiveError> {
        use std::io::Read;
        let mut reader = self.0.lock().map_err(|_| LiveError::Storage)?;
        let mut data = Vec::new();
        reader
            .by_ref()
            .take(64 * 1024)
            .read_to_end(&mut data)
            .map_err(|_| LiveError::Storage)?;
        Ok(data)
    }
}

#[uniffi::export]
impl LiveLibrary {
    pub fn list_backup(&self) -> Result<Arc<ListBackup>, LiveError> {
        let data = snapshot(&*self.db()?)?;
        ListBackup::encode(data)
    }

    pub fn import_zip_all(&self, data: Vec<u8>, overlay: bool) -> Result<SyncReportFfi, LiveError> {
        let mut db = self.db()?;
        let report = engine::local::import_zip_bundle(&mut db, &data, overlay)
            .map_err(|_| LiveError::Malformed)?;
        Ok(report.into())
    }

    pub fn local_change_seq(&self) -> Result<u64, LiveError> {
        self.db()?
            .local_change_seq()
            .map_err(|_| LiveError::Storage)
    }

    pub fn last_undo_summary(&self) -> Result<Option<String>, LiveError> {
        Ok(self
            .db()?
            .last_undo_info()
            .map_err(|_| LiveError::Storage)?
            .map(|u| {
                if u.summary.is_empty() {
                    u.source
                } else {
                    format!("{}：{}", u.source, u.summary)
                }
            }))
    }
}

#[derive(Clone, Copy, uniffi::Record)]
pub struct SyncScopeFfi {
    pub favorites: bool,
    pub history: bool,
    pub keywords: bool,
}

impl From<SyncScopeFfi> for SyncScope {
    fn from(s: SyncScopeFfi) -> Self {
        Self {
            favorites: s.favorites,
            history: s.history,
            keywords: s.keywords,
        }
    }
}

#[derive(Clone, uniffi::Record)]
pub struct SyncReportFfi {
    pub local_added: i32,
    pub local_updated: i32,
    pub local_removed: i32,
    pub remote_added: i32,
    pub remote_updated: i32,
    pub remote_removed: i32,
    pub local_changed: bool,
    pub remote_changed: bool,
    pub summary: String,
}

impl From<SyncReport> for SyncReportFfi {
    fn from(r: SyncReport) -> Self {
        Self {
            local_added: r.local_added as i32,
            local_updated: r.local_updated as i32,
            local_removed: r.local_removed as i32,
            remote_added: r.remote_added as i32,
            remote_updated: r.remote_updated as i32,
            remote_removed: r.remote_removed as i32,
            local_changed: r.local_changed,
            remote_changed: r.remote_changed,
            summary: r.summary_text(),
        }
    }
}

#[derive(Clone, Copy, uniffi::Enum)]
pub enum DavSyncModeFfi {
    Bidirectional,
    PushOverwrite,
    PullOverwrite,
}

#[derive(Clone, uniffi::Enum)]
pub enum DavSyncResultFfi {
    Synced { report: SyncReportFfi },
    NeedsLegacyExtraConfirm { note: String },
}

#[derive(Clone, uniffi::Record)]
pub struct DavAddressInfo {
    pub normalized_url: String,
    pub is_plain_http: bool,
    pub is_archive: bool,
}

#[uniffi::export]
impl SiteRequest {
    pub fn dav_validate_address(&self, input: String) -> Result<DavAddressInfo, LiveError> {
        let normalized = webdav::address(&input).map_err(error)?;
        Ok(DavAddressInfo {
            is_plain_http: webdav::is_plain_http(&normalized),
            is_archive: normalized.to_ascii_lowercase().ends_with(".zip"),
            normalized_url: normalized,
        })
    }

    pub fn dav_test_connection(
        &self,
        address: String,
        user: String,
        password: Vec<u8>,
    ) -> Result<DavAddressInfo, LiveError> {
        let normalized =
            webdav::test_connection(&address, &user, &password, &self.cancel).map_err(error)?;
        Ok(DavAddressInfo {
            is_plain_http: webdav::is_plain_http(&normalized),
            is_archive: normalized.to_ascii_lowercase().ends_with(".zip"),
            normalized_url: normalized,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn dav_sync(
        &self,
        library: &LiveLibrary,
        address: String,
        user: String,
        password: Vec<u8>,
        mode: DavSyncModeFfi,
        allow_replace_legacy_extras: bool,
        single_collection: Option<Collection>,
    ) -> Result<DavSyncResultFfi, LiveError> {
        let sync_mode = match mode {
            DavSyncModeFfi::Bidirectional => WebDavSyncMode::Bidirectional,
            DavSyncModeFfi::PushOverwrite => WebDavSyncMode::PushOverwrite,
            DavSyncModeFfi::PullOverwrite => WebDavSyncMode::PullOverwrite,
        };
        let list = single_collection.and_then(Collection::list);
        let outcome = engine::webdav::sync_webdav(
            library.store_arc(),
            &address,
            &user,
            &password,
            sync_mode,
            allow_replace_legacy_extras,
            list,
            &self.cancel,
        )
        .map_err(error)?;
        Ok(match outcome {
            WebDavSyncOutcome::Synced(report) => DavSyncResultFfi::Synced {
                report: report.into(),
            },
            WebDavSyncOutcome::NeedsLegacyExtraConfirm { note, .. } => {
                DavSyncResultFfi::NeedsLegacyExtraConfirm { note }
            }
        })
    }

    pub fn dav_download_zip(
        &self,
        address: String,
        user: String,
        password: Vec<u8>,
    ) -> Result<Arc<ListBackup>, LiveError> {
        let bytes = engine::webdav::download_remote_zip(&address, &user, &password, &self.cancel)
            .map_err(error)?;
        Ok(Arc::new(ListBackup(Mutex::new(std::io::Cursor::new(
            bytes,
        )))))
    }
}

struct Prepared {
    note: String,
    remote: Option<Backup>,
    upload: Option<(String, Vec<u8>)>,
}

struct ArchiveCounts {
    lists: [Option<usize>; 3],
    tags: Option<(usize, usize, usize)>,
}

impl ArchiveCounts {
    fn new(backup: &Backup) -> Self {
        Self {
            lists: backup.counts(),
            tags: backup.tags.as_deref().and_then(FollowTag::counts),
        }
    }

    fn describe(&self) -> String {
        let [f, h, k] = self
            .lists
            .map(|n| n.map_or_else(|| "—".into(), |n| n.to_string()));
        let tags = match self.tags {
            Some((total, empty, members)) => {
                format!("分组 {total}（空分组 {empty}）· 成员关系 {members}")
            }
            None => "分组 —".into(),
        };
        format!("关注 {f} · 历史 {h} · 屏蔽词 {k}\n　　　{tags}")
    }

    fn cleared_by(&self, local: &Self) -> Vec<&'static str> {
        let mut cleared = Vec::new();
        for ((name, before), after) in ["关注", "历史", "屏蔽词"]
            .into_iter()
            .zip(self.lists)
            .zip(local.lists)
        {
            if before.is_some_and(|n| n > 0) && after == Some(0) {
                cleared.push(name);
            }
        }
        if let (Some((before, _, members)), Some((after, _, remaining))) = (self.tags, local.tags) {
            if before > 0 && after == 0 {
                cleared.push("分组及成员关系");
            } else if members > 0 && remaining == 0 {
                cleared.push("分组成员关系");
            }
        }
        cleared
    }
}

impl Prepared {
    fn archive(db: &LiveLibrary, body: Option<Vec<u8>>, writable: bool) -> Result<Self, LiveError> {
        let remote = body
            .as_deref()
            .map(Backup::decode)
            .transpose()
            .map_err(|_| LiveError::Malformed)?;
        drop(body);
        let before = remote.as_ref().map(ArchiveCounts::new);
        let mut note = before.as_ref().map_or_else(
            || "远端文件不存在".into(),
            |r| format!("远端　{}", r.describe()),
        );
        let local = snapshot(&*db.db()?)?;
        let after = ArchiveCounts::new(&local);
        note.push_str(&format!("\n本机　{}", after.describe()));
        let lists_empty = after.lists == [Some(0); 3];
        let blocked = if !writable {
            Some(READ_ONLY)
        } else if remote.as_ref().is_some_and(|r| !r.recognized()) {
            Some(UNRECOGNIZED)
        } else if lists_empty && after.tags == Some((0, 0, 0)) {
            Some(EMPTY)
        } else if lists_empty
            && before
                .as_ref()
                .is_some_and(|r| r.lists.iter().flatten().any(|&n| n > 0))
        {
            // 分组独立于关注。只备份分组时不可顺带清空远端已有的其他三表。
            Some(TAGS_ONLY)
        } else {
            None
        };
        let upload = if let Some(reason) = blocked {
            note.push_str(&format!("\n{reason}"));
            None
        } else if let Ok(data) = local.encode() {
            let mut confirm = if let Some(remote_counts) = &before {
                note.push_str("\n整包替换包括空分组和成员关系。");
                let cleared = remote_counts.cleared_by(&after);
                if !cleared.is_empty() {
                    note.push_str(&format!("\n将清空远端的{}。", cleared.join("、")));
                }
                "替换整个远端 ZIP，包括分组（含空分组）及成员关系。空列表也会覆盖对应内容。"
                    .to_owned()
            } else {
                note.push_str("\n新备份包含空分组和成员关系。");
                "新建远端 ZIP 备份，包括分组（含空分组）及成员关系。".to_owned()
            };
            if remote.as_ref().is_some_and(|r| r.has_other_files) {
                confirm.push_str("旧备份的额外文件（可能含账号和设置）会丢失，请先另存原件。");
            }
            Some((confirm, data))
        } else {
            note.push_str("\n本机数据无法打包，只能下载。");
            None
        };
        Ok(Self {
            note,
            remote,
            upload,
        })
    }

    fn single(
        db: &LiveLibrary,
        list: List,
        body: Option<Vec<u8>>,
        writable: bool,
    ) -> Result<Self, LiveError> {
        let (data, removed) = {
            let store = db.db()?;
            if let Some(bytes) = &body {
                let preview = store
                    .preview_list(bytes, list)
                    .map_err(|_| LiveError::Malformed)?;
                store
                    .export_for_preview(&preview)
                    .map_err(|_| LiveError::Storage)?
            } else {
                (
                    store.export_list(list).map_err(|_| LiveError::Storage)?,
                    Some(0),
                )
            }
        };
        let count = webdav::list_len(&data, list).ok_or(LiveError::Storage)?;
        let remote_count = body
            .as_deref()
            .map_or(Some(0), |v| webdav::list_len(v, list));
        let title = match list {
            List::Favorites => "关注",
            List::History => "历史",
            List::Keywords => "屏蔽词",
        };
        let mut note = format!("{title}　本机 {count} 项");
        let upload = match (remote_count, removed) {
            (Some(n), Some(missing)) if writable && count > 0 => {
                let confirm = if body.is_none() {
                    "在远端新建 JSON 文件。".to_owned()
                } else {
                    format!("替换整个远端列表，将移除 {missing} 项远端记录（含重复项）。")
                };
                note.push_str(&format!(" · 远端 {n} 项"));
                Some((confirm, data))
            }
            _ => {
                let reason = if !writable {
                    READ_ONLY
                } else if count == 0 {
                    EMPTY
                } else {
                    UNRECOGNIZED
                };
                note.push_str(&format!(
                    " · 远端 {}\n{reason}",
                    remote_count.map_or_else(|| "—".into(), |n| n.to_string())
                ));
                None
            }
        };
        let remote = body.map(|mut bytes| {
            if bytes.starts_with(b"\xef\xbb\xbf") {
                bytes.drain(..3);
            }
            let mut backup = Backup::default();
            match list {
                List::Favorites => backup.favorites = Some(bytes),
                List::History => backup.history = Some(bytes),
                List::Keywords => backup.keywords = Some(bytes),
            }
            backup
        });
        Ok(Self {
            note,
            remote,
            upload,
        })
    }
}

struct Transfer {
    upload: Option<(webdav::SessionPreview, Vec<u8>)>,
    remote: Option<Backup>,
}

#[derive(uniffi::Object)]
pub struct DavPlan(Mutex<Option<Transfer>>);

impl DavPlan {
    fn take(&self) -> Result<Transfer, LiveError> {
        self.0
            .lock()
            .map_err(|_| LiveError::Storage)?
            .take()
            .ok_or(LiveError::Expired)
    }
}

#[derive(uniffi::Record)]
pub struct DavReview {
    pub note: String,
    pub confirmation: Option<String>,
    pub choices: Vec<Collection>,
    pub can_save: bool,
    pub plan: Arc<DavPlan>,
}

#[uniffi::export]
impl SiteRequest {
    /// JSON 需先选定一种列表，根地址或 ZIP 自动识别备份中的可选项。
    pub fn dav_preview(
        &self,
        library: &LiveLibrary,
        address: String,
        user: String,
        password: Vec<u8>,
        collection: Option<Collection>,
    ) -> Result<DavReview, LiveError> {
        let mut version =
            webdav::preview_once(&address, user, password, &self.cancel).map_err(error)?;
        check(&self.cancel)?;
        let writable = version.can_upload();
        let body = version.take_body();
        let prepared = if version.is_archive() {
            Prepared::archive(library, body, writable)?
        } else {
            let list = collection
                .and_then(Collection::list)
                .ok_or(LiveError::InvalidInput)?;
            Prepared::single(library, list, body, writable)?
        };
        let Prepared {
            note,
            upload,
            remote,
        } = prepared;
        let choices = [
            Collection::Favorites,
            Collection::History,
            Collection::Keywords,
            Collection::Tags,
        ]
        .into_iter()
        .filter(|&kind| remote.as_ref().is_some_and(|b| archived(b, kind).is_some()))
        .collect();
        let can_save = remote.as_ref().is_some_and(Backup::recognized);
        let (confirmation, upload) = match upload {
            Some((confirm, bytes)) => (Some(confirm), Some((version, bytes))),
            None => (None, None),
        };
        check(&self.cancel)?;
        Ok(DavReview {
            note,
            confirmation,
            choices,
            can_save,
            plan: Arc::new(DavPlan(Mutex::new(Some(Transfer { upload, remote })))),
        })
    }

    pub fn dav_upload(&self, plan: &DavPlan) -> Result<(), LiveError> {
        let (remote, bytes) = plan.take()?.upload.ok_or(LiveError::Forbidden)?;
        remote.upload(bytes, &self.cancel).map_err(error)
    }
}

#[uniffi::export]
impl DavPlan {
    pub fn restore(
        &self,
        library: &LiveLibrary,
        collection: Collection,
    ) -> Result<ImportSummary, LiveError> {
        let remote = self.take()?.remote.ok_or(LiveError::NotFound)?;
        let bytes = archived(&remote, collection).ok_or(LiveError::InvalidInput)?;
        library.preview_bytes(collection, bytes)
    }

    pub fn download(&self) -> Result<Arc<ListBackup>, LiveError> {
        let mut remote = self.take()?.remote.ok_or(LiveError::NotFound)?;
        // 先核对未经转换的所有表。即使宿主绕过 can_save，也不能用占位符修补损坏的备份。
        if !remote.recognized() {
            return Err(LiveError::Malformed);
        }
        for (slot, list) in [
            (&mut remote.favorites, List::Favorites),
            (&mut remote.history, List::History),
        ] {
            if let Some(bytes) = slot {
                *bytes = webdav::export_rooms(bytes, list).ok_or(LiveError::Malformed)?;
            }
        }
        ListBackup::encode(remote)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(backup: Option<Backup>) -> DavPlan {
        DavPlan(Mutex::new(Some(Transfer {
            upload: None,
            remote: backup,
        })))
    }

    fn decode(file: &ListBackup) -> Backup {
        let mut data = Vec::new();
        loop {
            let chunk = file.read_chunk().unwrap();
            if chunk.is_empty() {
                break;
            }
            assert!(chunk.len() <= 64 * 1024);
            data.extend(chunk);
        }
        Backup::decode(&data).unwrap()
    }

    /// 旧 Flutter 的 FollowUser.fromJson 和 History.fromJson 直接读取这些必需的字符串。
    fn assert_flutter_row(bytes: &[u8], date: &str, name: &str, face: &str) {
        let array = std::str::from_utf8(bytes).unwrap();
        let row = simple_live_exchange::decode_room_row(&array[1..array.len() - 1]).unwrap();
        for key in ["id", "siteId", "roomId", "userName", "face", date] {
            assert!(row[key].is_string(), "{key}");
        }
        assert_eq!(row["userName"], name);
        assert_eq!(row["face"], face);
    }

    #[test]
    fn store_zip_keeps_flutter_strings_and_roundtrips_without_clearing_other_avatars() {
        let dir = tempfile::tempdir().unwrap();
        let source =
            LiveLibrary::new(dir.path().join("source.db").to_string_lossy().into()).unwrap();
        let mut room = crate::contract_sample().room;
        room.anchor = "updated".into();
        room.avatar = "https://proxy.invalid/resize/https://example@images.invalid/a".into();
        source.follow(room.clone(), true).unwrap();
        source.watched(room.clone()).unwrap();
        let zip = decode(&source.list_backup().unwrap());
        assert_flutter_row(zip.favorites.as_ref().unwrap(), "addTime", "updated", " ");
        assert_flutter_row(zip.history.as_ref().unwrap(), "updateTime", "updated", " ");

        let target =
            LiveLibrary::new(dir.path().join("target.db").to_string_lossy().into()).unwrap();
        room.anchor = "before".into();
        room.avatar = "https://images.invalid/keep.jpg".into();
        target.follow(room.clone(), true).unwrap();
        let older = br#"[{"siteId":"huya","roomId":"123","userName":"before","face":"https://images.invalid/keep.jpg","updateTime":"2000-01-01T00:00:00Z"}]"#;
        let initial = target.preview(Collection::History, older.to_vec()).unwrap();
        target.merge(initial.plan).unwrap();
        for (history, kind, data) in [
            (false, Collection::Favorites, zip.favorites.unwrap()),
            (true, Collection::History, zip.history.unwrap()),
        ] {
            let incoming = target.preview(kind, data).unwrap();
            assert_eq!(incoming.merge_updates, 1);
            assert_eq!(target.merge(incoming.plan), Ok(1));
            let saved = &target.rooms(history, 1).unwrap().rooms[0];
            assert_eq!(saved.anchor, "updated");
            assert_eq!(saved.avatar, room.avatar);
        }
    }

    #[test]
    fn zip_upload_is_the_reviewed_snapshot_and_restoring_one_list_is_undoable() {
        let dir = tempfile::tempdir().unwrap();
        let db = LiveLibrary::new(dir.path().join("fixture.db").to_string_lossy().into()).unwrap();
        assert!(Prepared::archive(&db, None, true).unwrap().upload.is_none());
        db.save_keywords(br#"["ours"]"#.to_vec()).unwrap();
        let remote = Backup {
            keywords: Some(br#"["theirs"]"#.to_vec()),
            ..Default::default()
        };
        let bytes = remote.encode().unwrap();
        let weak = Prepared::archive(&db, Some(bytes.clone()), false).unwrap();
        assert!(weak.upload.is_none());
        let confirmed = Prepared::archive(&db, Some(bytes), true).unwrap();
        assert!(!confirmed.note.contains("ours"));
        db.save_keywords(br#"["later"]"#.to_vec()).unwrap();
        let upload = Backup::decode(&confirmed.upload.unwrap().1).unwrap();
        assert_eq!(upload.keywords.unwrap(), br#"["ours"]"#);
        let incoming = plan(confirmed.remote);
        let preview = incoming.restore(&db, Collection::Keywords).unwrap();
        assert_eq!(db.keywords().unwrap(), ["later"]);
        assert!(matches!(incoming.download(), Err(LiveError::Expired)));
        db.merge(preview.plan).unwrap();
        assert_eq!(db.keywords().unwrap(), ["later", "theirs"]);
        assert_eq!(db.undo(), Ok(1));
        assert_eq!(db.keywords().unwrap(), ["later"]);
        assert!(!decode(&db.list_backup().unwrap()).has_other_files);
    }

    const EMPTY_GROUP: &[u8] = br#"[{"id":"a","tag":"local-private","userId":[]}]"#;
    const REMOTE_GROUPS: &[u8] = br#"[
        {"id":"b","tag":"remote-private","userId":["huya_42"]},
        {"id":"c","tag":"remote-private","userId":["huya_42","douyu_35"]},
        {"id":"d","tag":"empty-private","userId":[]}
    ]"#;

    fn remote_groups() -> Vec<u8> {
        Backup {
            tags: Some(REMOTE_GROUPS.to_vec()),
            favorites: Some(b"[]".to_vec()),
            ..Default::default()
        }
        .encode()
        .unwrap()
    }

    #[test]
    fn zip_counts_empty_groups_and_members_without_revealing_names_or_ids() {
        let dir = tempfile::tempdir().unwrap();
        let db = LiveLibrary::new(dir.path().join("fixture.db").to_string_lossy().into()).unwrap();
        let empty = Prepared::archive(&db, Some(remote_groups()), true).unwrap();
        assert!(empty.upload.is_none() && empty.note.contains(EMPTY));
        assert!(empty.note.contains("分组 2（空分组 1）· 成员关系 2"));

        db.merge(
            db.preview(Collection::Tags, EMPTY_GROUP.to_vec())
                .unwrap()
                .plan,
        )
        .unwrap();
        let created = Prepared::archive(&db, None, true).unwrap();
        assert!(created.note.contains("分组 1（空分组 1）· 成员关系 0"));
        assert!(!created.note.contains(EMPTY));
        let (create, bytes) = created.upload.unwrap();
        assert!(
            create.contains("新建") && create.contains("空分组") && create.contains("成员关系")
        );
        assert!(!create.contains("替换") && !create.contains("清空"));
        let archived = Backup::decode(&bytes).unwrap();
        assert_eq!(archived.counts(), [Some(0); 3]);
        assert_eq!(
            archived.tags.unwrap(),
            db.export_list(Collection::Tags).unwrap()
        );

        let weak = Prepared::archive(&db, Some(remote_groups()), false).unwrap();
        assert!(weak.upload.is_none() && weak.note.contains(READ_ONLY));
        let replaced = Prepared::archive(&db, Some(remote_groups()), true).unwrap();
        assert!(replaced.note.contains("整包替换"));
        assert!(replaced.note.contains("将清空远端的分组成员关系"));
        let (confirm, payload) = replaced.upload.unwrap();
        assert!(
            confirm.contains("替换") && confirm.contains("空分组") && confirm.contains("成员关系")
        );
        for private in ["private", "huya_42", "douyu_35"] {
            for text in [&created.note, &create, &replaced.note, &confirm] {
                assert!(!text.contains(private));
            }
        }
        // 确认与实际提交同一份快照。预览后添加的分组和成员不能悄悄进入请求。
        db.merge(
            db.preview(Collection::Tags, REMOTE_GROUPS.to_vec())
                .unwrap()
                .plan,
        )
        .unwrap();
        assert_eq!(
            Backup::decode(&payload).unwrap().tags,
            Backup::decode(&bytes).unwrap().tags
        );
        let next = Prepared::archive(&db, None, true).unwrap();
        assert!(next.note.contains("分组 3（空分组 2）· 成员关系 2"));
        let uploaded = Backup::decode(&next.upload.unwrap().1).unwrap();
        assert_eq!(
            uploaded.tags.unwrap(),
            db.export_list(Collection::Tags).unwrap()
        );
    }

    #[test]
    fn zip_groups_alone_cannot_erase_another_remote_list() {
        let dir = tempfile::tempdir().unwrap();
        let db = LiveLibrary::new(dir.path().join("fixture.db").to_string_lossy().into()).unwrap();
        db.merge(
            db.preview(Collection::Tags, REMOTE_GROUPS.to_vec())
                .unwrap()
                .plan,
        )
        .unwrap();
        for remote in [
            Backup {
                favorites: Some(br#"[{"siteId":"huya","id":"huya_42","roomId":"42","addTime":"2025-01-01T00:00:00Z"}]"#.to_vec()),
                ..Default::default()
            },
            Backup {
                history: Some(br#"[{"siteId":"huya","id":"huya_42","roomId":"42","updateTime":"2025-01-01T00:00:00Z"}]"#.to_vec()),
                ..Default::default()
            },
            Backup {
                keywords: Some(br#"["remote-private"]"#.to_vec()),
                ..Default::default()
            },
        ] {
            let preview = Prepared::archive(&db, Some(remote.encode().unwrap()), true).unwrap();
            assert!(preview.upload.is_none() && preview.note.contains(TAGS_ONLY));
            assert!(!preview.note.contains(EMPTY));
            assert_eq!(preview.remote.unwrap().counts(), remote.counts());
        }
    }

    #[test]
    fn zip_full_replacement_identifies_cleared_groups_and_other_lists() {
        let dir = tempfile::tempdir().unwrap();
        let db = LiveLibrary::new(dir.path().join("fixture.db").to_string_lossy().into()).unwrap();
        db.follow(crate::contract_sample().room, true).unwrap();
        let remote = Backup {
            tags: Some(REMOTE_GROUPS.to_vec()),
            keywords: Some(br#"["remote-private"]"#.to_vec()),
            ..Default::default()
        };
        let preview = Prepared::archive(&db, Some(remote.encode().unwrap()), true).unwrap();
        assert!(
            preview
                .note
                .contains("将清空远端的屏蔽词、分组及成员关系。")
        );
        let (confirm, bytes) = preview.upload.unwrap();
        assert!(confirm.contains("空列表也会覆盖") && confirm.contains("成员关系"));
        let uploaded = Backup::decode(&bytes).unwrap();
        assert_eq!(uploaded.counts(), [Some(1), Some(0), Some(0)]);
        assert_eq!(uploaded.tags.unwrap(), b"[]");
    }

    #[test]
    fn single_json_requires_matching_rows_nonempty_local_and_a_strong_version() {
        let dir = tempfile::tempdir().unwrap();
        let db = LiveLibrary::new(dir.path().join("fixture.db").to_string_lossy().into()).unwrap();
        let words = || Some(b"\xef\xbb\xbf[\"remote\"]".to_vec());
        assert!(
            Prepared::single(&db, List::Keywords, words(), true)
                .unwrap()
                .upload
                .is_none()
        );
        db.save_keywords(br#"["local"]"#.to_vec()).unwrap();
        assert!(
            Prepared::single(&db, List::Keywords, words(), false)
                .unwrap()
                .upload
                .is_none()
        );
        let ok = Prepared::single(&db, List::Keywords, words(), true).unwrap();
        assert_eq!(ok.upload.unwrap().1, br#"["local"]"#);
        let download = plan(ok.remote).download().unwrap();
        let backup = decode(&download);
        assert_eq!(backup.keywords.unwrap(), br#"["remote"]"#);
        assert!(backup.favorites.is_none() && backup.history.is_none() && backup.tags.is_none());
        db.follow(crate::contract_sample().room, true).unwrap();
        let invalid = Prepared::single(&db, List::Favorites, Some(b"[{}]".to_vec()), true).unwrap();
        assert!(invalid.upload.is_none());
        assert!(matches!(
            plan(invalid.remote).download(),
            Err(LiveError::Malformed)
        ));
    }

    #[test]
    fn downloaded_archives_and_single_lists_scrub_avatar_urls_without_importing() {
        let dir = tempfile::tempdir().unwrap();
        let db = LiveLibrary::new(dir.path().join("fixture.db").to_string_lossy().into()).unwrap();
        let favorites = br#"[{"siteId":"huya","roomId":"42","id":"huya_42","userName":"sample","addTime":"2024-02-29 10:00:00.2","fa\u0063e":"https://images.invalid/a@128w?size=1#v"}]"#;
        let history = br#"[{"siteId":"douyu","roomId":"7","id":"douyu_7","updateTime":"2024-02-29T13:00:00.000Z","face":"//user@example.invalid/image"}]"#;
        let archive = Backup {
            favorites: Some(favorites.to_vec()),
            history: Some(history.to_vec()),
            tags: Some(REMOTE_GROUPS.to_vec()),
            keywords: Some(br#"["sample"]"#.to_vec()),
            ..Default::default()
        };
        let preview = Prepared::archive(&db, Some(archive.encode().unwrap()), false).unwrap();
        let saved = decode(&plan(preview.remote).download().unwrap());
        let row = |bytes: &[u8]| {
            let array = std::str::from_utf8(bytes).unwrap();
            simple_live_exchange::decode_room_row(&array[1..array.len() - 1]).unwrap()
        };
        let mut expected = row(favorites);
        expected["face"] = "https://images.invalid/a@128w".into();
        assert_eq!(row(saved.favorites.as_ref().unwrap()), expected);
        let mut expected_history = row(history);
        expected_history["face"] = " ".into();
        expected_history["userName"] = " ".into();
        assert_eq!(row(saved.history.as_ref().unwrap()), expected_history);
        assert_flutter_row(saved.history.as_ref().unwrap(), "updateTime", " ", " ");
        assert_eq!(saved.tags, archive.tags);
        assert_eq!(saved.keywords, archive.keywords);
        let single =
            Prepared::single(&db, List::Favorites, Some(favorites.to_vec()), false).unwrap();
        let saved = decode(&plan(single.remote).download().unwrap());
        assert_eq!(row(saved.favorites.as_ref().unwrap()), expected);
        assert!(saved.tags.is_none() && saved.history.is_none() && saved.keywords.is_none());
        assert_eq!(decode(&db.list_backup().unwrap()).counts(), [Some(0); 3]);
    }

    #[test]
    fn webdav_download_fills_required_strings_only_on_the_saved_copy() {
        let dir = tempfile::tempdir().unwrap();
        let db = LiveLibrary::new(dir.path().join("fixture.db").to_string_lossy().into()).unwrap();
        let mut local = crate::contract_sample().room;
        local.anchor = "preserved".into();
        local.avatar = "https://images.invalid/a.png".into();
        db.follow(local, true).unwrap();
        let raw = br#"[{"siteId":"huya","id":"huya_123","roomId":"123","addTime":"2001-01-01T00:00:00Z","userName":null}]"#;
        let preview = Prepared::single(&db, List::Favorites, Some(raw.to_vec()), false).unwrap();
        assert_eq!(
            preview.remote.as_ref().unwrap().favorites.as_deref(),
            Some(raw.as_slice())
        );
        let saved = decode(&plan(preview.remote).download().unwrap());
        assert_flutter_row(saved.favorites.as_ref().unwrap(), "addTime", " ", " ");
        let draft = plan(Some(saved))
            .restore(&db, Collection::Favorites)
            .unwrap();
        assert_eq!(draft.merge_updates, 0);
        assert_eq!(db.merge(draft.plan), Ok(0));
        let rooms = db.rooms(false, 1).unwrap();
        assert_eq!(rooms.rooms[0].anchor, "preserved");
        assert_eq!(rooms.rooms[0].avatar, "https://images.invalid/a.png");
    }

    #[test]
    fn credential_and_cancellation_errors_are_static_and_do_not_connect() {
        let dir = tempfile::tempdir().unwrap();
        let db = LiveLibrary::new(dir.path().join("fixture.db").to_string_lossy().into()).unwrap();
        let request = SiteRequest::new();
        let preview = || {
            request.dav_preview(
                &db,
                "http://invalid.example/".into(),
                String::new(),
                vec![],
                None,
            )
        };
        assert!(matches!(preview(), Err(LiveError::InvalidInput)));
        request.cancel();
        assert!(matches!(preview(), Err(LiveError::Cancelled)));
        assert_eq!(error(webdav::Error::Conflict), LiveError::Expired);
        let readonly = plan(None);
        assert_eq!(
            SiteRequest::new().dav_upload(&readonly),
            Err(LiveError::Forbidden)
        );
        assert_eq!(
            SiteRequest::new().dav_upload(&readonly),
            Err(LiveError::Expired)
        );
    }

    #[test]
    fn v2_validate_zip_apply_all_and_receiver_v2_work() {
        let req = SiteRequest::new();
        let https = req
            .dav_validate_address("https://dav.example/root/".into())
            .unwrap();
        assert_eq!(
            https.normalized_url,
            "https://dav.example/root/simple_live_app/backup.zip"
        );
        assert!(!https.is_plain_http && https.is_archive);
        let lan = req
            .dav_validate_address("http://192.168.1.5:5244/dav".into())
            .unwrap();
        assert!(lan.is_plain_http && lan.is_archive);
        assert_eq!(
            req.dav_validate_address("http://dav.example/".into()).err(),
            Some(LiveError::InvalidInput)
        );

        let dir = tempfile::tempdir().unwrap();
        let src = LiveLibrary::new(dir.path().join("src.db").to_string_lossy().into()).unwrap();
        let room = crate::contract_sample().room;
        src.follow(room.clone(), true).unwrap();
        src.watched(room).unwrap();
        src.save_keywords(r#"["词A"]"#.as_bytes().to_vec()).unwrap();
        let backup = src.list_backup().unwrap();
        let mut zip_bytes = Vec::new();
        loop {
            let chunk = backup.read_chunk().unwrap();
            if chunk.is_empty() {
                break;
            }
            zip_bytes.extend_from_slice(&chunk);
        }

        let dst = LiveLibrary::new(dir.path().join("dst.db").to_string_lossy().into()).unwrap();
        let imp = crate::library::ZipImport::new();
        imp.append(zip_bytes).unwrap();
        imp.finish().unwrap();
        let report = imp.apply_all(&dst, false).unwrap();
        assert!(report.local_changed);
        assert_eq!(dst.rooms(false, 1).unwrap().rooms.len(), 1);
        assert_eq!(dst.watch_history(1).unwrap().records.len(), 1);
        assert_eq!(dst.keywords().unwrap(), ["词A"]);
        assert!(dst.last_undo_summary().unwrap().is_some());
        dst.undo().unwrap();
        assert!(dst.rooms(false, 1).unwrap().rooms.is_empty());
        assert!(dst.keywords().unwrap().is_empty());

        let receiver = crate::library::start_lan_receiver_v2(
            dst,
            "Test".into(),
            "windows".into(),
            "1.1.0".into(),
            false,
        )
        .unwrap();
        assert!(receiver.poll_synced_events().unwrap().is_empty());
        assert!(receiver.peek_approval().unwrap().is_none());
        receiver.set_ask_before_write(true).unwrap();
        receiver.stop();
    }
}
