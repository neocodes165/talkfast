use std::future::Future;
use std::sync::Arc;
use std::thread::JoinHandle as ThreadHandle;

use talk_api::TalkClient;
use talk_auth::{Account, AuthError, CredentialStore};
use tokio::sync::mpsc;
use tokio::task::{JoinHandle, JoinSet};

use crate::actions::{self, Action};
use crate::cache;
use crate::config::CoreConfig;
use crate::context::{Ctx, Internal, Sink};
use crate::messages::{AccountInfo, Command, Event};
use crate::new_chat;
use crate::sync::{chat, notifications, outbox, push, rooms};

// Handle to the background core. Runs its own thread with a tokio runtime; the UI
// sends Commands and receives Events through the sink, which is called on a core
// thread and must hand events over to the UI thread itself.
pub struct Core {
    commands: Option<mpsc::UnboundedSender<Command>>,
    thread: Option<ThreadHandle<()>>,
}

impl Core {
    pub fn start<S, F>(
        config: CoreConfig,
        credentials: F,
        sink: impl Fn(Event) + Send + Sync + 'static,
    ) -> std::io::Result<Self>
    where
        S: CredentialStore + 'static,
        F: Future<Output = talk_auth::Result<S>> + Send + 'static,
    {
        let (commands, receiver) = mpsc::unbounded_channel();
        let sink: Sink = Arc::new(sink);
        let thread = std::thread::Builder::new()
            .name("talk-core".into())
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .thread_name("talk-core-worker")
                    .enable_all()
                    .build();
                match runtime {
                    Ok(runtime) => runtime.block_on(run(config, credentials, sink, receiver)),
                    Err(error) => sink(Event::Error {
                        message: format!("Der Hintergrunddienst konnte nicht starten: {error}"),
                    }),
                }
            })?;
        Ok(Self {
            commands: Some(commands),
            thread: Some(thread),
        })
    }

    // Never blocks; commands after shutdown are dropped.
    pub fn send(&self, command: Command) {
        if let Some(commands) = &self.commands {
            let _core_stopped = commands.send(command);
        }
    }
}

impl Drop for Core {
    // Stops the sync tasks and closes the cache cleanly before the process exits.
    fn drop(&mut self) {
        self.commands = None;
        if let Some(thread) = self.thread.take() {
            let _core_panicked = thread.join();
        }
    }
}

struct Session {
    ctx: Arc<Ctx>,
    tasks: Vec<JoinHandle<()>>,
    chat: Option<JoinHandle<()>>,
    // Short-lived requests (older messages, searches) of this session.
    requests: JoinSet<()>,
    // Message changes and read markers, sent in order by actions::run.
    actions: mpsc::UnboundedSender<Action>,
}

impl Session {
    // Finished tasks stay in the JoinSet until joined: drained here so frequent
    // searches do not pile up for the whole session.
    fn request(&mut self, task: impl Future<Output = ()> + Send + 'static) {
        while let Some(finished) = self.requests.try_join_next() {
            if let Err(error) = finished
                && error.is_panic()
            {
                tracing::error!(%error, "Anfrage abgestürzt");
            }
        }
        self.requests.spawn(task);
    }

    fn queue(&self, action: Action) {
        // Fails only once the session is being stopped; the action is moot then.
        let _session_ended = self.actions.send(action);
    }
}

struct Actor<S> {
    config: CoreConfig,
    credentials: Arc<S>,
    sink: Sink,
    internal: mpsc::UnboundedSender<Internal>,
    session: Option<Session>,
    login: Option<JoinHandle<()>>,
    generation: u64,
}

async fn run<S, F>(
    config: CoreConfig,
    credentials: F,
    sink: Sink,
    mut commands: mpsc::UnboundedReceiver<Command>,
) where
    S: CredentialStore + 'static,
    F: Future<Output = talk_auth::Result<S>>,
{
    let credentials = match credentials.await {
        Ok(credentials) => Arc::new(credentials),
        Err(error) => {
            sink(Event::KeyringUnavailable {
                message: error.to_string(),
            });
            while commands.recv().await.is_some() {}
            return;
        }
    };
    let (internal, mut internal_rx) = mpsc::unbounded_channel();
    let mut actor = Actor {
        config,
        credentials,
        sink,
        internal,
        session: None,
        login: None,
        generation: 0,
    };
    actor.restore().await;
    loop {
        tokio::select! {
            command = commands.recv() => match command {
                Some(command) => actor.handle(command).await,
                None => break,
            },
            Some(message) = internal_rx.recv() => actor.handle_internal(message).await,
        }
    }
    actor.stop_session().await;
}

