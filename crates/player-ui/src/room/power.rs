//! 一个可见的播放窗口至多持有一组电源请求。只在状态变化时调用 Windows。
use std::{
    sync::{Arc, Condvar, Mutex},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::HANDLE,
        System::{
            Power::{
                PowerClearRequest, PowerCreateRequest, PowerRequestDisplayRequired,
                PowerRequestSystemRequired, PowerSetRequest,
            },
            SystemServices::POWER_REQUEST_CONTEXT_VERSION,
            Threading::{POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0},
        },
    },
    core::{Owned, PWSTR, Result},
};

#[derive(Default, Clone, Copy, Debug)]
pub(super) struct Counters {
    pub active: bool,
    pub release_pending: bool,
    pub acquired: u64,
    pub released: u64,
    pub errors: u64,
    pub max_call: Duration,
}

// HANDLE 只在所属的电源工作线程上使用，唯一所有者负责所有成功调用的对称清理。
struct Request(Owned<HANDLE>);

impl Request {
    fn acquire() -> Result<Self> {
        let mut reason: Vec<u16> = format!("{} 正在播放视频\0", simple_live_fluent::APP_NAME)
            .encode_utf16()
            .collect();
        let context = REASON_CONTEXT {
            Version: POWER_REQUEST_CONTEXT_VERSION,
            Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
            Reason: REASON_CONTEXT_0 {
                SimpleReasonString: PWSTR(reason.as_mut_ptr()),
            },
        };
        // SAFETY: context 指向本次同步调用内有效的 UTF-16 零结尾字符串，
        // PowerCreateRequest 返回的独占句柄只转交 Owned 一次。失败路径也会关闭句柄。
        let handle = unsafe { Owned::new(PowerCreateRequest(&context)?) };
        // SAFETY: 句柄仍由 handle 持有。显示请求失败时先撤销已成功的系统请求。
        unsafe {
            PowerSetRequest(*handle, PowerRequestSystemRequired)?;
            if let Err(e) = PowerSetRequest(*handle, PowerRequestDisplayRequired) {
                let _ = PowerClearRequest(*handle, PowerRequestSystemRequired);
                return Err(e);
            }
        }
        Ok(Self(handle))
    }

    fn release(self) -> Result<()> {
        // SAFETY: 仅成功取得两种请求的对象能调用本方法。两种均尝试撤销，
        // 随后由 Owned 调用 CloseHandle，任何清理错误均不影响播放器退出。
        unsafe {
            let display = PowerClearRequest(*self.0, PowerRequestDisplayRequired);
            let system = PowerClearRequest(*self.0, PowerRequestSystemRequired);
            display.and(system)
        }
    }
}

#[derive(Default)]
struct Lease {
    request: Option<Request>,
    wanted: bool,
    pub counters: Counters,
}

impl Lease {
    pub fn update(&mut self, wanted: bool) {
        if self.wanted == wanted {
            return;
        }
        self.wanted = wanted;
        // 申请失败时继续播放，下一次暂停恢复或重新显示时再试。
        let start = Instant::now();
        let result = if wanted {
            Request::acquire().map(|request| {
                self.request = Some(request);
                self.counters.acquired += 1;
            })
        } else if let Some(request) = self.request.take() {
            request.release().map(|()| self.counters.released += 1)
        } else {
            Ok(())
        };
        self.counters.max_call = self.counters.max_call.max(start.elapsed());
        self.counters.active = self.request.is_some();
        if let Err(e) = result {
            self.counters.errors += 1;
            eprintln!("display_request wanted={wanted} code={}", e.code().0);
        }
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.update(false);
    }
}

#[derive(Default)]
struct State {
    wanted: bool,
    closed: bool,
    finished: bool,
    counters: Counters,
}

type Shared = Arc<(Mutex<State>, Condvar)>;

// 只保留最新意图。电源服务调用可能阻塞，调用期间必须放开锁，绝不阻塞视频提交。
fn run(shared: Shared, mut apply: impl FnMut(bool) -> Counters) {
    let (state, ready) = &*shared;
    let mut previous = false;
    loop {
        let guard = state.lock().unwrap();
        let guard = ready
            .wait_while(guard, |s| !s.closed && s.wanted == previous)
            .unwrap();
        let closing = guard.closed;
        previous = guard.wanted && !closing;
        drop(guard);
        let counters = apply(previous);
        let mut guard = state.lock().unwrap();
        guard.counters = counters;
        if closing {
            guard.finished = true;
            ready.notify_all();
            return;
        }
    }
}

#[derive(Default)]
pub(super) struct KeepAwake {
    shared: Shared,
    task: Option<JoinHandle<()>>,
    wanted: bool,
}

