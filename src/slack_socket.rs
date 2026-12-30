//! Listening to the review channels through Slack's Socket Mode: a
//! WebSocket the app opens itself, so nothing has to reach the Mac from
//! outside. One thread catches up on the channels' history, then keeps the
//! connection and stores each request as it is posted, approved or deleted.
//! Every time the connection drops it waits a little, catches up again and
//! reconnects, so a closed laptop or a lost network loses nothing; while
//! connected it also reads the history again every few minutes, in case a
//! live event went missing.
//!
//! The windows poll [`version`] to know when to reload what is stored, and
//! [`status`] to say how the connection is doing.

use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, Once};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

use crate::settings;
use crate::slack;
use crate::slack_reviews;

/// How long to wait before reconnecting: doubles from the first value up to
/// the second while connecting keeps failing.
const RETRY_FIRST: Duration = Duration::from_secs(5);
const RETRY_MAX: Duration = Duration::from_secs(120);
/// How often to look again while the tokens are not configured.
const UNCONFIGURED_WAIT: Duration = Duration::from_secs(30);
/// Silence that makes the thread ping Slack; a second one in a row means the
/// connection is dead.
const QUIET: Duration = Duration::from_secs(30);
/// How often the history is read again while connected, to catch an
/// approval or a request whose live event never arrived.
const RECHECK: Duration = Duration::from_secs(5 * 60);
/// How long reaching Slack's server may take before trying again.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

static VERSION: AtomicU64 = AtomicU64::new(0);
static STATUS: Mutex<Status> = Mutex::new(Status::Starting);
static START: Once = Once::new();

/// How the connection is doing, for the reviews window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Starting,
    /// A token, the user's ID or the review channels are missing.
    Unconfigured,
    CatchingUp,
    /// Listening; the names are review channels the bot wasn't invited to.
    Live {
        outside: Vec<String>,
    },
    /// Why the last attempt failed; it is retried on its own.
    Failed(String),
}

/// Bumped each time the stored requests change.
pub fn version() -> u64 {
    VERSION.load(Ordering::Relaxed)
}

pub fn status() -> Status {
    STATUS
        .lock()
        .map(|status| status.clone())
        .unwrap_or(Status::Starting)
}

/// Starts the listening thread, once per run of the app.
pub fn start() {
    START.call_once(|| {
        thread::Builder::new()
            .name("slack-socket".to_string())
            .spawn(run)
            .err()
            .inspect(|error| {
                set_status(Status::Failed(format!(
                    "No se pudo iniciar la escucha de Slack: {error}"
                )))
            });
    });
}

/// What the thread needs from the settings, read again on every attempt so
/// saving Ajustes takes effect at the next reconnect.
struct Config {
    app_token: String,
    bot_token: String,
    me: String,
    /// The review channels' IDs, and their names by ID.
    channels: Vec<String>,
    names: Vec<(String, String)>,
}

impl Config {
    fn read() -> Option<Self> {
        let names: Vec<(String, String)> = settings::get(settings::REVIEW_CHANNELS)?
            .split(',')
            .filter_map(|entry| entry.split_once(':'))
            .map(|(name, id)| (id.trim().to_string(), name.trim().to_string()))
            .filter(|(id, _)| !id.is_empty())
            .collect();
        (!names.is_empty()).then_some(())?;
        Some(Self {
            app_token: settings::get(settings::SLACK_APP_TOKEN)?,
            bot_token: settings::get(settings::SLACK_BOT_TOKEN)?,
            me: settings::get(settings::SLACK_USER)?,
            channels: names.iter().map(|(id, _)| id.clone()).collect(),
            names,
        })
    }
}

fn run() {
    let mut retry = RETRY_FIRST;
    loop {
        let Some(config) = Config::read() else {
            set_status(Status::Unconfigured);
            thread::sleep(UNCONFIGURED_WAIT);
            continue;
        };
        match listen(&config, &mut retry) {
            Ok(()) => continue,
            Err(error) => set_status(Status::Failed(error)),
        }
        thread::sleep(retry);
        retry = (retry * 2).min(RETRY_MAX);
    }
}

