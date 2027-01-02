use crate::{LiveError, android_douyu::AndroidDouyu};
use simple_live_chat::{Chat, Error, Message, Placement, State, Subscription};
use simple_live_danmaku::{Engine, MAX_BATCH, MAX_TEXT_BYTES};
use simple_live_sites::Interaction;
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, OnceLock, mpsc},
    time::{Duration, Instant},
};

#[derive(Clone, uniffi::Record)]
pub struct ChatItem {
    pub text: String,
    /// Android ARGB，有符号 32 位。
    pub color: i32,
    pub placement: String,
}

#[derive(uniffi::Record)]
pub struct ChatBatch {
    pub items: Vec<ChatItem>,
    /// 连接建立后的累计队列溢出数。
    pub dropped: i64,
}

#[derive(uniffi::Record)]
pub struct ChatUpdate {
    pub batch: ChatBatch,
    /// 由协议层判定掉线或恢复。没有弹幕时也会通知状态变化。
    pub reconnecting: bool,
    /// 监听器代号。0 表示没有注册列表。
    pub revision: i64,
    pub rows: Vec<ChatDetail>,
}

#[derive(uniffi::Enum)]
pub enum ChatDetail {
    /// 普通聊天与画布共用 batch.items 的正文，按索引引用。
    Message { index: i32, user: String },
    /// SC 永不进入画布。时间为 Unix 秒，金额为元，颜色为 Android ARGB。
    SuperChat {
        message_id: Option<String>,
        user: String,
        text: String,
        price: i32,
        start_time: i64,
        end_time: i64,
        color: i32,
        bottom_color: i32,
    },
    /// 斗鱼和虎牙的留言。原始 ID 只在本次进房内比较，缺少期限时仅进历史。
    Pinned {
        message_id: Option<String>,
        user: String,
        text: String,
        price_label: Option<String>,
        display_from: i64,
        end_time: Option<i64>,
        color: i32,
        bottom_color: i32,
        placeholder: bool,
    },
}

#[derive(uniffi::Record)]
pub struct ChatListConfig {
    pub revision: i64,
    pub messages: bool,
    pub super_chats: bool,
    pub blocked: Vec<String>,
    pub patterns: Vec<String>,
}

/// 原接口保持纯文字。富文本订阅额外传递本批内去重的图片，布局回传仍只传 ChatItem。
#[derive(uniffi::Record)]
pub struct RichChatUpdate {
    pub update: ChatUpdate,
    pub decorations: Vec<ChatDecoration>,
    pub images: Vec<ChatImage>,
}
#[derive(uniffi::Record)]
pub struct ChatDecoration {
    pub index: i32,
    pub blockable: bool,
    pub spans: Vec<ChatImageSpan>,
}
#[derive(uniffi::Record)]
pub struct ChatImageSpan {
    pub start_utf16: i32,
    pub end_utf16: i32,
    pub image: i32,
}
#[derive(uniffi::Record)]
pub struct ChatImage {
    pub id: i64,
    pub width: i32,
    pub height: i32,
    pub rgba: Vec<u8>,
}

struct ListFilter {
    config: ChatListConfig,
    engine: OnceLock<Option<Engine>>,
}

impl ListFilter {
    fn allows(&self, text: &str) -> bool {
        // 只在接收线程惰性编译。无效表达式不回退为无过滤。
        self.engine
            .get_or_init(|| {
                let mut engine = Engine::default();
                engine.block_many(&self.config.blocked);
                engine.set_patterns(&self.config.patterns).then_some(engine)
            })
            .as_ref()
            .is_some_and(|engine| !engine.blocks(text))
    }
}

struct Inbox {
    messages: mpsc::Receiver<Message>,
    wake: mpsc::Receiver<()>,
    reconnecting: bool,
    seen: VecDeque<u64>,
}

#[derive(uniffi::Object)]
pub struct ChatReader {
    douyu: Option<Arc<AndroidDouyu>>,
    subscription: Mutex<Option<Subscription>>,
    inbox: Mutex<Inbox>,
    list: Mutex<Option<Arc<ListFilter>>>,
}

