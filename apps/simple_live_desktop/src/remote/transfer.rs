//! 在后台处理同步引擎与 SQLite，发起网络请求时不持有数据库锁。
use super::*;
use simple_live_sync::engine::{
    self,
    webdav::{WebDavSyncMode, WebDavSyncOutcome},
};
use zeroize::Zeroizing;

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
        Kind::BiliAccount
        | Kind::DouyuAccount
        | Kind::HuyaAccount
        | Kind::DouyinAccount
        | Kind::WebDavConfig => {
            return Err("请先核验收到的数据".into());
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

pub(super) fn lan_sync_v2(
    db: Database,
    cancel: &AtomicBool,
    device: Device,
    scope: simple_live_store::SyncScope,
    mode: lan::LanSyncMode,
) -> Result<Completed, String> {
    let profile = lan::Profile {
        name: "Simple Live".into(),
        platform: std::env::consts::OS.into(),
        version: env!("CARGO_PKG_VERSION").into(),
    };
    let report =
        lan::exchange_v2(&device, &db, scope, mode, &profile, cancel).map_err(|e| e.to_string())?;
    let summary = report.summary_text();
    let msg = if report.legacy_conservative && mode == lan::LanSyncMode::Bidirectional {
        format!("已发送至旧版设备（{summary}）")
    } else {
        summary
    };
    Ok(Completed::Synced(msg, report.local_changed))
}

pub(super) fn pull_account(
    site: simple_live_sites::SiteId,
    device: Device,
    cancel: &AtomicBool,
) -> Result<Completed, String> {
    let kind = lan::Kind::account_kind(site.as_str()).ok_or("不支持的账号平台")?;
    let local_name = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "Simple Live Desktop".into());
    let source = device.address.to_string();
    let mut cookie =
        lan::pull_account(&device, kind, &local_name, cancel).map_err(|e| match e {
            lan::Error::Timeout => "等待对方确认超时".into(),
            lan::Error::Rejected => format!("对方未登录或拒绝了{}账号", site.display_name()),
            _ => e.to_string(),
        })?;
    let bytes = std::mem::take(&mut *cookie).into_bytes();
    let session = simple_live_sites::account::AccountSession::from_cookie(site, bytes, cancel)
        .map_err(|e| e.to_string())?;
    Ok(Completed::Account(source, session))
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

pub(super) fn send_webdav_config(
    device: Device,
    url: String,
    username: String,
    password: Zeroizing<String>,
    cancel: &AtomicBool,
) -> Result<Completed, String> {
    lan::send_webdav_config(&device, &url, &username, password.as_bytes(), cancel)
        .map_err(|e| e.to_string())?;
    Ok(Completed::Done(
        "WebDAV 配置已发送，请在对方设备上确认保存".into(),
    ))
}

pub(super) fn resolve_dav_creds(
    vault: Option<&webdav::SealedWebDavStore>,
    fallback_url: &str,
    fallback_user: &str,
    legacy_auth: bool,
) -> Result<(String, String, Zeroizing<Vec<u8>>), String> {
    if let Some(store) = vault
        && let Ok(Some(saved)) = store.load()
    {
        return Ok((
            saved.url,
            saved.username,
            Zeroizing::new(saved.password.as_bytes().to_vec()),
        ));
    }
    if legacy_auth && let Ok((user, pw)) = webdav::legacy_credentials(fallback_url) {
        return Ok((
            fallback_url.to_owned(),
            user.to_string(),
            Zeroizing::new(pw.as_bytes().to_vec()),
        ));
    }
    Ok((
        fallback_url.to_owned(),
        fallback_user.to_owned(),
        Zeroizing::new(Vec::new()),
    ))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn dav_sync(
    db: Database,
    vault: Option<Arc<webdav::SealedWebDavStore>>,
    url: String,
    username: String,
    legacy_auth: bool,
    mode: WebDavSyncMode,
    allow_legacy_extras: bool,
    single_list: Option<List>,
    cancel: &AtomicBool,
) -> Result<Completed, String> {
    let (target_url, user, password) =
        resolve_dav_creds(vault.as_deref(), &url, &username, legacy_auth)?;
    let outcome = engine::webdav::sync_webdav(
        &db,
        &target_url,
        &user,
        &password,
        mode,
        allow_legacy_extras,
        single_list,
        cancel,
    )
    .map_err(|e| e.to_string())?;
    match outcome {
        WebDavSyncOutcome::Synced(report) => {
            let summary = report.summary_text();
            let now = simple_live_store::now_ms();
            let seq = db
                .lock()
                .ok()
                .and_then(|s| s.local_change_seq().ok())
                .unwrap_or(0);
            Ok(Completed::DavSynced {
                summary,
                at_ms: now,
                local_changed: report.local_changed,
                seq,
            })
        }
        WebDavSyncOutcome::NeedsLegacyExtraConfirm { note, remote_zip } => {
            Ok(Completed::DavLegacyConfirm(note, remote_zip))
        }
    }
}

pub(super) fn dav_download_save(
    vault: Option<Arc<webdav::SealedWebDavStore>>,
    url: String,
    username: String,
    legacy_auth: bool,
    path: PathBuf,
    cancel: &AtomicBool,
) -> Result<Completed, String> {
    let (target_url, user, password) =
        resolve_dav_creds(vault.as_deref(), &url, &username, legacy_auth)?;
    let bytes = engine::webdav::download_remote_zip(&target_url, &user, &password, cancel)
        .map_err(|e| e.to_string())?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(std::path::Path::new("."));
    let mut tmp =
        tempfile::NamedTempFile::new_in(parent).map_err(|_| "保存远端备份失败，请选用新文件名")?;
    std::io::Write::write_all(&mut tmp, &bytes).map_err(|_| "写入远端备份失败")?;
    tmp.as_file().sync_all().map_err(|_| "刷新远端备份失败")?;
    tmp.persist_noclobber(&path)
        .map_err(|_| "目标文件已存在，请选择新文件名")?;
    Ok(Completed::Done(
        "已另存远端列表备份（不含账号与设置）".into(),
    ))
}
