//! A listen session's server-sent event stream (beta).

use std::collections::VecDeque;
use std::fmt;
use std::io::{ErrorKind as IoErrorKind, Read};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use serde_json::{Map, Value};

use crate::client::{header, Client, VERSION};
use crate::error::{new_api_error, ApiError, Error, ErrorKind};

/// Reconnect backoff: doubles from `BACKOFF_INITIAL` up to `BACKOFF_MAX`, and
/// resets after a connection delivered a webhook or stayed up for
/// `BACKOFF_MAX`.
const BACKOFF_INITIAL: Duration = Duration::from_millis(500);
const BACKOFF_MAX: Duration = Duration::from_secs(10);
/// The server sends a heartbeat comment every 15 seconds: a connection
/// silent for this long is dead, and is reopened with `Last-Event-ID`.
const READ_TIMEOUT: Duration = Duration::from_secs(60);
const CONNECT_TIMEOUT_MAX: Duration = Duration::from_secs(10);
const CHUNK_SIZE: usize = 8 * 1024;
/// A frame (its unfinished line plus the data lines read so far) larger than
/// this ends the stream, so a server that never sends a newline cannot
/// exhaust memory.
const MAX_FRAME_BYTES: usize = 4 * 1024 * 1024;
/// A refused connect's error body larger than this is dropped (the error
/// then carries the status text only).
const ERROR_BODY_LIMIT: u64 = 64 * 1024;

/// One `webhook` frame of a listen session's stream (beta).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListenerEvent {
    /// The delivery id.
    pub id: String,
    /// The event name, an open string (see [`webhook_events`](crate::webhook_events)).
    pub event_type: String,
    /// The event id.
    pub event_id: String,
    /// The exact JSON text to forward. Never re-serialize it: a signature
    /// covers these bytes.
    pub body: String,
    /// The frame's SSE id, which `last_event_id` resumes after.
    pub stream_id: Option<String>,
}

/// The `listener_closed` frame that ends a listen session's stream (beta).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListenerClosed {
    /// The listen session id.
    pub id: Option<String>,
    /// Why it closed, an open string: `closed`, `revoked` or `key_changed`
    /// today.
    pub reason: Option<String>,
}

/// A frame read from a listen session's stream (beta).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ListenerFrame {
    /// A webhook to forward.
    Event(ListenerEvent),
    /// The session ended; the stream yields nothing after it.
    Closed(ListenerClosed),
}

/// The iterator [`WebhookListeners::stream`](crate::WebhookListeners::stream)
/// returns (beta). Each item is a [`ListenerFrame`] or the error that ended
/// the stream; it yields nothing after a [`ListenerFrame::Closed`] or an
/// error. Heartbeat comments and any other event are skipped.
///
/// A dropped connection, or one silent for 60 seconds, is reopened with
/// `Last-Event-ID`, backing off from 0.5s to 10s (at least a 429's
/// `Retry-After`), so no frame the server still keeps is lost or repeated; a
/// frame cut off mid-way is delivered again. These errors end it:
///
/// - [`Error::Api`] with the kind for the status of a refused connect:
///   [`ErrorKind::Forbidden`] for a 403 (how the API refuses a connect, a
///   reconnect to an expired or closed session included: create a new one),
///   [`ErrorKind::NotFound`], [`ErrorKind::Authentication`], and on the first
///   connect also [`ErrorKind::RateLimit`] or [`ErrorKind::Server`]; a 3xx
///   (never followed) is [`ErrorKind::Api`];
/// - [`Error::Connection`] when the first connect fails;
/// - [`Error::Api`] with [`ErrorKind::Api`] for a 2xx that is not
///   `text/event-stream`, a `webhook` frame without a non-empty `id`,
///   `event_type`, `event_id` and `body`, a `listener_closed` frame whose
///   data is not a JSON object, a line that is not UTF-8, or a frame larger
///   than 4 MiB (the last two are this SDK's own guards).
///
/// A 429, a 5xx or a transport error after the stream first opened is
/// retried. Each connection is read on a background thread, which ends at
/// its next read once the iterator dropped the connection (the server's next
/// heartbeat on a live socket). `ureq` has no per-read deadline, so on a
/// half-open socket that read may never return: the thread and its socket
/// then stay until the process exits, one per dead connection.
pub struct WebhookListenerStream {
    client: Client,
    url: String,
    agent: ureq::Agent,
    last_id: Option<String>,
    backoff: Duration,
    /// How long to wait before the next connect, set by a drop or a retried
    /// refusal.
    wait: Option<Duration>,
    opened: bool,
    connection: Option<Connection>,
    pending: VecDeque<ListenerFrame>,
    /// A malformed frame, reported once the frames before it are yielded.
    failure: Option<Error>,
    done: bool,
    read_timeout: Duration,
    /// A connection up this long is healthy and resets the backoff.
    healthy_after: Duration,
    max_frame_bytes: usize,
    sleep: Box<dyn FnMut(Duration) + Send>,
}

