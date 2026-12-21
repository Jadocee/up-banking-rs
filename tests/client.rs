use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use up_banking::{
    BaseUrl, Client, ErrorKind, Ownership, Token, TransactionFilter, TransactionStatus,
};

const TOKEN: &str = "up:yeah:stand-in";

struct Request {
    target: String,
    authorization: Option<String>,
    accept: Option<String>,
}

struct Reply {
    status: u16,
    headers: Vec<(&'static str, String)>,
    body: String,
}

fn json_reply(body: &Value) -> Reply {
    Reply {
        status: 200,
        headers: Vec::new(),
        body: body.to_string(),
    }
}

fn status_reply(status: u16) -> Reply {
    Reply {
        status,
        headers: Vec::new(),
        body: String::new(),
    }
}

/// A stand-in for Up's API on the loopback, answering each request with the
/// handler's reply and keeping every request it was sent.
struct StandIn {
    origin: String,
    requests: Arc<Mutex<Vec<Request>>>,
}

impl StandIn {
    fn start(handler: impl Fn(&str, &Request, usize) -> Reply + Send + 'static) -> StandIn {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let (seen, own) = (Arc::clone(&requests), origin.clone());
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let Some(request) = read_request(&stream) else {
                    continue;
                };
                let count = seen.lock().unwrap().len();
                let reply = handler(&own, &request, count);
                seen.lock().unwrap().push(request);
                write_reply(stream, &reply);
            }
        });
        StandIn { origin, requests }
    }

    fn client(&self) -> up_banking::ClientBuilder {
        Client::builder(Token::new(TOKEN).unwrap())
            .base_url(BaseUrl::parse(&format!("{}/api/v1", self.origin)).unwrap())
            .retry_delay(Duration::from_millis(10))
    }

    fn targets(&self) -> Vec<String> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .map(|r| r.target.clone())
            .collect()
    }
}

fn read_request(stream: &TcpStream) -> Option<Request> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    let target = line.split(' ').nth(1)?.to_owned();
    let (mut authorization, mut accept) = (None, None);
    loop {
        line.clear();
        reader.read_line(&mut line).ok()?;
        let header = line.trim_end();
        if header.is_empty() {
            break;
        }
        let (name, value) = header.split_once(':')?;
        match name.to_ascii_lowercase().as_str() {
            "authorization" => authorization = Some(value.trim().to_owned()),
            "accept" => accept = Some(value.trim().to_owned()),
            _ => {}
        }
    }
    Some(Request {
        target,
        authorization,
        accept,
    })
}

fn write_reply(mut stream: TcpStream, reply: &Reply) {
    let mut head = format!(
        "HTTP/1.1 {} Stand-in\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n",
        reply.status,
        reply.body.len()
    );
    for (name, value) in &reply.headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(reply.body.as_bytes());
}

fn money(cents: i64) -> Value {
    json!({
        "currencyCode": "AUD",
        "value": format!("{:.2}", cents as f64 / 100.0),
        "valueInBaseUnits": cents
    })
}

fn account(id: &str, name: &str, cents: i64, ownership: &str) -> Value {
    json!({
        "type": "accounts",
        "id": id,
        "attributes": {
            "displayName": name,
            "accountType": "TRANSACTIONAL",
            "ownershipType": ownership,
            "balance": money(cents),
            "createdAt": "2026-01-01T09:00:00+11:00"
        }
    })
}

fn transaction(id: &str, status: &str, cents: i64) -> Value {
    json!({
        "type": "transactions",
        "id": id,
        "attributes": {
            "status": status,
            "rawText": "CAFE 123",
            "description": "Cafe",
            "message": null,
            "isCategorizable": true,
            "holdInfo": null,
            "roundUp": null,
            "cashback": null,
            "amount": money(cents),
            "foreignAmount": null,
            "cardPurchaseMethod": null,
            "settledAt": if status == "SETTLED" { json!("2026-12-02T03:00:00+11:00") } else { Value::Null },
            "createdAt": "2026-12-01T09:30:00+11:00",
            "transactionType": null,
            "note": null,
            "performingCustomer": {"displayName": "Alice"}
        },
        "relationships": {
            "account": {"data": {"type": "accounts", "id": "a-1"}},
            "transferAccount": {"data": null},
            "category": {"data": null},
            "parentCategory": {"data": null},
            "tags": {"data": []}
        }
    })
}

