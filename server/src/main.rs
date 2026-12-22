//! Recebi server. Receives payment SMS from merchants' phones and matches them to charges.
//! Amounts are always in cents (i64).

use axum::{
    Json, Router,
    body::Bytes,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use chrono::{DateTime, Duration, Utc};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

mod portal;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let db = PgPool::connect(&std::env::var("DATABASE_URL")?).await?;
    sqlx::migrate!().run(&db).await?;

    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("new-merchant") {
        let name = args.get(2).ok_or("usage: recebi new-merchant <name>")?;
        let key = random_hex();
        sqlx::query("INSERT INTO merchants (name, api_key_hash) VALUES ($1, $2)")
            .bind(name)
            .bind(sha256_hex(&key))
            .execute(&db)
            .await?;
        println!("{key}");
        eprintln!("API key above: store it, it will not be shown again.");
        return Ok(());
    }

    let app = Router::new()
        .route("/devices", post(create_device))
        .route("/sync", post(sync))
        .route("/charges", post(create_charge))
        .route("/charges/{id}", get(get_charge))
        .merge(portal::routes())
        .with_state(db);
    let addr = std::env::var("BIND").unwrap_or_else(|_| "0.0.0.0:8080".into());
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    eprintln!("recebi listening on {addr}");
    axum::serve(listener, app).await?;
    Ok(())
}

// ---------- errors ----------

struct AppError(StatusCode, String);

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

impl From<sqlx::Error> for AppError {
    fn from(e: sqlx::Error) -> Self {
        AppError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
    }
}

fn unauthorized() -> AppError {
    AppError(StatusCode::UNAUTHORIZED, "unauthorized".into())
}

// ---------- auth ----------

/// Shop/portal: `Authorization: Bearer <api key>`.
async fn merchant(db: &PgPool, h: &HeaderMap) -> Result<Uuid, AppError> {
    let key = h
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .ok_or_else(unauthorized)?;
    sqlx::query_scalar("SELECT id FROM merchants WHERE api_key_hash = $1")
        .bind(sha256_hex(key))
        .fetch_optional(db)
        .await?
        .ok_or_else(unauthorized)
}

/// Phone: `X-Signature` = hex(HMAC-SHA256(secret, body)).
fn signature_ok(secret: &str, body: &[u8], sig_hex: &str) -> bool {
    let Ok(sig) = hex::decode(sig_hex) else { return false };
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("HMAC accepts any key");
    mac.update(body);
    mac.verify_slice(&sig).is_ok() // constant-time comparison
}

fn sha256_hex(s: &str) -> String {
    hex::encode(Sha256::digest(s.as_bytes()))
}

fn random_hex() -> String {
    hex::encode(rand::random::<[u8; 32]>())
}

/// "+258 84 123 4567", "258841234567" and "841234567" are the same number.
fn normalize_number(n: &str) -> String {
    let d: String = n.chars().filter(char::is_ascii_digit).collect();
    d[d.len().saturating_sub(9)..].to_string()
}

// ---------- devices ----------

#[derive(Deserialize)]
struct NewDevice {
    name: String,
}

/// Registers a phone. The returned secret goes into the app (later via a QR code in the portal).
async fn create_device(State(db): State<PgPool>, h: HeaderMap, Json(b): Json<NewDevice>) -> Result<Json<Value>, AppError> {
    let merchant_id = merchant(&db, &h).await?;
    let secret = random_hex();
    let id: Uuid = sqlx::query_scalar("INSERT INTO devices (merchant_id, name, secret) VALUES ($1, $2, $3) RETURNING id")
        .bind(merchant_id)
        .bind(&b.name)
        .bind(&secret)
        .fetch_one(&db)
        .await?;
    Ok(Json(json!({ "id": id, "secret": secret })))
}

// ---------- sync ----------

#[derive(Deserialize)]
struct SyncRequest {
    items: Vec<SmsItem>,
}

#[derive(Deserialize)]
struct SmsItem {
    seq: i64,
    slot: Option<i32>,
    provider: String, // mpesa | emola | mkesh
    account: String,  // number that received the SMS (confirmed by the merchant per SIM slot)
    tx_id: String,
    kind: String, // received | reversal | other
    amount: i64,
    payer_number: Option<String>,
    payer_name: Option<String>,
    balance: Option<i64>,
    sms_time: DateTime<Utc>,
    body: String,
    used_at: Option<DateTime<Utc>>,
    note: Option<String>,
}

