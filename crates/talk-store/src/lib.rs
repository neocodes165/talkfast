mod db;
mod error;
mod key;
mod schema;
mod store;

pub use db::{CachedRoom, Db, HistoryWindow, OutboxEntry, OutboxState};
pub use error::StoreError;
pub use key::DatabaseKey;
pub use store::Store;

pub type Result<T> = std::result::Result<T, StoreError>;
