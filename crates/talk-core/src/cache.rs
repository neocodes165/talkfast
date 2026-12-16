use std::path::{Path, PathBuf};

use talk_api::SecretString;
use talk_auth::{Account, CredentialStore};
use talk_store::{DatabaseKey, Store, StoreError};

use crate::context::Sink;
use crate::messages::Event;

const FILE: &str = "cache.db";

pub(crate) fn path(dir: &Path) -> PathBuf {
    dir.join(FILE)
}

fn identity(account: &Account) -> String {
    format!("{}|{}", account.server, account.login_name)
}

// Opens the encrypted cache of `account`. A cache that cannot be opened (key missing
// or wrong, newer schema) or that belongs to another account is discarded: it only
// holds data the server still has.
pub(crate) async fn open<S: CredentialStore>(
    dir: &Path,
    credentials: &S,
    account: &Account,
    sink: &Sink,
) -> Result<Store, String> {
    create_private_dir(dir).map_err(|e| format!("Datenordner nicht anlegbar: {e}"))?;
    let dir = canonical(dir);
    let path = path(&dir);
    let scope = key_scope(&path)?;
    let stored_key = credentials
        .load_database_key(&scope)
        .await
        .map_err(|e| e.to_string())?
        .and_then(|hex| DatabaseKey::from_hex(hex.expose()));
    let mut reset_reason = None;
    let key = match stored_key {
        Some(key) => key,
        None => match adopt_legacy_key(credentials, &path, &scope).await? {
            Some(key) => key,
            None => {
                if path.exists() {
                    reset_reason =
                        Some("Der Schlüssel des lokalen Caches fehlt im Schlüsselbund".into());
                    Store::destroy(&path).map_err(|e| e.to_string())?;
                }
                new_key(credentials, &scope).await?
            }
        },
    };

    let store = match Store::open(&path, &key).await {
        Ok(store) => store,
        Err(error @ (StoreError::WrongKey | StoreError::SchemaTooNew { .. })) => {
            reset_reason = Some(error.to_string());
            Store::destroy(&path).map_err(|e| e.to_string())?;
            Store::open(&path, &key).await.map_err(|e| e.to_string())?
        }
        Err(error) => return Err(error.to_string()),
    };

    let identity = identity(account);
    let owner = store
        .read(|db| db.meta("account"))
        .await
        .map_err(|e| e.to_string())?;
    let store = if owner.is_some_and(|owner| owner != identity) {
        store.close().await;
        Store::destroy(&path).map_err(|e| e.to_string())?;
        Store::open(&path, &key).await.map_err(|e| e.to_string())?
    } else {
        store
    };
    store
        .write(move |db| db.set_meta("account", &identity))
        .await
        .map_err(|e| e.to_string())?;
    if let Some(reason) = reset_reason {
        sink(Event::CacheReset { reason });
    }
    Ok(store)
}

// Keyring scope of the cache key: the cache file path, canonical so that symlinks or
// doubled slashes do not make the key look missing.
fn key_scope(path: &Path) -> Result<String, String> {
    path.to_str().map(str::to_owned).ok_or_else(|| {
        format!(
            "Der Pfad des Datenordners ist kein gültiges UTF-8: {}",
            path.display()
        )
    })
}

fn canonical(dir: &Path) -> PathBuf {
    dir.canonicalize().unwrap_or_else(|_| dir.to_owned())
}

// Takes over a key stored before keys were bound to the cache path, but only for a
// cache file that actually opens with it; another data folder sharing the keyring
// must not claim it. Removing the old entry may fail without ending the session.
async fn adopt_legacy_key<S: CredentialStore>(
    credentials: &S,
    path: &Path,
    scope: &str,
) -> Result<Option<DatabaseKey>, String> {
    if !path.exists() {
        return Ok(None);
    }
    let legacy = match credentials.load_legacy_database_key().await {
        Ok(legacy) => legacy.and_then(|hex| DatabaseKey::from_hex(hex.expose())),
        Err(error) => {
            tracing::warn!(%error, "Alter Cache-Schlüssel nicht lesbar");
            None
        }
    };
    let Some(key) = legacy else {
        return Ok(None);
    };
    match Store::open(path, &key).await {
        Ok(store) => store.close().await,
        Err(_) => return Ok(None),
    }
    credentials
        .save_database_key(scope, &SecretString::new(key.to_hex().as_str()))
        .await
        .map_err(|e| e.to_string())?;
    if let Err(error) = credentials.delete_legacy_database_key().await {
        tracing::warn!(%error, "Alter Cache-Schlüssel konnte nicht entfernt werden");
    }
    tracing::info!("Cache-Schlüssel an den Cache-Pfad gebunden");
    Ok(Some(key))
}

async fn new_key<S: CredentialStore>(credentials: &S, scope: &str) -> Result<DatabaseKey, String> {
    let key = DatabaseKey::generate().map_err(|e| e.to_string())?;
    credentials
        .save_database_key(scope, &SecretString::new(key.to_hex().as_str()))
        .await
        .map_err(|e| e.to_string())?;
    Ok(key)
}

fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
}

