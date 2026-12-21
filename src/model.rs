use serde_json::Value;

use crate::error::Error;

/// Whose an account is: one customer's, or shared, as 2Up is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Ownership {
    /// One customer's own account.
    Individual,
    /// An account two customers share.
    Joint,
}

/// An account the token sees.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    /// Up's ID for the account.
    pub id: String,
    /// The account's name in the Up app.
    pub display_name: String,
    /// The available balance in cents, which counts what is still held.
    pub balance: i64,
    /// Whether the account is one customer's or joint.
    pub ownership: Ownership,
}

impl Account {
    /// Whether the account is joint, as 2Up is.
    pub fn is_joint(&self) -> bool {
        self.ownership == Ownership::Joint
    }
}

/// Where a transaction stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TransactionStatus {
    /// Authorised, and not yet settled.
    Held,
    /// Settled.
    Settled,
}

impl TransactionStatus {
    /// The status as Up's API writes it: `HELD` or `SETTLED`.
    pub fn as_str(self) -> &'static str {
        match self {
            TransactionStatus::Held => "HELD",
            TransactionStatus::Settled => "SETTLED",
        }
    }
}

/// An amount in a currency, as Up gives it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Money {
    /// The currency's ISO 4217 code, such as `USD`.
    pub currency_code: String,
    /// The amount as Up prints it, such as `-12.34`.
    pub value: String,
    /// The amount in the currency's smallest unit, such as cents.
    pub value_in_base_units: i64,
}

/// Money paid back instantly for a transaction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cashback {
    /// Up's reason for it.
    pub description: String,
    /// The amount in cents.
    pub amount: i64,
}

/// A transaction on an account.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Transaction {
    /// Up's ID for the transaction.
    pub id: String,
    /// Whether it is held or settled.
    pub status: TransactionStatus,
    /// When it was made, as an RFC 3339 time with Up's offset.
    pub created_at: String,
    /// When it settled, as an RFC 3339 time, once it has.
    pub settled_at: Option<String>,
    /// The amount in cents, negative for money out.
    pub amount: i64,
    /// Up's cleaned name for the merchant or person.
    pub description: String,
    /// The merchant's own text.
    pub raw_text: Option<String>,
    /// A payment's or transfer's message, its reference included.
    pub message: Option<String>,
    /// The amount in the currency it was made in, when that was not AUD.
    pub foreign_amount: Option<Money>,
    /// Money paid back instantly.
    pub cashback: Option<Cashback>,
    /// The owner's own note, for Up High subscribers.
    pub note: Option<String>,
    /// The display name of the customer who made it: on a joint account,
    /// whose card was used.
    pub performing_customer: Option<String>,
    /// Up's ID for its category.
    pub category: Option<String>,
    /// The ID of the owner's other account, for a transfer between them.
    pub transfer_account: Option<String>,
}

/// Which of an account's transactions to list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TransactionFilter {
    pub(crate) status: Option<TransactionStatus>,
    pub(crate) since: Option<String>,
}

impl TransactionFilter {
    /// Every transaction, in either status, from the account's first.
    pub fn new() -> Self {
        Self::default()
    }

    /// Those in one status alone.
    pub fn status(mut self, status: TransactionStatus) -> Self {
        self.status = Some(status);
        self
    }

    /// Those made at or after an RFC 3339 time, such as
    /// `2026-12-01T00:00:00+11:00`.
    pub fn since(mut self, since: impl Into<String>) -> Self {
        self.since = Some(since.into());
        self
    }
}

const MAX_SAFE_INTEGER: i64 = (1 << 53) - 1;

fn need<T>(value: Option<T>, at: impl FnOnce() -> String) -> Result<T, Error> {
    value.ok_or_else(|| Error::unexpected(at()))
}

fn text(v: Option<&Value>) -> Option<&str> {
    v.and_then(Value::as_str)
}

fn owned(v: Option<&str>) -> Option<String> {
    v.map(str::to_owned)
}

