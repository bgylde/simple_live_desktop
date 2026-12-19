//! SyncVM 的匿名 SignalR JSON 子集。只接受调用方指定的服务地址。
//! 传输层不访问用户数据库，收到内容后由 UI 决定是否预览及合并。
//! 协议见 dotnet/aspnetcore 的 src/SignalR/docs/specs/{TransportProtocols,HubProtocol}.md。
use anyhow::{Result, anyhow, ensure};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use simple_live_exchange::{List, decode_keywords, valid_room_item};
use std::{
    hash::{BuildHasher, RandomState},
    sync::mpsc::{self, Receiver, SyncSender, TryRecvError},
    time::Duration,
};
use tokio::{
    net::TcpStream,
    sync::{mpsc as queue, oneshot},
    time::{Instant, sleep_until, timeout},
};
use tokio_tungstenite::{
    Connector, MaybeTlsStream, WebSocketStream, connect_async_tls_with_config,
    tungstenite::{Message, protocol::WebSocketConfig},
};
use url::Url;

#[cfg(all(test, windows))]
mod aspnet;

const DATA_LIMIT: usize = 256 * 1024;
const WIRE_LIMIT: usize = 1024 * 1024;
// ASP.NET Core 默认 MaximumReceiveMessageSize 约束客户端发往 Hub 的完整记录。
// negotiate 不返回此限制。服务推送仍适用上面的独立入站限制。
const INVOCATION_LIMIT: usize = 32 * 1024;
const OVERSIZE: &str = "同步消息编码后超过 32 KiB，未发送。请改用文件或 WebDAV";
const EVENT_CAPACITY: usize = 8;
// 进房时为 Connected、Users 与可能的 Closed 留出位置。
const EARLY_LIMIT: usize = EVENT_CAPACITY - 3;
const BACKLOG: &str = "同步事件积压，连接已关闭";
const CALL_LIMIT: Duration = Duration::from_secs(10);
const IDLE_LIMIT: Duration = Duration::from_secs(35);
pub const ROOM_LIMIT: Duration = Duration::from_secs(600);
#[cfg(not(test))]
const HEARTBEAT: Duration = Duration::from_secs(15);
#[cfg(test)]
const HEARTBEAT: Duration = Duration::from_millis(120);
const RS: char = '\u{1e}';
const PROTOCOL: &str = "同步服务响应格式无效";
const ADDRESS: &str = "请输入不带账号、参数或片段的 HTTPS 同步地址";
const DISCONNECTED: &str = "同步连接已断开";
const INVALID_DATA: &str = "交换内容为空、格式错误或超过大小限制";
type Wire<T> = std::result::Result<T, &'static str>;

