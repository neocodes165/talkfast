use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use talk_api::{ApiError, TalkClient};
use talk_store::Store;
use tokio::sync::{Notify, mpsc};

use crate::config::SyncIntervals;
use crate::messages::{ConnectionState, Event};

pub(crate) type Sink = Arc<dyn Fn(Event) + Send + Sync>;

// Messages from background tasks to the actor.
pub(crate) enum Internal {
    LoginSucceeded(Box<talk_auth::Session>),
    // The stored app password was rejected, confirmed by check_login (revoked or
    // expired). Carries the session generation, so a late message from an old session
    // is ignored.
    AuthLost { generation: u64 },
    // check_login succeeded after a 401: a single endpoint refused the request.
    LoginStillValid { generation: u64 },
}

// State shared by the sync tasks of one logged-in session.
pub(crate) struct Ctx {
    pub(crate) client: TalkClient,
    pub(crate) store: Store,
    pub(crate) intervals: SyncIntervals,
    pub(crate) refresh_rooms: Notify,
    pub(crate) outbox_wake: Notify,
    pub(crate) notifications_wake: Notify,
    push_connected: AtomicBool,
    pub(crate) generation: u64,
    sink: Sink,
    internal: mpsc::UnboundedSender<Internal>,
    own_id: RwLock<String>,
    active_room: Mutex<Option<String>>,
    connection: Mutex<Option<ConnectionState>>,
    last_error: Mutex<Option<String>>,
    // Start of the last login check after a 401, to check at most once per interval.
    login_checked: Mutex<Option<Instant>>,
}

// A single endpoint answering 401 (e.g. a federated room) is retried with backoff; the
// login itself is checked at most this often.
const LOGIN_CHECK_INTERVAL: Duration = Duration::from_secs(60);

impl Ctx {
    pub(crate) fn new(
        client: TalkClient,
        store: Store,
        intervals: SyncIntervals,
        sink: Sink,
        internal: mpsc::UnboundedSender<Internal>,
        own_id: String,
        generation: u64,
    ) -> Self {
        Self {
            client,
            store,
            intervals,
            refresh_rooms: Notify::new(),
            outbox_wake: Notify::new(),
            notifications_wake: Notify::new(),
            push_connected: AtomicBool::new(false),
            generation,
            sink,
            internal,
            own_id: RwLock::new(own_id),
            active_room: Mutex::new(None),
            connection: Mutex::new(None),
            last_error: Mutex::new(None),
            login_checked: Mutex::new(None),
        }
    }

    pub(crate) fn set_push_connected(&self, connected: bool) {
        self.push_connected.store(connected, Ordering::Relaxed);
    }

    pub(crate) fn notification_interval(&self) -> Duration {
        if self.push_connected.load(Ordering::Relaxed) {
            self.intervals.notifications_with_push
        } else {
            self.intervals.notifications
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
        if state == ConnectionState::Online {
            *self.last_error.lock().expect("error lock") = None;
        }
        let mut current = self.connection.lock().expect("connection lock");
        if current.as_ref() != Some(&state) {
            *current = Some(state.clone());
            drop(current);
            self.emit(Event::Connection(state));
        }
    }

    // Common reaction of the sync tasks to an API error.
    // Every error lets the task retry with backoff; the session ends only through the
    // actor (logout, or Internal::AuthLost after a failed login check).
    pub(crate) fn handle_error(&self, error: ApiError) {
        match error {
            // A 401 from one endpoint does not prove that the app password is gone. Only a
            // failed check_login ends the session (Internal::AuthLost).
            ApiError::Unauthorized => {
                self.check_login();
            }
            error if error.is_transient() => {
                self.set_connection(ConnectionState::Offline {
                    message: error.to_string(),
                });
            }
            error => {
                self.report_once(error.to_string());
            }
        }
    }

    fn check_login(&self) {
        {
            let mut checked = self.login_checked.lock().expect("login check lock");
            if checked.is_some_and(|at| at.elapsed() < LOGIN_CHECK_INTERVAL) {
                return;
            }
            *checked = Some(Instant::now());
        }
        let client = self.client.clone();
        let internal = self.internal.clone();
        let generation = self.generation;
        tokio::spawn(async move {
            match client.check_login().await {
                Err(ApiError::Unauthorized) => {
                    tracing::warn!("Anmeldung vom Server abgelehnt, App-Passwort ungültig");
                    let _actor_gone = internal.send(Internal::AuthLost { generation });
                }
                Ok(()) => {
                    tracing::warn!(
                        "Server lehnte eine Anfrage mit 401 ab, die Anmeldung ist gültig"
                    );
                    let _actor_gone = internal.send(Internal::LoginStillValid { generation });
                }
                Err(error) => {
                    tracing::warn!(%error, "Anmeldung konnte nicht geprüft werden");
                }
            }
        });
    }

    // Repeated identical errors of a retrying task are reported once, until the next
    // successful request.
    pub(crate) fn report_once(&self, message: String) {
        let mut last = self.last_error.lock().expect("error lock");
        if last.as_deref() != Some(message.as_str()) {
            *last = Some(message.clone());
            drop(last);
            tracing::warn!(%message, "Fehler im Sync");
            self.emit(Event::Error { message });
        }
    }
}