impl fmt::Debug for WebhookListenerStream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WebhookListenerStream")
            // The URL is left out: it carries the signed stream token.
            .field("last_id", &self.last_id)
            .field("done", &self.done)
            .finish_non_exhaustive()
    }
}

struct Connection {
    chunks: Receiver<std::io::Result<Vec<u8>>>,
    parser: FrameParser,
    opened_at: Instant,
    delivered: bool,
}

impl WebhookListenerStream {
    pub(crate) fn new(
        client: &Client,
        stream_url: &str,
        last_event_id: Option<&str>,
    ) -> Result<Self, Error> {
        let url = target_url(client.base_url(), stream_url)?;
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            // A redirect could carry the key elsewhere: a 3xx is an error.
            .max_redirects(0)
            .max_redirects_will_error(false)
            .timeout_connect(Some(client.timeout().min(CONNECT_TIMEOUT_MAX)))
            .timeout_recv_response(Some(READ_TIMEOUT))
            .build()
            .into();

        Ok(WebhookListenerStream {
            client: client.clone(),
            url,
            agent,
            last_id: last_event_id.map(str::to_owned),
            backoff: BACKOFF_INITIAL,
            wait: None,
            opened: false,
            connection: None,
            pending: VecDeque::new(),
            failure: None,
            done: false,
            read_timeout: READ_TIMEOUT,
            healthy_after: BACKOFF_MAX,
            max_frame_bytes: MAX_FRAME_BYTES,
            sleep: Box::new(std::thread::sleep),
        })
    }

    fn finish(&mut self) {
        self.done = true;
        self.connection = None;
        self.pending.clear();
    }

    fn fail(&mut self, error: Error) -> Option<Result<ListenerFrame, Error>> {
        self.finish();
        Some(Err(error))
    }

    /// Schedules the next connect after `wait`, doubling the backoff.
    fn schedule(&mut self, wait: Duration) {
        self.wait = Some(wait);
        self.backoff = (self.backoff * 2).min(BACKOFF_MAX);
    }

    /// The connection dropped (or went silent): reconnect after the backoff.
    /// Only a healthy connection resets it, so one that opens and drops at
    /// once is retried more slowly each time.
    fn dropped(&mut self) {
        let Some(connection) = self.connection.take() else {
            return;
        };
        let mut wait = self.backoff;
        if connection.delivered || connection.opened_at.elapsed() >= self.healthy_after {
            self.backoff = BACKOFF_INITIAL;
            wait = BACKOFF_INITIAL;
        }
        self.schedule(wait);
    }