/// A field that is present, and null or a string.
fn nullable_text(v: Option<&Value>) -> Option<Option<String>> {
    match v? {
        Value::Null => Some(None),
        Value::String(s) => Some(Some(s.clone())),
        _ => None,
    }
}

/// A field that is absent or null, or that `read` reads.
fn optional<T>(v: Option<&Value>, read: impl FnOnce(&Value) -> Option<T>) -> Option<Option<T>> {
    match v {
        None | Some(Value::Null) => Some(None),
        Some(v) => read(v).map(Some),
    }
}

/// A whole number JavaScript holds exactly, as Up's JSON promises.
pub(crate) fn safe_integer(v: &Value) -> Option<i64> {
    if let Some(n) = v.as_i64() {
        return (n.unsigned_abs() <= MAX_SAFE_INTEGER as u64).then_some(n);
    }
    if v.is_u64() {
        return None;
    }
    let f = v.as_f64()?;
    (f.fract() == 0.0 && f.abs() <= MAX_SAFE_INTEGER as f64).then_some(f as i64)
}

fn money(v: Option<&Value>) -> Option<Money> {
    let m = v.filter(|m| m.is_object())?;
    Some(Money {
        currency_code: owned(text(m.get("currencyCode")))?,
        value: owned(text(m.get("value")))?,
        value_in_base_units: safe_integer(m.get("valueInBaseUnits")?)?,
    })
}

/// Cents, from an amount in Australian dollars.
fn aud(v: Option<&Value>) -> Option<i64> {
    money(v)
        .filter(|m| m.currency_code == "AUD")
        .map(|m| m.value_in_base_units)
}

fn days_in_month(year: u32, month: u32) -> u32 {
    match month {
        4 | 6 | 9 | 11 => 30,
        2 if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        2 => 28,
        _ => 31,
    }
}

fn number(b: &[u8]) -> Option<u32> {
    if b.is_empty() || !b.iter().all(u8::is_ascii_digit) {
        return None;
    }
    Some(b.iter().fold(0, |n, d| n * 10 + u32::from(d - b'0')))
}

/// Whether a string is an RFC 3339 time: a date, then a time with optional
/// fractional seconds, then Z or an offset.
pub(crate) fn is_time(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || b[13] != b':' || b[16] != b':' {
        return false;
    }
    if !matches!(b[10], b'T' | b't' | b' ') {
        return false;
    }
    let (Some(year), Some(month), Some(day), Some(hour), Some(minute), Some(second)) = (
        number(&b[0..4]),
        number(&b[5..7]),
        number(&b[8..10]),
        number(&b[11..13]),
        number(&b[14..16]),
        number(&b[17..19]),
    ) else {
        return false;
    };
    if !(1..=12).contains(&month)
        || day == 0
        || day > days_in_month(year, month)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return false;
    }
    let mut rest = &b[19..];
    if let Some(fraction) = rest.strip_prefix(b".") {
        let digits = fraction.iter().take_while(|c| c.is_ascii_digit()).count();
        if digits == 0 {
            return false;
        }
        rest = &fraction[digits..];
    }
    match rest {
        [b'Z' | b'z'] => true,
        [b'+' | b'-', h @ .., b':', m1, m2] if h.len() == 2 => {
            matches!((number(h), number(&[*m1, *m2])), (Some(h), Some(m)) if h <= 23 && m <= 59)
        }
        _ => false,
    }
}

pub(crate) fn read_account(a: &Value, i: usize) -> Result<Account, Error> {
    let at = |field: &str| format!("/accounts: data[{i}]{field}");
    let id = need(text(a.get("id")).filter(|id| !id.is_empty()), || at(".id"))?;
    let attributes = a.get("attributes");
    let display_name = need(attributes.and_then(|x| text(x.get("displayName"))), || {
        at(".attributes.displayName")
    })?;
    let balance = need(attributes.and_then(|x| aud(x.get("balance"))), || {
        at(".attributes.balance")
    })?;
    let ownership = need(
        match attributes.and_then(|x| text(x.get("ownershipType"))) {
            Some("INDIVIDUAL") => Some(Ownership::Individual),
            Some("JOINT") => Some(Ownership::Joint),
            _ => None,
        },
        || at(".attributes.ownershipType"),
    )?;
    Ok(Account {
        id: id.to_owned(),
        display_name: display_name.to_owned(),
        balance,
        ownership,
    })
}

