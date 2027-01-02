//! 仅请求公开的访客握手参数，连接返回的官方弹幕主机。没有聊天发送接口。
use crate::{
    Error, Events, State, douyin, douyu, huya,
    protocol::{self, Decoder},
};
use futures_util::{SinkExt, StreamExt};
use reqwest::{Client, redirect, retry};
use serde_json::Value;
#[cfg(test)]
use serde_json::json;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::{
    net::TcpStream,
    runtime::Builder,
    sync::oneshot,
    time::{Instant, sleep, sleep_until, timeout},
};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, client_async_tls_with_config,
    tungstenite::{self, Message, client::IntoClientRequest, protocol::WebSocketConfig},
};

pub(super) mod host;
mod pinned;
use pinned::Recovery;
#[cfg(test)]
mod host_tests;

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
const OPEN: Duration = Duration::from_secs(8);
const HEARTBEAT: Duration = Duration::from_secs(30);
const RESPONSE: Duration = Duration::from_secs(5);
const MAX_RESPONSE: usize = 256 * 1024;
const NAV: &str = "https://api.bilibili.com/x/web-interface/nav";
const VISITOR: &str = "https://api.bilibili.com/x/frontend/finger/spi";
const INFO: &str = "https://api.live.bilibili.com/xlive/web-room/v1/index/getDanmuInfo";
const ORIGIN: &str = "https://live.bilibili.com";
const DOUYU: &str = "wss://danmuproxy.douyu.com:8506/";
const HUYA: &str = "wss://cdnws.api.huya.com/";

pub(super) enum Target {
    Bilibili(u64, Option<simple_live_sites::BiliChatAuth>),
    Huya(u64, Option<huya::Registration>),
    Douyu(u64),
    Douyin(douyin::Endpoint),
}

pub(super) enum Transport {
    Socket(Target),
    DouyinFetch(simple_live_sites::DouyinGuest),
    DouyuHost(u64, host::Channel),
}

enum Feed {
    Bilibili(Decoder),
    Push(Push),
}

enum Push {
    Huya,
    Douyu(u64),
    Douyin,
}

pub(super) fn run(transport: Transport, mut events: Events, cancel: oneshot::Receiver<()>) {
    let Ok(rt) = Builder::new_current_thread().enable_all().build() else {
        events.set_state(State::Failed(Error::Unavailable));
        return;
    };
    rt.block_on(until_cancelled(cancel, async {
        let (send, receive) = tokio::sync::mpsc::channel(crate::QUEUE);
        let source = crate::emotes::Source::new(&transport);
        events.renderer = Some(send);
        let connection = async {
            match transport {
                Transport::Socket(room) => reconnect(room, &events).await,
                Transport::DouyinFetch(guest) => douyin::follow(guest, &events).await,
                Transport::DouyuHost(id, wire) => {
                    let http = wire.recover.then(public_client).and_then(Result::ok);
                    wire.run(id, &events, Recovery::new(http)).await
                }
            }
        };
        let result = tokio::select! {
            result = connection => result,
            _ = crate::emotes::render(source, &events, receive) => Err(Error::Unavailable),
        };
        if let Err(error) = result {
            events.set_state(State::Failed(error));
        }
    }));
    // 丢弃连接及请求，不等待可能仍在系统 getaddrinfo 中的阻塞任务。
    rt.shutdown_background();
}

async fn until_cancelled(cancel: oneshot::Receiver<()>, task: impl Future<Output = ()>) {
    tokio::select! {
        biased;
        _ = cancel => {}
        _ = task => {}
    }
}

pub(super) fn public_client() -> Result<Client, Error> {
    Client::builder()
        .https_only(true)
        .no_proxy()
        .redirect(redirect::Policy::none())
        .retry(retry::never())
        .user_agent(concat!("simple_live_desktop/", env!("CARGO_PKG_VERSION")))
        .timeout(OPEN)
        .build()
        .map_err(|_| Error::Unavailable)
}

