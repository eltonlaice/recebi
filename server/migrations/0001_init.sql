-- Amounts in cents (BIGINT): 500.03 MT = 50003.

CREATE TABLE merchants (
    id           UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    name         TEXT NOT NULL,
    api_key_hash TEXT NOT NULL UNIQUE,          -- sha256 hex of the API key
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- Where the customer pays: (provider, number). Created on first use.
CREATE TABLE accounts (
    id          UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    merchant_id UUID NOT NULL REFERENCES merchants(id),
    provider    TEXT NOT NULL CHECK (provider IN ('mpesa', 'emola', 'mkesh')),
    number      TEXT NOT NULL,
    UNIQUE (merchant_id, provider, number)
);

-- Phones that read the SMS. The secret signs /sync (HMAC-SHA256).
CREATE TABLE devices (
    id           UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    merchant_id  UUID NOT NULL REFERENCES merchants(id),
    name         TEXT NOT NULL,
    secret       TEXT NOT NULL,
    last_sync_at TIMESTAMPTZ,
    revoked      BOOLEAN NOT NULL DEFAULT false
);

CREATE TABLE sms (
    id           UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    account_id   UUID NOT NULL REFERENCES accounts(id),
    device_id    UUID NOT NULL REFERENCES devices(id),
    seq          BIGINT NOT NULL,                 -- per-device sequence
    slot         INT,                             -- SIM 0/1
    tx_id        TEXT NOT NULL,
    kind         TEXT NOT NULL CHECK (kind IN ('received', 'reversal', 'other')),
    amount       BIGINT NOT NULL,
    payer_number TEXT,
    payer_name   TEXT,
    balance      BIGINT,
    sms_time     TIMESTAMPTZ NOT NULL,            -- when the SMS arrived on the phone
    body         TEXT NOT NULL,
    used_at      TIMESTAMPTZ,                     -- marked at the counter
    note         TEXT,
    received_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (account_id, tx_id),
    UNIQUE (device_id, seq)
);

CREATE TABLE charges (
    id           UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    account_id   UUID NOT NULL REFERENCES accounts(id),
    amount       BIGINT NOT NULL CHECK (amount > 0),
    payer_number TEXT NOT NULL,
    reference    TEXT,                            -- the shop's order id
    status       TEXT NOT NULL DEFAULT 'pending'
                 CHECK (status IN ('pending', 'paid', 'paid_late')),
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    expires_at   TIMESTAMPTZ NOT NULL,
    sms_id       UUID UNIQUE REFERENCES sms(id)   -- one SMS pays at most one charge
);

CREATE INDEX charges_pending ON charges (account_id, amount, payer_number) WHERE status = 'pending';
