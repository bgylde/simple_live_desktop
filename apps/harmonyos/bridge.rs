//! H1 离线试验。由 tools/harmony-check.py 将本文件与根工作区的 rlib 链接。
#![deny(unsafe_op_in_unsafe_fn)]

use simple_live_danmaku::{Kind, MAX_BATCH, MAX_TEXT_BYTES, sample_message};
use simple_live_ffi::{SiteRequest, contract_sample};
use std::{
    collections::BTreeMap,
    mem::{align_of, offset_of, size_of},
    panic::catch_unwind,
    ptr, slice, str,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
};

const ABI_VERSION: u32 = 1;
const MAX_SESSIONS: usize = 32;

#[derive(Debug, PartialEq)]
#[repr(u32)]
enum Error {
    Version = 1,
    Invalid,
    Capacity,
    Utf8,
    TooLong,
    NotFound,
    Cancelled,
    Closed,
    Busy,
    Internal,
}
type Result<T> = std::result::Result<T, Error>;

fn boundary(call: impl FnOnce() -> Result<()> + std::panic::UnwindSafe) -> u32 {
    match catch_unwind(call) {
        Ok(Ok(())) => 0,
        Ok(Err(error)) => error as u32,
        Err(_) => Error::Internal as u32,
    }
}

#[repr(C)]
pub struct Batch {
    abi_version: u32,
    stride: u32,
    count: u32,
    capacity_bytes: u32,
    text_bytes: u32,
    text_capacity_bytes: u32,
}

#[repr(C)]
pub struct Row {
    offset: u32,
    length: u32,
    role: u32,
    value: u32,
}

const _: () = {
    assert!(size_of::<Batch>() == 24 && align_of::<Batch>() == 4);
    assert!(offset_of!(Batch, capacity_bytes) == 12 && offset_of!(Batch, text_bytes) == 16);
    assert!(size_of::<Row>() == 16 && align_of::<Row>() == 4);
    assert!(offset_of!(Row, role) == 8 && offset_of!(Row, value) == 12);
    assert!(MAX_BATCH >= 64 && MAX_BATCH * MAX_TEXT_BYTES <= u32::MAX as usize);
};

struct Session {
    request: Arc<SiteRequest>,
    cancelled: AtomicBool,
}

impl Session {
    fn check(&self) -> Result<()> {
        if self.cancelled.load(Ordering::Acquire) {
            return Err(Error::Cancelled);
        }
        Ok(())
    }

    fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        self.request.cancel();
    }
}

struct Registry {
    last: u64,
    sessions: BTreeMap<u64, Arc<Session>>,
}

static REGISTRY: Mutex<Registry> = Mutex::new(Registry {
    last: 0,
    sessions: BTreeMap::new(),
});

fn registry() -> Result<MutexGuard<'static, Registry>> {
    REGISTRY.lock().map_err(|_| Error::Internal)
}

