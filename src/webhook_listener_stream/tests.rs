//! The listen stream against a real local socket: VCR cannot record
//! server-sent events, so only create and close have cassettes. Mirrors
//! manza-ruby's spec/manza/webhook_listener_stream_spec.rb. Each connection
//! runs the next script, which writes the response to the socket; the
//! connection closes when the script returns (a dropped stream).

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use serde_json::json;

use super::*;

const STREAM_HEADER: &str =
    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n";
const TOKEN_PATH: &str = "/api/webhook_listeners/stream/signed-token";
const BODY_JSON: &str = r#"{"event":"payment_link.paid","event_id":"evt_1","data":{"id":"pl_1"}}"#;

type Script = Box<dyn FnOnce(&mut TcpStream) + Send>;

/// One recorded request: its path (with query) and lowercase headers.
#[derive(Debug, Clone)]
struct Request {
    path: String,
    headers: HashMap<String, String>,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).map(String::as_str)
    }
}

struct SseStub {
    base_url: String,
    address: SocketAddr,
    requests: Arc<Mutex<Vec<Request>>>,
    stopped: Arc<AtomicBool>,
}

impl SseStub {
    fn new(scripts: Vec<Script>) -> SseStub {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let address = listener.local_addr().unwrap();
        let base_url = format!("http://{address}");
        let requests = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&requests);
        let stopped = Arc::new(AtomicBool::new(false));
        let stopping = Arc::clone(&stopped);
        std::thread::spawn(move || {
            for script in scripts {
                let Ok((mut socket, _)) = listener.accept() else {
                    return;
                };
                if stopping.load(Ordering::SeqCst) {
                    return;
                }
                if let Some(request) = read_request(&socket) {
                    recorded.lock().unwrap().push(request);
                }
                script(&mut socket);
            }
        });
        SseStub {
            base_url,
            address,
            requests,
            stopped,
        }
    }

    fn requests(&self) -> Vec<Request> {
        self.requests.lock().unwrap().clone()
    }
}

/// Ends the accept thread, and with it the listener, when a test leaves
/// scripts unused: a connect wakes a pending accept, which sees the flag.
impl Drop for SseStub {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect_timeout(&self.address, Duration::from_millis(200));
    }
}

fn read_request(socket: &TcpStream) -> Option<Request> {
    let mut reader = BufReader::new(socket.try_clone().ok()?);
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    let path = line.split_whitespace().nth(1)?.to_owned();
    let mut headers = HashMap::new();
    loop {
        line.clear();
        if reader.read_line(&mut line).ok()? == 0 || line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_owned());
        }
    }
    Some(Request { path, headers })
}

/// Opens an event stream and writes each part, flushing between them, then
/// drops the connection.
fn stream(parts: &[&str]) -> Script {
    let parts: Vec<String> = parts.iter().map(|p| (*p).to_owned()).collect();
    Box::new(move |socket| {
        let _ = socket.write_all(STREAM_HEADER.as_bytes());
        for part in parts {
            let _ = socket.write_all(part.as_bytes());
            let _ = socket.flush();
        }
    })
}

/// Answers with a status and a JSON body.
fn status(code: u16, body: Option<serde_json::Value>, headers: &[(&str, &str)]) -> Script {
    let payload = body.map(|b| b.to_string()).unwrap_or_default();
    let mut lines = vec![
        format!("HTTP/1.1 {code} Status"),
        "Content-Type: application/json".to_owned(),
        format!("Content-Length: {}", payload.len()),
        "Connection: close".to_owned(),
    ];
    lines.extend(headers.iter().map(|(n, v)| format!("{n}: {v}")));
    let response = format!("{}\r\n\r\n{payload}", lines.join("\r\n"));
    Box::new(move |socket| {
        let _ = socket.write_all(response.as_bytes());
    })
}

fn hang_up() -> Script {
    Box::new(|_| {})
}

fn frame(event: &str, data: &str, id: Option<&str>) -> String {
    let mut lines = Vec::new();
    if let Some(id) = id {
        lines.push(format!("id: {id}"));
    }
    lines.push(format!("event: {event}"));
    lines.push(format!("data: {data}"));
    format!("{}\n\n", lines.join("\n"))
}

