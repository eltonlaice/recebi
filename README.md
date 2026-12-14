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
| `android/` | App Android (Kotlin + Compose), funciona offline |

## Correr o servidor

```bash
docker compose up -d                                   # Postgres
export DATABASE_URL=postgres://recebi:recebi@localhost:5432/recebi
cd server
cargo run -- new-merchant "Minha Loja"                 # imprime a API key
cargo run                                              # ouve em 0.0.0.0:8080 (BIND para mudar)
./smoke.sh                                             # teste ponta a ponta
```

## App Android

```bash
cd android
./gradlew testDebugUnitTest assembleDebug               # testes + APK em app/build/outputs/apk/debug/
adb install -r app/build/outputs/apk/debug/app-debug.apk
```

- Guarda todos os SMS de M-Pesa, e-Mola e mKesh no telemóvel e envia-os ao servidor quando há internet.
- Funciona sem servidor: o comerciante procura e marca pagamentos como usados no balcão.
- Cada SIM é associado ao seu número de carteira no ecrã de configuração.
- **Os parsers ainda estão vazios**: sem exemplos reais, todos os SMS ficam como "não reconhecidos"
  (visíveis na app, não enviados). Para adicionar um formato: `SmsParser.formats` + um teste.

## API

Valores em **centavos** (500,03 MT = `50003`). Números aceites em qualquer formato (`+258 84…`, `84…`).

| Método | Caminho | Auth | Para quê |
|---|---|---|---|
| `POST` | `/devices` `{name}` | `Bearer <api key>` | Regista um telemóvel; devolve `{id, secret}` |
| `POST` | `/sync` `{items:[…]}` | `X-Device-Id` + `X-Signature` | Lote de SMS do telemóvel; devolve `{acked, rejected}` |
| `POST` | `/charges` `{provider, account, amount, payer_number, reference?, expires_in_min?}` | `Bearer` | Cria cobrança (expira em 15 min por omissão) |
| `GET` | `/charges/{id}` | `Bearer` | `status`: `pending`, `paid`, `paid_late`, `expired` |

`provider` é `mpesa`, `emola` ou `mkesh`; `account` é o número que recebe; `amount` em centavos.
`X-Signature` = hex(HMAC-SHA256(secret, corpo do pedido)). Exemplo de item do `/sync` em [`server/smoke.sh`](server/smoke.sh).

### Regras de associação

- Mesma conta, mesmo valor, mesmo número do pagador, cobrança `pending`.
- Conta a hora do SMS, não a da chegada ao servidor (o telemóvel pode estar offline horas).
- SMS depois do prazo → `paid_late` (até 24h); a loja decide.
- Um SMS paga no máximo uma cobrança; reenviar o mesmo SMS não duplica nada.

## Licença

[AGPL-3.0](LICENSE).
