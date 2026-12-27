use crate::{INVALID, LiveStream, NetError, Reject, hls::Hls};
use bytes::{Buf, Bytes};
use reqwest::{Client, ClientBuilder, Response, header, redirect, retry};
use std::{
    error::Error,
    pin::pin,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::runtime::{Builder, Runtime};

#[cfg(test)]
mod tests;

const OPEN: Duration = Duration::from_secs(8);
const IDLE: Duration = Duration::from_secs(5);
const CANCEL_POLL: Duration = Duration::from_millis(20);
const CANCELLED: NetError = NetError::new("cancelled", None);
const TIMEOUT: NetError = NetError::new("timeout", None);
const NETWORK: NetError = NetError::new("network", None);
const MAX_REDIRECTS: u8 = 3;

/// 仅允许这些解封装器读取匿名、无寻址能力的字节流。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Container {
    Flv,
    MpegTs,
    FragmentedMp4,
}

enum Input {
    Flv(Box<Response>),
    Hls(Box<Hls>),
}

enum FlvBatch {
    First,
    Active,
    Eof,
    Failed(NetError),
}

/// 由输入线程独占的连接。只保留当前 HTTP 数据块中尚未交给解封装器的后缀。
pub struct Stream {
    input: Input,
    remaining: Bytes,
    batch: FlvBatch,
    driver: Driver,
}

impl Stream {
    pub fn open(source: &LiveStream, cancel: Arc<AtomicBool>) -> Result<Self, NetError> {
        Self::open_until(source, cancel, Instant::now() + OPEN)
    }

    /// 允许调用方把同一截止时刻传给连接和容器探测。
    pub fn open_until(
        source: &LiveStream,
        cancel: Arc<AtomicBool>,
        deadline: Instant,
    ) -> Result<Self, NetError> {
        Self::connect(source, cancel, deadline, Client::builder())
    }

    fn connect(
        source: &LiveStream,
        cancel: Arc<AtomicBool>,
        deadline: Instant,
        client: ClientBuilder,
    ) -> Result<Self, NetError> {
        let deadline = deadline.min(Instant::now() + OPEN);
        check(&cancel, deadline)?;
        if source.expired() {
            return Err(NetError::new("expired", None));
        }
        let driver = Driver::new(cancel)?;
        let input = driver.wait(deadline, async {
            let client = if source.site_redirects() {
                client.dns_resolver(Arc::new(crate::public::PublicDns::for_host(
                    source.url.domain(),
                )))
            } else {
                client
            };
            let client = client
                .http1_only()
                .no_proxy()
                .pool_max_idle_per_host(usize::from(source.is_hls()))
                .no_gzip()
                .no_brotli()
                .no_deflate()
                .no_zstd()
                .redirect(redirect::Policy::none())
                .referer(false)
                .retry(retry::never())
                .build()
                .map_err(classify)?;
            if source.is_hls() {
                Ok(Input::Hls(Box::new(
                    Hls::open(client, source, &driver.cancel, deadline).await?,
                )))
            } else {
                let response = request(
                    &client,
                    source,
                    source.url.clone(),
                    None,
                    &driver.cancel,
                    deadline,
                )
                .await?;
                Ok(Input::Flv(Box::new(response)))
            }
        })?;
        Ok(Self {
            input,
            remaining: Bytes::new(),
            batch: FlvBatch::First,
            driver,
        })
    }

    pub fn container(&self) -> Container {
        match &self.input {
            Input::Flv(_) => Container::Flv,
            Input::Hls(h) => h.container(),
        }
    }

    pub fn idle_timeout(&self) -> Duration {
        match &self.input {
            Input::Flv(_) => IDLE,
            Input::Hls(h) => h.idle_timeout(),
        }
    }

    pub fn read(&mut self, buf: &mut [u8]) -> Result<usize, NetError> {
        self.read_until(buf, Instant::now() + self.idle_timeout())
    }

    /// Android 的每次短读都会经过一次绑定。首块立即交付，后续 FLV 小块共用
    /// 一个 16 ms 的合并窗口。HLS 仍由原读取路径管理分片与刷新期限。
    pub fn read_batched(&mut self, buf: &mut [u8]) -> Result<usize, NetError> {
        let mut n = self.read(buf)?;
        let Input::Flv(response) = &mut self.input else {
            return Ok(n);
        };
        if n == 0 {
            return Ok(0);
        }
        if matches!(self.batch, FlvBatch::First) {
            self.batch = FlvBatch::Active;
            return Ok(n);
        }
        if n == buf.len() {
            return Ok(n);
        }
        // 合并到期只结束本批，不是网络超时。取消仍由驱动检查，不能吞掉断流前的尾包。
        let now = Instant::now();
        let until = now + Duration::from_millis(16);
        self.driver.wait(now + IDLE, async {
            while n < buf.len() && Instant::now() < until {
                match tokio::time::timeout_at(until.into(), chunk(response)).await {
                    Err(_) => break,
                    Ok(Ok(Some(mut bytes))) => {
                        let count = bytes.len().min(buf.len() - n);
                        bytes.copy_to_slice(&mut buf[n..n + count]);
                        n += count;
                        self.remaining = bytes;
                    }
                    Ok(Ok(None)) => {
                        self.batch = FlvBatch::Eof;
                        break;
                    }
                    Ok(Err(error)) => {
                        self.batch = FlvBatch::Failed(error);
                        break;
                    }
                }
            }
            Ok(n)
        })
    }

