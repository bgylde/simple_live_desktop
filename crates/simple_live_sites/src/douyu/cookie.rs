//! 斗鱼网页登录 Cookie。仅保存在系统凭据服务，不写入数据库、导出或日志。
use std::{
    collections::BTreeMap,
    fmt,
    sync::{OnceLock, RwLock},
};
use zeroize::Zeroizing;

const SERVICE: &str = "simple_live_desktop/Douyu/v1";
const ACCOUNT: &str = "Douyu";
const MAX_COOKIE_BYTES: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Empty,
    Malformed,
    Incomplete,
    Storage,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Empty => "请输入斗鱼网页 Cookie",
            Self::Malformed => "Cookie 格式无效，请粘贴斗鱼网页请求头中的 Cookie 值",
            Self::Incomplete => "Cookie 缺少 acf_uid 或 acf_auth，请先从已登录的斗鱼网页复制",
            Self::Storage => "无法访问系统凭据服务，斗鱼 Cookie 未保存",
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

// Cookie 只发往斗鱼自己的网页接口。规范化还避免把换行、分号或同名冲突带入请求头。
fn normalize(raw: &str) -> Result<Zeroizing<String>, Error> {
    let mut value = raw.trim();
    if value.len() >= 7 && value.as_bytes()[..7].eq_ignore_ascii_case(b"cookie:") {
        value = value[7..].trim_start();
    }
    if value.is_empty() {
        return Err(Error::Empty);
    }
    if value.len() > MAX_COOKIE_BYTES {
        return Err(Error::Malformed);
    }
    let mut pairs: BTreeMap<String, Zeroizing<String>> = BTreeMap::new();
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
        if name.is_empty()
            || !name.bytes().all(token_byte)
            || value
                .bytes()
                .any(|byte| byte.is_ascii_control() || byte == b';')
        {
            return Err(Error::Malformed);
        }
        if let Some(previous) = pairs.get(name) {
            if previous.as_str() != value {
                return Err(Error::Malformed);
            }
            continue;
        }
        pairs.insert(name.to_owned(), Zeroizing::new(value.to_owned()));
    }
    if pairs.is_empty() {
        return Err(Error::Empty);
    }
    if !pairs.get("acf_auth").is_some_and(|value| !value.is_empty())
        || !pairs.get("acf_uid").is_some_and(|value| !value.is_empty())
    {
        return Err(Error::Incomplete);
    }
    let mut header = Zeroizing::new(String::with_capacity(value.len()));
    for (index, (name, value)) in pairs.iter().enumerate() {
        if index > 0 {
            header.push_str("; ");
        }
        header.push_str(name);
        header.push('=');
        header.push_str(value);
    }
    Ok(header)
}

#[derive(Clone)]
struct Cookie {
    playback: Option<Zeroizing<String>>,
    device: Option<String>,
}

impl Cookie {
    fn from_normalized(header: &str) -> Self {
        let pairs: BTreeMap<&str, &str> = header
            .split("; ")
            .filter_map(|field| field.split_once('='))
            .collect();
        let mut playback = String::new();
        for (name, value) in &pairs {
            if name.starts_with("acf_") || *name == "dy_did" {
                if !playback.is_empty() {
                    playback.push_str("; ");
                }
                playback.push_str(name);
                playback.push('=');
                playback.push_str(value);
            }
        }
        let device = ["dy_did", "acf_did"]
            .into_iter()
            .find_map(|key| {
                pairs
                    .get(key)
                    .copied()
                    .filter(|value| valid_device_id(value))
            })
            .map(str::to_owned);
        Self {
            playback: (!playback.is_empty()).then(|| Zeroizing::new(playback)),
            device,
        }
    }

    fn device(&self) -> Option<String> {
        self.device.clone()
    }
}

#[derive(Default)]
struct Jar {
    current: RwLock<Option<Cookie>>,
}

impl Jar {
    fn load(&self) -> Option<Cookie> {
        self.current
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    fn replace(&self, cookie: Option<Cookie>) {
        *self
            .current
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = cookie;
    }
}

static JAR: OnceLock<Jar> = OnceLock::new();

fn jar() -> &'static Jar {
    JAR.get_or_init(Jar::default)
}

trait Vault {
    fn read(&self) -> Result<Option<Zeroizing<Vec<u8>>>, Error>;
    fn write(&self, value: &[u8]) -> Result<(), Error>;
    fn delete(&self) -> Result<(), Error>;
}

#[cfg(any(not(target_os = "linux"), test))]
struct SystemVault;
#[cfg(all(target_os = "linux", not(test)))]
use linux_vault::LinuxVault as SystemVault;

