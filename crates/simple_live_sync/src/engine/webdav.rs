//! WebDAV 统一双向同步编排：支持 ZIP 整包（含 SimpleLive_sync_meta.json）、单列表 JSON、
//! 冲突（412）自动重试一次、旧版额外文件首次提示、绝不在网络 I/O 期间持有数据库锁。
use super::{SyncReport, merge_bundles, overlay_bundle};
use crate::{backup::Backup, webdav};
use simple_live_exchange::List;
use simple_live_store::{Store, SyncScope, now_ms};
use std::sync::{Mutex, atomic::AtomicBool};

#[derive(Clone, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct WebDavConfig {
    pub url: String,
    pub username: String,
    pub auto_on_start: bool,
    pub auto_on_change: bool,
    pub last_sync_at_ms: i64,
    pub last_sync_summary: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WebDavSyncMode {
    Bidirectional,
    PushOverwrite,
    PullOverwrite,
}

pub enum WebDavSyncOutcome {
    Synced(SyncReport),
    NeedsLegacyExtraConfirm { note: String, remote_zip: Vec<u8> },
}

#[allow(clippy::too_many_arguments)]
pub fn sync_webdav(
    store: &Mutex<Store>,
    config_url: &str,
    user: &str,
    password: &[u8],
    mode: WebDavSyncMode,
    allow_replace_legacy_extras: bool,
    single_list: Option<List>,
    cancel: &AtomicBool,
) -> Result<WebDavSyncOutcome, webdav::Error> {
    let max_attempts = if mode == WebDavSyncMode::Bidirectional {
        2
    } else {
        1
    };
    let mut last_err = webdav::Error::Conflict;
    for attempt in 0..max_attempts {
        let remote = webdav::fetch_with_credentials(config_url, user, password, cancel)?;
        let now = now_ms();
        let outcome = if remote.is_archive {
            sync_archive(
                store,
                remote,
                user,
                password,
                mode,
                allow_replace_legacy_extras,
                now,
                cancel,
            )
        } else {
            let list = single_list.ok_or(webdav::Error::InvalidAddress)?;
            sync_single_list(store, remote, list, user, password, mode, now, cancel)
        };
        match outcome {
            Err(webdav::Error::Conflict)
                if mode == WebDavSyncMode::Bidirectional && attempt + 1 < max_attempts =>
            {
                last_err = webdav::Error::Conflict;
                continue;
            }
            other => return other,
        }
    }
    Err(last_err)
}

