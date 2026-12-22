//! Merchant portal: server-rendered HTML (askama escapes everything), no JavaScript needed.
//! Login is the merchant's API key, kept in an HttpOnly cookie.

use crate::{AppError, sha256_hex};
use askama::Template;
use axum::{
    Form, Router,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
};
use chrono::{DateTime, Duration, NaiveDate, Utc};
use serde::Deserialize;
use sqlx::PgPool;
use uuid::Uuid;

pub fn routes() -> Router<PgPool> {
    Router::new()
        .route("/", get(|| async { Redirect::to("/payments") }))
        .route("/login", get(login_page).post(login))
        .route("/logout", post(logout))
        .route("/payments", get(payments))
        .route("/payments.csv", get(payments_csv))
        .route("/charges", get(charges))
        .route("/devices", get(devices))
        .route("/devices/new", post(new_device))
        .route("/devices/{id}/revoke", post(revoke_device))
        .route("/pay/{id}", get(pay_page).post(pay_set_number))
}

const COOKIE: &str = "recebi_key";
const PROVIDERS: [(&str, &str); 3] = [("mpesa", "M-Pesa"), ("emola", "e-Mola"), ("mkesh", "mKesh")];

// ---------- auth ----------

async fn portal_merchant(db: &PgPool, h: &HeaderMap) -> Result<Option<Uuid>, AppError> {
    let Some(key) = cookie(h, COOKIE) else { return Ok(None) };
    Ok(sqlx::query_scalar("SELECT id FROM merchants WHERE api_key_hash = $1")
        .bind(sha256_hex(&key))
        .fetch_optional(db)
        .await?)
}

fn cookie(h: &HeaderMap, name: &str) -> Option<String> {
    h.get_all(header::COOKIE).iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(';')).find_map(|c| {
        let (k, v) = c.trim().split_once('=')?;
        (k == name).then(|| v.to_string())
    })
}

/// Logged-in merchant or a redirect to the login page.
macro_rules! merchant_or_login {
    ($db:expr, $h:expr) => {
        match portal_merchant(&$db, &$h).await? {
            Some(m) => m,
            None => return Ok(Redirect::to("/login").into_response()),
        }
    };
}

#[derive(Template)]
#[template(path = "login.html")]
struct LoginPage {
    error: bool,
}

async fn login_page() -> Result<Response, AppError> {
    render(LoginPage { error: false })
}

#[derive(Deserialize)]
struct LoginForm {
    key: String,
}

async fn login(State(db): State<PgPool>, Form(f): Form<LoginForm>) -> Result<Response, AppError> {
    let key = f.key.trim();
    let ok = key.chars().all(|c| c.is_ascii_hexdigit()) // also keeps the cookie value safe
        && sqlx::query_scalar::<_, i32>("SELECT 1 FROM merchants WHERE api_key_hash = $1")
            .bind(sha256_hex(key))
            .fetch_optional(&db)
            .await?
            .is_some();
    if !ok {
        return render(LoginPage { error: true });
    }
    // Secure: only sent over HTTPS. Browsers also treat http://localhost and 127.0.0.1 as secure, so local
    // development still works (Chrome, Firefox; Safari may need HTTPS).
    let set = format!("{COOKIE}={key}; HttpOnly; Secure; SameSite=Strict; Path=/; Max-Age=2592000");
    Ok(([(header::SET_COOKIE, set)], Redirect::to("/payments")).into_response())
}

async fn logout() -> Response {
    let clear = format!("{COOKIE}=; HttpOnly; Secure; SameSite=Strict; Path=/; Max-Age=0");
    ([(header::SET_COOKIE, clear)], Redirect::to("/login")).into_response()
}

// ---------- payments ----------

#[derive(Deserialize)]
struct PaymentsQuery {
    date: Option<String>,
    provider: Option<String>,
    q: Option<String>,
}

