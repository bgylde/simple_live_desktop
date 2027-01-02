use super::{
    ACCOUNT_LIMIT, EXCHANGE_V2_LIMIT, EXCHANGE_V2_TIMEOUT, HTTP_PORT, Incoming, Kind, LIMIT,
    LanAccountPullInfo, LanApprovalInfo, LanSyncMode, LanSyncedEvent, PROTOCOL_V2,
    PendingAccountPull, PendingApproval, Profile, TIMEOUT, WEBDAV_CONFIG_LIMIT, discovery,
};
use crate::{backup::Backup, engine};
use http_body_util::{BodyExt, Full};
use hyper::{
    Method, Request, Response, StatusCode,
    body::{Bytes, Incoming as Body},
    header,
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};
use simple_live_store::{Store, SyncBundle, SyncScope, now_ms};
use std::{
    collections::VecDeque,
    convert::Infallible,
    net::{Ipv4Addr, SocketAddr},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::SyncSender,
    },
    time::Duration,
};
use tokio::{
    net::TcpListener,
    sync::{Semaphore, oneshot},
    time::timeout,
};
use zeroize::Zeroize;

type Reply = Response<Full<Bytes>>;

#[derive(Clone)]
pub(super) struct ServerState {
    pub(super) id: String,
    pub(super) profile: Profile,
    pub(super) inbox: SyncSender<Incoming>,
    pub(super) store: Option<Arc<Mutex<Store>>>,
    pub(super) ask_before_write: Arc<AtomicBool>,
    pub(super) events: Arc<Mutex<VecDeque<LanSyncedEvent>>>,
    pub(super) approvals: Arc<Mutex<VecDeque<PendingApproval>>>,
    pub(super) account_pulls: Arc<Mutex<VecDeque<PendingAccountPull>>>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExchangeV2Request {
    #[allow(dead_code)]
    version: u32,
    #[serde(default)]
    device_name: String,
    mode: LanSyncMode,
    scope: SyncScope,
    bundle: SyncBundle,
}

fn reply(status: StatusCode, data: Value) -> Reply {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-store")
        .body(Full::from(data.to_string()))
        .expect("static response headers")
}

fn failure(status: StatusCode) -> Reply {
    reply(
        status,
        json!({"status": false, "message": "无法接收此同步请求"}),
    )
}

async fn handle_account_pull(
    mut body: Body,
    source: Ipv4Addr,
    site: &str,
    state: ServerState,
) -> Result<Reply, Infallible> {
    let mut data = Vec::new();
    while let Some(frame) = body.frame().await {
        let Ok(frame) = frame else {
            return Ok(failure(StatusCode::BAD_REQUEST));
        };
        if let Some(bytes) = frame.data_ref() {
            if bytes.len() > 2048_usize.saturating_sub(data.len()) {
                return Ok(failure(StatusCode::PAYLOAD_TOO_LARGE));
            }
            data.extend_from_slice(bytes);
        }
    }
    let device_name = serde_json::from_slice::<Value>(&data)
        .ok()
        .and_then(|v| v["deviceName"].as_str().map(str::to_owned))
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control() && *c != '\u{202e}')
        .take(48)
        .collect::<String>();
    let device_name = if device_name.trim().is_empty() {
        "Simple Live".to_owned()
    } else {
        device_name.trim().to_owned()
    };
    let (tx, rx) = oneshot::channel();
    {
        let mut queue = state.account_pulls.lock().unwrap();
        if queue.len() >= 4 {
            return Ok(failure(StatusCode::SERVICE_UNAVAILABLE));
        }
        queue.push_back(PendingAccountPull {
            info: LanAccountPullInfo {
                source,
                device_name,
                site: site.to_owned(),
            },
            respond: tx,
        });
    }
    match timeout(EXCHANGE_V2_TIMEOUT, rx).await {
        Ok(Ok(Some(cookie))) => {
            let mut body = zeroize::Zeroizing::new(
                json!({ "status": true, "cookie": cookie.as_str() }).to_string(),
            );
            let out = Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "application/json; charset=utf-8")
                .header(header::CACHE_CONTROL, "no-store")
                .body(Full::from(std::mem::take(&mut *body)))
                .expect("static response headers");
            Ok(out)
        }
        Ok(Ok(None)) => Ok(failure(StatusCode::FORBIDDEN)),
        Ok(Err(_)) => Ok(failure(StatusCode::FORBIDDEN)),
        Err(_) => {
            state
                .account_pulls
                .lock()
                .unwrap()
                .retain(|p| !p.respond.is_closed());
            Ok(failure(StatusCode::REQUEST_TIMEOUT))
        }
    }
}