async fn reconnect(mut room: Target, events: &Events) -> Result<(), Error> {
    let http = public_client()?;
    let mut recovery = Recovery::new(Some(http.clone()));
    let mut attempts = 0;
    let mut bili_hosts = BiliHosts::default();
    // 抖音端点由站点层提供。首次尝试未见有效协议帧时不重复探测。
    let mut can_retry = !matches!(room, Target::Douyin(_));
    loop {
        let (error, stable) = match timeout(
            OPEN,
            connect(&http, &mut room, events, &mut bili_hosts, &mut recovery),
        )
        .await
        {
            Ok(Ok((mut ws, mut decoder))) => {
                can_retry = true;
                events.set_state(State::Connected);
                let mut activity = Activity::new();
                let error = match &mut decoder {
                    Feed::Bilibili(d) => listen(&mut ws, d, events, &mut activity).await,
                    Feed::Push(site) => {
                        listen_push(&mut ws, events, site, &mut activity, &mut recovery).await
                    }
                };
                (error, activity.stable)
            }
            Ok(Err(error)) => (error, false),
            Err(_) => (Error::Timeout, false),
        };
        recovery.disconnect();
        if !can_retry {
            return Err(error);
        }
        retry_push(events, &mut attempts, error, stable).await?;
    }
}

async fn retry_push(
    events: &Events,
    attempts: &mut usize,
    error: Error,
    stable: bool,
) -> Result<(), Error> {
    if stable {
        *attempts = 0;
    }
    let jitter = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos();
    let delay = backoff(error, *attempts, jitter).ok_or(error)?;
    *attempts += 1;
    events.set_state(State::Reconnecting);
    sleep(delay).await;
    Ok(())
}

// 注册后的静默超时可能超过 30 秒（斗鱼为 60 秒）。必须在稳定期后
// 仍收到有效平台回应才恢复重连预算，WebSocket Ping 或只写心跳不算。
struct Activity {
    stable_after: Instant,
    stable: bool,
}

impl Activity {
    fn new() -> Self {
        Self {
            stable_after: Instant::now() + Duration::from_secs(30),
            stable: false,
        }
    }

    fn received(&mut self, now: Instant) {
        self.stable |= now >= self.stable_after;
    }
}

pub(super) fn backoff(error: Error, attempts: usize, jitter: u32) -> Option<Duration> {
    if !matches!(error, Error::Timeout | Error::Network) {
        return None;
    }
    let ms = [500, 1000, 2000].get(attempts)?;
    Some(Duration::from_millis(*ms + u64::from(jitter % 51)))
}

pub(super) async fn request(http: &Client, url: &str) -> Result<Value, Error> {
    request_with_cookie(http, url, None).await
}

async fn request_with_cookie(
    http: &Client,
    url: &str,
    cookie: Option<reqwest::header::HeaderValue>,
) -> Result<Value, Error> {
    let mut req = http.get(url).header("Referer", ORIGIN);
    if let Some(mut cookie) = cookie {
        cookie.set_sensitive(true);
        req = req.header(reqwest::header::COOKIE, cookie);
    }
    let bytes = read_response(req, MAX_RESPONSE).await?;
    response(url, &bytes)
}

