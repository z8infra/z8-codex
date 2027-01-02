//! One Keychain secret per installation. Only the Manager opens it.
//! The file lock covers read/validate/commit across Manager processes.
//! A process caches the key, never a possibly stale account snapshot.
use super::*;
use aes_gcm::{
    Aes256Gcm, KeyInit, Nonce,
    aead::{Aead, OsRng, Payload, rand_core::RngCore},
};
use std::{fs, path::PathBuf};
use zeroize::Zeroizing;

type Result<T> = std::result::Result<T, SecureStoreError>;
type Key = Zeroizing<[u8; 32]>;
const MASTER: &str = "com.z8.codex.manager:v4:master";
const HEADER: &[u8] = b"Z8-account-v4";
const MAX_BYTES: usize = (MAX_PERSISTED_KEYS + 2) * MAX_CREDENTIAL_BLOB_BYTES;
const INVALID: SecureStoreError = SecureStoreError::InvalidPayload;
const MIGRATE: SecureStoreError = SecureStoreError::Backend {
    operation: "migration",
};
const IO_ERROR: SecureStoreError = SecureStoreError::Backend { operation: "vault" };
const DENIED: SecureStoreError = SecureStoreError::Backend {
    operation: "keychain",
};

trait Keychain {
    fn exists(&self, account: &str) -> Result<bool>;
    fn read(&self, account: &str) -> Result<Vec<u8>>;
    fn add(&self, account: &str, bytes: &[u8]) -> Result<()>;
    fn remove(&self, account: &str) -> Result<()>;
}

#[cfg(target_os = "macos")]
pub(super) struct Native(String);

#[cfg(target_os = "macos")]
impl Keychain for Native {
    fn exists(&self, account: &str) -> Result<bool> {
        use security_framework::item::{ItemClass, ItemSearchOptions};
        // Request metadata only. Looking for a previous install must not
        // read each password (and prompt for each ACL) on startup.
        match ItemSearchOptions::new()
            .class(ItemClass::generic_password())
            .service(&self.0)
            .account(account)
            .load_attributes(true)
            .search()
        {
            Ok(items) => Ok(!items.is_empty()),
            Err(error) if error.code() == -25300 => Ok(false),
            Err(_) => Err(DENIED),
        }
    }

    fn read(&self, account: &str) -> Result<Vec<u8>> {
        security_framework::passwords::get_generic_password(&self.0, account).map_err(|_| DENIED)
    }

    fn add(&self, account: &str, bytes: &[u8]) -> Result<()> {
        // No upsert: an unreadable or concurrently created key is never replaced.
        security_framework::os::macos::keychain::SecKeychain::default()
            .and_then(|chain| chain.add_generic_password(&self.0, account, bytes))
            .map_err(|_| DENIED)
    }

    fn remove(&self, account: &str) -> Result<()> {
        match security_framework::passwords::delete_generic_password(&self.0, account) {
            Ok(()) => Ok(()),
            Err(e) if e.code() == -25300 => Ok(()),
            Err(_) => Err(DENIED),
        }
    }
}

#[cfg(target_os = "macos")]
pub fn without_keychain_dialogs<T>(action: impl FnOnce() -> T) -> Option<T> {
    // Only for the short-lived, single-purpose Manager preflight process.
    let _guard =
        security_framework::os::macos::keychain::SecKeychain::disable_user_interaction().ok()?;
    Some(action())
}

pub(super) struct Vault<B> {
    backend: B,
    dir: PathBuf,
    key: Option<Key>,
    blocked: Option<SecureStoreError>,
}

#[cfg(target_os = "macos")]
pub(super) fn access<T>(
    retry: bool,
    action: impl FnOnce(&mut Vault<Native>) -> Result<T>,
) -> Result<T> {
    use std::sync::Mutex;
    static STORE: Mutex<Option<Vault<Native>>> = Mutex::new(None);
    let base = directories::BaseDirs::new().ok_or(IO_ERROR)?;
    let dir = base.data_dir().join(Z8_CREDENTIAL_SERVICE).join("vault");
    let mut store = STORE.lock().map_err(|_| IO_ERROR)?;
    let vault = store.get_or_insert_with(|| Vault::new(Native(Z8_CREDENTIAL_SERVICE.into()), dir));
    vault.run(retry, action)
}

fn random<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0; N];
    OsRng.try_fill_bytes(&mut bytes).map_err(|_| IO_ERROR)?;
    Ok(bytes)
}