/// Receives a batch of SMS. Idempotent: resending an SMS only updates `used_at`/`note`.
/// Returns the accepted `seq`s (the app marks them as sent) and the rejected ones (do not resend).
async fn sync(State(db): State<PgPool>, h: HeaderMap, body: Bytes) -> Result<Json<Value>, AppError> {
    let header = |k| h.get(k).and_then(|v| v.to_str().ok());
    let device_id: Uuid = header("x-device-id").and_then(|v| v.parse().ok()).ok_or_else(unauthorized)?;
    let (merchant_id, secret): (Uuid, String) =
        sqlx::query_as("SELECT merchant_id, secret FROM devices WHERE id = $1 AND NOT revoked")
            .bind(device_id)
            .fetch_optional(&db)
            .await?
            .ok_or_else(unauthorized)?;
    if !signature_ok(&secret, &body, header("x-signature").unwrap_or("")) {
        return Err(unauthorized());
    }
    let req: SyncRequest = serde_json::from_slice(&body).map_err(|e| AppError(StatusCode::BAD_REQUEST, e.to_string()))?;

    let (mut acked, mut rejected) = (vec![], vec![]);
    for it in &req.items {
        let mut tx = db.begin().await?;
        match store_sms(&mut tx, merchant_id, device_id, it).await {
            Ok(()) => {
                tx.commit().await?;
                acked.push(it.seq);
            }
            // Invalid data (unknown provider, duplicate seq...): resending will not help.
            Err(sqlx::Error::Database(e)) => rejected.push(json!({ "seq": it.seq, "error": e.message() })),
            Err(e) => return Err(e.into()),
        }
    }
    sqlx::query("UPDATE devices SET last_sync_at = now() WHERE id = $1").bind(device_id).execute(&db).await?;
    Ok(Json(json!({ "acked": acked, "rejected": rejected })))
}

async fn store_sms(tx: &mut PgConnection, merchant_id: Uuid, device_id: Uuid, it: &SmsItem) -> Result<(), sqlx::Error> {
    let account = account_id(tx, merchant_id, &it.provider, &it.account).await?;
    let payer = it.payer_number.as_deref().map(normalize_number);
    let (sms_id, inserted): (Uuid, bool) = sqlx::query_as(
        "INSERT INTO sms (account_id, device_id, seq, slot, tx_id, kind, amount, payer_number,
                          payer_name, balance, sms_time, body, used_at, note)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)
         ON CONFLICT (account_id, tx_id) DO UPDATE SET
             used_at = COALESCE(sms.used_at, EXCLUDED.used_at),
             note    = COALESCE(EXCLUDED.note, sms.note)
         RETURNING id, (xmax = 0)", // xmax = 0 → new row, not an update
    )
    .bind(account)
    .bind(device_id)
    .bind(it.seq)
    .bind(it.slot)
    .bind(&it.tx_id)
    .bind(&it.kind)
    .bind(it.amount)
    .bind(&payer)
    .bind(&it.payer_name)
    .bind(it.balance)
    .bind(it.sms_time)
    .bind(&it.body)
    .bind(it.used_at)
    .bind(&it.note)
    .fetch_one(&mut *tx)
    .await?;

    // ponytail: reversals are only stored; void the original payment once we have real reversal SMS samples.
    if inserted && it.kind == "received" {
        if let Some(payer) = &payer {
            match_charge(tx, sms_id, account, it.amount, payer, it.sms_time).await?;
        }
    }
    Ok(())
}

/// Matches the SMS to a pending charge with the same account, amount and payer.
/// Prefers charges still valid at SMS time; among those, the oldest.
/// An expired charge is only accepted up to 24h later (becomes `paid_late`), so a regular
/// customer's payment today does not pay yesterday's abandoned charge.
async fn match_charge(tx: &mut PgConnection, sms_id: Uuid, account: Uuid, amount: i64, payer: &str, sms_time: DateTime<Utc>) -> Result<(), sqlx::Error> {
    // ponytail: 5 min tolerance for clock skew; tune with real data.
    sqlx::query(
        "UPDATE charges SET sms_id = $1,
             status = CASE WHEN $5 <= expires_at THEN 'paid' ELSE 'paid_late' END
         WHERE id = (
             SELECT id FROM charges
             WHERE account_id = $2 AND amount = $3 AND payer_number = $4 AND status = 'pending'
               AND created_at - interval '5 minutes' <= $5
               AND $5 <= expires_at + interval '24 hours'
             ORDER BY ($5 > expires_at), created_at
             LIMIT 1
             FOR UPDATE SKIP LOCKED)",
    )
    .bind(sms_id)
    .bind(account)
    .bind(amount)
    .bind(payer)
    .bind(sms_time)
    .execute(tx)
    .await?;
    Ok(())
}