impl From<Error> for LiveError {
    fn from(error: Error) -> Self {
        match error {
            Error::Cancelled => Self::Cancelled,
            Error::InvalidRoom => Self::InvalidInput,
            Error::Unavailable => Self::Unsupported,
            Error::Denied => Self::Forbidden,
            Error::Timeout => Self::Timeout,
            Error::Network => Self::Network,
            Error::Protocol => Self::Malformed,
        }
    }
}

impl ChatReader {
    pub(crate) fn connect(
        site: &str,
        id: &str,
        interaction: Option<&Interaction>,
    ) -> Result<Arc<Self>, LiveError> {
        // 绑定由宿主生成，导出接口保持一致。在 Android 和 iOS 上切换斗鱼的传输以走系统 TLS。
        if cfg!(any(
            target_os = "android",
            target_os = "ios",
            target_env = "ohos"
        )) && site == "douyu"
        {
            let (chat, host) = Chat::douyu_host(id)?;
            return Ok(Self::new(chat, Some(Arc::new(AndroidDouyu(host)))));
        }
        let chat = match (site, interaction) {
            ("bilibili", Some(Interaction::Bilibili(auth))) => Chat::bilibili_auth(id, auth),
            ("bilibili", _) => Chat::connect(id),
            ("douyu", _) => Chat::douyu(id),
            ("huya", Some(Interaction::HuyaWithPresenter { channel, presenter })) => {
                Chat::huya_with_presenter(id, *channel, Some(*presenter))
            }
            ("huya", Some(Interaction::Huya(channel))) => Chat::huya_channel(id, *channel),
            ("huya", _) => Chat::huya(id),
            ("douyin", Some(Interaction::Douyin(endpoint))) => Chat::douyin_guest(endpoint),
            ("douyin", Some(Interaction::DouyinFetch(guest))) => Chat::douyin_fetch(guest),
            _ => return Err(LiveError::Unsupported),
        }?;
        Ok(Self::new(chat, None))
    }

    fn new(chat: Chat, douyu: Option<Arc<AndroidDouyu>>) -> Arc<Self> {
        let (subscription, messages, wake) = chat.into_updates();
        Arc::new(Self {
            douyu,
            subscription: Mutex::new(Some(subscription)),
            inbox: Mutex::new(Inbox {
                messages,
                wake,
                reconnecting: false,
                seen: VecDeque::new(),
            }),
            list: Mutex::new(None),
        })
    }

    fn status(&self) -> Result<(bool, i64), LiveError> {
        let guard = self.subscription.lock().map_err(|_| LiveError::Cancelled)?;
        let subscription = guard.as_ref().ok_or(LiveError::Cancelled)?;
        match subscription.state() {
            State::Failed(error) => Err(error.into()),
            state => Ok((
                state == State::Reconnecting,
                i64::try_from(subscription.dropped()).unwrap_or(i64::MAX),
            )),
        }
    }

