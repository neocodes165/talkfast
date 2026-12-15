#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("Der lokale Cache lässt sich mit dem gespeicherten Schlüssel nicht öffnen")]
    WrongKey,

    #[error("Der lokale Cache stammt von einer neueren TalkFast-Version (Schema {found})")]
    SchemaTooNew { found: i64 },

    #[error("Datenbankfehler im lokalen Cache: {0}")]
    Sqlite(#[from] rusqlite::Error),

    #[error("Ungültige Daten im lokalen Cache: {0}")]
    Json(#[from] serde_json::Error),

    #[error("Zufallszahlen für den Cache konnten nicht erzeugt werden: {0}")]
    Random(String),

    #[error("Dateifehler im lokalen Cache: {0}")]
    Io(#[from] std::io::Error),

    // A batch failed to commit; the error text is shared by every job in that batch.
    #[error("Änderungen am lokalen Cache konnten nicht gespeichert werden: {0}")]
    Commit(String),

    #[error("Der lokale Cache ist geschlossen")]
    Closed,

    #[error("Interner Fehler bei einem Zugriff auf den lokalen Cache")]
    JobPanicked,
}