async fn read_response(req: reqwest::RequestBuilder, limit: usize) -> Result<Vec<u8>, Error> {
    let mut res = req.send().await.map_err(http_error)?;
    match res.status().as_u16() {
        200 => {}
        408 | 500 | 502..=504 => return Err(Error::Network),
        _ => return Err(Error::Denied),
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = res.chunk().await.map_err(http_error)? {
        if chunk.len() > limit - bytes.len() {
            return Err(Error::Protocol);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

pub(super) fn unix_time() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn response(url: &str, bytes: &[u8]) -> Result<Value, Error> {
    let obj: Value = serde_json::from_slice(bytes).map_err(|_| Error::Protocol)?;
    match obj["code"].as_i64() {
        Some(0) => {}
        // nav 在访客模式下仍会附公开的图片参数。
        Some(-101) if url == NAV => {}
        Some(_) => return Err(Error::Denied),
        None => return Err(Error::Protocol),
    }
    Ok(obj)
}

fn http_error(e: reqwest::Error) -> Error {
    if e.is_timeout() {
        Error::Timeout
    } else {
        Error::Network
    }
}

fn token(value: &Value) -> Result<&str, Error> {
    value
        .as_str()
        .filter(|v| !v.is_empty() && v.len() <= 4096 && !v.chars().any(char::is_control))
        .ok_or(Error::Protocol)
}

fn image_key(value: &Value) -> Result<&str, Error> {
    let file = token(value)?.rsplit('/').next().ok_or(Error::Protocol)?;
    let (stem, _) = file.split_once('.').ok_or(Error::Protocol)?;
    if stem.len() != 32 || !stem.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Error::Protocol);
    }
    Ok(stem)
}

fn info_url(nav: &Value, room: u64, unix: u64) -> Result<String, Error> {
    // 与 UWP GetWbiSign 一致。只处理固定的数字参数，按键排序，无用户查询串。
    const ORDER: [usize; 32] = [
        46, 47, 18, 2, 53, 8, 23, 32, 15, 50, 10, 31, 58, 3, 45, 35, 27, 43, 5, 49, 33, 9, 42, 19,
        29, 28, 14, 39, 12, 38, 41, 13,
    ];
    let images = &nav["data"]["wbi_img"];
    let parts = [
        image_key(&images["img_url"])?,
        image_key(&images["sub_url"])?,
    ]
    .concat();
    let key: String = ORDER
        .iter()
        .map(|&i| char::from(parts.as_bytes()[i]))
        .collect();
    let query = format!("id={room}&type=0&web_location=444.8&wts={unix}");
    let digest = md5::compute(format!("{query}{key}"));
    Ok(format!("{INFO}?{query}&w_rid={digest:x}"))
}

fn chat_host(value: &Value) -> Option<&str> {
    // 与 UWP 相同，只取官方域名。连接固定使用 WSS 443，忽略其他服务端口。
    let host = value["host"].as_str()?;
    let prefix = host.strip_suffix(".chat.bilibili.com")?;
    let valid = host.len() <= 253
        && prefix.split('.').all(|s| {
            (1..=63).contains(&s.len())
                && !s.starts_with('-')
                && !s.ends_with('-')
                && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        });
    valid.then_some(host)
}

// 仅在当前房间内记住最近试过的三个主机名，用于对本次合法候选排序。
// 重连时列表可能重排；地址和授权一律从新的握手响应取得。
#[derive(Default)]
struct BiliHosts {
    recent: Vec<String>,
    // 仅供同房匿名订阅对照旧的顺序。生产连接一律沿用 UWP 的末项优先。
    #[cfg(test)]
    prefer_first: bool,
}

impl BiliHosts {
    fn select<'a>(&self, list: &'a Value) -> Result<&'a str, Error> {
        let hosts = list
            .as_array()
            .ok_or(Error::Protocol)?
            .iter()
            .filter_map(chat_host);
        let rank = |host: &&str| {
            self.recent
                .iter()
                .position(|s| s.eq_ignore_ascii_case(host))
        };
        #[cfg(test)]
        if self.prefer_first {
            return hosts.min_by_key(rank).ok_or(Error::Protocol);
        }
        // 对齐 BiliBiliDanmaku.Start 的 host_list.Last()。先筛掉非法主机再选，
        // 同优先级从后往前取。重连仍优先未尝试的主机，其次最久未用的主机。
        hosts.rev().min_by_key(rank).ok_or(Error::Protocol)
    }

    fn record(&mut self, host: &str) {
        self.recent.retain(|s| !s.eq_ignore_ascii_case(host));
        if self.recent.len() == 3 {
            self.recent.remove(0);
        }
        self.recent.push(host.to_owned());
    }
}

async fn connect(
    http: &Client,
    target: &mut Target,
    events: &Events,
    bili_hosts: &mut BiliHosts,
    recovery: &mut Recovery,
) -> Result<(Socket, Feed), Error> {
    let (room, bili_auth) = match target {
        Target::Bilibili(id, auth) => (*id, auth.as_ref()),
        Target::Huya(id, first) => {
            // 首连无需再次下载房间页。旧频道只可消费一次，后续连接重新查询。
            let registration = match first.take() {
                Some(packet) => packet,
                None => huya::registration(*id).await?,
            };
            let mut ws = socket(HUYA, None).await?;
            open_huya(&mut ws, registration.packet).await?;
            recovery.huya(registration.presenter);
            return Ok((ws, Feed::Push(Push::Huya)));
        }
        Target::Douyu(id) => {
            let mut ws = socket(DOUYU, None).await?;
            open_douyu(&mut ws, *id, events, recovery).await?;
            return Ok((ws, Feed::Push(Push::Douyu(*id))));
        }
        Target::Douyin(endpoint) => {
            let mut ws = socket(endpoint.as_str(), Some("https://live.douyin.com")).await?;
            open_douyin(&mut ws, events).await?;
            return Ok((ws, Feed::Push(Push::Douyin)));
        }
    };
    connect_bilibili(
        http,
        room,
        bili_auth,
        events,
        bili_hosts,
        protocol::Wire::Current,
    )
    .await
}

