//! Mirror of manza-ruby's spec/manza/resources/*_spec.rb — same cassettes,
//! same assertions, per the cross-language SDK contract.

mod common;

use common::{fixture_id, ReplayServer};
use manza::transfer_authorization::{payee_for, sign, signature_input, SignatureFields};
use manza::{
    Client, Error, ErrorKind, ListParams, WebhookDeliveryListParams, WebhookListenerParams,
};
use serde_json::json;

fn replay_client(server: &ReplayServer) -> Client {
    Client::builder()
        .api_key("test-api-key-for-replay")
        .base_url(&server.url)
        .build()
        .expect("build client")
}

#[test]
fn entity_get() {
    let server = ReplayServer::start(&["entity/get"]);
    let client = replay_client(&server);

    let resp = client.entity().get().expect("entity get");
    assert!(
        resp.body["id"].is_string(),
        "expected string id, got {:?}",
        resp.body["id"]
    );
}

#[test]
fn accounts() {
    let server = ReplayServer::start(&[
        "accounts/list",
        "accounts/get",
        "accounts/list_transactions",
        "accounts/get_transaction",
    ]);
    let client = replay_client(&server);

    let page = client
        .accounts()
        .list(Default::default())
        .expect("accounts list");
    assert!(!page.data.is_empty(), "expected data rows");

    let account_id = fixture_id("MANZA_FIXTURE_ACCOUNT_ID");
    client.accounts().get(account_id).expect("accounts get");

    client
        .accounts()
        .list_transactions(account_id, Default::default())
        .expect("list transactions");

    let tx_id = fixture_id("MANZA_FIXTURE_TRANSACTION_ID");
    client
        .accounts()
        .get_transaction(account_id, tx_id)
        .expect("get transaction");
}

#[test]
fn customers() {
    let server = ReplayServer::start(&["customers/list", "customers/get"]);
    let client = replay_client(&server);

    client
        .customers()
        .list(Default::default())
        .expect("customers list");

    let customer_id = fixture_id("MANZA_FIXTURE_CUSTOMER_ID");
    let resp = client.customers().get(customer_id).expect("customers get");
    assert!(
        resp.body["id"].is_string(),
        "expected string id, got {:?}",
        resp.body["id"]
    );
}

#[test]
fn invoices() {
    let server = ReplayServer::start(&["invoices/list", "invoices/get"]);
    let client = replay_client(&server);

    let page = client
        .invoices()
        .list(Default::default())
        .expect("invoices list");
    assert!(!page.data.is_empty(), "expected data rows");

    let invoice_id = fixture_id("MANZA_FIXTURE_INVOICE_ID");
    client.invoices().get(invoice_id).expect("invoices get");
}

// Fixed dates keep the recorded body stable (manza-ruby re-records them when
// staging refuses a date). Each create loads only its own cassette: all three
// are POST /api/invoices.
#[test]
fn invoices_create() {
    let server = ReplayServer::start(&["invoices/create"]);
    let client = replay_client(&server);

    let resp = client
        .invoices()
        .create(&json!({
            "customer_id": fixture_id("MANZA_FIXTURE_CUSTOMER_ID"),
            "account_id": fixture_id("MANZA_FIXTURE_ACCOUNT_ID"),
            "currency_code": "MAD",
            "issue_date": "2026-12-01",
            "due_date": "2026-12-31",
            "generate_payment_link": true,
            "items": [
                { "description": "SDK fixture line", "quantity": 1, "unit_price": "100.00" }
            ],
        }))
        .expect("invoices create");
    assert_eq!(resp.status, 201);
    assert_eq!(resp.body["generate_payment_link"], json!(true));
    assert_eq!(
        resp.body["account"]["id"].as_str(),
        Some(fixture_id("MANZA_FIXTURE_ACCOUNT_ID"))
    );
}

// An invoice is paid into one of the entity's accounts: a create without one
// is refused as not approvable (`state_error`, no `param`). An account_id that
// is not the entity's is refused with `param` "account_id".
#[test]
fn invoices_create_without_account() {
    let server = ReplayServer::start(&["invoices/create_without_account"]);
    let client = replay_client(&server);

    let err = client
        .invoices()
        .create(&json!({
            "customer_id": fixture_id("MANZA_FIXTURE_CUSTOMER_ID"),
            "currency_code": "MAD",
            "issue_date": "2026-05-03",
            "due_date": "2026-06-03",
            "items": [
                { "description": "SDK fixture line", "quantity": 1, "unit_price": "100.00" }
            ],
        }))
        .expect_err("expected a validation error");
    let Error::Api(e) = err else {
        panic!("expected Error::Api, got {err:?}")
    };
    assert_eq!(e.kind, ErrorKind::Validation);
    assert_eq!(e.status, 422);
    assert_eq!(e.error_type.as_deref(), Some("state_error"));
    // The account refusal, not a date one (also state_error).
    assert_eq!(e.param, None);
    let message = e.message.to_lowercase();
    assert!(
        message.contains("compte bancaire") || message.contains("bank account"),
        "unexpected message {:?}",
        e.message
    );
}

