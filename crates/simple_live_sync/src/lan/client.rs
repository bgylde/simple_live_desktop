use super::{
    Device, EXCHANGE_V2_TIMEOUT, Error, HTTP_PORT, Kind, LanSyncMode, Profile, TIMEOUT,
    discovery::local,
};
use crate::engine::SyncReport;
use reqwest::{Client, RequestBuilder, redirect, retry};
use serde_json::{Value, json};
use simple_live_store::{List, Store, SyncBundle, SyncScope};
use std::{
    net::{Ipv4Addr, SocketAddrV4},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::runtime::Builder;

fn parse(address: &str) -> Result<SocketAddrV4, Error> {
    let input = address.trim();
    let input = input.strip_prefix("http://").unwrap_or(input);
    let address = input.trim_end_matches('/');
    let target = address
        .parse::<SocketAddrV4>()
        .or_else(|_| {
            address
                .parse::<Ipv4Addr>()
                .map(|ip| SocketAddrV4::new(ip, HTTP_PORT))
        })
        .map_err(|_| Error::InvalidAddress)?;
    if !local(*target.ip()) || target.port() != HTTP_PORT {
        return Err(Error::InvalidAddress);
    }
    Ok(target)
}

fn run<T>(
    cancel: &AtomicBool,
    operation: impl Future<Output = Result<T, Error>>,
) -> Result<T, Error> {
    if cancel.load(Ordering::Acquire) {
        return Err(Error::Cancelled);
    }
    let runtime = Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| Error::Network)?;
    runtime.block_on(async {
        tokio::select! {
            result = operation => result,
            _ = async {
                while !cancel.load(Ordering::Acquire) {
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
            } => Err(Error::Cancelled),
        }
    })
}

fn http_with_timeout(limit: Duration) -> Result<Client, Error> {
    Client::builder()
        .no_proxy()
        .redirect(redirect::Policy::none())
        .retry(retry::never())
        .http1_only()
        .no_gzip()
        .no_brotli()
        .no_deflate()
        .no_zstd()
        .connect_timeout(Duration::from_secs(4))
        .timeout(limit)
        .build()
        .map_err(|_| Error::Network)
}

fn http() -> Result<Client, Error> {
    http_with_timeout(TIMEOUT)
}

fn network(error: reqwest::Error) -> Error {
    if error.is_timeout() {
        Error::Timeout
    } else {
        Error::Network
    }
}

async fn request(builder: RequestBuilder) -> Result<Value, Error> {
    let mut response = builder.send().await.map_err(network)?;
    if response.status() != 200 {
        return Err(Error::Rejected);
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(network)? {
        if bytes.len() + chunk.len() > 16 * 1024 {
            return Err(Error::InvalidData);
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| Error::InvalidData)
}

async fn info(client: &Client, target: SocketAddrV4) -> Result<Device, Error> {
    let body = request(client.get(format!("http://{target}/info"))).await?;
    Device::parse(*target.ip(), &body, true).ok_or(Error::InvalidData)
}

#[tokio::test]
async fn info_rejects_redirects_and_bounds_untrusted_replies() {
    use tokio::{
        io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
        net::TcpListener,
    };
    let listen = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let target = SocketAddrV4::new(Ipv4Addr::LOCALHOST, listen.local_addr().unwrap().port());
    let server = tokio::spawn(async move {
        let data = r#"{"id":"x","name":"TV","type":"tv","port":23234,"version":"1","address":"127.0.0.1"}"#;
        for reply in [
            format!(
                "307 Temporary Redirect\r\nLocation: http://{target}/info\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
            ),
            format!("200 OK\r\nContent-Length: 16385\r\n\r\n{data:<16385}"),
        ] {
            let (mut stream, _) = listen.accept().await.unwrap();
            let mut lines = BufReader::new(&mut stream).lines();
            while lines
                .next_line()
                .await
                .unwrap()
                .is_some_and(|line| !line.is_empty())
            {}
            stream
                .write_all(format!("HTTP/1.1 {reply}").as_bytes())
                .await
                .unwrap();
        }
    });
    let http = http().unwrap();
    assert_eq!(info(&http, target).await, Err(Error::Rejected));
    assert_eq!(info(&http, target).await, Err(Error::InvalidData));
    server.await.unwrap();
}

/// 手动输入和自动发现均需通过 /info 确认对端。请在后台调用。
pub fn connect(address: &str, cancel: &AtomicBool) -> Result<Device, Error> {
    let target = parse(address)?;
    run(cancel, async { info(&http()?, target).await })
}

/// 发送一项数据。Flutter 移动版连续发送关注和标签两个请求，TV 版没有标签。
pub fn send(
    device: &Device,
    kind: Kind,
    data: Vec<u8>,
    overlay: bool,
    cancel: &AtomicBool,
) -> Result<(), Error> {
    let target = SocketAddrV4::new(device.address, HTTP_PORT);
    if !local(device.address) {
        return Err(Error::InvalidAddress);
    }
    run(
        cancel,
        transmit(device, target, kind, data, overlay, cancel),
    )
}

/// 发送平台会话 Cookie 至已确认的局域网对端。发送缓冲退出即清零。
pub fn send_account(
    device: &Device,
    kind: Kind,
    cookie: &str,
    cancel: &AtomicBool,
) -> Result<(), Error> {
    if !kind.is_account() {
        return Err(Error::InvalidData);
    }
    let target = SocketAddrV4::new(device.address, HTTP_PORT);
    if !local(device.address) {
        return Err(Error::InvalidAddress);
    }
    let payload = zeroize::Zeroizing::new(serde_json::json!({ "cookie": cookie }).to_string());
    let mut data = Vec::with_capacity(payload.len());
    data.extend_from_slice(payload.as_bytes());
    drop(payload);
    run(cancel, transmit(device, target, kind, data, false, cancel))
}

/// 向对端请求拉取指定平台会话 Cookie（对端弹窗需用户显式允许后才会回传）。
pub fn pull_account(
    device: &Device,
    kind: Kind,
    local_name: &str,
    cancel: &AtomicBool,
) -> Result<zeroize::Zeroizing<String>, Error> {
    let Some(site) = kind.account_site() else {
        return Err(Error::InvalidData);
    };
    let target = SocketAddrV4::new(device.address, HTTP_PORT);
    if !local(device.address) {
        return Err(Error::InvalidAddress);
    }
    let body = json!({ "deviceName": local_name }).to_string();
    run(cancel, async {
        let client = Client::builder()
            .no_proxy()
            .redirect(redirect::Policy::none())
            .retry(retry::never())
            .http1_only()
            .timeout(EXCHANGE_V2_TIMEOUT + std::time::Duration::from_secs(5))
            .build()
            .map_err(network)?;
        let current = info(&client, target).await?;
        if current.id != device.id || current.platform != device.platform {
            return Err(Error::DeviceChanged);
        }
        let response = client
            .post(format!("http://{target}/sync/account/{site}/pull"))
            .header(
                reqwest::header::CONTENT_TYPE,
                "application/json; charset=utf-8",
            )
            .body(body)
            .send()
            .await
            .map_err(network)?;
        let status = response.status().as_u16();
        if status == 408 {
            return Err(Error::Timeout);
        }
        if status != 200 {
            return Err(Error::Rejected);
        }
        let mut raw = Vec::new();
        let mut response = response;
        while let Some(chunk) = response.chunk().await.map_err(network)? {
            if raw.len() + chunk.len() > super::ACCOUNT_LIMIT {
                return Err(Error::InvalidData);
            }
            raw.extend_from_slice(&chunk);
        }
        let mut parsed: Value = serde_json::from_slice(&raw).map_err(|_| Error::InvalidData)?;
        zeroize::Zeroize::zeroize(&mut raw);
        if parsed["status"] != true {
            return Err(Error::Rejected);
        }
        let cookie = parsed["cookie"]
            .take()
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= super::ACCOUNT_LIMIT)
            .map(|s| zeroize::Zeroizing::new(s.to_owned()))
            .ok_or(Error::InvalidData)?;
        Ok(cookie)
    })
}

/// 发送哔哩哔哩会话 Cookie 至已确认的局域网对端。发送缓冲退出即清零。
pub fn send_bili_account(device: &Device, cookie: &str, cancel: &AtomicBool) -> Result<(), Error> {
    send_account(device, Kind::BiliAccount, cookie, cancel)
}

/// 推送 WebDAV 配置至对端（接收端需用户 1 次明确确认后加密保存）。发送缓冲退出即清零。
pub fn send_webdav_config(
    device: &Device,
    url: &str,
    username: &str,
    password: &[u8],
    cancel: &AtomicBool,
) -> Result<(), Error> {
    let target = SocketAddrV4::new(device.address, HTTP_PORT);
    if !local(device.address) {
        return Err(Error::InvalidAddress);
    }
    let normalized = crate::webdav::address(url).map_err(|_| Error::InvalidData)?;
    let pw = zeroize::Zeroizing::new(
        std::str::from_utf8(password)
            .map_err(|_| Error::InvalidData)?
            .to_owned(),
    );
    let payload = zeroize::Zeroizing::new(
        json!({
            "url": normalized,
            "username": username,
            "password": pw.as_str(),
        })
        .to_string(),
    );
    let mut data = Vec::with_capacity(payload.len());
    data.extend_from_slice(payload.as_bytes());
    drop(payload);
    drop(pw);
    run(
        cancel,
        transmit(device, target, Kind::WebDavConfig, data, false, cancel),
    )
}

/// 局域网 V2 双向/批量同步。对端支持 protocol >= 2 时走单往返 `/sync/v2/exchange`；
/// 对端为旧版 Dart 客户端时自动降级为顺序 V1 POST。
pub fn exchange_v2(
    device: &Device,
    store: &Mutex<Store>,
    scope: SyncScope,
    mode: LanSyncMode,
    local_profile: &Profile,
    cancel: &AtomicBool,
) -> Result<SyncReport, Error> {
    let target = SocketAddrV4::new(device.address, HTTP_PORT);
    if !local(device.address) {
        return Err(Error::InvalidAddress);
    }
    if scope.is_empty() {
        return Err(Error::InvalidData);
    }
    if !device.supports_v2() {
        return exchange_legacy_fallback(device, target, store, scope, mode, cancel);
    }
    let local_bundle = {
        let guard = store.lock().map_err(|_| Error::InvalidData)?;
        guard.export_sync_bundle().map_err(|_| Error::InvalidData)?
    };
    let req_body = json!({
        "version": 1,
        "deviceId": local_bundle.device_id,
        "deviceName": local_profile.name,
        "platform": local_profile.platform,
        "mode": mode,
        "scope": scope,
        "bundle": local_bundle,
    })
    .to_string();

    let (merged_opt, remote_summary) = run(cancel, async {
        let client = http_with_timeout(EXCHANGE_V2_TIMEOUT)?;
        let current = info(&client, target).await?;
        if current.id != device.id || current.platform != device.platform {
            return Err(Error::DeviceChanged);
        }
        if cancel.load(Ordering::Acquire) {
            return Err(Error::Cancelled);
        }
        let mut response = client
            .post(format!("http://{target}/sync/v2/exchange"))
            .header("Content-Type", "application/json; charset=utf-8")
            .body(req_body)
            .send()
            .await
            .map_err(network)?;
        if response.status() != 200 {
            return Err(Error::Rejected);
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(network)? {
            if bytes.len() + chunk.len() > super::EXCHANGE_V2_LIMIT {
                return Err(Error::InvalidData);
            }
            bytes.extend_from_slice(&chunk);
        }
        let parsed: Value = serde_json::from_slice(&bytes).map_err(|_| Error::InvalidData)?;
        if parsed["status"] != true {
            return Err(Error::Rejected);
        }
        let summary = parsed["summary"].as_str().unwrap_or("").to_owned();
        let bundle = if mode == LanSyncMode::Bidirectional {
            Some(
                serde_json::from_value::<SyncBundle>(parsed["bundle"].clone())
                    .map_err(|_| Error::InvalidData)?,
            )
        } else {
            None
        };
        Ok((bundle, summary))
    })?;

    if let Some(merged_from_peer) = merged_opt {
        let now = simple_live_store::now_ms();
        let diff = crate::engine::merge_bundles(&local_bundle, &merged_from_peer, scope, now);
        let summary = if diff.report.local_changed || !diff.report.summary_text().is_empty() {
            diff.report.summary_text()
        } else {
            remote_summary
        };
        let mut guard = store.lock().map_err(|_| Error::InvalidData)?;
        if diff.report.local_changed {
            let label = format!("局域网（{}）", device.name);
            guard
                .apply_sync_bundle(&diff.merged, scope, &label, &summary)
                .map_err(|_| Error::InvalidData)?;
        } else {
            let _ = guard.record_sync_status(&format!("局域网（{}）", device.name), &summary);
        }
        Ok(diff.report)
    } else {
        Ok(SyncReport {
            remote_changed: true,
            ..Default::default()
        })
    }
}

fn exchange_legacy_fallback(
    device: &Device,
    target: SocketAddrV4,
    store: &Mutex<Store>,
    scope: SyncScope,
    mode: LanSyncMode,
    cancel: &AtomicBool,
) -> Result<SyncReport, Error> {
    let overlay = mode == LanSyncMode::PushOverlay;
    let mut payloads: Vec<(Kind, Vec<u8>)> = Vec::new();
    {
        let guard = store.lock().map_err(|_| Error::InvalidData)?;
        if scope.favorites {
            let fav = guard
                .export_list(List::Favorites)
                .map_err(|_| Error::InvalidData)?;
            if fav != b"[]" {
                payloads.push((Kind::Favorites, fav));
                if device.platform != "tv" {
                    let tags = guard.export_tags().map_err(|_| Error::InvalidData)?;
                    payloads.push((Kind::Tags, tags));
                }
            }
        }
        if scope.history {
            let hist = guard
                .export_list(List::History)
                .map_err(|_| Error::InvalidData)?;
            if hist != b"[]" {
                payloads.push((Kind::History, hist));
            }
        }
        if scope.keywords {
            let kw = guard
                .export_list(List::Keywords)
                .map_err(|_| Error::InvalidData)?;
            if kw != b"[]" {
                payloads.push((Kind::Keywords, kw));
            }
        }
    }
    if payloads.is_empty() {
        return Err(Error::InvalidData);
    }
    run(cancel, async {
        for (kind, data) in payloads {
            transmit(device, target, kind, data, overlay, cancel).await?;
        }
        Ok(())
    })?;
    Ok(SyncReport {
        remote_changed: true,
        legacy_conservative: true,
        ..Default::default()
    })
}

pub(super) async fn transmit(
    device: &Device,
    target: SocketAddrV4,
    kind: Kind,
    data: Vec<u8>,
    overlay: bool,
    cancel: &AtomicBool,
) -> Result<(), Error> {
    let data = zeroize::Zeroizing::new(data);
    if !kind.valid(&data) {
        return Err(Error::InvalidData);
    }
    let client = http()?;
    // 设备重启或地址被 DHCP 重新分配后，不沿用先前的发送确认。
    let current = info(&client, target).await?;
    if current.id != device.id || current.platform != device.platform {
        return Err(Error::DeviceChanged);
    }
    if cancel.load(Ordering::Acquire) {
        return Err(Error::Cancelled);
    }
    let path = kind.endpoint();
    let url = if kind.is_account() || kind == Kind::WebDavConfig {
        format!("http://{target}{path}")
    } else {
        format!("http://{target}{path}?overlay={}", u8::from(overlay))
    };
    let result = request(
        client
            .post(url)
            .header("Content-Type", "application/json; charset=utf-8")
            .body(data.as_slice().to_vec()),
    )
    .await?;
    if result["status"] == true {
        Ok(())
    } else {
        Err(Error::Rejected)
    }
}