#[allow(clippy::too_many_arguments)]
fn sync_archive(
    store: &Mutex<Store>,
    remote: webdav::RemoteFile,
    user: &str,
    password: &[u8],
    mode: WebDavSyncMode,
    allow_replace_legacy_extras: bool,
    now: i64,
    cancel: &AtomicBool,
) -> Result<WebDavSyncOutcome, webdav::Error> {
    let remote_backup = match remote.body.as_deref() {
        Some(bytes) => Some(Backup::decode(bytes).map_err(|_| webdav::Error::InvalidArchive)?),
        None => None,
    };
    if let Some(ref b) = remote_backup
        && b.has_other_files
        && !allow_replace_legacy_extras
        && mode != WebDavSyncMode::PullOverwrite
    {
        return Ok(WebDavSyncOutcome::NeedsLegacyExtraConfirm {
            note: "远端旧备份包含本客户端不识别的额外文件（可能含旧版设置或账号）。继续写回将仅保留关注、分组、历史与屏蔽词，建议先另存原件。".into(),
            remote_zip: remote.body.unwrap_or_default(),
        });
    }

    let local = {
        let guard = store.lock().map_err(|_| webdav::Error::Server)?;
        guard
            .export_sync_bundle()
            .map_err(|_| webdav::Error::Server)?
    };

    let (merged, report) = match mode {
        WebDavSyncMode::PushOverwrite => {
            let mut r = SyncReport {
                remote_changed: true,
                ..Default::default()
            };
            if let Some(ref b) = remote_backup {
                let remote_bundle = b
                    .to_bundle(now)
                    .map_err(|_| webdav::Error::InvalidArchive)?;
                let diff = overlay_bundle(&remote_bundle, &local, SyncScope::ALL, now);
                r.remote_added = diff.report.local_added;
                r.remote_updated = diff.report.local_updated;
                r.remote_removed = diff.report.local_removed;
                r.remote_fav_added = diff.report.local_fav_added;
                r.remote_fav_removed = diff.report.local_fav_removed;
                r.remote_hist_added = diff.report.local_hist_added;
                r.remote_kw_added = diff.report.local_kw_added;
                r.remote_kw_removed = diff.report.local_kw_removed;
            } else {
                r.remote_fav_added = local.favorites.len();
                r.remote_hist_added = local.history.len();
                r.remote_kw_added = local.keywords.len();
                r.remote_added = local.favorites.len() + local.history.len() + local.keywords.len();
            }
            (local, r)
        }
        WebDavSyncMode::PullOverwrite => {
            let b = remote_backup.ok_or(webdav::Error::InvalidArchive)?;
            let remote_bundle = b
                .to_bundle(now)
                .map_err(|_| webdav::Error::InvalidArchive)?;
            let out = overlay_bundle(&local, &remote_bundle, SyncScope::ALL, now);
            (out.merged, out.report)
        }
        WebDavSyncMode::Bidirectional => match remote_backup {
            Some(ref b) => {
                let remote_bundle = b
                    .to_bundle(now)
                    .map_err(|_| webdav::Error::InvalidArchive)?;
                let out = merge_bundles(&local, &remote_bundle, SyncScope::ALL, now);
                (out.merged, out.report)
            }
            None => {
                let total = local.favorites.len()
                    + local.history.len()
                    + local.keywords.len()
                    + local.tags.len();
                let r = SyncReport {
                    remote_changed: total > 0,
                    remote_fav_added: local.favorites.len(),
                    remote_hist_added: local.history.len(),
                    remote_kw_added: local.keywords.len(),
                    remote_added: total,
                    ..Default::default()
                };
                (local, r)
            }
        },
    };

    let summary = report.summary_text();
    let should_apply_local = mode != WebDavSyncMode::PushOverwrite && report.local_changed;
    let should_upload_remote = mode != WebDavSyncMode::PullOverwrite && report.remote_changed;

    if should_upload_remote {
        let payload = Backup::from_bundle(&merged)
            .and_then(|b| b.encode())
            .map_err(|_| webdav::Error::InvalidArchive)?;
        webdav::put_with_credentials(
            &remote.url,
            true,
            &remote.condition,
            user,
            password,
            payload,
            cancel,
        )?;
    }

    if should_apply_local {
        let source = match mode {
            WebDavSyncMode::PullOverwrite => "WebDAV 覆盖",
            _ => "WebDAV 同步",
        };
        let mut guard = store.lock().map_err(|_| webdav::Error::Server)?;
        guard
            .apply_sync_bundle(&merged, SyncScope::ALL, source, &summary)
            .map_err(|_| webdav::Error::Server)?;
    } else if let Ok(guard) = store.lock() {
        let _ = guard.record_sync_status("WebDAV 同步", &summary);
    }

    Ok(WebDavSyncOutcome::Synced(report))
}