    /// Opens a connection, or schedules a retry for a refusal the stream
    /// retries once it has opened.
    fn connect(&mut self) -> Result<(), Error> {
        if let Some(wait) = self.wait.take() {
            (self.sleep)(wait);
        }
        match self.open() {
            Ok(chunks) => {
                self.opened = true;
                self.connection = Some(Connection {
                    chunks,
                    parser: FrameParser::new(self.last_id.clone(), self.max_frame_bytes),
                    opened_at: Instant::now(),
                    delivered: false,
                });
                Ok(())
            }
            Err(error) if self.opened && retried(&error) => {
                let mut wait = self.backoff;
                if let Error::Api(e) = &error {
                    if let Some(seconds) = e.retry_after.filter(|s| *s > 0) {
                        wait = wait.max(Duration::from_secs(seconds));
                    }
                }
                self.schedule(wait);
                Ok(())
            }
            Err(error) => Err(error),
        }
    }

    fn open(&self) -> Result<Receiver<std::io::Result<Vec<u8>>>, Error> {
        let mut request = self
            .agent
            .get(&self.url)
            .header("Authorization", format!("Bearer {}", self.client.api_key()))
            .header("User-Agent", format!("manza-rust/{VERSION}"))
            .header("Accept", "text/event-stream")
            .header("Cache-Control", "no-cache")
            // A compressed stream would be buffered by the decoder.
            .header("Accept-Encoding", "identity");
        if let Some(version) = self.client.api_version() {
            request = request.header("Manza-Version", version);
        }
        if let Some(id) = &self.last_id {
            request = request.header("Last-Event-ID", id);
        }

        let response = request
            .call()
            .map_err(|e| Error::Connection(format!("stream connection failed: {e}")))?;

        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            let request_id = header(&response, "x-request-id");
            let retry_after = header(&response, "retry-after").and_then(|v| v.parse().ok());
            let bytes = read_error_body(response.into_body(), self.read_timeout);
            let parsed = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
            return Err(new_api_error(status, request_id, retry_after, parsed));
        }

        let content_type = header(&response, "content-type");
        let media_type = content_type
            .as_deref()
            .unwrap_or("")
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if media_type != "text/event-stream" {
            // Not a connection error: a misrouted answer is not retried.
            return Err(stream_error(
                status,
                format!(
                    "stream answered {status} with Content-Type {content_type:?}, not text/event-stream"
                ),
            ));
        }

        let mut reader = response.into_body().into_reader();
        let (sender, chunks) = mpsc::sync_channel(16);
        std::thread::Builder::new()
            .name("manza-listen".to_owned())
            .spawn(move || {
                let mut buffer = vec![0u8; CHUNK_SIZE];
                loop {
                    match reader.read(&mut buffer) {
                        Ok(0) => break,
                        Ok(n) => {
                            if sender.send(Ok(buffer[..n].to_vec())).is_err() {
                                break;
                            }
                        }
                        Err(e) if e.kind() == IoErrorKind::Interrupted => {}
                        Err(e) => {
                            let _ = sender.send(Err(e));
                            break;
                        }
                    }
                }
            })
            .map_err(|e| Error::Connection(format!("stream reader thread: {e}")))?;
        Ok(chunks)
    }
}

impl Iterator for WebhookListenerStream {
    type Item = Result<ListenerFrame, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        loop {
            if let Some(frame) = self.pending.pop_front() {
                match &frame {
                    ListenerFrame::Event(_) => {
                        if let Some(connection) = self.connection.as_mut() {
                            connection.delivered = true;
                        }
                    }
                    ListenerFrame::Closed(_) => self.finish(),
                }
                return Some(Ok(frame));
            }
            if let Some(error) = self.failure.take() {
                return self.fail(error);
            }

            let Some(connection) = self.connection.as_mut() else {
                if let Err(error) = self.connect() {
                    return self.fail(error);
                }
                continue;
            };
            match connection.chunks.recv_timeout(self.read_timeout) {
                Ok(Ok(chunk)) => {
                    let fed = connection.parser.feed(&chunk, &mut self.pending);
                    self.last_id = connection.parser.last_id.clone();
                    if let Err(error) = fed {
                        self.failure = Some(error);
                    }
                }
                // A transport error, the end of the body or silence: the
                // connection dropped.
                Ok(Err(_)) | Err(_) => self.dropped(),
            }
        }
    }
}