/// 无 Debug 实现，避免打印房间号或交换内容。失败消息只使用本地常量。
pub enum Event {
    Connected {
        room_id: String,
        creator: bool,
    },
    Users(usize),
    /// overlay 是发送方的意图，不能代替接收方确认。
    Incoming {
        list: List,
        overlay: bool,
        data: Vec<u8>,
    },
    Sent {
        list: List,
    },
    Failed(&'static str),
    Closed(&'static str),
}

struct SendData {
    revision: u64,
    list: List,
    overlay: bool,
    data: Vec<u8>,
}

/// 本次连接的匿名显示数据。服务端的原始标识和用户自定义字符串不进入 UI。
pub struct Participant {
    pub short_id: String,
    pub app: &'static str,
    pub version: Option<String>,
    pub is_creator: bool,
    pub is_current: bool,
}

struct Notice {
    revision: u64,
    event: Event,
    participants: Vec<Participant>,
}

pub struct Hub {
    cancel: Option<oneshot::Sender<()>>,
    send: queue::Sender<SendData>,
    events: Receiver<Notice>,
    participants: Vec<Participant>,
    observed: u64,
    ended: bool,
}

impl Hub {
    /// None 表示创建，Some 表示加入。网络和计时在独立线程进行，调用方轮询事件。
    pub fn connect(url: &str, room: Option<&str>) -> Result<Self> {
        let url = endpoint(url).map_err(anyhow::Error::msg)?;
        let room = room
            .map(room_code)
            .transpose()
            .map_err(anyhow::Error::msg)?;
        let (tx, events) = mpsc::sync_channel(EVENT_CAPACITY);
        let (send, incoming) = queue::channel(1);
        let (cancel, stop) = oneshot::channel();
        std::thread::Builder::new()
            .name("simple_live_sync".into())
            .spawn(move || {
                let mut out = Feed { tx, revision: 0 };
                let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    let _ = out.emit(Event::Closed("无法初始化同步服务"));
                    return;
                };
                let reason = rt.block_on(async {
                    tokio::select! {
                        biased;
                        _ = stop => DISCONNECTED,
                        reason = run(url, room, incoming, &mut out) => reason.err().unwrap_or(DISCONNECTED),
                    }
                });
                // 事件积压时不能阻塞关闭。接收端排空后从断开的通道获得最终状态。
                let _ = out.emit(Event::Closed(reason));
                rt.shutdown_timeout(Duration::from_millis(50));
            })
            .map_err(|_| anyhow!("无法启动同步线程"))?;
        Ok(Self {
            cancel: Some(cancel),
            send,
            events,
            participants: Vec::new(),
            observed: 0,
            ended: false,
        })
    }

    /// 只接受显式提交的 UWP 交换数组。后台校验含转义和分隔符的 32 KiB 整条调用。
    /// 发送结果以 Sent / Failed / Closed 事件为准。
    pub fn send(&self, list: List, overlay: bool, data: Vec<u8>) -> Result<()> {
        ensure!(self.observed != 0 && !self.ended, "请先连接同步房间");
        ensure!(
            (2..=DATA_LIMIT).contains(&data.len()),
            "交换内容需在 256 KiB 以内"
        );
        self.send
            .try_send(SendData {
                revision: self.observed,
                list,
                overlay,
                data,
            })
            .map_err(|_| anyhow!("同步连接已结束或正在发送"))
    }

    /// 与最后一次取出的 Users 事件对应，不提前展示尚在队列里的新接收方。
    pub fn participants(&self) -> &[Participant] {
        &self.participants
    }

    pub fn poll(&mut self) -> Option<Event> {
        if self.ended {
            return None;
        }
        let Notice {
            revision,
            event,
            participants,
        } = match self.events.try_recv() {
            Ok(event) => event,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Notice {
                revision: 0,
                event: Event::Closed("同步线程已退出或事件积压"),
                participants: vec![],
            },
        };
        // 只认可调用方实际上已取走的成员快照，队列里的新成员尚未被确认。
        if matches!(event, Event::Users(_)) {
            self.observed = revision;
            self.participants = participants;
        }
        self.ended = matches!(event, Event::Closed(_));
        if self.ended {
            self.participants.clear();
        }
        Some(event)
    }
}

impl Drop for Hub {
    fn drop(&mut self) {
        if let Some(stop) = self.cancel.take() {
            let _ = stop.send(());
        }
    }
}

fn endpoint(raw: &str) -> Wire<Url> {
    if raw.len() > 2048
        || raw.contains(['\\', '?', '#'])
        || raw.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(ADDRESS);
    }
    let (_, rest) = raw.split_once("://").ok_or(ADDRESS)?;
    let authority = rest.split('/').next().ok_or(ADDRESS)?;
    let url = Url::parse(raw).map_err(|_| ADDRESS)?;
    if authority.is_empty()
        || authority.contains('@')
        || !url.username().is_empty()
        || url.password().is_some()
        || !url.has_host()
        || url.port() == Some(0)
    {
        return Err(ADDRESS);
    }
    #[cfg(test)]
    if url.scheme() == "http" && matches!(url.host(), Some(url::Host::Ipv4(ip)) if ip.is_loopback())
    {
        return Ok(url);
    }
    (url.scheme() == "https").then_some(url).ok_or(ADDRESS)
}

fn room_code(room: &str) -> Wire<String> {
    if !(1..=32).contains(&room.len())
        || !room
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
    {
        return Err("同步房间号无效");
    }
    Ok(room.to_ascii_uppercase())
}

