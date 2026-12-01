//! A refund or chargeback on a card payment: the `reversal` of a reversal
//! webhook ([`webhook_events`](crate::webhook_events)) and each entry of a
//! checkout session's `transaction.reversals`.
//!
//! Fields: `id`, `kind`, `status`, `amount` (a decimal string),
//! `currency_code`, `occurred_at`, `completed_at` (`null` while pending) and
//! `resolution` (`null` until resolved). `kind`, `status` and `resolution`
//! are open strings: these constants name the values known today, and the
//! API may send others.

/// `kind`: a refund.
pub const KIND_REFUND: &str = "refund";
/// `kind`: a chargeback.
pub const KIND_CHARGEBACK: &str = "chargeback";

/// `status`: not settled yet.
pub const STATUS_PENDING: &str = "pending";
/// `status`: settled.
pub const STATUS_COMPLETED: &str = "completed";
/// `status`: called off (a chargeback the merchant won).
pub const STATUS_CANCELLED: &str = "cancelled";

/// `resolution`: a chargeback the merchant won (its status is `cancelled`).
pub const RESOLUTION_WON: &str = "won";
