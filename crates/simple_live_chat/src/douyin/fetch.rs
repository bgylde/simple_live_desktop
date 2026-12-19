//! 由直播间匿名响应初始化的只读 IM 续取。每房间同时仅一个请求，续取游标只在内存中保存。
use super::{Batch, Fields, Value, decode_message};
use crate::{Error, Events, Message, State, client};
use simple_live_sites::{DouyinGuest, SiteError};
use std::{
    collections::{HashSet, VecDeque},
    time::Duration,
};
use tokio::time::{Instant, sleep};

const RECENT: usize = 1024;

#[derive(Default)]
struct Continuation {
    cursor: String,
    extension: String,
    recent: HashSet<u64>,
    order: VecDeque<u64>,
}

fn bounded(value: &[u8]) -> Result<&str, Error> {
    let s = std::str::from_utf8(value).map_err(|_| Error::Protocol)?;
    if s.len() > 4096 || s.chars().any(char::is_control) {
        return Err(Error::Protocol);
    }
    Ok(s)
}

fn message_id(envelope: &[u8]) -> Option<u64> {
    let mut fields = Fields(envelope);
    while let Some((tag, value)) = fields.next().ok()? {
        if let (3, Value::Number(id)) = (tag, value) {
            return (id != 0).then_some(id);
        }
    }
    None
}

impl Continuation {
    fn seen(&mut self, id: u64) -> bool {
        if !self.recent.insert(id) {
            return true;
        }
        self.order.push_back(id);
        if self.order.len() > RECENT
            && let Some(old) = self.order.pop_front()
        {
            self.recent.remove(&old);
        }
        false
    }

    fn accept(&mut self, data: &[u8], mut emit: impl FnMut(Message)) -> Result<Duration, Error> {
        let batch = Batch::parse(data)?;
        let cursor = bounded(batch.cursor)?;
        let ext = bounded(batch.extension)?;
        if cursor.is_empty() || batch.interval_ms > 60_000 {
            return Err(Error::Protocol);
        }
        // 游标未前进时不重复提交同一批。新批与上一批重叠时按协议消息 ID 去重。
        if cursor != self.cursor {
            for entry in batch.entries {
                if let Ok(Some(msg)) = decode_message(entry)
                    && !message_id(entry).is_some_and(|id| self.seen(id))
                {
                    emit(msg);
                }
            }
            cursor.clone_into(&mut self.cursor);
        }
        ext.clone_into(&mut self.extension);
        Ok(Duration::from_millis(batch.interval_ms.max(1000)))
    }
}

fn classify(error: SiteError) -> Error {
    match error {
        SiteError::Network => Error::Network,
        SiteError::Timeout => Error::Timeout,
        SiteError::Forbidden | SiteError::VerificationRequired | SiteError::RateLimited => {
            Error::Denied
        }
        _ => Error::Protocol,
    }
}

pub(crate) async fn follow(guest: DouyinGuest, events: &Events) -> Result<(), Error> {
    let mut state = Continuation::default();
    let mut attempts = 0;
    let mut stable_since = Instant::now();
    loop {
        let result = guest
            .fetch(&state.cursor, &state.extension)
            .await
            .map_err(classify);
        let delay = match result {
            Ok(data) => {
                let interval = state.accept(&data, |msg| events.publish(msg))?;
                events.state.send_if_modified(|s| {
                    if *s == State::Connected {
                        return false;
                    }
                    *s = State::Connected;
                    true
                });
                if stable_since.elapsed() >= Duration::from_secs(30) {
                    attempts = 0;
                }
                interval
            }
            Err(e) => {
                if state.cursor.is_empty() {
                    return Err(e);
                }
                let delay = client::backoff(e, attempts, 0).ok_or(e)?;
                attempts += 1;
                events.state.send_replace(State::Reconnecting);
                stable_since = Instant::now();
                delay.max(Duration::from_secs(1))
            }
        };
        sleep(delay).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::douyin::fixtures::blob;

    fn fixture(cursor: &[u8], id: u8) -> Vec<u8> {
        let chat = [blob(2, &blob(3, b"voice")), blob(3, b"fixture")].concat();
        let entry = [blob(1, b"WebcastChatMessage"), blob(2, &chat), vec![24, id]].concat();
        [
            blob(1, &entry),
            blob(2, cursor),
            vec![24, 0xdc, 0x0b],
            blob(5, b"ctx"),
        ]
        .concat()
    }

    #[test]
    fn paged_delivery_honors_interval_and_deduplicates() {
        let mut state = Continuation::default();
        let mut emitted = Vec::new();
        for (cursor, id) in [("a", 1), ("a", 1), ("b", 1), ("c", 2)] {
            let delay = state
                .accept(&fixture(cursor.as_bytes(), id), |m| emitted.push(m))
                .unwrap();
            assert_eq!(delay, Duration::from_millis(1500));
        }
        assert_eq!(emitted.len(), 2);
        assert_eq!(state.cursor, "c");
        assert_eq!(state.extension, "ctx");
        for i in 3..1100 {
            state.seen(i);
        }
        assert_eq!(state.recent.len(), RECENT);
        assert!(!state.seen(1));
    }

    #[test]
    fn invalid_continuation_rejects_batch_before_delivery() {
        let mut state = Continuation::default();
        for cursor in [&b""[..], b"unsafe\n", &[0xff], &[0; 4097]] {
            assert_eq!(
                state.accept(&fixture(cursor, 1), |_| unreachable!()),
                Err(Error::Protocol)
            );
        }
        assert!(state.cursor.is_empty());
        assert_eq!(classify(SiteError::RateLimited), Error::Denied);
        assert_eq!(client::backoff(Error::Denied, 0, 0), None);
    }
}
