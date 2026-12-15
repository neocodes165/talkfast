use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;

use tokio::sync::oneshot;

use crate::db::Db;
use crate::key::DatabaseKey;
use crate::{Result, StoreError};

// Upper bound of writes per transaction, so one batch cannot delay readers of the
// next commit for long.
const MAX_BATCH: usize = 256;

// A queued write. Jobs run inside the writer's batch transaction; their result is
// sent only after the batch has been committed.
trait WriteJob: Send {
    fn run(self: Box<Self>, db: &Db) -> Box<dyn Finished>;
    fn fail(self: Box<Self>, message: &str);
}

trait Finished: Send {
    fn succeeded(&self) -> bool;
    fn deliver(self: Box<Self>, commit_error: Option<&str>);
}

struct Job<R, F> {
    job: F,
    reply: oneshot::Sender<Result<R>>,
}

struct Ran<R> {
    result: Result<R>,
    reply: oneshot::Sender<Result<R>>,
}

impl<R, F> WriteJob for Job<R, F>
where
    R: Send + 'static,
    F: FnOnce(&Db) -> Result<R> + Send + 'static,
{
    fn run(self: Box<Self>, db: &Db) -> Box<dyn Finished> {
        let Job { job, reply } = *self;
        let result =
            catch_unwind(AssertUnwindSafe(|| job(db))).unwrap_or(Err(StoreError::JobPanicked));
        Box::new(Ran { result, reply })
    }

    fn fail(self: Box<Self>, message: &str) {
        let _caller_gone = self.reply.send(Err(StoreError::Commit(message.to_owned())));
    }
}

impl<R: Send + 'static> Finished for Ran<R> {
    fn succeeded(&self) -> bool {
        self.result.is_ok()
    }

    fn deliver(self: Box<Self>, commit_error: Option<&str>) {
        let result = match commit_error {
            Some(message) if self.result.is_ok() => Err(StoreError::Commit(message.to_owned())),
            _ => self.result,
        };
        let _caller_gone = self.reply.send(result);
    }
}

enum WriteMessage {
    Job(Box<dyn WriteJob>),
    // Sent by close(); answered after the connection is closed.
    Close(oneshot::Sender<()>),
}

enum ReadMessage {
    Job(Box<dyn FnOnce(&Db) + Send>),
    Close(oneshot::Sender<()>),
}

// Async handle to the cache. A writer thread batches writes into transactions; a
// reader thread serves queries from its own connection. Neither blocks the caller.
#[derive(Clone)]
pub struct Store {
    writer: mpsc::Sender<WriteMessage>,
    reader: mpsc::Sender<ReadMessage>,
}

impl Store {
    pub async fn open(path: &Path, key: &DatabaseKey) -> Result<Self> {
        let (writer, writes) = mpsc::channel();
        let writer_path = path.to_owned();
        let writer_key = key.clone();
        spawn("talk-store-writer", move |opened| {
            match Db::open(&writer_path, &writer_key) {
                Ok(db) => {
                    let _caller_gone = opened.send(Ok(()));
                    write_loop(db, &writes);
                }
                Err(error) => {
                    let _caller_gone = opened.send(Err(error));
                }
            }
        })
        .await?;

        let (reader, reads) = mpsc::channel();
        let reader_path = path.to_owned();
        let reader_key = key.clone();
        let opened = spawn("talk-store-reader", move |opened| match Db::open_read_only(
            &reader_path,
            &reader_key,
        ) {
            Ok(db) => {
                let _caller_gone = opened.send(Ok(()));
                read_loop(db, &reads);
            }
            Err(error) => {
                let _caller_gone = opened.send(Err(error));
            }
        })
        .await;
        let store = Self { writer, reader };
        if let Err(error) = opened {
            store.close().await;
            return Err(error);
        }
        Ok(store)
    }

    // Finishes queued work and closes both connections; afterwards every handle of
    // this store returns StoreError::Closed. Required before destroy().
    pub async fn close(&self) {
        let (writer_done, writer_closed) = oneshot::channel();
        let (reader_done, reader_closed) = oneshot::channel();
        if self.writer.send(WriteMessage::Close(writer_done)).is_ok() {
            let _already_closed = writer_closed.await;
        }
        if self.reader.send(ReadMessage::Close(reader_done)).is_ok() {
            let _already_closed = reader_closed.await;
        }
    }

