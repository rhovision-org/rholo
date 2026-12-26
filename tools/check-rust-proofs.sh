#!/usr/bin/env bash
# Run every `rustProof` anchor named in the emitted law register with Kani.
#
# spec/laws.tsv column `rustProof` is a comma-separated list of path.rs:symbol anchors. The
# harness is a `#[kani::proof]` function in the production source file; this script maps the path
# to its workspace package and invokes Kani on that harness. A missing Kani is a failure with the
# install command, never a silent skip.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
KANI_HOME="${KANI_HOME:-$HOME/.local/kani-0.69.0}"
export PATH="$KANI_HOME/bin:$HOME/.cargo/bin:$PATH"

if ! cargo kani --version >/dev/null 2>&1; then
  echo "FAIL  Kani is not available; run tools/install-kani.sh" >&2
  exit 1
fi

anchors="$(python3 - "$ROOT/spec/laws.tsv" <<'PY'
import sys
rows = open(sys.argv[1]).read().splitlines()
header = rows[0].split('\t')
try:
    idx = header.index('rustProof')
except ValueError:
    sys.exit(0)
for row in rows[1:]:
    cols = row.split('\t')
    if idx >= len(cols):
        continue
    for cell in cols[idx].split(','):
        cell = cell.strip()
        if cell and cell != '-':
            print(cell)
PY
)"

if [[ -z "$anchors" ]]; then
  echo "ok    no rustProof anchors registered"
  exit 0
fi

failures=0
while IFS= read -r anchor; do
  [[ -z "$anchor" ]] && continue
  path="${anchor%%:*}"
  sym="${anchor##*:}"
  case "$path" in
    shared/*) pkg=rchain-shared; extra=(--no-default-features) ;;
    comm/*) pkg=rchain-comm; extra=() ;;
    casper/*) pkg=rchain-casper; extra=() ;;
    node/*) pkg=rchain-node; extra=() ;;
    *)
      echo "FAIL  rustProof anchor $anchor has no package mapping" >&2
      failures=$((failures + 1))
      continue
      ;;
  esac
  echo "proof $anchor"
  log="$(mktemp)"
  if (cd "$ROOT" && cargo kani -p "$pkg" "${extra[@]}" --harness "$sym" --output-format terse) >"$log" 2>&1 \
      && grep -q 'VERIFICATION:- SUCCESSFUL' "$log"; then
    echo "ok    $anchor"
  else
    echo "FAIL  $anchor" >&2
    tail -n 80 "$log" >&2
    failures=$((failures + 1))
  fi
  rm -f "$log"
done <<< "$anchors"

if (( failures != 0 )); then
  echo "FAIL  $failures direct Rust proof harness(es) failed" >&2
  exit 1
fi
echo "ok    every registered rustProof harness verified"
