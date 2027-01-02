//! 访客弹幕连接的高能留言。每次进房创建一个实例，断线重连复用并重新合入 queryQueue。
use crate::{
    Error,
    super_chat::pinned::{Amount, Card},
};
mod decode;
use decode::*;
use serde_json::Value;
use std::{
    cell::OnceCell,
    collections::{HashMap, VecDeque},
    sync::Arc,
    time::{Duration, Instant},
};

const PLACEHOLDER: &str = "（语音弹幕）";
const MAX_IDS: usize = 2048;
const WINDOW: Duration = Duration::from_secs(600);
const RETRY_MS: [u64; 3] = [800, 2500, 5000];

struct Pending {
    card: Card,
    due: Option<Instant>,
    retries: usize,
}

/// 每次注册只发一次空 ID 的 queryQueue，随后串行补全占位正文。
pub(crate) struct VoiceRequest {
    pub room: u64,
    pub ids: Vec<String>,
}

pub(crate) struct Voices {
    room: u64,
    connected: bool,
    in_flight: Option<Arc<VoiceRequest>>,
    // 已有正文的 ID 不再保留卡片。升级和重播均不延长去重窗口。
    seen: HashMap<String, Option<Pending>>,
    order: VecDeque<(String, Instant)>,
    // 推送循环每次读普通弹幕都会重新等待，只有占位任务变化时才重新扫描。
    next_due: OnceCell<Option<Instant>>,
}

impl Voices {
    pub fn new(room: u64) -> Self {
        Self {
            room,
            connected: false,
            in_flight: None,
            seen: HashMap::new(),
            order: VecDeque::new(),
            next_due: OnceCell::new(),
        }
    }

    /// 由成功注册的 socket 调用。每个请求持有独立身份，即便重进同一房间也不能复用。
    pub fn connect(&mut self) -> Arc<VoiceRequest> {
        self.disconnect();
        self.connected = true;
        self.start(Vec::new())
    }

    fn start(&mut self, ids: Vec<String>) -> Arc<VoiceRequest> {
        let request = Arc::new(VoiceRequest {
            room: self.room,
            ids,
        });
        self.in_flight = Some(request.clone());
        request
    }

    /// 连接退出时宿主同时丢弃请求 future。只恢复中断的批次，已耗尽重试的 ID 保持静止。
    pub fn disconnect(&mut self) {
        self.next_due.take();
        self.connected = false;
        if let Some(request) = self.in_flight.take() {
            for id in &request.ids {
                if let Some(Some(pending)) = self.seen.get_mut(id) {
                    pending.due = Some(Instant::now());
                }
            }
        }
    }

    /// 由已注册的 BS 连接转交这两种 STT 包。宿主和直连均传入连接绑定的房间号，
    /// BS 的全量列表没有可靠房间归属，进房及重连时通过 queryQueue 补录。
    pub fn push(&mut self, room: u64, body: &str, now: u64, mut emit: impl FnMut(Card)) {
        if !self.connected || room == 0 || room != self.room {
            return;
        }
        let Some(fields) = stt(body) else { return };
        if !belongs(&fields, self.room) {
            return;
        }
        match fields["type"].as_str() {
            Some("comm_chatmsg")
                if fields["btype"] == "voiceDanmu" && number(&fields["rid"]) == Some(self.room) =>
            {
                let Some(chat) = fields["chatmsg"].as_str().and_then(stt) else {
                    return;
                };
                if !belongs(&chat, self.room) {
                    return;
                }
                let Some(text) = label(&chat, &["txt"], 512) else {
                    return;
                };
                let end = deadline(now, None, number(&fields["cet"]));
                let cents = price(&fields, "crealPrice", "cprice");
                let card = make_card(
                    &chat,
                    id_string(&fields["vrid"]),
                    text,
                    cents,
                    now,
                    end,
                    number(&fields["danmucr"]),
                );
                self.merge(card, &mut emit);
            }
            Some("voice_trlt") => {
                let kind =
                    number(&fields["mtype"]).or_else(|| fields.get("mtype").is_none().then_some(2));
                if !matches!(kind, Some(2 | 3)) {
                    return;
                }
                let Some(items) = entries(&fields["list"]) else {
                    return;
                };
                for item in items {
                    if !belongs(&item, self.room) {
                        continue;
                    }
                    let id = id_string(&item["vrId"]);
                    if kind == Some(3) {
                        // 更新/撤回只能补已有占位，正文为空时重新请求详情。
                        if let Some(id) = id {
                            self.update(&id, &item, voice_text(&item), &mut emit);
                        }
                    } else if let Some(card) = voice_card(&item, id, now, false) {
                        self.merge(card, &mut emit);
                    }
                }
            }
            _ => {}
        }
    }

