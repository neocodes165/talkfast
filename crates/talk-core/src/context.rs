use std::sync::{Arc, Mutex, RwLock};

use talk_api::{ApiError, TalkClient};
use talk_store::Store;
use tokio::sync::{Notify, mpsc};

use crate::config::SyncIntervals;
use crate::messages::{ConnectionState, Event};

pub(crate) type Sink = Arc<dyn Fn(Event) + Send + Sync>;

// Messages from background tasks to the actor.
pub(crate) enum Internal {
    LoginSucceeded(Box<talk_auth::Session>),
    // The server rejected the stored app password (revoked or expired).
    AuthLost,
}

pub(crate) enum Flow {
    Retry,
    Stop,
}

// State shared by the sync tasks of one logged-in session.
pub(crate) struct Ctx {
    pub(crate) client: TalkClient,
    pub(crate) store: Store,
    pub(crate) intervals: SyncIntervals,
    pub(crate) refresh_rooms: Notify,
    pub(crate) outbox_wake: Notify,
    sink: Sink,
    internal: mpsc::UnboundedSender<Internal>,
    own_id: RwLock<String>,
    active_room: Mutex<Option<String>>,
    connection: Mutex<Option<ConnectionState>>,
}

impl Ctx {
    pub(crate) fn new(
        client: TalkClient,
        store: Store,
        intervals: SyncIntervals,
        sink: Sink,
        internal: mpsc::UnboundedSender<Internal>,
        own_id: String,
    ) -> Self {
        Self {
            client,
            store,
            intervals,
            refresh_rooms: Notify::new(),
            outbox_wake: Notify::new(),
            sink,
            internal,
            own_id: RwLock::new(own_id),
            active_room: Mutex::new(None),
            connection: Mutex::new(None),
        }
    }

    pub(crate) fn emit(&self, event: Event) {
        (self.sink)(event);
    }

    pub(crate) fn own_id(&self) -> String {
        self.own_id.read().expect("own id lock").clone()
    }

    pub(crate) fn set_own_id(&self, id: &str) {
        let mut own = self.own_id.write().expect("own id lock");
        if *own != id {
            id.clone_into(&mut own);
        }
    }

    pub(crate) fn is_active(&self, token: &str) -> bool {
        self.active_room.lock().expect("room lock").as_deref() == Some(token)
    }

    pub(crate) fn set_active(&self, token: Option<String>) {
        *self.active_room.lock().expect("room lock") = token;
    }

    // Emits only changes, so a flapping task does not flood the UI.
    pub(crate) fn set_connection(&self, state: ConnectionState) {
        let mut current = self.connection.lock().expect("connection lock");
        if current.as_ref() != Some(&state) {
            *current = Some(state.clone());
            drop(current);
            self.emit(Event::Connection(state));
        }
    }

    // Common reaction of the sync tasks to an API error.
    pub(crate) fn handle_error(&self, error: ApiError) -> Flow {
        match error {
            ApiError::Unauthorized => {
                let _actor_gone = self.internal.send(Internal::AuthLost);
                Flow::Stop
            }
            error if error.is_transient() => {
                self.set_connection(ConnectionState::Offline {
                    message: error.to_string(),
                });
                Flow::Retry
            }
            error => {
                self.emit(Event::Error {
                    message: error.to_string(),
                });
                Flow::Retry
            }
        }
    }
}