// Only a boolean (or "true"/"false"/"1"/"0") is taken: any other text is
// refused before anything is created.
#[test]
fn invoices_create_with_a_non_boolean_generate_payment_link() {
    let server = ReplayServer::start(&["invoices/create_invalid_generate_payment_link"]);
    let client = replay_client(&server);

    let err = client
        .invoices()
        .create(&json!({
            "customer_id": fixture_id("MANZA_FIXTURE_CUSTOMER_ID"),
            "account_id": fixture_id("MANZA_FIXTURE_ACCOUNT_ID"),
            "currency_code": "MAD",
            "issue_date": "2026-05-03",
            "due_date": "2026-06-03",
            "generate_payment_link": "yes please",
            "items": [
                { "description": "SDK fixture line", "quantity": 1, "unit_price": "100.00" }
            ],
        }))
        .expect_err("expected a validation error");
    let Error::Api(e) = err else {
        panic!("expected Error::Api, got {err:?}")
    };
    assert_eq!(e.kind, ErrorKind::Validation);
    assert_eq!(e.status, 400);
    assert!(
        e.message.contains("generate_payment_link"),
        "unexpected message {:?}",
        e.message
    );
}

#[test]
fn invoices_update() {
    let server = ReplayServer::start(&["invoices/update"]);
    let client = replay_client(&server);

    let resp = client
        .invoices()
        .update(
            fixture_id("MANZA_FIXTURE_INVOICE_ID"),
            &json!({
                "account_id": fixture_id("MANZA_FIXTURE_ACCOUNT_ID"),
                "notes": "updated by SDK fixture spec",
                "generate_payment_link": true,
            }),
        )
        .expect("invoices update");
    assert_eq!(resp.status, 200);
    assert_eq!(resp.body["generate_payment_link"], json!(true));
    assert_eq!(
        resp.body["account"]["id"].as_str(),
        Some(fixture_id("MANZA_FIXTURE_ACCOUNT_ID"))
    );
}

// A reference holds at most 64 characters; a longer one is refused and
// nothing is created.
#[test]
fn invoices_create_with_a_reference_over_64_characters() {
    let server = ReplayServer::start(&["invoices/create_long_reference"]);
    let client = replay_client(&server);

    let err = client
        .invoices()
        .create(&json!({
            "customer_id": fixture_id("MANZA_FIXTURE_CUSTOMER_ID"),
            "account_id": fixture_id("MANZA_FIXTURE_ACCOUNT_ID"),
            "currency_code": "MAD",
            "issue_date": "2026-12-01",
            "due_date": "2026-12-31",
            "reference": "R".repeat(65),
            "items": [
                { "description": "SDK fixture line", "quantity": 1, "unit_price": "100.00" }
            ],
        }))
        .expect_err("expected a validation error");
    let Error::Api(e) = err else {
        panic!("expected Error::Api, got {err:?}")
    };
    assert_eq!(e.kind, ErrorKind::Validation);
    assert_eq!(e.status, 422);
    assert_eq!(e.param.as_deref(), Some("reference"));
}

#[test]
fn payment_links() {
    let server = ReplayServer::start(&[
        "payment_links/list",
        "payment_links/get",
        "payment_links/create",
        "payment_links/cancel",
    ]);
    let client = replay_client(&server);

    client
        .payment_links()
        .list(Default::default())
        .expect("payment links list");

    let resp = client
        .payment_links()
        .create(&json!({
            "account_id": fixture_id("MANZA_FIXTURE_ACCOUNT_ID"),
            "amount": "100.00",
            "title": "SDK fixture",
            "description": "Created by zazu-ruby fixture spec",
            "link_type": "single",
        }))
        .expect("payment links create");
    assert_eq!(resp.status, 201, "expected 201, got {}", resp.status);

    client
        .payment_links()
        .cancel(fixture_id("MANZA_FIXTURE_CANCELLABLE_PAYMENT_LINK_ID"))
        .expect("payment links cancel");
}