async fn handle_exchange_v2(
    mut body: Body,
    source: Ipv4Addr,
    state: ServerState,
) -> Result<Reply, Infallible> {
    let Some(store) = state.store.clone() else {
        return Ok(failure(StatusCode::NOT_FOUND));
    };
    let mut data = Vec::new();
    while let Some(frame) = body.frame().await {
        let Ok(frame) = frame else {
            return Ok(failure(StatusCode::BAD_REQUEST));
        };
        if let Some(bytes) = frame.data_ref() {
            if bytes.len() > EXCHANGE_V2_LIMIT - data.len() {
                return Ok(failure(StatusCode::PAYLOAD_TOO_LARGE));
            }
            data.extend_from_slice(bytes);
        }
    }
    let Ok(req) = serde_json::from_slice::<ExchangeV2Request>(&data) else {
        return Ok(failure(StatusCode::BAD_REQUEST));
    };
    let device_name: String = req
        .device_name
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(48)
        .collect();
    let display_name = if device_name.is_empty() {
        source.to_string()
    } else {
        device_name
    };

    let needs_approval =
        req.mode == LanSyncMode::PushOverlay || state.ask_before_write.load(Ordering::Acquire);
    if needs_approval {
        let (tx, rx) = oneshot::channel();
        {
            let mut queue = state.approvals.lock().unwrap();
            if queue.len() >= 4 {
                return Ok(failure(StatusCode::SERVICE_UNAVAILABLE));
            }
            queue.push_back(PendingApproval {
                info: LanApprovalInfo {
                    source,
                    device_name: display_name.clone(),
                    mode: req.mode,
                    scope: req.scope,
                },
                respond: tx,
            });
        }
        let approved = timeout(Duration::from_secs(25), rx)
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or(false);
        if !approved {
            return Ok(reply(
                StatusCode::OK,
                json!({"status": false, "message": "对端未同意此次同步"}),
            ));
        }
    }

    let mode = req.mode;
    let scope = req.scope;
    let incoming_bundle = req.bundle;
    let source_label = format!("局域网（{display_name}）");
    let merged_result = tokio::task::spawn_blocking(
        move || -> Result<(SyncBundle, engine::SyncReport), &'static str> {
            let now = now_ms();
            let mut guard = store.lock().map_err(|_| "数据库不可用")?;
            let local = guard.export_sync_bundle().map_err(|_| "读取本机数据失败")?;
            let out = match mode {
                LanSyncMode::PushOverlay => {
                    engine::overlay_bundle(&local, &incoming_bundle, scope, now)
                }
                LanSyncMode::Bidirectional | LanSyncMode::PushMerge => {
                    engine::merge_bundles(&local, &incoming_bundle, scope, now)
                }
            };
            let summary = out.report.summary_text();
            if out.report.local_changed {
                guard
                    .apply_sync_bundle(&out.merged, scope, &source_label, &summary)
                    .map_err(|_| "写入本机数据失败")?;
            }
            Ok((out.merged, out.report))
        },
    )
    .await;

    let Ok(Ok((merged, report))) = merged_result else {
        return Ok(failure(StatusCode::INTERNAL_SERVER_ERROR));
    };
    let summary = report.summary_text();
    {
        let mut events = state.events.lock().unwrap();
        if events.len() >= 16 {
            events.pop_front();
        }
        events.push_back(LanSyncedEvent {
            source,
            device_name: display_name,
            report,
        });
    }
    Ok(reply(
        StatusCode::OK,
        json!({
            "status": true,
            "applied": true,
            "summary": summary,
            "bundle": merged,
        }),
    ))
}

