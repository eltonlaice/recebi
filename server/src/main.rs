//! Recebi — servidor. Recebe SMS de pagamento dos telemóveis e associa-os a cobranças.
//! Valores sempre em centavos (i64).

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

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let db = PgPool::connect(&std::env::var("DATABASE_URL")?).await?;
    sqlx::migrate!().run(&db).await?;

    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("novo-comerciante") {
        let nome = args.get(2).ok_or("uso: recebi novo-comerciante <nome>")?;
        let key = random_hex();
        sqlx::query("INSERT INTO comerciantes (nome, api_key_hash) VALUES ($1, $2)")
            .bind(nome)
            .bind(sha256_hex(&key))
            .execute(&db)
            .await?;
        println!("{key}");
        eprintln!("API key acima: guarda-a, não volta a ser mostrada.");
        return Ok(());
    }

    let app = Router::new()
        .route("/devices", post(novo_dispositivo))
        .route("/sync", post(sync))
        .route("/charges", post(nova_cobranca))
        .route("/charges/{id}", get(ver_cobranca))
        .with_state(db);
    let addr = std::env::var("BIND").unwrap_or_else(|_| "0.0.0.0:8080".into());
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    eprintln!("recebi a ouvir em {addr}");
    axum::serve(listener, app).await?;
    Ok(())
}

// ---------- erros ----------

struct AppError(StatusCode, String);

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "erro": self.1 }))).into_response()
    }
}

impl From<sqlx::Error> for AppError {
    fn from(e: sqlx::Error) -> Self {
        AppError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
    }
}

fn unauthorized() -> AppError {
    AppError(StatusCode::UNAUTHORIZED, "não autorizado".into())
}

// ---------- auth ----------

/// Loja/portal: `Authorization: Bearer <api key>`.
async fn comerciante(db: &PgPool, h: &HeaderMap) -> Result<Uuid, AppError> {
    let key = h
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .ok_or_else(unauthorized)?;
    sqlx::query_scalar("SELECT id FROM comerciantes WHERE api_key_hash = $1")
        .bind(sha256_hex(key))
        .fetch_optional(db)
        .await?
        .ok_or_else(unauthorized)
}

/// Telemóvel: `X-Signature` = hex(HMAC-SHA256(segredo, corpo)).
fn assinatura_ok(segredo: &str, corpo: &[u8], sig_hex: &str) -> bool {
    let Ok(sig) = hex::decode(sig_hex) else { return false };
    let mut mac = Hmac::<Sha256>::new_from_slice(segredo.as_bytes()).expect("HMAC aceita qualquer chave");
    mac.update(corpo);
    mac.verify_slice(&sig).is_ok() // comparação em tempo constante
}

fn sha256_hex(s: &str) -> String {
    hex::encode(Sha256::digest(s.as_bytes()))
}

fn random_hex() -> String {
    hex::encode(rand::random::<[u8; 32]>())
}

/// "+258 84 123 4567", "258841234567" e "841234567" são o mesmo número.
fn normalizar_numero(n: &str) -> String {
    let d: String = n.chars().filter(char::is_ascii_digit).collect();
    d[d.len().saturating_sub(9)..].to_string()
}

// ---------- dispositivos ----------

#[derive(Deserialize)]
struct NovoDispositivo {
    nome: String,
}

/// Regista um telemóvel. O segredo devolvido vai para a app (mais tarde via QR no portal).
async fn novo_dispositivo(State(db): State<PgPool>, h: HeaderMap, Json(b): Json<NovoDispositivo>) -> Result<Json<Value>, AppError> {
    let com = comerciante(&db, &h).await?;
    let segredo = random_hex();
    let id: Uuid = sqlx::query_scalar("INSERT INTO dispositivos (comerciante_id, nome, segredo) VALUES ($1, $2, $3) RETURNING id")
        .bind(com)
        .bind(&b.nome)
        .bind(&segredo)
        .fetch_one(&db)
        .await?;
    Ok(Json(json!({ "id": id, "segredo": segredo })))
}

// ---------- sync ----------

#[derive(Deserialize)]
struct SyncReq {
    items: Vec<SmsItem>,
}

#[derive(Deserialize)]
struct SmsItem {
    seq: i64,
    slot: Option<i32>,
    operadora: String, // mpesa | emola | mkesh
    conta: String,     // número que recebeu (confirmado pelo comerciante no slot)
    tx_id: String,
    tipo: String, // recebido | reversao | outro
    valor: i64,
    numero_pagador: Option<String>,
    nome_pagador: Option<String>,
    saldo: Option<i64>,
    sms_time: DateTime<Utc>,
    texto: String,
    usado_em: Option<DateTime<Utc>>,
    nota: Option<String>,
}