// Read-only, so it can share the get cassette.
#[test]
fn payment_links_get_reversal_fields() {
    let server = ReplayServer::start(&["payment_links/get"]);
    let client = replay_client(&server);

    let resp = client
        .payment_links()
        .get(fixture_id("MANZA_FIXTURE_PAYMENT_LINK_ID"))
        .expect("payment links get");
    assert!(
        resp.body["reversed_amount"].is_string(),
        "expected a string reversed_amount, got {:?}",
        resp.body["reversed_amount"]
    );
}

#[test]
fn checkout_sessions() {
    let server = ReplayServer::start(&["checkout_sessions/get"]);
    let client = replay_client(&server);

    let resp = client
        .checkout_sessions()
        .get(fixture_id("MANZA_FIXTURE_CHECKOUT_SESSION_ID"))
        .expect("checkout sessions get");
    assert!(
        resp.body["id"].is_string(),
        "expected string id, got {:?}",
        resp.body["id"]
    );
}

// Read-only, so it can share the get cassette. The fixture session is never
// paid: its `transaction`, and so `transaction.reversals`, is null.
#[test]
fn checkout_sessions_get_reversal_fields() {
    let server = ReplayServer::start(&["checkout_sessions/get"]);
    let client = replay_client(&server);

    let resp = client
        .checkout_sessions()
        .get(fixture_id("MANZA_FIXTURE_CHECKOUT_SESSION_ID"))
        .expect("checkout sessions get");
    assert!(
        resp.body["reversed_amount"].is_string(),
        "expected a string reversed_amount, got {:?}",
        resp.body["reversed_amount"]
    );
}

#[test]
fn webhook_endpoints() {
    let server = ReplayServer::start(&["webhook_endpoints/list", "webhook_endpoints/get"]);
    let client = replay_client(&server);

    client
        .webhook_endpoints()
        .list(Default::default())
        .expect("webhook endpoints list");
    client
        .webhook_endpoints()
        .get(fixture_id("MANZA_FIXTURE_WEBHOOK_ID"))
        .expect("webhook endpoints get");
}

// The seeded endpoint has no failed delivery yet (one fails only after ~28h
// of retries), so this records the answer's shape with count 0.
#[test]
fn webhook_endpoints_retry_failed() {
    let server = ReplayServer::start(&["webhook_endpoints/retry_failed"]);
    let client = replay_client(&server);

    let resp = client
        .webhook_endpoints()
        .retry_failed(fixture_id("MANZA_FIXTURE_WEBHOOK_ID"))
        .expect("webhook endpoints retry_failed");
    assert_eq!(resp.status, 202);
    assert_eq!(resp.body, json!({ "status": "queued", "count": 0 }));
}

#[test]
fn webhook_endpoints_retry_failed_on_a_disabled_endpoint() {
    let server = ReplayServer::start(&["webhook_endpoints/retry_failed_disabled"]);
    let client = replay_client(&server);

    let err = client
        .webhook_endpoints()
        .retry_failed(fixture_id("MANZA_FIXTURE_DISABLED_WEBHOOK_ID"))
        .expect_err("expected a state error");
    let Error::Api(e) = err else {
        panic!("expected Error::Api, got {err:?}")
    };
    assert_eq!(e.kind, ErrorKind::Validation);
    assert_eq!(e.status, 422);
    assert_eq!(e.error_type.as_deref(), Some("state_error"));
}

// The seed sends a test ping to MANZA_FIXTURE_WEBHOOK_ID and keeps its
// delivery id. A delivery fails only after its last retry, about 28h later,
// so at record time it is pending or succeeded: the retry cassette records
// the refusal, not the 202 (tests/stubbed.rs covers that answer).
#[test]
fn webhook_deliveries_list() {
    let server = ReplayServer::start(&["webhook_deliveries/list"]);
    let client = replay_client(&server);

    let page = client
        .webhook_deliveries()
        .list(
            fixture_id("MANZA_FIXTURE_WEBHOOK_ID"),
            WebhookDeliveryListParams {
                list: ListParams {
                    limit: Some(10),
                    cursor: None,
                },
                ..Default::default()
            },
        )
        .expect("webhook deliveries list");
    let delivery = page
        .data
        .iter()
        .find(|d| d["id"] == fixture_id("MANZA_FIXTURE_WEBHOOK_DELIVERY_ID"))
        .expect("the seeded delivery");
    assert_eq!(
        delivery["endpoint_id"].as_str(),
        Some(fixture_id("MANZA_FIXTURE_WEBHOOK_ID"))
    );
    assert!(delivery["event_type"].is_string());
    assert!(delivery["status"].is_string());
    assert!(delivery["attempts"].is_u64());
    assert!(delivery["max_attempts"].is_u64());
    assert!(!delivery.contains_key("payload"));
}

