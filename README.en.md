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

Early. The server (Rust, axum, sqlx, Postgres) works: device registration, signed SMS sync,
charges and payment matching. The Android app is next.

## Quick start

```bash
docker compose up -d
export DATABASE_URL=postgres://recebi:recebi@localhost:5432/recebi
cd server
cargo run -- novo-comerciante "My Shop"   # prints the API key
cargo run                                 # listens on 0.0.0.0:8080
./smoke.sh                                # end-to-end test
```

The API is documented in [README.md](README.md#api). Field names are in Portuguese
(`valor` = amount in cents, `numero_pagador` = payer's number, `estado` = status).

## Contributing

- **Real SMS samples are the most valuable contribution.** Parsers are built from them.
  Remove real names and numbers but keep the exact format.
- Rust and Android (Kotlin) help is welcome.
- Issues and pull requests in English are fine.

## License

[AGPL-3.0](LICENSE).
