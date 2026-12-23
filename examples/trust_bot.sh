#!/usr/bin/env bash
# A bot that rates: it runs one check and signs the result into a trust network.
# Walkthrough: docs/src/qucalc/trust-network.md
#
#   trust_bot.sh address                                   print the bot's address
#   trust_bot.sh rate <rho:id:...> <address> <check...>    3 if the check passes, 0 (clear) if not
#
# BOT_KEY is a file holding the bot's own key, 32 bytes in hex. The defaults use the local devnet.
# On a real network the key must not be in the process list: use `rnode deploy --private-key-path`.
set -euo pipefail

KEY="$(cat "${BOT_KEY:?set BOT_KEY to the key file}")"
API="${BOT_API:-http://127.0.0.1:40403}"
RNODE="${BOT_RNODE:-docker exec -i devnet-bootstrap rnode}"

case "${1:-}" in
  address)
    # The SEC1 prefix makes the 32-byte key a DER file that openssl reads.
    pub="$(printf '302e0201010420%sa00706052b8104000a' "$KEY" | sed 's/../\\x&/g' | xargs -0 printf '%b' |
      openssl ec -inform DER -pubout -outform DER 2>/dev/null | tail -c 65 | od -An -v -tx1 | tr -d ' \n')"
    curl -fsS -H 'Content-Type: application/json' "$API/api/v1/explore-deploy" --data-binary @- <<EOF |
"new return, a(\`rho:rev:address\`) in { a!(\"fromPublicKey\", \"$pub\".hexToBytes(), *return) }"
EOF
      grep -o '1111[1-9A-HJ-NP-Za-km-z]*' | head -1
    ;;
  rate)
    network="${2:?network}" who="${3:?address}"
    shift 3
    [[ $# -gt 0 ]] || { echo "name a check to run" >&2; exit 2; }
    [[ "$network" =~ ^rho:id:[a-z0-9]+$ && "$who" =~ ^[A-Za-z0-9]+$ ]] || { echo "bad network or address" >&2; exit 2; }
    if "$@" >/dev/null 2>&1; then level=3; else level=0; fi
    height="$(curl -fsS "$API/api/v1/status" | grep -o '"latestBlockNumber":[0-9]*' | cut -d: -f2)"
    # shellcheck disable=SC2086
    $RNODE deploy --private-key "$KEY" --shard-id /root --phlo-limit 1000000 --phlo-price 1 \
      --valid-after-block-number "$height" /dev/stdin 2>&1 <<EOF | grep -a '^Response\|^DeployId\|^[Ee]rror'
new network, rated, lookup(\`rho:registry:lookup\`),
    deployerId(\`rho:rchain:deployerId\`), stdout(\`rho:io:stdout\`) in {
  lookup!(\`$network\`, *network) |
  for (@{"rate": rate, "levels": _} <- network) {
    @rate!(*deployerId, "$who", $level, *rated) |
    for (@answer <- rated) { stdout!(["bot", answer]) }
  }
}
EOF
    echo "submitted level $level for $who"
    ;;
  *) sed -n '5,6s/^# *//p' "$0" >&2; exit 2 ;;
esac