#[test]
fn webhook_deliveries_list_with_an_unknown_status() {
    let server = ReplayServer::start(&["webhook_deliveries/list_invalid_status"]);
    let client = replay_client(&server);

    let err = client
        .webhook_deliveries()
        .list(
            fixture_id("MANZA_FIXTURE_WEBHOOK_ID"),
            WebhookDeliveryListParams {
                status: Some("bounced".to_owned()),
                ..Default::default()
            },
        )
        .expect_err("expected a validation error");
    let Error::Api(e) = err else {
        panic!("expected Error::Api, got {err:?}")
    };
    assert_eq!(e.kind, ErrorKind::Validation);
    assert_eq!(e.status, 400);
    assert_eq!(e.param.as_deref(), Some("status"));
}

#[test]
fn webhook_deliveries_get() {
    let server = ReplayServer::start(&["webhook_deliveries/get"]);
    let client = replay_client(&server);

    let resp = client
        .webhook_deliveries()
        .get(fixture_id("MANZA_FIXTURE_WEBHOOK_DELIVERY_ID"))
        .expect("webhook deliveries get");
    assert_eq!(
        resp.body["id"].as_str(),
        Some(fixture_id("MANZA_FIXTURE_WEBHOOK_DELIVERY_ID"))
    );
    assert!(resp.body["payload"].is_object());
    assert!(resp.body.as_object().unwrap().contains_key("response_body"));
}

#[test]
fn webhook_deliveries_retry_on_a_delivery_that_has_not_failed() {
    let server = ReplayServer::start(&["webhook_deliveries/retry_not_failed"]);
    let client = replay_client(&server);

    let err = client
        .webhook_deliveries()
        .retry(fixture_id("MANZA_FIXTURE_WEBHOOK_DELIVERY_ID"))
        .expect_err("expected a state error");
    let Error::Api(e) = err else {
        panic!("expected Error::Api, got {err:?}")
    };
    assert_eq!(e.kind, ErrorKind::Validation);
    assert_eq!(e.status, 422);
    assert_eq!(e.error_type.as_deref(), Some("state_error"));
    assert_eq!(e.message, "Only failed deliveries can be retried");
}

// Listen sessions (beta). There is no list endpoint, so teardown cannot find a
// session: every test that opens one closes it in the same cassette (an
// entity holds at most 10 open sessions, each for 12 hours). The stream
// itself is tested against a local socket (src/webhook_listener_stream/tests.rs).
#[test]
fn webhook_listeners_create() {
    let server = ReplayServer::start(&["webhook_listeners/create"]);
    let client = replay_client(&server);

    let resp = client
        .webhook_listeners()
        .create(&WebhookListenerParams {
            events: vec!["payment_link.paid".to_owned()],
            authorizer: false,
        })
        .expect("webhook listeners create");
    assert_eq!(resp.status, 201);
    assert!(resp.body["id"].is_string());
    assert_eq!(resp.body["events"], json!(["payment_link.paid"]));
    assert_eq!(resp.body["authorizer"], json!(false));
    assert!(resp.body["expires_at"].is_string());
    assert!(resp.body["signing_secret"].is_string());
    let stream_url = resp.body["stream_url"].as_str().expect("stream_url");
    let (_, token) = stream_url
        .split_once("/api/webhook_listeners/stream/")
        .expect("a stream URL on the listen mount");
    assert!(!token.is_empty());

    client
        .webhook_listeners()
        .close(resp.body["id"].as_str().unwrap())
        .expect("webhook listeners close");
}

#[test]
fn webhook_listeners_close() {
    let server = ReplayServer::start(&["webhook_listeners/close"]);
    let client = replay_client(&server);

    let created = client
        .webhook_listeners()
        .create(&Default::default())
        .expect("webhook listeners create");
    let closed = client
        .webhook_listeners()
        .close(created.body["id"].as_str().expect("id"))
        .expect("webhook listeners close");
    assert_eq!(closed.status, 204);
}

