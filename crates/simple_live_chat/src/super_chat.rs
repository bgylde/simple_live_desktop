//! B 站进房时的一次性匿名快照。与弹幕连接没有共享队列、状态或重连计数。
pub(crate) mod pinned;
use crate::{Error, Message, client, protocol, room_number};
use serde_json::Value;
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use tokio::{
    runtime::Builder,
    time::{sleep, timeout},
};

const ENDPOINT: &str = "https://api.live.bilibili.com/av/v1/SuperChat/getMessageList";
const DEADLINE: Duration = Duration::from_secs(4);
const POLL: Duration = Duration::from_millis(20);
const MAX_ROWS: usize = 256;
const KEEP: usize = 60;

/// 仅在后台工作线程调用，传入站点解析的 B 站实际房间号。最多返回最近 60 条
/// Message::SuperChat，按开始时间升序排列，已到期记录由调用方的保留选项处理。
/// 无访问凭据、无跳转、无重试。调用方取消时将 cancel 置为 true。
pub fn bilibili_super_chats(room_id: &str, cancel: &AtomicBool) -> Result<Vec<Message>, Error> {
    let room = room_number(room_id)?;
    check(cancel)?;
    if tokio::runtime::Handle::try_current().is_ok() {
        return Err(Error::Unavailable);
    }
    let runtime = Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(1)
        .build()
        .map_err(|_| Error::Unavailable)?;
    let response = runtime.block_on(wait(cancel, DEADLINE, async {
        let http = client::public_client()?;
        let url = format!("{ENDPOINT}?room_id={room}");
        client::request(&http, &url).await
    }));
    // 系统 DNS 查询可能仍在阻塞。快照取消时不等待解析线程完成。
    runtime.shutdown_background();
    check(cancel)?;
    parse(&response?, cancel)
}

fn check(cancel: &AtomicBool) -> Result<(), Error> {
    if cancel.load(Ordering::Acquire) {
        Err(Error::Cancelled)
    } else {
        Ok(())
    }
}

async fn wait(
    cancel: &AtomicBool,
    deadline: Duration,
    request: impl Future<Output = Result<Value, Error>>,
) -> Result<Value, Error> {
    tokio::select! {
        biased;
        _ = async { while !cancel.load(Ordering::Acquire) { sleep(POLL).await; } } => Err(Error::Cancelled),
        result = timeout(deadline, request) => result.map_err(|_| Error::Timeout)?,
    }
}

