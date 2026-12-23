use super::{ACCOUNT_LIMIT, HTTP_PORT, Incoming, Kind, LIMIT, Profile, TIMEOUT, discovery};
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
use std::{
    convert::Infallible,
    net::{Ipv4Addr, SocketAddr},
    sync::{Arc, mpsc::SyncSender},
};
use tokio::{net::TcpListener, sync::Semaphore, time::timeout};
use zeroize::Zeroize;

type Reply = Response<Full<Bytes>>;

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

async fn handle(
    request: Request<Body>,
    source: Ipv4Addr,
    address: Ipv4Addr,
    id: String,
    profile: Profile,
    inbox: SyncSender<Incoming>,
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
        let mut info = discovery::identity(&id, &profile, false);
        info["address"] = address.to_string().into();
        info["port"] = HTTP_PORT.into();
        info["version"] = profile.version.into();
        return Ok(reply(StatusCode::OK, info));
    }
    if head.method == Method::GET && path == "/" {
        return Ok(reply(
            StatusCode::OK,
            json!({
                "status": true, "message": "http server is running...",
                "version": format!("Simple Live {} v{}", profile.platform, profile.version),
            }),
        ));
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
    ]
    .into_iter()
    .find(|kind| head.method == Method::POST && kind.endpoint() == path);
    let Some(kind) = kind else {
        return Ok(failure(StatusCode::NOT_FOUND));
    };
    let overlay = match head.uri.query() {
        None | Some("overlay=0") => false,
        Some("overlay=1") => !kind.is_account(),
        _ => return Ok(failure(StatusCode::BAD_REQUEST)),
    };
    let limit = match kind {
        Kind::Keywords => simple_live_exchange::KEYWORD_BYTES,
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
    let message = Incoming {
        source,
        kind,
        data,
        overlay,
    };
    if inbox.try_send(message).is_err() {
        return Ok(failure(StatusCode::SERVICE_UNAVAILABLE));
    }
    Ok(reply(
        StatusCode::OK,
        json!({"status":true,"message":"已接收，等待用户确认"}),
    ))
}

/// 收件箱、并发和单请求均有界，慢连接和未处理请求不会无限占用内存。
pub(super) async fn listen(
    listener: TcpListener,
    id: String,
    profile: Profile,
    inbox: SyncSender<Incoming>,
) {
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
        let inbox = inbox.clone();
        let id = id.clone();
        let profile = profile.clone();
        tokio::spawn(async move {
            let _permit = permit;
            let service = service_fn(move |request| {
                handle(
                    request,
                    *source.ip(),
                    *local.ip(),
                    id.clone(),
                    profile.clone(),
                    inbox.clone(),
                )
            });
            let connection = http1::Builder::new()
                .keep_alive(false)
                .max_buf_size(16 * 1024)
                .serve_connection(TokioIo::new(stream), service);
            let _ = timeout(TIMEOUT, connection).await;
        });
    }
}
