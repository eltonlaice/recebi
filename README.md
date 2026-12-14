# Recebi

*[English](README.en.md)*

Transforma um telemóvel Android num gateway de pagamentos para M-Pesa, e-Mola e mKesh.
A app lê os SMS de confirmação que o comerciante já recebe, guarda-os localmente e sincroniza-os
com o servidor quando há internet. O servidor associa cada pagamento à cobrança certa.

**O Recebi nunca toca no dinheiro**: o cliente paga diretamente para a carteira do comerciante;
o sistema apenas lê a confirmação.

## Estrutura

| Pasta | O quê |
|---|---|
| `server/` | API em Rust (axum + sqlx + Postgres) |
| `android/` | App (em breve) |

## Correr o servidor

```bash
docker compose up -d                                   # Postgres
export DATABASE_URL=postgres://recebi:recebi@localhost:5432/recebi
cd server
cargo run -- novo-comerciante "Minha Loja"             # imprime a API key
cargo run                                              # ouve em 0.0.0.0:8080 (BIND para mudar)
./smoke.sh                                             # teste ponta a ponta
```

## API

Valores em **centavos** (500,03 MT = `50003`). Números aceites em qualquer formato (`+258 84…`, `84…`).

| Método | Caminho | Auth | Para quê |
|---|---|---|---|
| `POST` | `/devices` `{nome}` | `Bearer <api key>` | Regista um telemóvel; devolve `{id, segredo}` |
| `POST` | `/sync` `{items:[…]}` | `X-Device-Id` + `X-Signature` | Lote de SMS do telemóvel; devolve `{acked, rejeitados}` |
| `POST` | `/charges` `{operadora, conta, valor, numero_pagador, referencia?, expira_min?}` | `Bearer` | Cria cobrança (expira em 15 min por omissão) |
| `GET` | `/charges/{id}` | `Bearer` | Estado: `pendente`, `pago`, `pago_atrasado`, `expirado` |

`X-Signature` = hex(HMAC-SHA256(segredo, corpo do pedido)). Exemplo de item do `/sync` em [`server/smoke.sh`](server/smoke.sh).

### Regras de associação

- Mesma conta, mesmo valor, mesmo número do pagador, cobrança `pendente`.
- Conta a hora do SMS, não a da chegada ao servidor (o telemóvel pode estar offline horas).
- SMS depois do prazo → `pago_atrasado` (até 24h); a loja decide.
- Um SMS paga no máximo uma cobrança; reenviar o mesmo SMS não duplica nada.

## Licença

[AGPL-3.0](LICENSE).