impl PaymentsQuery {
    fn parts(&self) -> (NaiveDate, String, String) {
        (day(&self.date), self.provider.clone().unwrap_or_default(), self.q.clone().unwrap_or_default().trim().to_string())
    }
}

/// Shared by the table, the totals and the CSV, so they always agree. $1 merchant, $2 day, $3 provider, $4 search.
/// `charges.sms_id` is unique, so the LEFT JOIN never duplicates an SMS.
const PAYMENTS_FROM: &str = "
    FROM sms s
    JOIN accounts a ON a.id = s.account_id
    JOIN devices d ON d.id = s.device_id
    LEFT JOIN charges c ON c.sms_id = s.id
    WHERE a.merchant_id = $1
      AND (s.sms_time AT TIME ZONE 'Africa/Maputo')::date = $2
      AND ($3 = '' OR a.provider = $3)
      AND ($4 = '' OR s.payer_number ILIKE '%' || $4 || '%' OR s.payer_name ILIKE '%' || $4 || '%' OR s.tx_id ILIKE '%' || $4 || '%')";

#[derive(sqlx::FromRow)]
struct PaymentDb {
    time: String,
    provider: String,
    account: String,
    amount: i64,
    payer_number: Option<String>,
    payer_name: Option<String>,
    tx_id: String,
    kind: String,
    used: bool,
    note: Option<String>,
    charged: bool,
    reference: Option<String>,
    device: String,
}

async fn payment_rows(db: &PgPool, m: Uuid, q: &PaymentsQuery, limit: i64) -> Result<Vec<PaymentDb>, sqlx::Error> {
    let (date, provider, search) = q.parts();
    sqlx::query_as(&format!(
        "SELECT to_char(s.sms_time AT TIME ZONE 'Africa/Maputo', 'HH24:MI') AS time, a.provider, a.number AS account,
                s.amount, s.payer_number, s.payer_name, s.tx_id, s.kind, s.used_at IS NOT NULL AS used, s.note,
                c.id IS NOT NULL AS charged, c.reference, d.name AS device
         {PAYMENTS_FROM}
         ORDER BY s.sms_time DESC LIMIT $5"
    ))
    .bind(m)
    .bind(date)
    .bind(&provider)
    .bind(&search)
    .bind(limit)
    .fetch_all(db)
    .await
}

struct PaymentRow {
    time: String,
    provider: &'static str,
    account: String,
    amount: String,
    reversal: bool,
    who: String,
    payer_number: String,
    tx_id: String,
    status: String,
    status_class: &'static str,
    note: String,
    device: String,
}

impl From<PaymentDb> for PaymentRow {
    fn from(p: PaymentDb) -> Self {
        let (status, status_class) = match (p.kind.as_str(), p.used, p.charged) {
            ("reversal", ..) => ("Reversão".into(), "bad"),
            ("other", ..) => ("Outro".into(), "warn"),
            (_, true, _) => ("Usado".into(), "ok"),
            (_, _, true) => (format!("Cobrança {}", p.reference.unwrap_or_default()).trim().to_string(), "ok"),
            _ => ("Por associar".into(), "warn"),
        };
        let payer_number = p.payer_number.unwrap_or_default();
        PaymentRow {
            time: p.time,
            provider: provider_label(&p.provider),
            account: p.account,
            amount: money(p.amount),
            reversal: p.kind == "reversal",
            who: p.payer_name.filter(|n| !n.is_empty()).unwrap_or_else(|| payer_number.clone()),
            payer_number,
            tx_id: p.tx_id,
            status,
            status_class,
            note: p.note.unwrap_or_default(),
            device: p.device,
        }
    }
}

struct Total {
    provider: &'static str,
    amount: String,
}

struct Balance {
    account: String,
    received: String,
    first: String,
    last: String,
}

#[derive(Template)]
#[template(path = "payments.html")]
struct PaymentsPage {
    active: &'static str,
    date: String,
    day_label: String,
    q: String,
    total: String,
    count: i64,
    totals: Vec<Total>,
    unmatched: i64,
    balances: Vec<Balance>,
    rows: Vec<PaymentRow>,
}