#[test]
fn payments_create_and_get() {
    let server = ReplayServer::start(&["payments/create", "payments/get"]);
    let client = replay_client(&server);

    let resp = client
        .payments()
        .create(&json!({
            "account_id": fixture_id("MANZA_FIXTURE_ACCOUNT_ID"),
            "beneficiary_id": fixture_id("MANZA_FIXTURE_BENEFICIARY_ID"),
            "amount": "10.00",
            "payment_reference": "SDK fixture",
            "internal_notes": "[zazu-ruby-fixture] create spec - do not approve",
            "client_reference": fixture_id("MANZA_FIXTURE_CLIENT_REFERENCE"),
            "transfer_method": "standard",
        }))
        .expect("payments create");
    assert_eq!(resp.status, 201, "expected 201, got {}", resp.status);
    assert_eq!(resp.body["status"].as_str(), Some("requested"));
    assert_eq!(
        resp.body["client_reference"].as_str(),
        Some(fixture_id("MANZA_FIXTURE_CLIENT_REFERENCE"))
    );
    assert_eq!(resp.body["transfer_method"].as_str(), Some("standard"));
    // Inside the envelope: the challenge went to the authorizer.
    assert_eq!(
        resp.body["authorization"]["status"].as_str(),
        Some("pending")
    );
    assert!(
        resp.body["transfer"].is_null(),
        "expected null transfer before approval, got {:?}",
        resp.body["transfer"]
    );

    let got = client
        .payments()
        .get(fixture_id("MANZA_FIXTURE_TRANSFER_DRAFT_ID"))
        .expect("payments get");
    assert!(got.body["id"].is_string());
    assert!(got.body.get("status").is_some());
    assert!(got.body.get("transfer").is_some());
}

#[test]
fn payments_create_with_a_transfer_method_the_market_does_not_offer() {
    let server = ReplayServer::start(&["payments/create_invalid_transfer_method"]);
    let client = replay_client(&server);

    let err = client
        .payments()
        .create(&json!({
            "account_id": fixture_id("MANZA_FIXTURE_ACCOUNT_ID"),
            "beneficiary_id": fixture_id("MANZA_FIXTURE_BENEFICIARY_ID"),
            "amount": "10.00",
            "transfer_method": "carrier_pigeon",
        }))
        .expect_err("expected a validation error");
    let Error::Api(e) = err else {
        panic!("expected Error::Api, got {err:?}")
    };
    assert_eq!(e.kind, ErrorKind::Validation);
    assert_eq!(e.status, 422);
    assert_eq!(e.param.as_deref(), Some("transfer_method"));
}

#[test]
fn payments_get_refused() {
    let server = ReplayServer::start(&["payments/get_refused"]);
    let client = replay_client(&server);

    let id = fixture_id("MANZA_FIXTURE_REFUSED_DRAFT_ID");
    let resp = client.payments().get(id).expect("payments get");
    assert_eq!(resp.body["id"].as_str(), Some(id));
    assert_eq!(
        resp.body["authorization"]["status"].as_str(),
        Some("refused")
    );
    assert_eq!(
        resp.body["authorization"]["refusal_reason"].as_str(),
        Some("over_transfer_limit")
    );
}

#[test]
#[expect(deprecated)] // the alias must keep warning: this fails if it stops
fn transfer_drafts_is_a_deprecated_alias_of_payments() {
    let server = ReplayServer::start(&["payments/get"]);
    let client = replay_client(&server);

    // Replays a payments/ cassette, so the alias calls /api/payments.
    let resp = client
        .transfer_drafts()
        .get(fixture_id("MANZA_FIXTURE_TRANSFER_DRAFT_ID"))
        .expect("transfer drafts get");
    assert!(resp.body["id"].is_string());
}

#[test]
fn payments_create_duplicate() {
    let server = ReplayServer::start(&["payments/create_duplicate"]);
    let client = replay_client(&server);

    let err = client
        .payments()
        .create(&json!({
            "account_id": fixture_id("MANZA_FIXTURE_ACCOUNT_ID"),
            "beneficiary_id": fixture_id("MANZA_FIXTURE_BENEFICIARY_ID"),
            "amount": "10.00",
            "client_reference": fixture_id("MANZA_FIXTURE_AUTHORIZABLE_CLIENT_REFERENCE"),
        }))
        .expect_err("expected a conflict");
    let Error::Api(e) = err else {
        panic!("expected Error::Api, got {err:?}")
    };
    assert_eq!(e.kind, ErrorKind::Conflict);
    assert_eq!(e.error_type.as_deref(), Some("duplicate_client_reference"));
    assert_eq!(
        e.payment_id.as_deref(),
        Some(fixture_id("MANZA_FIXTURE_AUTHORIZABLE_DRAFT_ID"))
    );
}