// 除了帧大小，再限制可展开为 Value 的结构数量。字符串中的逗号、括号和转义不计入。
// 实际的语法、UTF-8 和嵌套深度校验仍由 serde_json 负责。
fn decode(bytes: &[u8], mut budget: usize) -> Wire<Value> {
    let mut quoted = false;
    let mut input = bytes.iter();
    while let Some(b) = input.next() {
        match b {
            b'\\' if quoted => {
                input.next();
            }
            b'"' => quoted = !quoted,
            b'[' | b'{' | b',' if !quoted => {
                budget = budget.checked_sub(1).ok_or(PROTOCOL)?;
            }
            _ => (),
        }
    }
    serde_json::from_slice(bytes).map_err(|_| PROTOCOL)
}

// 仅允许六个交换字段。拒绝未知字段，防止账号、凭据和其他状态借道同步。
fn content(bytes: &[u8], list: List) -> Wire<String> {
    if !(2..=DATA_LIMIT).contains(&bytes.len()) {
        return Err(INVALID_DATA);
    }
    if list == List::Keywords {
        let parsed = decode_keywords(bytes)
            .filter(|data| !data.words.is_empty())
            .ok_or(INVALID_DATA)?;
        return serde_json::to_string(&parsed.words).map_err(|_| INVALID_DATA);
    }
    let mut array = decode(bytes, 32_768).map_err(|_| INVALID_DATA)?;
    let rows = array.as_array_mut().ok_or(INVALID_DATA)?;
    if rows.is_empty() || rows.len() > 4096 {
        return Err(INVALID_DATA);
    }
    for row in rows {
        if !valid_room_item(row, list) {
            return Err(INVALID_DATA);
        }
        if let Some(avatar) = row["face"].as_str() {
            // 头像中可能含临时访问参数。不传用户信息、查询串或片段。
            let clean = avatar.split(['?', '#']).next().unwrap_or_default();
            let safe = clean.len() <= 2048
                && !clean.contains('\\')
                && !clean.chars().any(char::is_control)
                && Url::parse(clean).is_ok_and(|url| {
                    matches!(url.scheme(), "http" | "https")
                        && url.username().is_empty()
                        && url.password().is_none()
                });
            row["face"] = if safe {
                clean.to_owned().into()
            } else {
                "".into()
            };
        }
    }
    let data = array.to_string();
    (data.len() <= DATA_LIMIT)
        .then_some(data)
        .ok_or(INVALID_DATA)
}

fn tls_config() -> Wire<rustls::ClientConfig> {
    let roots = rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    // 全工作区可能合并 native-tls 特性。协商与升级显式共用同一套证书和主机名验证。
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    Ok(rustls::ClientConfig::builder_with_provider(provider.into())
        .with_safe_default_protocol_versions()
        .map_err(|_| "无法启用 TLS")?
        .with_root_certificates(roots)
        .with_no_client_auth())
}

fn websocket_url(mut endpoint: Url, reply: &Value) -> Wire<Url> {
    if ["url", "accessToken", "error"]
        .iter()
        .any(|key| reply.get(key).is_some())
    {
        return Err("不接受同步服务重定向或账号授权");
    }
    let websocket = reply["availableTransports"]
        .as_array()
        .is_some_and(|available| {
            available.iter().any(|item| {
                item["transport"] == "WebSockets"
                    && item["transferFormats"]
                        .as_array()
                        .is_some_and(|modes| modes.iter().any(|mode| mode == "Text"))
            })
        });
    if !websocket {
        return Err("同步服务不支持 WebSocket 文本传输");
    }
    let key = match reply.get("negotiateVersion") {
        None => "connectionId",
        Some(version) if version == 0 => "connectionId",
        Some(version) if version == 1 => "connectionToken",
        _ => return Err(PROTOCOL),
    };
    let token = reply[key].as_str().ok_or(PROTOCOL)?;
    if !(1..=512).contains(&token.len()) || token.chars().any(char::is_control) {
        return Err(PROTOCOL);
    }
    let scheme = if endpoint.scheme() == "https" {
        "wss"
    } else {
        "ws"
    };
    endpoint.set_scheme(scheme).map_err(|_| PROTOCOL)?;
    endpoint.query_pairs_mut().append_pair("id", token);
    Ok(endpoint)
}

