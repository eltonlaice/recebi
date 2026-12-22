#!/usr/bin/env bash
# End-to-end test against a real Postgres: `docker compose up -d`, then `./server/smoke.sh`.
set -euo pipefail
cd "$(dirname "$0")"
export DATABASE_URL=${DATABASE_URL:-postgres://recebi:recebi@localhost:5432/recebi}
export BIND=127.0.0.1:${PORT:-8089}
B=http://$BIND

cargo build -q
KEY=$(./target/debug/recebi new-merchant "Smoke $(date +%s)" 2>/dev/null)
./target/debug/recebi & PID=$!
trap 'kill $PID' EXIT
until curl -s $B >/dev/null; do sleep 0.2; done

auth=(-H "Authorization: Bearer $KEY" -H 'Content-Type: application/json')
check() { [ "$2" = "$3" ] && echo "ok   $1" || { echo "FAIL $1: expected '$3', got '$2'"; exit 1; }; }

DEV=$(curl -s "${auth[@]}" $B/devices -d '{"name":"Till 1"}')
DEV_ID=$(jq -r .id <<<"$DEV"); SECRET=$(jq -r .secret <<<"$DEV")
sync() { curl -s $B/sync -H "X-Device-Id: $DEV_ID" -H "X-Signature: ${2:-$(printf %s "$1" | openssl dgst -sha256 -hmac "$SECRET" -r | cut -d' ' -f1)}" -d "$1"; }
sms() { # seq tx_id amount [extra-json]
  echo "{\"seq\":$1,\"slot\":0,\"provider\":\"mpesa\",\"account\":\"+258 84 000 0001\",\"tx_id\":\"$2\",\"kind\":\"received\",
  \"amount\":$3,\"payer_number\":\"258841112222\",\"balance\":100000,\"sms_time\":\"$(date -u +%Y-%m-%dT%H:%M:%SZ)\",\"body\":\"...\"${4:-}}"; }
charge() { curl -s "${auth[@]}" $B/charges -d "{\"provider\":\"mpesa\",\"account\":\"840000001\",\"amount\":$1,\"payer_number\":\"84 111 2222\",\"expires_in_min\":$2}" | jq -r .id; }
status() { curl -s "${auth[@]}" $B/charges/$1 | jq -r .status; }

TX=T$RANDOM$RANDOM
C1=$(charge 50003 15)
check "new charge is pending" "$(status $C1)" pending
check "bad signature is refused" "$(sync '{"items":[]}' deadbeef | jq -r .error)" "unauthorized"
check "SMS is accepted" "$(sync "{\"items\":[$(sms 1 $TX 50003)]}" | jq -c .acked)" "[1]"
check "charge becomes paid" "$(status $C1)" paid
check "resend is idempotent" "$(sync "{\"items\":[$(sms 1 $TX 50003 ',"used_at":"2026-01-01T00:00:00Z"')]}" | jq -c .acked)" "[1]"

# Regular customer: yesterday's abandoned (expired) charge + today's charge, same amount.
OLD=$(charge 2000 -1); NEW=$(charge 2000 15)
sync "{\"items\":[$(sms 2 X$TX 2000)]}" >/dev/null
check "payment goes to the valid charge" "$(status $NEW)" paid
check "expired charge is untouched" "$(status $OLD)" expired

check "invalid data is rejected, not retried forever" \
  "$(sync "{\"items\":[$(sms 3 Y$TX 100 | sed 's/"mpesa"/"bank"/')]}" | jq -c '[.acked, (.rejected|map(.seq))]')" "[[],[3]]"
# Checkout page: the shop creates the charge without the payer; the customer gives it on /pay/{id}.
CO=$(curl -s "${auth[@]}" $B/charges -d '{"provider":"mpesa","account":"840000001","amount":7777,"return_url":"https://loja.example/pedido/9"}')
PAY=$B$(jq -r .pay_path <<<"$CO"); CO_ID=$(jq -r .id <<<"$CO")
check "checkout asks for the number" "$(curl -s $PAY | grep -c 'name="payer_number"')" 1
check "checkout refuses a bad number" "$(curl -s $PAY -d payer_number=12345 | grep -c 'class="err"')" 1
check "checkout saves the number" "$(curl -s -o /dev/null -w '%{http_code}' $PAY -d 'payer_number=%2B258+84+111+2222')" 303
check "checkout shows where to pay" "$(curl -s $PAY | grep -c '84 000 0001')" 1
sync "{\"items\":[$(sms 4 Z$TX 7777)]}" >/dev/null
check "checkout charge becomes paid" "$(status $CO_ID)" paid
check "checkout shows paid and the way back" "$(curl -s $PAY | grep -c 'href="https://loja.example/pedido/9"')" 1
check "return_url must be a web link" \
  "$(curl -s "${auth[@]}" $B/charges -d '{"provider":"mpesa","account":"840000001","amount":1,"return_url":"javascript:alert(1)"}' | jq -r .error)" \
  "return_url must start with https:// or http://"
echo "all ok"
