use std::collections::HashMap;
use std::future::Future;
use std::sync::Mutex;

use talk_api::{Credentials, SecretString, TalkClient};
use url::Url;

use crate::account::Account;
use crate::{AuthError, Result};

const APPLICATION: &str = "talkfast";
const KIND: &str = "app-password";
const DATABASE_KEY: &str = "database-key";

#[derive(Debug, Clone)]
pub struct StoredLogin {
    pub account: Account,
    pub app_password: SecretString,
}

impl StoredLogin {
    // No network access: the app starts from the cache even when offline.
    pub fn client(&self) -> Result<TalkClient> {
        Ok(TalkClient::new(
            self.account.server.as_str(),
            Credentials {
                login_name: self.account.login_name.clone(),
                app_password: self.app_password.clone(),
            },
        )?)
    }
}

// Holds at most one account; saving replaces the previous one.
pub trait CredentialStore: Send + Sync {
    fn load(&self) -> impl Future<Output = Result<Option<StoredLogin>>> + Send;
    fn save(
        &self,
        account: &Account,
        app_password: &SecretString,
    ) -> impl Future<Output = Result<()>> + Send;
    fn delete(&self) -> impl Future<Output = Result<()>> + Send;

    // Key of the encrypted local cache, hex encoded; independent of the account so
    // that it can be removed together with the cache files.
    fn load_database_key(&self) -> impl Future<Output = Result<Option<SecretString>>> + Send;
    fn save_database_key(&self, key: &SecretString) -> impl Future<Output = Result<()>> + Send;
    fn delete_database_key(&self) -> impl Future<Output = Result<()>> + Send;
}

// Secret Service on the host, the Secret portal inside Flatpak.
pub struct KeyringStore {
    keyring: oo7::Keyring,
    application: String,
}

impl KeyringStore {
    pub async fn open() -> Result<Self> {
        Self::open_for(APPLICATION).await
    }

    // A separate application value keeps test entries apart from real ones.
    pub async fn open_for(application: &str) -> Result<Self> {
        Ok(Self {
            keyring: oo7::Keyring::new().await?,
            application: application.to_owned(),
        })
    }

    fn query(&self) -> [(&str, &str); 2] {
        [("application", self.application.as_str()), ("type", KIND)]
    }

    fn key_query(&self) -> [(&str, &str); 2] {
        [
            ("application", self.application.as_str()),
            ("type", DATABASE_KEY),
        ]
    }
}

impl CredentialStore for KeyringStore {
    async fn load(&self) -> Result<Option<StoredLogin>> {
        let items = self.keyring.search_items(&self.query()).await?;
        let Some(item) = items.into_iter().next() else {
            return Ok(None);
        };
        if item.is_locked().await? {
            item.unlock().await?;
        }
        let attributes = item.attributes().await?;
        let server = attributes
            .get("server")
            .and_then(|s| Url::parse(s).ok())
            .ok_or(AuthError::CorruptEntry)?;
        let login_name = attributes
            .get("login")
            .filter(|l| !l.is_empty())
            .ok_or(AuthError::CorruptEntry)?
            .clone();
        let secret = item.secret().await?;
        let app_password = secret
            .as_str()
            .filter(|s| !s.is_empty())
            .map(SecretString::new)
            .ok_or(AuthError::CorruptEntry)?;
        Ok(Some(StoredLogin {
            account: Account { server, login_name },
            app_password,
        }))
    }

    // Creates the new entry before removing others, so a failed save (for example a
    // dismissed unlock prompt) keeps the previous login.
    async fn save(&self, account: &Account, app_password: &SecretString) -> Result<()> {
        let mut attributes: HashMap<&str, &str> = self.query().into_iter().collect();
        attributes.insert("server", account.server.as_str());
        attributes.insert("login", &account.login_name);
        let label = format!(
            "TalkFast ({}@{})",
            account.login_name,
            account.server.host_str().unwrap_or_default()
        );
        self.keyring
            .create_item(
                &label,
                &attributes,
                oo7::Secret::text(app_password.expose()),
                true,
            )
            .await?;
        for item in self.keyring.search_items(&self.query()).await? {
            let stored = item.attributes().await?;
            let same = stored.get("server").map(String::as_str) == Some(account.server.as_str())
                && stored.get("login") == Some(&account.login_name);
            if !same {
                item.delete().await?;
            }
        }
        Ok(())
    }

    async fn delete(&self) -> Result<()> {
        self.keyring.delete(&self.query()).await?;
        Ok(())
    }

    async fn load_database_key(&self) -> Result<Option<SecretString>> {
        let Some(item) = self
            .keyring
            .search_items(&self.key_query())
            .await?
            .into_iter()
            .next()
        else {
            return Ok(None);
        };
        if item.is_locked().await? {
            item.unlock().await?;
        }
        let secret = item.secret().await?;
        secret
            .as_str()
            .filter(|s| !s.is_empty())
            .map(|s| Some(SecretString::new(s)))
            .ok_or(AuthError::CorruptEntry)
    }

    async fn save_database_key(&self, key: &SecretString) -> Result<()> {
        self.keyring
            .create_item(
                "TalkFast (Schlüssel des lokalen Caches)",
                &self.key_query(),
                oo7::Secret::text(key.expose()),
                true,
            )
            .await?;
        Ok(())
    }

    async fn delete_database_key(&self) -> Result<()> {
        self.keyring.delete(&self.key_query()).await?;
        Ok(())
    }
}

// For tests and sessions without a keyring; nothing survives a restart.
#[derive(Default)]
pub struct MemoryStore {
    entry: Mutex<Option<StoredLogin>>,
    database_key: Mutex<Option<SecretString>>,
}

impl CredentialStore for MemoryStore {
    async fn load(&self) -> Result<Option<StoredLogin>> {
        Ok(self.entry.lock().expect("store lock").clone())
    }

    async fn save(&self, account: &Account, app_password: &SecretString) -> Result<()> {
        *self.entry.lock().expect("store lock") = Some(StoredLogin {
            account: account.clone(),
            app_password: app_password.clone(),
        });
        Ok(())
    }

    async fn delete(&self) -> Result<()> {
        *self.entry.lock().expect("store lock") = None;
        Ok(())
    }

    async fn load_database_key(&self) -> Result<Option<SecretString>> {
        Ok(self.database_key.lock().expect("store lock").clone())
    }

    async fn save_database_key(&self, key: &SecretString) -> Result<()> {
        *self.database_key.lock().expect("store lock") = Some(key.clone());
        Ok(())
    }

    async fn delete_database_key(&self) -> Result<()> {
        *self.database_key.lock().expect("store lock") = None;
        Ok(())
    }
}

// Lets the app keep a handle to the store it gave to the core.
impl<T: CredentialStore> CredentialStore for std::sync::Arc<T> {
    fn load(&self) -> impl Future<Output = Result<Option<StoredLogin>>> + Send {
        (**self).load()
    }

    fn save(
        &self,
        account: &Account,
        app_password: &SecretString,
    ) -> impl Future<Output = Result<()>> + Send {
        (**self).save(account, app_password)
    }

    fn delete(&self) -> impl Future<Output = Result<()>> + Send {
        (**self).delete()
    }

    fn load_database_key(&self) -> impl Future<Output = Result<Option<SecretString>>> + Send {
        (**self).load_database_key()
    }

    fn save_database_key(&self, key: &SecretString) -> impl Future<Output = Result<()>> + Send {
        (**self).save_database_key(key)
    }

    fn delete_database_key(&self) -> impl Future<Output = Result<()>> + Send {
        (**self).delete_database_key()
    }
}