async fn negotiate(base: Url, tls: rustls::ClientConfig) -> Wire<(Url, PeerMask)> {
    const ERROR: &str = "同步服务协商失败，请检查地址与证书";
    let mut target = base.clone();
    target
        .path_segments_mut()
        .map_err(|_| ADDRESS)?
        .pop_if_empty()
        .push("negotiate");
    target.set_query(Some("negotiateVersion=1"));
    let client = reqwest::Client::builder()
        .use_preconfigured_tls(tls)
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .timeout(CALL_LIMIT)
        .build()
        .map_err(|_| ERROR)?;
    let mut response = client
        .post(target)
        .body("")
        .send()
        .await
        .map_err(|_| ERROR)?;
    if response.status() != reqwest::StatusCode::OK {
        return Err(ERROR);
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| ERROR)? {
        if body.len() + chunk.len() > 16 * 1024 {
            return Err(PROTOCOL);
        }
        body.extend_from_slice(&chunk);
    }
    let reply = decode(&body, 256)?;
    Ok((websocket_url(base, &reply)?, PeerMask::new(&reply)))
}

struct Socket {
    connection: WebSocketStream<MaybeTlsStream<TcpStream>>,
    buffer: String,
    peers: PeerMask,
}

impl Socket {
    async fn open(url: Url) -> Wire<Self> {
        let tls = tls_config()?;
        let (ws, peers) = negotiate(url, tls.clone()).await?;
        let config = WebSocketConfig::default()
            .read_buffer_size(8192)
            .write_buffer_size(8192)
            .max_frame_size(Some(WIRE_LIMIT))
            .max_message_size(Some(WIRE_LIMIT))
            .max_write_buffer_size(WIRE_LIMIT + 16 * 1024);
        let (connection, _) = connect_async_tls_with_config(
            ws.as_str(),
            Some(config),
            true,
            Some(Connector::Rustls(tls.into())),
        )
        .await
        .map_err(|_| "同步 WebSocket 连接失败")?;
        let mut socket = Self {
            connection,
            buffer: String::new(),
            peers,
        };
        socket.write(json!({"protocol":"json","version":1})).await?;
        let reply = socket.read().await?;
        if !reply.is_object() || reply.get("error").is_some() || reply.get("type").is_some() {
            return Err("同步协议握手失败");
        }
        Ok(socket)
    }

    fn encode(value: Value) -> Wire<Message> {
        let mut encoded = value.to_string();
        encoded.push(RS);
        if encoded.len() > WIRE_LIMIT {
            return Err(INVALID_DATA);
        }
        Ok(Message::Text(encoded.into()))
    }

    async fn write(&mut self, value: Value) -> Wire<()> {
        self.transmit(Self::encode(value)?).await
    }

    async fn transmit(&mut self, message: Message) -> Wire<()> {
        timeout(Duration::from_secs(5), self.connection.send(message))
            .await
            .map_err(|_| "同步发送超时")?
            .map_err(|_| DISCONNECTED)
    }

    // SignalR 用 RS 分隔记录。握手、通知、Completion 可以合在一个帧内，也允许跨帧。
    async fn read(&mut self) -> Wire<Value> {
        let mut offset = 0;
        loop {
            if let Some(index) = self.buffer[offset..].find(RS) {
                let end = offset + index;
                let row = decode(&self.buffer.as_bytes()[..end], 4096)?;
                self.buffer.drain(..=end);
                return Ok(row);
            }
            offset = self.buffer.len();
            let frame = self
                .connection
                .next()
                .await
                .ok_or(DISCONNECTED)?
                .map_err(|_| DISCONNECTED)?;
            match frame {
                Message::Text(text) => {
                    if self.buffer.len() + text.len() > WIRE_LIMIT
                        || text.bytes().filter(|c| *c == RS as u8).take(33).count() > 32
                    {
                        return Err(PROTOCOL);
                    }
                    self.buffer.push_str(&text);
                }
                Message::Ping(_) => self.connection.flush().await.map_err(|_| DISCONNECTED)?,
                Message::Pong(_) => (),
                Message::Close(_) => return Err(DISCONNECTED),
                _ => return Err(PROTOCOL),
            }
        }
    }

