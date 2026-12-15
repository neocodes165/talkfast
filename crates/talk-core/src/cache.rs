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
    let path = path(dir);
    let stored_key = credentials
        .load_database_key()
        .await
        .map_err(|e| e.to_string())?
        .and_then(|hex| DatabaseKey::from_hex(hex.expose()));
    let mut reset_reason = None;
    let key = match stored_key {
        Some(key) => key,
        None => {
            if path.exists() {
                reset_reason =
                    Some("Der Schlüssel des lokalen Caches fehlt im Schlüsselbund".into());
                Store::destroy(&path).map_err(|e| e.to_string())?;
            }
            new_key(credentials).await?
        }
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

async fn new_key<S: CredentialStore>(credentials: &S) -> Result<DatabaseKey, String> {
    let key = DatabaseKey::generate().map_err(|e| e.to_string())?;
    credentials
        .save_database_key(&SecretString::new(key.to_hex().as_str()))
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
    Store::destroy(&path(dir)).map_err(|e| e.to_string())?;
    credentials
        .delete_database_key()
        .await
        .map_err(|e| e.to_string())
}