async fn connect_bilibili(
    http: &Client,
    room: u64,
    auth: Option<&simple_live_sites::BiliChatAuth>,
    events: &Events,
    bili_hosts: &mut BiliHosts,
    wire: protocol::Wire,
) -> Result<(Socket, Feed), Error> {
    let cookie = auth.and_then(|a| a.header_value());
    let nav = request_with_cookie(http, NAV, cookie.clone()).await?;
    let unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Error::Unavailable)?
        .as_secs();
    let info_endpoint = info_url(&nav, room, unix)?;
    let (info, uid, buvid_opt) = match auth {
        Some(a) => match request_with_cookie(http, &info_endpoint, cookie).await {
            Ok(info) => (info, a.uid, a.buvid.clone()),
            Err(Error::Denied) => {
                // 凭据失效或被风控时回退一次匿名弹幕握手，保证不断流。
                (request(http, &info_endpoint).await?, 0, None)
            }
            Err(e) => return Err(e),
        },
        None => (request(http, &info_endpoint).await?, 0, None),
    };
    let data = &info["data"];
    let host = bili_hosts.select(&data["host_list"])?;
    let key = token(&data["token"])?;
    let buvid = match buvid_opt {
        Some(b) if !b.is_empty() => b,
        _ => {
            let visitor = request(http, VISITOR).await?;
            token(&visitor["data"]["b_3"])?.to_owned()
        }
    };
    bili_hosts.record(host);
    let mut ws = socket(&format!("wss://{host}/sub"), Some(ORIGIN)).await?;
    let bytes = wire.registration(room, uid, key, &buvid);
    ws.send(Message::Binary(bytes.into()))
        .await
        .map_err(ws_error)?;
    let mut decoder = Decoder::new(wire);
    while !decoder.authenticated {
        receive(&mut ws, &mut decoder, events).await?;
    }
    Ok((ws, Feed::Bilibili(decoder)))
}

fn socket_request(
    url: &str,
    origin: Option<&str>,
) -> Result<tungstenite::http::Request<()>, Error> {
    let mut req = url.into_client_request().map_err(|_| Error::Protocol)?;
    if req.uri().scheme_str() != Some("wss") {
        return Err(Error::Protocol);
    }
    if let Some(origin) = origin {
        req.headers_mut()
            .insert("Origin", origin.parse().map_err(|_| Error::Protocol)?);
    }
    Ok(req)
}

fn ws_config() -> WebSocketConfig {
    WebSocketConfig::default()
        .max_frame_size(Some(protocol::MAX_WIRE))
        .max_message_size(Some(protocol::MAX_WIRE))
        .read_buffer_size(16 * 1024)
        .write_buffer_size(4096)
        .max_write_buffer_size(64 * 1024)
}

async fn socket(url: &str, origin: Option<&str>) -> Result<Socket, Error> {
    let req = socket_request(url, origin)?;
    let host = req.uri().host().ok_or(Error::Protocol)?;
    let stream = TcpStream::connect((host, req.uri().port_u16().unwrap_or(443)))
        .await
        .map_err(|_| Error::Network)?;
    #[cfg(any(
        windows,
        target_os = "macos",
        all(target_os = "linux", not(target_env = "ohos"))
    ))]
    let connector = Some(chat_tls(host)?);
    #[cfg(not(any(
        windows,
        target_os = "macos",
        all(target_os = "linux", not(target_env = "ohos"))
    )))]
    let connector = None;
    // 单次 TLS 握手，校验证书链与主机名，不跟随 WebSocket 重定向。
    let (ws, _) = client_async_tls_with_config(req, stream, Some(ws_config()), connector)
        .await
        .map_err(ws_error)?;
    Ok(ws)
}