#[test]
fn payments_authorize_blank_signature_fails_locally() {
    // Nothing listens on this port: a request would be a Connection error.
    let client = Client::builder()
        .api_key("test")
        .base_url("http://127.0.0.1:1")
        .build()
        .expect("build client");

    for signature in ["", " ", "\t\n"] {
        let err = client
            .payments()
            .authorize("draft", "auth", signature)
            .expect_err("expected an argument error");
        assert!(
            matches!(&err, Error::Configuration(m) if m.contains("signature")),
            "got {err:?}"
        );
    }
}

// Order matters while recording (five consecutive bad signatures suspend the
// authorizer), but replay is order-free: each test loads exactly one
// cassette, and the authorize cassettes match the body minus `signature`.
// The seeded drafts send `transfer_method: "standard"` (MA's base rail, always
// offered), so the v2 input signs that rail.
#[test]
fn payments_authorize_bad_signature() {
    let server = ReplayServer::start_ignoring_signature(&["payments/authorize_bad_signature"]);
    let client = replay_client(&server);

    let err = client
        .payments()
        .authorize(
            fixture_id("MANZA_FIXTURE_BAD_SIGNATURE_DRAFT_ID"),
            fixture_id("MANZA_FIXTURE_BAD_SIGNATURE_AUTHORIZATION_ID"),
            &"0".repeat(64),
        )
        .expect_err("expected invalid_signature");
    let Error::Api(e) = err else {
        panic!("expected Error::Api, got {err:?}")
    };
    assert_eq!(e.kind, ErrorKind::Validation);
    assert_eq!(e.error_type.as_deref(), Some("invalid_signature"));
}

#[test]
fn payments_authorize_same_key() {
    let server = ReplayServer::start_ignoring_signature(&["payments/authorize_same_key"]);
    let client = replay_client(&server);

    let err = client
        .payments()
        .authorize(
            fixture_id("MANZA_FIXTURE_AUTHORIZABLE_DRAFT_ID"),
            fixture_id("MANZA_FIXTURE_AUTHORIZABLE_AUTHORIZATION_ID"),
            &"0".repeat(64),
        )
        .expect_err("expected same_key_forbidden");
    let Error::Api(e) = err else {
        panic!("expected Error::Api, got {err:?}")
    };
    assert_eq!(e.kind, ErrorKind::Forbidden);
    assert_eq!(e.error_type.as_deref(), Some("same_key_forbidden"));
}

#[test]
fn payments_authorize() {
    let server = ReplayServer::start_ignoring_signature(&["payments/authorize"]);
    let client = replay_client(&server);

    let draft_id = fixture_id("MANZA_FIXTURE_AUTHORIZABLE_DRAFT_ID");
    let payee = payee_for(
        Some(fixture_id("MANZA_FIXTURE_TRUSTED_EXTERNAL_ACCOUNT_ID")),
        None,
    )
    .unwrap();
    let input = signature_input(&SignatureFields {
        payment_id: draft_id,
        nonce: fixture_id("MANZA_FIXTURE_AUTHORIZABLE_NONCE"),
        amount: "10.0",
        currency_code: "MAD",
        account_id: fixture_id("MANZA_FIXTURE_ACCOUNT_ID"),
        payee: &payee,
        client_reference: Some(fixture_id("MANZA_FIXTURE_AUTHORIZABLE_CLIENT_REFERENCE")),
        transfer_method: Some("standard"),
    });

    let resp = client
        .payments()
        .authorize(
            draft_id,
            fixture_id("MANZA_FIXTURE_AUTHORIZABLE_AUTHORIZATION_ID"),
            &sign("replay-signing-secret", &input),
        )
        .expect("payments authorize");
    assert_eq!(resp.status, 200);
    assert_eq!(resp.body["id"].as_str(), Some(draft_id));
    assert_eq!(
        resp.body["authorization"]["status"].as_str(),
        Some("authorized")
    );
}

