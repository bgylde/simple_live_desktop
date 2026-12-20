use super::*;
use std::{sync::mpsc, thread};

fn open() -> u64 {
    let mut id = 0;
    // SAFETY: 输入是三个静态字节，输出为本地独占的 u64。
    assert_eq!(
        unsafe { slh_open(ABI_VERSION, b"123".as_ptr(), 3, &mut id) },
        0
    );
    id
}

#[test]
fn late_results_cannot_publish_after_cancel_or_close() {
    for close in [false, true] {
        let old = open();
        let session = registry().unwrap().get(old).unwrap().clone();
        let weak = Arc::downgrade(&session);
        let (ready, wait) = mpsc::channel();
        let (resume, paused) = mpsc::channel();
        let worker = thread::spawn(move || {
            let result = Payload::query(&session, 3).unwrap();
            ready.send(result.rows.len()).unwrap();
            paused.recv().unwrap();
            assert!(matches!(
                session.request.recommend("huya", 0),
                Err(simple_live_ffi::LiveError::Cancelled)
            ));
            commit(old, || panic!("released result published"))
        });
        assert_eq!(wait.recv().unwrap(), 64);
        let next = open();
        assert_ne!(old, next);
        if close {
            assert_eq!(slh_close(old), 0);
        } else {
            assert_eq!(slh_cancel(old), 0);
        }
        assert_eq!(commit(next, || Ok(())), Ok(()));
        resume.send(()).unwrap();
        let expected = if close {
            Error::Closed
        } else {
            Error::Cancelled
        };
        assert_eq!(worker.join().unwrap(), Err(expected));
        assert_eq!(slh_close(old), 0);
        assert_eq!(slh_close(next), 0);
        assert!(weak.upgrade().is_none());
    }
}

#[test]
fn bounded_handles_release_without_reusing_earlier_ids() {
    // tools/harmony-check.py 串行运行，避免不同测试共享配额。
    let ids: Vec<_> = (0..MAX_SESSIONS).map(|_| open()).collect();
    let mut rejected = 0;
    // SAFETY: 静态输入有效，输出由本测试独占。
    let status = unsafe { slh_open(ABI_VERSION, b"123".as_ptr(), 3, &mut rejected) };
    assert_eq!(status, Error::Busy as u32);
    assert_eq!(rejected, 0);
    // 查版本不依赖会话，也不占用配额。
    assert_eq!(slh_abi_version(), ABI_VERSION);
    assert_eq!(slh_core_api_version(), simple_live_ffi::core_api_version());
    for id in ids {
        assert_eq!(slh_close(id), 0);
        assert_eq!(slh_close(id), 0);
    }
    assert!(registry().unwrap().sessions.is_empty());
}

#[test]
fn bounded_text_and_unwind_boundary() {
    let mut body = Payload::default();
    let text = "🌅".repeat(MAX_TEXT_BYTES / 4);
    body.push(5, 0, &text).unwrap();
    assert_eq!(body.push(5, 0, &(text.clone() + "1")), Err(Error::TooLong));
    assert_eq!(str::from_utf8(&body.text).unwrap(), text);
    assert_eq!(body.rows.len(), 1);
    assert_eq!(boundary(|| panic!("synthetic")), Error::Internal as u32);
}
