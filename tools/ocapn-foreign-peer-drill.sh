#!/usr/bin/env bash
# ocapn-foreign-peer-drill.sh — foreign-peer acceptance run for issue #734 (parent #688, D5 residual).
#
# Drives Agoric's published @endo/ocapn 1.1.1 over WebSocket against a real `rnode`, one fresh node
# per scenario, and runs the OCapN Python conformance suite as an independent control pass. Writes
# raw records to `target/a5-ocapn-foreign-peer/` for `tools/evidence-pack.py`.
#
# This is a local drill, not a CI gate. It requires Node >= 22, npm, Python 3.10+, and (for the
# Python control) the pinned OCapN test suite checkout; the suite is cloned into target/ when
# OCAPN_TEST_SUITE is not supplied.
#
# Usage: tools/ocapn-foreign-peer-drill.sh

set -uo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

OUT="$ROOT/target/a5-ocapn-foreign-peer"
rm -rf "$OUT"
mkdir -p "$OUT"

TEST_KEY="a68a6e6cca30f81bd24a719f3145d20e8424bd7b396309b0708a16c7d8000b76"
VALIDATOR_PUB="04f700a417754b775d95421973bdbdadb2d23c8a5af46f1829b1431f5c136e549e8a0d61aa0c793f1a614f8e437711c7758473c6ceb0859ac7e9e07911ca66b5c4"
WALLET_ADDR="11112VYAt8rUGNRRZX3eJdgagaAhtWTK8Js7F7X5iqddMVqyDTtYau"
SUITE_COMMIT="31f0b806108a55d76a6ede5af7e413818dfb9221"
SUITE_URL="https://github.com/ocapn/ocapn-test-suite.git"

CURRENT_NODE_PID=""
CURRENT_AUX_PIDS=()
CURRENT_DATA=""

{
  echo "tools/ocapn-foreign-peer-drill.sh"
  echo "date: $(date -u +%Y-%m-%dT%H:%M:%SZ)"
  echo "host: $(uname -a)"
} > "$OUT/command.txt"

printf '%s\n' "$(git rev-parse HEAD)" > "$OUT/source-sha.txt"
if [ -n "$(git status --porcelain)" ]; then
  git status --porcelain > "$OUT/dirty-status.txt"
  git diff HEAD | sha256sum > "$OUT/dirty-diff-sha256.txt"
  echo "dirty" > "$OUT/source-clean.txt"
  echo "WARNING: source tree is dirty; see $OUT/dirty-status.txt" >&2
else
  echo "clean" > "$OUT/source-clean.txt"
fi

cleanup() {
  for pid in "${CURRENT_AUX_PIDS[@]:-}"; do
    [ -n "$pid" ] && kill -KILL "$pid" 2>/dev/null || true
  done
  if [ -n "$CURRENT_NODE_PID" ]; then
    kill "$CURRENT_NODE_PID" 2>/dev/null || true
    wait "$CURRENT_NODE_PID" 2>/dev/null || true
  fi
  if [ -n "$CURRENT_DATA" ] && [ -d "$CURRENT_DATA" ]; then
    rm -rf "$CURRENT_DATA"
  fi
}
trap cleanup EXIT

fail() {
  echo "FAIL: $*" | tee -a "$OUT/run.log" >&2
  echo "FAIL" > "$OUT/result.txt"
  exit 1
}

pass() {
  echo "PASS $*" | tee -a "$OUT/run.log"
}

# Allocate n free loopback ports while all sockets are held, then release them.
free_ports() {
  python3 - "$1" <<'PY'
import socket, sys
n = int(sys.argv[1])
socks, ports = [], []
for _ in range(n):
    s = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    s.bind(('127.0.0.1', 0))
    ports.append(str(s.getsockname()[1]))
    socks.append(s)
print(' '.join(ports))
PY
}

wait_http_ok() {
  python3 - "$1" <<'PY'
import sys, time, urllib.request
url = sys.argv[1]
deadline = time.time() + 90
last = None
while time.time() < deadline:
    try:
        with urllib.request.urlopen(url, timeout=2) as response:
            if 200 <= response.status < 300:
                sys.exit(0)
            last = f"status {response.status}"
    except Exception as error:
        last = str(error)
    time.sleep(0.1)
print(f"timed out waiting for {url}: {last}", file=sys.stderr)
sys.exit(1)
PY
}