async fn try_auto_merge_v1(
    source: Ipv4Addr,
    kind: Kind,
    data: &[u8],
    store: Arc<Mutex<Store>>,
    events: Arc<Mutex<VecDeque<LanSyncedEvent>>>,
) -> Result<(), ()> {
    let mut backup = Backup::default();
    let scope = match kind {
        Kind::Favorites => {
            backup.favorites = Some(data.to_vec());
            SyncScope {
                favorites: true,
                history: false,
                keywords: false,
            }
        }
        Kind::Tags => {
            backup.tags = Some(data.to_vec());
            SyncScope {
                favorites: true,
                history: false,
                keywords: false,
            }
        }
        Kind::History => {
            backup.history = Some(data.to_vec());
            SyncScope {
                favorites: false,
                history: true,
                keywords: false,
            }
        }
        Kind::Keywords => {
            backup.keywords = Some(data.to_vec());
            SyncScope {
                favorites: false,
                history: false,
                keywords: true,
            }
        }
        _ => return Err(()),
    };
    let result = tokio::task::spawn_blocking(move || -> Result<engine::SyncReport, ()> {
        let now = now_ms();
        let incoming = backup.to_bundle(now).map_err(|_| ())?;
        let mut guard = store.lock().map_err(|_| ())?;
        let local = guard.export_sync_bundle().map_err(|_| ())?;
        let out = engine::merge_bundles(&local, &incoming, scope, now);
        let summary = out.report.summary_text();
        if out.report.local_changed {
            let label = format!("局域网（{source}）");
            guard
                .apply_sync_bundle(&out.merged, scope, &label, &summary)
                .map_err(|_| ())?;
        }
        Ok(out.report)
    })
    .await
    .map_err(|_| ())??;
    let mut q = events.lock().unwrap();
    if q.len() >= 16 {
        q.pop_front();
    }
    q.push_back(LanSyncedEvent {
        source,
        device_name: source.to_string(),
        report: result,
    });
    Ok(())
}