    fn invocation(id: &str, target: &str, arguments: Value) -> Wire<Message> {
        Self::encode(json!({"type":1, "invocationId":id, "target":target, "arguments":arguments}))
    }
}

struct Feed {
    tx: SyncSender<Notice>,
    revision: u64,
}

impl Feed {
    fn emit(&mut self, event: Event) -> Wire<()> {
        self.push(event, vec![])
    }

    fn users(&mut self, participants: Vec<Participant>) -> Wire<()> {
        self.push(Event::Users(participants.len()), participants)
    }

    fn push(&mut self, event: Event, participants: Vec<Participant>) -> Wire<()> {
        // 即使人数相同，更新也可能意味着收件人已经变更。
        if matches!(event, Event::Users(_)) {
            self.revision = self.revision.checked_add(1).ok_or(PROTOCOL)?;
        }
        self.tx
            .try_send(Notice {
                revision: self.revision,
                event,
                participants,
            })
            .map_err(|_| BACKLOG)
    }
}

fn completion<'a>(record: &'a Value, id: &str) -> Wire<Option<&'a Value>> {
    if record["invocationId"] != id {
        return Err(PROTOCOL);
    }
    let result = &record["result"];
    if record.get("error").is_some() {
        return Ok(None);
    }
    match result
        .get("isSuccess")
        .or_else(|| result.get("IsSuccess"))
        .and_then(Value::as_bool)
    {
        Some(true) => Ok(Some(result.get("data").unwrap_or(&result["Data"]))),
        Some(false) => Ok(None),
        None => Err(PROTOCOL),
    }
}

// 每次协商使用独立随机种子。短码只用于区分本次房间中的设备，不是认证依据。
#[derive(Default)]
struct PeerMask {
    salt: RandomState,
    local: Option<u64>,
}

impl PeerMask {
    fn new(reply: &Value) -> Self {
        let mut mask = Self::default();
        mask.local = mask.id(reply);
        mask
    }

    fn id(&self, peer: &Value) -> Option<u64> {
        let id = peer
            .get("connectionId")
            .unwrap_or(&peer["ConnectionId"])
            .as_str()?;
        (1..=512)
            .contains(&id.len())
            .then(|| self.salt.hash_one(id))
    }

    fn participants(&self, args: &Value) -> Wire<Vec<Participant>> {
        let users = args[0].as_array().ok_or(PROTOCOL)?;
        if users.len() > 128 || !users.iter().all(Value::is_object) {
            return Err(PROTOCOL);
        }
        Ok(users
            .iter()
            .enumerate()
            .map(|(index, peer)| {
                let id = self.id(peer);
                let app = match peer.get("app").unwrap_or(&peer["App"]).as_str() {
                    Some("聚合直播" | "AllLive") => "聚合直播",
                    Some("AllLive Rust") => "AllLive Rust",
                    Some("simple_live_desktop") => "simple_live_desktop",
                    Some("Simple Live" | "SimpleLive" | "simple_live") => "Simple Live",
                    _ => "其他设备",
                };
                let version = peer
                    .get("version")
                    .unwrap_or(&peer["Version"])
                    .as_str()
                    .filter(|v| app != "其他设备" && valid_version(v))
                    .map(str::to_owned);
                Participant {
                    short_id: id.map_or_else(
                        || format!("设备 {:02}", index + 1),
                        |digest| format!("{:08X}", digest as u32),
                    ),
                    app,
                    version,
                    is_creator: peer
                        .get("isCreator")
                        .unwrap_or(&peer["IsCreator"])
                        .as_bool()
                        .unwrap_or(false),
                    is_current: id.is_some() && id == self.local,
                }
            })
            .collect())
    }
}

fn valid_version(version: &str) -> bool {
    let mut parts = version.split('.');
    version.len() <= 17
        && (2..=3).contains(&parts.clone().count())
        && parts.all(|v| (1..=5).contains(&v.len()) && v.bytes().all(|c| c.is_ascii_digit()))
}

