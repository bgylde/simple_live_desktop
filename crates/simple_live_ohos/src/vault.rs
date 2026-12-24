use simple_live_ffi::login::AccountVault;
use std::ffi::{CStr, CString, c_char};
use std::sync::RwLock;

pub type LoadFn = unsafe extern "C" fn(*const c_char, *mut *mut u8, *mut usize) -> i32;
pub type StoreFn = unsafe extern "C" fn(*const c_char, *const u8, usize) -> i32;
pub type RemoveFn = unsafe extern "C" fn(*const c_char) -> i32;
pub type FreeFn = unsafe extern "C" fn(*mut u8, usize);

#[derive(Clone, Copy)]
struct VaultCallbacks {
    load: LoadFn,
    store: StoreFn,
    remove: RemoveFn,
    free: FreeFn,
}

static CALLBACKS: RwLock<Option<VaultCallbacks>> = RwLock::new(None);

pub const WEBDAV_PASSWORD_KEY: &str = "webdav_password_v2";

/// 注册来自宿主 C++ HUKS 模块的加密凭据回调。
///
/// # Safety
/// 所有非空函数指针必须在进程生命周期内保持有效，且内部需保证线程安全；
/// `free_fn` 必须能够安全释放由 `load_fn` 分配的内存块。
pub unsafe fn register_callbacks(
    load: Option<LoadFn>,
    store: Option<StoreFn>,
    remove: Option<RemoveFn>,
    free: Option<FreeFn>,
) {
    let mut guard = CALLBACKS.write().unwrap_or_else(|e| e.into_inner());
    *guard = match (load, store, remove, free) {
        (Some(load), Some(store), Some(remove), Some(free)) => Some(VaultCallbacks {
            load,
            store,
            remove,
            free,
        }),
        _ => None,
    };
}

fn callbacks() -> Option<VaultCallbacks> {
    *CALLBACKS.read().unwrap_or_else(|e| e.into_inner())
}

pub fn load_secret(key: &str) -> Option<Vec<u8>> {
    let cb = callbacks()?;
    let c_key = CString::new(key).ok()?;
    let mut ptr: *mut u8 = std::ptr::null_mut();
    let mut len: usize = 0;
    // SAFETY: callbacks are registered as thread-safe host functions.
    let rc = unsafe { (cb.load)(c_key.as_ptr(), &mut ptr, &mut len) };
    if rc == 0 {
        if !ptr.is_null() {
            unsafe { (cb.free)(ptr, len) };
        }
        return Some(Vec::new());
    }
    if rc < 0 {
        if !ptr.is_null() {
            unsafe { (cb.free)(ptr, len) };
        }
        return None;
    }
    if ptr.is_null() && len > 0 {
        return None;
    }
    let bytes = if len == 0 {
        Vec::new()
    } else {
        unsafe { std::slice::from_raw_parts(ptr, len) }.to_vec()
    };
    if !ptr.is_null() {
        unsafe { (cb.free)(ptr, len) };
    }
    Some(bytes)
}

pub fn store_secret(key: &str, data: &[u8]) -> bool {
    let Some(cb) = callbacks() else {
        return false;
    };
    let Ok(c_key) = CString::new(key) else {
        return false;
    };
    // SAFETY: data slice is valid for the duration of the synchronous call.
    let rc = unsafe { (cb.store)(c_key.as_ptr(), data.as_ptr(), data.len()) };
    rc >= 0
}

pub fn remove_secret(key: &str) -> bool {
    let Some(cb) = callbacks() else {
        return false;
    };
    let Ok(c_key) = CString::new(key) else {
        return false;
    };
    // SAFETY: c_key is valid NUL-terminated UTF-8.
    let rc = unsafe { (cb.remove)(c_key.as_ptr()) };
    rc >= 0
}

pub fn site_vault_key(site: &str) -> String {
    format!("account_{site}")
}

pub struct HostAccountVault;

impl AccountVault for HostAccountVault {
    fn load(&self, site: String) -> Option<Vec<u8>> {
        load_secret(&site_vault_key(&site))
    }

    fn store(&self, site: String, secret: Vec<u8>) -> bool {
        let ok = store_secret(&site_vault_key(&site), &secret);
        drop(secret);
        ok
    }

    fn remove(&self, site: String) -> bool {
        remove_secret(&site_vault_key(&site))
    }
}

pub fn box_account_vault() -> Box<dyn AccountVault> {
    Box::new(HostAccountVault)
}

pub fn load_webdav_password() -> Option<Vec<u8>> {
    load_secret(WEBDAV_PASSWORD_KEY)
}

pub fn store_webdav_password(password: &[u8]) -> bool {
    store_secret(WEBDAV_PASSWORD_KEY, password)
}

pub fn remove_webdav_password() -> bool {
    remove_secret(WEBDAV_PASSWORD_KEY)
}

pub fn has_webdav_password() -> bool {
    load_secret(WEBDAV_PASSWORD_KEY).is_some_and(|v| !v.is_empty())
}

pub unsafe fn cstr_to_str<'a>(ptr: *const c_char) -> Option<&'a str> {
    if ptr.is_null() {
        return None;
    }
    // SAFETY: caller guarantees NUL-terminated UTF-8 C string for the call duration.
    unsafe { CStr::from_ptr(ptr) }.to_str().ok()
}