async fn handle(
    request: Request<Body>,
    source: Ipv4Addr,
    address: Ipv4Addr,
    state: ServerState,
) -> Result<Reply, Infallible> {
    let (head, mut body) = request.into_parts();
    // 仅接受原生客户端请求，不开放浏览器跨域访问或透明压缩。
    if head.headers.contains_key(header::ORIGIN)
        || head.headers.contains_key("sec-fetch-site")
        || head.headers.contains_key(header::CONTENT_ENCODING)
    {
        return Ok(failure(StatusCode::FORBIDDEN));
    }
    let path = head.uri.path();
    if head.method == Method::GET && path == "/info" {
        let mut info = discovery::identity(&state.id, &state.profile, false);
        info["address"] = address.to_string().into();
        info["port"] = HTTP_PORT.into();
        info["version"] = state.profile.version.into();
        info["protocol"] = PROTOCOL_V2.into();
        info["capabilities"] = json!([
            "exchange_v2",
            "bidirectional",
            "tombstone",
            "accounts_v2",
            "account_pull_v2",
            "webdav_config"
        ]);
        return Ok(reply(StatusCode::OK, info));
    }
    if head.method == Method::GET && path == "/" {
        return Ok(reply(
            StatusCode::OK,
            json!({
                "status": true, "message": "http server is running...",
                "version": format!("Simple Live {} v{}", state.profile.platform, state.profile.version),
            }),
        ));
    }
    if head.method == Method::POST && path == "/sync/v2/exchange" {
        return handle_exchange_v2(body, source, state).await;
    }
    if head.method == Method::POST
        && let Some(site) = path
            .strip_prefix("/sync/account/")
            .and_then(|s| s.strip_suffix("/pull"))
        && Kind::account_kind(site).is_some()
    {
        return handle_account_pull(body, source, site, state).await;
    }
    let kind = [
        Kind::Favorites,
        Kind::Tags,
        Kind::History,
        Kind::Keywords,
        Kind::BiliAccount,
        Kind::DouyuAccount,
        Kind::HuyaAccount,
        Kind::DouyinAccount,
        Kind::WebDavConfig,
    ]
    .into_iter()
    .find(|kind| head.method == Method::POST && kind.endpoint() == path);
    let Some(kind) = kind else {
        return Ok(failure(StatusCode::NOT_FOUND));
    };
    let overlay = match head.uri.query() {
        None | Some("overlay=0") => false,
        Some("overlay=1") => !kind.is_account() && kind != Kind::WebDavConfig,
        _ => return Ok(failure(StatusCode::BAD_REQUEST)),
    };
    let limit = match kind {
        Kind::Keywords => simple_live_exchange::KEYWORD_BYTES,
        Kind::WebDavConfig => WEBDAV_CONFIG_LIMIT,
        k if k.is_account() => ACCOUNT_LIMIT,
        _ => LIMIT,
    };
    let mut data = Vec::new();
    while let Some(frame) = body.frame().await {
        let Ok(frame) = frame else {
            data.zeroize();
            return Ok(failure(StatusCode::BAD_REQUEST));
        };
        if let Some(bytes) = frame.data_ref() {
            if bytes.len() > limit - data.len() {
                data.zeroize();
                return Ok(failure(StatusCode::PAYLOAD_TOO_LARGE));
            }
            data.extend_from_slice(bytes);
        }
    }
    if !kind.valid(&data) {
        data.zeroize();
        return Ok(failure(StatusCode::BAD_REQUEST));
    }
    // 绑定数据库、非覆盖、未开启“写入前先询问”时，V1 列表也自动无损合并并支持撤销。
    if !kind.is_account()
        && kind != Kind::WebDavConfig
        && !overlay
        && !state.ask_before_write.load(Ordering::Acquire)
        && let Some(store) = state.store.clone()
        && try_auto_merge_v1(source, kind, &data, store, state.events.clone())
            .await
            .is_ok()
    {
        return Ok(reply(
            StatusCode::OK,
            json!({"status":true,"message":"已自动合并"}),
        ));
    }
    let message = Incoming {
        source,
        kind,
        data,
        overlay,
    };
    if state.inbox.try_send(message).is_err() {
        return Ok(failure(StatusCode::SERVICE_UNAVAILABLE));
    }
    Ok(reply(
        StatusCode::OK,
        json!({"status":true,"message":"已接收，等待用户确认"}),
    ))
}

/// 收件箱、并发和单请求均有界，慢连接和未处理请求不会无限占用内存。
pub(super) async fn listen(listener: TcpListener, state: ServerState) {
    let slots = Arc::new(Semaphore::new(4));
    loop {
        let Ok(permit) = slots.clone().acquire_owned().await else {
            break;
        };
        let Ok((stream, SocketAddr::V4(source))) = listener.accept().await else {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            continue;
        };
        let Ok(SocketAddr::V4(local)) = stream.local_addr() else {
            continue;
        };
        if !discovery::local(*source.ip()) || !discovery::local(*local.ip()) {
            continue;
        }
        let state = state.clone();
        tokio::spawn(async move {
            let _permit = permit;
            let service = service_fn(move |request| {
                handle(request, *source.ip(), *local.ip(), state.clone())
            });
            let connection = http1::Builder::new()
                .keep_alive(false)
                .max_buf_size(16 * 1024)
                .serve_connection(TokioIo::new(stream), service);
            let _ = timeout(EXCHANGE_V2_TIMEOUT.max(TIMEOUT), connection).await;
        });
    }
}
