//! 斗鱼网页登录 Cookie。仅保存在系统凭据服务，不写入数据库、导出或日志。
use std::{
    collections::BTreeMap,
    fmt,
    sync::{RwLock, RwLockReadGuard},
};
use zeroize::Zeroizing;

#[cfg(all(
    not(test),
    not(target_env = "ohos"),
    any(windows, target_os = "macos", target_os = "linux")
))]
const SERVICE: &str = "simple_live_desktop/Douyu/v1";
#[cfg(all(
    not(test),
    not(target_env = "ohos"),
    any(windows, target_os = "macos", target_os = "linux")
))]
const ACCOUNT: &str = "Douyu";
const MAX_COOKIE_BYTES: usize = 4096;
// keyring 的 set_secret 按字节写入 Windows Generic 凭据，受 CRED_MAX_CREDENTIAL_BLOB_SIZE 限制。
const MAX_SAVED_BYTES: usize = if cfg!(windows) {
    2560
} else {
    MAX_COOKIE_BYTES
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Empty,
    Malformed,
    Incomplete,
    TooLong,
    Storage,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Empty => "请输入斗鱼网页 Cookie",
            Self::Malformed => "Cookie 格式无效，请粘贴斗鱼网页请求头中的 Cookie 值",
            Self::Incomplete => "Cookie 缺少 acf_uid 或 acf_auth，请先从已登录的斗鱼网页复制",
            Self::TooLong => "斗鱼 Cookie 过长，请只复制登录和设备相关字段",
            Self::Storage => "无法访问系统凭据服务，请检查访问权限",
        })
    }
}

impl std::error::Error for Error {}

fn token_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte)
}

