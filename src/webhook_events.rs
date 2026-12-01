//! Webhook event type names, for `webhook_endpoints().create`'s `events`,
//! [`WebhookListenerParams::events`](crate::WebhookListenerParams::events)
//! and matching a delivery's `event_type` (the `event` of its payload).
//!
//! The API adds events over time: treat `event_type` as an open string and
//! ignore names you do not handle.

/// A payment link's card payment was refunded. `data` carries
/// `payment_link`, `card_topup_id` and `reversal` (see
/// [`reversal`](crate::reversal)). Sent only to an endpoint subscribed to the
/// event by name.
pub const PAYMENT_LINK_REFUNDED: &str = "payment_link.refunded";
/// A payment link's card payment was charged back; `data` as for
/// [`PAYMENT_LINK_REFUNDED`]. Sent only to an endpoint subscribed to it by
/// name.
pub const PAYMENT_LINK_CHARGED_BACK: &str = "payment_link.charged_back";
/// A dispute was opened on a payment link's card payment (South Africa
/// only); `data` as for [`PAYMENT_LINK_REFUNDED`]. Sent only to an endpoint
/// subscribed to it by name.
pub const PAYMENT_LINK_DISPUTE_OPENED: &str = "payment_link.dispute_opened";

/// A checkout session's card payment was refunded. `data` carries
/// `checkout_session`, `card_topup_id` and `reversal`. Sent only to an
/// endpoint subscribed to the event by name.
pub const CHECKOUT_SESSION_REFUNDED: &str = "checkout_session.refunded";
/// A checkout session's card payment was charged back; `data` as for
/// [`CHECKOUT_SESSION_REFUNDED`]. Sent only to an endpoint subscribed to it
/// by name.
pub const CHECKOUT_SESSION_CHARGED_BACK: &str = "checkout_session.charged_back";
/// A dispute was opened on a checkout session's card payment (South Africa
/// only); `data` as for [`CHECKOUT_SESSION_REFUNDED`]. Sent only to an
/// endpoint subscribed to it by name.
pub const CHECKOUT_SESSION_DISPUTE_OPENED: &str = "checkout_session.dispute_opened";