fn webhook_data() -> serde_json::Value {
    json!({ "id": "dlv_1", "event_type": "payment_link.paid", "event_id": "evt_1", "body": BODY_JSON })
}

fn webhook_frame(stream_id: &str) -> String {
    frame("webhook", &webhook_data().to_string(), Some(stream_id))
}

fn closed_frame() -> String {
    frame(
        "listener_closed",
        &json!({ "id": "whl_1", "reason": "closed" }).to_string(),
        None,
    )
}

fn client_for(server: &SseStub) -> Client {
    Client::builder()
        .api_key("sk_test_stream")
        .base_url(&server.base_url)
        .build()
        .expect("build client")
}

/// A stream whose backoff waits are recorded instead of slept.
fn stream_for(
    server: &SseStub,
    url: &str,
    last_event_id: Option<&str>,
) -> (WebhookListenerStream, Arc<Mutex<Vec<Duration>>>) {
    let mut stream = WebhookListenerStream::new(&client_for(server), url, last_event_id)
        .expect("a valid stream_url");
    let waits = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&waits);
    stream.sleep = Box::new(move |wait| recorded.lock().unwrap().push(wait));
    (stream, waits)
}

fn drain(stream: WebhookListenerStream) -> Result<Vec<ListenerFrame>, Error> {
    stream.collect()
}

fn api_error(error: Error) -> ApiError {
    match error {
        Error::Api(e) => *e,
        other => panic!("expected Error::Api, got {other:?}"),
    }
}

fn closed(reason: &str) -> ListenerFrame {
    ListenerFrame::Closed(ListenerClosed {
        id: Some("whl_1".to_owned()),
        reason: Some(reason.to_owned()),
    })
}