// The fresh bank account was never trusted; with "Approve transfers to new
// payees" on, the authorizer approves it and the signature trusts it.
#[test]
fn payments_authorize_new_payee() {
    let server = ReplayServer::start_ignoring_signature(&["payments/authorize_new_payee"]);
    let client = replay_client(&server);

    let draft_id = fixture_id("MANZA_FIXTURE_NEW_PAYEE_DRAFT_ID");
    let payee = payee_for(Some(fixture_id("MANZA_FIXTURE_EXTERNAL_ACCOUNT_ID")), None).unwrap();
    let input = signature_input(&SignatureFields {
        payment_id: draft_id,
        nonce: fixture_id("MANZA_FIXTURE_NEW_PAYEE_NONCE"),
        amount: "10.0",
        currency_code: "MAD",
        account_id: fixture_id("MANZA_FIXTURE_ACCOUNT_ID"),
        payee: &payee,
        client_reference: Some(fixture_id("MANZA_FIXTURE_NEW_PAYEE_CLIENT_REFERENCE")),
        transfer_method: Some("standard"),
    });

    let resp = client
        .payments()
        .authorize(
            draft_id,
            fixture_id("MANZA_FIXTURE_NEW_PAYEE_AUTHORIZATION_ID"),
            &sign("replay-signing-secret", &input),
        )
        .expect("payments authorize");
    assert_eq!(resp.status, 200);
    assert_eq!(resp.body["id"].as_str(), Some(draft_id));
    assert_eq!(
        resp.body["authorization"]["status"].as_str(),
        Some("authorized")
    );
}

// Recorded after the new-payee authorize: its signature trusted the payee.
#[test]
fn beneficiaries_get_external_account_trusted() {
    let server = ReplayServer::start(&["beneficiaries/get_external_account_trusted"]);
    let client = replay_client(&server);

    let account_id = fixture_id("MANZA_FIXTURE_EXTERNAL_ACCOUNT_ID");
    let resp = client
        .beneficiaries()
        .get_external_account(
            fixture_id("MANZA_FIXTURE_CREATED_BENEFICIARY_ID"),
            account_id,
        )
        .expect("get external account");
    assert_eq!(resp.body["id"].as_str(), Some(account_id));
    assert_eq!(resp.body["trusted"], json!(true));
}

#[test]
fn transfer_authorizer_get() {
    let server = ReplayServer::start(&["transfer_authorizer/get"]);
    let client = replay_client(&server);

    let resp = client
        .transfer_authorizer()
        .get()
        .expect("transfer authorizer get");
    assert_eq!(resp.status, 200);
    assert_eq!(resp.body["status"].as_str(), Some("active"));
    assert!(resp.body["suspension_reason"].is_null());
    assert_eq!(resp.body["currency_code"].as_str(), Some("MAD"));
    for key in [
        "per_transfer_limit",
        "daily_limit",
        "daily_authorized_total",
        "secret_expires_at",
        "webhook_endpoint_id",
        "enrolled_at",
    ] {
        assert!(resp.body.get(key).is_some(), "missing {key}");
    }
    // "Approve transfers to new payees" is on for the fixture entity (setup step 6).
    assert_eq!(resp.body["trust_new_payees"], json!(true));
    assert!(
        resp.body["new_payee_limit"].is_string(),
        "expected a decimal string, got {:?}",
        resp.body["new_payee_limit"]
    );
}

#[test]
fn payments_decline() {
    let server = ReplayServer::start(&["payments/decline"]);
    let client = replay_client(&server);

    let resp = client
        .payments()
        .decline(
            fixture_id("MANZA_FIXTURE_DECLINABLE_DRAFT_ID"),
            fixture_id("MANZA_FIXTURE_DECLINABLE_AUTHORIZATION_ID"),
            Some("SDK fixture"),
        )
        .expect("payments decline");
    assert_eq!(resp.status, 200);
    assert_eq!(
        resp.body["id"].as_str(),
        Some(fixture_id("MANZA_FIXTURE_DECLINABLE_AUTHORIZATION_ID"))
    );
    assert_eq!(resp.body["status"].as_str(), Some("declined"));
    assert!(resp.body["declined_at"].is_string());
}

#[test]
fn payments_decline_omits_absent_reason() {
    // The decline cassette records a body with `reason`; a call without one
    // must not match it, proving the key is left out rather than nulled.
    let server = ReplayServer::start(&["payments/decline"]);
    let client = replay_client(&server);

    let err = client
        .payments()
        .decline(
            fixture_id("MANZA_FIXTURE_DECLINABLE_DRAFT_ID"),
            fixture_id("MANZA_FIXTURE_DECLINABLE_AUTHORIZATION_ID"),
            None,
        )
        .expect_err("body differs from the recorded one");
    let Error::Api(e) = err else {
        panic!("expected Error::Api, got {err:?}")
    };
    assert!(
        e.message.contains("authorization_id") && !e.message.contains("reason"),
        "unexpected request body: {}",
        e.message
    );
}