fn page(data: Vec<Value>, next: Option<String>) -> Value {
    json!({"data": data, "links": {"prev": null, "next": next}})
}

#[test]
fn accounts_are_read_across_pages_with_the_token() {
    let up = StandIn::start(|origin, request, _| {
        if request.target.contains("page%5Bafter%5D") {
            json_reply(&page(
                vec![account("a-3", "2Up Spending", 500, "JOINT")],
                None,
            ))
        } else {
            json_reply(&page(
                vec![
                    account("a-1", "Spending", 12345, "INDIVIDUAL"),
                    account("a-2", "Saver", -7, "INDIVIDUAL"),
                ],
                Some(format!(
                    "{origin}/api/v1/accounts?page%5Bsize%5D=2&page%5Bafter%5D=a-2"
                )),
            ))
        }
    });
    let accounts = up.client().page_size(2).build().accounts().unwrap();
    let read: Vec<_> = accounts
        .iter()
        .map(|a| {
            (
                a.id.as_str(),
                a.display_name.as_str(),
                a.balance,
                a.ownership,
            )
        })
        .collect();
    assert_eq!(
        read,
        [
            ("a-1", "Spending", 12345, Ownership::Individual),
            ("a-2", "Saver", -7, Ownership::Individual),
            ("a-3", "2Up Spending", 500, Ownership::Joint),
        ]
    );
    assert!(accounts[2].is_joint());
    assert_eq!(
        up.targets(),
        [
            "/api/v1/accounts?page%5Bsize%5D=2",
            "/api/v1/accounts?page%5Bsize%5D=2&page%5Bafter%5D=a-2",
        ]
    );
    for request in up.requests.lock().unwrap().iter() {
        assert_eq!(
            request.authorization.as_deref(),
            Some("Bearer up:yeah:stand-in")
        );
        assert_eq!(request.accept.as_deref(), Some("application/json"));
    }
}

#[test]
fn transactions_are_filtered_by_status_and_time() {
    let up = StandIn::start(|_, _, _| {
        let mut full = transaction("t-2", "SETTLED", -1999);
        full["attributes"]["foreignAmount"] =
            json!({"currencyCode": "USD", "value": "-12.34", "valueInBaseUnits": -1234});
        full["attributes"]["cashback"] =
            json!({"description": "Up cashback", "amount": money(150)});
        full["attributes"]["note"] = json!({"text": "Lunch"});
        full["relationships"]["category"] =
            json!({"data": {"type": "categories", "id": "restaurants-and-cafes"}});
        full["relationships"]["transferAccount"] =
            json!({"data": {"type": "accounts", "id": "a-2"}});
        json_reply(&page(vec![transaction("t-1", "HELD", -450), full], None))
    });
    let filter = TransactionFilter::new()
        .status(TransactionStatus::Settled)
        .since("2026-12-01T00:00:00.000Z");
    let settled = up.client().build().transactions("a/1 b", &filter).unwrap();
    assert_eq!(
        up.targets(),
        [
            "/api/v1/accounts/a%2F1%20b/transactions?page%5Bsize%5D=100&filter%5Bstatus%5D=SETTLED&filter%5Bsince%5D=2026-12-01T00%3A00%3A00.000Z"
        ]
    );
    assert_eq!(settled.len(), 1, "the held one is left out");
    let t = &settled[0];
    assert_eq!(
        (t.id.as_str(), t.status, t.amount),
        ("t-2", TransactionStatus::Settled, -1999)
    );
    assert_eq!(t.created_at, "2026-12-01T09:30:00+11:00");
    assert_eq!(t.settled_at.as_deref(), Some("2026-12-02T03:00:00+11:00"));
    assert_eq!(
        (
            t.description.as_str(),
            t.raw_text.as_deref(),
            t.message.as_deref()
        ),
        ("Cafe", Some("CAFE 123"), None)
    );
    let foreign = t.foreign_amount.as_ref().unwrap();
    assert_eq!(
        (
            foreign.currency_code.as_str(),
            foreign.value.as_str(),
            foreign.value_in_base_units
        ),
        ("USD", "-12.34", -1234)
    );
    let cashback = t.cashback.as_ref().unwrap();
    assert_eq!(
        (cashback.description.as_str(), cashback.amount),
        ("Up cashback", 150)
    );
    assert_eq!(t.note.as_deref(), Some("Lunch"));
    assert_eq!(t.performing_customer.as_deref(), Some("Alice"));
    assert_eq!(t.category.as_deref(), Some("restaurants-and-cafes"));
    assert_eq!(t.transfer_account.as_deref(), Some("a-2"));

    let every = up
        .client()
        .build()
        .transactions("a-1", &TransactionFilter::new())
        .unwrap();
    assert_eq!(every.len(), 2);
    assert_eq!(
        up.targets()[1],
        "/api/v1/accounts/a-1/transactions?page%5Bsize%5D=100"
    );
}