/// Recebe um lote de SMS. Idempotente: reenviar o mesmo SMS só atualiza `usado_em`/`nota`.
/// Responde com os `seq` aceites (a app marca-os como enviados) e os rejeitados (não reenviar).
async fn sync(State(db): State<PgPool>, h: HeaderMap, corpo: Bytes) -> Result<Json<Value>, AppError> {
    let header = |k| h.get(k).and_then(|v| v.to_str().ok());
    let dev: Uuid = header("x-device-id").and_then(|v| v.parse().ok()).ok_or_else(unauthorized)?;
    let (com, segredo): (Uuid, String) =
        sqlx::query_as("SELECT comerciante_id, segredo FROM dispositivos WHERE id = $1 AND NOT revogado")
            .bind(dev)
            .fetch_optional(&db)
            .await?
            .ok_or_else(unauthorized)?;
    if !assinatura_ok(&segredo, &corpo, header("x-signature").unwrap_or("")) {
        return Err(unauthorized());
    }
    let req: SyncReq = serde_json::from_slice(&corpo).map_err(|e| AppError(StatusCode::BAD_REQUEST, e.to_string()))?;

    let (mut acked, mut rejeitados) = (vec![], vec![]);
    for it in &req.items {
        let mut tx = db.begin().await?;
        match guardar_sms(&mut tx, com, dev, it).await {
            Ok(()) => {
                tx.commit().await?;
                acked.push(it.seq);
            }
            // Dado inválido (operadora desconhecida, seq repetido...): reenviar não ajuda.
            Err(sqlx::Error::Database(e)) => rejeitados.push(json!({ "seq": it.seq, "erro": e.message() })),
            Err(e) => return Err(e.into()),
        }
    }
    sqlx::query("UPDATE dispositivos SET ultimo_sync = now() WHERE id = $1").bind(dev).execute(&db).await?;
    Ok(Json(json!({ "acked": acked, "rejeitados": rejeitados })))
}

async fn guardar_sms(tx: &mut PgConnection, com: Uuid, dev: Uuid, it: &SmsItem) -> Result<(), sqlx::Error> {
    let conta = conta_id(tx, com, &it.operadora, &it.conta).await?;
    let pagador = it.numero_pagador.as_deref().map(normalizar_numero);
    let (sms_id, novo): (Uuid, bool) = sqlx::query_as(
        "INSERT INTO sms (conta_id, dispositivo_id, seq, slot, tx_id, tipo, valor, numero_pagador,
                          nome_pagador, saldo, sms_time, texto, usado_em, nota)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)
         ON CONFLICT (conta_id, tx_id) DO UPDATE SET
             usado_em = COALESCE(sms.usado_em, EXCLUDED.usado_em),
             nota     = COALESCE(EXCLUDED.nota, sms.nota)
         RETURNING id, (xmax = 0)", // xmax = 0 → linha nova, não atualização
    )
    .bind(conta)
    .bind(dev)
    .bind(it.seq)
    .bind(it.slot)
    .bind(&it.tx_id)
    .bind(&it.tipo)
    .bind(it.valor)
    .bind(&pagador)
    .bind(&it.nome_pagador)
    .bind(it.saldo)
    .bind(it.sms_time)
    .bind(&it.texto)
    .bind(it.usado_em)
    .bind(&it.nota)
    .fetch_one(&mut *tx)
    .await?;

    // ponytail: reversões só ficam guardadas; anular o pagamento original quando houver exemplos reais do SMS.
    if novo && it.tipo == "recebido" && pagador.is_some() {
        associar(tx, sms_id, conta, it.valor, pagador.as_deref().unwrap(), it.sms_time).await?;
    }
    Ok(())
}

/// Associa o SMS à cobrança pendente com a mesma conta, valor e pagador.
/// Prefere cobranças ainda válidas à hora do SMS; entre essas, a mais antiga.
/// Uma cobrança expirada só é aceite até 24h depois (fica `pago_atrasado`), para que o
/// pagamento de hoje de um cliente habitual não vá pagar a cobrança abandonada de ontem.
async fn associar(tx: &mut PgConnection, sms_id: Uuid, conta: Uuid, valor: i64, pagador: &str, sms_time: DateTime<Utc>) -> Result<(), sqlx::Error> {
    // ponytail: 5 min de tolerância para relógios desacertados; afinar com dados reais.
    sqlx::query(
        "UPDATE charges SET sms_id = $1,
             estado = CASE WHEN $5 <= expira_em THEN 'pago' ELSE 'pago_atrasado' END
         WHERE id = (
             SELECT id FROM charges
             WHERE conta_id = $2 AND valor = $3 AND numero_pagador = $4 AND estado = 'pendente'
               AND criado_em - interval '5 minutes' <= $5
               AND $5 <= expira_em + interval '24 hours'
             ORDER BY ($5 > expira_em), criado_em
             LIMIT 1
             FOR UPDATE SKIP LOCKED)",
    )
    .bind(sms_id)
    .bind(conta)
    .bind(valor)
    .bind(pagador)
    .bind(sms_time)
    .execute(tx)
    .await?;
    Ok(())
}