wait_genesis() {
  python3 - "$1/api/blocks" <<'PY'
import json, sys, time, urllib.request
url = sys.argv[1]
deadline = time.time() + 90
last = None
while time.time() < deadline:
    try:
        with urllib.request.urlopen(url, timeout=2) as response:
            data = json.load(response)
        if isinstance(data, list) and data:
            sys.exit(0)
        last = f"blocks: {data!r}"
    except Exception as error:
        last = str(error)
    time.sleep(0.1)
print(f"timed out waiting for genesis at {url}: {last}", file=sys.stderr)
sys.exit(1)
PY
}

wait_height_gt() {
  python3 - "$1/api/status" "$2" <<'PY'
import json, sys, time, urllib.request
url, baseline = sys.argv[1], int(sys.argv[2])
deadline = time.time() + 90
last = None
while time.time() < deadline:
    try:
        with urllib.request.urlopen(url, timeout=2) as response:
            status = json.load(response)
        height = status.get("latestBlockNumber")
        if isinstance(height, int) and height > baseline:
            print(height)
            sys.exit(0)
        last = f"latestBlockNumber={height!r}"
    except Exception as error:
        last = str(error)
    time.sleep(0.1)
print(f"timed out waiting for height > {baseline} at {url}: {last}", file=sys.stderr)
sys.exit(1)
PY
}

wait_file() {
  local path="$1" what="$2"
  for _ in $(seq 1 900); do
    [ -f "$path" ] && return 0
    sleep 0.1
  done
  fail "$what file never appeared: $path"
}

wait_log_line() {
  local path="$1" needle="$2" what="$3"
  for _ in $(seq 1 900); do
    if [ -f "$path" ] && grep -Fq -- "$needle" "$path"; then
      return 0
    fi
    sleep 0.1
  done
  fail "$what: log never contained '$needle' ($path)"
}

wait_tcp() {
  local port="$1" what="$2"
  python3 - "$port" <<'PY' || fail "$what: port never accepted"
import socket, sys, time
port = int(sys.argv[1])
deadline = time.time() + 60
while time.time() < deadline:
    try:
        with socket.create_connection(('127.0.0.1', port), timeout=1):
            sys.exit(0)
    except OSError:
        time.sleep(0.1)
sys.exit(1)
PY
}

write_conf() {
  local file="$1" http="$2" admin="$3" gin="$4" proto="$5" gext="$6" ws="$7" tcp="$8"
  cat > "$file" <<EOF
standalone = true
dev-mode = true
propose-on-deploy = true

protocol-server {
  host = "127.0.0.1"
  port = $proto
  no-upnp = true
}

api-server {
  host = "127.0.0.1"
  port-grpc-external = $gext
  port-grpc-internal = $gin
  port-http = $http
  port-admin-http = $admin
EOF
  if [ "$ws" != "0" ]; then
    echo "  ocapn-listen-websocket = \"127.0.0.1:$ws\"" >> "$file"
  fi
  if [ "$tcp" != "0" ]; then
    echo "  ocapn-listen = \"127.0.0.1:$tcp\"" >> "$file"
  fi
  cat >> "$file" <<EOF
}

casper {
  validator-private-key = "$TEST_KEY"
}

dev {
  deployer-private-key = "$TEST_KEY"
}
EOF
}

start_node() {
  local name="$1" need_ws="$2" need_tcp="$3"
  read -r HTTP_PORT ADMIN_PORT GRPC_INTERNAL PROTOCOL_PORT GRPC_EXTERNAL WS_PORT TCP_PORT \
    <<< "$(free_ports 7)"
  [ "$need_ws" = "1" ] || WS_PORT=0
  [ "$need_tcp" = "1" ] || TCP_PORT=0

  CURRENT_DATA="$(mktemp -d "${TMPDIR:-/tmp}/rnode-d5-${name}.XXXXXX")"
  IDENTITY="$CURRENT_DATA/ocapn-identity.key"
  mkdir -p "$CURRENT_DATA/genesis"
  printf '%s 100\n' "$VALIDATOR_PUB" > "$CURRENT_DATA/genesis/bonds.txt"
  printf '%s,1000000000000\n' "$WALLET_ADDR" > "$CURRENT_DATA/genesis/wallets.txt"
  write_conf "$CURRENT_DATA/rnode.conf" "$HTTP_PORT" "$ADMIN_PORT" "$GRPC_INTERNAL" \
    "$PROTOCOL_PORT" "$GRPC_EXTERNAL" "$WS_PORT" "$TCP_PORT"

  NODE_LOG="$OUT/$name.node.log"
  "$ROOT/target/debug/rnode" run --data-dir "$CURRENT_DATA" \
    --ocapn-identity-key "$IDENTITY" > "$NODE_LOG" 2>&1 &
  CURRENT_NODE_PID=$!

  wait_file "$IDENTITY" "$name identity"
  wait_http_ok "http://127.0.0.1:$ADMIN_PORT/api/v1/ocapn/revocations"
  wait_http_ok "http://127.0.0.1:$HTTP_PORT/api/status"
  wait_genesis "http://127.0.0.1:$HTTP_PORT"
  if [ "$need_ws" = "1" ]; then
    wait_log_line "$NODE_LOG" "OCapN listener serving websocket" "$name websocket"
  fi
  if [ "$need_tcp" = "1" ]; then
    wait_log_line "$NODE_LOG" "OCapN listener serving tcp-testing-only" "$name tcp"
  fi
}

