//! Rust SDK for the Manza API.
//!
//! Response bodies are returned as-is from the API — `snake_case` keys, no
//! struct mapping. The same shape ships across every Manza SDK (Ruby,
//! TypeScript, Python, Go, Rust, ...) so the cassette contract is
//! one-to-one.
//!
//! ```no_run
//! let client = manza::Client::builder().api_key("sk_live_...").build()?;
//!
//! let entity = client.entity().get()?;
//! println!("{}", entity.body["name"]);
//!
//! let page = client.accounts().list(Default::default())?;
//! for account in &page.data {
//!     println!("{} {}", account["id"], account["name"]);
//! }
//! # Ok::<(), manza::Error>(())
//! ```

#![warn(missing_docs)]

mod client;
mod env;
mod error;
mod page;
mod resources;
pub mod reversal;
pub mod transfer_authorization;
pub mod webhook;
pub mod webhook_events;
mod webhook_listener_stream;

pub use client::{Client, ClientBuilder, Response, VERSION};
pub use error::{ApiError, Error, ErrorKind};
pub use page::{ListParams, Page, MAX_PER_PAGE};
pub use resources::{
    AccountListParams, Accounts, Attributes, Beneficiaries, CheckoutSessions, CustomerListParams,
    Customers, Entity, InvoiceListParams, Invoices, PayeeTrustRequests, PaymentLinkListParams,
    PaymentLinks, Payments, TransactionListParams, TransferAuthorizer, WebhookDeliveries,
    WebhookDeliveryListParams, WebhookEndpoints, WebhookListenerParams, WebhookListeners,
};
pub use webhook_listener_stream::{
    ListenerClosed, ListenerEvent, ListenerFrame, WebhookListenerStream,
};

/// The former name of [`Payments`], kept for all of 1.x. It is the same
/// type, so it calls `/api/payments` too.
#[deprecated(since = "1.1.0", note = "use `Payments` (`Client::payments`)")]
pub type TransferDrafts<'a> = Payments<'a>;