/// Reads a refused connect's body on a background thread, so a body that
/// stalls after its headers cannot block the iterator past `timeout` (it is
/// then treated as empty). `ureq` offers no per-read deadline and no way to
/// cancel a read, and a body timeout on the agent would also cut every
/// healthy stream: the abandoned reader ends when the server closes the
/// socket.
fn read_error_body(body: ureq::Body, timeout: Duration) -> Vec<u8> {
    let (sender, received) = mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("manza-listen-error".to_owned())
        .spawn(move || {
            let bytes = body
                .into_with_config()
                .limit(ERROR_BODY_LIMIT)
                .read_to_vec()
                .unwrap_or_default();
            let _ = sender.send(bytes);
        });
    match spawned {
        Ok(_) => received.recv_timeout(timeout).unwrap_or_default(),
        Err(_) => Vec::new(),
    }
}

/// A 429, a 5xx or a transport error is retried once the stream has opened.
fn retried(error: &Error) -> bool {
    match error {
        Error::Connection(_) => true,
        Error::Api(e) => matches!(e.kind, ErrorKind::RateLimit | ErrorKind::Server),
        Error::Configuration(_) => false,
    }
}

fn stream_error(status: u16, message: String) -> Error {
    Error::Api(Box::new(ApiError {
        status,
        kind: ErrorKind::Api,
        error_type: None,
        message,
        param: None,
        payment_id: None,
        limit_kind: None,
        limit_current: None,
        limit_max: None,
        request_id: None,
        retry_after: None,
        body: Value::Null,
    }))
}

/// The stream_url's path and query on the client's base URL. An absolute
/// stream_url's own scheme and host are ignored, so the API key never leaves
/// the API host: staging answers with a legacy host (staging.zazu.ma) while
/// clients talk to ma.manza.dev, the same app.
fn target_url(base_url: &str, stream_url: &str) -> Result<String, Error> {
    let stream_url = stream_url.trim();
    if stream_url.is_empty() {
        return Err(Error::Configuration(
            "webhook listener has no stream_url".to_owned(),
        ));
    }
    let without_fragment = stream_url.split('#').next().unwrap_or("");
    let path_and_query = match without_fragment.split_once("://") {
        Some((scheme, rest)) if is_scheme(scheme) => {
            rest.find(['/', '?']).map(|at| &rest[at..]).unwrap_or("")
        }
        _ => without_fragment,
    };
    let path = path_and_query.split('?').next().unwrap_or("");
    if path.trim_start_matches('/').is_empty() {
        return Err(Error::Configuration(
            "webhook listener stream_url has no path".to_owned(),
        ));
    }

    let url = format!("{base_url}/{}", path_and_query.trim_start_matches('/'));
    url.parse::<ureq::http::Uri>().map_err(|_| {
        // The value is left out: it carries the signed stream token.
        Error::Configuration("webhook listener stream_url is not a URL".to_owned())
    })?;
    Ok(url)
}

