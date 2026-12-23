//! 桌面端统一加密凭据存储：系统凭据库仅存 1 把 32 字节主密钥，
//! 各平台裁剪后的凭据以 AES-256-GCM 独立信封文件存于应用数据目录。
//! 同时提供旧版 v1 B 站 / 斗鱼系统凭据的一次性迁移读取器。
use super::{AccountError, Result, SiteId, check};
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
};
use zeroize::Zeroizing;

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

pub type VaultSecret = Zeroizing<Vec<u8>>;

/// 移动端与桌面端共用的单平台密文适配接口。
pub trait Vault {
    fn read(&self) -> Result<Option<VaultSecret>>;
    fn write(&self, secret: &[u8]) -> Result<()>;
    fn delete(&self) -> Result<()>;
}

/// 主密钥仅占 32 字节，不受 Windows 2560B Generic 凭据限制，且启动最多读 1 次密钥环。
pub trait MasterKeyStore: Send + Sync {
    fn read_key(&self) -> Result<Option<Zeroizing<[u8; 32]>>>;
    fn write_key(&self, key: &[u8; 32]) -> Result<()>;
    fn delete_key(&self) -> Result<()>;
}

const SEALED_VERSION: u8 = 2;
const NONCE_LEN: usize = 12;
const TAG_LEN: usize = 16;
const MAX_SEALED_BYTES: usize = 32 * 1024;

#[cfg(all(
    not(test),
    not(target_env = "ohos"),
    any(windows, target_os = "macos", target_os = "linux")
))]
const MASTER_SERVICE: &str = "simple_live_desktop/AccountsKey/v2";
#[cfg(all(
    not(test),
    not(target_env = "ohos"),
    any(windows, target_os = "macos", target_os = "linux")
))]
const MASTER_ACCOUNT: &str = "AccountsKey";

pub struct SealedAccountStore<K = SystemMasterKey> {
    dir: PathBuf,
    keys: K,
    key_cache: Mutex<Option<Zeroizing<[u8; 32]>>>,
}

impl SealedAccountStore<SystemMasterKey> {
    pub fn open_system(dir: PathBuf) -> Self {
        Self {
            dir,
            keys: SystemMasterKey,
            key_cache: Mutex::new(None),
        }
    }
}

impl<K: MasterKeyStore> SealedAccountStore<K> {
    pub fn new(dir: PathBuf, keys: K) -> Self {
        Self {
            dir,
            keys,
            key_cache: Mutex::new(None),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn path(&self, site: SiteId) -> PathBuf {
        self.dir.join(format!("{}.sealed", site.as_str()))
    }

    fn aad(site: SiteId) -> Vec<u8> {
        format!("simple_live_desktop/account/v2:{}", site.as_str()).into_bytes()
    }

    /// 仅检查密封文件是否存在，不访问系统密钥环。
    pub fn has_saved(&self, site: SiteId) -> bool {
        self.path(site).is_file()
    }

    fn master_key_for_save(&self) -> Result<Zeroizing<[u8; 32]>> {
        let mut cache = self.key_cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = cache.as_ref() {
            return Ok(existing.clone());
        }
        let key = match self.keys.read_key()? {
            Some(existing) => existing,
            None => {
                let mut fresh = Zeroizing::new([0u8; 32]);
                getrandom::fill(&mut *fresh).map_err(|_| AccountError::Storage)?;
                self.keys.write_key(&fresh)?;
                fresh
            }
        };
        *cache = Some(key.clone());
        Ok(key)
    }

    fn master_key_for_load(&self) -> Result<(Option<Zeroizing<[u8; 32]>>, bool)> {
        let mut cache = self.key_cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = cache.as_ref() {
            return Ok((Some(existing.clone()), true));
        }
        let loaded = self.keys.read_key()?;
        if let Some(ref key) = loaded {
            *cache = Some(key.clone());
        }
        Ok((loaded, false))
    }

    fn decrypt_envelope(site: SiteId, key: &[u8; 32], envelope: &[u8]) -> Result<VaultSecret> {
        let mut nonce_bytes = [0u8; NONCE_LEN];
        nonce_bytes.copy_from_slice(&envelope[1..1 + NONCE_LEN]);
        let mut ciphertext = Zeroizing::new(envelope[1 + NONCE_LEN..].to_vec());
        let unbound = UnboundKey::new(&AES_256_GCM, key).map_err(|_| AccountError::Storage)?;
        let aead = LessSafeKey::new(unbound);
        let plain = aead
            .open_in_place(
                Nonce::assume_unique_for_key(nonce_bytes),
                Aad::from(Self::aad(site)),
                &mut ciphertext,
            )
            .map_err(|_| AccountError::Storage)?;
        Ok(Zeroizing::new(plain.to_vec()))
    }

    pub fn save(
        &self,
        site: SiteId,
        secret: &[u8],
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<()> {
        check(cancel)?;
        if secret.is_empty() || secret.len() > MAX_SEALED_BYTES {
            return Err(AccountError::TooLong);
        }
        let key = self.master_key_for_save()?;
        let mut nonce_bytes = [0u8; NONCE_LEN];
        getrandom::fill(&mut nonce_bytes).map_err(|_| AccountError::Storage)?;
        let unbound = UnboundKey::new(&AES_256_GCM, &*key).map_err(|_| AccountError::Storage)?;
        let aead = LessSafeKey::new(unbound);
        let mut buffer = Zeroizing::new(secret.to_vec());
        aead.seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce_bytes),
            Aad::from(Self::aad(site)),
            &mut *buffer,
        )
        .map_err(|_| AccountError::Storage)?;

        fs::create_dir_all(&self.dir).map_err(|_| AccountError::Storage)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&self.dir, fs::Permissions::from_mode(0o700));
        }
        let target = self.path(site);
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = self.dir.join(format!(
            ".{}.sealed.tmp.{}.{}",
            site.as_str(),
            std::process::id(),
            seq
        ));
        let mut envelope = Zeroizing::new(Vec::with_capacity(1 + NONCE_LEN + buffer.len()));
        envelope.push(SEALED_VERSION);
        envelope.extend_from_slice(&nonce_bytes);
        envelope.extend_from_slice(&buffer);

