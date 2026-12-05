#!/usr/bin/env bash
# channel-proxy-drill.sh — A2 / D2-subset evidence run (issue #711, parent #688).
#
# Runs the packaged-channel witnesses one process at a time and keeps the transcript, the source
# pin and the binary pins under `target/a2-channel-proxy/` for `tools/evidence-pack.py`. It is a
# local drill, not a CI gate.
#
# The replay witness runs in the `rchain-casper` test binary; the two-network acceptance and the
# CLI end-to-end arms boot real nodes through `node/tests/common`, so they run sequentially and
# `--test-threads=1`.
#
# Usage: tools/channel-proxy-drill.sh

set -uo pipefail

cd "$(dirname "$0")/.."

OUT="target/a2-channel-proxy"
rm -rf "$OUT"
mkdir -p "$OUT"

{
  echo "tools/channel-proxy-drill.sh"
  echo "date: $(date -u +%Y-%m-%dT%H:%M:%SZ)"
  echo "host: $(uname -a)"
} > "$OUT/command.txt"

source_sha="$(git rev-parse HEAD)"
printf '%s\n' "$source_sha" > "$OUT/source-sha.txt"

echo "building target/debug/rnode" > "$OUT/run.log"
if ! cargo build -p rchain-node --bin rnode >> "$OUT/run.log" 2>&1; then
  echo "FAIL: rnode did not build" | tee -a "$OUT/run.log"
  echo "FAIL" > "$OUT/result.txt"
  exit 1
fi
sha256sum target/debug/rnode > "$OUT/binary-sha256.txt"
cat "$OUT/binary-sha256.txt"

ok=1
run() {
  local name="$1"
  shift
  printf '%s\n' "$*" >> "$OUT/command.txt"
  echo "=== $name" | tee -a "$OUT/run.log"
  if "$@" > "$OUT/$name.log" 2>&1; then
    echo "PASS $name" | tee -a "$OUT/run.log"
  else
    echo "FAIL $name" | tee -a "$OUT/run.log"
    ok=0
  fi
}

# The client, gate and term tests need no node.
run channel_proxy_unit \
  cargo test -p rchain-casper --lib protocol::channel_proxy -- --test-threads=1 --nocapture
run channel_replay \
  cargo test -p rchain-casper --test channel_proxy_replay -- --test-threads=1 --nocapture
run cli_args \
  cargo test -p rchain-node --lib \
  configuration::commandline::options::tests::channel_subcommands_parse_their_required_shape \
  -- --test-threads=1 --nocapture

# One process at a time: each arm boots one or more real nodes.
run channel_proxy_acceptance \
  cargo test -p rchain-node --test channel_proxy -- --test-threads=1 --nocapture
run channel_cli \
  cargo test -p rchain-node --test channel_cli -- --test-threads=1 --nocapture
# The native primitive this packages is unchanged; keep its witness in the same run.
run native_federation \
  cargo test -p rchain-node --test native_federation -- --test-threads=1 --nocapture

{
  for binary in target/debug/deps/channel_proxy-* \
                target/debug/deps/channel_proxy_replay-* \
                target/debug/deps/channel_cli-* \
                target/debug/deps/native_federation-*; do
    case "$binary" in
      *.d) continue ;;
      *-*) [ -f "$binary" ] && sha256sum "$binary" ;;
    esac
  done
} > "$OUT/test-binaries.txt" 2>/dev/null

if [ "$ok" = 1 ]; then
  echo "PASS" > "$OUT/result.txt"
  echo "A2 channel-proxy drill: PASS"
else
  echo "FAIL" > "$OUT/result.txt"
  echo "A2 channel-proxy drill: FAIL (see $OUT)" >&2
  exit 1
fi