#[test]
fn beneficiaries() {
    let server = ReplayServer::start(&["beneficiaries/list", "beneficiaries/get"]);
    let client = replay_client(&server);

    let page = client
        .beneficiaries()
        .list(Default::default())
        .expect("beneficiaries list");
    assert!(!page.data.is_empty(), "expected at least one beneficiary");
    assert!(
        page.data[0]["external_accounts"].is_array(),
        "expected embedded external_accounts, got {:?}",
        page.data[0].get("external_accounts")
    );

    let resp = client
        .beneficiaries()
        .get(fixture_id("MANZA_FIXTURE_BENEFICIARY_ID"))
        .expect("beneficiaries get");
    assert!(resp.body["id"].is_string());
    assert!(resp.body["external_accounts"].is_array());
}

#[test]
fn beneficiaries_create() {
    let server = ReplayServer::start(&["beneficiaries/create"]);
    let client = replay_client(&server);

    let resp = client
        .beneficiaries()
        .create(&json!({
            "beneficiary_type": "business",
            "company_name": "Manza Fixture Beneficiary spec",
            "email": "fixture-beneficiary-spec@example.com",
        }))
        .expect("beneficiaries create");
    assert_eq!(resp.status, 201);
    assert_eq!(resp.body["beneficiary_type"].as_str(), Some("business"));
    assert_eq!(resp.body["external_accounts"], json!([]));
}

#[test]
fn beneficiaries_external_accounts() {
    let server = ReplayServer::start(&[
        "beneficiaries/list_external_accounts",
        "beneficiaries/get_external_account",
    ]);
    let client = replay_client(&server);
    let beneficiary_id = fixture_id("MANZA_FIXTURE_CREATED_BENEFICIARY_ID");
    let account_id = fixture_id("MANZA_FIXTURE_EXTERNAL_ACCOUNT_ID");

    let page = client
        .beneficiaries()
        .list_external_accounts(beneficiary_id, Default::default())
        .expect("list external accounts");
    assert_eq!(page.data[0]["id"].as_str(), Some(account_id));
    assert!(page.data[0]["account_number"].is_string());
    assert!(!page.has_more);

    let resp = client
        .beneficiaries()
        .get_external_account(beneficiary_id, account_id)
        .expect("get external account");
    assert_eq!(resp.body["id"].as_str(), Some(account_id));
    assert!(resp.body.get("default").is_some());
}

#[test]
fn beneficiaries_create_external_account() {
    let server = ReplayServer::start(&["beneficiaries/create_external_account"]);
    let client = replay_client(&server);

    let resp = client
        .beneficiaries()
        .create_external_account(
            fixture_id("MANZA_FIXTURE_CREATED_BENEFICIARY_ID"),
            &json!({
                "account_number": fixture_id("MANZA_FIXTURE_NEW_ACCOUNT_NUMBER"),
                "name": "Fixture Secondary Account",
            }),
        )
        .expect("create external account");
    assert_eq!(resp.status, 201);
    assert_eq!(
        resp.body["name"].as_str(),
        Some("Fixture Secondary Account")
    );
    assert_eq!(resp.body["default"], json!(false));
}

#[test]
fn payee_trust_requests() {
    let server = ReplayServer::start(&["payee_trust_requests/create"]);
    let client = replay_client(&server);

    let resp = client
        .payee_trust_requests()
        .create(&[fixture_id("MANZA_FIXTURE_EXTERNAL_ACCOUNT_ID")])
        .expect("payee trust requests create");
    assert_eq!(resp.status, 201);
    assert_eq!(resp.body["status"].as_str(), Some("pending"));
    assert_eq!(
        resp.body["external_account_ids"],
        json!([fixture_id("MANZA_FIXTURE_EXTERNAL_ACCOUNT_ID")])
    );
}

#[test]
fn payee_trust_requests_get() {
    let server = ReplayServer::start(&["payee_trust_requests/get"]);
    let client = replay_client(&server);

    let id = fixture_id("MANZA_FIXTURE_PAYEE_TRUST_REQUEST_ID");
    let resp = client
        .payee_trust_requests()
        .get(id)
        .expect("payee trust requests get");
    assert_eq!(resp.body["id"].as_str(), Some(id));
    assert!(resp.body["resolved_at"].is_null());
}
