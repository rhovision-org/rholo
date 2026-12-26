#!/usr/bin/env bash
# A bot that rates: it runs one check and signs the result into a trust network.
# Walkthrough: docs/src/qucalc/trust-network.md
#
#   trust_bot.sh address                                   print the bot's address
#   trust_bot.sh rate <rho:id:...> <address> <check...>    3 if the check passes, 0 (clear) if not
#
# BOT_KEY is a file only you can read (mode 0600) holding the bot's own key, 32 bytes in hex. The key
# is never put on a command line, where the process list would show it.
# The defaults use the local devnet. For another node, set BOT_API to its HTTP address and BOT_RNODE to
# an rnode on this machine, with any options: BOT_RNODE="rnode --grpc-host <node>".
set -euo pipefail

KEY="$(cat "${BOT_KEY:?set BOT_KEY to the key file}")"
[[ "$(ls -ldL "$BOT_KEY")" == -r??------* ]] ||
  { echo "$BOT_KEY can be read by others: make a new key under umask 077" >&2; exit 2; }
API="${BOT_API:-http://127.0.0.1:40403}"

# Sign and submit the program on stdin.
deploy() {
  local options=(--shard-id /root --phlo-limit 1000000 --phlo-price 1 --valid-after-block-number "$1")
  if [[ -n "${BOT_RNODE:-}" ]]; then
    # shellcheck disable=SC2086
    $BOT_RNODE deploy --private-key-path "$BOT_KEY" "${options[@]}" /dev/stdin
  else
    # The container cannot see BOT_KEY, so the key goes in as the first line of stdin and is kept in a
    # 0600 file in memory for the length of the deploy. `read` and `printf` are shell builtins.
    # shellcheck disable=SC2016
    { printf '%s\n' "$KEY"; cat; } | docker exec -i devnet-bootstrap sh -c '
      set -eu
      umask 077
      file="$(mktemp -p /dev/shm)"
      trap "rm -f \"$file\"" EXIT
      trap "exit 1" HUP INT TERM
      read -r key
      printf "%s" "$key" >"$file"
      rnode deploy --private-key-path "$file" "$@" /dev/stdin' sh "${options[@]}"
  fi
}

case "${1:-}" in
  address)
    # The SEC1 prefix makes the 32-byte key a DER file that openssl reads.
    der="$(printf '302e0201010420%sa00706052b8104000a' "$KEY" | sed 's/../\\x&/g')"
    pub="$(printf '%b' "$der" |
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
    deploy "$height" 2>&1 <<EOF | grep -a '^Response\|^DeployId\|^[Ee]rror'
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