    // Removes the cache files, e.g. on logout. Call close() first: an open connection
    // would delete the WAL of a new cache created at the same path when it closes.
    pub fn destroy(path: &Path) -> Result<()> {
        for suffix in ["", "-wal", "-shm"] {
            let mut file = path.as_os_str().to_owned();
            file.push(suffix);
            match std::fs::remove_file(PathBuf::from(file)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            }
        }
        Ok(())
    }

    // Runs in a savepoint of the current batch: a failing job leaves the others intact.
    // The result is delivered only after the batch is committed.
    pub async fn write<R, F>(&self, job: F) -> Result<R>
    where
        R: Send + 'static,
        F: FnOnce(&Db) -> Result<R> + Send + 'static,
    {
        let (reply, rx) = oneshot::channel();
        self.writer
            .send(WriteMessage::Job(Box::new(Job { job, reply })))
            .map_err(|_| StoreError::Closed)?;
        rx.await.map_err(|_| StoreError::Closed)?
    }

    pub async fn read<R, F>(&self, job: F) -> Result<R>
    where
        R: Send + 'static,
        F: FnOnce(&Db) -> Result<R> + Send + 'static,
    {
        let (reply, rx) = oneshot::channel();
        let job = Box::new(move |db: &Db| {
            let result =
                catch_unwind(AssertUnwindSafe(|| job(db))).unwrap_or(Err(StoreError::JobPanicked));
            let _caller_gone = reply.send(result);
        });
        self.reader
            .send(ReadMessage::Job(job))
            .map_err(|_| StoreError::Closed)?;
        rx.await.map_err(|_| StoreError::Closed)?
    }
}

async fn spawn(
    name: &str,
    body: impl FnOnce(oneshot::Sender<Result<()>>) + Send + 'static,
) -> Result<()> {
    let (opened, opened_rx) = oneshot::channel();
    thread::Builder::new()
        .name(name.to_owned())
        .spawn(move || body(opened))?;
    opened_rx.await.map_err(|_| StoreError::Closed)?
}

fn read_loop(db: Db, messages: &mpsc::Receiver<ReadMessage>) {
    for message in messages {
        match message {
            ReadMessage::Job(job) => job(&db),
            ReadMessage::Close(done) => {
                drop(db);
                let _caller_gone = done.send(());
                return;
            }
        }
    }
}

fn write_loop(db: Db, messages: &mpsc::Receiver<WriteMessage>) {
    let mut close = None;
    while close.is_none() {
        let mut batch = match messages.recv() {
            Ok(WriteMessage::Job(job)) => vec![job],
            Ok(WriteMessage::Close(done)) => {
                close = Some(done);
                break;
            }
            Err(_) => break,
        };
        while batch.len() < MAX_BATCH {
            match messages.try_recv() {
                Ok(WriteMessage::Job(job)) => batch.push(job),
                Ok(WriteMessage::Close(done)) => {
                    close = Some(done);
                    break;
                }
                Err(_) => break,
            }
        }
        run_batch(&db, batch);
    }
    drop(db);
    if let Some(done) = close {
        let _caller_gone = done.send(());
    }
}

fn run_batch(db: &Db, batch: Vec<Box<dyn WriteJob>>) {
    if let Err(error) = db.execute_batch("BEGIN IMMEDIATE") {
        let message = error.to_string();
        for job in batch {
            job.fail(&message);
        }
        return;
    }
    let mut finished = Vec::with_capacity(batch.len());
    let mut batch_error: Option<String> = None;
    for job in batch {
        // Some errors (disk full, I/O) make SQLite roll back the whole transaction.
        // Running further jobs would then commit them one by one in autocommit mode
        // while reporting them as failed.
        if let Some(message) = &batch_error {
            job.fail(message);
            continue;
        }
        if let Err(error) = db.execute_batch("SAVEPOINT job") {
            batch_error = Some(error.to_string());
            job.fail(&error.to_string());
            continue;
        }
        let done = job.run(db);
        let end = if done.succeeded() {
            "RELEASE job"
        } else {
            "ROLLBACK TO job; RELEASE job"
        };
        if let Err(error) = db.execute_batch(end) {
            batch_error = Some(error.to_string());
        } else if db.is_autocommit() {
            batch_error = Some("Transaktion wurde von SQLite abgebrochen".to_owned());
        }
        finished.push(done);
    }
    let commit_error = match batch_error {
        Some(message) => Some(message),
        None => db.execute_batch("COMMIT").err().map(|e| e.to_string()),
    };
    if commit_error.is_some() && !db.is_autocommit() {
        let _rollback_failure_ignored = db.execute_batch("ROLLBACK");
    }
    for done in finished {
        done.deliver(commit_error.as_deref());
    }
}
