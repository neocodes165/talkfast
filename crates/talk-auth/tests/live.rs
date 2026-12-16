// Needs a real server and Secret Service. Start the server with `scripts/dev-server.sh up`,
// then: set -a; . target/dev-server.env; set +a; cargo test -p talk-auth --test live -- --ignored

use serde_json::Value;
use talk_api::{ApiError, SecretString};
use talk_auth::{
    Account, CredentialStore, KeyringStore, MemoryStore, login_with_app_password, logout,
};

fn var(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} fehlt, siehe Kopfkommentar"))
}

// Exchanges the test user's regular password for an app password, as the browser
// login would hand out.
async fn new_app_password(url: &str, user: &str, password: &str) -> SecretString {
    let response: Value = reqwest::Client::new()
        .get(format!("{url}/ocs/v2.php/core/getapppassword"))
        .basic_auth(user, Some(password))
        .header("OCS-APIRequest", "true")
        .header("Accept", "application/json")
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    SecretString::new(
        response["ocs"]["data"]["apppassword"]
            .as_str()
            .expect("apppassword"),
    )
}

#[tokio::test]
#[ignore = "braucht einen laufenden Server, siehe Kopfkommentar"]
async fn app_password_login_and_logout_revokes_it() {
    let url = var("TALKFAST_IT_URL");
    let user = var("TALKFAST_IT_USER");
    let app_password = new_app_password(&url, &user, &var("TALKFAST_IT_PASSWORD")).await;

    let session = login_with_app_password(&url, &user, app_password)
        .await
        .unwrap();
    assert!(session.capabilities.spreed.is_some());
    let store = MemoryStore::default();
    session.save(&store).await.unwrap();

    let outcome = logout(&store, &session.client).await.unwrap();
    assert!(outcome.server_error.is_none(), "{:?}", outcome.server_error);
    assert!(store.load().await.unwrap().is_none());
    let revoked = session.client.capabilities().await;
    assert!(
        matches!(revoked, Err(ApiError::Unauthorized)),
        "App-Passwort ist nach dem Logout noch gültig: {revoked:?}"
    );
}

#[tokio::test]
#[ignore = "schreibt einen Testeintrag in den Schlüsselbund der Sitzung"]
async fn keyring_round_trip() {
    let store = KeyringStore::open_for("talkfast-test").await.unwrap();
    let account = Account {
        server: "https://cloud.example.com/".parse().unwrap(),
        login_name: "test-user".into(),
    };
    store
        .save(&account, &SecretString::new("dummy-1"))
        .await
        .unwrap();
    store
        .save(&account, &SecretString::new("dummy-2"))
        .await
        .unwrap();
    let loaded = store.load().await.unwrap().expect("gespeicherter Eintrag");
    assert_eq!(loaded.account, account);
    assert_eq!(loaded.app_password.expose(), "dummy-2");

    // Another account replaces the previous one instead of adding a second entry.
    let other = Account {
        login_name: "other-user".into(),
        ..account.clone()
    };
    store
        .save(&other, &SecretString::new("dummy-3"))
        .await
        .unwrap();
    let loaded = store.load().await.unwrap().expect("gespeicherter Eintrag");
    assert_eq!(loaded.account, other);

    store.delete().await.unwrap();
    assert!(store.load().await.unwrap().is_none());

    // The cache key lives in its own entry per cache path and survives replacing the
    // account.
    let (first, second) = (
        "/tmp/talkfast-test/a/cache.db",
        "/tmp/talkfast-test/b/cache.db",
    );
    store
        .save_database_key(first, &SecretString::new("ab".repeat(32)))
        .await
        .unwrap();
    store
        .save_database_key(first, &SecretString::new("cd".repeat(32)))
        .await
        .unwrap();
    store
        .save_database_key(second, &SecretString::new("ef".repeat(32)))
        .await
        .unwrap();
    let key = store
        .load_database_key(first)
        .await
        .unwrap()
        .expect("Schlüssel");
    assert_eq!(key.expose(), "cd".repeat(32));
    store.delete_database_key(first).await.unwrap();
    assert!(store.load_database_key(first).await.unwrap().is_none());
    let other = store
        .load_database_key(second)
        .await
        .unwrap()
        .expect("zweiter Schlüssel");
    assert_eq!(other.expose(), "ef".repeat(32));
    store.delete_database_key(second).await.unwrap();
}

#[tokio::test]
#[ignore = "schreibt einen Testeintrag in den Schlüsselbund der Sitzung"]
async fn legacy_cache_key_is_read_and_removed_alone() {
    const APPLICATION: &str = "talkfast-legacy-test";
    let keyring = oo7::Keyring::new().await.unwrap();
    // Entry as written before the key was bound to the cache path.
    keyring
        .create_item(
            "TalkFast (Schlüssel des lokalen Caches)",
            &[("application", APPLICATION), ("type", "database-key")],
            oo7::Secret::text("12".repeat(32)),
            true,
        )
        .await
        .unwrap();
    let store = KeyringStore::open_for(APPLICATION).await.unwrap();
    let cache = "/tmp/talkfast-test/legacy/cache.db";
    store
        .save_database_key(cache, &SecretString::new("34".repeat(32)))
        .await
        .unwrap();

    let legacy = store
        .load_legacy_database_key()
        .await
        .unwrap()
        .expect("alter Schlüssel");
    assert_eq!(legacy.expose(), "12".repeat(32));
    store.delete_legacy_database_key().await.unwrap();
    assert!(store.load_legacy_database_key().await.unwrap().is_none());
    let bound = store
        .load_database_key(cache)
        .await
        .unwrap()
        .expect("gebundener Schlüssel");
    assert_eq!(
        bound.expose(),
        "34".repeat(32),
        "Eintrag mit Pfad mitgelöscht"
    );
    store.delete_database_key(cache).await.unwrap();
}
