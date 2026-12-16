# Recebi

*Main documentation is in Portuguese: [README.md](README.md).*

Recebi turns an Android phone into a payment gateway for Mozambique's mobile wallets
(M-Pesa, e-Mola, mKesh). Small merchants already get an SMS confirmation for every payment;
the app reads those messages, stores them on the phone, and syncs them to a server when
internet is available. The server matches each payment to the right order, so shops can
accept wallet payments online and at the counter.

**Recebi never touches the money.** Customers pay straight into the merchant's own wallet;
the software only reads the confirmation.

## Status

Version 0.1. The server (Rust, axum, sqlx, Postgres), the merchant portal and the Android app
(Kotlin, offline-first) work end to end. Only the M-Pesa "payment received" SMS is recognised so far;
e-Mola, mKesh and reversals come next. To deploy with automatic HTTPS, see `deploy/` and
"Instalar num servidor" in [README.md](README.md#instalar-num-servidor).

## Quick start

```bash
docker compose up -d
export DATABASE_URL=postgres://recebi:recebi@localhost:5432/recebi
cd server
cargo run -- new-merchant "My Shop"       # prints the API key
cargo run                                 # listens on 0.0.0.0:8080
./smoke.sh                                # end-to-end test
```

The API is documented in [README.md](README.md#api). Amounts are in cents (500.03 MT = `50003`).

## Contributing

- **Real SMS samples are the most valuable contribution.** Parsers are built from them.
  Remove real names and numbers but keep the exact format.
- Rust and Android (Kotlin) help is welcome.
- Issues and pull requests in English are fine.

## Legal notice

Recebi is an independent project. It is not affiliated with, sponsored or endorsed by Vodacom, Movitel,
Tmcel or Banco de Moçambique. M-Pesa, e-Mola and mKesh are trademarks of their respective owners and are
mentioned only to describe compatibility. Each merchant is responsible for the data they process and for
following the rules of the wallets they use.

## License

[AGPL-3.0](LICENSE).