fn is_scheme(text: &str) -> bool {
    let mut chars = text.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

/// Parses server-sent events from the chunks of one connection. `last_id`
/// advances only once a frame is complete, so a drop mid-frame re-delivers
/// it.
struct FrameParser {
    last_id: Option<String>,
    max_frame_bytes: usize,
    /// The bytes of the data lines of the frame being read.
    data_bytes: usize,
    buffer: Vec<u8>,
    event: Option<String>,
    data: Vec<String>,
    id: Option<String>,
}

impl FrameParser {
    fn new(last_id: Option<String>, max_frame_bytes: usize) -> Self {
        FrameParser {
            last_id,
            max_frame_bytes,
            data_bytes: 0,
            buffer: Vec::new(),
            event: None,
            data: Vec::new(),
            id: None,
        }
    }

    /// Queues a frame per `webhook` and `listener_closed` event; skips
    /// comments (heartbeats) and any other event.
    fn feed(&mut self, chunk: &[u8], out: &mut VecDeque<ListenerFrame>) -> Result<(), Error> {
        self.buffer.extend_from_slice(chunk);
        while let Some(newline) = self.buffer.iter().position(|b| *b == b'\n') {
            let mut line: Vec<u8> = self.buffer.drain(..=newline).collect();
            line.pop();
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            // Never a lossy decode: the body forwarded must be the bytes sent.
            let line = String::from_utf8(line)
                .map_err(|_| stream_error(200, "malformed frame: not UTF-8".to_owned()))?;
            if line.is_empty() {
                self.dispatch(out)?;
            } else {
                self.field(&line);
            }
        }
        if self.buffer.len() + self.data_bytes > self.max_frame_bytes {
            return Err(stream_error(
                200,
                format!(
                    "malformed frame: larger than {} bytes",
                    self.max_frame_bytes
                ),
            ));
        }
        Ok(())
    }

    fn field(&mut self, line: &str) {
        if line.starts_with(':') {
            return;
        }
        let (name, value) = line.split_once(':').unwrap_or((line, ""));
        let value = value.strip_prefix(' ').unwrap_or(value);
        match name {
            "event" => self.event = Some(value.to_owned()),
            "data" => {
                self.data_bytes += value.len() + 1;
                self.data.push(value.to_owned());
            }
            "id" if !value.contains('\0') => self.id = Some(value.to_owned()),
            _ => {}
        }
    }

    /// A frame without its own id line carries the last one (the SSE
    /// last-event-ID rule).
    fn dispatch(&mut self, out: &mut VecDeque<ListenerFrame>) -> Result<(), Error> {
        let stream_id = self.id.take().or_else(|| self.last_id.clone());
        match self.event.as_deref() {
            Some("webhook") => out.push_back(ListenerFrame::Event(self.webhook_event(&stream_id)?)),
            Some("listener_closed") => {
                let frame = self.parse_data()?;
                out.push_back(ListenerFrame::Closed(ListenerClosed {
                    id: string_field(&frame, "id"),
                    reason: string_field(&frame, "reason"),
                }));
            }
            _ => {}
        }
        self.last_id = stream_id;
        self.event = None;
        self.data.clear();
        self.data_bytes = 0;
        Ok(())
    }

    /// A frame without a body would be forwarded as an empty POST.
    fn webhook_event(&self, stream_id: &Option<String>) -> Result<ListenerEvent, Error> {
        let frame = self.parse_data()?;
        let present = |name: &str| string_field(&frame, name).filter(|v| !v.is_empty());
        match (
            present("id"),
            present("event_type"),
            present("event_id"),
            present("body"),
        ) {
            (Some(id), Some(event_type), Some(event_id), Some(body)) => Ok(ListenerEvent {
                id,
                event_type,
                event_id,
                body,
                stream_id: stream_id.clone(),
            }),
            _ => Err(stream_error(
                200,
                format!(
                    "malformed webhook frame {:?}: missing id, event_type, event_id or body",
                    stream_id.as_deref().unwrap_or("")
                ),
            )),
        }
    }

    fn parse_data(&self) -> Result<Map<String, Value>, Error> {
        match serde_json::from_str::<Value>(&self.data.join("\n")) {
            Ok(Value::Object(frame)) => Ok(frame),
            Ok(_) => Err(stream_error(
                200,
                "malformed frame: data is not a JSON object".to_owned(),
            )),
            Err(e) => Err(stream_error(200, format!("malformed frame: {e}"))),
        }
    }
}

fn string_field(frame: &Map<String, Value>, name: &str) -> Option<String> {
    frame.get(name).and_then(Value::as_str).map(str::to_owned)
}

#[cfg(test)]
mod tests;