#[cfg(any(
    windows,
    target_os = "macos",
    all(target_os = "linux", not(target_env = "ohos"))
))]
fn chat_tls(host: &str) -> Result<tokio_tungstenite::Connector, Error> {
    use tokio_tungstenite::Connector;
    if host == "danmuproxy.douyu.com" {
        // 该端点在桌面平台协商到 TLS 1.2 RSA AES-GCM，rustls 不提供该密钥交换方式。
        // 使用系统证书和主机名验证，禁止回退到明文或更旧的 TLS 版本。
        let tls = native_tls::TlsConnector::builder()
            .min_protocol_version(Some(native_tls::Protocol::Tlsv12))
            .build()
            .map_err(|_| Error::Unavailable)?;
        return Ok(Connector::NativeTls(tls));
    }
    let roots = rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    #[expect(
        deprecated,
        reason = "与 reqwest 0.12 的 TLS 提供程序保持一致，ring 尚不支持后量子算法"
    )]
    let provider = rustls::crypto::ring::default_provider();
    let tls = rustls::ClientConfig::builder_with_provider(provider.into())
        .with_safe_default_protocol_versions()
        .map_err(|_| Error::Unavailable)?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(Connector::Rustls(tls.into()))
}

fn upgrade_error(code: u16) -> Error {
    match code {
        408 | 500 | 502..=504 => Error::Network,
        _ => Error::Denied,
    }
}

fn close_error(code: u16) -> Error {
    match code {
        1000 | 1008 | 4000..=4999 => Error::Denied,
        _ => Error::Network,
    }
}

fn ws_error(e: tungstenite::Error) -> Error {
    match e {
        tungstenite::Error::Http(response) => upgrade_error(response.status().as_u16()),
        tungstenite::Error::Io(err) if err.kind() == std::io::ErrorKind::InvalidData => {
            Error::Protocol
        }
        tungstenite::Error::ConnectionClosed
        | tungstenite::Error::AlreadyClosed
        | tungstenite::Error::Protocol(
            tungstenite::error::ProtocolError::ResetWithoutClosingHandshake,
        )
        | tungstenite::Error::Io(_) => Error::Network,
        _ => Error::Protocol,
    }
}

async fn receive(ws: &mut Socket, decoder: &mut Decoder, events: &Events) -> Result<bool, Error> {
    if let Some(bytes) = payload(ws).await? {
        decoder.receive(&bytes, |message| events.publish(message))
    } else {
        Ok(false)
    }
}

async fn payload(ws: &mut Socket) -> Result<Option<tungstenite::Bytes>, Error> {
    match ws.next().await.ok_or(Error::Network)?.map_err(ws_error)? {
        Message::Binary(bytes) => Ok(Some(bytes)),
        Message::Close(frame) => {
            // tungstenite 已排入 Close 回执。对端可能已断开，回写错误不能掩盖拒绝码。
            let _ = timeout(RESPONSE, ws.flush()).await;
            Err(close_error(frame.map_or(0, |f| f.code.into())))
        }
        // tungstenite 收到 Ping 后已经排入 Pong。
        Message::Ping(_) => {
            timeout(RESPONSE, ws.flush())
                .await
                .map_err(|_| Error::Timeout)?
                .map_err(ws_error)?;
            Ok(None)
        }
        _ => Ok(None),
    }
}

async fn open_huya(ws: &mut Socket, registration: Vec<u8>) -> Result<(), Error> {
    ws.send(Message::Binary(registration.into()))
        .await
        .map_err(ws_error)?;
    // 发送命令 1 只表示已写入套接字。等命令 2 的成功响应后才进入推送循环。
    // 外层 OPEN 同时限制频道查询、WSS 握手和注册等待。
    loop {
        if let Some(bytes) = payload(ws).await?
            && huya::registered(&bytes)?
        {
            return Ok(());
        }
    }
}

trait PushSocket {
    async fn write(&mut self, message: Message) -> Result<(), Error>;
    async fn read(&mut self) -> Result<Option<tungstenite::Bytes>, Error>;
}

impl PushSocket for Socket {
    async fn write(&mut self, message: Message) -> Result<(), Error> {
        self.send(message).await.map_err(ws_error)
    }

    async fn read(&mut self) -> Result<Option<tungstenite::Bytes>, Error> {
        payload(self).await
    }
}

async fn register_douyu(ws: &mut impl PushSocket, id: u64) -> Result<(), Error> {
    for request in douyu::registration(id) {
        ws.write(Message::Binary(request.into())).await?;
    }
    Ok(())
}

