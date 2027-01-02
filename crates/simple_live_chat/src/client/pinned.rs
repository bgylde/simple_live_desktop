//! 同一 Chat 在重连间保留去重状态。HTTP 工作只在已注册连接的 select 中轮询。
use super::{Client, Error, Events, MAX_RESPONSE, OPEN, read_response, unix_time};
use crate::{
    Message,
    douyu::voice::{VoiceRequest, Voices},
    huya::headline::Headlines,
};
use futures_util::future::BoxFuture;
use std::{future::pending, sync::Arc, time::Instant};
use tokio::time::{sleep_until, timeout};

#[derive(Clone)]
pub(super) enum Query {
    Voice(Arc<VoiceRequest>),
    Headline(Arc<[u8]>),
}

type Response = BoxFuture<'static, Result<Vec<u8>, Error>>;
type Loader = Box<dyn Fn(Query) -> Response + Send>;

#[derive(Default)]
pub(super) struct Recovery {
    pub voices: Option<Voices>,
    pub headlines: Option<Headlines>,
    load: Option<Loader>,
    flight: Option<(Query, Response)>,
}

impl Recovery {
    pub fn new(http: Option<Client>) -> Self {
        let Some(http) = http else {
            return Self::default();
        };
        Self::with_loader(move |query| {
            let task = fetch(http.clone(), query);
            Box::pin(async move { timeout(OPEN, task).await.map_err(|_| Error::Timeout)? })
        })
    }

    pub fn with_loader(load: impl Fn(Query) -> Response + Send + 'static) -> Self {
        Self {
            load: Some(Box::new(load)),
            ..Self::default()
        }
    }

    fn start(&mut self, query: Query) {
        self.flight = self.load.as_ref().map(|load| (query.clone(), load(query)));
    }

    pub fn douyu(&mut self, room: u64) {
        let voices = self.voices.get_or_insert_with(|| Voices::new(room));
        let request = voices.connect();
        self.start(Query::Voice(request));
    }

    pub fn huya(&mut self, presenter: Option<u64>) {
        if self.headlines.as_ref().map(Headlines::presenter) != presenter {
            self.headlines = presenter.and_then(Headlines::new);
        }
        if let Some(board) = &mut self.headlines {
            let request = board.request();
            self.start(Query::Headline(request));
        }
    }

    pub fn disconnect(&mut self) {
        self.flight = None;
        if let Some(voices) = &mut self.voices {
            voices.disconnect();
        }
        if let Some(board) = &mut self.headlines {
            board.disconnect();
        }
    }

    // socket、心跳先就绪时只丢弃本次等待，保留在途请求及其连接身份。
    pub async fn advance(&mut self, events: &Events) {
        if self.flight.is_none() {
            let Some(voices) = &mut self.voices else {
                return pending().await;
            };
            let Some(due) = voices.next_due() else {
                return pending().await;
            };
            sleep_until(due.into()).await;
            let Some(request) = voices.take_due(Instant::now()) else {
                return;
            };
            self.start(Query::Voice(request));
        }
        let Some((query, response)) = self.flight.as_mut() else {
            return;
        };
        let data = response.await.ok();
        let emit = |card| events.publish(Message::Pinned(card));
        match query {
            Query::Voice(request) => {
                let value = data.and_then(|body| serde_json::from_slice(&body).ok());
                if let Some(voices) = &mut self.voices {
                    let _ = voices.finish(request, value.as_ref(), unix_time(), emit);
                }
            }
            Query::Headline(request) => {
                if let Some(board) = &mut self.headlines {
                    let _ = board.initial(
                        request,
                        data.as_deref().unwrap_or_default(),
                        unix_time(),
                        emit,
                    );
                }
            }
        }
        self.flight = None;
    }
}

async fn fetch(http: Client, query: Query) -> Result<Vec<u8>, Error> {
    let request = match query {
        Query::Headline(body) => http
            .post("https://wup.huya.com/")
            .header("Content-Type", "application/octet-stream")
            .body(body.to_vec()),
        Query::Voice(batch) => {
            let referer = format!("https://www.douyu.com/{}", batch.room);
            let request = if batch.ids.is_empty() {
                http.get("https://www.douyu.com/japi/revenuenc/web/voiceDanmu/play/queryQueue")
                    .query(&[("rid", batch.room)])
            } else {
                detail_request(&http, &batch, &referer).await?
            };
            request
                .header("Referer", referer)
                .header("X-Requested-With", "XMLHttpRequest")
        }
    };
    read_response(request, MAX_RESPONSE).await
}

// H5 详情接口要求本次匿名请求的防伪字段。只向同一官方域名回传，不读账号或跨请求保存。
async fn detail_request(
    http: &Client,
    batch: &VoiceRequest,
    referer: &str,
) -> Result<reqwest::RequestBuilder, Error> {
    let response = http
        .get("https://www.douyu.com/curl/csrfNlApi/getCsrfCookie")
        .header("Referer", referer)
        .header("X-Requested-With", "XMLHttpRequest")
        .send()
        .await
        .map_err(super::http_error)?;
    if !response.status().is_success() {
        return Err(Error::Denied);
    }
    let field = response
        .headers()
        .get_all(reqwest::header::SET_COOKIE)
        .iter()
        .find_map(|raw| {
            raw.to_str()
                .ok()?
                .split(';')
                .next()?
                .trim()
                .strip_prefix("acf_ccn=")
                .filter(|value| !value.is_empty() && value.len() <= 256)
        })
        .ok_or(Error::Denied)?;
    let mut header = reqwest::header::HeaderValue::from_str(&format!("acf_ccn={field}"))
        .map_err(|_| Error::Protocol)?;
    header.set_sensitive(true);
    Ok(http
        .post("https://www.douyu.com/japi/revenuenc/web/voiceDanmu/play/batchVoiceDetail")
        .header(reqwest::header::COOKIE, header)
        .form(&[
            ("rid", batch.room.to_string()),
            ("recordIdList", batch.ids.join(",")),
            ("ctn", field.to_owned()),
        ]))
}
