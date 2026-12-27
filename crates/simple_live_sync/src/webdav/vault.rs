//! 桌面端 WebDAV 加密凭据存储：系统凭据库仅保存 1 把 32 字节主密钥，
//! 地址/用户名/密码以 AES-256-GCM 独立信封文件存于应用数据目录。
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::Mutex,
};
use zeroize::Zeroizing;

const SEALED_VERSION: u8 = 2;
const NONCE_LEN: usize = 12;
const TAG_LEN: usize = 16;
const MAX_SEALED_BYTES: usize = 16 * 1024;
const AAD: &[u8] = b"simple_live_desktop/webdav/v2";

#[cfg(all(
    not(test),
    not(target_env = "ohos"),
    any(windows, target_os = "macos", target_os = "linux")
))]
const MASTER_SERVICE: &str = "simple_live_desktop/WebDavKey/v2";
#[cfg(all(
    not(test),
    not(target_env = "ohos"),
    any(windows, target_os = "macos", target_os = "linux")
))]
const MASTER_ACCOUNT: &str = "WebDavKey";

pub trait MasterKeyStore: Send + Sync {
    fn read_key(&self) -> Result<Option<Zeroizing<[u8; 32]>>, &'static str>;
    fn write_key(&self, key: &[u8; 32]) -> Result<(), &'static str>;
    fn delete_key(&self) -> Result<(), &'static str>;
}

#[derive(serde::Serialize, serde::Deserialize)]
struct SealedPayload {
    url: String,
    username: String,
    password: String,
}

pub struct SavedWebDav {
    pub url: String,
    pub username: String,
    pub password: Zeroizing<String>,
}

pub struct SealedWebDavStore<K = SystemMasterKey> {
    path: PathBuf,
    keys: K,
    key_cache: Mutex<Option<Zeroizing<[u8; 32]>>>,
}

impl SealedWebDavStore<SystemMasterKey> {
    pub fn open_system(data_dir: &Path) -> Self {
        Self::new(data_dir.join("webdav.sealed"), SystemMasterKey)
    }
}

impl<K: MasterKeyStore> SealedWebDavStore<K> {
    pub fn new(path: PathBuf, keys: K) -> Self {
        Self {
            path,
            keys,
            key_cache: Mutex::new(None),
        }
    }

    pub fn exists(&self) -> bool {
        self.path.is_file()
    }