async fn open_douyu(
    ws: &mut impl PushSocket,
    id: u64,
    events: &Events,
    recovery: &mut Recovery,
) -> Result<(), Error> {
    register_douyu(ws, id).await?;
    // 先绑定本次连接，同批 loginres 后的增量也能进入去重表。补录请求在推送循环才轮询。
    recovery.douyu(id);
    // connect 的 OPEN 限时同时覆盖注册确认。确认不等于已经收到可展示的聊天。
    loop {
        if let Some(bytes) = ws.read().await?
            && douyu::receive(&bytes, id, false, recovery.voices.as_mut(), |m| {
                events.publish(m)
            })?
            .registered
        {
            return Ok(());
        }
    }
}

async fn open_douyin(ws: &mut Socket, events: &Events) -> Result<(), Error> {
    // HTTP 101 只确认了升级。首次心跳后还要在 OPEN 时限内收到有效的协议帧。
    ws.send(Message::Binary(douyin::HEARTBEAT.into()))
        .await
        .map_err(ws_error)?;
    loop {
        if let Some(bytes) = payload(ws).await? {
            return receive_douyin(ws, events, &bytes).await;
        }
    }
}

async fn receive_douyin(
    ws: &mut impl PushSocket,
    events: &Events,
    bytes: &[u8],
) -> Result<(), Error> {
    let (_, ack) = douyin::receive(bytes, |message| events.publish(message))?;
    if let Some(ack) = ack {
        timeout(RESPONSE, ws.write(Message::Binary(ack.into())))
            .await
            .map_err(|_| Error::Timeout)??;
    }
    Ok(())
}

async fn listen_push(
    ws: &mut impl PushSocket,
    events: &Events,
    site: &Push,
    activity: &mut Activity,
    recovery: &mut Recovery,
) -> Error {
    // 与 Core 的心跳周期一致。连续两个周期无数据再重连。
    let (period, pulse) = match site {
        Push::Huya => (
            Duration::from_secs(60),
            Message::Binary(huya::HEARTBEAT.into()),
        ),
        Push::Douyu(_) => (HEARTBEAT, Message::Binary(douyu::heartbeat().into())),
        Push::Douyin => (
            Duration::from_secs(10),
            Message::Binary(douyin::HEARTBEAT.into()),
        ),
    };
    if let Some(board) = &mut recovery.headlines {
        // 头条分组为可选扩展。原频道已注册成功，扩展失败仍可收普通消息。
        let _ = timeout(RESPONSE, ws.write(Message::binary(board.subscription()))).await;
    }
    push_loop(ws, events, site, period, pulse, activity, recovery).await
}

async fn push_loop(
    ws: &mut impl PushSocket,
    events: &Events,
    site: &Push,
    period: Duration,
    pulse: Message,
    activity: &mut Activity,
    recovery: &mut Recovery,
) -> Error {
    let mut next = Instant::now() + period;
    let mut idle = Instant::now() + period * 2;
    loop {
        tokio::select! {
            biased;
            _ = sleep_until(idle) => return Error::Timeout,
            _ = sleep_until(next) => {
                match timeout(RESPONSE, ws.write(pulse.clone())).await {
                    Ok(Ok(())) => next = Instant::now() + period,
                    Ok(Err(error)) => return error,
                    Err(_) => return Error::Timeout,
                }
            }
            _ = recovery.advance(events) => {}
            result = ws.read() => {
                match result {
                    Ok(Some(bytes)) => {
                        let publish = |message| events.publish(message);
                        let parsed = match site {
                            Push::Huya => huya::receive(&bytes, recovery.headlines.as_mut(), publish),
                            Push::Douyu(id) => match douyu::receive(&bytes, *id, true, recovery.voices.as_mut(), publish) {
                                Ok(batch) if !batch.activity => continue,
                                Ok(_) => Ok(()),
                                Err(error) => return error,
                            },
                            Push::Douyin => receive_douyin(ws, events, &bytes).await,
                        };
                        if let Err(error) = parsed {
                            return error;
                        }
                        let now = Instant::now();
                        activity.received(now);
                        idle = now + period * 2;
                    }
                    Ok(None) if matches!(site, Push::Douyin) => idle = Instant::now() + period * 2,
                    Ok(None) => {}
                    Err(error) => return error,
                }
            }
        }
    }
}