impl KeepAwake {
    pub fn counters(&self) -> Counters {
        let state = self.shared.0.lock().unwrap();
        Counters {
            release_pending: state.closed && !state.finished,
            ..state.counters
        }
    }

    // 在媒体打开阶段建立等待线程，不在首次成功提交后的状态更新里创建线程。
    // wanted 初始为 false，只有可见窗口真正开始播放才会创建系统请求。
    pub fn prepare(&mut self) {
        if self.task.is_some() || self.shared.0.lock().unwrap().closed {
            return;
        }
        let shared = self.shared.clone();
        match thread::Builder::new()
            .name("player-display-request".into())
            .spawn(move || {
                let mut lease = Lease::default();
                run(shared, |desired| {
                    lease.update(desired);
                    lease.counters
                });
            }) {
            Ok(handle) => self.task = Some(handle),
            Err(_) => self.shared.0.lock().unwrap().counters.errors += 1,
        }
    }

    pub fn update(&mut self, wanted: bool) {
        if self.wanted == wanted {
            return;
        }
        self.wanted = wanted;
        if wanted && self.task.is_none() {
            self.prepare();
        }
        self.shared.0.lock().unwrap().wanted = wanted;
        self.shared.1.notify_one();
    }

    // 关窗只给最终计数留很短的等待时间。慢调用由持有 HANDLE 的线程自行完成，
    // summary 必须明确标记未完成，不能让 GPUI 无限期等待系统电源服务。
    pub fn shutdown(&mut self) {
        let Some(task) = self.task.take() else { return };
        let (state, ready) = &*self.shared;
        let mut guard = state.lock().unwrap();
        guard.closed = true;
        ready.notify_one();
        let (guard, _) = ready
            .wait_timeout_while(guard, Duration::from_millis(20), |s| !s.finished)
            .unwrap();
        drop(guard);
        if task.is_finished() && task.join().is_err() {
            state.lock().unwrap().counters.errors += 1;
        }
    }
}

impl Drop for KeepAwake {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preparing_a_never_played_session_never_holds_a_request() {
        let mut power = KeepAwake::default();
        power.prepare();
        let thread = power.task.as_ref().unwrap().thread().id();
        power.prepare();
        assert_eq!(power.task.as_ref().unwrap().thread().id(), thread);
        assert!(!power.counters().active);
        power.shutdown();
        power.prepare();
        assert!(power.task.is_none());
        let counters = power.counters();
        assert_eq!(
            (counters.acquired, counters.released, counters.errors),
            (0, 0, 0)
        );
    }

    #[test]
    fn closing_during_acquire_coalesces_pending_changes_and_releases() {
        let mut power = KeepAwake::default();
        let shared = power.shared.clone();
        let (started, wait) = std::sync::mpsc::channel();
        let (resume, blocked) = std::sync::mpsc::channel();
        let task = thread::spawn(move || {
            let mut counters = Counters::default();
            run(shared, |wanted| {
                if wanted {
                    started.send(()).unwrap();
                    blocked.recv_timeout(Duration::from_secs(2)).unwrap();
                    counters.acquired += 1;
                } else if counters.active {
                    counters.released += 1;
                }
                counters.active = wanted;
                counters
            });
        });
        power.task = Some(task);
        power.update(true);
        wait.recv_timeout(Duration::from_secs(2)).unwrap();
        for _ in 0..1000 {
            power.update(false);
            power.update(true);
        }
        assert!(!power.counters().active);
        power.shutdown();
        assert!(power.counters().release_pending);
        resume.send(()).unwrap();
        let (state, ready) = &*power.shared;
        let (guard, _) = ready
            .wait_timeout_while(state.lock().unwrap(), Duration::from_secs(2), |s| {
                !s.finished
            })
            .unwrap();
        assert!(guard.finished);
        drop(guard);
        let counters = power.counters();
        assert!(!counters.release_pending);
        assert_eq!(
            (counters.acquired, counters.released, counters.errors),
            (1, 1, 0)
        );
        assert!(!counters.active);
    }

    #[test]
    #[ignore = "需要 Windows 电源请求 API，调用后立即释放"]
    fn repeated_playing_does_not_stack_power_requests() {
        let mut power = Lease::default();
        for cycle in 1..=3 {
            for _ in 0..100 {
                power.update(true);
            }
            assert!(power.counters.active);
            assert_eq!(power.counters.acquired, cycle);
            power.update(false);
            power.update(false);
            assert!(!power.counters.active);
            assert_eq!(power.counters.released, cycle);
            assert_eq!(power.counters.errors, 0);
        }
    }
}