#[allow(clippy::too_many_arguments)]
fn sync_single_list(
    store: &Mutex<Store>,
    remote: webdav::RemoteFile,
    list: List,
    user: &str,
    password: &[u8],
    mode: WebDavSyncMode,
    now: i64,
    cancel: &AtomicBool,
) -> Result<WebDavSyncOutcome, webdav::Error> {
    let remote_missing = remote.body.is_none();
    let mut remote_backup = Backup::default();
    if let Some(bytes) = remote.body {
        let cleaned = bytes
            .strip_prefix(b"\xef\xbb\xbf")
            .unwrap_or(&bytes)
            .to_vec();
        match list {
            List::Favorites => remote_backup.favorites = Some(cleaned),
            List::History => remote_backup.history = Some(cleaned),
            List::Keywords => remote_backup.keywords = Some(cleaned),
        }
    }
    let scope = SyncScope {
        favorites: list == List::Favorites,
        history: list == List::History,
        keywords: list == List::Keywords,
    };
    let local = {
        let guard = store.lock().map_err(|_| webdav::Error::Server)?;
        guard
            .export_sync_bundle()
            .map_err(|_| webdav::Error::Server)?
    };
    let (merged, report) = match mode {
        WebDavSyncMode::PushOverwrite => (
            local,
            SyncReport {
                remote_changed: true,
                ..Default::default()
            },
        ),
        WebDavSyncMode::PullOverwrite => {
            let rb = remote_backup
                .to_bundle(now)
                .map_err(|_| webdav::Error::InvalidJson)?;
            let out = overlay_bundle(&local, &rb, scope, now);
            (out.merged, out.report)
        }
        WebDavSyncMode::Bidirectional => {
            if remote_missing {
                (
                    local,
                    SyncReport {
                        remote_changed: true,
                        ..Default::default()
                    },
                )
            } else {
                let rb = remote_backup
                    .to_bundle(now)
                    .map_err(|_| webdav::Error::InvalidJson)?;
                let out = merge_bundles(&local, &rb, scope, now);
                (out.merged, out.report)
            }
        }
    };
    let summary = report.summary_text();
    if mode != WebDavSyncMode::PullOverwrite && (report.remote_changed || remote_missing) {
        let out_backup = Backup::from_bundle(&merged).map_err(|_| webdav::Error::InvalidJson)?;
        let bytes = out_backup
            .list(list)
            .ok_or(webdav::Error::InvalidJson)?
            .to_vec();
        webdav::put_with_credentials(
            &remote.url,
            false,
            &remote.condition,
            user,
            password,
            bytes,
            cancel,
        )?;
    }
    if mode != WebDavSyncMode::PushOverwrite && report.local_changed {
        let mut guard = store.lock().map_err(|_| webdav::Error::Server)?;
        guard
            .apply_sync_bundle(&merged, scope, "WebDAV 同步", &summary)
            .map_err(|_| webdav::Error::Server)?;
    }
    Ok(WebDavSyncOutcome::Synced(report))
}

