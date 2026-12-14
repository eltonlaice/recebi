-- Valores em centavos (BIGINT): 500,03 MT = 50003.

CREATE TABLE comerciantes (
    id           UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    nome         TEXT NOT NULL,
    api_key_hash TEXT NOT NULL UNIQUE,          -- sha256 hex da chave da API
    criado_em    TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- Onde o cliente paga: (operadora, número). Criada automaticamente no primeiro uso.
CREATE TABLE contas (
    id             UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    comerciante_id UUID NOT NULL REFERENCES comerciantes(id),
    operadora      TEXT NOT NULL CHECK (operadora IN ('mpesa', 'emola', 'mkesh')),
    numero         TEXT NOT NULL,
    UNIQUE (comerciante_id, operadora, numero)
);

-- Telemóveis que leem os SMS. O segredo assina o /sync (HMAC-SHA256).
CREATE TABLE dispositivos (
    id             UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    comerciante_id UUID NOT NULL REFERENCES comerciantes(id),
    nome           TEXT NOT NULL,
    segredo        TEXT NOT NULL,
    ultimo_sync    TIMESTAMPTZ,
    revogado       BOOLEAN NOT NULL DEFAULT false
);

CREATE TABLE sms (
    id             UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    conta_id       UUID NOT NULL REFERENCES contas(id),
    dispositivo_id UUID NOT NULL REFERENCES dispositivos(id),
    seq            BIGINT NOT NULL,                 -- sequência por dispositivo
    slot           INT,                             -- SIM 0/1
    tx_id          TEXT NOT NULL,
    tipo           TEXT NOT NULL CHECK (tipo IN ('recebido', 'reversao', 'outro')),
    valor          BIGINT NOT NULL,
    numero_pagador TEXT,
    nome_pagador   TEXT,
    saldo          BIGINT,
    sms_time       TIMESTAMPTZ NOT NULL,            -- hora do SMS, não da chegada
    texto          TEXT NOT NULL,
    usado_em       TIMESTAMPTZ,                     -- marcado no balcão
    nota           TEXT,
    recebido_em    TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (conta_id, tx_id),
    UNIQUE (dispositivo_id, seq)
);

CREATE TABLE charges (
    id             UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    conta_id       UUID NOT NULL REFERENCES contas(id),
    valor          BIGINT NOT NULL CHECK (valor > 0),
    numero_pagador TEXT NOT NULL,
    referencia     TEXT,                            -- id da encomenda na loja
    estado         TEXT NOT NULL DEFAULT 'pendente'
                   CHECK (estado IN ('pendente', 'pago', 'pago_atrasado')),
    criado_em      TIMESTAMPTZ NOT NULL DEFAULT now(),
    expira_em      TIMESTAMPTZ NOT NULL,
    sms_id         UUID UNIQUE REFERENCES sms(id)    -- um SMS paga no máximo uma cobrança
);

CREATE INDEX charges_pendentes ON charges (conta_id, valor, numero_pagador) WHERE estado = 'pendente';