/// Accounts are created on first use (sync or charge): nothing to set up beforehand.
async fn account_id(db: &mut PgConnection, merchant_id: Uuid, provider: &str, number: &str) -> Result<Uuid, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO accounts (merchant_id, provider, number) VALUES ($1, $2, $3)
         ON CONFLICT (merchant_id, provider, number) DO UPDATE SET number = EXCLUDED.number
         RETURNING id",
    )
    .bind(merchant_id)
    .bind(provider)
    .bind(normalize_number(number))
    .fetch_one(db)
    .await
}

// ---------- charges ----------

#[derive(Deserialize)]
struct NewCharge {
    provider: String,
    account: String,
    amount: i64,
    /// Optional: without it, the customer gives it on the checkout page (`pay_path`).
    payer_number: Option<String>,
    reference: Option<String>,
    expires_in_min: Option<i64>,
    /// Where the checkout page sends the customer once paid or expired.
    return_url: Option<String>,
}

#[derive(Serialize, sqlx::FromRow)]
struct Charge {
    id: Uuid,
    provider: String,
    account: String,
    amount: i64,
    payer_number: Option<String>,
    reference: Option<String>,
    status: String, // pending | paid | paid_late | expired
    created_at: DateTime<Utc>,
    expires_at: DateTime<Utc>,
    tx_id: Option<String>,
    /// Checkout page for the customer, on this server: `/pay/{id}`.
    pay_path: String,
}

async fn create_charge(State(db): State<PgPool>, h: HeaderMap, Json(b): Json<NewCharge>) -> Result<Json<Charge>, AppError> {
    let merchant_id = merchant(&db, &h).await?;
    if b.amount <= 0 {
        return Err(AppError(StatusCode::BAD_REQUEST, "amount must be positive (cents)".into()));
    }
    // Only web links: the URL ends up in an <a href> on the checkout page.
    if b.return_url.as_deref().is_some_and(|u| !(u.starts_with("https://") || u.starts_with("http://"))) {
        return Err(AppError(StatusCode::BAD_REQUEST, "return_url must start with https:// or http://".into()));
    }
    let payer = b.payer_number.as_deref().map(normalize_number).filter(|n| !n.is_empty());
    let expires_at = Utc::now() + Duration::minutes(b.expires_in_min.unwrap_or(15));
    let mut tx = db.begin().await?;
    let account = account_id(&mut tx, merchant_id, &b.provider, &b.account)
        .await
        .map_err(|e| AppError(StatusCode::BAD_REQUEST, e.to_string()))?;
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO charges (account_id, amount, payer_number, reference, expires_at, return_url)
         VALUES ($1, $2, $3, $4, $5, $6) RETURNING id",
    )
    .bind(account)
    .bind(b.amount)
    .bind(&payer)
    .bind(&b.reference)
    .bind(expires_at)
    .bind(&b.return_url)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    find_charge(&db, merchant_id, id).await.map(Json)
}

/// The shop polls until `status` is no longer `pending`.
async fn get_charge(State(db): State<PgPool>, h: HeaderMap, Path(id): Path<Uuid>) -> Result<Json<Charge>, AppError> {
    let merchant_id = merchant(&db, &h).await?;
    find_charge(&db, merchant_id, id).await.map(Json)
}

async fn find_charge(db: &PgPool, merchant_id: Uuid, id: Uuid) -> Result<Charge, AppError> {
    sqlx::query_as(
        "SELECT c.id, a.provider, a.number AS account, c.amount, c.payer_number, c.reference,
                CASE WHEN c.status = 'pending' AND c.expires_at < now() THEN 'expired' ELSE c.status END AS status,
                c.created_at, c.expires_at, s.tx_id, '/pay/' || c.id AS pay_path
         FROM charges c
         JOIN accounts a ON a.id = c.account_id
         LEFT JOIN sms s ON s.id = c.sms_id
         WHERE c.id = $1 AND a.merchant_id = $2",
    )
    .bind(id)
    .bind(merchant_id)
    .fetch_optional(db)
    .await?
    .ok_or_else(|| AppError(StatusCode::NOT_FOUND, "charge not found".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equivalent_numbers() {
        assert_eq!(normalize_number("+258 84 123 4567"), "841234567");
        assert_eq!(normalize_number("258841234567"), "841234567");
        assert_eq!(normalize_number("841234567"), "841234567");
        assert_eq!(normalize_number(""), "");
    }

    #[test]
    fn signature() {
        let mut mac = Hmac::<Sha256>::new_from_slice(b"secret").unwrap();
        mac.update(b"{}");
        let sig = hex::encode(mac.finalize().into_bytes());
        assert!(signature_ok("secret", b"{}", &sig));
        assert!(!signature_ok("other", b"{}", &sig));
        assert!(!signature_ok("secret", b"{ }", &sig));
        assert!(!signature_ok("secret", b"{}", "not-hex"));
    }
}