async fn payments(State(db): State<PgPool>, h: HeaderMap, Query(q): Query<PaymentsQuery>) -> Result<Response, AppError> {
    let m = merchant_or_login!(db, h);
    let (date, provider, search) = q.parts();

    // ponytail: the table shows the latest 1000 of the day; totals and CSV always cover all of them.
    let rows = payment_rows(&db, m, &q, 1000).await?;

    let totals: Vec<(String, i64, i64, i64)> = sqlx::query_as(&format!(
        "SELECT a.provider, count(*), COALESCE(sum(s.amount), 0)::bigint,
                count(*) FILTER (WHERE c.id IS NULL AND s.used_at IS NULL)
         {PAYMENTS_FROM} AND s.kind = 'received'
         GROUP BY a.provider ORDER BY a.provider"
    ))
    .bind(m)
    .bind(date)
    .bind(&provider)
    .bind(&search)
    .fetch_all(&db)
    .await?;

    let balances: Vec<(String, String, i64, Option<i64>, Option<i64>)> = sqlx::query_as(&format!(
        "SELECT a.provider, a.number,
                COALESCE(sum(s.amount) FILTER (WHERE s.kind = 'received'), 0)::bigint,
                (array_agg(s.balance ORDER BY s.sms_time) FILTER (WHERE s.balance IS NOT NULL))[1],
                (array_agg(s.balance ORDER BY s.sms_time DESC) FILTER (WHERE s.balance IS NOT NULL))[1]
         {PAYMENTS_FROM}
         GROUP BY a.id, a.provider, a.number ORDER BY a.provider, a.number"
    ))
    .bind(m)
    .bind(date)
    .bind(&provider)
    .bind(&search)
    .fetch_all(&db)
    .await?;

    render(PaymentsPage {
        active: "payments",
        date: date.to_string(),
        day_label: if date == day(&None) { "Recebido hoje".into() } else { format!("Recebido em {}", date.format("%d/%m/%Y")) },
        q: search,
        total: money(totals.iter().map(|t| t.2).sum()),
        count: totals.iter().map(|t| t.1).sum(),
        unmatched: totals.iter().map(|t| t.3).sum(),
        totals: totals.iter().map(|t| Total { provider: provider_label(&t.0), amount: money(t.2) }).collect(),
        balances: balances
            .into_iter()
            .map(|(p, n, r, f, l)| Balance {
                account: format!("{} · {n}", provider_label(&p)),
                received: money(r),
                first: f.map(money).unwrap_or_else(|| "—".into()),
                last: l.map(money).unwrap_or_else(|| "—".into()),
            })
            .collect(),
        rows: rows.into_iter().map(PaymentRow::from).collect(),
    })
}

/// Semicolon-separated with decimal commas and a UTF-8 BOM: opens correctly in Excel with Portuguese settings.
async fn payments_csv(State(db): State<PgPool>, h: HeaderMap, Query(q): Query<PaymentsQuery>) -> Result<Response, AppError> {
    let m = merchant_or_login!(db, h);
    let mut out = String::from("\u{feff}data;hora;operadora;conta;valor;pagador;nome;id;tipo;usado;nota;referencia;dispositivo\r\n");
    let date = q.parts().0.to_string();
    for p in payment_rows(&db, m, &q, i64::MAX).await? {
        let fields = [
            date.clone(),
            p.time,
            provider_label(&p.provider).into(),
            p.account,
            decimal(p.amount),
            p.payer_number.unwrap_or_default(),
            p.payer_name.unwrap_or_default(),
            p.tx_id,
            match p.kind.as_str() {
                "received" => "Recebido",
                "reversal" => "Reversão",
                _ => "Outro",
            }
            .into(),
            if p.used { "sim" } else { "não" }.into(),
            p.note.unwrap_or_default(),
            p.reference.unwrap_or_default(),
            p.device,
        ];
        out += &fields.iter().map(|f| csv_field(f)).collect::<Vec<_>>().join(";");
        out += "\r\n";
    }
    let disposition = format!("attachment; filename=\"recebi-{date}.csv\"");
    Ok(([(header::CONTENT_TYPE, "text/csv; charset=utf-8".to_string()), (header::CONTENT_DISPOSITION, disposition)], out).into_response())
}

