use super::*;

fn job(op: Operation) -> Job {
    Job {
        op,
        plan: None,
        settings: None,
        archive: None,
        text: None,
        history: false,
    }
}

#[test]
fn flutter_text_to_zip_then_selective_restore_and_undo() {
    let temp = tempfile::tempdir().unwrap();
    let db = |file: &str| Arc::new(Mutex::new(Store::open(temp.path().join(file)).unwrap()));
    let source = db("source.db");
    let dest = db("dest.db");
    let lists = [
        (
            List::Favorites,
            r#"[{"id":"huya_42","roomId":"42","siteId":"huya","userName":"主播","face":"","tag":"赛事","addTime":"2026-01-01 10:00:00.123456"}]"#,
        ),
        (
            List::History,
            r#"[{"id":"douyu_53","roomId":"53","siteId":"douyu","userName":"历史","face":"","updateTime":"2026-02-02 11:12:31.123456"}]"#,
        ),
        (List::Keywords, r#"["屏蔽词"]"#),
    ];
    for (list, text) in lists {
        let mut paste = job(Operation::Paste(list));
        paste.text = Some(text.into());
        let Response::Preview(_, plan) = paste.run(source.clone(), None).unwrap() else {
            panic!()
        };
        assert_eq!(plan.added, 1);
        assert_eq!(source.lock().unwrap().export_list(list).unwrap(), b"[]");
        let mut apply = job(Operation::Merge(true));
        apply.plan = Some(*plan);
        apply.history = list == List::History;
        apply.run(source.clone(), None).unwrap();
        let Response::Copy(copied) = job(Operation::Copy(list))
            .run(source.clone(), None)
            .unwrap()
        else {
            panic!()
        };
        let value = |data: &str| serde_json::from_str::<serde_json::Value>(data).unwrap();
        assert_eq!(value(text), value(&copied));
    }
    let path = temp.path().join("backup.zip");
    job(Operation::ExportZip)
        .run(source.clone(), Some(path.clone()))
        .unwrap();
    assert!(
        job(Operation::ExportZip)
            .run(dest.clone(), Some(path.clone()))
            .is_err()
    );
    let Response::Archive(backup) = job(Operation::ImportZip)
        .run(dest.clone(), Some(path))
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(backup.counts(), [Some(1); 3]);
    for (list, _) in lists {
        let mut restore = job(Operation::Restore(list));
        restore.archive = Some(backup.clone());
        let Response::Preview(_, plan) = restore.run(dest.clone(), None).unwrap() else {
            panic!()
        };
        assert_eq!(plan.added, 1);
        let mut apply = job(Operation::Overlay);
        apply.plan = Some(*plan);
        apply.run(dest.clone(), None).unwrap();
        assert_eq!(
            dest.lock().unwrap().export_list(list).unwrap(),
            source.lock().unwrap().export_list(list).unwrap()
        );
        if list == List::Favorites {
            assert_eq!(
                dest.lock().unwrap().export_tags().unwrap(),
                source.lock().unwrap().export_tags().unwrap()
            );
            assert_eq!(
                dest.lock().unwrap().export_list(List::History).unwrap(),
                b"[]"
            );
        }
    }
    job(Operation::Undo).run(dest.clone(), None).unwrap();
    assert_eq!(
        dest.lock().unwrap().export_list(List::Keywords).unwrap(),
        b"[]"
    );
    assert_ne!(
        dest.lock().unwrap().export_list(List::Favorites).unwrap(),
        b"[]"
    );
}

#[test]
fn cancel_overlay_returns_to_preview_then_archive_without_applying() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(temp.path().join("local.db")).unwrap();
    let plan = store
        .preview_list(br#"["sample"]"#, List::Keywords)
        .unwrap();
    let mut state = Transfer {
        archive: Some(Arc::new(Backup::default())),
        preview: Some(plan),
        overlay: true,
        ..Default::default()
    };
    state.cancel();
    assert!(state.previewing() && !state.overlay);
    state.cancel();
    assert!(!state.previewing() && state.archive.is_some());
    state.cancel();
    assert!(state.archive.is_none());
    assert_eq!(store.export_list(List::Keywords).unwrap(), b"[]");
}