#[cfg(windows)]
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

// 只有用户保存过 Cookie 才会访问系统凭据项；测试使用内存 Vault。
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

#[cfg(target_os = "linux")]
mod linux_vault {
    use super::*;
    use oo7::dbus::{Collection, Item, Service};
    use std::time::Duration;

    pub(super) struct LinuxVault;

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

    impl Vault for LinuxVault {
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

#[cfg(all(
    not(windows),
    any(test, not(any(target_os = "macos", target_os = "linux")))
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
            let header = normalize(header).map_err(|_| Error::Malformed)?;
            Some(Cookie::from_normalized(&header))
        }
        None => None,
    };
    let configured = cookie.is_some();
    jar.replace(cookie);
    Ok(configured)
}

fn save_to<V: Vault>(vault: &V, jar: &Jar, raw: &str) -> Result<(), Error> {
    let header = normalize(raw)?;
    vault.write(header.as_bytes())?;
    jar.replace(Some(Cookie::from_normalized(&header)));
    Ok(())
}

fn forget_in<V: Vault>(vault: &V, jar: &Jar) -> Result<(), Error> {
    vault.delete()?;
    jar.replace(None);
    Ok(())
}

pub fn configured() -> bool {
    jar().load().is_some()
}

pub fn restore() -> Result<bool, Error> {
    restore_from(&SystemVault, jar())
}

pub fn validate(raw: &str) -> Result<(), Error> {
    normalize(raw).map(|_| ())
}

pub fn save(raw: &str) -> Result<(), Error> {
    save_to(&SystemVault, jar(), raw)
}

pub fn clear() -> Result<(), Error> {
    forget_in(&SystemVault, jar())
}

pub(super) fn playback_header() -> Option<Zeroizing<String>> {
    jar().load()?.playback
}

pub(super) fn device_id() -> Option<String> {
    jar().load()?.device()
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

    fn parse_cookie(raw: &str) -> Cookie {
        let header = normalize(raw).unwrap();
        Cookie::from_normalized(&header)
    }

    #[test]
    fn accepts_a_header_value_and_filters_playback_cookie() {
        assert!(!SERVICE.is_empty() && !ACCOUNT.is_empty());
        let header = normalize(
            " Cookie: acf_uid=42; acf_auth=a%2Fb==; acf_did=deviceA; dy_did=deviceB; \
             PHPSESSID=other; acf_uid=42; ",
        )
        .unwrap();
        assert_eq!(
            header.as_str(),
            "PHPSESSID=other; acf_auth=a%2Fb==; acf_did=deviceA; acf_uid=42; dy_did=deviceB"
        );
        let cookie = Cookie::from_normalized(&header);
        assert_eq!(
            cookie.playback.as_ref().map(|value| value.as_str()),
            Some("acf_auth=a%2Fb==; acf_did=deviceA; acf_uid=42; dy_did=deviceB")
        );
        assert_eq!(cookie.device(), Some("deviceB".into()));
        assert_eq!(
            parse_cookie("acf_uid=42; acf_auth=x; acf_did=acf42; dy_did=bad/value").device(),
            Some("acf42".into())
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
            "acf_uid=1; acf_auth=x; bad=with\u{7f}control",
        ] {
            assert!(normalize(invalid).is_err(), "{invalid:?}");
        }
        let error = normalize("acf_auth=secret-value").unwrap_err();
        assert!(!error.to_string().contains("secret-value"));
        assert_eq!(error, Error::Incomplete);
        assert_eq!(normalize("  ").unwrap_err(), Error::Empty);
        assert_eq!(
            normalize(&"a".repeat(MAX_COOKIE_BYTES + 1)).unwrap_err(),
            Error::Malformed
        );
    }

    #[test]
    fn saved_cookie_restores_and_clears_without_touching_failed_state() {
        let vault = Memory::default();
        let jar = Jar::default();
        let raw = "acf_uid=42; acf_auth=a%2Fb==; dy_did=device";
        save_to(&vault, &jar, raw).unwrap();
        assert!(jar.load().is_some());
        let restored = Jar::default();
        assert!(restore_from(&vault, &restored).unwrap());
        assert_eq!(restored.load().unwrap().device(), Some("device".into()));

        assert_eq!(
            save_to(&vault, &restored, "not a cookie").unwrap_err(),
            Error::Malformed
        );
        assert_eq!(restored.load().unwrap().device(), Some("device".into()));
        forget_in(&vault, &restored).unwrap();
        assert!(!restore_from(&vault, &restored).unwrap());
        assert!(jar.load().is_some());
    }
}