    /// 请求失败也要以 None 结束批次。先校验请求身份，再消费结果，避免旧回调释放新请求。
    pub fn finish(
        &mut self,
        request: &Arc<VoiceRequest>,
        response: Option<&Value>,
        now: u64,
        mut emit: impl FnMut(Card),
    ) -> Result<(), Error> {
        if !self
            .in_flight
            .as_ref()
            .is_some_and(|active| Arc::ptr_eq(active, request))
        {
            return Err(Error::Cancelled);
        }
        self.in_flight = None;
        if !request.ids.is_empty() {
            self.details(&request.ids, response, emit);
            return Ok(());
        }
        let Some(response) = response else {
            return Ok(());
        };
        let items = entries(data(response)?).ok_or(Error::Protocol)?;
        for item in items {
            if belongs(&item, request.room)
                && let Some(id) = record_id(&item)
                && let Some(card) = voice_card(&item, Some(id), now, true)
            {
                self.merge(card, &mut emit);
            }
        }
        Ok(())
    }

    fn prune(&mut self, now: Instant) {
        while let Some((id, at)) = self.order.front() {
            if now.duration_since(*at) < WINDOW {
                break;
            }
            self.seen.remove(id);
            self.next_due.take();
            self.order.pop_front();
        }
    }

    fn merge(&mut self, mut card: Card, emit: &mut impl FnMut(Card)) {
        let Some(id) = &card.id else {
            return emit(card);
        };
        let now = Instant::now();
        self.prune(now);
        if let Some(existing) = self.seen.get_mut(id) {
            if !card.placeholder
                && let Some(pending) = existing.take()
            {
                self.next_due.take();
                card.display_from = pending.card.display_from;
                card.end_time = pending.card.end_time.or(card.end_time);
                card.color = pending.card.color;
                card.bottom_color = pending.card.bottom_color;
                if pending.card.user != "神秘人" {
                    card.user = pending.card.user;
                }
                if pending.card.amount != Amount::DouyuCents(None) {
                    card.amount = pending.card.amount;
                }
                emit(card);
            }
            return;
        }
        if self.order.len() == MAX_IDS
            && let Some((old, _)) = self.order.pop_front()
        {
            self.seen.remove(&old);
        }
        self.next_due.take();
        self.order.push_back((id.clone(), now));
        let pending = card.placeholder.then(|| Pending {
            card: card.clone(),
            due: Some(now),
            retries: 0,
        });
        self.seen.insert(id.clone(), pending);
        emit(card);
    }

    fn update(
        &mut self,
        id: &str,
        item: &Value,
        text: Option<String>,
        emit: &mut impl FnMut(Card),
    ) {
        self.prune(Instant::now());
        let Some(Some(pending)) = self.seen.get_mut(id) else {
            return;
        };
        if text.is_none() {
            self.next_due.take();
            pending.due = Some(Instant::now());
            pending.retries = 0;
        } else if let Some(text) = text.filter(|s| s != PLACEHOLDER) {
            let mut card = pending.card.clone();
            card.text = text;
            card.placeholder = false;
            card.user = user(item);
            card.amount = Amount::DouyuCents(price(item, "realPrice", "price"));
            self.merge(card, emit);
        }
    }

    /// 复用连接循环的唤醒时间，避免没有新弹幕时重试停滞。
    pub fn next_due(&self) -> Option<Instant> {
        if !self.connected || self.in_flight.is_some() {
            return None;
        }
        *self.next_due.get_or_init(|| {
            self.seen
                .values()
                .flatten()
                .filter_map(|pending| pending.due)
                .min()
        })
    }

    pub fn take_due(&mut self, now: Instant) -> Option<Arc<VoiceRequest>> {
        if !self.connected || self.in_flight.is_some() {
            return None;
        }
        self.prune(now);
        self.next_due.take();
        let mut ids = Vec::new();
        for (id, _) in &self.order {
            if let Some(Some(pending)) = self.seen.get_mut(id)
                && pending.due.is_some_and(|due| due <= now)
            {
                pending.due = None;
                ids.push(id.clone());
                if ids.len() == 60 {
                    break;
                }
            }
        }
        (!ids.is_empty()).then(|| self.start(ids))
    }

    fn details(&mut self, ids: &[String], response: Option<&Value>, mut emit: impl FnMut(Card)) {
        let now = Instant::now();
        self.prune(now);
        if let Some(rows) = response
            .and_then(|r| data(r).ok())
            .and_then(|d| d["recordList"].as_array())
        {
            for row in rows.iter().take(256) {
                if let Some(id) = record_id(row)
                    && ids.contains(&id)
                    && belongs(row, self.room)
                    && let Some(text) = label(row, &["content"], 512)
                {
                    self.update(&id, row, Some(text), &mut emit);
                }
            }
        }
        for id in ids {
            if let Some(Some(pending)) = self.seen.get_mut(id)
                && pending.due.is_none()
                && let Some(delay) = RETRY_MS.get(pending.retries)
            {
                pending.due = Some(now + Duration::from_millis(*delay));
                pending.retries += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests;