fn payload(saved: Option<(&AccountSession, &[AccountApiKey])>) -> Result<Value> {
    let Some((session, keys)) = saved else {
        return Ok(Value::Null);
    };
    validate_key_count(keys.len())?;
    Ok(json!({
        "session": session.to_persisted_value(),
        "keys": keys.iter().map(AccountApiKey::to_persisted_value).collect::<Vec<_>>()
    }))
}

fn decrypt(key: &Key, data: &[u8]) -> Result<Option<PersistedAccount>> {
    let body = data.strip_prefix(HEADER).ok_or(INVALID)?;
    if body.len() < 12 + 16 || data.len() > MAX_BYTES {
        return Err(INVALID);
    }
    let (nonce, ciphertext) = body.split_at(12);
    let cipher = Aes256Gcm::new_from_slice(key.as_ref()).map_err(|_| INVALID)?;
    let plain = Zeroizing::new(
        cipher
            .decrypt(
                Nonce::from_slice(nonce),
                Payload {
                    msg: ciphertext,
                    aad: HEADER,
                },
            )
            .map_err(|_| INVALID)?,
    );
    let value: Value = serde_json::from_slice(&plain).map_err(|_| INVALID)?;
    if value.is_null() {
        return Ok(None);
    }
    let session = AccountSession::from_persisted_value(&value["session"]).map_err(|_| INVALID)?;
    let items = value["keys"].as_array().ok_or(INVALID)?;
    validate_key_count(items.len())?;
    let keys = items
        .iter()
        .map(parse_api_key_value)
        .collect::<Result<Vec<_>>>()?;
    Ok(Some(PersistedAccount { session, keys }))
}

fn encrypt(key: &Key, value: &Value) -> Result<Vec<u8>> {
    let plain =
        Zeroizing::new(serde_json::to_vec(value).map_err(|_| SecureStoreError::Serialization)?);
    let nonce = random::<12>()?;
    let cipher = Aes256Gcm::new_from_slice(key.as_ref()).map_err(|_| INVALID)?;
    let ciphertext = cipher
        .encrypt(
            Nonce::from_slice(&nonce),
            Payload {
                msg: &plain,
                aad: HEADER,
            },
        )
        .map_err(|_| IO_ERROR)?;
    let data = [HEADER, &nonce, &ciphertext].concat();
    // Round-trip all fields before committing, including every key's secret.
    let decoded = decrypt(key, &data)?;
    if payload(decoded.as_ref().map(|a| (&a.session, a.keys.as_slice())))? != *value {
        return Err(INVALID);
    }
    Ok(data)
}

impl<B: Keychain> Vault<B> {
    fn new(backend: B, dir: PathBuf) -> Self {
        Self {
            backend,
            dir,
            key: None,
            blocked: None,
        }
    }