    pub fn read_until(&mut self, buf: &mut [u8], deadline: Instant) -> Result<usize, NetError> {
        let deadline = deadline.min(Instant::now() + self.idle_timeout());
        check(&self.driver.cancel, deadline)?;
        if buf.is_empty() {
            return Ok(0);
        }
        match self.batch {
            FlvBatch::Eof => return Ok(0),
            FlvBatch::Failed(error) => return Err(error),
            _ => {}
        }
        if self.remaining.is_empty() {
            let Some(chunk) = self.driver.wait(deadline, async {
                match &mut self.input {
                    Input::Flv(response) => chunk(response).await,
                    Input::Hls(h) => h.chunk(&self.driver.cancel, deadline).await,
                }
            })?
            else {
                return Ok(0);
            };
            self.remaining = chunk;
        }
        let n = buf.len().min(self.remaining.len());
        self.remaining.copy_to_slice(&mut buf[..n]);
        Ok(n)
    }
}

pub(crate) async fn chunk(response: &mut Response) -> Result<Option<Bytes>, NetError> {
    while let Some(bytes) = response.chunk().await.map_err(classify)? {
        if !bytes.is_empty() {
            return Ok(Some(bytes));
        }
    }
    Ok(None)
}

pub(crate) async fn request(
    client: &Client,
    source: &LiveStream,
    mut url: reqwest::Url,
    range: Option<(u64, u64)>,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<Response, NetError> {
    let mut trusted = true;
    for hop in 0..=MAX_REDIRECTS {
        check(cancel, deadline)?;
        if source.expired() {
            return Err(NetError::new("expired", None));
        }
        let mut request = client
            .get(url.clone())
            .headers(source.request_headers(&url, &mut trusted));
        if source.is_hls() {
            request = request.header(header::ACCEPT_ENCODING, "identity");
        }
        if let Some((first, last)) = range {
            request = request.header(header::RANGE, format!("bytes={first}-{last}"));
        }
        let response = request.send().await.map_err(classify)?;
        let code = response.status().as_u16();
        match code {
            200 if range.is_none() => return Ok(response),
            206 if range.is_some() => return Ok(response),
            301 | 302 | 303 | 307 | 308 => {
                let rejected = |reason| NetError::rejected(code, reason);
                if hop == MAX_REDIRECTS {
                    return Err(rejected(Reject::Limit));
                }
                let mut locations = response.headers().get_all(header::LOCATION).iter();
                let next = locations
                    .next()
                    .and_then(|v| v.to_str().ok())
                    .ok_or_else(|| rejected(Reject::Format))?;
                if locations.next().is_some() {
                    return Err(rejected(Reject::Format));
                }
                url = source.redirect(&url, next).map_err(rejected)?;
            }
            _ => {
                let kind = match code {
                    401 | 403 => "forbidden",
                    404 => "not_found",
                    408 => "timeout",
                    429 | 500..=599 => "network",
                    _ => "invalid_input",
                };
                return Err(NetError::new(kind, Some(i32::from(code))));
            }
        }
    }
    Err(INVALID)
}

fn classify(err: reqwest::Error) -> NetError {
    if err.is_timeout() {
        return TIMEOUT;
    }
    let mut next = err.source();
    while let Some(source) = next {
        if let Some(error) = source.downcast_ref::<NetError>() {
            return *error;
        }
        if source.is::<rustls::Error>() {
            return NetError::new("tls", None);
        }
        next = if let Some(io) = source.downcast_ref::<std::io::Error>() {
            io.get_ref().map(|e| e as &dyn Error)
        } else {
            source.source()
        };
    }
    NETWORK
}

fn check(cancel: &AtomicBool, deadline: Instant) -> Result<(), NetError> {
    if cancel.load(Ordering::Acquire) {
        Err(CANCELLED)
    } else if Instant::now() >= deadline {
        Err(TIMEOUT)
    } else {
        Ok(())
    }
}

struct Driver {
    runtime: Option<Runtime>,
    cancel: Arc<AtomicBool>,
}

impl Driver {
    fn new(cancel: Arc<AtomicBool>) -> Result<Self, NetError> {
        let runtime = Builder::new_current_thread()
            .enable_io()
            .enable_time()
            .build()
            .map_err(|_| NETWORK)?;
        Ok(Self {
            runtime: Some(runtime),
            cancel,
        })
    }

    // 同一个 future 跨短等待复用，不重复发送请求，绝对截止时间不被重定向或空数据包延长。
    fn wait<T>(
        &self,
        deadline: Instant,
        task: impl Future<Output = Result<T, NetError>>,
    ) -> Result<T, NetError> {
        self.runtime.as_ref().ok_or(NETWORK)?.block_on(async {
            let mut task = pin!(task);
            loop {
                check(&self.cancel, deadline)?;
                let wake = deadline.min(Instant::now() + CANCEL_POLL);
                if let Ok(result) = tokio::time::timeout_at(wake.into(), task.as_mut()).await {
                    check(&self.cancel, deadline)?;
                    return result;
                }
            }
        })
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        if let Some(rt) = self.runtime.take() {
            // 系统 getaddrinfo 可能仍在后台阻塞。丢弃异步请求及连接，不让退出等待系统解析。
            rt.shutdown_background();
        }
    }
}