#[test]
fn a_refused_token_is_not_tried_again() {
    let up = StandIn::start(|_, _, _| status_reply(401));
    let e = up.client().build().accounts().unwrap_err();
    assert_eq!(
        (e.kind(), e.status(), e.is_transient()),
        (ErrorKind::TokenRefused, Some(401), false)
    );
    assert_eq!(e.to_string(), "Up refused the token");
    assert_eq!(up.targets().len(), 1);
}

#[test]
fn a_client_error_or_a_redirect_is_not_tried_again() {
    for status in [404, 302] {
        let up = StandIn::start(move |origin, _, _| Reply {
            headers: vec![("location", format!("{origin}/api/v1/elsewhere"))],
            ..status_reply(status)
        });
        let e = up.client().build().accounts().unwrap_err();
        assert_eq!(
            (e.kind(), e.status(), e.is_transient()),
            (ErrorKind::Status, Some(status), false)
        );
        assert_eq!(e.to_string(), format!("Up answered {status}"));
        assert_eq!(
            up.targets().len(),
            1,
            "{status} is neither tried again nor followed"
        );
    }
}

#[test]
fn a_failure_on_ups_side_is_tried_again() {
    let up = StandIn::start(|_, _, count| {
        if count < 2 {
            status_reply(503)
        } else {
            json_reply(&page(vec![], None))
        }
    });
    assert!(up.client().build().accounts().unwrap().is_empty());
    assert_eq!(up.targets().len(), 3);
}

#[test]
fn the_last_failure_is_returned_once_the_tries_run_out() {
    let up = StandIn::start(|_, _, _| status_reply(503));
    let e = up.client().tries(2).build().accounts().unwrap_err();
    assert_eq!(
        (e.kind(), e.status(), e.is_transient()),
        (ErrorKind::Status, Some(503), true)
    );
    assert_eq!(e.to_string(), "Up answered 503");
    assert_eq!(up.targets().len(), 2);
}

#[test]
fn retry_after_sets_the_wait() {
    let up = StandIn::start(|_, _, count| {
        if count == 0 {
            Reply {
                headers: vec![("retry-after", "0.4".into())],
                ..status_reply(429)
            }
        } else {
            json_reply(&page(vec![], None))
        }
    });
    let started = Instant::now();
    up.client().build().accounts().unwrap();
    assert!(started.elapsed() >= Duration::from_millis(400));
}