stop_node() {
  if [ -n "$CURRENT_NODE_PID" ]; then
    kill "$CURRENT_NODE_PID" 2>/dev/null || true
    wait "$CURRENT_NODE_PID" 2>/dev/null || true
    CURRENT_NODE_PID=""
  fi
}

drop_data() {
  if [ -n "$CURRENT_DATA" ] && [ -d "$CURRENT_DATA" ]; then
    rm -rf "$CURRENT_DATA"
  fi
  CURRENT_DATA=""
}

# Build and pin the peer package/dependency metadata.
echo "building target/debug/rnode" >> "$OUT/run.log"
if ! cargo build -p rchain-node --bin rnode >> "$OUT/run.log" 2>&1; then
  fail "rnode did not build"
fi
sha256sum "$ROOT/target/debug/rnode" > "$OUT/binary-sha256.txt"

if ! npm ci --prefix "$ROOT/tools/ocapn-foreign-peer" --ignore-scripts >> "$OUT/run.log" 2>&1; then
  fail "@endo/ocapn npm ci failed"
fi

{
  echo "node: $(node --version)"
  echo "npm: $(npm --version)"
  echo "lockfile-sha256: $(sha256sum "$ROOT/tools/ocapn-foreign-peer/package-lock.json" | cut -d' ' -f1)"
  node -e "const p=require('$ROOT/tools/ocapn-foreign-peer/node_modules/@endo/ocapn/package.json'); console.log('package: @endo/ocapn ' + p.version)"
  npm ls --prefix "$ROOT/tools/ocapn-foreign-peer" --depth=0 --json 2>/dev/null || true
} > "$OUT/peer-pins.txt"

scenarios="$ROOT/tools/ocapn-foreign-peer/scenarios.mjs"

run_scenario() {
  local name="$1" need_ws="$2" need_tcp="$3"
  start_node "$name" "$need_ws" "$need_tcp"
  echo "=== scenario $name" >> "$OUT/run.log"
  local cmd=(node "$scenarios" "$name")
  case "$name" in
    identity|ertp)
      cmd+=("$IDENTITY" "$WS_PORT")
      ;;
    attenuation|bounds-capability|bounds-session)
      cmd+=("$IDENTITY" "$WS_PORT" "http://127.0.0.1:$HTTP_PORT")
      ;;
    revocation)
      cmd+=("$IDENTITY" "$WS_PORT" "http://127.0.0.1:$HTTP_PORT" "http://127.0.0.1:$ADMIN_PORT")
      ;;
    *)
      stop_node
      drop_data
      fail "unknown scenario $name"
      ;;
  esac
  if timeout 180 "${cmd[@]}" > "$OUT/$name.log" 2>&1; then
    pass "scenario $name"
  else
    echo "--- $name log ---" >> "$OUT/run.log"
    cat "$OUT/$name.log" >> "$OUT/run.log"
    stop_node
    drop_data
    fail "scenario $name"
  fi
  stop_node
  drop_data
}

# Each scenario starts a fresh node.
run_scenario identity 1 0
run_scenario ertp 1 0
run_scenario attenuation 1 0
run_scenario revocation 1 0
run_scenario bounds-capability 1 0
run_scenario bounds-session 1 0