async fn enter(url: Url, room: Option<String>, out: &mut Feed) -> Wire<(Socket, String, usize)> {
    let mut socket = Socket::open(url).await?;
    let app = "simple_live_desktop";
    let platform = std::env::consts::OS;
    let version = env!("CARGO_PKG_VERSION");
    let creator = room.is_none();
    let request = if let Some(code) = &room {
        Socket::invocation("1", "JoinRoom", json!([code, app, platform, version]))?
    } else {
        Socket::invocation("1", "CreateRoom", json!([app, platform, version]))?
    };
    socket.transmit(request).await?;
    let mut roster = vec![Participant {
        short_id: "设备 01".into(),
        app,
        version: Some(version.to_owned()),
        is_current: true,
        is_creator: creator,
    }];
    // SyncVM 在调用 JoinRoom 之前就注册监听。服务端加入分组和方法返回之间，
    // 另一设备可能已推送列表。只暂存校验过的业务事件，入房失败或取消时直接丢弃。
    let mut early = Vec::new();
    loop {
        let record = socket.read().await?;
        match record["type"].as_u64() {
            Some(6) => (),
            Some(7) => return Err(DISCONNECTED),
            Some(1) => match record["target"].as_str() {
                Some("onUserUpdated") => {
                    roster = socket.peers.participants(&record["arguments"])?
                }
                Some("onRoomDestroyed") => return Err("同步房间已关闭"),
                Some(target) => {
                    if let Some(event) = transfer(target, &record["arguments"])? {
                        if early.len() >= EARLY_LIMIT {
                            return Err(BACKLOG);
                        }
                        early.push(event);
                    }
                }
                None => return Err(PROTOCOL),
            },
            Some(3) => {
                let data = completion(&record, "1")?.ok_or("创建或加入同步房间失败")?;
                let code = match room {
                    Some(code) => code,
                    None => room_code(data.as_str().ok_or(PROTOCOL)?)?,
                };
                out.emit(Event::Connected {
                    room_id: code.clone(),
                    creator,
                })?;
                let users = roster.len();
                out.users(roster)?;
                for event in early {
                    out.emit(event)?;
                }
                return Ok((socket, code, users));
            }
            _ => return Err(PROTOCOL),
        }
    }
}

fn transfer(target: &str, args: &Value) -> Wire<Option<Event>> {
    let list = match target {
        "onFavoriteReceived" => List::Favorites,
        "onHistoryReceived" => List::History,
        "onShieldWordReceived" => List::Keywords,
        // 包括旧端账号在内的其他通知一概丢弃，不入队、不记录。
        _ => return Ok(None),
    };
    let overlay = args[0].as_bool().ok_or(PROTOCOL)?;
    let bytes = args[1].as_str().ok_or(PROTOCOL)?.as_bytes();
    Ok(Some(match content(bytes, list) {
        Ok(text) => Event::Incoming {
            list,
            overlay,
            data: text.into_bytes(),
        },
        Err(e) => Event::Failed(e),
    }))
}

fn notification(record: &Value, peers: &PeerMask, users: &mut usize, out: &mut Feed) -> Wire<()> {
    let args = &record["arguments"];
    match record["target"].as_str().ok_or(PROTOCOL)? {
        "onUserUpdated" => {
            let roster = peers.participants(args)?;
            *users = roster.len();
            out.users(roster)
        }
        "onRoomDestroyed" => Err("同步房间已关闭"),
        target => transfer(target, args)?.map_or(Ok(()), |event| out.emit(event)),
    }
}

struct Pending {
    id: String,
    list: List,
    deadline: Instant,
}

struct Prepared {
    revision: u64,
    message: Message,
    call: Pending,
}

const MEMBERS_CHANGED: &str = "房间成员已变更，请重新确认";