fn parse(response: &Value, cancel: &AtomicBool) -> Result<Vec<Message>, Error> {
    // client::request 已检查业务码并将响应限制在 256 KiB。
    // 规范房间号的成功响应可能有显式 null，UWP 将其作为空快照。
    // 用 get 区分缺失字段。非零业务码已经由 request 拒绝。
    let list = response["data"].get("list").ok_or(Error::Protocol)?;
    if list.is_null() && response["code"].as_i64() == Some(0) {
        return Ok(Vec::new());
    }
    let rows = list.as_array().ok_or(Error::Protocol)?;
    if rows.len() > MAX_ROWS {
        return Err(Error::Protocol);
    }
    let mut result = Vec::with_capacity(rows.len().min(KEEP));
    for row in rows {
        check(cancel)?;
        if let Some(msg) = protocol::super_chat(row) {
            result.push(msg);
        }
    }
    if !rows.is_empty() && result.is_empty() {
        return Err(Error::Protocol);
    }
    result.sort_by_key(|msg| match msg {
        Message::SuperChat { start_time, .. } => *start_time,
        _ => unreachable!(),
    });
    result.drain(..result.len().saturating_sub(KEEP));
    check(cancel)?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture() -> Value {
        serde_json::from_str(include_str!("../tests/fixtures/bilibili-super-chat.json")).unwrap()
    }

    #[test]
    fn snapshot_preserves_seconds_colors_and_room_message_ids() {
        let data = fixture();
        let rows = parse(&data, &AtomicBool::new(false)).unwrap();
        assert_eq!(rows.len(), 3);
        assert!(matches!(rows[0], Message::SuperChat { id: None, .. }));
        assert_eq!(
            rows[1],
            Message::SuperChat {
                id: Some(41),
                avatar: None,
                user: "测试访客".into(),
                text: "样本一".into(),
                price: 30,
                start_time: 1_700_000_000,
                end_time: 1_700_000_060,
                color: 0x12abcd,
                bottom_color: 0x334455,
            }
        );
        assert!(matches!(rows[2], Message::SuperChat { id: Some(42), .. }));
        assert!(!format!("{rows:?}").contains("样本"));
    }

    #[test]
    fn snapshot_avatar_optional_and_redacted() {
        let mut data = fixture();
        data["data"]["list"][0]["user_info"]["face"] =
            json!("//i2.hdslb.com/bfs/face/0123456789abcdef0123456789abcdef01234567.png");
        data["data"]["list"][2]["user_info"]["face"] =
            json!("https://example.invalid/test?secret=1");
        let rows = parse(&data, &AtomicBool::new(false)).unwrap();
        assert_eq!(rows.len(), 3);
        assert!(matches!(rows[1], Message::SuperChat { avatar: None, .. }));
        assert!(
            matches!(&rows[2], Message::SuperChat { avatar: Some(a), .. }
            if a.url().starts_with("https://i2.hdslb.com/bfs/face/") && a.url().ends_with(".png@200w.jpg"))
        );
        assert!(!format!("{rows:?}").contains("hdslb"));
    }

    #[test]
    fn latest_sixty_win_even_in_reverse_order() {
        let mut row = fixture()["data"]["list"][0].take();
        let batch: Vec<_> = (1..=70)
            .rev()
            .map(|i| {
                row["id"] = json!(i);
                row["start_time"] = json!(i);
                row.clone()
            })
            .collect();
        let list = parse(&json!({"data":{"list":batch}}), &AtomicBool::new(false)).unwrap();
        assert_eq!(list.len(), 60);
        assert!(matches!(list[0], Message::SuperChat { id: Some(11), .. }));
        assert!(matches!(list[59], Message::SuperChat { id: Some(70), .. }));
    }

    #[test]
    fn explicit_null_is_empty_only_on_business_success() {
        let stop = AtomicBool::new(false);
        assert_eq!(
            parse(&json!({"code":0,"data":{"list":null}}), &stop),
            Ok(Vec::new())
        );
        for malformed in [
            json!({"code":-1,"data":{"list":null}}),
            json!({"code":0,"data":{}}),
            json!({"code":0,"data":{"list":false}}),
        ] {
            assert!(parse(&malformed, &stop).is_err());
        }
    }

    #[test]
    fn invalid_lists_and_timestamps_do_not_report_valid_empty_data() {
        let stop = AtomicBool::new(false);
        assert_eq!(parse(&json!({"data":{"list":[]}}), &stop), Ok(Vec::new()));
        for invalid in [
            json!({}),
            json!({"data":{"list":null}}),
            json!({"data":{"list":[{}]}}),
            json!({"data":{"list":vec![Value::Null;MAX_ROWS+1]}}),
        ] {
            assert_eq!(parse(&invalid, &stop), Err(Error::Protocol));
        }
        let mut row = fixture()["data"]["list"][0].take();
        for (start, end) in [
            (50, 50),
            (55, 50),
            (0, 1),
            (1_700_000_000_000_u64, 1_700_000_060_000_u64),
        ] {
            row["start_time"] = json!(start);
            row["end_time"] = json!(end);
            assert!(protocol::super_chat(&row).is_none());
        }
    }

    #[test]
    fn rejects_invalid_or_cancelled_requests_without_io() {
        let cancel = AtomicBool::new(true);
        assert_eq!(bilibili_super_chats("1", &cancel), Err(Error::Cancelled));
        assert_eq!(
            bilibili_super_chats("1&x", &cancel),
            Err(Error::InvalidRoom)
        );
        assert_eq!(parse(&fixture(), &cancel), Err(Error::Cancelled));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn pending_request_is_dropped_on_cancel_or_timeout() {
        let cancel = AtomicBool::new(false);
        let (result, ()) = tokio::join!(wait(&cancel, DEADLINE, std::future::pending()), async {
            tokio::task::yield_now().await;
            cancel.store(true, Ordering::Release);
        },);
        assert_eq!(result, Err(Error::Cancelled));
        cancel.store(false, Ordering::Release);
        assert_eq!(
            wait(&cancel, Duration::from_millis(2), std::future::pending()).await,
            Err(Error::Timeout)
        );
    }
}