fn valid_device_id(value: &str) -> bool {
    !value.is_empty() && value.len() <= 36 && value.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

#[derive(Clone)]
pub(super) struct Cookie {
    pub(super) header: Zeroizing<String>,
    pub(super) device: Option<String>,
}

// 只保留取流使用的字段，系统凭据和网页请求共用同一份规范化结果。
fn parse(raw: &str) -> Result<Cookie, Error> {
    let mut value = raw.trim();
    if value.len() >= 7 && value.as_bytes()[..7].eq_ignore_ascii_case(b"cookie:") {
        value = value[7..].trim_start();
    }
    if value.is_empty() {
        return Err(Error::Empty);
    }
    if value.len() > MAX_COOKIE_BYTES {
        return Err(Error::TooLong);
    }
    if value.bytes().any(|byte| byte.is_ascii_control()) {
        return Err(Error::Malformed);
    }
    let mut pairs = BTreeMap::new();
    for field in value.split(';') {
        let field = field.trim();
        if field.is_empty() {
            continue;
        }
        let Some((name, value)) = field.split_once('=') else {
            return Err(Error::Malformed);
        };
        let name = name.trim();
        let value = value.trim();
        if name.is_empty() || !name.bytes().all(token_byte) {
            return Err(Error::Malformed);
        }
        if !name.starts_with("acf_") && name != "dy_did" {
            continue;
        }
        if pairs.insert(name, value).is_some_and(|old| old != value) {
            return Err(Error::Malformed);
        }
    }
    if ["acf_auth", "acf_uid"]
        .into_iter()
        .any(|key| pairs.get(key).is_none_or(|v| v.is_empty()))
    {
        return Err(Error::Incomplete);
    }
    let device = ["dy_did", "acf_did"]
        .into_iter()
        .find_map(|key| pairs.get(key).copied().filter(|v| valid_device_id(v)))
        .map(str::to_owned);
    let mut header = Zeroizing::new(String::with_capacity(value.len() + pairs.len()));
    for (name, value) in pairs {
        if !header.is_empty() {
            header.push_str("; ");
        }
        header.push_str(name);
        header.push('=');
        header.push_str(value);
    }
    if header.len() > MAX_SAVED_BYTES {
        return Err(Error::TooLong);
    }
    Ok(Cookie { header, device })
}

#[derive(Default)]
struct Jar(RwLock<Option<Cookie>>);

impl Jar {
    fn read(&self) -> RwLockReadGuard<'_, Option<Cookie>> {
        self.0
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn replace(&self, cookie: Option<Cookie>) {
        *self
            .0
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = cookie;
    }
}

static JAR: Jar = Jar(RwLock::new(None));

trait Vault {
    fn read(&self) -> Result<Option<Zeroizing<Vec<u8>>>, Error>;
    fn write(&self, value: &[u8]) -> Result<(), Error>;
    fn delete(&self) -> Result<(), Error>;
}

struct SystemVault;

#[cfg(all(windows, not(test)))]
mod windows_vault {
    use super::*;
    use keyring::{credential::CredentialApi, windows::WinCredential};

    fn item() -> Result<WinCredential, Error> {
        WinCredential::new_with_target(Some(SERVICE), "simple_live_desktop", ACCOUNT)
            .map_err(|_| Error::Storage)
    }

    impl Vault for SystemVault {
        fn read(&self) -> Result<Option<Zeroizing<Vec<u8>>>, Error> {
            match item()?.get_secret() {
                Ok(bytes) => Ok(Some(Zeroizing::new(bytes))),
                Err(keyring::Error::NoEntry) => Ok(None),
                Err(_) => Err(Error::Storage),
            }
        }

        fn write(&self, value: &[u8]) -> Result<(), Error> {
            item()?.set_secret(value).map_err(|_| Error::Storage)
        }

        fn delete(&self) -> Result<(), Error> {
            match item()?.delete_credential() {
                Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
                Err(_) => Err(Error::Storage),
            }
        }
    }
}

#[cfg(all(target_os = "macos", not(test)))]
mod macos_vault {
    use super::*;
    use security_framework::passwords::{
        PasswordOptions, delete_generic_password, generic_password, set_generic_password,
    };

    const ITEM_NOT_FOUND: i32 = -25300;

    impl Vault for SystemVault {
        fn read(&self) -> Result<Option<Zeroizing<Vec<u8>>>, Error> {
            let options = PasswordOptions::new_generic_password(SERVICE, ACCOUNT);
            match generic_password(options) {
                Ok(bytes) => Ok(Some(Zeroizing::new(bytes))),
                Err(error) if error.code() == ITEM_NOT_FOUND => Ok(None),
                Err(_) => Err(Error::Storage),
            }
        }

        fn write(&self, value: &[u8]) -> Result<(), Error> {
            set_generic_password(SERVICE, ACCOUNT, value).map_err(|_| Error::Storage)
        }

        fn delete(&self) -> Result<(), Error> {
            match delete_generic_password(SERVICE, ACCOUNT) {
                Ok(()) => Ok(()),
                Err(error) if error.code() == ITEM_NOT_FOUND => Ok(()),
                Err(_) => Err(Error::Storage),
            }
        }
    }
}

#[cfg(all(target_os = "linux", not(target_env = "ohos"), not(test)))]
mod linux_vault {
    use super::*;
    use oo7::dbus::{Collection, Item, Service};
    use std::time::Duration;

    const ATTRS: [(&str, &str); 2] = [("service", SERVICE), ("username", ACCOUNT)];
    const DEADLINE: Duration = Duration::from_secs(8);

    fn storage(_: oo7::dbus::Error) -> Error {
        Error::Storage
    }

    fn access<T>(task: impl Future<Output = Result<T, Error>>) -> Result<T, Error> {
        smol::block_on(smol::future::or(task, async {
            smol::Timer::after(DEADLINE).await;
            Err(Error::Storage)
        }))
    }

    async fn find() -> Result<(Collection, Option<Item>), Error> {
        let service = Service::encrypted().await.map_err(storage)?;
        let collection = service
            .with_alias(Service::DEFAULT_COLLECTION)
            .await
            .map_err(storage)?
            .ok_or(Error::Storage)?;
        if collection.is_locked().await.map_err(storage)? {
            return Err(Error::Storage);
        }
        let mut items = collection.search_items(&ATTRS).await.map_err(storage)?;
        if items.len() > 1 {
            return Err(Error::Storage);
        }
        Ok((collection, items.pop()))
    }

    impl Vault for SystemVault {
        fn read(&self) -> Result<Option<Zeroizing<Vec<u8>>>, Error> {
            access(async {
                let (_, Some(item)) = find().await? else {
                    return Ok(None);
                };
                let secret = item.secret().await.map_err(storage)?;
                Ok(Some(Zeroizing::new(secret.to_vec())))
            })
        }

        fn write(&self, value: &[u8]) -> Result<(), Error> {
            access(async {
                let (collection, item) = find().await?;
                if let Some(item) = item {
                    item.set_secret(value).await.map_err(storage)?;
                } else {
                    collection
                        .create_item("Simple Live 斗鱼", &ATTRS, value, true, None)
                        .await
                        .map_err(storage)?;
                }
                Ok(())
            })
        }

        fn delete(&self) -> Result<(), Error> {
            access(async {
                if let (_, Some(item)) = find().await? {
                    item.delete(None).await.map_err(storage)?;
                }
                Ok(())
            })
        }
    }
}

// 单元测试使用独立的内存凭据，禁止访问用户的系统凭据。
#[cfg(any(
    test,
    target_env = "ohos",
    not(any(windows, target_os = "macos", target_os = "linux"))
))]
impl Vault for SystemVault {
    fn read(&self) -> Result<Option<Zeroizing<Vec<u8>>>, Error> {
        Err(Error::Storage)
    }
    fn write(&self, _: &[u8]) -> Result<(), Error> {
        Err(Error::Storage)
    }
    fn delete(&self) -> Result<(), Error> {
        Err(Error::Storage)
    }
}

fn restore_from<V: Vault>(vault: &V, jar: &Jar) -> Result<bool, Error> {
    let saved = vault.read()?;
    let cookie = match saved.as_deref() {
        Some(bytes) => {
            let header = std::str::from_utf8(bytes).map_err(|_| Error::Malformed)?;
            Some(parse(header)?)
        }
        None => None,
    };
    let configured = cookie.is_some();
    jar.replace(cookie);
    Ok(configured)
}

