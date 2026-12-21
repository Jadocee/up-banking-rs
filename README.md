# up-banking-rs

`up-banking` is a blocking Rust client for [Up]'s banking API, read with a
personal access token: the accounts the token sees and their transactions.
Up calls its API beta.

## What it reads

- `Client::accounts`: every account the token sees, joint ones such as 2Up
  among them, with each one's available balance in cents.
- `Client::transactions`: an account's transactions, filtered by status
  (held or settled) and by the time they were made.

Each follows every page of a listing. Another endpoint fits the same shape:
a listing read page by page, and a reader that checks each item against
Up's published API before returning it.

## Use

```toml
[dependencies]
up-banking = { git = "https://github.com/Jadocee/up-banking-rs", rev = "<commit>" }
```

```rust
use up_banking::{Client, Token, TransactionFilter, TransactionStatus};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let up = Client::new(Token::new(std::env::var("UP_TOKEN")?)?);
    let settled = TransactionFilter::new()
        .status(TransactionStatus::Settled)
        .since("2026-12-01T00:00:00+11:00");
    for account in up.accounts()? {
        let transactions = up.transactions(&account.id, &settled)?;
        println!("{}: {} settled", account.display_name, transactions.len());
    }
    Ok(())
}
```

`Client::builder` sets the base URL, the timeout, the tries, the wait
between them, the page size and the most pages a listing may run to.

## The token

The token goes in every request, so the client keeps it to Up:

- A request goes to the base URL's origin alone. A page's next link to
  another origin is refused, and a redirect is never followed.
- The base URL is https, or http to 127.0.0.1 with a port, where a test's
  stand-in listens. Nothing sends the token in clear over a network.
- Proxy variables in the environment are ignored. TLS is rustls with
  aws-lc-rs, which offers Up post-quantum key exchange, and Mozilla's roots
  are built in, so the client works in an image with no CA store.
- `Token`'s `Debug` output never shows it, and no error carries the token
  or a value from Up's answer: an error names a status, a host or the path
  of the field that differs.

## Errors

| Up's answer | `ErrorKind` | Tried again |
| --- | --- | --- |
| 401 | `TokenRefused` | no |
| Another 3xx or 4xx | `Status` | no |
| 429 or 5xx | `Status` | yes |
| None: refused, cut off or timed out | `Unreachable` | yes |
| Not JSON, or larger than 64 MiB | `NotJson`, `TooLarge` | no |
| A field that differs from the published API | `Unexpected` | no |
| A next link to another origin | `OffHost` | no |
| More pages than the most a listing may run to | `TooManyPages` | no |

A request is tried 3 times by default, waiting 1 second times the tries so
far, or the wait Up's `Retry-After` asks for, kept to 30 seconds.
`Error::is_transient` says whether a later run may succeed.

## Development

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

The tests run a stand-in for Up's API on the loopback and never reach Up.
The crate builds with Rust 1.85 or later, which CI checks with each pull
request into main.

## Licence

Licensed under either of the [Apache License, Version 2.0](LICENSE-APACHE)
or the [MIT License](LICENSE-MIT), at your option.

Unless you explicitly state otherwise, any contribution intentionally
submitted for inclusion in the work by you, as defined in the Apache-2.0
licence, shall be dual licensed as above, without any additional terms or
conditions.

[Up]: https://up.com.au