# Failure isolation: a held session is killed abruptly; a second held session continues; a new
# session and an ordinary native signed deploy still work.
scenario_failure_isolation() {
  local name="failure-isolation"
  start_node "$name" 1 0
  echo "=== scenario $name" >> "$OUT/run.log"

  node "$scenarios" hold "$IDENTITY" "$WS_PORT" A > "$OUT/$name-A.log" 2>&1 &
  local pid_a=$!
  wait_log_line "$OUT/$name-A.log" "READY A" "$name peer A"
  node "$scenarios" hold-echo "$IDENTITY" "$WS_PORT" "$CURRENT_DATA/b-signal" B \
    > "$OUT/$name-B.log" 2>&1 &
  local pid_b=$!
  wait_log_line "$OUT/$name-B.log" "READY B" "$name peer B"

  kill -KILL "$pid_a" 2>/dev/null || true
  wait "$pid_a" 2>/dev/null || true
  echo "peer A killed abruptly after establishing a session" >> "$OUT/$name.log"
  touch "$CURRENT_DATA/b-signal"

  local waited=0
  while kill -0 "$pid_b" 2>/dev/null && [ "$waited" -lt 300 ]; do
    sleep 0.1
    waited=$((waited + 1))
  done
  if kill -0 "$pid_b" 2>/dev/null; then
    kill -KILL "$pid_b" 2>/dev/null || true
    stop_node
    drop_data
    fail "$name: peer B did not finish after the signal"
  fi
  wait "$pid_b"
  local pid_b_status=$?
  if [ "$pid_b_status" -ne 0 ] || ! grep -Fq "ok: surviving session answered" "$OUT/$name-B.log"; then
    stop_node
    drop_data
    fail "$name: peer B's held session did not answer after peer A was killed"
  fi

  if ! timeout 60 node "$scenarios" echo-session "$IDENTITY" "$WS_PORT" C \
      > "$OUT/$name-C.log" 2>&1; then
    stop_node
    drop_data
    fail "$name: a fresh session did not answer after the peer kill"
  fi

  local before
  before="$(python3 - "http://127.0.0.1:$HTTP_PORT/api/status" <<'PY'
import json, sys, urllib.request
with urllib.request.urlopen(sys.argv[1], timeout=5) as response:
    print(json.load(response)["latestBlockNumber"])
PY
)"
  printf 'Nil\n' > "$CURRENT_DATA/native.rho"
  printf '%s\n' "$TEST_KEY" > "$CURRENT_DATA/deployer.key"
  chmod 600 "$CURRENT_DATA/deployer.key"
  if ! "$ROOT/target/debug/rnode" --grpc-host 127.0.0.1 --grpc-port "$GRPC_EXTERNAL" \
      deploy --phlo-limit 1000000 --phlo-price 1 \
      --private-key-path "$CURRENT_DATA/deployer.key" --shard-id /root \
      "$CURRENT_DATA/native.rho" > "$OUT/$name-native.log" 2>&1; then
    stop_node
    drop_data
    fail "$name: the native signed deploy was refused"
  fi
  if ! wait_height_gt "http://127.0.0.1:$HTTP_PORT" "$before" > "$OUT/$name-height.txt" 2>&1; then
    stop_node
    drop_data
    fail "$name: the native deploy did not land in a block"
  fi
  {
    echo "ok: peer A was killed after establishing a session"
    echo "ok: peer B answered on its surviving session after A was killed"
    echo "ok: a third session answered after the peer kill"
    echo "ok: a native signed deploy landed in a block (height $before -> $(cat "$OUT/$name-height.txt"))"
  } > "$OUT/$name.log"
  pass "scenario $name"
  stop_node
  drop_data
}
scenario_failure_isolation

# Independent control: the OCapN Python conformance suite at its pinned revision.
ensure_suite() {
  local suite="${OCAPN_TEST_SUITE:-$ROOT/target/ocapn-test-suite}"
  if [ ! -d "$suite/.git" ]; then
    if ! git clone --quiet "$SUITE_URL" "$suite" >> "$OUT/run.log" 2>&1; then
      fail "could not clone the OCapN test suite"
    fi
  fi
  if [ "$(git -C "$suite" rev-parse HEAD)" != "$SUITE_COMMIT" ]; then
    if ! git -C "$suite" fetch --quiet origin "$SUITE_COMMIT" >> "$OUT/run.log" 2>&1 || \
       ! git -C "$suite" checkout --quiet "$SUITE_COMMIT" >> "$OUT/run.log" 2>&1; then
      fail "could not check out OCapN suite commit $SUITE_COMMIT"
    fi
  fi
  [ "$(git -C "$suite" rev-parse HEAD)" = "$SUITE_COMMIT" ] || fail "suite revision mismatch"
  printf '%s\n' "$suite"
}

SUITE="$(ensure_suite)"
echo "suite: $SUITE at $(git -C "$SUITE" rev-parse HEAD)" > "$OUT/control.txt"

# First try the live node over tcp-testing-only. The suite is a protocol/session control; it does
# not corroborate ERTP argument handling, attenuation, revocation or bridge budgets.
start_node conformance-live 0 1
if timeout 300 python3 "$ROOT/spec/audit/evidence/ocapn-conformance/run-suite.py" \
    "$SUITE" "ocapn://rnode.tcp-testing-only?host=127.0.0.1&port=$TCP_PORT" --all \
    > "$OUT/conformance-live.log" 2>&1; then
  cp "$OUT/conformance-live.log" "$OUT/conformance.log"
  echo "control: OCapN Python suite against the live node over tcp-testing-only" >> "$OUT/control.txt"
  pass "control conformance (live node)"
  stop_node
  drop_data