fn save_to<V: Vault>(vault: &V, jar: &Jar, raw: &str) -> Result<(), Error> {
    let cookie = parse(raw)?;
    vault.write(cookie.header.as_bytes())?;
    jar.replace(Some(cookie));
    Ok(())
}

fn forget_in<V: Vault>(vault: &V, jar: &Jar) -> Result<(), Error> {
    vault.delete()?;
    jar.replace(None);
    Ok(())
}

pub fn restore() -> Result<bool, Error> {
    restore_from(&SystemVault, &JAR)
}

pub fn save(raw: &str) -> Result<(), Error> {
    save_to(&SystemVault, &JAR, raw)
}

pub fn clear() -> Result<(), Error> {
    forget_in(&SystemVault, &JAR)
}

pub(super) fn snapshot() -> Option<Cookie> {
    JAR.read().clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[derive(Default)]
    struct Memory(RefCell<Option<Zeroizing<Vec<u8>>>>);

    impl Vault for Memory {
        fn read(&self) -> Result<Option<Zeroizing<Vec<u8>>>, Error> {
            Ok(self.0.borrow().clone())
        }
        fn write(&self, value: &[u8]) -> Result<(), Error> {
            self.0.replace(Some(Zeroizing::new(value.to_vec())));
            Ok(())
        }
        fn delete(&self) -> Result<(), Error> {
            self.0.replace(None);
            Ok(())
        }
    }

    #[test]
    fn accepts_a_header_value_and_filters_playback_cookie() {
        let cookie = parse(
            " Cookie: acf_uid=42; acf_auth=a%2Fb==; acf_did=deviceA; dy_did=deviceB; \
             PHPSESSID=other; acf_uid=42; ",
        )
        .unwrap();
        assert_eq!(
            cookie.header.as_str(),
            "acf_auth=a%2Fb==; acf_did=deviceA; acf_uid=42; dy_did=deviceB"
        );
        assert_eq!(cookie.device.as_deref(), Some("deviceB"));
        assert_eq!(
            parse("acf_uid=42; acf_auth=x; acf_did=acf42; dy_did=bad/value")
                .unwrap()
                .device
                .as_deref(),
            Some("acf42")
        );
    }

    #[test]
    fn rejects_incomplete_or_malformed_cookie_without_echoing_it() {
        for invalid in [
            "",
            "acf_uid=42",
            "acf_uid=; acf_auth=x",
            "acf_uid=1; acf_auth=x; acf_uid=2",
            "acf_uid=1; acf_auth=x; missing",
            "acf uid=1; acf_auth=x",
            "acf_uid=1; acf_auth=x\r\nInjected: value",
            "acf_uid=1;\r\nacf_auth=x",
            "acf_uid=1; acf_auth=x; bad=with\u{7f}control",
        ] {
            assert!(parse(invalid).is_err());
        }
        let Err(error) = parse("acf_auth=secret-value") else {
            panic!("未拒绝缺少用户标识的 Cookie");
        };
        assert!(!error.to_string().contains("secret-value"));
        assert_eq!(error, Error::Incomplete);
        assert_eq!(parse("  ").err(), Some(Error::Empty));
        assert_eq!(
            parse(&"a".repeat(MAX_COOKIE_BYTES + 1)).err(),
            Some(Error::TooLong)
        );
    }

    #[test]
    fn storage_limit_applies_after_filtering_and_adding_separators() {
        let vault = Memory::default();
        let jar = Jar::default();
        let prefix = "acf_uid=42;acf_auth=";
        let raw = format!("{prefix}{}", "x".repeat(MAX_SAVED_BYTES - prefix.len() - 1));
        save_to(&vault, &jar, &raw).unwrap();
        let saved = vault.read().unwrap().unwrap();
        assert_eq!(saved.len(), MAX_SAVED_BYTES);
        assert_eq!(save_to(&vault, &jar, &(raw + "x")), Err(Error::TooLong));
        assert_eq!(vault.read().unwrap().unwrap().as_slice(), saved.as_slice());

        let raw = format!("{prefix}ok; other={}", "y".repeat(3000));
        save_to(&vault, &jar, &raw).unwrap();
        assert_eq!(
            vault.read().unwrap().unwrap().as_slice(),
            b"acf_auth=ok; acf_uid=42"
        );
    }

    #[test]
    fn saved_cookie_restores_and_clears_without_touching_failed_state() {
        let vault = Memory::default();
        let jar = Jar::default();
        let raw = "acf_uid=42; acf_auth=a%2Fb==; dy_did=device";
        save_to(&vault, &jar, raw).unwrap();
        assert!(jar.read().is_some());
        let restored = Jar::default();
        assert!(restore_from(&vault, &restored).unwrap());
        assert_eq!(
            restored.read().as_ref().unwrap().device.as_deref(),
            Some("device")
        );

        assert_eq!(
            save_to(&vault, &restored, "not a cookie").unwrap_err(),
            Error::Malformed
        );
        assert_eq!(
            restored.read().as_ref().unwrap().device.as_deref(),
            Some("device")
        );
        forget_in(&vault, &restored).unwrap();
        assert!(!restore_from(&vault, &restored).unwrap());
        assert!(restored.read().is_none());
        assert!(jar.read().is_some());
    }
}
