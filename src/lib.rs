//! A blocking client for [Up]'s banking API, read with a personal access
//! token: the accounts it sees and their transactions.
//!
//! The token goes in every request, so a request goes to the API's own
//! origin and nowhere else: a page's next link to another origin is refused,
//! and a redirect is never followed. Every field the client returns is
//! checked against [Up's published API] first, and a field that differs
//! fails the request with an [`Error`] naming its path, never its value.
//!
//! ```no_run
//! use up_banking::{Client, Token, TransactionFilter, TransactionStatus};
//!
//! let up = Client::new(Token::new(std::env::var("UP_TOKEN")?)?);
//! let settled = TransactionFilter::new()
//!     .status(TransactionStatus::Settled)
//!     .since("2026-12-01T00:00:00+11:00");
//! for account in up.accounts()? {
//!     let transactions = up.transactions(&account.id, &settled)?;
//!     println!("{}: {} settled", account.display_name, transactions.len());
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! [Up]: https://up.com.au
//! [Up's published API]: https://developer.up.com.au

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod client;
mod error;
mod model;

pub use client::{BaseUrl, Client, ClientBuilder, InvalidBaseUrl, InvalidToken, Token, UP_API};
pub use error::{Error, ErrorKind};
pub use model::{
    Account, Cashback, Money, Ownership, Transaction, TransactionFilter, TransactionStatus,
};
