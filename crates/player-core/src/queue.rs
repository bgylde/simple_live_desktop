use std::collections::VecDeque;
use std::num::NonZeroUsize;
use std::sync::{Arc, Condvar, Mutex, Weak};

trait Cancel: Send + Sync {
    fn cancel(&self);
}

/// 每次打开对应一个独立令牌。只有会话控制器能取消它。
/// None 表示已经取消，避免「检查取消」与「开始等待」之间丢失通知。
pub struct Cancellation {
    queues: Mutex<Option<Vec<Weak<dyn Cancel>>>>,
    cancelled: Condvar,
}

impl Cancellation {
    pub(crate) fn new() -> Self {
        Self {
            queues: Mutex::new(Some(Vec::new())),
            cancelled: Condvar::new(),
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.queues.lock().unwrap().is_none()
    }

    /// 只允许后台工作线程等待。
    pub fn wait(&self) {
        let queues = self.queues.lock().unwrap();
        drop(self.cancelled.wait_while(queues, |q| q.is_some()).unwrap());
    }

    pub fn queue<T: Send + 'static>(&self, capacity: NonZeroUsize) -> Arc<BoundedQueue<T>> {
        let queue = Arc::new(BoundedQueue {
            capacity: capacity.get(),
            items: Mutex::new(Some(VecDeque::new())),
            readable: Condvar::new(),
            writable: Condvar::new(),
        });
        if let Some(queues) = self.queues.lock().unwrap().as_mut() {
            queues.retain(|q| q.strong_count() > 0);
            let target: Arc<dyn Cancel> = queue.clone();
            queues.push(Arc::downgrade(&target));
        } else {
            queue.cancel();
        }
        queue
    }

    pub(crate) fn cancel(&self) {
        let queues = self.queues.lock().unwrap().take();
        self.cancelled.notify_all();
        for queue in queues.into_iter().flatten().filter_map(|q| q.upgrade()) {
            queue.cancel();
        }
    }
}

/// 单个会话代号内的有界 FIFO。满时阻塞生产者，取消时双方均被唤醒。
pub struct BoundedQueue<T> {
    capacity: usize,
    items: Mutex<Option<VecDeque<T>>>,
    readable: Condvar,
    writable: Condvar,
}

impl<T> BoundedQueue<T> {
    /// 取消时把未能入队的对象交还调用者。
    pub fn push(&self, item: T) -> Result<(), T> {
        let mut guard = self.items.lock().unwrap();
        while let Some(items) = guard.as_mut() {
            if items.len() < self.capacity {
                items.push_back(item);
                self.readable.notify_one();
                return Ok(());
            }
            guard = self.writable.wait(guard).unwrap();
        }
        Err(item)
    }

    /// 取消后返回 None。文件 EOF 必须通过队列中的显式消息排空。
    pub fn pop(&self) -> Option<T> {
        let mut guard = self.items.lock().unwrap();
        while let Some(items) = guard.as_mut() {
            if let Some(item) = items.pop_front() {
                self.writable.notify_one();
                return Some(item);
            }
            guard = self.readable.wait(guard).unwrap();
        }
        None
    }

    pub fn depth(&self) -> usize {
        self.items.lock().unwrap().as_ref().map_or(0, VecDeque::len)
    }
}

impl<T: Send> Cancel for BoundedQueue<T> {
    fn cancel(&self) {
        let pending = self.items.lock().unwrap().take();
        self.readable.notify_all();
        self.writable.notify_all();
        // 任意帧析构函数都在锁外执行。
        drop(pending);
    }
}
