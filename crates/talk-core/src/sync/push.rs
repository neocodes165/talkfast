// notify_push connection (protocol: notify_push DEVELOPING.md and src/connection.rs).
// Talk itself sends no events through it; a "notify_notification" (created, processed
// or dismissed) wakes the notification poll and the room list sync. Polling stays as
// safety net, notify_push calls its events best effort.
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;
use url::Url;

use crate::backoff::Backoff;
use crate::context::Ctx;

const AUTHENTICATED: &str = "authenticated";
const NOTIFICATION: &str = "notify_notification";
// The server sends a ping after 30 s without traffic and waits up to one more interval
// for the pong (notify_push src/connection.rs).
const READ_TIMEOUT: Duration = Duration::from_secs(75);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
// A connection that held this long counts as working again.
const STABLE_CONNECTION: Duration = Duration::from_secs(60);

#[derive(Debug, thiserror::Error)]
enum PushError {
    #[error("Verbindung fehlgeschlagen: {0}")]
    Socket(#[from] tokio_tungstenite::tungstenite::Error),
    // "err: …" after the login, or another unexpected first frame.
    #[error("Anmeldung abgelehnt: {0}")]
    Rejected(String),
    #[error("Zeitüberschreitung")]
    Timeout,
    #[error("Unzulässige Push-Adresse: {0}")]
    Endpoint(String),
}

pub(crate) async fn run(ctx: Arc<Ctx>) {
    let mut backoff = Backoff::new(ctx.intervals.backoff_min, ctx.intervals.backoff_max);
    loop {
        // The capabilities are read on every attempt: the endpoint may change, and a
        // server can get notify_push installed while the app runs.
        let endpoint = match ctx.client.capabilities().await {
            Ok(capabilities) => capabilities
                .notify_push
                .filter(|push| push.types.iter().any(|t| t == "notifications"))
                .map(|push| push.endpoints.websocket),
            Err(error) => {
                tracing::debug!(%error, "Capabilities für notify_push nicht abrufbar");
                tokio::time::sleep(backoff.next()).await;
                continue;
            }
        };
        let Some(endpoint) = endpoint else {
            tracing::info!("Server ohne notify_push für Benachrichtigungen, es wird abgefragt");
            tokio::time::sleep(ctx.intervals.push_recheck).await;
            continue;
        };
        let result = connect(&ctx, &endpoint).await;
        ctx.set_push_connected(false);
        // The poll may be in its long sleep; it picks up the short interval at once.
        ctx.notifications_wake.notify_one();
        let wait = match result {
            Ok(uptime) => {
                tracing::info!(seconds = uptime.as_secs(), "notify_push-Verbindung beendet");
                // Only a connection that held for a while resets the backoff; one closed
                // right after the login (connection limit) must not cause a reconnect loop.
                if uptime >= STABLE_CONNECTION {
                    backoff.reset();
                }
                backoff.next()
            }
            // Retrying sends the app password again and again; the server counts failed
            // logins. A revoked app password is noticed by the HTTP requests anyway.
            Err(PushError::Rejected(message)) => {
                tracing::warn!(%message, "notify_push lehnt die Anmeldung ab");
                ctx.intervals.push_recheck
            }
            Err(error) => {
                tracing::warn!(%error, "notify_push nicht verbunden");
                backoff.next()
            }
        };
        tokio::time::sleep(wait).await;
    }
}

// Returns how long the connection was authenticated.
async fn connect(ctx: &Ctx, endpoint: &str) -> Result<Duration, PushError> {
    let url = checked_endpoint(endpoint)?;
    let (mut socket, _response) = timeout(
        CONNECT_TIMEOUT,
        tokio_tungstenite::connect_async(url.as_str()),
    )
    .await
    .map_err(|_| PushError::Timeout)??;
    let credentials = ctx.client.credentials();
    socket
        .send(Message::text(credentials.login_name.clone()))
        .await?;
    socket
        .send(Message::text(credentials.app_password.expose()))
        .await?;
    let mut authenticated_at: Option<Instant> = None;
    // Reading also answers the server's pings. The server pings after 30 s without
    // traffic, so a silent socket beyond READ_TIMEOUT is half-open (suspend, network
    // change) and is replaced.
    loop {
        let frame = match timeout(READ_TIMEOUT, socket.next()).await {
            Ok(Some(frame)) => frame?,
            Ok(None) => break,
            Err(_) => return Err(PushError::Timeout),
        };
        let text = match frame {
            Message::Text(text) => text,
            Message::Close(_) => break,
            _ => continue,
        };
        if authenticated_at.is_none() {
            if text.as_str() != AUTHENTICATED {
                let reason = text.strip_prefix("err: ").unwrap_or(&text);
                return Err(PushError::Rejected(reason.to_owned()));
            }
            authenticated_at = Some(Instant::now());
            ctx.set_push_connected(true);
            tracing::info!("notify_push verbunden");
            // Events while disconnected are lost: catch up once.
            wake(ctx);
            continue;
        }
        if text.as_str() == NOTIFICATION {
            wake(ctx);
        } else if !text.starts_with("notify_") {
            // e.g. "Connection limit exceeded for user" right before the server closes.
            tracing::warn!(message = %text.as_str(), "Meldung von notify_push");
        }
    }
    Ok(authenticated_at.map_or(Duration::ZERO, |at| at.elapsed()))
}

fn wake(ctx: &Ctx) {
    ctx.notifications_wake.notify_one();
    ctx.refresh_rooms.notify_one();
}

// The app password travels in the first frames: only TLS, plain ws:// for local
// development servers as with HTTP.
fn checked_endpoint(endpoint: &str) -> Result<Url, PushError> {
    let url = Url::parse(endpoint).map_err(|e| PushError::Endpoint(e.to_string()))?;
    let loopback = match url.host() {
        Some(url::Host::Domain(domain)) => domain == "localhost",
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    };
    match url.scheme() {
        "wss" => Ok(url),
        "ws" if loopback => Ok(url),
        _ => Err(PushError::Endpoint(endpoint.to_owned())),
    }
}

#[cfg(test)]
mod tests {
    use super::checked_endpoint;

    // wss:// builds the rustls configuration at connect time; a wrong crypto provider
    // setup would panic there instead of returning an error.
    #[tokio::test]
    async fn tls_setup_fails_cleanly_against_a_non_tls_peer() {
        use tokio::io::AsyncWriteExt;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let _peer_gone = stream.write_all(b"kein TLS\r\n\r\n").await;
        });
        let result = tokio_tungstenite::connect_async(format!("wss://{address}/ws")).await;
        assert!(result.is_err());
    }

    #[test]
    fn only_tls_or_local_endpoints_are_used() {
        assert!(checked_endpoint("wss://cloud.example.com/push/ws").is_ok());
        assert!(checked_endpoint("ws://localhost:7867/ws").is_ok());
        assert!(checked_endpoint("ws://127.0.0.1:7867/ws").is_ok());
        assert!(checked_endpoint("ws://cloud.example.com/push/ws").is_err());
        assert!(checked_endpoint("https://cloud.example.com/push/ws").is_err());
        assert!(checked_endpoint("kein url").is_err());
    }
}