/// A related resource's ID: the relationship must be there, with its data
/// null or a resource of the given type.
fn related(r: &Value, name: &str, kind: &str) -> Option<Option<String>> {
    match r.get(name)?.get("data")? {
        Value::Null => Some(None),
        d if text(d.get("type")) == Some(kind) => owned(text(d.get("id"))).map(Some),
        _ => None,
    }
}

pub(crate) fn read_transaction(t: &Value, i: usize) -> Result<Transaction, Error> {
    let at = |field: &str| format!("transactions: data[{i}]{field}");
    let id = need(text(t.get("id")).filter(|id| !id.is_empty()), || at(".id"))?;
    let a = need(
        t.get("attributes")
            .filter(|a| a.is_object() || a.is_array()),
        || at(".attributes"),
    )?;
    let status = need(
        match text(a.get("status")) {
            Some("HELD") => Some(TransactionStatus::Held),
            Some("SETTLED") => Some(TransactionStatus::Settled),
            _ => None,
        },
        || at(".attributes.status"),
    )?;
    let description = need(text(a.get("description")), || at(".attributes.description"))?;
    let raw_text = need(nullable_text(a.get("rawText")), || {
        at(".attributes.rawText")
    })?;
    let message = need(nullable_text(a.get("message")), || {
        at(".attributes.message")
    })?;
    let amount = need(aud(a.get("amount")), || at(".attributes.amount"))?;
    let foreign_amount = need(
        match a.get("foreignAmount") {
            Some(Value::Null) => Some(None),
            v => money(v).map(Some),
        },
        || at(".attributes.foreignAmount"),
    )?;
    let cashback = need(
        optional(a.get("cashback"), |c| {
            Some(Cashback {
                description: owned(text(c.get("description")))?,
                amount: aud(c.get("amount"))?,
            })
        }),
        || at(".attributes.cashback"),
    )?;
    let note = need(
        optional(a.get("note"), |n| owned(text(n.get("text")))),
        || at(".attributes.note"),
    )?;
    let created_at = need(text(a.get("createdAt")).filter(|s| is_time(s)), || {
        at(".attributes.createdAt")
    })?;
    let performing_customer = need(
        optional(a.get("performingCustomer"), |p| {
            owned(text(p.get("displayName")))
        }),
        || at(".attributes.performingCustomer"),
    )?;
    let settled_at = need(
        match a.get("settledAt") {
            Some(Value::Null) => Some(None),
            Some(Value::String(s)) if is_time(s) => Some(Some(s.clone())),
            _ => None,
        },
        || at(".attributes.settledAt"),
    )?;
    let r = need(
        t.get("relationships")
            .filter(|r| r.is_object() || r.is_array()),
        || at(".relationships"),
    )?;
    let category = need(related(r, "category", "categories"), || {
        at(".relationships.category")
    })?;
    let transfer_account = need(related(r, "transferAccount", "accounts"), || {
        at(".relationships.transferAccount")
    })?;
    Ok(Transaction {
        id: id.to_owned(),
        status,
        created_at: created_at.to_owned(),
        settled_at,
        amount,
        description: description.to_owned(),
        raw_text,
        message,
        foreign_amount,
        cashback,
        note,
        performing_customer,
        category,
        transfer_account,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn times_follow_rfc_3339() {
        for good in [
            "2026-12-01T09:30:00+11:00",
            "2026-12-01T09:30:00Z",
            "2026-12-01t09:30:00.123456z",
            "2024-02-29T23:59:60-05:30",
            "2026-12-01 09:30:00+00:00",
        ] {
            assert!(is_time(good), "{good}");
        }
        for bad in [
            "",
            "2026-12-01",
            "2026-12-01T09:30:00",
            "2026-02-29T09:30:00Z",
            "2026-13-01T09:30:00Z",
            "2026-12-00T09:30:00Z",
            "2026-12-01T24:00:00Z",
            "2026-12-01T09:30:00.Z",
            "2026-12-01T09:30:00+1100",
            "2026-12-01T09:30:00+11:60",
            "2026-12-01T09:30:00+11:00 ",
            "２026-12-01T09:30:00Z",
        ] {
            assert!(!is_time(bad), "{bad}");
        }
    }

    #[test]
    fn amounts_are_safe_integers() {
        assert_eq!(safe_integer(&json!(-1234)), Some(-1234));
        assert_eq!(safe_integer(&json!(12.0)), Some(12));
        assert_eq!(
            safe_integer(&json!(9_007_199_254_740_991_i64)),
            Some(9_007_199_254_740_991)
        );
        assert_eq!(
            safe_integer(&json!(-9_007_199_254_740_991_i64)),
            Some(-9_007_199_254_740_991)
        );
        assert_eq!(safe_integer(&json!(9_007_199_254_740_992_i64)), None);
        assert_eq!(safe_integer(&json!(u64::MAX)), None);
        assert_eq!(safe_integer(&json!(i64::MIN)), None);
        assert_eq!(safe_integer(&json!(1.5)), None);
        assert_eq!(safe_integer(&json!("12")), None);
    }

    fn transaction() -> Value {
        json!({
            "id": "t-1",
            "attributes": {
                "status": "SETTLED",
                "rawText": null,
                "description": "Cafe",
                "message": null,
                "amount": {"currencyCode": "AUD", "value": "-4.50", "valueInBaseUnits": -450},
                "foreignAmount": null,
                "createdAt": "2026-12-01T09:30:00+11:00",
                "settledAt": "2026-12-02T03:00:00+11:00"
            },
            "relationships": {
                "category": {"data": null},
                "transferAccount": {"data": null}
            }
        })
    }

    #[test]
    fn a_transaction_may_leave_out_what_up_added_later() {
        let t = read_transaction(&transaction(), 0).unwrap();
        assert_eq!(t.amount, -450);
        assert_eq!(t.cashback, None);
        assert_eq!(t.note, None);
        assert_eq!(t.performing_customer, None);
    }

    #[test]
    fn a_transaction_names_the_first_field_that_differs() {
        for (field, value, path) in [
            ("rawText", None, "attributes.rawText"),
            ("message", Some(json!(3)), "attributes.message"),
            ("foreignAmount", None, "attributes.foreignAmount"),
            ("settledAt", None, "attributes.settledAt"),
            (
                "createdAt",
                Some(json!("yesterday")),
                "attributes.createdAt",
            ),
            (
                "cashback",
                Some(json!({"description": "x"})),
                "attributes.cashback",
            ),
            ("note", Some(json!({})), "attributes.note"),
            (
                "performingCustomer",
                Some(json!("Alice")),
                "attributes.performingCustomer",
            ),
        ] {
            let mut t = transaction();
            let a = t["attributes"].as_object_mut().unwrap();
            match value {
                Some(v) => a.insert(field.into(), v),
                None => a.remove(field),
            };
            let e = read_transaction(&t, 4).unwrap_err();
            assert_eq!(
                e.to_string(),
                format!(
                    "Up's answer differs from its published API at transactions: data[4].{path}"
                )
            );
        }
        let mut t = transaction();
        t["relationships"]["category"] = json!({"data": {"type": "tags", "id": "x"}});
        let e = read_transaction(&t, 0).unwrap_err();
        assert!(
            e.to_string().ends_with("data[0].relationships.category"),
            "{e}"
        );
    }
}
