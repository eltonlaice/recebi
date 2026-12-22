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

## Portal

Abre `http://localhost:8080` e entra com a API key. Tudo vem do próprio servidor, sem JavaScript nem build de frontend.
Pensado primeiro para o telemóvel: uma lista limpa, os detalhes abrem com um toque.

- **Pagamentos:** total do dia, lista de pagamentos com estado (cobrança, usado no balcão, por associar, reversão),
  pesquisa por nome, número ou ID. No fundo: fecho do dia por conta, exportar CSV (Excel) e imprimir.
- **Cobranças:** estado de cada cobrança do dia.
- **Telemóveis:** regista telemóveis (mostra o ID e o segredo uma única vez), revoga-os e alerta quando
  um telemóvel ou uma conta está sem envios há mais de uma hora.

## Instalar num servidor

Precisas de um servidor com Docker e de um domínio a apontar para ele. O Caddy obtém o certificado HTTPS sozinho.

```bash
cd deploy
cp .env.example .env              # preenche DOMAIN e POSTGRES_PASSWORD
docker compose up -d --build
docker compose exec recebi recebi new-merchant "Minha Loja"   # imprime a API key
```

O portal fica em `https://<DOMAIN>`. Usa sempre HTTPS: a sessão é um cookie com a API key.

## App Android

```bash
cd android
./gradlew testDebugUnitTest assembleDebug               # testes + APK em app/build/outputs/apk/debug/
adb install -r app/build/outputs/apk/debug/app-debug.apk
```

Para a versão a distribuir, cria `android/keystore.properties` (nunca o commits) com `storeFile`, `storePassword`,
`keyAlias` e `keyPassword`, e corre `./gradlew assembleRelease`. O APK assinado fica em `app/build/outputs/apk/release/`.

- Guarda todos os SMS de M-Pesa, e-Mola e mKesh no telemóvel e envia-os ao servidor quando há internet.
- Funciona sem servidor: o comerciante procura e marca pagamentos como usados no balcão.
- Cada SIM é associado ao seu número de carteira no ecrã de configuração.
- SMS reconhecidos: **M-Pesa, pagamento recebido**. Os outros ficam como "não reconhecidos"
  (visíveis na app, não enviados). Para adicionar um formato: `SmsParser.formats` + um teste.
- No servidor, o endereço tem de ser `https://` (o Android bloqueia `http://`, exceto no emulador).

## API

Valores em **centavos** (500,03 MT = `50003`). Números aceites em qualquer formato (`+258 84…`, `84…`).

| Método | Caminho | Auth | Para quê |
|---|---|---|---|
| `POST` | `/devices` `{name}` | `Bearer <api key>` | Regista um telemóvel; devolve `{id, secret}` |
| `POST` | `/sync` `{items:[…]}` | `X-Device-Id` + `X-Signature` | Lote de SMS do telemóvel; devolve `{acked, rejected}` |
| `POST` | `/charges` `{provider, account, amount, payer_number?, reference?, expires_in_min?, return_url?}` | `Bearer` | Cria cobrança (expira em 15 min por omissão); devolve `pay_path` |
| `GET` | `/charges/{id}` | `Bearer` | `status`: `pending`, `paid`, `paid_late`, `expired` |
| `GET` | `/pay/{id}` | público | Página de pagamento para o cliente (ver abaixo) |

`provider` é `mpesa`, `emola` ou `mkesh`; `account` é o número que recebe; `amount` em centavos.
`X-Signature` = hex(HMAC-SHA256(secret, corpo do pedido)). Exemplo de item do `/sync` em [`server/smoke.sh`](server/smoke.sh).

### Página de pagamento (checkout)

A forma mais simples de usar o Recebi numa loja online:

1. A loja cria a cobrança **sem** `payer_number` e com `return_url` (a página do pedido na loja).
2. Redireciona o cliente para `https://<DOMAIN>` + `pay_path`.
3. O cliente indica o número de onde vai pagar, vê "Envie 499,00 MT para 84 000 0001" e paga na carteira.
4. A página atualiza sozinha até mostrar "Pagamento recebido", com o botão "Voltar à loja".
5. A loja confirma com `GET /charges/{id}` antes de entregar o pedido (nunca confia só no regresso do cliente).

Se a loja já sabe o número do cliente, pode enviá-lo em `payer_number` e usar a mesma página, ou mostrar as instruções no seu próprio ecrã.

### Regras de associação

- Mesma conta, mesmo valor, mesmo número do pagador, cobrança `pending`.
- Conta a hora do SMS, não a da chegada ao servidor (o telemóvel pode estar offline horas).
- SMS depois do prazo → `paid_late` (até 24h); a loja decide.
- Um SMS paga no máximo uma cobrança; reenviar o mesmo SMS não duplica nada.

## Limitações da versão 0.1

- Só reconhece o SMS de pagamento recebido da M-Pesa. e-Mola, mKesh e reversões chegam numa próxima versão.
- Uma reversão não anula o pagamento original.
- O telemóvel liga-se escrevendo o ID e o segredo à mão (sem QR code).
- A loja consulta o estado da cobrança com `GET /charges/{id}` (sem webhook).
- O portal mostra no máximo 1000 pagamentos por dia.

## Aviso legal

O Recebi é um projeto independente e não é afiliado, patrocinado nem aprovado pela Vodacom, Movitel, Tmcel
ou Banco de Moçambique. M-Pesa, e-Mola e mKesh são marcas dos respetivos donos e são mencionadas apenas para
indicar compatibilidade. O comerciante é responsável pelos dados que trata e por cumprir as regras das
carteiras que usa.

## Licença

[AGPL-3.0](LICENSE).