impl<S: CredentialStore + 'static> Actor<S> {
    fn emit(&self, event: Event) {
        (self.sink)(event);
    }

    async fn restore(&mut self) {
        match self.credentials.load().await {
            Ok(Some(stored)) => match stored.client() {
                Ok(client) => self.start_session(stored.account, client).await,
                Err(error) => self.emit(Event::LoginRequired {
                    reason: Some(error.to_string()),
                }),
            },
            Ok(None) => self.emit(Event::LoginRequired { reason: None }),
            Err(error @ (AuthError::KeyringUnavailable(_) | AuthError::KeyringDismissed)) => {
                self.emit(Event::KeyringUnavailable {
                    message: error.to_string(),
                });
            }
            Err(error) => self.emit(Event::LoginRequired {
                reason: Some(error.to_string()),
            }),
        }
    }

    async fn start_session(&mut self, account: Account, client: TalkClient) {
        let store = match cache::open(
            &self.config.data_dir,
            &*self.credentials,
            &account,
            &self.sink,
        )
        .await
        {
            Ok(store) => store,
            Err(message) => {
                tracing::warn!(%message, "Cache konnte nicht geöffnet werden");
                self.emit(Event::Error { message });
                self.emit(Event::LoginRequired { reason: None });
                return;
            }
        };
        let own_id = store
            .read(|db| db.meta("own_id"))
            .await
            .ok()
            .flatten()
            .unwrap_or_else(|| account.login_name.clone());
        self.generation += 1;
        let ctx = Arc::new(Ctx::new(
            client,
            store,
            self.config.intervals.clone(),
            self.sink.clone(),
            self.internal.clone(),
            own_id,
            self.generation,
        ));
        tracing::info!(server = %account.server.host_str().unwrap_or_default(), "Sitzung gestartet");
        self.emit(Event::LoggedIn {
            account: AccountInfo {
                server: account.server,
                login_name: account.login_name,
            },
        });
        // Cold start: the cached room list goes out before any network request.
        rooms::emit_rooms(&ctx).await;
        let tasks = vec![
            tokio::spawn(rooms::run(ctx.clone())),
            tokio::spawn(outbox::run(ctx.clone())),
            tokio::spawn(notifications::run(ctx.clone())),
            tokio::spawn(push::run(ctx.clone())),
        ];
        let mut requests = JoinSet::new();
        requests.spawn(new_chat::server_features(ctx.clone()));
        let (actions, queued) = mpsc::unbounded_channel();
        // Queued like SetStatus, so a slower read cannot overwrite a newer choice.
        let _session_ended = actions.send(Action::LoadOwnStatus);
        let mut tasks = tasks;
        tasks.push(tokio::spawn(actions::run(ctx.clone(), queued)));
        self.session = Some(Session {
            ctx,
            tasks,
            chat: None,
            requests,
            actions,
        });
    }

    async fn stop_session(&mut self) {
        if let Some(mut session) = self.session.take() {
            session.requests.shutdown().await;
            for task in session.tasks.iter().chain(session.chat.iter()) {
                task.abort();
            }
            for task in session.tasks.into_iter().chain(session.chat) {
                let _aborted = task.await;
            }
            session.ctx.store.close().await;
        }
    }

    fn start_login<Fut>(&mut self, login: Fut)
    where
        Fut: Future<Output = ()> + Send + 'static,
    {
        if let Some(previous) = self.login.take() {
            previous.abort();
        }
        self.login = Some(tokio::spawn(login));
    }

    async fn handle(&mut self, command: Command) {
        match command {
            Command::StartBrowserLogin { server } => {
                let sink = self.sink.clone();
                let internal = self.internal.clone();
                self.start_login(async move {
                    let result = async {
                        let pending = talk_auth::start_browser_login(&server).await?;
                        sink(Event::LoginPageReady {
                            url: pending.page_url().clone(),
                        });
                        pending.finish().await
                    }
                    .await;
                    finish_login(&sink, &internal, result);
                });
            }
            Command::LoginWithAppPassword {
                server,
                login_name,
                app_password,
            } => {
                let sink = self.sink.clone();
                let internal = self.internal.clone();
                self.start_login(async move {
                    let result =
                        talk_auth::login_with_app_password(&server, &login_name, app_password)
                            .await;
                    finish_login(&sink, &internal, result);
                });
            }
            Command::CancelLogin => {
                if let Some(login) = self.login.take() {
                    login.abort();
                }
            }
            Command::Logout => self.logout().await,
            command => self.handle_session(command).await,
        }
    }

    async fn handle_session(&mut self, command: Command) {
        let Some(session) = &mut self.session else {
            return;
        };
        let ctx = session.ctx.clone();
        match command {
            Command::OpenRoom { token } => {
                if let Some(chat) = session.chat.take() {
                    chat.abort();
                }
                ctx.set_active(Some(token.clone()));
                session.chat = Some(tokio::spawn(chat::run(ctx, token)));
            }
            Command::CloseRoom => {
                if let Some(chat) = session.chat.take() {
                    chat.abort();
                }
                ctx.set_active(None);
            }
            Command::LoadOlder { token, before } => {
                session.request(chat::load_older(ctx, token, before));
            }
            Command::Send {
                token,
                text,
                reply_to,
            } => {
                let text = text.trim().to_owned();
                if text.is_empty() {
                    return;
                }
                let room = token.clone();
                let queued = ctx
                    .store
                    .write(move |db| db.enqueue(&room, &text, reply_to, false))
                    .await;
                match queued {
                    Ok(_) => {
                        chat::emit_outbox(&ctx, &token).await;
                        ctx.outbox_wake.notify_one();
                    }
                    Err(error) => self.emit(Event::Error {
                        message: error.to_string(),
                    }),
                }
            }
            Command::RetrySend { local_id } => {
                let changed = ctx
                    .store
                    .write(move |db| {
                        db.set_outbox_state(local_id, talk_store::OutboxState::Pending)?;
                        Ok(db
                            .outbox(None)?
                            .into_iter()
                            .find(|e| e.local_id == local_id)
                            .map(|e| e.room_token))
                    })
                    .await;
                self.after_outbox_change(&ctx, changed).await;
                ctx.outbox_wake.notify_one();
            }
            Command::DiscardPending { local_id } => {
                let changed = ctx
                    .store
                    .write(move |db| {
                        let token = db
                            .outbox(None)?
                            .into_iter()
                            .find(|e| e.local_id == local_id)
                            .map(|e| e.room_token);
                        db.remove_from_outbox(local_id)?;
                        Ok(token)
                    })
                    .await;
                self.after_outbox_change(&ctx, changed).await;
            }
            Command::MarkRead { token, message_id } => {
                let room = token.clone();
                let marked = ctx
                    .store
                    .write(move |db| db.mark_read_locally(&room, message_id))
                    .await;
                if let Err(error) = marked {
                    self.emit(Event::Error {
                        message: error.to_string(),
                    });
                    return;
                }
                rooms::emit_rooms(&ctx).await;
                session.queue(Action::MarkRead { token, message_id });
            }
            Command::LoadPreview {
                file_id,
                etag,
                size,
            } => session.request(actions::load_preview(ctx, file_id, etag, size)),
            Command::SearchMessages { query, cursor } => {
                session.request(actions::search_messages(ctx, query, cursor));
            }
            Command::SearchMentions { token, query } => {
                session.request(actions::search_mentions(ctx, token, query));
            }
            Command::SearchPeople {
                query,
                include_groups,
            } => {
                session.request(new_chat::search(ctx, query, include_groups));
            }
            Command::SetReaction {
                token,
                message_id,
                emoji,
                add,
            } => session.queue(Action::SetReaction {
                token,
                message_id,
                emoji,
                add,
            }),
            Command::EditMessage {
                token,
                message_id,
                text,
            } => session.queue(Action::Edit {
                token,
                message_id,
                text,
            }),
            Command::DeleteMessage { token, message_id } => {
                session.queue(Action::Delete { token, message_id });
            }
            Command::MarkUnread { token } => session.queue(Action::MarkUnread { token }),
            Command::SetNotificationLevel { token, level } => {
                session.queue(Action::SetNotificationLevel { token, level });
            }
            Command::SetStatus(presence) => session.queue(Action::SetStatus(presence)),
            Command::CreateChat(chat) => {
                session.request(new_chat::create(ctx, chat));
            }
            Command::StartBrowserLogin { .. }
            | Command::LoginWithAppPassword { .. }
            | Command::CancelLogin
            | Command::Logout => {}
        }
    }

    async fn after_outbox_change(&self, ctx: &Ctx, changed: talk_store::Result<Option<String>>) {
        match changed {
            Ok(Some(token)) => chat::emit_outbox(ctx, &token).await,
            Ok(None) => {}
            Err(error) => self.emit(Event::Error {
                message: error.to_string(),
            }),
        }
    }

    // Also works without a running session (after AuthLost or a failed start): local
    // credentials, cache and cache key are removed in any case.
    async fn logout(&mut self) {
        if let Some(login) = self.login.take() {
            login.abort();
        }
        let client = self.session.as_ref().map(|s| s.ctx.client.clone());
        self.stop_session().await;
        let warning = match client {
            Some(client) => match talk_auth::logout(&*self.credentials, &client).await {
                Ok(outcome) => outcome.server_error.map(|error| {
                    format!(
                        "Das App-Passwort konnte auf dem Server nicht widerrufen werden ({error}). Bitte in den Nextcloud-Einstellungen unter „Sicherheit“ entfernen."
                    )
                }),
                Err(error) => Some(error.to_string()),
            },
            None => self.credentials.delete().await.err().map(|e| e.to_string()),
        };
        let warning = match cache::remove(&self.config.data_dir, &*self.credentials).await {
            Ok(()) => warning,
            Err(error) => Some(warning.map_or(error.clone(), |w| format!("{w} {error}"))),
        };
        match &warning {
            None => tracing::info!("Abgemeldet, Zugangsdaten und Cache entfernt"),
            Some(warning) => tracing::warn!(%warning, "Abgemeldet mit Warnung"),
        }
        self.emit(Event::LoggedOut { warning });
    }

    async fn handle_internal(&mut self, message: Internal) {
        match message {
            Internal::LoginSucceeded(session) => {
                self.login = None;
                // Without a keyring neither the login nor the cache key can be kept;
                // the new app password is revoked so it does not stay valid unused.
                if let Err(error) = session.save(&*self.credentials).await {
                    let _revoke_failure_ignored = session.client.delete_app_password().await;
                    self.emit(Event::LoginFailed {
                        message: format!(
                            "Die Anmeldung konnte nicht im Schlüsselbund gespeichert werden: {error}"
                        ),
                    });
                    return;
                }
                // Switching accounts: the previous app password is revoked as on logout.
                if let Some(previous) = &self.session {
                    let _revoke_failure_ignored = previous.ctx.client.delete_app_password().await;
                }
                self.stop_session().await;
                let session = *session;
                self.start_session(session.account, session.client).await;
            }
            // Reported through report_once: a room that keeps answering 401 shows the
            // message once until a request succeeds, and never after the session ended.
            Internal::LoginStillValid { generation } => {
                if let Some(session) = &self.session
                    && session.ctx.generation == generation
                {
                    session.ctx.report_once(
                        "Der Server hat eine Anfrage ohne Berechtigung abgelehnt. \
                         Die Anmeldung ist weiterhin gültig."
                            .to_owned(),
                    );
                }
            }
            Internal::AuthLost { generation } => {
                if self.session.as_ref().map(|s| s.ctx.generation) != Some(generation) {
                    return;
                }
                tracing::warn!("Anmeldung ungültig, gespeichertes App-Passwort wird gelöscht");
                self.stop_session().await;
                if let Err(error) = self.credentials.delete().await {
                    self.emit(Event::Error {
                        message: error.to_string(),
                    });
                }
                self.emit(Event::LoginRequired {
                    reason: Some(
                        "Die Anmeldung ist abgelaufen oder wurde widerrufen. Bitte erneut anmelden."
                            .to_owned(),
                    ),
                });
            }
        }
    }
}

fn finish_login(
    sink: &Sink,
    internal: &mpsc::UnboundedSender<Internal>,
    result: talk_auth::Result<talk_auth::Session>,
) {
    match result {
        Ok(session) => {
            let _actor_gone = internal.send(Internal::LoginSucceeded(Box::new(session)));
        }
        Err(error) => sink(Event::LoginFailed {
            message: error.to_string(),
        }),
    }
}
