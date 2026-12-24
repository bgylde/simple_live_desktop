//! 本地 ZIP 备份的一键整包导出与合并/覆盖导入（单一事务 + 单一撤销点）。
use super::{SyncReport, merge_bundles, overlay_bundle};
use crate::backup::Backup;
use simple_live_store::{Store, SyncScope, now_ms};

pub fn export_zip_bundle(store: &Store) -> Result<Vec<u8>, &'static str> {
    let bundle = store.export_sync_bundle().map_err(|_| "导出本机数据失败")?;
    Backup::from_bundle(&bundle)?.encode()
}

pub fn import_zip_bundle(
    store: &mut Store,
    data: &[u8],
    overlay: bool,
) -> Result<SyncReport, &'static str> {
    let backup = Backup::decode(data)?;
    let now = now_ms();
    let incoming = backup.to_bundle(now)?;
    let local = store.export_sync_bundle().map_err(|_| "读取本机数据失败")?;
    let scope = SyncScope {
        favorites: backup.favorites.is_some() || backup.tags.is_some(),
        history: backup.history.is_some(),
        keywords: backup.keywords.is_some(),
    };
    let output = if overlay {
        overlay_bundle(&local, &incoming, scope, now)
    } else {
        merge_bundles(&local, &incoming, scope, now)
    };
    let summary = output.report.summary_text();
    if output.report.local_changed {
        let source = if overlay {
            "本地 ZIP 覆盖"
        } else {
            "本地 ZIP 合并"
        };
        store
            .apply_sync_bundle(&output.merged, scope, source, &summary)
            .map_err(|_| "写入本机数据失败")?;
    }
    Ok(output.report)
}
