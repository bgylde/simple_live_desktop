//! 每个慢刷新窗口一只可重新设定的高精度计时器。提前重新设定不会排在上次睡眠后面。
use futures_channel::oneshot;
use std::{
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    sync::{Arc, Mutex},
    time::Instant,
};
use windows::Win32::{
    Foundation::{HANDLE, WAIT_OBJECT_0},
    System::Threading::{
        CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateEventW, CreateWaitableTimerExW, INFINITE,
        SetEvent, SetWaitableTimer, TIMER_ALL_ACCESS, WaitForMultipleObjects,
    },
};

struct Signal {
    due: Instant,
    send: oneshot::Sender<Instant>,
}

#[derive(Default)]
struct Slot {
    pending: Option<Signal>,
    stopped: bool,
}

struct Shared {
    timer: OwnedHandle,
    stop: OwnedHandle,
    slot: Mutex<Slot>,
}

fn handle(h: &OwnedHandle) -> HANDLE {
    HANDLE(h.as_raw_handle())
}

impl Shared {
    fn arm(&self, due: Instant) -> bool {
        // Win32 的负值为 100 ns 单位的相对时间，不受系统时钟校准影响。
        let ticks = due
            .saturating_duration_since(Instant::now())
            .as_nanos()
            .div_ceil(100);
        let relative = -(ticks.clamp(1, i64::MAX as u128) as i64);
        // SAFETY: 借用本实例的计时器，无 APC 回调，内核在返回前读取相对时间。
        unsafe { SetWaitableTimer(handle(&self.timer), &relative, 0, None, None, false).is_ok() }
    }

    fn run(&self) {
        let handles = [handle(&self.stop), handle(&self.timer)];
        loop {
            // SAFETY: 工作线程持有 Shared 的强引用，两个句柄直到等待返回后仍有效。
            let result = unsafe { WaitForMultipleObjects(&handles, false, INFINITE) };
            if result.0 != WAIT_OBJECT_0.0 + 1 {
                return;
            }
            let now = Instant::now();
            let Ok(mut slot) = self.slot.lock() else {
                return;
            };
            let Some(signal) = slot.pending.as_ref() else {
                continue;
            };
            // 上个信号刚到时前台可能已经设定下一期限。此时绝不能提前发送新信号。
            if now < signal.due && self.arm(signal.due) {
                continue;
            }
            let alarm = slot.pending.take();
            drop(slot);
            if let Some(signal) = alarm
                && now >= signal.due
            {
                let _ = signal.send.send(now);
            }
        }
    }
}

pub(super) struct Alarm(Arc<Shared>);

impl Alarm {
    pub fn start() -> Option<Arc<Self>> {
        // SAFETY: 两个匿名对象均由当前进程创建。各自只移交给一个 OwnedHandle。
        let (timer, stop) = unsafe {
            let timer = CreateWaitableTimerExW(
                None,
                None,
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                TIMER_ALL_ACCESS.0,
            )
            .ok()?;
            let timer = OwnedHandle::from_raw_handle(timer.0);
            let stop = CreateEventW(None, true, false, None).ok()?;
            (timer, OwnedHandle::from_raw_handle(stop.0))
        };
        let shared = Arc::new(Shared {
            timer,
            stop,
            slot: Mutex::default(),
        });
        let worker = shared.clone();
        std::thread::Builder::new()
            .name("video-alarm".into())
            .stack_size(128 * 1024)
            .spawn(move || {
                worker.run();
                // 任何退出路径（包括内核等待失败）都不能再接收新期限。
                if let Ok(mut slot) = worker.slot.lock() {
                    slot.stopped = true;
                    let pending = slot.pending.take();
                    drop(slot);
                    drop(pending);
                }
            })
            .ok()?;
        Some(Arc::new(Self(shared)))
    }

    // 界面线程从不等待锁。失败时由 GPUI 的下一帧继续检查。
    pub fn schedule(&self, due: Instant) -> Option<oneshot::Receiver<Instant>> {
        let (send, recv) = oneshot::channel();
        let mut slot = self.0.slot.try_lock().ok()?;
        if slot.stopped || !self.0.arm(due) {
            return None;
        }
        let previous = slot.pending.replace(Signal { due, send });
        drop(slot);
        drop(previous);
        Some(recv)
    }
}

impl Drop for Alarm {
    fn drop(&mut self) {
        // SAFETY: stop 仍归 Shared 所有，优先中断内核等待。工作线程不持有窗口或帧。
        let _ = unsafe { SetEvent(handle(&self.0.stop)) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn replaces_future_deadline_and_stops_with_pending_alarm() {
        let timer = Alarm::start().unwrap();
        let distant = Instant::now() + Duration::from_secs(10);
        let mut old = timer.schedule(distant).unwrap();
        let due = Instant::now() + Duration::from_millis(5);
        let mut first = timer.schedule(due).unwrap();
        assert!(old.try_recv().is_err());
        let limit = Instant::now() + Duration::from_secs(2);
        loop {
            if let Some(at) = first.try_recv().unwrap() {
                assert!(at >= due && at < limit);
                break;
            }
            assert!(Instant::now() < limit);
            std::thread::sleep(Duration::from_millis(1));
        }
        let mut pending = timer.schedule(distant).unwrap();
        let weak = Arc::downgrade(&timer.0);
        drop(timer);
        while weak.strong_count() > 0 || pending.try_recv().is_ok() {
            assert!(Instant::now() < limit);
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}
