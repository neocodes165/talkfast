use talk_api::{Text, tr};

// Display is English for logs; `text()` is the message for the user, translated in the UI.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("The local cache cannot be opened with the stored key")]
    WrongKey,

    #[error("The local cache is from a newer TalkFast version (schema {found})")]
    SchemaTooNew { found: i64 },

    #[error("Database error in the local cache: {0}")]
    Sqlite(#[from] rusqlite::Error),

    #[error("Invalid data in the local cache: {0}")]
    Json(#[from] serde_json::Error),

    #[error("Random numbers for the cache could not be generated: {0}")]
    Random(String),

    #[error("File error in the local cache: {0}")]
    Io(#[from] std::io::Error),

    // A batch failed to commit; the error text is shared by every job in that batch.
    #[error("Changes to the local cache could not be saved: {0}")]
    Commit(String),

    #[error("The local cache is closed")]
    Closed,

    #[error("Internal error while accessing the local cache")]
    JobPanicked,
}

impl StoreError {
    pub fn text(&self) -> Text {
        match self {
            Self::WrongKey => tr("The local cache cannot be opened with the stored key"),
            Self::SchemaTooNew { found } => {
                tr("The local cache is from a newer TalkFast version (schema {found})")
                    .arg("found", found.to_string())
            }
            Self::Sqlite(error) => {
                tr("Database error in the local cache: {error}").arg("error", error.to_string())
            }
            Self::Json(error) => {
                tr("Invalid data in the local cache: {error}").arg("error", error.to_string())
            }
            Self::Random(error) => {
                tr("Random numbers for the cache could not be generated: {error}")
                    .arg("error", error.as_str())
            }
            Self::Io(error) => {
                tr("File error in the local cache: {error}").arg("error", error.to_string())
            }
            Self::Commit(error) => tr("Changes to the local cache could not be saved: {error}")
                .arg("error", error.as_str()),
            Self::Closed => tr("The local cache is closed"),
            Self::JobPanicked => tr("Internal error while accessing the local cache"),
        }
    }
}