async fn run(
    url: Url,
    room: Option<String>,
    mut incoming: queue::Receiver<SendData>,
    out: &mut Feed,
) -> Wire<()> {
    let creator = room.is_none();
    let (mut socket, room_id, mut users) = timeout(CALL_LIMIT, enter(url, room, out))
        .await
        .map_err(|_| "连接同步服务超时")??;
    let expires = Instant::now() + ROOM_LIMIT;
    let mut idle = Instant::now() + IDLE_LIMIT;
    let mut ping = Instant::now() + HEARTBEAT;
    let mut next_id = 2u64;
    let mut pending: Option<Pending> = None;
    let mut prepared: Option<Prepared> = None;
    loop {
        let mut deadline = if creator { idle.min(expires) } else { idle };
        if let Some(call) = pending
            .as_ref()
            .or_else(|| prepared.as_ref().map(|p| &p.call))
        {
            deadline = deadline.min(call.deadline);
        }
        tokio::select! {
            biased;
            _ = sleep_until(deadline) => {
                return Err(if deadline == expires && creator {"同步房间已到期"}
                    else if deadline == idle {"同步服务响应超时"} else {"同步发送确认超时"});
            }
            _ = sleep_until(ping) => {
                socket.write(json!({"type":6})).await?;
                ping = Instant::now() + HEARTBEAT;
            }
            // 优先处理已经到达的成员变更与销毁通知，再考虑发送。
            received = socket.read() => {
                let record = received?;
                idle = Instant::now() + IDLE_LIMIT;
                match record["type"].as_u64() {
                    Some(1) => notification(&record, &socket.peers, &mut users, out)?,
                    Some(3) => {
                        let sent = pending.take().ok_or(PROTOCOL)?;
                        if completion(&record, &sent.id)?.is_some() {
                            out.emit(Event::Sent{list:sent.list})?;
                        } else {
                            out.emit(Event::Failed("服务器拒绝本次同步"))?;
                        }
                    }
                    Some(6) => (),
                    Some(7) => return Err(DISCONNECTED),
                    _ => return Err(PROTOCOL),
                }
            }
            // 成员更新、销毁通知可跨帧。缓冲区还有半条消息时等后续字节或超时，
            // 不轮询 ready。select 先判条件再 poll，read 也可能在本轮刚写入半条。
            _ = std::future::ready(()), if prepared.is_some() && socket.buffer.is_empty() => {
                if !socket.buffer.is_empty() {
                    continue;
                }
                let request = prepared.take().ok_or(PROTOCOL)?;
                if incoming.is_closed() {
                    return Ok(());
                }
                if request.revision != out.revision {
                    out.emit(Event::Failed(MEMBERS_CHANGED))?;
                    continue;
                }
                socket.transmit(request.message).await?;
                next_id += 1;
                pending = Some(request.call);
            }
            command = incoming.recv(), if prepared.is_none() => {
                let Some(command) = command else { return Ok(()); };
                if command.revision != out.revision {
                    out.emit(Event::Failed(MEMBERS_CHANGED))?;
                    continue;
                }
                if pending.is_some() || users < 2 {
                    out.emit(Event::Failed(if users < 2 {"没有其他设备在线"} else {"上一次发送尚未结束"}))?;
                    continue;
                }
                let data = match content(&command.data, command.list) {
                    Ok(data) => data,
                    Err(error) => {
                        out.emit(Event::Failed(error))?;
                        continue;
                    }
                };
                let method = match command.list {
                    List::Favorites => "SendFavorite",
                    List::History => "SendHistory",
                    List::Keywords => "SendShieldWord",
                };
                let id = next_id.to_string();
                let message = Socket::invocation(&id, method, json!([room_id, command.overlay, data]))?;
                // UWP 每条消息分别应用 overlay，拆包会导致覆盖或部分写入。
                if message.len() > INVOCATION_LIMIT {
                    out.emit(Event::Failed(OVERSIZE))?;
                    continue;
                }
                prepared = Some(Prepared {
                    revision: command.revision,
                    message,
                    call: Pending {id, list:command.list, deadline:Instant::now()+CALL_LIMIT},
                });
                // 编码期间可能有新消息到达，回到接收循环核对最新版本，避免使用陈旧确认。
                tokio::task::yield_now().await;
            }
        }
    }
}

#[cfg(test)]
mod tests;