// ---------- charges ----------

#[derive(Deserialize)]
struct ChargesQuery {
    date: Option<String>,
    status: Option<String>,
}

#[derive(sqlx::FromRow)]
struct ChargeDb {
    time: String,
    expires: String,
    reference: Option<String>,
    amount: i64,
    payer_number: String,
    provider: String,
    account: String,
    status: String,
    tx_id: Option<String>,
}

struct ChargeRow {
    time: String,
    expires: String,
    reference: String,
    amount: String,
    payer_number: String,
    provider: &'static str,
    account: String,
    status: &'static str,
    status_class: &'static str,
    tx_id: String,
}

const STATUSES: [(&str, &str); 4] = [("pending", "Pendente"), ("paid", "Pago"), ("paid_late", "Pago com atraso"), ("expired", "Expirado")];

#[derive(Template)]
#[template(path = "charges.html")]
struct ChargesPage {
    active: &'static str,
    date: String,
    status: String,
    statuses: [(&'static str, &'static str); 4],
    rows: Vec<ChargeRow>,
}

async fn charges(State(db): State<PgPool>, h: HeaderMap, Query(q): Query<ChargesQuery>) -> Result<Response, AppError> {
    let m = merchant_or_login!(db, h);
    let date = day(&q.date);
    let status = q.status.unwrap_or_default();
    let rows: Vec<ChargeDb> = sqlx::query_as(
        "SELECT to_char(c.created_at AT TIME ZONE 'Africa/Maputo', 'HH24:MI') AS time,
                to_char(c.expires_at AT TIME ZONE 'Africa/Maputo', 'HH24:MI') AS expires,
                c.reference, c.amount, COALESCE(c.payer_number, '') AS payer_number, a.provider, a.number AS account, x.status, s.tx_id
         FROM charges c
         JOIN accounts a ON a.id = c.account_id
         LEFT JOIN sms s ON s.id = c.sms_id
         CROSS JOIN LATERAL (SELECT CASE WHEN c.status = 'pending' AND c.expires_at < now() THEN 'expired' ELSE c.status END AS status) x
         WHERE a.merchant_id = $1 AND (c.created_at AT TIME ZONE 'Africa/Maputo')::date = $2 AND ($3 = '' OR x.status = $3)
         ORDER BY c.created_at DESC LIMIT 1000",
    )
    .bind(m)
    .bind(date)
    .bind(&status)
    .fetch_all(&db)
    .await?;

    render(ChargesPage {
        active: "charges",
        date: date.to_string(),
        status,
        statuses: STATUSES,
        rows: rows
            .into_iter()
            .map(|c| {
                let label = STATUSES.iter().find(|s| s.0 == c.status).map_or("?", |s| s.1);
                let class = match c.status.as_str() {
                    "paid" => "ok",
                    "paid_late" | "pending" => "warn",
                    _ => "bad",
                };
                ChargeRow {
                    time: c.time,
                    expires: c.expires,
                    reference: c.reference.unwrap_or_default(),
                    amount: money(c.amount),
                    payer_number: c.payer_number,
                    provider: provider_label(&c.provider),
                    account: c.account,
                    status: label,
                    status_class: class,
                    tx_id: c.tx_id.unwrap_or_default(),
                }
            })
            .collect(),
    })
}

// ---------- devices ----------

struct DeviceRow {
    id: Uuid,
    name: String,
    revoked: bool,
    last_sync: String,
    sync_class: &'static str,
}