    fn master_key(&self, create: bool) -> Result<Option<Zeroizing<[u8; 32]>>, &'static str> {
        let mut cache = self.key_cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = cache.as_ref() {
            return Ok(Some(existing.clone()));
        }
        match self.keys.read_key()? {
            Some(existing) => {
                *cache = Some(existing.clone());
                Ok(Some(existing))
            }
            None if create => {
                let mut fresh = Zeroizing::new([0u8; 32]);
                getrandom::fill(&mut *fresh).map_err(|_| "生成主密钥失败")?;
                self.keys.write_key(&fresh)?;
                *cache = Some(fresh.clone());
                Ok(Some(fresh))
            }
            None => Ok(None),
        }
    }

    pub fn save(&self, url: &str, username: &str, password: &str) -> Result<(), &'static str> {
        let key = self
            .master_key(true)?
            .ok_or("无法访问系统密钥环保存 WebDAV 凭据")?;
        let payload = SealedPayload {
            url: url.to_owned(),
            username: username.to_owned(),
            password: password.to_owned(),
        };
        let plaintext = Zeroizing::new(serde_json::to_vec(&payload).map_err(|_| "编码凭据失败")?);
        let mut nonce_bytes = [0u8; NONCE_LEN];
        getrandom::fill(&mut nonce_bytes).map_err(|_| "生成随机数失败")?;
        let cipher =
            LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &*key).map_err(|_| "初始化加密失败")?);
        let mut buf = plaintext.to_vec();
        cipher
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key(nonce_bytes),
                Aad::from(AAD),
                &mut buf,
            )
            .map_err(|_| "加密凭据失败")?;
        let mut out = Vec::with_capacity(1 + NONCE_LEN + buf.len());
        out.push(SEALED_VERSION);
        out.extend_from_slice(&nonce_bytes);
        out.extend_from_slice(&buf);
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent).map_err(|_| "创建数据目录失败")?;
        }
        let mut tmp = tempfile::NamedTempFile::new_in(self.path.parent().unwrap_or(Path::new(".")))
            .map_err(|_| "保存凭据临时文件失败")?;
        tmp.write_all(&out).map_err(|_| "写入凭据失败")?;
        tmp.as_file().sync_all().map_err(|_| "刷新凭据失败")?;
        tmp.persist(&self.path).map_err(|_| "保存凭据失败")?;
        Ok(())
    }

    pub fn load(&self) -> Result<Option<SavedWebDav>, &'static str> {
        if !self.path.is_file() {
            return Ok(None);
        }
        let bytes = fs::read(&self.path).map_err(|_| "读取 WebDAV 凭据文件失败")?;
        if bytes.len() < 1 + NONCE_LEN + TAG_LEN + 2 || bytes.len() > MAX_SEALED_BYTES {
            return Err("WebDAV 凭据文件已损坏");
        }
        if bytes[0] != SEALED_VERSION {
            return Err("WebDAV 凭据文件版本不受支持");
        }
        let key = self.master_key(false)?.ok_or("未找到 WebDAV 加密主密钥")?;
        let mut nonce_bytes = [0u8; NONCE_LEN];
        nonce_bytes.copy_from_slice(&bytes[1..1 + NONCE_LEN]);
        let mut ciphertext = bytes[1 + NONCE_LEN..].to_vec();
        let cipher =
            LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &*key).map_err(|_| "初始化解密失败")?);
        let plaintext = cipher
            .open_in_place(
                Nonce::assume_unique_for_key(nonce_bytes),
                Aad::from(AAD),
                &mut ciphertext,
            )
            .map_err(|_| "WebDAV 凭据解密失败")?;
        let payload: SealedPayload =
            serde_json::from_slice(plaintext).map_err(|_| "WebDAV 凭据格式无效")?;
        Ok(Some(SavedWebDav {
            url: payload.url,
            username: payload.username,
            password: Zeroizing::new(payload.password),
        }))
    }

    pub fn delete(&self) -> Result<(), &'static str> {
        if self.path.exists() {
            fs::remove_file(&self.path).map_err(|_| "删除 WebDAV 凭据失败")?;
        }
        *self.key_cache.lock().unwrap_or_else(|e| e.into_inner()) = None;
        // 同一系统用户下可能并存安装版与便携版并共享主密钥，此处仅移除当前数据目录的密文文件（与账号凭据库一致）。
        Ok(())
    }
}

pub struct SystemMasterKey;

#[cfg(all(windows, not(test)))]
impl MasterKeyStore for SystemMasterKey {
    fn read_key(&self) -> Result<Option<Zeroizing<[u8; 32]>>, &'static str> {
        use keyring::{credential::CredentialApi, windows::WinCredential};
        let item = WinCredential::new_with_target(Some(MASTER_SERVICE), MASTER_ACCOUNT, "WebDAV")
            .map_err(|_| "无法访问 Windows 凭据管理器")?;
        match item.get_secret() {
            Ok(bytes) if bytes.len() == 32 => {
                let mut key = Zeroizing::new([0u8; 32]);
                key.copy_from_slice(&bytes);
                Ok(Some(key))
            }
            Ok(_) => Err("Windows WebDAV 主密钥长度异常"),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(_) => Err("无法读取 Windows WebDAV 主密钥"),
        }
    }

    fn write_key(&self, key: &[u8; 32]) -> Result<(), &'static str> {
        use keyring::{credential::CredentialApi, windows::WinCredential};
        let item = WinCredential::new_with_target(Some(MASTER_SERVICE), MASTER_ACCOUNT, "WebDAV")
            .map_err(|_| "无法访问 Windows 凭据管理器")?;
        item.set_secret(key)
            .map_err(|_| "无法写入 Windows WebDAV 主密钥")
    }

    fn delete_key(&self) -> Result<(), &'static str> {
        use keyring::{credential::CredentialApi, windows::WinCredential};
        if let Ok(item) =
            WinCredential::new_with_target(Some(MASTER_SERVICE), MASTER_ACCOUNT, "WebDAV")
        {
            let _ = item.delete_credential();
        }
        Ok(())
    }
}