#[test]
fn no_answer_is_transient() {
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let base = BaseUrl::parse(&format!("http://127.0.0.1:{port}/api/v1")).unwrap();
    let e = Client::builder(Token::new(TOKEN).unwrap())
        .base_url(base)
        .retry_delay(Duration::from_millis(10))
        .build()
        .accounts()
        .unwrap_err();
    assert_eq!(
        (e.kind(), e.status(), e.is_transient()),
        (ErrorKind::Unreachable, None, true)
    );
    assert_eq!(e.to_string(), "Up did not answer (ECONNREFUSED)");
    assert!(std::error::Error::source(&e).is_some());
}

#[test]
fn an_answer_that_is_not_json_names_its_path() {
    let up = StandIn::start(|_, _, _| Reply {
        body: "<html>".into(),
        ..status_reply(200)
    });
    let e = up.client().build().accounts().unwrap_err();
    assert_eq!((e.kind(), e.is_transient()), (ErrorKind::NotJson, false));
    assert_eq!(
        e.to_string(),
        "Up's answer to /api/v1/accounts was not JSON"
    );
}

#[test]
fn a_field_that_differs_is_named_by_its_path_alone() {
    let mut malformed = transaction("t-1", "SETTLED", -450);
    malformed["attributes"]["amount"]["valueInBaseUnits"] = json!("-450");
    let mut nameless = account("a-1", "Spending", 100, "INDIVIDUAL");
    nameless["attributes"]["ownershipType"] = json!("SHARED");
    for (answer, path) in [
        (
            page(vec![malformed], None),
            "transactions: data[0].attributes.amount",
        ),
        (
            page(vec![account("a-1", "Spending", 1, "JOINT"), nameless], None),
            "/accounts: data[1].attributes.ownershipType",
        ),
        (
            json!({"data": {}, "links": {"next": null}}),
            "/accounts: data",
        ),
        (json!({"data": []}), "/accounts: links.next"),
        (
            json!({"data": [], "links": {"next": "/api/v1/accounts?page%5Bafter%5D=x"}}),
            "/accounts: links.next",
        ),
    ] {
        let reads_transactions = path.starts_with("transactions");
        let up = StandIn::start(move |_, _, _| json_reply(&answer));
        let client = up.client().build();
        let e = if reads_transactions {
            client
                .transactions("a-1", &TransactionFilter::new())
                .unwrap_err()
        } else {
            client.accounts().unwrap_err()
        };
        assert_eq!((e.kind(), e.is_transient()), (ErrorKind::Unexpected, false));
        assert_eq!(
            e.to_string(),
            format!("Up's answer differs from its published API at {path}")
        );
        assert!(!e.to_string().contains("-450") && !e.to_string().contains("SHARED"));
    }
}

#[test]
fn a_next_link_to_another_host_is_never_followed() {
    let up = StandIn::start(|origin, _, _| {
        let port = origin.rsplit(':').next().unwrap();
        json_reply(&page(
            vec![],
            Some(format!(
                "http://up.example:{port}/api/v1/accounts?page%5Bafter%5D=x"
            )),
        ))
    });
    let e = up.client().build().accounts().unwrap_err();
    let port = up.origin.rsplit(':').next().unwrap();
    assert_eq!((e.kind(), e.is_transient()), (ErrorKind::OffHost, false));
    assert_eq!(
        e.to_string(),
        format!(
            "Up's answer pointed at another host, up.example:{port}, so nothing was sent there"
        )
    );
    assert_eq!(up.targets().len(), 1);
}

#[test]
fn a_listing_stops_at_its_last_page() {
    let up = StandIn::start(|origin, _, count| {
        json_reply(&page(
            vec![],
            Some(format!("{origin}/api/v1/accounts?page%5Bafter%5D={count}")),
        ))
    });
    let e = up.client().max_pages(3).build().accounts().unwrap_err();
    assert_eq!(
        (e.kind(), e.is_transient()),
        (ErrorKind::TooManyPages, false)
    );
    assert_eq!(e.to_string(), "Up's listing of /accounts ran past 3 pages");
    assert_eq!(up.targets().len(), 3);
}