        let write_res = (|| -> std::io::Result<()> {
            let mut file = fs::File::create(&tmp)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                file.set_permissions(fs::Permissions::from_mode(0o600))?;
            }
            file.write_all(&envelope)?;
            file.sync_all()?;
            drop(file);
            fs::rename(&tmp, &target)?;
            Ok(())
        })();
        if write_res.is_err() {
            let _ = fs::remove_file(&tmp);
            return Err(AccountError::Storage);
        }
        Ok(())
    }

    /// 文件不存在时直接返回 Ok(None)，不触碰系统凭据库。
    pub fn load(
        &self,
        site: SiteId,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<Option<VaultSecret>> {
        check(cancel)?;
        let path = self.path(site);
        if !path.is_file() {
            return Ok(None);
        }
        let envelope = Zeroizing::new(fs::read(&path).map_err(|_| AccountError::Storage)?);
        if envelope.len() < 1 + NONCE_LEN + TAG_LEN + 1
            || envelope.len() > 1 + NONCE_LEN + MAX_SEALED_BYTES + TAG_LEN
            || envelope[0] != SEALED_VERSION
        {
            return Err(AccountError::Storage);
        }
        let (Some(key), from_cache) = self.master_key_for_load()? else {
            return Err(AccountError::Storage);
        };
        match Self::decrypt_envelope(site, &key, &envelope) {
            Ok(plain) => Ok(Some(plain)),
            Err(AccountError::Storage) if from_cache => {
                let fresh = {
                    let mut cache = self.key_cache.lock().unwrap_or_else(|e| e.into_inner());
                    *cache = None;
                    let reloaded = self.keys.read_key()?;
                    if let Some(ref k) = reloaded {
                        *cache = Some(k.clone());
                    }
                    reloaded
                };
                let Some(fresh_key) = fresh else {
                    return Err(AccountError::Storage);
                };
                Self::decrypt_envelope(site, &fresh_key, &envelope).map(Some)
            }
            Err(err) => Err(err),
        }
    }

    pub fn delete(&self, site: SiteId, cancel: &std::sync::atomic::AtomicBool) -> Result<()> {
        check(cancel)?;
        let path = self.path(site);
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err(AccountError::Storage),
        }
    }
}

pub struct SystemMasterKey;

#[cfg(all(windows, not(test)))]
mod windows_key {
    use super::*;
    use keyring::{credential::CredentialApi, windows::WinCredential};

