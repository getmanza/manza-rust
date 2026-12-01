//! Request shapes no cassette can hold, against a one-shot local server
//! (manza-ruby stubs the same two with WebMock).

use manza::{Client, Response};

struct Captured {
    method: String,
    url: String,
    body: String,
}

fn answer_once(
    status: u16,
    body: &str,
    call: impl FnOnce(&Client) -> Result<Response, manza::Error>,
) -> (Response, Captured) {
    let server = tiny_http::Server::http("127.0.0.1:0").expect("bind");
    let url = format!(
        "http://127.0.0.1:{}",
        server.server_addr().to_ip().unwrap().port()
    );
    let body = body.to_owned();
    let handle = std::thread::spawn(move || {
        let mut request = server.recv().expect("request");
        let mut sent = String::new();
        request
            .as_reader()
            .read_to_string(&mut sent)
            .expect("read body");
        let captured = Captured {
            method: request.method().to_string(),
            url: request.url().to_owned(),
            body: sent,
        };
        let header = tiny_http::Header::from_bytes(&b"Content-Type"[..], &b"application/json"[..])
            .expect("header");
        let _ = request.respond(
            tiny_http::Response::from_string(body)
                .with_status_code(status)
                .with_header(header),
        );
        captured
    });

    let client = Client::builder()
        .api_key("k")
        .base_url(url)
        .build()
        .expect("build client");
    let response = call(&client).expect("a 2xx answer");
    (response, handle.join().expect("server thread"))
}

// A failed delivery cannot be recorded (a delivery fails only after ~28h of
// retries); the request shape and the 202 body follow getmanza/app
// spec/requests/api/webhook_deliveries_spec.rb.
#[test]
fn webhook_deliveries_retry_posts_to_the_delivery_retry_path() {
    let (response, captured) = answer_once(
        202,
        r#"{"delivery_id":"dlv 1","status":"queued"}"#,
        |client| client.webhook_deliveries().retry("dlv 1"),
    );

    assert_eq!(captured.method, "POST");
    assert_eq!(captured.url, "/api/webhook_deliveries/dlv%201/retry");
    assert_eq!(response.status, 202);
    assert_eq!(
        response.body,
        serde_json::json!({ "delivery_id": "dlv 1", "status": "queued" })
    );
}

#[test]
fn webhook_listeners_create_sends_every_event_and_no_authorizer_by_default() {
    let (_, captured) = answer_once(201, "{}", |client| {
        client.webhook_listeners().create(&Default::default())
    });

    assert_eq!(captured.method, "POST");
    assert_eq!(captured.url, "/api/webhook_listeners");
    let sent: serde_json::Value = serde_json::from_str(&captured.body).expect("a JSON body");
    assert_eq!(
        sent,
        serde_json::json!({ "events": [], "authorizer": false })
    );
}

// An empty status is sent too: the API refuses it with a 400 rather than
// answering an unfiltered list.
#[test]
fn webhook_deliveries_list_sends_an_empty_status() {
    let (_, captured) = answer_once(200, r#"{"data":[],"has_more":false}"#, |client| {
        client
            .webhook_deliveries()
            .list(
                "we 1",
                manza::WebhookDeliveryListParams {
                    status: Some(String::new()),
                    ..Default::default()
                },
            )
            .map(|page| page.response)
    });

    assert_eq!(
        captured.url,
        "/api/webhook_endpoints/we%201/deliveries?status=&limit=100"
    );
}