    fn run<T>(&mut self, retry: bool, action: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        if retry {
            self.blocked = None;
        }
        if let Some(error) = &self.blocked {
            return Err(error.clone());
        }
        fs::create_dir_all(&self.dir).map_err(|_| IO_ERROR)?;
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.dir.join("store.lock"))
            .map_err(|_| IO_ERROR)?;
        fs2::FileExt::lock_exclusive(&lock).map_err(|_| IO_ERROR)?;
        let result = action(self);
        if let Err(error) = &result {
            if *error == DENIED || *error == MIGRATE {
                self.blocked = Some(error.clone());
            }
        }
        result
    }

    fn unlock(&mut self) -> Result<&Key> {
        if self.key.is_none() {
            let bytes = Zeroizing::new(self.backend.read(MASTER)?);
            self.key = Some(Zeroizing::new(
                bytes.as_slice().try_into().map_err(|_| INVALID)?,
            ));
        }
        self.key.as_ref().ok_or(INVALID)
    }

    fn commit(&mut self, value: Value) -> Result<()> {
        let file = self.dir.join("account.enc");
        if let Some(key) = &self.key {
            let data = encrypt(key, &value)?;
            return crate::settings::atomic_private_write(&file, &data).map_err(|_| IO_ERROR);
        }
        let key = Zeroizing::new(random::<32>()?);
        let data = encrypt(&key, &value)?;
        // Stage ciphertext before adding the key. A crash after add is
        // recoverable without overwriting the Keychain item on the next run.
        let pending = self.dir.join("account.pending");
        crate::settings::atomic_private_write(&pending, &data).map_err(|_| IO_ERROR)?;
        self.backend.add(MASTER, key.as_ref())?;
        if self.unlock()? != &key {
            self.key = None;
            return Err(INVALID);
        }
        fs::rename(pending, file).map_err(|_| IO_ERROR)
    }

    pub(super) fn load(&mut self, explicit: bool) -> Result<Option<PersistedAccount>> {
        let file = self.dir.join("account.enc");
        let present = file.try_exists().map_err(|_| IO_ERROR)?;
        if present || self.key.is_some() || self.backend.exists(MASTER)? {
            let pending = self.dir.join("account.pending");
            let path = if present { &file } else { &pending };
            if fs::metadata(path).map_err(|_| IO_ERROR)?.len() > MAX_BYTES as u64 {
                return Err(INVALID);
            }
            let bytes = fs::read(path).map_err(|_| IO_ERROR)?;
            let saved = decrypt(self.unlock()?, &bytes)?;
            if !present {
                fs::rename(&pending, &file).map_err(|_| IO_ERROR)?;
            }
            return Ok(saved);
        }
        if self.backend.exists(Z8_LOGOUT_TOMBSTONE_TARGET)?
            || !self.backend.exists(Z8_CREDENTIAL_ACCOUNT)?
        {
            return Ok(None);
        }
        if !explicit {
            return Err(MIGRATE);
        }
        // v3 entries are kept intact, including after a successful import.
        // Only a deliberate logout may delete the original snapshot.
        let saved = load_snapshot_with(|target| {
            if target == Z8_LOGOUT_TOMBSTONE_TARGET {
                return if self.backend.exists(target)? {
                    Err(MIGRATE)
                } else {
                    Ok(None)
                };
            }
            decode_credential_blob(&Zeroizing::new(self.backend.read(target)?)).map(Some)
        })?
        .ok_or(INVALID)?;
        self.commit(payload(Some((&saved.session, &saved.keys)))?)?;
        Ok(Some(saved))
    }

    pub(super) fn save(&mut self, session: &AccountSession, keys: &[AccountApiKey]) -> Result<()> {
        // Never replace unreadable data, or silently overwrite a pending import.
        self.load(false)?;
        self.commit(payload(Some((session, keys)))?)
    }

    pub(super) fn clear(&mut self) -> Result<()> {
        self.load(false)?;
        if self.key.is_some() {
            self.commit(Value::Null)?;
        }
        if self.backend.exists(Z8_CREDENTIAL_ACCOUNT)?
            || self.backend.exists(Z8_LOGOUT_TOMBSTONE_TARGET)?
        {
            if !self.backend.exists(Z8_LOGOUT_TOMBSTONE_TARGET)? {
                self.backend.add(
                    Z8_LOGOUT_TOMBSTONE_TARGET,
                    Z8_LOGOUT_TOMBSTONE_PAYLOAD.as_bytes(),
                )?;
            }
            for bank in ["a", "b"] {
                for i in 0..MAX_PERSISTED_KEYS {
                    self.backend.remove(&key_target(bank, i))?;
                }
            }
            self.backend.remove(Z8_CREDENTIAL_ACCOUNT)?;
            self.backend.remove(Z8_LOGOUT_TOMBSTONE_TARGET)?;
        }
        self.key = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        cell::{Cell, RefCell},
        collections::HashMap,
    };

    #[derive(Default)]
    struct Memory(RefCell<HashMap<String, Vec<u8>>>);
    impl Keychain for Memory {
        fn exists(&self, a: &str) -> Result<bool> {
            Ok(self.0.borrow().contains_key(a))
        }
        fn read(&self, a: &str) -> Result<Vec<u8>> {
            self.0.borrow().get(a).cloned().ok_or(DENIED)
        }
        fn add(&self, a: &str, data: &[u8]) -> Result<()> {
            if self.exists(a)? {
                return Err(DENIED);
            }
            self.0.borrow_mut().insert(a.into(), data.into());
            Ok(())
        }
        fn remove(&self, a: &str) -> Result<()> {
            self.0.borrow_mut().remove(a);
            Ok(())
        }
    }

    struct Probe<B> {
        inner: B,
        reads: Cell<usize>,
        deny_at: Cell<usize>,
    }

    impl<B: Keychain> Keychain for Probe<B> {
        fn exists(&self, a: &str) -> Result<bool> {
            self.inner.exists(a)
        }
        fn read(&self, a: &str) -> Result<Vec<u8>> {
            self.reads.set(self.reads.get() + 1);
            if self.reads.get() == self.deny_at.get() {
                return Err(DENIED);
            }
            self.inner.read(a)
        }
        fn add(&self, a: &str, data: &[u8]) -> Result<()> {
            self.inner.add(a, data)
        }
        fn remove(&self, a: &str) -> Result<()> {
            self.inner.remove(a)
        }
    }

    fn sample() -> (AccountSession, Vec<AccountApiKey>) {
        let session = AccountSession::from_persisted_value(&json!({
            "access_token": "synthetic-session", "refresh_token": "synthetic-refresh",
            "user": {"email": "user@example.com"}
        }))
        .unwrap();
        let keys = (1..=10)
            .map(|i| {
                AccountApiKey::from_persisted_value(&json!({
                    "id": i.to_string(), "name": format!("fixture-{i}"), "status": "active",
                    "key": format!("synthetic-value-{i}")
                }))
                .unwrap()
            })
            .collect();
        (session, keys)
    }

    fn upgrade<B: Keychain>(backend: B, after_import: impl FnOnce(&std::path::Path)) {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().to_owned();
        let file = dir.join("account.enc");
        let (session, keys) = sample();
        let expected = payload(Some((&session, &keys))).unwrap();
        // Generate the prior release's actual bank format, including secrets.
        Z8SecureStore
            .save_with(
                &session,
                &keys,
                |_| Ok(None),
                |a, v| backend.add(a, v.as_bytes()),
                |_| Ok(()),
            )
            .unwrap();
        let mut v = Vault::new(
            Probe {
                inner: backend,
                reads: Cell::new(0),
                deny_at: Cell::new(4),
            },
            dir.clone(),
        );
        assert!(v.run(false, |v| v.load(false)).err() == Some(MIGRATE));
        assert_eq!(v.backend.reads.get(), 0);
        assert!(v.run(true, |v| v.load(true)).err() == Some(DENIED));
        for _ in 0..10 {
            assert!(v.run(false, |v| v.load(false)).is_err());
        }
        assert!(v.run(false, |v| v.save(&session, &[])).is_err());
        assert_eq!(v.backend.reads.get(), 4);
        assert!(!file.exists() && !v.backend.exists(MASTER).unwrap());
        let migrated = v.run(true, |v| v.load(true)).unwrap().unwrap();
        assert!(payload(Some((&migrated.session, &migrated.keys))).unwrap() == expected);
        assert!(v.backend.exists(Z8_CREDENTIAL_ACCOUNT).unwrap());
        after_import(&dir);
        let data = fs::read(&file).unwrap();
        assert!(!String::from_utf8_lossy(&data).contains("synthetic-"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o077, 0);
        }
        // Restart with an empty process cache. One denial, then one explicit
        // retry, regardless of how many status/refresh requests follow.
        let mut v = Vault::new(v.backend, dir.clone());
        let start = v.backend.reads.get();
        v.backend.deny_at.set(start + 1);
        for _ in 0..10 {
            assert!(v.run(false, |v| v.load(false)).is_err());
        }
        assert_eq!(v.backend.reads.get(), start + 1);
        v.run(true, |v| v.load(true)).unwrap();
        for _ in 0..10 {
            let saved = v.run(false, |v| v.load(false)).unwrap().unwrap();
            assert!(payload(Some((&saved.session, &saved.keys))).unwrap() == expected);
        }
        v.run(false, |v| v.save(&session, &keys)).unwrap();
        assert_eq!(v.backend.reads.get(), start + 2);
        assert_ne!(data, fs::read(&file).unwrap());
        v.run(false, |v| v.clear()).unwrap();
        let mut v = Vault::new(v.backend, dir);
        assert!(v.run(false, |v| v.load(false)).unwrap().is_none());
        assert!(!v.backend.exists(Z8_CREDENTIAL_ACCOUNT).unwrap());
        assert!(!v.backend.exists(&key_target("a", 9)).unwrap());
    }

    #[test]
    fn ten_key_upgrade_denial_retry_restart_logout() {
        upgrade(Memory::default(), |_| {});
    }

    #[test]
    fn failed_first_write_preserves_the_complete_old_bank() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().to_owned();
        let (session, keys) = sample();
        let mut v = Vault::new(Memory::default(), dir.clone());
        Z8SecureStore
            .save_with(
                &session,
                &keys,
                |_| Ok(None),
                |a, data| v.backend.add(a, data.as_bytes()),
                |_| Ok(()),
            )
            .unwrap();
        fs::create_dir(dir.join("account.pending")).unwrap();
        assert!(v.run(true, |v| v.load(true)).is_err());
        assert!(!v.backend.exists(MASTER).unwrap());
        assert!(!dir.join("account.enc").exists());
        fs::remove_dir(dir.join("account.pending")).unwrap();
        let saved = v.run(true, |v| v.load(true)).unwrap().unwrap();
        assert!(
            payload(Some((&saved.session, &saved.keys))).unwrap()
                == payload(Some((&session, &keys))).unwrap()
        );
    }

    #[test]
    fn missing_key_or_damaged_file_never_replaces_snapshot() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().to_owned();
        let (session, keys) = sample();
        let mut v = Vault::new(Memory::default(), dir.clone());
        v.run(false, |v| v.save(&session, &keys)).unwrap();
        let file = dir.join("account.enc");
        let mut data = fs::read(&file).unwrap();
        *data.last_mut().unwrap() ^= 1;
        fs::write(&file, &data).unwrap();
        assert!(v.run(false, |v| v.save(&session, &[])).is_err());
        v.backend.remove(MASTER).unwrap();
        let mut v = Vault::new(v.backend, dir);
        assert!(v.run(false, |v| v.save(&session, &[])).is_err());
        assert!(!v.backend.exists(MASTER).unwrap());
        assert_eq!(data, fs::read(&file).unwrap());
    }

    #[test]
    fn interrupted_first_commit_recovers_and_old_logout_stays_hidden() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().to_owned();
        let mut v = Vault::new(Memory::default(), dir.clone());
        v.backend.add(Z8_CREDENTIAL_ACCOUNT, b"obsolete").unwrap();
        v.backend
            .add(Z8_LOGOUT_TOMBSTONE_TARGET, b"logout")
            .unwrap();
        assert!(v.run(true, |v| v.load(true)).unwrap().is_none());
        let (session, keys) = sample();
        v.run(false, |v| v.save(&session, &keys)).unwrap();
        fs::rename(dir.join("account.enc"), dir.join("account.pending")).unwrap();
        let mut v = Vault::new(v.backend, dir.clone());
        assert_eq!(
            v.run(false, |v| v.load(false)).unwrap().unwrap().keys.len(),
            10
        );
        assert!(dir.join("account.enc").exists());
        fs::remove_file(dir.join("account.enc")).unwrap();
        assert!(v.run(false, |v| v.save(&session, &[])).is_err());
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "Only launched by native_keychain_upgrade"]
    fn native_restart_child() {
        let service = std::env::var("Z8_TEST_SERVICE").unwrap();
        let id = uuid::Uuid::parse_str(service.strip_prefix("z8-vault-test-").unwrap()).unwrap();
        assert_eq!(service, format!("z8-vault-test-{id}"));
        let dir = PathBuf::from(std::env::var_os("Z8_TEST_DIR").unwrap());
        without_keychain_dialogs(|| {
            let mut v = Vault::new(Native(service), dir);
            let saved = v.run(false, |v| v.load(false)).unwrap().unwrap();
            let (session, keys) = sample();
            assert!(
                payload(Some((&saved.session, &saved.keys))).unwrap()
                    == payload(Some((&session, &keys))).unwrap()
            );
        })
        .unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "Only run explicitly in a logged-in macOS test session"]
    fn native_keychain_upgrade() {
        struct Cleanup(String);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let backend = Native(self.0.clone());
                for name in [MASTER, Z8_CREDENTIAL_ACCOUNT, Z8_LOGOUT_TOMBSTONE_TARGET] {
                    let _ = backend.remove(name);
                }
                for i in 0..10 {
                    let _ = backend.remove(&key_target("a", i));
                }
            }
        }
        without_keychain_dialogs(|| {
            let guard = Cleanup(format!("z8-vault-test-{}", uuid::Uuid::new_v4()));
            upgrade(Native(guard.0.clone()), |dir| {
                let status = std::process::Command::new(std::env::current_exe().unwrap())
                    .args([
                        "--ignored",
                        "--exact",
                        "z8_secure_store::mac_vault::tests::native_restart_child",
                    ])
                    .env("Z8_TEST_SERVICE", &guard.0)
                    .env("Z8_TEST_DIR", dir)
                    .status()
                    .unwrap();
                assert!(status.success());
            });
            let service = guard.0.clone();
            drop(guard);
            assert!(!Native(service).exists(MASTER).unwrap());
        })
        .expect("Keychain interaction must be disabled for this test");
    }
}