    fn cred(target: &str, account: &str) -> Result<WinCredential> {
        WinCredential::new_with_target(Some(target), "simple_live_desktop", account)
            .map_err(|_| AccountError::Storage)
    }

    impl MasterKeyStore for SystemMasterKey {
        fn read_key(&self) -> Result<Option<Zeroizing<[u8; 32]>>> {
            match cred(MASTER_SERVICE, MASTER_ACCOUNT)?.get_secret() {
                Ok(bytes) => {
                    let bytes = Zeroizing::new(bytes);
                    let key: [u8; 32] = bytes
                        .as_slice()
                        .try_into()
                        .map_err(|_| AccountError::Storage)?;
                    Ok(Some(Zeroizing::new(key)))
                }
                Err(keyring::Error::NoEntry) => Ok(None),
                Err(_) => Err(AccountError::Storage),
            }
        }

        fn write_key(&self, key: &[u8; 32]) -> Result<()> {
            cred(MASTER_SERVICE, MASTER_ACCOUNT)?
                .set_secret(key)
                .map_err(|_| AccountError::Storage)
        }

        fn delete_key(&self) -> Result<()> {
            match cred(MASTER_SERVICE, MASTER_ACCOUNT)?.delete_credential() {
                Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
                Err(_) => Err(AccountError::Storage),
            }
        }
    }

    pub(super) fn read_legacy(service: &str, account: &str) -> Result<Option<VaultSecret>> {
        match cred(service, account)?.get_secret() {
            Ok(bytes) => Ok(Some(Zeroizing::new(bytes))),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(_) => Err(AccountError::Storage),
        }
    }

    pub(super) fn delete_legacy(service: &str, account: &str) -> Result<()> {
        match cred(service, account)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(_) => Err(AccountError::Storage),
        }
    }
}

#[cfg(all(target_os = "macos", not(test)))]
mod macos_key {
    use super::*;
    use security_framework::passwords::{
        PasswordOptions, delete_generic_password, generic_password, set_generic_password,
    };

    const ITEM_NOT_FOUND: i32 = -25300;

    impl MasterKeyStore for SystemMasterKey {
        fn read_key(&self) -> Result<Option<Zeroizing<[u8; 32]>>> {
            let options = PasswordOptions::new_generic_password(MASTER_SERVICE, MASTER_ACCOUNT);
            match generic_password(options) {
                Ok(bytes) => {
                    let bytes = Zeroizing::new(bytes);
                    let key: [u8; 32] = bytes
                        .as_slice()
                        .try_into()
                        .map_err(|_| AccountError::Storage)?;
                    Ok(Some(Zeroizing::new(key)))
                }
                Err(err) if err.code() == ITEM_NOT_FOUND => Ok(None),
                Err(_) => Err(AccountError::Storage),
            }
        }

        fn write_key(&self, key: &[u8; 32]) -> Result<()> {
            set_generic_password(MASTER_SERVICE, MASTER_ACCOUNT, key)
                .map_err(|_| AccountError::Storage)
        }

        fn delete_key(&self) -> Result<()> {
            match delete_generic_password(MASTER_SERVICE, MASTER_ACCOUNT) {
                Ok(()) => Ok(()),
                Err(err) if err.code() == ITEM_NOT_FOUND => Ok(()),
                Err(_) => Err(AccountError::Storage),
            }
        }
    }

    pub(super) fn read_legacy(service: &str, account: &str) -> Result<Option<VaultSecret>> {
        let options = PasswordOptions::new_generic_password(service, account);
        match generic_password(options) {
            Ok(bytes) => Ok(Some(Zeroizing::new(bytes))),
            Err(err) if err.code() == ITEM_NOT_FOUND => Ok(None),
            Err(_) => Err(AccountError::Storage),
        }
    }

    pub(super) fn delete_legacy(service: &str, account: &str) -> Result<()> {
        match delete_generic_password(service, account) {
            Ok(()) => Ok(()),
            Err(err) if err.code() == ITEM_NOT_FOUND => Ok(()),
            Err(_) => Err(AccountError::Storage),
        }
    }
}

#[cfg(all(target_os = "linux", not(target_env = "ohos")))]
mod linux_key {
    use super::*;
    use oo7::dbus::{Collection, Item, Service};
    use std::time::Duration;

    const DEADLINE: Duration = Duration::from_secs(8);