/// Contas são criadas no primeiro uso (sync ou cobrança): nada a configurar antes.
async fn conta_id(db: &mut PgConnection, com: Uuid, operadora: &str, numero: &str) -> Result<Uuid, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO contas (comerciante_id, operadora, numero) VALUES ($1, $2, $3)
         ON CONFLICT (comerciante_id, operadora, numero) DO UPDATE SET numero = EXCLUDED.numero
         RETURNING id",
    )
    .bind(com)
    .bind(operadora)
    .bind(normalizar_numero(numero))
    .fetch_one(db)
    .await
}

// ---------- cobranças ----------

#[derive(Deserialize)]
struct NovaCobranca {
    operadora: String,
    conta: String,
    valor: i64,
    numero_pagador: String,
    referencia: Option<String>,
    expira_min: Option<i64>,
}

#[derive(Serialize, sqlx::FromRow)]
struct Cobranca {
    id: Uuid,
    operadora: String,
    conta: String,
    valor: i64,
    numero_pagador: String,
    referencia: Option<String>,
    estado: String, // pendente | pago | pago_atrasado | expirado
    criado_em: DateTime<Utc>,
    expira_em: DateTime<Utc>,
    tx_id: Option<String>,
}

async fn nova_cobranca(State(db): State<PgPool>, h: HeaderMap, Json(b): Json<NovaCobranca>) -> Result<Json<Cobranca>, AppError> {
    let com = comerciante(&db, &h).await?;
    if b.valor <= 0 {
        return Err(AppError(StatusCode::BAD_REQUEST, "valor deve ser positivo (centavos)".into()));
    }
    let expira = Utc::now() + Duration::minutes(b.expira_min.unwrap_or(15));
    let mut tx = db.begin().await?;
    let conta = conta_id(&mut tx, com, &b.operadora, &b.conta)
        .await
        .map_err(|e| AppError(StatusCode::BAD_REQUEST, e.to_string()))?;
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO charges (conta_id, valor, numero_pagador, referencia, expira_em) VALUES ($1, $2, $3, $4, $5) RETURNING id",
    )
    .bind(conta)
    .bind(b.valor)
    .bind(normalizar_numero(&b.numero_pagador))
    .bind(&b.referencia)
    .bind(expira)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    buscar_cobranca(&db, com, id).await.map(Json)
}

/// A loja consulta até `estado` deixar de ser `pendente`.
async fn ver_cobranca(State(db): State<PgPool>, h: HeaderMap, Path(id): Path<Uuid>) -> Result<Json<Cobranca>, AppError> {
    let com = comerciante(&db, &h).await?;
    buscar_cobranca(&db, com, id).await.map(Json)
}

async fn buscar_cobranca(db: &PgPool, com: Uuid, id: Uuid) -> Result<Cobranca, AppError> {
    sqlx::query_as(
        "SELECT c.id, a.operadora, a.numero AS conta, c.valor, c.numero_pagador, c.referencia,
                CASE WHEN c.estado = 'pendente' AND c.expira_em < now() THEN 'expirado' ELSE c.estado END AS estado,
                c.criado_em, c.expira_em, s.tx_id
         FROM charges c
         JOIN contas a ON a.id = c.conta_id
         LEFT JOIN sms s ON s.id = c.sms_id
         WHERE c.id = $1 AND a.comerciante_id = $2",
    )
    .bind(id)
    .bind(com)
    .fetch_optional(db)
    .await?
    .ok_or_else(|| AppError(StatusCode::NOT_FOUND, "cobrança não encontrada".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numeros_equivalentes() {
        assert_eq!(normalizar_numero("+258 84 123 4567"), "841234567");
        assert_eq!(normalizar_numero("258841234567"), "841234567");
        assert_eq!(normalizar_numero("841234567"), "841234567");
        assert_eq!(normalizar_numero(""), "");
    }

    #[test]
    fn assinatura() {
        let mut mac = Hmac::<Sha256>::new_from_slice(b"segredo").unwrap();
        mac.update(b"{}");
        let sig = hex::encode(mac.finalize().into_bytes());
        assert!(assinatura_ok("segredo", b"{}", &sig));
        assert!(!assinatura_ok("outro", b"{}", &sig));
        assert!(!assinatura_ok("segredo", b"{ }", &sig));
        assert!(!assinatura_ok("segredo", b"{}", "nao-hex"));
    }
}