async fn listen(
    ws: &mut Socket,
    decoder: &mut Decoder,
    events: &Events,
    activity: &mut Activity,
) -> Error {
    let heartbeat = Message::Binary(decoder.pulse().into());
    loop {
        let next = Instant::now() + HEARTBEAT;
        let exchange = async {
            ws.send(heartbeat.clone()).await.map_err(ws_error)?;
            while !receive(ws, decoder, events).await? {}
            Ok::<_, Error>(())
        };
        match timeout(RESPONSE, exchange).await {
            Ok(Ok(())) => activity.received(Instant::now()),
            Ok(Err(error)) => return error,
            Err(_) => return Error::Timeout,
        }
        loop {
            tokio::select! {
                biased;
                _ = sleep_until(next) => break,
                result = receive(ws, decoder, events) => {
                    if let Err(error) = result { return error; }
                }
            }
        }
    }
}

#[cfg(test)]
mod douyin_tests;

#[cfg(test)]
mod douyu_tests;

#[cfg(test)]
mod guest_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Chat;
    use tokio::net::TcpListener;
    use tungstenite::protocol::Role;

    #[test]
    fn handshake_is_bounded_to_chat_endpoints_and_guest_metadata() {
        for host in [
            "127.0.0.1",
            "evil.example",
            "x.chat.bilibili.com.example",
            "userinfo@x.chat.bilibili.com",
            "evil.example/.chat.bilibili.com",
        ] {
            assert!(chat_host(&json!({"host":host,"wss_port":443})).is_none());
        }
        let host = "sample.chat.bilibili.com";
        assert_eq!(chat_host(&json!({"host":host,"wss_port":443})), Some(host));
        assert_eq!(chat_host(&json!({"host":host,"wss_port":2245})), Some(host));
        assert_eq!(
            chat_host(&json!({"host":"example.chat.bilibili.com:80"})),
            None
        );
        assert_eq!(info_url(&Value::Null, 2, 8), Err(Error::Protocol));
        let key = format!("https://example.invalid/{}.png", "a".repeat(32));
        let nav = json!({"data":{"wbi_img":{"img_url":key,"sub_url":key}}});
        assert_eq!(
            info_url(&nav, 2, 8).unwrap(),
            format!(
                "{INFO}?id=2&type=0&web_location=444.8&wts=8&w_rid=e380fb262210e0bc71c166d0d99445a9"
            )
        );
    }

    #[test]
    fn bili_uwp_starts_at_last_valid_official_host_and_rotates_on_retry() {
        let first = "edge.chat.bilibili.com";
        let last = "relay.chat.bilibili.com";
        let list = json!([
            {"host":first},
            {"host":last},
            {"host":"relay.chat.bilibili.com.invalid"},
            {"host":"bad.chat.bilibili.com:80"}
        ]);
        let mut hosts = BiliHosts::default();
        assert_eq!(hosts.select(&list), Ok(last));
        hosts.record(last);
        assert_eq!(hosts.select(&list), Ok(first));
    }

    #[test]
    fn bili_retry_rotates_only_distinct_official_hosts_of_the_current_response() {
        let first = "first.chat.bilibili.com";
        let repeated = "FIRST.chat.bilibili.com";
        let second = "second.chat.bilibili.com";
        let hosts = json!([{"host":"other.invalid"},{"host":first},{"host":repeated},
            {"host":"foo.chat.bilibili.com:80"},{"host":second}]);
        let mut seen = BiliHosts::default();
        for want in [second, repeated, second, repeated] {
            assert_eq!(seen.select(&hosts), Ok(want));
            seen.record(want);
        }
        let third = "third.chat.bilibili.com";
        let changed = json!([{"host":second},{"host":first},{"host":third}]);
        assert_eq!(seen.select(&changed), Ok(third));
        seen.record(third);
        assert_eq!(seen.select(&changed), Ok(second));
        assert_eq!(seen.select(&json!([{"host":second}])), Ok(second));
        for invalid in [json!(null), json!([]), json!([{"host":"fake.invalid"}])] {
            assert_eq!(seen.select(&invalid), Err(Error::Protocol));
        }
    }

    #[test]
    fn failed_snapshot_is_not_an_empty_list() {
        let body = br#"{"code":-1,"data":{"list":null}}"#;
        assert_eq!(response("snapshot", body), Err(Error::Denied));
    }

    #[test]
    fn budget_is_restored_only_after_confirmed_activity_in_the_stable_period() {
        let mut activity = Activity::new();
        activity.received(activity.stable_after - Duration::from_millis(1));
        assert!(!activity.stable);
        activity.received(activity.stable_after);
        assert!(activity.stable);
    }

    #[test]
    fn transient_upgrade_failures_retry_but_policy_and_redirects_stop() {
        let upgrade = |status| {
            let response = tungstenite::http::Response::builder()
                .status(status)
                .body(None)
                .unwrap();
            ws_error(tungstenite::Error::Http(Box::new(response)))
        };
        for code in [408, 500, 502, 503, 504] {
            assert_eq!(upgrade(code), Error::Network);
        }
        for code in [302, 400, 401, 403, 404, 429] {
            assert_eq!(upgrade(code), Error::Denied);
        }
    }

    #[test]
    fn only_transient_failures_retry_three_times() {
        let closed = tungstenite::error::ProtocolError::ResetWithoutClosingHandshake;
        assert_eq!(ws_error(closed.into()), Error::Network);
        for e in [Error::Timeout, Error::Network] {
            for (n, ms) in [500, 1000, 2000].into_iter().enumerate() {
                assert_eq!(backoff(e, n, 0), Some(Duration::from_millis(ms)));
                assert_eq!(backoff(e, n, 50), Some(Duration::from_millis(ms + 50)));
            }
            assert_eq!(backoff(e, 3, 0), None);
        }
        for e in [
            Error::Cancelled,
            Error::InvalidRoom,
            Error::Denied,
            Error::Protocol,
            Error::Unavailable,
        ] {
            assert_eq!(backoff(e, 0, 0), None);
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn dropping_chat_wakes_an_incomplete_operation() {
        let (chat, _events, cancel) = Chat::channel();
        let pending = tokio::spawn(until_cancelled(cancel, std::future::pending()));
        tokio::task::yield_now().await;
        assert!(!pending.is_finished());
        drop(chat);
        timeout(Duration::from_secs(1), pending)
            .await
            .unwrap()
            .unwrap();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn loopback_heartbeat_and_cancel_during_silent_socket() {
        timeout(Duration::from_secs(2), async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let stream = TcpStream::connect(listener.local_addr().unwrap())
                .await
                .unwrap();
            let (peer, _) = listener.accept().await.unwrap();
            let mut remote = WebSocketStream::from_raw_socket(peer, Role::Server, None).await;
            let mut ws =
                WebSocketStream::from_raw_socket(MaybeTlsStream::Plain(stream), Role::Client, None)
                    .await;
            let (chat, events, cancel) = Chat::channel();
            let task = tokio::spawn(until_cancelled(cancel, async move {
                let mut decoder = Decoder::default();
                receive(&mut ws, &mut decoder, &events).await.unwrap();
                assert!(decoder.authenticated);
                let error = listen(&mut ws, &mut decoder, &events, &mut Activity::new()).await;
                panic!("连接意外退出 {error}");
            }));
            remote
                .send(Message::Binary(
                    protocol::packet(8, br#"{"code":0}"#).into(),
                ))
                .await
                .unwrap();
            let pulse = remote.next().await.unwrap().unwrap();
            assert_eq!(pulse.into_data().as_ref(), protocol::packet(2, &[]));
            remote
                .send(Message::Binary(
                    protocol::packet(3, &17_u32.to_be_bytes()).into(),
                ))
                .await
                .unwrap();
            loop {
                if let Some(msg) = chat.try_recv() {
                    assert_eq!(msg, crate::Message::Popularity(17));
                    break;
                }
                tokio::task::yield_now().await;
            }
            let body = b"{\"cmd\":\"DANMU_MSG\",\"info\":[[],\"demo\",[0,\"test\"]]}\0";
            remote
                .send(Message::binary(protocol::packet(5, body)))
                .await
                .unwrap();
            loop {
                if let Some(msg) = chat.try_recv() {
                    assert!(matches!(msg, crate::Message::Danmaku { text, .. } if text == "demo"));
                    break;
                }
                tokio::task::yield_now().await;
            }
            drop(chat);
            task.await.unwrap();
            assert!(!matches!(remote.next().await, Some(Ok(_))));
        })
        .await
        .unwrap();
    }
}