#[cfg(all(target_os = "macos", not(test)))]
impl MasterKeyStore for SystemMasterKey {
    fn read_key(&self) -> Result<Option<Zeroizing<[u8; 32]>>, &'static str> {
        use security_framework::passwords::get_generic_password;
        match get_generic_password(MASTER_SERVICE, MASTER_ACCOUNT) {
            Ok(bytes) if bytes.len() == 32 => {
                let mut key = Zeroizing::new([0u8; 32]);
                key.copy_from_slice(&bytes);
                Ok(Some(key))
            }
            Ok(_) => Err("钥匙串 WebDAV 主密钥长度异常"),
            Err(err) if err.code() == -25300 => Ok(None),
            Err(_) => Err("无法读取钥匙串 WebDAV 主密钥"),
        }
    }

    fn write_key(&self, key: &[u8; 32]) -> Result<(), &'static str> {
        use security_framework::passwords::set_generic_password;
        set_generic_password(MASTER_SERVICE, MASTER_ACCOUNT, key)
            .map_err(|_| "无法写入钥匙串 WebDAV 主密钥")
    }

    fn delete_key(&self) -> Result<(), &'static str> {
        use security_framework::passwords::delete_generic_password;
        let _ = delete_generic_password(MASTER_SERVICE, MASTER_ACCOUNT);
        Ok(())
    }
}

#[cfg(all(target_os = "linux", not(target_env = "ohos"), not(test)))]
impl MasterKeyStore for SystemMasterKey {
    fn read_key(&self) -> Result<Option<Zeroizing<[u8; 32]>>, &'static str> {
        use oo7::dbus::Service;
        smol::block_on(async {
            let bus = Service::encrypted()
                .await
                .map_err(|_| "无法连接 Secret Service")?;
            let ring = bus
                .with_alias(Service::DEFAULT_COLLECTION)
                .await
                .map_err(|_| "无法访问默认密钥环")?
                .ok_or("未找到默认密钥环")?;
            if ring.is_locked().await.map_err(|_| "密钥环已锁定")? {
                return Err("默认密钥环已锁定");
            }
            let items = ring
                .search_items(&[("service", MASTER_SERVICE)])
                .await
                .map_err(|_| "读取密钥环失败")?;
            let Some(item) = items.first() else {
                return Ok(None);
            };
            let secret = item.secret().await.map_err(|_| "读取主密钥失败")?;
            if secret.len() != 32 {
                return Err("密钥环主密钥长度异常");
            }
            let mut key = Zeroizing::new([0u8; 32]);
            key.copy_from_slice(&secret);
            Ok(Some(key))
        })
    }

    fn write_key(&self, key: &[u8; 32]) -> Result<(), &'static str> {
        use oo7::dbus::Service;
        smol::block_on(async {
            let bus = Service::encrypted()
                .await
                .map_err(|_| "无法连接 Secret Service")?;
            let ring = bus
                .with_alias(Service::DEFAULT_COLLECTION)
                .await
                .map_err(|_| "无法访问默认密钥环")?
                .ok_or("未找到默认密钥环")?;
            if ring.is_locked().await.map_err(|_| "密钥环已锁定")? {
                return Err("默认密钥环已锁定");
            }
            ring.create_item(
                MASTER_SERVICE,
                &[("service", MASTER_SERVICE), ("username", MASTER_ACCOUNT)],
                key.as_slice(),
                true,
                None,
            )
            .await
            .map_err(|_| "写入主密钥失败")?;
            Ok(())
        })
    }

    fn delete_key(&self) -> Result<(), &'static str> {
        use oo7::dbus::Service;
        let _ = smol::block_on(async {
            let bus = Service::encrypted().await.ok()?;
            let ring = bus.with_alias(Service::DEFAULT_COLLECTION).await.ok()??;
            let items = ring
                .search_items(&[("service", MASTER_SERVICE)])
                .await
                .ok()?;
            for item in items {
                let _ = item.delete(None).await;
            }
            Some(())
        });
        Ok(())
    }
}

