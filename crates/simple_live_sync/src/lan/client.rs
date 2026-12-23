use super::{Device, Error, HTTP_PORT, Kind, TIMEOUT, discovery::local};
use reqwest::{Client, RequestBuilder, redirect, retry};
use serde_json::Value;
use std::{
    net::{Ipv4Addr, SocketAddrV4},
    sync::atomic::{AtomicBool, Ordering},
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

fn http() -> Result<Client, Error> {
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
        .timeout(TIMEOUT)
        .build()
        .map_err(|_| Error::Network)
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

/// 发送哔哩哔哩会话 Cookie 至已确认的局域网对端。发送缓冲退出即清零。
pub fn send_bili_account(device: &Device, cookie: &str, cancel: &AtomicBool) -> Result<(), Error> {
    send_account(device, Kind::BiliAccount, cookie, cancel)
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
    let url = if kind.is_account() {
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
