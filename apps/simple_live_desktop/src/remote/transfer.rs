//! 在后台处理网络与 SQLite。发起网络请求时不持有数据库锁。
use super::*;

pub(super) fn preview(
    store: &Store,
    k: Kind,
    data: &[u8],
    tags: Option<&[u8]>,
    source: String,
    requested_replace: bool,
) -> Result<Box<Plan>, String> {
    let incoming = match k {
        Kind::Favorites => match tags {
            Some(tags) => store.preview_favorites_with_tags(data, tags),
            None => store.preview_list(data, List::Favorites),
        },
        Kind::History => store.preview_list(data, List::History),
        Kind::Keywords => store.preview_list(data, List::Keywords),
        Kind::Tags => store.preview_tags(data),
        Kind::BiliAccount | Kind::DouyuAccount | Kind::HuyaAccount | Kind::DouyinAccount => {
            return Err("请先核验收到的账号".into());
        }
    }
    .map_err(|_| {
        if k == Kind::Keywords {
            "词表格式错误或超过 256 个词的上限"
        } else {
            "无法预览，请检查列表内容与格式"
        }
    })?;
    Ok(Box::new(Plan {
        kind: k,
        incoming,
        requested_replace,
        source,
    }))
}

pub(super) fn from_backup(
    store: &Store,
    archive: &Backup,
    list: List,
) -> Result<Box<Plan>, String> {
    preview(
        store,
        kind(list),
        archive.list(list).ok_or("备份中没有此列表")?,
        archive.tags.as_deref(),
        "WebDAV 备份".into(),
        false,
    )
}

pub(super) fn send(
    db: Database,
    cancel: &AtomicBool,
    device: Device,
    list: List,
    overlay: bool,
) -> Result<Completed, String> {
    let (data, tags) = {
        let s = db.lock().map_err(|_| "数据库不可用")?;
        let data = s.export_list(list).map_err(|_| "读取本地列表失败")?;
        if data == b"[]" {
            return Err("列表为空，未发送数据".into());
        }
        let tags = if list == List::Favorites && device.platform != "tv" {
            Some(s.export_tags().map_err(|_| "读取关注标签失败")?)
        } else {
            None
        };
        (data, tags)
    };
    lan::send(&device, kind(list), data, overlay, cancel).map_err(|e| e.to_string())?;
    if let Some(tags) = tags {
        lan::send(&device, Kind::Tags, tags, overlay, cancel)
            .map_err(|e| format!("关注已送达，标签发送失败。{e}"))?;
    }
    Ok(Completed::Done("对方已接收，请在对方设备上核对结果".into()))
}

pub(super) fn send_account(
    session: simple_live_sites::account::AccountSession,
    device: Device,
    cancel: &AtomicBool,
) -> Result<Completed, String> {
    let site = session.site();
    let kind = lan::Kind::account_kind(site.as_str()).ok_or("不支持的账号平台")?;
    let cookie = session.sync_cookie().map_err(|e| e.to_string())?;
    lan::send_account(&device, kind, &cookie, cancel).map_err(|e| e.to_string())?;
    Ok(Completed::Done(format!(
        "{}账号已发送，请在对方设备上确认切换",
        site.display_name()
    )))
}

pub(super) fn list(
    db: Database,
    cancel: &AtomicBool,
    url: String,
    auth: bool,
    list: List,
) -> Result<Completed, String> {
    let remote = webdav::preview(&url, auth, cancel).map_err(|e| e.to_string())?;
    let s = db.lock().map_err(|_| "数据库不可用")?;
    let incoming = remote
        .bytes()
        .map(|bytes| preview(&s, kind(list), bytes, None, "WebDAV 文件".into(), false))
        .transpose()?;
    let (local, removals) = match &incoming {
        Some(plan) => s
            .export_for_preview(&plan.incoming)
            .map_err(|_| "本地列表已变化，请重新预览")?,
        None => (
            s.export_list(list).map_err(|_| "读取本地列表失败")?,
            Some(0),
        ),
    };
    drop(s);
    let local_count = webdav::list_len(&local, list).ok_or("本地列表格式无法核对")?;
    let remote_count = remote
        .bytes()
        .map_or(Some(0), |data| webdav::list_len(data, list));
    let title = label(kind(list));
    let (upload, note) = match (remote_count, removals) {
        (Some(count), Some(removed)) if remote.can_upload() && local_count > 0 => {
            let summary = if remote.bytes().is_some() {
                format!(
                    "用预览时的 {local_count} 条本地{title}替换远端 {count} 条记录？将移除 {removed} 条远端记录（含重复项）。"
                )
            } else {
                format!("在此地址新建文件并写入 {local_count} 条{title}？")
            };
            (
                Some(Upload {
                    remote,
                    bytes: local,
                    summary,
                }),
                format!("本地 {local_count} 条，WebDAV {count} 条"),
            )
        }
        _ if local_count == 0 => (None, "本地列表为空，不能上传空列表".into()),
        _ if !remote.can_upload() => (None, "远端没有强 ETag，只能读取".into()),
        _ => (None, "远端存在未知记录，不能覆盖".into()),
    };
    Ok(Completed::Preview(incoming, upload, note))
}

pub(super) fn backup(
    db: Database,
    cancel: &AtomicBool,
    url: String,
    auth: bool,
) -> Result<Completed, String> {
    let remote = webdav::preview(&url, auth, cancel).map_err(|e| e.to_string())?;
    let archive = remote
        .bytes()
        .map(Backup::decode)
        .transpose()?
        .map(|backup| Archive {
            counts: backup.counts(),
            backup: Arc::new(backup),
        });
    let blocked = if !remote.can_upload() {
        Some("远端没有强 ETag，只能读取")
    } else if archive.as_ref().is_some_and(|a| !a.backup.recognized()) {
        Some("远端存在不支持的记录，只能恢复有效列表")
    } else {
        None
    };
    if let Some(note) = blocked {
        return Ok(Completed::Archive(archive, None, note.into()));
    }
    let local = crate::exchange::snapshot(&*db.lock().map_err(|_| "数据库不可用")?);
    let local = match local {
        Ok(local) => local,
        Err(e) => return Ok(Completed::Archive(archive, None, e.into())),
    };
    let counts = local.counts();
    let [Some(f), Some(h), Some(k)] = counts else {
        return Ok(Completed::Archive(
            archive,
            None,
            "无法核对本地列表，只能恢复".into(),
        ));
    };
    if f + h + k == 0 {
        return Ok(Completed::Archive(
            archive,
            None,
            "本地列表为空，不上传空备份".into(),
        ));
    }
    let note = format!("本机有 {f} 个关注、{h} 条历史、{k} 个屏蔽词");
    let mut summary = if archive.is_some() {
        format!(
            "用本机的 {f} 个关注及标签、{h} 条历史、{k} 个屏蔽词替换整个云端备份？空列表也会覆盖对应内容。"
        )
    } else {
        format!("新建备份并上传 {f} 个关注及标签、{h} 条历史、{k} 个屏蔽词？")
    };
    if archive.as_ref().is_some_and(|a| a.backup.has_other_files) {
        summary.push_str("旧备份含额外文件（可能包括 Flutter 设置和账号），覆盖后这些文件将丢失。请先另存原备份。");
    }
    let upload = Upload {
        remote,
        bytes: local.encode()?,
        summary,
    };
    Ok(Completed::Archive(archive, Some(upload), note))
}