    fn storage(_: oo7::dbus::Error) -> AccountError {
        AccountError::Storage
    }

    fn access<T>(task: impl Future<Output = Result<T>>) -> Result<T> {
        smol::block_on(smol::future::or(task, async {
            smol::Timer::after(DEADLINE).await;
            Err(AccountError::Storage)
        }))
    }

    async fn find(service_name: &str, username: &str) -> Result<(Collection, Option<Item>)> {
        let service = Service::encrypted().await.map_err(storage)?;
        let collection = service
            .with_alias(Service::DEFAULT_COLLECTION)
            .await
            .map_err(storage)?
            .ok_or(AccountError::Storage)?;
        if collection.is_locked().await.map_err(storage)? {
            return Err(AccountError::Storage);
        }
        let attrs = [("service", service_name), ("username", username)];
        let mut items = collection.search_items(&attrs).await.map_err(storage)?;
        if items.len() > 1 {
            return Err(AccountError::Storage);
        }
        Ok((collection, items.pop()))
    }

    pub(super) fn read_item(service_name: &str, username: &str) -> Result<Option<VaultSecret>> {
        access(async {
            let (_, Some(item)) = find(service_name, username).await? else {
                return Ok(None);
            };
            let secret = item.secret().await.map_err(storage)?;
            Ok(Some(Zeroizing::new(secret.to_vec())))
        })
    }

    pub(super) fn write_item(
        service_name: &str,
        username: &str,
        label: &str,
        secret: &[u8],
    ) -> Result<()> {
        access(async {
            let (collection, item) = find(service_name, username).await?;
            if let Some(item) = item {
                item.set_secret(secret).await.map_err(storage)?;
            } else {
                let attrs = [("service", service_name), ("username", username)];
                collection
                    .create_item(label, &attrs, secret, true, None)
                    .await
                    .map_err(storage)?;
            }
            Ok(())
        })
    }

    pub(super) fn delete_item(service_name: &str, username: &str) -> Result<()> {
        access(async {
            if let (_, Some(item)) = find(service_name, username).await? {
                item.delete(None).await.map_err(storage)?;
            }
            Ok(())
        })
    }

    #[cfg(not(test))]
    impl MasterKeyStore for SystemMasterKey {
        fn read_key(&self) -> Result<Option<Zeroizing<[u8; 32]>>> {
            let Some(bytes) = read_item(MASTER_SERVICE, MASTER_ACCOUNT)? else {
                return Ok(None);
            };
            let key: [u8; 32] = bytes
                .as_slice()
                .try_into()
                .map_err(|_| AccountError::Storage)?;
            Ok(Some(Zeroizing::new(key)))
        }

        fn write_key(&self, key: &[u8; 32]) -> Result<()> {
            write_item(MASTER_SERVICE, MASTER_ACCOUNT, "Simple Live 账号密钥", key)
        }

        fn delete_key(&self) -> Result<()> {
            delete_item(MASTER_SERVICE, MASTER_ACCOUNT)
        }
    }

    #[cfg(not(test))]
    pub(super) fn read_legacy(service: &str, account: &str) -> Result<Option<VaultSecret>> {
        read_item(service, account)
    }

    #[cfg(not(test))]
    pub(super) fn delete_legacy(service: &str, account: &str) -> Result<()> {
        delete_item(service, account)
    }
}

#[cfg(any(
    test,
    target_env = "ohos",
    not(any(windows, target_os = "macos", target_os = "linux"))
))]
impl MasterKeyStore for SystemMasterKey {
    fn read_key(&self) -> Result<Option<Zeroizing<[u8; 32]>>> {
        Err(AccountError::Storage)
    }
    fn write_key(&self, _: &[u8; 32]) -> Result<()> {
        Err(AccountError::Storage)
    }
    fn delete_key(&self) -> Result<()> {
        Err(AccountError::Storage)
    }
}

fn read_legacy_entry(service: &str, account: &str) -> Result<Option<VaultSecret>> {
    #[cfg(all(windows, not(test)))]
    {
        windows_key::read_legacy(service, account)
    }
    #[cfg(all(target_os = "macos", not(test)))]
    {
        macos_key::read_legacy(service, account)
    }
    #[cfg(all(target_os = "linux", not(target_env = "ohos"), not(test)))]
    {
        linux_key::read_legacy(service, account)
    }
    #[cfg(any(
        test,
        target_env = "ohos",
        not(any(windows, target_os = "macos", target_os = "linux"))
    ))]
    {
        let _ = (service, account);
        Ok(None)
    }
}

