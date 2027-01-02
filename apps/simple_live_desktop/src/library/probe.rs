//! 整个窗口共用少量阻塞线程。翻页替换待办队列，旧代正在执行的 HTTP 也收到取消信号。
use super::super::{LIBRARY_PAGE_SIZE, SITES, browsing_adapter};
use simple_live_sites::{AccountHub, FollowPreview, SiteError, SiteResult};
use std::{
    collections::VecDeque,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use tokio::sync::mpsc;

#[cfg(test)]
mod tests;

const WORKERS: usize = 3;
const INTERVAL: Duration = Duration::from_millis(250);
const COOLDOWN: Duration = Duration::from_secs(90);
const BACKOFF: Duration = Duration::from_secs(30);
const FAILURE_LIMIT: u8 = 3;

#[derive(Clone, Eq, Hash, PartialEq)]
pub(super) struct Key {
    pub site: usize,
    pub id: String,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub(super) enum Status {
    Pending,
    Unknown,
    Live,
    Offline,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Self::Pending => "查询中",
            Self::Unknown => "状态未知",
            Self::Live => "直播中",
            Self::Offline => "未开播",
        }
    }
}

pub(super) struct Reply {
    pub index: usize,
    pub key: Key,
    pub status: Status,
    pub preview: Option<FollowPreview>,
}

struct Job {
    index: usize,
    key: Key,
    stop: Arc<AtomicBool>,
    output: mpsc::Sender<Reply>,
}

#[derive(Clone, Copy)]
struct SiteHealth {
    blocked_until: Instant,
    failures: u8,
}

impl SiteHealth {
    fn observe<T>(&mut self, result: &SiteResult<T>, now: Instant) -> Status {
        match result {
            Err(
                SiteError::RateLimited | SiteError::Forbidden | SiteError::VerificationRequired,
            ) => {
                self.blocked_until = now + COOLDOWN;
            }
            Err(SiteError::Timeout | SiteError::Network) => {
                self.failures += 1;
                if self.failures < FAILURE_LIMIT {
                    return Status::Unknown;
                }
                // 并行返回的超时不能缩短站点明确要求的冷却期。
                self.blocked_until = self.blocked_until.max(now + BACKOFF);
            }
            Err(SiteError::Cancelled) => return Status::Unknown,
            _ => {}
        }
        self.failures = 0;
        match result {
            Ok(_) => Status::Unknown,
            Err(_) => Status::Unknown,
        }
    }

    fn observe_preview(
        &mut self,
        result: SiteResult<FollowPreview>,
        now: Instant,
    ) -> (Status, Option<FollowPreview>) {
        let status = match &result {
            Ok(preview) => {
                self.failures = 0;
                if preview.live {
                    Status::Live
                } else {
                    Status::Offline
                }
            }
            Err(_) => self.observe(&result, now),
        };
        (status, result.ok())
    }
}

struct Queue {
    waiting: VecDeque<Job>,
    closed: bool,
    next: Instant,
    sites: [SiteHealth; SITES.len()],
}

struct Shared {
    queue: Mutex<Queue>,
    available: Condvar,
    gap: Duration,
}

impl Shared {
    fn take(&self) -> Option<(Job, bool)> {
        let mut queue = self.queue.lock().unwrap();
        while !queue.closed {
            let Some(job) = queue.waiting.front() else {
                queue = self.available.wait(queue).unwrap();
                continue;
            };
            if job.stop.load(Ordering::Acquire) {
                queue.waiting.pop_front();
                continue;
            }
            let now = Instant::now();
            let blocked = queue.sites[job.key.site].blocked_until > now;
            if !blocked && queue.next > now {
                let pause = queue.next - now;
                queue = self.available.wait_timeout(queue, pause).unwrap().0;
                continue;
            }
            if !blocked {
                queue.next = now + self.gap;
            }
            return Some((queue.waiting.pop_front().unwrap(), blocked));
        }
        None
    }
}

type Lookup = dyn Fn(&Key, &AtomicBool) -> SiteResult<FollowPreview> + Send + Sync;

pub(super) struct Pool(Arc<Shared>);

impl Pool {
    pub fn new(hub: Arc<AccountHub>) -> Option<Self> {
        Self::start(
            INTERVAL,
            Arc::new(move |key, stop| {
                // 线程池跨页面复用，执行时才读取当前账号。
                let site = browsing_adapter(key.site, &hub).ok_or(SiteError::Unsupported)?;
                site.follow_preview(&key.id, stop)
            }),
        )
    }

    fn start(gap: Duration, lookup: Arc<Lookup>) -> Option<Self> {
        let now = Instant::now();
        let pool = Self(Arc::new(Shared {
            queue: Mutex::new(Queue {
                waiting: VecDeque::new(),
                closed: false,
                next: now,
                sites: [SiteHealth {
                    blocked_until: now,
                    failures: 0,
                }; SITES.len()],
            }),
            available: Condvar::new(),
            gap,
        }));
        for _ in 0..WORKERS {
            let shared = pool.0.clone();
            let lookup = lookup.clone();
            thread::Builder::new()
                .name("simple_live_favorite".into())
                .spawn(move || {
                    while let Some((job, blocked)) = shared.take() {
                        if job.stop.load(Ordering::Acquire) {
                            continue;
                        }
                        let (status, preview) = if blocked {
                            (Status::Unknown, None)
                        } else {
                            let result = lookup(&job.key, &job.stop);
                            if job.stop.load(Ordering::Acquire) {
                                continue;
                            }
                            shared.queue.lock().unwrap().sites[job.key.site]
                                .observe_preview(result, Instant::now())
                        };
                        if !job.stop.load(Ordering::Acquire) {
                            let _ = job.output.blocking_send(Reply {
                                index: job.index,
                                key: job.key,
                                status,
                                preview,
                            });
                        }
                    }
                })
                .ok()?;
        }
        Some(pool)
    }

    pub fn submit(&self, keys: Vec<(usize, Key)>, stop: Arc<AtomicBool>) -> mpsc::Receiver<Reply> {
        let (tx, rx) = mpsc::channel(LIBRARY_PAGE_SIZE);
        let mut queue = self.0.queue.lock().unwrap();
        queue.waiting.clear();
        queue.waiting.extend(
            keys.into_iter()
                .take(LIBRARY_PAGE_SIZE)
                .map(|(index, key)| Job {
                    index,
                    key,
                    stop: stop.clone(),
                    output: tx.clone(),
                }),
        );
        self.0.available.notify_all();
        rx
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        let mut queue = self.0.queue.lock().unwrap();
        queue.closed = true;
        queue.waiting.clear();
        self.0.available.notify_all();
    }
}