else
  mv "$OUT/conformance-live.log" "$OUT/conformance-live-attempt.log"
  stop_node
  drop_data

  echo "control: live-node attempt failed; running the pinned suite against the fixture binary" \
    >> "$OUT/control.txt"
  if ! cargo build -p rchain-ocapn --bin ocapn-tcp-testing >> "$OUT/run.log" 2>&1; then
    fail "ocapn-tcp-testing fixture binary did not build"
  fi
  read -r FIXTURE_PORT <<< "$(free_ports 1)"
  "$ROOT/target/debug/ocapn-tcp-testing" "127.0.0.1:$FIXTURE_PORT" \
    > "$OUT/conformance-fixture-node.log" 2>&1 &
  FIXTURE_PID=$!
  CURRENT_AUX_PIDS+=("$FIXTURE_PID")
  wait_tcp "$FIXTURE_PORT" "conformance fixture binary"
  if timeout 300 python3 "$ROOT/spec/audit/evidence/ocapn-conformance/run-suite.py" \
      "$SUITE" "ocapn://rnode-ocapn.tcp-testing-only?host=127.0.0.1&port=$FIXTURE_PORT" --all \
      > "$OUT/conformance.log" 2>&1; then
    pass "control conformance (fixture binary)"
  else
    kill -KILL "$FIXTURE_PID" 2>/dev/null || true
    cat "$OUT/conformance.log" >> "$OUT/run.log"
    fail "OCapN conformance control failed"
  fi
  kill -KILL "$FIXTURE_PID" 2>/dev/null || true
  wait "$FIXTURE_PID" 2>/dev/null || true
  CURRENT_AUX_PIDS=()
fi

cat > "$OUT/assertions.md" <<'EOF'
# Assertion map

| Clause | Scenario | What must hold |
|---|---|---|
| Real published foreign peer | `identity`, `ertp` | `@endo/ocapn` 1.1.1 completes a WebSocket session to a real `rnode`, verifies the node's challenge signature against the dialled Ed25519 key, and refuses a wrong-key designator. |
| Imported/exported capabilities | `ertp` | Fetch `rho:rchain:ertp`; import brand/mint/issuer; returned issuer/purse/amountMath cross as descriptors; pass the imported brand back to `amountMath.make`; `amountMath.getValue` returns `(true, 10)`; a named unsupported arm returns an ordinary `(false, reason)` value. |
| Attenuation before deployment | `attenuation` | Denied ERTP arm rejects with the allowed-surface reason, chain height is unchanged, and the same session still answers a fixture call. |
| Revocation and held capabilities | `revocation` | Single-facet revocation lists and refuses a new ERTP call without a block; a held purse stays readable; revoke-all refuses the purse; a previously observed block remains readable over HTTP; fixture calls still answer. |
| Resource bounds (per-capability) | `bounds-capability` | Two sessions contending for one capability admit one and promptly refuse the other for the capability share; the admitted call produces a block. |
| Resource bounds (per-session) | `bounds-session` | One session issuing three distinct capability calls without awaiting consumes the two-token burst on the first two (which then break post-budget on a non-Rholang Float64 argument before any deploy) and refuses the third for the session share; chain height is unchanged. The numeric 2/s cap is also covered by the Rust budget unit tests. |
| Session survival/failure isolation | `failure-isolation` | A killed peer's established session does not stop a second peer's held session, a third session, or a native signed deploy landing in a block. |
| Independent control | `conformance` | The OCapN Python conformance suite at `31f0b806108a55d76a6ede5af7e413818dfb9221` passes its modules (live node if supported, otherwise the fixture binary — see `control.txt`). |

Not claimed by these assertions: a foreign session peer over the production `noise` transport (the
published peer speaks WebSocket, not this node's Endo-XX Noise session; see the decision record),
mutual client authentication over WebSocket, node-called peer exports, an exhaustive ERTP surface,
the node-wide 4/s and registration caps (covered by the Rust unit/membrane witnesses), revocation
persistence or consensus enforcement, cancellation of an in-flight deploy when a peer dies, or
multi-host/release/production load.
EOF

{
  echo "Foreign-peer acceptance drill: PASS"
} | tee -a "$OUT/run.log"
echo "PASS" > "$OUT/result.txt"