    fn read(&self, notify_status: bool) -> Result<RichChatUpdate, LiveError> {
        let mut inbox = self.inbox.try_lock().map_err(|_| LiveError::InvalidInput)?;
        self.status()?;
        loop {
            let list = if notify_status {
                self.list.lock().map_err(|_| LiveError::Cancelled)?.clone()
            } else {
                None
            };
            let revision = list.as_ref().map_or(0, |list| list.config.revision);
            let Inbox { messages, seen, .. } = &mut *inbox;
            let Collected {
                items,
                rows,
                decorations,
                images,
                ..
            } = collect(messages, list.as_deref(), seen);
            drop(list);
            let (reconnecting, dropped) = self.status()?;
            let changed = inbox.reconnecting != reconnecting;
            inbox.reconnecting = reconnecting;
            if !items.is_empty() || !rows.is_empty() || (notify_status && changed) {
                return Ok(RichChatUpdate {
                    decorations,
                    images,
                    update: ChatUpdate {
                        batch: ChatBatch { items, dropped },
                        reconnecting,
                        revision,
                        rows,
                    },
                });
            }
            if inbox.wake.recv().is_err() {
                // 生产端可能刚刚失败或取消。优先返回真实终态。
                self.status()?;
                return Err(LiveError::Network);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use simple_live_chat::DouyuAction;

    fn packet(body: &str) -> Vec<u8> {
        let size = (9 + body.len() as u32).to_le_bytes();
        [
            size.as_slice(),
            &size,
            &[0xb2, 2, 0, 0],
            body.as_bytes(),
            &[0],
        ]
        .concat()
    }

    #[test]
    fn host_voice_updates_keep_the_raw_id_and_stay_out_of_the_overlay() {
        let (chat, host) = Chat::douyu_host_frames("7").unwrap();
        let reader = ChatReader::new(chat, None);
        reader.configure_list(filter(false, true).config);
        assert!(matches!(host.next_action(), Some(DouyuAction::Open(1))));
        host.opened(1);
        for _ in 0..3 {
            assert!(matches!(host.next_action(), Some(DouyuAction::Send(1, _))));
        }
        host.binary(
            1,
            [
                packet("type@=loginres/"),
                packet("type@=voice_trlt/mtype@=2/list@=vrId@A=007@Sun@A=甲@S/"),
            ]
            .concat(),
        );
        let first = reader.next_update().unwrap();
        assert!(first.batch.items.is_empty());
        assert!(
            matches!(&first.rows[..], [ChatDetail::Pinned {message_id: Some(id),
            placeholder: true, price_label: None, end_time: None, ..}] if id == "007")
        );
        host.binary(1,packet("type@=comm_chatmsg/btype@=voiceDanmu/rid@=7/vrid@=007/chatmsg@=nn@A=甲@Stxt@A=正文@S/cprice@=125/cet@=45/"));
        let next = reader.next_update().unwrap();
        assert!(next.batch.items.is_empty());
        assert!(
            matches!(&next.rows[..], [ChatDetail::Pinned {message_id: Some(id),
            text, price_label: Some(price), placeholder: false, end_time: Some(_), ..}]
            if id == "007" && price == "¥1.25" && text == "正文")
        );
        reader.cancel();
    }

    #[test]
    fn silent_reconnect_and_recovery_wake_the_reader_without_a_danmaku() {
        // 仅模拟宿主与协议层的交互，不发网络请求。
        let (chat, host) = Chat::douyu_host_frames("7").unwrap();
        let reader = ChatReader::new(chat, None);
        assert!(matches!(host.next_action(), Some(DouyuAction::Open(1))));
        host.failed(1, 503, false);
        let retry = reader.next_update().unwrap();
        assert!(retry.reconnecting && retry.batch.items.is_empty());
        assert!(matches!(host.next_action(), Some(DouyuAction::Close(1))));
        assert!(matches!(host.next_action(), Some(DouyuAction::Open(2))));
        host.opened(2);
        for _ in 0..3 {
            assert!(matches!(host.next_action(), Some(DouyuAction::Send(2, _))));
        }
        host.binary(2, packet("type@=loginres/"));
        let recovered = reader.next_update().unwrap();
        assert!(!recovered.reconnecting && recovered.batch.items.is_empty());
        host.binary(2, packet("type@=chatmsg/nn@=a/txt@=test/rid@=7/dms@=1/"));
        let batch = reader.next_batch().unwrap();
        assert_eq!(batch.items.len(), 1);
        assert_eq!(batch.items[0].text, "test");
        host.closed(2, 1008);
        assert!(matches!(reader.next_update(), Err(LiveError::Forbidden)));
    }

    #[test]
    fn cancel_during_backoff_and_denial_both_stop_the_host() {
        for status in [503, 429] {
            let (chat, host) = Chat::douyu_host_frames("7").unwrap();
            let reader = ChatReader::new(chat, None);
            assert!(matches!(host.next_action(), Some(DouyuAction::Open(1))));
            host.failed(1, status, false);
            assert!(matches!(host.next_action(), Some(DouyuAction::Close(1))));
            if status == 503 {
                assert!(reader.next_update().unwrap().reconnecting);
                reader.cancel();
                reader.cancel();
                assert!(matches!(reader.next_update(), Err(LiveError::Cancelled)));
            } else {
                assert!(matches!(reader.next_update(), Err(LiveError::Forbidden)));
            }
            assert!(host.next_action().is_none());
        }
    }

    fn message(text: String) -> Message {
        Message::Danmaku {
            emotes: Default::default(),
            user: String::new(),
            text,
            placement: Placement::Bottom,
            color: 0xaabbcc,
        }
    }

    #[test]
    fn image_indices_follow_original_batch_and_utf16_after_truncation() {
        let mut out = Collected::default();
        let mut seen = VecDeque::new();
        let mut line = message(format!("🙂[笑][笑]{}[笑]", "a".repeat(370)));
        let Message::Danmaku { emotes, .. } = &mut line else {
            unreachable!()
        };
        emotes.images = Some(
            [4..9, 9..14, 384..389]
                .map(|range| simple_live_danmaku::InlineImage {
                    range,
                    id: 7,
                    width: 1,
                    height: 1,
                    rgba: Arc::from([1, 2, 3, 255]),
                })
                .into(),
        );
        for msg in [message("plain".into()), line.clone(), line] {
            out.push(msg, None, &mut seen);
        }
        assert_eq!(out.images.len(), 1);
        assert_eq!(out.decorations.len(), 2);
        for (n, row) in out.decorations.iter().enumerate() {
            assert_eq!(row.index, n as i32 + 1);
            assert_eq!(row.spans.len(), 2);
            assert_eq!(row.spans[0].start_utf16, 2);
            assert_eq!(row.spans[1].end_utf16, 8);
            assert_eq!(row.spans[1].image, 0);
        }
    }

    fn paid(id: Option<u64>, text: &str) -> Message {
        Message::SuperChat {
            id,
            avatar: None,
            user: "访客".into(),
            text: text.into(),
            price: 30,
            start_time: 1_700_000_000,
            end_time: 1_700_000_060,
            color: 0x123456,
            bottom_color: 0x654321,
        }
    }

    fn filter(messages: bool, super_chats: bool) -> ListFilter {
        ListFilter {
            config: ChatListConfig {
                revision: 1,
                messages,
                super_chats,
                blocked: vec!["屏蔽".into()],
                patterns: vec!["^666+$".into()],
            },
            engine: OnceLock::new(),
        }
    }

    #[test]
    fn independent_chat_filters_preserve_order_and_do_not_feed_super_chats_to_overlay() {
        let (tx, rx) = mpsc::channel();
        let id = Some(u64::MAX);
        let rows = [
            message("屏蔽词".into()),
            paid(id, "666"),
            paid(id, "付费留言"),
            message("普通消息".into()),
            paid(id, "重复"),
            paid(None, "无标识"),
            paid(None, "无标识"),
        ];
        for (list, expected) in [
            (None, 0),
            (Some(filter(true, false)), 1),
            (Some(filter(false, true)), 3),
            (Some(filter(true, true)), 4),
        ] {
            for row in &rows {
                tx.send(row.clone()).unwrap();
            }
            let batch = collect(&rx, list.as_ref(), &mut VecDeque::new());
            assert_eq!(batch.items.len(), 2);
            assert_eq!(batch.rows.len(), expected);
            if expected == 4 {
                assert!(matches!(&batch.rows[0], ChatDetail::SuperChat {
                    message_id: Some(value), text, price: 30, start_time: 1_700_000_000,
                    end_time: 1_700_000_060, color, bottom_color, ..
                } if value == &u64::MAX.to_string() && text == "付费留言"
                  && *color == argb(0x123456) && *bottom_color == argb(0x654321)));
                assert!(matches!(
                    &batch.rows[1],
                    ChatDetail::Message { index: 1, .. }
                ));
            }
        }
    }

    #[test]
    fn list_config_changes_without_resubscription_and_cannot_roll_back() {
        let (chat, host) = Chat::douyu_host_frames("7").unwrap();
        let reader = ChatReader::new(chat, None);
        assert!(matches!(host.next_action(), Some(DouyuAction::Open(1))));
        host.opened(1);
        for _ in 0..3 {
            assert!(matches!(host.next_action(), Some(DouyuAction::Send(1, _))));
        }
        host.binary(1, packet("type@=loginres/"));
        let send = || host.binary(1, packet("type@=chatmsg/nn@=abc/txt@=test/rid@=7/dms@=1/"));
        send();
        assert!(reader.next_update().unwrap().rows.is_empty());
        reader.configure_list(filter(true, false).config);
        send();
        let update = reader.next_update().unwrap();
        assert_eq!(update.revision, 1);
        assert!(
            matches!(&update.rows[..], [ChatDetail::Message { index: 0, user }] if user == "abc")
        );
        reader.configure_list(ChatListConfig {
            revision: 2,
            ..filter(false, false).config
        });
        reader.configure_list(filter(true, false).config);
        send();
        let update = reader.next_update().unwrap();
        assert_eq!(update.revision, 2);
        assert!(update.rows.is_empty());
        reader.cancel();
        assert!(host.next_action().is_none());
    }

    #[test]
    fn super_chat_only_batches_are_bounded_and_recent_ids_are_scoped_to_one_reader() {
        let (tx, rx) = mpsc::channel();
        for id in 1..=300 {
            tx.send(paid(Some(id), "测试")).unwrap();
        }
        drop(tx);
        let mut seen = VecDeque::new();
        let list = filter(false, true);
        let mut count = 0;
        loop {
            let batch = collect(&rx, Some(&list), &mut seen);
            assert!(batch.items.is_empty());
            assert!(batch.rows.len() <= MAX_BATCH);
            if batch.rows.is_empty() {
                break;
            }
            count += batch.rows.len();
        }
        assert_eq!(count, 300);
        assert_eq!(seen.len(), 256);
        assert_eq!(seen.back(), Some(&300));
    }

    #[test]
    fn batch_bounds_and_text_limits_preserve_unicode() {
        let (send, recv) = mpsc::channel();
        send.send(Message::Popularity(7)).unwrap();
        send.send(message(String::new())).unwrap();
        let text = "测试 👋 e\u{301}";
        send.send(message(text.into())).unwrap();
        for _ in 0..MAX_BATCH {
            let long = "a".repeat(MAX_TEXT_BYTES - 1) + "🌅";
            send.send(message(long)).unwrap();
        }
        drop(send);
        let mut seen = VecDeque::new();
        let first = collect(&recv, None, &mut seen).items;
        assert_eq!(first.len(), MAX_BATCH);
        assert_eq!(first[0].text, text);
        assert_eq!(first[0].placement, "bottom");
        assert_eq!(first[0].color as u32, 0xffaabbcc);
        assert_eq!(first[1].text.len(), MAX_TEXT_BYTES - 1);
        assert_eq!(collect(&recv, None, &mut seen).items.len(), 1);
        assert!(collect(&recv, None, &mut seen).items.is_empty());
    }
}

#[derive(Default)]
struct Collected {
    decorations: Vec<ChatDecoration>,
    images: Vec<ChatImage>,
    image_bytes: usize,
    items: Vec<ChatItem>,
    rows: Vec<ChatDetail>,
}

fn argb(color: u32) -> i32 {
    (0xff00_0000 | color) as i32
}

impl Collected {
    fn decorate(&mut self, text: &str, emotes: simple_live_chat::Emotes) {
        if emotes.images.is_none() && !emotes.blockable {
            return;
        }
        let mut spans = Vec::new();
        let mut cursor = 0;
        let mut utf16 = 0;
        for image in emotes.images.as_deref().unwrap_or_default() {
            let range = &image.range;
            let Some(gap) = text.get(cursor..range.start) else {
                continue;
            };
            let Some(token) = text.get(range.clone()) else {
                continue;
            };
            let id = image.id as i64;
            let index = if let Some(index) = self.images.iter().position(|other| other.id == id) {
                index
            } else {
                if self.image_bytes + image.rgba.len() > 512 * 1024 {
                    continue;
                }
                self.image_bytes += image.rgba.len();
                self.images.push(ChatImage {
                    id,
                    width: image.width as i32,
                    height: image.height as i32,
                    rgba: image.rgba.to_vec(),
                });
                self.images.len() - 1
            };
            let start = utf16 + gap.encode_utf16().count();
            utf16 = start + token.encode_utf16().count();
            cursor = range.end;
            spans.push(ChatImageSpan {
                start_utf16: start as i32,
                end_utf16: utf16 as i32,
                image: index as i32,
            });
        }
        self.decorations.push(ChatDecoration {
            index: self.items.len() as i32,
            blockable: emotes.blockable,
            spans,
        });
    }

    fn push(
        &mut self,
        message: Message,
        list: Option<&ListFilter>,
        seen: &mut VecDeque<u64>,
    ) -> bool {
        match message {
            Message::Popularity(_) => return false,
            Message::Danmaku {
                emotes,
                user,
                mut text,
                color,
                placement,
            } => {
                text.truncate(text.floor_char_boundary(MAX_TEXT_BYTES));
                if text.trim().is_empty() {
                    return false;
                }
                if list.is_some_and(|l| l.config.messages && l.allows(&text)) {
                    self.rows.push(ChatDetail::Message {
                        index: self.items.len() as i32,
                        user,
                    });
                }
                self.decorate(&text, emotes);
                self.items.push(ChatItem {
                    text,
                    color: argb(color),
                    placement: match placement {
                        Placement::Scroll => "scroll",
                        Placement::Top => "top",
                        Placement::Bottom => "bottom",
                    }
                    .into(),
                });
            }
            Message::Pinned(card) => {
                if !list.is_some_and(|l| l.config.super_chats && l.allows(&card.text)) {
                    return false;
                }
                // 站点已按 ID 去重。正文到达后必须允许同一 ID 再次投递。
                self.rows.push(ChatDetail::Pinned {
                    message_id: card.id,
                    user: card.user,
                    text: card.text,
                    price_label: card.amount.price_label(),
                    display_from: card.display_from as i64,
                    end_time: card.end_time.map(|end| end as i64),
                    color: argb(card.color),
                    bottom_color: argb(card.bottom_color),
                    placeholder: card.placeholder,
                });
            }
            Message::SuperChat {
                id,
                user,
                mut text,
                price,
                start_time,
                end_time,
                color,
                bottom_color,
                ..
            } => {
                text.truncate(text.floor_char_boundary(MAX_TEXT_BYTES));
                if text.trim().is_empty()
                    || !list.is_some_and(|l| l.config.super_chats && l.allows(&text))
                {
                    return false;
                }
                let Ok(price) = price.try_into() else {
                    return false;
                };
                if let Some(id) = id {
                    if seen.contains(&id) {
                        return false;
                    }
                    if seen.len() >= 256 {
                        seen.pop_front();
                    }
                    seen.push_back(id);
                }
                self.rows.push(ChatDetail::SuperChat {
                    message_id: id.map(|id| id.to_string()),
                    user,
                    text,
                    price,
                    start_time: start_time as i64,
                    end_time: end_time as i64,
                    color: argb(color),
                    bottom_color: argb(bottom_color),
                });
            }
        }
        true
    }
}

/// 首条到达后短窗口收集。空队列立即返回，由外层同时等待消息和状态。
fn collect(
    messages: &mpsc::Receiver<Message>,
    list: Option<&ListFilter>,
    seen: &mut VecDeque<u64>,
) -> Collected {
    let mut output = Collected::default();
    if !messages
        .try_iter()
        .any(|message| output.push(message, list, seen))
    {
        return output;
    }
    let mut count = 1;
    let deadline = Instant::now() + Duration::from_millis(16);
    while count < MAX_BATCH && Instant::now() < deadline {
        let Ok(message) = messages.recv_timeout(deadline.saturating_duration_since(Instant::now()))
        else {
            break;
        };
        count += usize::from(output.push(message, list, seen));
    }
    output
}

#[uniffi::export]
impl ChatReader {
    pub fn android_douyu(&self) -> Option<Arc<AndroidDouyu>> {
        self.douyu.clone()
    }

    pub fn next_batch(&self) -> Result<ChatBatch, LiveError> {
        Ok(self.read(false)?.update.batch)
    }

    /// 与 next_batch 二选一。只在重连状态变化时允许空批次，无消息时不轮询。
    pub fn next_update(&self) -> Result<ChatUpdate, LiveError> {
        Ok(self.read(true)?.update)
    }

    /// 与 next_update 共用队列和取消机制，图片索引只在返回的批次内有效。
    pub fn next_rich_update(&self) -> Result<RichChatUpdate, LiveError> {
        self.read(true)
    }

    /// 与阻塞接收锁独立。只替换规则快照，旧的监听器注册不能覆盖新配置。
    pub fn configure_list(&self, config: ChatListConfig) {
        if let Ok(mut current) = self.list.lock()
            && config.revision > current.as_ref().map_or(0, |filter| filter.config.revision)
        {
            *current = Some(Arc::new(ListFilter {
                config,
                engine: OnceLock::new(),
            }));
        }
    }

    /// 独立于接收锁，工作线程退出后 recv 被生产端关闭唤醒。
    pub fn cancel(&self) {
        if let Ok(mut subscription) = self.subscription.lock() {
            subscription.take();
        }
    }
}