struct AccountRow {
    account: String,
    device: String,
    last_sync: String,
    sync_class: &'static str,
}

struct Created {
    id: Uuid,
    name: String,
    secret: String,
}

#[derive(Template)]
#[template(path = "devices.html")]
struct DevicesPage {
    active: &'static str,
    created: Option<Created>,
    devices: Vec<DeviceRow>,
    accounts: Vec<AccountRow>,
}

async fn devices_page(db: &PgPool, m: Uuid, created: Option<Created>) -> Result<Response, AppError> {
    let devices: Vec<(Uuid, String, bool, Option<DateTime<Utc>>)> =
        sqlx::query_as("SELECT id, name, revoked, last_sync_at FROM devices WHERE merchant_id = $1 ORDER BY name")
            .bind(m)
            .fetch_all(db)
            .await?;
    // Which phone last reported each account, and when it last synced.
    let accounts: Vec<(String, String, Option<String>, Option<DateTime<Utc>>)> = sqlx::query_as(
        "SELECT a.provider, a.number, d.name, d.last_sync_at
         FROM accounts a
         LEFT JOIN LATERAL (SELECT device_id FROM sms WHERE account_id = a.id ORDER BY received_at DESC LIMIT 1) s ON true
         LEFT JOIN devices d ON d.id = s.device_id
         WHERE a.merchant_id = $1 ORDER BY a.provider, a.number",
    )
    .bind(m)
    .fetch_all(db)
    .await?;

    render(DevicesPage {
        active: "devices",
        created,
        devices: devices
            .into_iter()
            .map(|(id, name, revoked, last)| {
                let (last_sync, sync_class) = ago(last, Utc::now());
                DeviceRow { id, name, revoked, last_sync, sync_class }
            })
            .collect(),
        accounts: accounts
            .into_iter()
            .map(|(p, n, d, last)| {
                let (last_sync, sync_class) = ago(last, Utc::now());
                AccountRow { account: format!("{} · {n}", provider_label(&p)), device: d.unwrap_or_else(|| "—".into()), last_sync, sync_class }
            })
            .collect(),
    })
}

async fn devices(State(db): State<PgPool>, h: HeaderMap) -> Result<Response, AppError> {
    let m = merchant_or_login!(db, h);
    devices_page(&db, m, None).await
}

#[derive(Deserialize)]
struct NewDeviceForm {
    name: String,
}

/// Rendered directly (no redirect) so the secret is shown exactly once.
async fn new_device(State(db): State<PgPool>, h: HeaderMap, Form(f): Form<NewDeviceForm>) -> Result<Response, AppError> {
    let m = merchant_or_login!(db, h);
    let name = f.name.trim().to_string();
    if name.is_empty() {
        return Err(AppError(StatusCode::BAD_REQUEST, "name is required".into()));
    }
    let secret = crate::random_hex();
    let id: Uuid = sqlx::query_scalar("INSERT INTO devices (merchant_id, name, secret) VALUES ($1, $2, $3) RETURNING id")
        .bind(m)
        .bind(&name)
        .bind(&secret)
        .fetch_one(&db)
        .await?;
    devices_page(&db, m, Some(Created { id, name, secret })).await
}

async fn revoke_device(State(db): State<PgPool>, h: HeaderMap, Path(id): Path<Uuid>) -> Result<Response, AppError> {
    let m = merchant_or_login!(db, h);
    sqlx::query("UPDATE devices SET revoked = true WHERE id = $1 AND merchant_id = $2").bind(id).bind(m).execute(&db).await?;
    Ok(Redirect::to("/devices").into_response())
}

// ---------- checkout (public: the shop's customer, no login) ----------
// The charge id (a random UUID) is the only key: whoever has the link can see the amount and
// the merchant's number, which is what they need to pay.

#[derive(sqlx::FromRow)]
struct PayDb {
    merchant: String,
    provider: String,
    account: String,
    amount: i64,
    payer_number: Option<String>,
    status: String,
    expires: String,
    tx_id: Option<String>,
    return_url: Option<String>,
}