/// Connects, catches up, then listens until Slack closes the connection (`Ok`, to
/// reconnect right away) or it breaks.
fn listen(config: &Config, retry: &mut Duration) -> Result<(), String> {
    // Connected before catching up, so what is posted during the catch-up
    // waits in the socket instead of falling between the two.
    let opened = slack::post(&config.app_token, "apps.connections.open", &json!({}))?;
    let url = opened["url"]
        .as_str()
        .ok_or("Slack no devolvió la URL de Socket Mode")?;
    let mut socket = open_socket(url)?;

    let mut pinged = false;
    let mut caught_up: Option<Instant> = None;
    loop {
        if caught_up.is_some_and(|at| at.elapsed() >= RECHECK) {
            let outside = catch_up(config)?;
            changed();
            set_status(Status::Live { outside });
            caught_up = Some(Instant::now());
        }
        let message = match socket.read() {
            Ok(message) => message,
            Err(tungstenite::Error::Io(error)) if timed_out(&error) => {
                if pinged {
                    return Err("Slack dejó de responder".to_string());
                }
                pinged = true;
                socket
                    .send(Message::Ping(Vec::new().into()))
                    .map_err(socket_error)?;
                continue;
            }
            Err(error) => return Err(socket_error(error)),
        };
        pinged = false;
        let text = match message {
            Message::Text(text) => text,
            Message::Close(_) => return Ok(()),
            _ => continue,
        };
        let envelope: Value = serde_json::from_str(&text)
            .map_err(|_| "Slack mandó algo que no es JSON".to_string())?;
        match envelope["type"].as_str() {
            Some("hello") => {
                set_status(Status::CatchingUp);
                let outside = catch_up(config)?;
                changed();
                *retry = RETRY_FIRST;
                set_status(Status::Live { outside });
                caught_up = Some(Instant::now());
            }
            Some("disconnect") => return Ok(()),
            Some("events_api") => {
                if let Some(id) = envelope["envelope_id"].as_str() {
                    let ack = json!({ "envelope_id": id }).to_string();
                    socket
                        .send(Message::Text(ack.into()))
                        .map_err(socket_error)?;
                }
                let event = &envelope["payload"]["event"];
                if event["type"] == "message"
                    && slack_reviews::apply_event(
                        &config.bot_token,
                        event,
                        &config.channels,
                        &config.me,
                    )?
                {
                    changed();
                }
            }
            _ => {}
        }
    }
}

/// Reads the history the connection missed; returns the names of the
/// review channels the bot can't read.
fn catch_up(config: &Config) -> Result<Vec<String>, String> {
    let outside = slack_reviews::catch_up(&config.bot_token, &config.channels, &config.me, now())?;
    Ok(outside
        .into_iter()
        .map(|id| {
            config
                .names
                .iter()
                .find(|(known, _)| *known == id)
                .map_or(id.clone(), |(_, name)| name.clone())
        })
        .collect())
}

/// Opens the WebSocket at `url` with every step timed, the TLS and
/// WebSocket handshakes included, so a network lost midway fails and is
/// retried instead of waiting for good; later reads give up after `QUIET`.
fn open_socket(url: &str) -> Result<WebSocket<MaybeTlsStream<TcpStream>>, String> {
    let (host, port) = host_port(url).ok_or("Slack devolvió una URL de Socket Mode inesperada")?;
    // Each of Slack's addresses in turn, as one may be unreachable.
    let mut failure = "No se pudo encontrar a Slack".to_string();
    let mut connected = None;
    let addresses = (host.as_str(), port)
        .to_socket_addrs()
        .map_err(|error| format!("No se pudo encontrar a Slack: {error}"))?;
    for address in addresses {
        match TcpStream::connect_timeout(&address, CONNECT_TIMEOUT) {
            Ok(stream) => {
                connected = Some(stream);
                break;
            }
            Err(error) => failure = format!("No se pudo conectar a Slack: {error}"),
        }
    }
    let stream = connected.ok_or(failure)?;
    stream
        .set_read_timeout(Some(QUIET))
        .and_then(|()| stream.set_write_timeout(Some(QUIET)))
        .map_err(|error| format!("No se pudo configurar la conexión a Slack: {error}"))?;
    let (socket, _) = tungstenite::client_tls(url, stream)
        .map_err(|error| format!("No se pudo conectar a Slack: {error}"))?;
    Ok(socket)
}

/// The host and port of a `wss://` URL, 443 when it names none.
fn host_port(url: &str) -> Option<(String, u16)> {
    let authority = url.strip_prefix("wss://")?.split(['/', '?']).next()?;
    match authority.rsplit_once(':') {
        Some((host, port)) => Some((host.to_string(), port.parse().ok()?)),
        None => Some((authority.to_string(), 443)),
    }
    .filter(|(host, _)| !host.is_empty())
}

fn timed_out(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
    )
}

fn socket_error(error: tungstenite::Error) -> String {
    format!("Se cortó la conexión con Slack: {error}")
}

/// Marks the stored requests as changed, so the window counts them again.
pub fn changed() {
    VERSION.fetch_add(1, Ordering::Relaxed);
}

fn set_status(status: Status) {
    if let Ok(mut current) = STATUS.lock() {
        *current = status;
    }
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_socket_mode_url_reads_as_its_host_and_port() {
        assert_eq!(
            host_port("wss://wss-primary.slack.com/link/?ticket=abc&app_id=A1"),
            Some(("wss-primary.slack.com".to_string(), 443))
        );
        assert_eq!(
            host_port("wss://localhost:8443/link"),
            Some(("localhost".to_string(), 8443))
        );
        assert_eq!(host_port("https://slack.com"), None);
        assert_eq!(host_port("wss:///link"), None);
    }
}
