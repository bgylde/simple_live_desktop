//! 接续真实旧 TV Hive → 原生列表 → 桌面 Store，以 ZIP 返回独立原生库。
use super::super::{Collection, LiveLibrary, ZipImport};
use simple_live_exchange::{List, decode_keywords};
use simple_live_store::Store;
use simple_live_sync::backup::Backup;
use std::{path::Path, sync::Arc};

fn receive(backup: &Backup) -> Arc<ZipImport> {
    let archive = ZipImport::new();
    for chunk in backup.encode().unwrap().chunks(29) {
        archive.append(chunk.to_vec()).unwrap();
    }
    assert!(matches!(
        archive.finish().unwrap().as_slice(),
        [
            Collection::Favorites,
            Collection::Tags,
            Collection::History,
            Collection::Keywords
        ]
    ));
    archive
}

pub(super) fn roundtrip(desktop: &Store, dir: &Path) {
    let mut backup = Backup {
        favorites: Some(desktop.export_list(List::Favorites).unwrap()),
        tags: Some(desktop.export_tags().unwrap()),
        history: Some(desktop.export_list(List::History).unwrap()),
        keywords: Some(desktop.export_list(List::Keywords).unwrap()),
        has_other_files: false,
    };
    assert_eq!(backup.counts(), [Some(2), Some(1), Some(2)]);
    let words = decode_keywords(backup.keywords.as_deref().unwrap()).unwrap();
    // 旧正则不能降级为普通关键字，Hive 删除记录也不能重新出现。
    assert_eq!(words.words, ["测试屏蔽", "🍀"]);
    assert_eq!(words.duplicates, 0);

    let open = || LiveLibrary::new(dir.join("zip.db").to_string_lossy().into()).unwrap();
    for repeated in [false, true] {
        let native = open();
        let archive = receive(&backup);
        for (kind, count) in [
            (Collection::History, 1),
            (Collection::Keywords, 2),
            (Collection::Favorites, 2),
        ] {
            let preview = archive.preview(&native, kind).unwrap();
            let expected = backup.list(kind.list().unwrap()).unwrap();
            let before = if repeated { expected } else { b"[]" };
            assert_eq!(native.export_list(kind).unwrap(), before);
            let added = if repeated { 0 } else { count };
            assert_eq!(preview.added, added);
            assert_eq!(preview.skipped, count - added);
            assert_eq!(preview.conflicts, 0);
            assert_eq!(native.merge(preview.plan), Ok(added));
            assert_eq!(native.export_list(kind).unwrap(), expected);
        }
    }

    // 12:47:06.788 +08:00 看似更晚，实际比 Hive 的 04:47:06.789Z 早 1 ms。
    let native = open();
    let original = backup.history.take().unwrap();
    let older = std::str::from_utf8(&original)
        .unwrap()
        .replace("04:47:06.789Z", "12:47:06.788+08:00");
    backup.history = Some(older.into_bytes());
    let preview = receive(&backup)
        .preview(&native, Collection::History)
        .unwrap();
    assert_eq!(preview.conflicts, 1);
    assert_eq!(native.merge(preview.plan), Ok(0));
    assert_eq!(native.export_list(Collection::History).unwrap(), original);
}
