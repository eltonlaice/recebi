#!/usr/bin/env bash
# Teste ponta a ponta contra um Postgres real: `docker compose up -d` e depois `./server/smoke.sh`.
set -euo pipefail
cd "$(dirname "$0")"
export DATABASE_URL=${DATABASE_URL:-postgres://recebi:recebi@localhost:5432/recebi}
export BIND=127.0.0.1:${PORT:-8089}
B=http://$BIND

cargo build -q
KEY=$(./target/debug/recebi novo-comerciante "Smoke $(date +%s)" 2>/dev/null)
./target/debug/recebi & PID=$!
trap 'kill $PID' EXIT
until curl -s $B >/dev/null; do sleep 0.2; done

auth=(-H "Authorization: Bearer $KEY" -H 'Content-Type: application/json')
check() { [ "$2" = "$3" ] && echo "ok   $1" || { echo "FALHA $1: esperado '$3', obtido '$2'"; exit 1; }; }

DEV=$(curl -s "${auth[@]}" $B/devices -d '{"nome":"Caixa 1"}')
DEV_ID=$(jq -r .id <<<"$DEV"); SEG=$(jq -r .segredo <<<"$DEV")
sync() { curl -s $B/sync -H "X-Device-Id: $DEV_ID" -H "X-Signature: ${2:-$(printf %s "$1" | openssl dgst -sha256 -hmac "$SEG" -r | cut -d' ' -f1)}" -d "$1"; }
sms() { # seq tx_id valor [extra-json]
  echo "{\"seq\":$1,\"slot\":0,\"operadora\":\"mpesa\",\"conta\":\"+258 84 000 0001\",\"tx_id\":\"$2\",\"tipo\":\"recebido\",
  \"valor\":$3,\"numero_pagador\":\"258841112222\",\"saldo\":100000,\"sms_time\":\"$(date -u +%Y-%m-%dT%H:%M:%SZ)\",\"texto\":\"...\"${4:-}}"; }
cobranca() { curl -s "${auth[@]}" $B/charges -d "{\"operadora\":\"mpesa\",\"conta\":\"840000001\",\"valor\":$1,\"numero_pagador\":\"84 111 2222\",\"expira_min\":$2}" | jq -r .id; }
estado() { curl -s "${auth[@]}" $B/charges/$1 | jq -r .estado; }

TX=T$RANDOM$RANDOM
C1=$(cobranca 50003 15)
check "cobrança nova fica pendente" "$(estado $C1)" pendente
check "assinatura errada é recusada" "$(sync '{"items":[]}' deadbeef | jq -r .erro)" "não autorizado"
check "SMS é aceite" "$(sync "{\"items\":[$(sms 1 $TX 50003)]}" | jq -c .acked)" "[1]"
check "cobrança fica paga" "$(estado $C1)" pago
check "reenvio é idempotente" "$(sync "{\"items\":[$(sms 1 $TX 50003 ',"usado_em":"2026-01-01T00:00:00Z"')]}" | jq -c .acked)" "[1]"

# Cliente habitual: cobrança de ontem abandonada (expirada) + cobrança de hoje, mesmo valor.
OLD=$(cobranca 2000 -1); NEW=$(cobranca 2000 15)
sync "{\"items\":[$(sms 2 X$TX 2000)]}" >/dev/null
check "pagamento vai para a cobrança válida" "$(estado $NEW)" pago
check "a expirada não é tocada" "$(estado $OLD)" expirado

check "dado inválido é rejeitado, não fica em loop" \
  "$(sync "{\"items\":[$(sms 3 Y$TX 100 | sed 's/"mpesa"/"banco"/')]}" | jq -c '[.acked, (.rejeitados|map(.seq))]')" "[[],[3]]"
echo "tudo ok"