fn delete_legacy_entry(service: &str, account: &str) -> Result<()> {
    #[cfg(all(windows, not(test)))]
    {
        windows_key::delete_legacy(service, account)
    }
    #[cfg(all(target_os = "macos", not(test)))]
    {
        macos_key::delete_legacy(service, account)
    }
    #[cfg(all(target_os = "linux", not(target_env = "ohos"), not(test)))]
    {
        linux_key::delete_legacy(service, account)
    }
    #[cfg(any(
        test,
        target_env = "ohos",
        not(any(windows, target_os = "macos", target_os = "linux"))
    ))]
    {
        let _ = (service, account);
        Ok(())
    }
}

pub fn read_legacy_bili_v1() -> Result<Option<VaultSecret>> {
    read_legacy_entry("simple_live_desktop/Bilibili/v1", "Bilibili")
}

pub fn delete_legacy_bili_v1() -> Result<()> {
    delete_legacy_entry("simple_live_desktop/Bilibili/v1", "Bilibili")
}

pub fn read_legacy_douyu_v1() -> Result<Option<VaultSecret>> {
    read_legacy_entry("simple_live_desktop/Douyu/v1", "Douyu")
}

pub fn delete_legacy_douyu_v1() -> Result<()> {
    delete_legacy_entry("simple_live_desktop/Douyu/v1", "Douyu")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Mutex, atomic::AtomicBool};

    #[derive(Default)]
    struct MemoryKeyStore {
        key: Mutex<Option<Zeroizing<[u8; 32]>>>,
        writes: AtomicU64,
    }

    impl MasterKeyStore for MemoryKeyStore {
        fn read_key(&self) -> Result<Option<Zeroizing<[u8; 32]>>> {
            Ok(self.key.lock().unwrap().clone())
        }
        fn write_key(&self, key: &[u8; 32]) -> Result<()> {
            self.writes.fetch_add(1, Ordering::Relaxed);
            *self.key.lock().unwrap() = Some(Zeroizing::new(*key));
            Ok(())
        }
        fn delete_key(&self) -> Result<()> {
            *self.key.lock().unwrap() = None;
            Ok(())
        }
    }

    #[test]
    fn concurrent_saves_initialize_a_single_master_key() {
        use std::sync::{Arc, Barrier};
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(SealedAccountStore::new(
            dir.path().to_path_buf(),
            MemoryKeyStore::default(),
        ));
        let barrier = Arc::new(Barrier::new(2));
        let handles: Vec<_> = [
            (
                SiteId::Bilibili,
                b"{\"v\":2,\"site\":\"bilibili\"}".as_slice(),
            ),
            (SiteId::Douyu, b"{\"v\":2,\"site\":\"douyu\"}".as_slice()),
        ]
        .into_iter()
        .map(|(site, secret)| {
            let store = store.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                let cancel = AtomicBool::new(false);
                barrier.wait();
                store.save(site, secret, &cancel).unwrap();
            })
        })
        .collect();
        for h in handles {
            h.join().unwrap();
        }
        assert_eq!(store.keys.writes.load(Ordering::Relaxed), 1);
        let cancel = AtomicBool::new(false);
        assert_eq!(
            store
                .load(SiteId::Bilibili, &cancel)
                .unwrap()
                .unwrap()
                .as_slice(),
            b"{\"v\":2,\"site\":\"bilibili\"}"
        );
        assert_eq!(
            store
                .load(SiteId::Douyu, &cancel)
                .unwrap()
                .unwrap()
                .as_slice(),
            b"{\"v\":2,\"site\":\"douyu\"}"
        );
    }

    #[test]
    fn sealed_store_roundtrips_detects_tampering_and_isolates_sites() {
        let dir = tempfile::tempdir().unwrap();
        let store = SealedAccountStore::new(dir.path().to_path_buf(), MemoryKeyStore::default());
        let cancel = AtomicBool::new(false);
        assert!(!store.has_saved(SiteId::Bilibili));
        assert!(store.load(SiteId::Bilibili, &cancel).unwrap().is_none());

        let secret = b"{\"v\":2,\"site\":\"bilibili\",\"cookie\":\"SESSDATA=sample\"}";
        store.save(SiteId::Bilibili, secret, &cancel).unwrap();
        assert!(store.has_saved(SiteId::Bilibili));
        assert!(!store.has_saved(SiteId::Douyu));

        let raw_file = fs::read(store.path(SiteId::Bilibili)).unwrap();
        assert!(!raw_file.windows(6).any(|w| w == b"sample"));

        let loaded = store.load(SiteId::Bilibili, &cancel).unwrap().unwrap();
        assert_eq!(loaded.as_slice(), secret);

        // Tamper detection
        let mut tampered = raw_file.clone();
        *tampered.last_mut().unwrap() ^= 1;
        fs::write(store.path(SiteId::Bilibili), &tampered).unwrap();
        assert_eq!(
            store.load(SiteId::Bilibili, &cancel).unwrap_err(),
            AccountError::Storage
        );

        // Wrong site AAD fails decryption
        fs::write(store.path(SiteId::Douyu), &raw_file).unwrap();
        assert_eq!(
            store.load(SiteId::Douyu, &cancel).unwrap_err(),
            AccountError::Storage
        );

        store.delete(SiteId::Bilibili, &cancel).unwrap();
        store.delete(SiteId::Bilibili, &cancel).unwrap();
        assert!(!store.has_saved(SiteId::Bilibili));
    }

    #[test]
    #[cfg(all(target_os = "linux", not(target_env = "ohos")))]
    #[ignore = "仅用 sh tools/check-linux-keyring.sh 在隔离的 Secret Service 中运行"]
    fn isolated_linux_keyring_account() {
        let dir =
            std::env::var("SIMPLE_LIVE_TEST_KEYRING").expect("请运行 tools/check-linux-keyring.sh");
        assert!(dir.contains("/live-keyring."));
        assert_eq!(std::env::var("HOME").unwrap(), dir);
        assert_eq!(
            std::env::var("DBUS_SESSION_BUS_ADDRESS").unwrap(),
            format!("unix:path={dir}/bus")
        );

        struct IsolatedKey;
        impl MasterKeyStore for IsolatedKey {
            fn read_key(&self) -> Result<Option<Zeroizing<[u8; 32]>>> {
                let Some(bytes) =
                    linux_key::read_item("simple_live_desktop/AccountsKey/v2", "AccountsKey")?
                else {
                    return Ok(None);
                };
                let key: [u8; 32] = bytes
                    .as_slice()
                    .try_into()
                    .map_err(|_| AccountError::Storage)?;
                Ok(Some(Zeroizing::new(key)))
            }
            fn write_key(&self, key: &[u8; 32]) -> Result<()> {
                linux_key::write_item(
                    "simple_live_desktop/AccountsKey/v2",
                    "AccountsKey",
                    "Simple Live 账号密钥",
                    key,
                )
            }
            fn delete_key(&self) -> Result<()> {
                linux_key::delete_item("simple_live_desktop/AccountsKey/v2", "AccountsKey")
            }
        }

        let cancel = AtomicBool::new(false);
        let store = SealedAccountStore::new(PathBuf::from(&dir).join("accounts"), IsolatedKey);
        let secret = b"{\"v\":2,\"site\":\"bilibili\",\"cookie\":\"SESSDATA=fixture\"}";
        store.save(SiteId::Bilibili, secret, &cancel).unwrap();
        let loaded = store.load(SiteId::Bilibili, &cancel).unwrap().unwrap();
        assert_eq!(loaded.as_slice(), secret);
        store.delete(SiteId::Bilibili, &cancel).unwrap();
        assert!(!store.has_saved(SiteId::Bilibili));
        IsolatedKey.delete_key().unwrap();

        // 重复条目必须被拒绝。
        let key = [7u8; 32];
        IsolatedKey.write_key(&key).unwrap();
        smol::block_on(async {
            let service = oo7::dbus::Service::encrypted().await.unwrap();
            let ring = service.default_collection().await.unwrap();
            ring.create_item(
                "重复测试项",
                &[
                    ("service", "simple_live_desktop/AccountsKey/v2"),
                    ("username", "AccountsKey"),
                    ("fixture", "duplicate"),
                ],
                &[2u8][..],
                false,
                None,
            )
            .await
            .unwrap();
        });
        assert!(matches!(IsolatedKey.read_key(), Err(AccountError::Storage)));
    }
}
