use crate::client::{encode_component, Client, Response};
use crate::error::Error;
use crate::page::{list_page, ListParams, Page};

/// The deliveries of webhooks to an endpoint, and their retries. A row
/// carries `id`, `endpoint_id`, `event_type`, `event_id` (`null` when the
/// payload has none), `status`, `attempts`, `max_attempts`, `response_code`,
/// `response_time_ms`, `next_attempt_at` (pending only), `last_attempted_at`,
/// `completed_at` and `created_at`.
pub struct WebhookDeliveries<'a> {
    pub(crate) client: &'a Client,
}

/// Filters for `GET /api/webhook_endpoints/:endpoint_id/deliveries`.
#[derive(Debug, Clone, Default)]
pub struct WebhookDeliveryListParams {
    /// Shared pagination inputs.
    pub list: ListParams,
    /// Filter by delivery status: one of [`WebhookDeliveries::STATUSES`]
    /// (`pending`, `succeeded`, `failed`). Any other is a 400
    /// [`ErrorKind::Validation`](crate::ErrorKind::Validation) error with
    /// `param` `status`.
    pub status: Option<String>,
}

impl WebhookDeliveries<'_> {
    /// The delivery `status` values.
    pub const STATUSES: [&'static str; 3] = ["pending", "succeeded", "failed"];

    /// Calls `GET /api/webhook_endpoints/:endpoint_id/deliveries`.
    ///
    /// A deleted endpoint is an [`ErrorKind::NotFound`](crate::ErrorKind::NotFound)
    /// error. Needs the `webhook_endpoints:read` scope.
    pub fn list(
        &self,
        endpoint_id: &str,
        params: WebhookDeliveryListParams,
    ) -> Result<Page, Error> {
        // Every `Some` is sent, an empty one too: the API answers a value it
        // does not know with a 400 rather than an unfiltered list.
        let query = params
            .status
            .map(|status| vec![("status".to_owned(), status)])
            .unwrap_or_default();
        list_page(
            self.client,
            &format!(
                "api/webhook_endpoints/{}/deliveries",
                encode_component(endpoint_id)
            ),
            query,
            &params.list,
        )
    }

    /// Calls `GET /api/webhook_deliveries/:id`.
    ///
    /// The row plus `payload` (the JSON sent; `null` for a
    /// `payment.authorization_requested` delivery unless the key holds
    /// `transfers:authorize`) and `response_body`.
    pub fn get(&self, id: &str) -> Result<Response, Error> {
        self.client.get(
            &format!("api/webhook_deliveries/{}", encode_component(id)),
            &[],
        )
    }

    /// Calls `POST /api/webhook_deliveries/:id/retry`.
    ///
    /// Queues one more attempt of a failed delivery: 202
    /// `{delivery_id, status: "queued"}`. A delivery that is not failed, whose
    /// endpoint is disabled, or whose transfer-authorization challenge can no
    /// longer be answered is a 422
    /// [`ErrorKind::Validation`](crate::ErrorKind::Validation) error whose
    /// `error_type` is `state_error`, the reason in its message. Needs the
    /// `webhook_endpoints:write` scope.
    pub fn retry(&self, id: &str) -> Result<Response, Error> {
        self.client.post(
            &format!("api/webhook_deliveries/{}/retry", encode_component(id)),
            None,
        )
    }
}
