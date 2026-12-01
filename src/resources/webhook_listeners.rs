use serde_json::json;

use crate::client::{encode_component, Client, Response};
use crate::error::Error;
use crate::webhook_listener_stream::WebhookListenerStream;

/// Listen sessions (beta): a copy of the entity's webhook events (and, with
/// `authorizer: true`, its transfer-authorization challenges) streamed to a
/// local tool over server-sent events, with no public endpoint. The server
/// sends bodies unsigned: sign each one when you forward it, with the
/// session's `signing_secret` ([`webhook::sign`](crate::webhook::sign)).
///
/// ```no_run
/// use manza::{ListenerFrame, WebhookListenerParams};
///
/// let client = manza::Client::builder().api_key("sk_live_...").build()?;
/// let listener = client.webhook_listeners().create(&WebhookListenerParams {
///     events: vec!["payment_link.paid".to_owned()],
///     ..Default::default()
/// })?;
/// let stream_url = listener.body["stream_url"].as_str().unwrap_or_default();
///
/// for frame in client.webhook_listeners().stream(stream_url, None)? {
///     match frame? {
///         ListenerFrame::Event(event) => {
///             // POST event.body to the local server, signed with listener.body["signing_secret"]
///         }
///         ListenerFrame::Closed(closed) => eprintln!("listen session {:?}", closed.reason),
///         _ => {}
///     }
/// }
/// client.webhook_listeners().close(listener.body["id"].as_str().unwrap_or_default())?;
/// # Ok::<(), manza::Error>(())
/// ```
///
/// Needs the [`SCOPE`](Self::SCOPE) scope. Beta: the API may change this
/// surface in a minor release.
pub struct WebhookListeners<'a> {
    pub(crate) client: &'a Client,
}

/// The body of `POST /api/webhook_listeners`. The default asks for every
/// event, without the authorizer mirror.
#[derive(Debug, Clone, Default)]
pub struct WebhookListenerParams {
    /// Event names to receive (see [`webhook_events`](crate::webhook_events));
    /// empty means every subscribable event.
    pub events: Vec<String>,
    /// Also mirror each `payment.authorization_requested` challenge. Needs
    /// `transfers:authorize` on the same key.
    pub authorizer: bool,
}

impl WebhookListeners<'_> {
    /// The API key scope every listen call needs.
    pub const SCOPE: &'static str = "webhook_listeners:write";

    /// Calls `POST /api/webhook_listeners`.
    ///
    /// 201 `{id, events, authorizer, expires_at, stream_url, signing_secret}`.
    /// The session lasts 12 hours; `signing_secret` is the key's listen
    /// secret, the same on every session of that key. An unknown event or a
    /// tenth open session is an
    /// [`ErrorKind::Validation`](crate::ErrorKind::Validation) error (`param`
    /// `events`), more than 10 creates a minute
    /// [`ErrorKind::RateLimit`](crate::ErrorKind::RateLimit), and a missing
    /// scope [`ErrorKind::Forbidden`](crate::ErrorKind::Forbidden)
    /// (`insufficient_scope`).
    pub fn create(&self, params: &WebhookListenerParams) -> Result<Response, Error> {
        let body = json!({ "events": params.events, "authorizer": params.authorizer });
        self.client.post("api/webhook_listeners", Some(&body))
    }

    /// Calls `DELETE /api/webhook_listeners/:id`.
    ///
    /// Closes the session (204); an open stream gets a final
    /// `listener_closed` frame. Another key's session is an
    /// [`ErrorKind::NotFound`](crate::ErrorKind::NotFound) error.
    pub fn close(&self, id: &str) -> Result<Response, Error> {
        self.client
            .delete(&format!("api/webhook_listeners/{}", encode_component(id)))
    }

    /// Reads the session's server-sent event stream (`GET {stream_url}`): an
    /// iterator of [`ListenerFrame`](crate::ListenerFrame)s, one
    /// [`ListenerFrame::Event`](crate::ListenerFrame::Event) per webhook (its
    /// `body` the exact JSON text to forward), then a
    /// [`ListenerFrame::Closed`](crate::ListenerFrame::Closed) when the
    /// session is closed, revoked or its key changed, which ends it.
    ///
    /// `stream_url`: the create response's `stream_url`. `last_event_id`:
    /// resume after a [`ListenerEvent::stream_id`](crate::ListenerEvent::stream_id)
    /// seen earlier (the server keeps about 5 minutes of frames).
    ///
    /// The stream is always read on the client's base URL: an absolute
    /// `stream_url` gives only its path and query, so the API key never
    /// leaves the API host (staging answers with a legacy host), and a
    /// redirect is never followed. A blank `stream_url`, or one without a
    /// path, is an [`Error::Configuration`] before any request. See
    /// [`WebhookListenerStream`] for reconnects and the errors that end it.
    pub fn stream(
        &self,
        stream_url: &str,
        last_event_id: Option<&str>,
    ) -> Result<WebhookListenerStream, Error> {
        WebhookListenerStream::new(self.client, stream_url, last_event_id)
    }
}