/// 下载远端 backup.zip 并按白名单重编码（不含账号或设置）。
pub fn download_remote_zip(
    config_url: &str,
    user: &str,
    password: &[u8],
    cancel: &AtomicBool,
) -> Result<Vec<u8>, webdav::Error> {
    let remote = webdav::fetch_with_credentials(config_url, user, password, cancel)?;
    let bytes = remote.body.ok_or(webdav::Error::InvalidArchive)?;
    if !remote.is_archive {
        return Err(webdav::Error::InvalidArchive);
    }
    let mut backup = Backup::decode(&bytes).map_err(|_| webdav::Error::InvalidArchive)?;
    if !backup.recognized() {
        return Err(webdav::Error::InvalidArchive);
    }
    for (slot, list) in [
        (&mut backup.favorites, List::Favorites),
        (&mut backup.history, List::History),
    ] {
        if let Some(data) = slot {
            *data = webdav::export_rooms(data, list).ok_or(webdav::Error::InvalidArchive)?;
        }
    }
    backup.encode().map_err(|_| webdav::Error::InvalidArchive)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::TcpListener,
        thread,
    };

    fn local_server(
        replies: Vec<(u16, String, Vec<u8>)>,
    ) -> (String, thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = thread::spawn(move || {
            let mut requests = Vec::new();
            for (code, headers, body) in replies {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut head = String::new();
                let mut content_len = 0usize;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                        break;
                    }
                    if let Some(val) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        content_len = val.trim().parse().unwrap_or(0);
                    }
                    head.push_str(&line);
                }
                let mut req_body = vec![0u8; content_len];
                if content_len > 0 {
                    reader.read_exact(&mut req_body).unwrap();
                }
                requests.push(head);
                let resp = format!(
                    "HTTP/1.1 {code} Test\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n",
                    body.len()
                );
                stream.write_all(resp.as_bytes()).unwrap();
                stream.write_all(&body).unwrap();
                stream.flush().unwrap();
            }
            requests
        });
        (format!("http://{addr}/simple_live_app/backup.zip"), handle)
    }

    #[test]
    fn empty_local_and_missing_remote_skips_upload() {
        let dir = tempfile::tempdir().unwrap();
        let store = Mutex::new(Store::open(dir.path().join("empty.db")).unwrap());
        let (url, worker) = local_server(vec![(404, String::new(), Vec::new())]);
        let outcome = sync_webdav(
            &store,
            &url,
            "",
            b"",
            WebDavSyncMode::Bidirectional,
            false,
            None,
            &AtomicBool::new(false),
        )
        .unwrap();
        let sent = worker.join().unwrap();
        assert_eq!(sent.len(), 1);
        match outcome {
            WebDavSyncOutcome::Synced(report) => {
                assert!(!report.local_changed && !report.remote_changed);
            }
            _ => panic!("expected Synced"),
        }
    }

    #[test]
    fn bidirectional_retries_once_on_412_and_detects_legacy_extra_files() {
        let dir = tempfile::tempdir().unwrap();
        let local_db = Mutex::new(Store::open(dir.path().join("local.db")).unwrap());
        local_db
            .lock()
            .unwrap()
            .set_favorite(
                &simple_live_store::Room {
                    site: "huya".into(),
                    id: "1".into(),
                    anchor: "甲".into(),
                    ..Default::default()
                },
                true,
            )
            .unwrap();
        let remote_db = Store::open(dir.path().join("remote.db")).unwrap();
        remote_db
            .set_favorite(
                &simple_live_store::Room {
                    site: "douyu".into(),
                    id: "2".into(),
                    anchor: "乙".into(),
                    ..Default::default()
                },
                true,
            )
            .unwrap();
        let remote_zip = Backup::from_bundle(&remote_db.export_sync_bundle().unwrap())
            .unwrap()
            .encode()
            .unwrap();

        let (url, worker) = local_server(vec![
            (200, "ETag: \"v1\"\r\n".into(), remote_zip.clone()),
            (412, String::new(), Vec::new()),
            (200, "ETag: \"v2\"\r\n".into(), remote_zip),
            (200, String::new(), Vec::new()),
        ]);
        let outcome = sync_webdav(
            &local_db,
            &url,
            "",
            b"",
            WebDavSyncMode::Bidirectional,
            false,
            None,
            &AtomicBool::new(false),
        )
        .unwrap();
        let sent = worker.join().unwrap();
        assert_eq!(sent.len(), 4);
        match outcome {
            WebDavSyncOutcome::Synced(report) => {
                assert!(report.local_changed && report.remote_changed);
            }
            _ => panic!("expected Synced"),
        }
        assert_eq!(local_db.lock().unwrap().favorites(0, 10).unwrap().len(), 2);

        // 含额外文件的旧版 ZIP 首次返回 NeedsLegacyExtraConfirm。
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let opts = zip::write::SimpleFileOptions::default();
        zip.start_file("SimpleLive_follows.json", opts).unwrap();
        zip.write_all(br#"{"data":[]}"#).unwrap();
        zip.start_file("SimpleLive_Settings.json", opts).unwrap();
        zip.write_all(b"{}").unwrap();
        let legacy = zip.finish().unwrap().into_inner();
        let (url2, worker2) = local_server(vec![(200, String::new(), legacy)]);
        let confirm = sync_webdav(
            &local_db,
            &url2,
            "",
            b"",
            WebDavSyncMode::Bidirectional,
            false,
            None,
            &AtomicBool::new(false),
        )
        .unwrap();
        worker2.join().unwrap();
        assert!(matches!(
            confirm,
            WebDavSyncOutcome::NeedsLegacyExtraConfirm { .. }
        ));
    }
}