impl Registry {
    fn get(&self, id: u64) -> Result<&Arc<Session>> {
        let session = self.sessions.get(&id).ok_or(Error::Closed)?;
        session.check()?;
        Ok(session)
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn slh_abi_version() -> u32 {
    ABI_VERSION
}

/// 共享核心版本由工作区统一提供，与本桥的数据布局版本分别演进。
#[unsafe(no_mangle)]
pub extern "C" fn slh_core_api_version() -> u32 {
    simple_live_ffi::core_api_version()
}

/// # Safety
/// room_id 必须在本次调用内可读 len 字节，out 独占且可写一个对齐的 u64。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn slh_open(
    version: u32,
    room_id: *const u8,
    len: u32,
    out: *mut u64,
) -> u32 {
    boundary(|| {
        if version != ABI_VERSION {
            return Err(Error::Version);
        }
        if out.is_null() || !out.is_aligned() || room_id.is_null() || len == 0 {
            return Err(Error::Invalid);
        }
        if len as usize > MAX_TEXT_BYTES {
            return Err(Error::TooLong);
        }
        // SAFETY: 长度有界，调用者承诺本次借用的输入区有效。
        let bytes = unsafe { slice::from_raw_parts(room_id, len as usize) };
        if str::from_utf8(bytes).map_err(|_| Error::Utf8)? != contract_sample().room.id {
            return Err(Error::NotFound);
        }
        let mut owner = registry()?;
        if owner.sessions.len() >= MAX_SESSIONS {
            return Err(Error::Busy);
        }
        let id = owner.last.checked_add(1).ok_or(Error::Busy)?;
        owner.last = id;
        owner.sessions.insert(
            id,
            Arc::new(Session {
                request: SiteRequest::new(),
                cancelled: AtomicBool::new(false),
            }),
        );
        // SAFETY: out 有效并已检查对齐，成功后才将句柄交给调用方。
        unsafe { out.write(id) };
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn slh_cancel(handle: u64) -> u32 {
    boundary(|| {
        registry()?
            .sessions
            .get(&handle)
            .ok_or(Error::Closed)?
            .cancel();
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn slh_close(handle: u64) -> u32 {
    boundary(|| {
        let mut owner = registry()?;
        if handle == 0 || handle > owner.last {
            return Err(Error::Closed);
        }
        if let Some(session) = owner.sessions.remove(&handle) {
            session.cancel();
        }
        Ok(())
    })
}

#[derive(Default)]
struct Payload {
    rows: Vec<Row>,
    text: Vec<u8>,
}

impl Payload {
    fn push(&mut self, role: u32, value: u32, text: &str) -> Result<()> {
        if text.len() > MAX_TEXT_BYTES || self.rows.len() >= MAX_BATCH {
            return Err(Error::TooLong);
        }
        self.rows.push(Row {
            offset: self.text.len() as u32,
            length: text.len() as u32,
            role,
            value,
        });
        self.text.extend_from_slice(text.as_bytes());
        Ok(())
    }

    fn query(session: &Session, query: u32) -> Result<Self> {
        let mut output = Self::default();
        match query {
            1 => {
                let room = contract_sample().room;
                output.push(1, 0, &room.site)?;
                output.push(2, 0, &room.id)?;
                output.push(3, room.live.into(), &room.title)?;
                // 仅供 H1 选择器联调，无站点线路或播放票据。
                output.push(4, 1, "原画")?;
                output.push(4, 2, "高清")?;
            }
            2 => {
                for msg in contract_sample().items {
                    let role = match msg.placement.as_str() {
                        "scroll" => 5,
                        "top" => 6,
                        "bottom" => 7,
                        _ => return Err(Error::Internal),
                    };
                    output.push(role, msg.color as u32, &msg.text)?;
                }
            }
            3 => {
                for id in 0..64 {
                    session.check()?;
                    let msg = sample_message(42, id);
                    let role = match msg.kind {
                        Kind::Scroll => 5,
                        Kind::Top => 6,
                        Kind::Bottom => 7,
                    };
                    output.push(role, 0xff00_0000 | msg.style.rgb, &msg.text)?;
                }
            }
            _ => return Err(Error::Invalid),
        }
        Ok(output)
    }
}

// 只在最终提交时短暂持锁。句柄从不复用，关闭或取消后旧任务不能再写调用方的内存。
fn commit(id: u64, publish: impl FnOnce() -> Result<()>) -> Result<()> {
    let owner = registry()?;
    owner.get(id)?;
    publish()
}

/// # Safety
/// header、rows、text 必须是独占、互不重叠的可写区，实际容量至少等于所声明的容量。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn slh_read(
    handle: u64,
    query: u32,
    header_bytes: u32,
    header: *mut Batch,
    rows: *mut Row,
    text: *mut u8,
) -> u32 {
    boundary(|| {
        if header_bytes as usize != size_of::<Batch>() || header.is_null() || !header.is_aligned() {
            return Err(Error::Invalid);
        }
        // SAFETY: 已检查指针对齐和声明长度，调用方承诺可独占借用。
        let header = unsafe { &mut *header };
        if header.abi_version != ABI_VERSION {
            return Err(Error::Version);
        }
        if header.stride as usize != size_of::<Row>() {
            return Err(Error::Invalid);
        }
        let session = registry()?.get(handle)?.clone();
        let payload = Payload::query(&session, query)?;
        let count = payload.rows.len() as u32;
        let bytes = count.checked_mul(header.stride).ok_or(Error::TooLong)?;
        let text_bytes = payload.text.len() as u32;
        commit(handle, || {
            if header.capacity_bytes < bytes || header.text_capacity_bytes < text_bytes {
                header.count = count;
                header.text_bytes = text_bytes;
                return Err(Error::Capacity);
            }
            if rows.is_null() || !rows.is_aligned() || text.is_null() {
                return Err(Error::Invalid);
            }
            // SAFETY: 容量和对齐均已核对，调用方缓冲区不会与本次临时向量重叠。
            unsafe {
                ptr::copy_nonoverlapping(payload.rows.as_ptr(), rows, payload.rows.len());
                ptr::copy_nonoverlapping(payload.text.as_ptr(), text, payload.text.len());
            }
            header.count = count;
            header.text_bytes = text_bytes;
            Ok(())
        })
    })
}

#[cfg(test)]
mod tests;