#[test]
fn yields_webhook_frames_with_the_raw_body_skipping_heartbeats_and_other_events() {
    let server = SseStub::new(vec![stream(&[
        ": heartbeat\n\n",
        &frame("pgbus:connected", r#"{"queue":"whl_x"}"#, None),
        &webhook_frame("41"),
        &closed_frame(),
    ])]);
    let (stream, _) = stream_for(&server, TOKEN_PATH, None);

    let frames = drain(stream).expect("frames");

    assert_eq!(
        frames,
        vec![
            ListenerFrame::Event(ListenerEvent {
                id: "dlv_1".to_owned(),
                event_type: "payment_link.paid".to_owned(),
                event_id: "evt_1".to_owned(),
                body: BODY_JSON.to_owned(),
                stream_id: Some("41".to_owned()),
            }),
            closed("closed"),
        ]
    );
}

#[test]
fn sends_the_api_key_and_asks_for_an_event_stream_with_no_last_event_id_on_a_fresh_start() {
    let server = SseStub::new(vec![stream(&[&closed_frame()])]);
    let client = Client::builder()
        .api_key("sk_test_stream")
        .base_url(&server.base_url)
        .api_version("2026-11-13")
        .build()
        .unwrap();

    drain(WebhookListenerStream::new(&client, TOKEN_PATH, None).unwrap()).expect("frames");

    let request = &server.requests()[0];
    assert_eq!(request.path, TOKEN_PATH);
    assert_eq!(
        request.header("authorization"),
        Some("Bearer sk_test_stream")
    );
    assert_eq!(request.header("accept"), Some("text/event-stream"));
    assert_eq!(request.header("manza-version"), Some("2026-11-13"));
    assert_eq!(request.header("accept-encoding"), Some("identity"));
    assert_eq!(request.header("last-event-id"), None);
}

#[test]
fn resumes_after_a_given_last_event_id() {
    let server = SseStub::new(vec![stream(&[&closed_frame()])]);
    let (stream, _) = stream_for(&server, TOKEN_PATH, Some("17"));

    drain(stream).expect("frames");

    assert_eq!(server.requests()[0].header("last-event-id"), Some("17"));
}

#[test]
fn connects_only_once_polled() {
    let server = SseStub::new(vec![stream(&[&webhook_frame("1"), &closed_frame()])]);
    let (mut stream, _) = stream_for(&server, TOKEN_PATH, None);

    assert!(server.requests().is_empty());
    let first = stream.next().expect("a frame").expect("an event");
    assert!(matches!(first, ListenerFrame::Event(ref e) if e.id == "dlv_1"));
}

#[test]
fn yields_each_frame_as_it_arrives_before_the_connection_ends_even_when_split_across_writes() {
    let (gate, opened) = mpsc::channel::<()>();
    let webhook = webhook_frame("1");
    let closing = closed_frame();
    let server = SseStub::new(vec![Box::new(move |socket: &mut TcpStream| {
        let _ = socket.write_all(STREAM_HEADER.as_bytes());
        let _ = socket.write_all(&webhook.as_bytes()[..20]);
        let _ = socket.flush();
        std::thread::sleep(Duration::from_millis(50));
        let _ = socket.write_all(&webhook.as_bytes()[20..]);
        let _ = socket.flush();
        let _ = opened.recv_timeout(Duration::from_secs(5));
        let _ = socket.write_all(closing.as_bytes());
    })]);
    let (stream, _) = stream_for(&server, TOKEN_PATH, None);

    let mut seen = Vec::new();
    for frame in stream {
        let frame = frame.expect("a frame");
        if let ListenerFrame::Event(_) = frame {
            gate.send(()).unwrap();
        }
        seen.push(matches!(frame, ListenerFrame::Event(_)));
    }

    assert_eq!(seen, vec![true, false]);
}

#[test]
fn ends_with_the_listener_closed_frame_and_does_not_reconnect() {
    let server = SseStub::new(vec![stream(&[&closed_frame()]), stream(&[])]);
    let (mut stream, _) = stream_for(&server, TOKEN_PATH, None);

    assert_eq!(stream.next().unwrap().unwrap(), closed("closed"));
    assert!(stream.next().is_none());
    assert_eq!(server.requests().len(), 1);
}

#[test]
fn reconnects_after_a_drop_with_the_last_complete_frames_id_redelivering_a_frame_cut_off_mid_way() {
    let second = frame(
        "webhook",
        &json!({ "id": "dlv_2", "event_type": "payment_link.paid", "event_id": "evt_1", "body": BODY_JSON })
            .to_string(),
        Some("2"),
    );
    let server = SseStub::new(vec![
        stream(&[&webhook_frame("1"), "id: 2\nevent: webhook\ndata: {\"id\":"]),
        stream(&[&second, &closed_frame()]),
    ]);
    let (stream, waits) = stream_for(&server, TOKEN_PATH, None);

    let ids: Vec<String> = drain(stream)
        .expect("frames")
        .into_iter()
        .filter_map(|f| match f {
            ListenerFrame::Event(e) => e.stream_id,
            _ => None,
        })
        .collect();

    assert_eq!(ids, vec!["1", "2"]);
    let last_ids: Vec<Option<String>> = server
        .requests()
        .iter()
        .map(|r| r.header("last-event-id").map(str::to_owned))
        .collect();
    assert_eq!(last_ids, vec![None, Some("1".to_owned())]);
    // The first connection delivered a webhook, so the backoff stays at its start.
    assert_eq!(*waits.lock().unwrap(), vec![Duration::from_millis(500)]);
}

#[test]
fn backs_off_doubling_through_drops_a_429s_retry_after_and_a_5xx_once_the_stream_has_opened() {
    let server = SseStub::new(vec![
        stream(&[": heartbeat\n\n"]),
        stream(&[": heartbeat\n\n"]),
        status(
            429,
            Some(json!({ "error": { "type": "rate_limit_error", "message": "Slow down" } })),
            &[("Retry-After", "3")],
        ),
        status(
            503,
            Some(json!({ "error": { "message": "Unavailable" } })),
            &[],
        ),
        stream(&[&closed_frame()]),
    ]);
    let (stream, waits) = stream_for(&server, TOKEN_PATH, None);

    drain(stream).expect("frames");

    // A connection that drops at once, with no webhook, does not reset it.
    assert_eq!(
        *waits.lock().unwrap(),
        vec![
            Duration::from_millis(500),
            Duration::from_secs(1),
            Duration::from_secs(3),
            Duration::from_secs(4),
        ]
    );
    assert_eq!(server.requests().len(), 5);
}

#[test]
fn a_connection_silent_past_the_read_timeout_is_reopened_with_last_event_id() {
    let webhook = webhook_frame("1");
    let server = SseStub::new(vec![
        Box::new(move |socket: &mut TcpStream| {
            let _ = socket.write_all(STREAM_HEADER.as_bytes());
            let _ = socket.write_all(webhook.as_bytes());
            let _ = socket.flush();
            std::thread::sleep(Duration::from_millis(600));
        }),
        stream(&[&closed_frame()]),
    ]);
    let (mut stream, _) = stream_for(&server, TOKEN_PATH, None);
    stream.read_timeout = Duration::from_millis(100);

    let frames = drain(stream).expect("frames");

    assert_eq!(frames.len(), 2);
    assert_eq!(server.requests()[1].header("last-event-id"), Some("1"));
}

#[test]
fn ends_with_the_mapped_error_when_the_first_connect_is_refused_without_retrying() {
    let server = SseStub::new(vec![status(
        403,
        Some(json!({ "error": { "type": "forbidden_error", "message": "Stream refused" } })),
        &[],
    )]);
    let (mut stream, _) = stream_for(&server, TOKEN_PATH, None);

    let e = api_error(stream.next().unwrap().unwrap_err());
    assert_eq!(e.kind, ErrorKind::Forbidden);
    assert_eq!(e.status, 403);
    assert_eq!(e.message, "Stream refused");
    assert!(stream.next().is_none());
    assert_eq!(server.requests().len(), 1);
}

#[test]
fn ends_with_the_mapped_error_when_a_reconnect_is_refused() {
    let server = SseStub::new(vec![
        stream(&[&webhook_frame("1")]),
        status(
            404,
            Some(json!({ "error": { "type": "not_found_error", "message": "Not found" } })),
            &[],
        ),
    ]);
    let (stream, _) = stream_for(&server, TOKEN_PATH, None);

    let e = api_error(drain(stream).unwrap_err());
    assert_eq!(e.kind, ErrorKind::NotFound);
}

#[test]
fn ends_with_a_connection_error_when_the_first_connect_fails() {
    let closed_port = TcpListener::bind("127.0.0.1:0").unwrap();
    let base_url = format!("http://{}", closed_port.local_addr().unwrap());
    drop(closed_port);
    let client = Client::builder()
        .api_key("sk_test_stream")
        .base_url(base_url)
        .build()
        .unwrap();

    let result = drain(WebhookListenerStream::new(&client, TOKEN_PATH, None).unwrap());

    assert!(matches!(result, Err(Error::Connection(_))), "{result:?}");
}

// A silent re-send would drop Last-Event-ID and the backoff, and repeat frames.
#[test]
fn never_lets_the_http_client_resend_the_request_on_its_own() {
    let server = SseStub::new(vec![hang_up(), hang_up()]);
    let (stream, _) = stream_for(&server, TOKEN_PATH, None);

    let result = drain(stream);

    assert!(matches!(result, Err(Error::Connection(_))), "{result:?}");
    assert_eq!(server.requests().len(), 1);
}

#[test]
fn refuses_a_2xx_that_is_not_an_event_stream_without_retrying() {
    let server = SseStub::new(vec![status(200, Some(json!({ "ok": true })), &[])]);
    let (stream, _) = stream_for(&server, TOKEN_PATH, None);

    let e = api_error(drain(stream).unwrap_err());
    assert_eq!(e.kind, ErrorKind::Api);
    assert!(e.message.contains("not text/event-stream"), "{}", e.message);
    assert_eq!(server.requests().len(), 1);
}

#[test]
fn never_follows_a_redirect() {
    let server = SseStub::new(vec![status(
        302,
        None,
        &[("Location", "https://elsewhere.example/stream")],
    )]);
    let (stream, _) = stream_for(&server, TOKEN_PATH, None);

    let e = api_error(drain(stream).unwrap_err());
    assert_eq!(e.status, 302);
    assert_eq!(server.requests().len(), 1);
}

#[test]
fn ends_with_an_error_on_a_webhook_frame_without_a_body() {
    let mut data = webhook_data();
    data.as_object_mut().unwrap().remove("body");
    let server = SseStub::new(vec![stream(&[&frame(
        "webhook",
        &data.to_string(),
        Some("9"),
    )])]);
    let (stream, _) = stream_for(&server, TOKEN_PATH, None);

    let e = api_error(drain(stream).unwrap_err());
    assert!(
        e.message.contains(r#"malformed webhook frame "9""#),
        "{}",
        e.message
    );
}

#[test]
fn ends_with_an_error_on_a_webhook_frame_with_an_empty_body() {
    let mut data = webhook_data();
    data["body"] = json!("");
    let server = SseStub::new(vec![stream(&[&frame(
        "webhook",
        &data.to_string(),
        Some("9"),
    )])]);
    let (stream, _) = stream_for(&server, TOKEN_PATH, None);

    let e = api_error(drain(stream).unwrap_err());
    assert!(
        e.message.contains(r#"malformed webhook frame "9""#),
        "{}",
        e.message
    );
}

#[test]
fn ends_with_an_error_on_a_listener_closed_frame_whose_data_is_not_json() {
    let server = SseStub::new(vec![stream(&[&frame("listener_closed", "not json", None)])]);
    let (stream, _) = stream_for(&server, TOKEN_PATH, None);

    let e = api_error(drain(stream).unwrap_err());
    assert!(e.message.contains("malformed frame"), "{}", e.message);
}

#[test]
fn accepts_an_absolute_stream_url_on_the_api_host() {
    let server = SseStub::new(vec![stream(&[&closed_frame()])]);
    let url = format!("{}{TOKEN_PATH}", server.base_url);
    let (stream, _) = stream_for(&server, &url, None);

    drain(stream).expect("frames");

    assert_eq!(server.requests()[0].path, TOKEN_PATH);
}

// The security rule: an absolute stream_url on another host gives only its
// path and query, so the key goes only to the API host.
#[test]
fn an_absolute_stream_url_on_another_host_sends_the_key_only_to_the_api_host() {
    let api = SseStub::new(vec![stream(&[&closed_frame()])]);
    let elsewhere = SseStub::new(vec![stream(&[&closed_frame()])]);
    let url = format!("{}{TOKEN_PATH}?resume=1", elsewhere.base_url);
    let (stream, _) = stream_for(&api, &url, None);

    drain(stream).expect("frames");

    let request = &api.requests()[0];
    assert_eq!(request.path, format!("{TOKEN_PATH}?resume=1"));
    assert_eq!(
        request.header("authorization"),
        Some("Bearer sk_test_stream")
    );
    assert!(elsewhere.requests().is_empty());
}

#[test]
fn refuses_a_stream_url_with_only_a_query_or_without_a_path() {
    let server = SseStub::new(vec![]);
    let client = client_for(&server);

    for url in [
        "https://elsewhere.example?token=1",
        "?token=1",
        "https://elsewhere.example",
        "https://elsewhere.example/",
        "",
        "   ",
    ] {
        let result = WebhookListenerStream::new(&client, url, None);
        assert!(
            matches!(result, Err(Error::Configuration(_))),
            "{url:?}: {result:?}"
        );
    }
    assert!(server.requests().is_empty());
}

#[test]
fn the_resource_reads_the_stream_url_of_the_create_response() {
    let server = SseStub::new(vec![stream(&[&frame(
        "listener_closed",
        &json!({ "id": "whl_1", "reason": "revoked" }).to_string(),
        None,
    )])]);
    let client = client_for(&server);
    let created =
        json!({ "id": "whl_1", "stream_url": format!("https://staging.example{TOKEN_PATH}") });

    let frames: Vec<ListenerFrame> = client
        .webhook_listeners()
        .stream(created["stream_url"].as_str().unwrap(), None)
        .expect("a valid stream_url")
        .collect::<Result<_, _>>()
        .expect("frames");

    assert_eq!(frames, vec![closed("revoked")]);
    assert_eq!(server.requests()[0].path, TOKEN_PATH);
}

#[test]
fn yields_the_frames_before_a_malformed_one_in_the_same_chunk_then_the_error() {
    let mut data = webhook_data();
    data["body"] = json!("");
    let both = format!(
        "{}{}",
        webhook_frame("1"),
        frame("webhook", &data.to_string(), Some("2"))
    );
    let server = SseStub::new(vec![stream(&[&both])]);
    let (mut stream, _) = stream_for(&server, TOKEN_PATH, None);

    let first = stream.next().unwrap().expect("the valid frame first");
    assert!(matches!(first, ListenerFrame::Event(ref e) if e.stream_id.as_deref() == Some("1")));
    let e = api_error(stream.next().unwrap().unwrap_err());
    assert!(
        e.message.contains(r#"malformed webhook frame "2""#),
        "{}",
        e.message
    );
    assert!(stream.next().is_none());
}

#[test]
fn a_connection_that_stayed_up_resets_the_backoff_without_a_webhook() {
    let server = SseStub::new(vec![
        stream(&[": heartbeat\n\n"]),
        Box::new(|socket: &mut TcpStream| {
            let _ = socket.write_all(STREAM_HEADER.as_bytes());
            let _ = socket.write_all(b": heartbeat\n\n");
            let _ = socket.flush();
            std::thread::sleep(Duration::from_millis(150));
        }),
        stream(&[&closed_frame()]),
    ]);
    let (mut stream, waits) = stream_for(&server, TOKEN_PATH, None);
    stream.healthy_after = Duration::from_millis(100);

    drain(stream).expect("frames");

    // The first drop doubles the backoff; the second connection stayed up
    // past healthy_after, so its drop waits the initial backoff again.
    assert_eq!(
        *waits.lock().unwrap(),
        vec![Duration::from_millis(500), Duration::from_millis(500)]
    );
}

#[test]
fn an_error_body_that_stalls_does_not_block_past_the_read_timeout() {
    let server = SseStub::new(vec![Box::new(|socket: &mut TcpStream| {
        let _ = socket.write_all(
            b"HTTP/1.1 503 Status\r\nContent-Type: application/json\r\nContent-Length: 100\r\nConnection: close\r\n\r\n{",
        );
        let _ = socket.flush();
        std::thread::sleep(Duration::from_millis(600));
    })]);
    let (mut stream, _) = stream_for(&server, TOKEN_PATH, None);
    stream.read_timeout = Duration::from_millis(100);

    let started = std::time::Instant::now();
    let e = api_error(stream.next().unwrap().unwrap_err());

    assert_eq!(e.kind, ErrorKind::Server);
    assert!(
        started.elapsed() < Duration::from_millis(500),
        "{:?}",
        started.elapsed()
    );
}

// Never a lossy decode: a body with replaced bytes would no longer be the
// JSON text the server sent.
#[test]
fn ends_with_an_error_on_a_frame_that_is_not_utf8() {
    let server = SseStub::new(vec![Box::new(|socket: &mut TcpStream| {
        let _ = socket.write_all(STREAM_HEADER.as_bytes());
        let _ = socket.write_all(b"id: 1\nevent: webhook\ndata: {\"id\":\"dlv_\xff\"}\n\n");
    })]);
    let (stream, _) = stream_for(&server, TOKEN_PATH, None);

    let e = api_error(drain(stream).unwrap_err());
    assert!(e.message.contains("not UTF-8"), "{}", e.message);
}

#[test]
fn ends_with_an_error_on_a_frame_larger_than_the_limit() {
    let endless = format!("data: {}", "x".repeat(200));
    let lines = format!("data: {}\ndata: {}\n", "y".repeat(80), "y".repeat(80));
    let server = SseStub::new(vec![stream(&[&endless]), stream(&[&lines])]);

    for _ in 0..2 {
        let (mut stream, _) = stream_for(&server, TOKEN_PATH, None);
        stream.max_frame_bytes = 128;

        let e = api_error(drain(stream).unwrap_err());
        assert!(e.message.contains("larger than 128 bytes"), "{}", e.message);
    }
}