#[cfg(any(
    test,
    target_env = "ohos",
    not(any(windows, target_os = "macos", target_os = "linux"))
))]
impl MasterKeyStore for SystemMasterKey {
    fn read_key(&self) -> Result<Option<Zeroizing<[u8; 32]>>, &'static str> {
        Err("当前平台不支持系统 WebDAV 密钥存储")
    }

    fn write_key(&self, _key: &[u8; 32]) -> Result<(), &'static str> {
        Err("当前平台不支持系统 WebDAV 密钥存储")
    }

    fn delete_key(&self) -> Result<(), &'static str> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct MemKey(Mutex<Option<[u8; 32]>>);
    impl MasterKeyStore for MemKey {
        fn read_key(&self) -> Result<Option<Zeroizing<[u8; 32]>>, &'static str> {
            Ok(self.0.lock().unwrap().map(Zeroizing::new))
        }
        fn write_key(&self, key: &[u8; 32]) -> Result<(), &'static str> {
            *self.0.lock().unwrap() = Some(*key);
            Ok(())
        }
        fn delete_key(&self) -> Result<(), &'static str> {
            *self.0.lock().unwrap() = None;
            Ok(())
        }
    }

    #[test]
    fn sealed_webdav_roundtrips_and_deletes_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let store = SealedWebDavStore::new(dir.path().join("webdav.sealed"), MemKey::default());
        assert!(store.load().unwrap().is_none());
        store
            .save(
                "https://dav.invalid/simple_live_app/backup.zip",
                "alice",
                "s3cr3t",
            )
            .unwrap();
        let raw = fs::read(dir.path().join("webdav.sealed")).unwrap();
        assert!(!String::from_utf8_lossy(&raw).contains("s3cr3t"));
        let loaded = store.load().unwrap().unwrap();
        assert_eq!(loaded.username, "alice");
        assert_eq!(loaded.password.as_str(), "s3cr3t");
        store.delete().unwrap();
        assert!(store.load().unwrap().is_none());
    }

    #[test]
    fn deleting_one_sealed_store_keeps_shared_master_key_for_sibling_profile() {
        use std::sync::Arc;
        #[derive(Clone, Default)]
        struct SharedKey(Arc<MemKey>);
        impl MasterKeyStore for SharedKey {
            fn read_key(&self) -> Result<Option<Zeroizing<[u8; 32]>>, &'static str> {
                self.0.read_key()
            }
            fn write_key(&self, key: &[u8; 32]) -> Result<(), &'static str> {
                self.0.write_key(key)
            }
            fn delete_key(&self) -> Result<(), &'static str> {
                self.0.delete_key()
            }
        }

        let installed_dir = tempfile::tempdir().unwrap();
        let portable_dir = tempfile::tempdir().unwrap();
        let key = SharedKey::default();
        let installed =
            SealedWebDavStore::new(installed_dir.path().join("webdav.sealed"), key.clone());
        let portable = SealedWebDavStore::new(portable_dir.path().join("webdav.sealed"), key);

        installed
            .save("https://dav.invalid/a.zip", "alice", "secret-a")
            .unwrap();
        portable
            .save("https://dav.invalid/b.zip", "bob", "secret-b")
            .unwrap();
        portable.delete().unwrap();

        assert!(portable.load().unwrap().is_none());
        let reopened =
            SealedWebDavStore::new(installed_dir.path().join("webdav.sealed"), installed.keys);
        let saved = reopened.load().unwrap().unwrap();
        assert_eq!(saved.username, "alice");
        assert_eq!(saved.password.as_str(), "secret-a");
    }
}