// Removes cache and key, e.g. on logout.
pub(crate) async fn remove<S: CredentialStore>(dir: &Path, credentials: &S) -> Result<(), String> {
    let path = path(&canonical(dir));
    Store::destroy(&path).map_err(|e| e.to_string())?;
    credentials
        .delete_database_key(&key_scope(&path)?)
        .await
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use talk_api::SecretString;
    use talk_auth::{Account, CredentialStore, MemoryStore, Result, StoredLogin};
    use talk_store::{DatabaseKey, Store};

    use super::{key_scope, open, path};
    use crate::messages::Event;

    // MemoryStore plus a cache key as written before keys were bound to the path.
    #[derive(Default)]
    struct WithLegacy {
        inner: MemoryStore,
        legacy: Mutex<Option<SecretString>>,
    }

    impl CredentialStore for WithLegacy {
        async fn load(&self) -> Result<Option<StoredLogin>> {
            self.inner.load().await
        }
        async fn save(&self, account: &Account, app_password: &SecretString) -> Result<()> {
            self.inner.save(account, app_password).await
        }
        async fn delete(&self) -> Result<()> {
            self.inner.delete().await
        }
        async fn load_database_key(&self, cache: &str) -> Result<Option<SecretString>> {
            self.inner.load_database_key(cache).await
        }
        async fn save_database_key(&self, cache: &str, key: &SecretString) -> Result<()> {
            self.inner.save_database_key(cache, key).await
        }
        async fn delete_database_key(&self, cache: &str) -> Result<()> {
            self.inner.delete_database_key(cache).await
        }
        async fn load_legacy_database_key(&self) -> Result<Option<SecretString>> {
            Ok(self.legacy.lock().unwrap().clone())
        }
        async fn delete_legacy_database_key(&self) -> Result<()> {
            *self.legacy.lock().unwrap() = None;
            Ok(())
        }
    }

    fn account() -> Account {
        Account {
            server: "https://cloud.example.com/".parse().unwrap(),
            login_name: "alice".into(),
        }
    }

    fn collecting_sink() -> (crate::context::Sink, Arc<Mutex<Vec<String>>>) {
        let resets = Arc::new(Mutex::new(Vec::new()));
        let seen = resets.clone();
        let sink: crate::context::Sink = Arc::new(move |event| {
            if let Event::CacheReset { reason } = event {
                seen.lock().unwrap().push(reason);
            }
        });
        (sink, resets)
    }

    // Writes an existing cache with `key` and returns the hex form of the key.
    async fn existing_cache(dir: &std::path::Path, key: &DatabaseKey) {
        std::fs::create_dir_all(dir).unwrap();
        let store = Store::open(&path(dir), key).await.unwrap();
        store
            .write(|db| db.set_meta("marker", "alt"))
            .await
            .unwrap();
        store.close().await;
    }

    #[tokio::test]
    async fn legacy_key_is_adopted_by_the_cache_it_opens() {
        let dir = tempfile::tempdir().unwrap();
        let key = DatabaseKey::generate().unwrap();
        existing_cache(dir.path(), &key).await;
        let credentials = WithLegacy::default();
        *credentials.legacy.lock().unwrap() = Some(SecretString::new(key.to_hex().as_str()));
        let (sink, resets) = collecting_sink();

        let store = open(dir.path(), &credentials, &account(), &sink)
            .await
            .unwrap();

        let marker = store.read(|db| db.meta("marker")).await.unwrap();
        assert_eq!(marker.as_deref(), Some("alt"), "Cache wurde verworfen");
        assert!(resets.lock().unwrap().is_empty());
        assert!(credentials.legacy.lock().unwrap().is_none());
        let scope = key_scope(&path(&dir.path().canonicalize().unwrap())).unwrap();
        let bound = credentials
            .load_database_key(&scope)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(bound.expose(), key.to_hex().as_str());
        store.close().await;
    }

    #[tokio::test]
    async fn legacy_key_is_left_for_a_cache_it_does_not_open() {
        let dir = tempfile::tempdir().unwrap();
        existing_cache(dir.path(), &DatabaseKey::generate().unwrap()).await;
        let other_key = DatabaseKey::generate().unwrap().to_hex();
        let credentials = WithLegacy::default();
        *credentials.legacy.lock().unwrap() = Some(SecretString::new(other_key.as_str()));
        let (sink, resets) = collecting_sink();

        let store = open(dir.path(), &credentials, &account(), &sink)
            .await
            .unwrap();

        assert_eq!(resets.lock().unwrap().len(), 1);
        assert!(credentials.legacy.lock().unwrap().is_some());
        store.close().await;
    }

    #[tokio::test]
    async fn legacy_key_is_left_when_there_is_no_cache_file() {
        let dir = tempfile::tempdir().unwrap();
        let credentials = WithLegacy::default();
        *credentials.legacy.lock().unwrap() = Some(SecretString::new(
            DatabaseKey::generate().unwrap().to_hex().as_str(),
        ));
        let (sink, _resets) = collecting_sink();

        let store = open(dir.path(), &credentials, &account(), &sink)
            .await
            .unwrap();

        assert!(credentials.legacy.lock().unwrap().is_some());
        store.close().await;
    }
}