#[derive(Template)]
#[template(path = "pay.html")]
struct PayPage {
    state: &'static str, // ask (for the number) | wait | paid | expired
    merchant: String,
    provider: &'static str,
    account: String,
    amount: String,
    payer: String,
    expires: String,
    tx_id: String,
    return_url: String,
    error: bool,
}

#[derive(Deserialize)]
struct PayQuery {
    edit: Option<String>,
}

#[derive(Deserialize)]
struct PayForm {
    payer_number: String,
}

async fn pay_page(State(db): State<PgPool>, Path(id): Path<Uuid>, Query(q): Query<PayQuery>) -> Result<Response, AppError> {
    pay_render(&db, id, q.edit.is_some(), false).await
}

async fn pay_set_number(State(db): State<PgPool>, Path(id): Path<Uuid>, Form(f): Form<PayForm>) -> Result<Response, AppError> {
    let Some(number) = mz_mobile(&f.payer_number) else { return pay_render(&db, id, true, true).await };
    // Changing it is allowed while pending: the customer may have mistyped.
    sqlx::query("UPDATE charges SET payer_number = $2 WHERE id = $1 AND status = 'pending' AND expires_at > now()")
        .bind(id)
        .bind(number)
        .execute(&db)
        .await?;
    Ok(Redirect::to(&format!("/pay/{id}")).into_response())
}

async fn pay_render(db: &PgPool, id: Uuid, edit: bool, error: bool) -> Result<Response, AppError> {
    let c: Option<PayDb> = sqlx::query_as(
        "SELECT m.name AS merchant, a.provider, a.number AS account, c.amount, c.payer_number,
                CASE WHEN c.status = 'pending' AND c.expires_at < now() THEN 'expired' ELSE c.status END AS status,
                to_char(c.expires_at AT TIME ZONE 'Africa/Maputo', 'HH24:MI') AS expires, s.tx_id, c.return_url
         FROM charges c
         JOIN accounts a ON a.id = c.account_id
         JOIN merchants m ON m.id = a.merchant_id
         LEFT JOIN sms s ON s.id = c.sms_id
         WHERE c.id = $1",
    )
    .bind(id)
    .fetch_optional(db)
    .await?;
    let Some(c) = c else { return Ok((StatusCode::NOT_FOUND, "Pedido de pagamento não encontrado.").into_response()) };
    let state = match c.status.as_str() {
        "paid" | "paid_late" => "paid",
        "expired" => "expired",
        _ if edit || error || c.payer_number.is_none() => "ask",
        _ => "wait",
    };
    render(PayPage {
        state,
        merchant: c.merchant,
        provider: provider_label(&c.provider),
        account: phone(&c.account),
        amount: money(c.amount),
        payer: c.payer_number.as_deref().map(phone).unwrap_or_default(),
        expires: c.expires,
        tx_id: c.tx_id.unwrap_or_default(),
        return_url: c.return_url.unwrap_or_default(),
        error,
    })
}

/// "84 123 4567", "+258 84 123 4567" → "841234567". None unless it is a Mozambican mobile number.
fn mz_mobile(s: &str) -> Option<String> {
    let d: String = s.chars().filter(char::is_ascii_digit).collect();
    let d = d.strip_prefix("258").filter(|r| r.len() == 9).unwrap_or(&d);
    (d.len() == 9 && d.starts_with('8')).then(|| d.to_string())
}

/// "841234567" → "84 123 4567".
fn phone(n: &str) -> String {
    if n.len() == 9 && n.chars().all(|c| c.is_ascii_digit()) {
        format!("{} {} {}", &n[..2], &n[2..5], &n[5..])
    } else {
        n.to_string()
    }
}

// ---------- helpers ----------

fn render(t: impl Template) -> Result<Response, AppError> {
    let html = t.render().map_err(|e| AppError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Html(html).into_response())
}

/// Requested day, or today in Mozambique (UTC+2 all year, no daylight saving).
fn day(s: &Option<String>) -> NaiveDate {
    s.as_deref()
        .and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok())
        .unwrap_or_else(|| (Utc::now() + Duration::hours(2)).date_naive())
}

fn provider_label(id: &str) -> &'static str {
    PROVIDERS.iter().find(|p| p.0 == id).map_or("?", |p| p.1)
}

/// 150003 → "1.500,03 MT".
fn money(cents: i64) -> String {
    format!("{} MT", decimal(cents))
}

/// 150003 → "1.500,03".
fn decimal(cents: i64) -> String {
    let whole = (cents.abs() / 100).to_string();
    let mut grouped = String::new();
    for (i, ch) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i) % 3 == 0 {
            grouped.push('.');
        }
        grouped.push(ch);
    }
    format!("{}{grouped},{:02}", if cents < 0 { "-" } else { "" }, cents.abs() % 100)
}

/// Quotes every field and defuses spreadsheet formulas: payer names come from SMS text, which anyone can send.
fn csv_field(s: &str) -> String {
    let s = if s.starts_with(['=', '+', '-', '@', '\t', '\r']) { format!("'{s}") } else { s.to_string() };
    format!("\"{}\"", s.replace('"', "\"\""))
}

/// Last sync as text plus a badge class: red after an hour without news.
fn ago(t: Option<DateTime<Utc>>, now: DateTime<Utc>) -> (String, &'static str) {
    let Some(t) = t else { return ("Nunca".into(), "bad") };
    let min = (now - t).num_minutes().max(0);
    let text = match min {
        0 => "Agora".to_string(),
        1..=59 => format!("Há {min} min"),
        60..=1439 => format!("Há {} h", min / 60),
        1440..=2879 => "Há 1 dia".into(),
        _ => format!("Há {} dias", min / 1440),
    };
    (text, if min < 60 { "ok" } else { "bad" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mozambican_mobile() {
        assert_eq!(mz_mobile("84 123 4567").as_deref(), Some("841234567"));
        assert_eq!(mz_mobile("+258 84 123 4567").as_deref(), Some("841234567"));
        assert_eq!(mz_mobile("258841234567").as_deref(), Some("841234567"));
        assert_eq!(mz_mobile("21 123 456"), None); // landline
        assert_eq!(mz_mobile("8412345"), None);
        assert_eq!(mz_mobile("1234841234567"), None);
        assert_eq!(phone("841234567"), "84 123 4567");
    }

    #[test]
    fn money_format() {
        assert_eq!(money(150003), "1.500,03 MT");
        assert_eq!(money(5), "0,05 MT");
        assert_eq!(money(100000000), "1.000.000,00 MT");
        assert_eq!(decimal(-2050), "-20,50");
    }

    #[test]
    fn csv_is_safe() {
        assert_eq!(csv_field("Ana \"Zé\""), "\"Ana \"\"Zé\"\"\"");
        assert_eq!(csv_field("=HYPERLINK(\"x\")"), "\"'=HYPERLINK(\"\"x\"\")\"");
        assert_eq!(csv_field("a;b"), "\"a;b\"");
    }

    #[test]
    fn cookie_parsing() {
        let mut h = HeaderMap::new();
        h.insert(header::COOKIE, "a=1; recebi_key=abc; b=2".parse().unwrap());
        assert_eq!(cookie(&h, COOKIE).as_deref(), Some("abc"));
        assert_eq!(cookie(&h, "zzz"), None);
    }

    #[test]
    fn ago_badges() {
        let now = Utc::now();
        assert_eq!(ago(None, now), ("Nunca".into(), "bad"));
        assert_eq!(ago(Some(now - Duration::minutes(5)), now), ("Há 5 min".into(), "ok"));
        assert_eq!(ago(Some(now - Duration::hours(3)), now), ("Há 3 h".into(), "bad"));
    }
}
