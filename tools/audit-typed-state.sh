#!/usr/bin/env bash
# Law 132 — a narrow pattern gate over the hardened state types.
#
# This is not a proof. It refuses two shapes that would silently undo the Rust side of Law 132:
# a listed state struct with a public `pub` field (so a caller can manufacture or overwrite a
# phase), and a public phase/state setter beside the typed transition.
# The compiler-backed privacy of the transition path is the stronger half; this gate keeps the
# list of hardened types honest as the rollout grows.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SCOPE="$ROOT/tools/typed-state-scope.tsv"
fail=0

python3 - "$ROOT" "$SCOPE" <<'PY'
import pathlib, re, sys
root = pathlib.Path(sys.argv[1])
scope = pathlib.Path(sys.argv[2])
fail = False
for raw in scope.read_text().splitlines():
    line = raw.strip()
    if not line or line.startswith('#'):
        continue
    parts = line.split('\t')
    if len(parts) != 2:
        print(f"FAIL  scope row is not path<TAB>type: {raw}", file=sys.stderr)
        fail = True
        continue
    rel, name = parts
    path = root / rel
    if not path.exists():
        print(f"FAIL  scope names a missing module: {rel}", file=sys.stderr)
        fail = True
        continue
    text = path.read_text()
    if re.search(r'\bpub\s+fn\s+(set_phase|set_state|set_status|set_stall)\b', text):
        print(f"FAIL  {rel}: public phase/state setter in a Law-132 module", file=sys.stderr)
        fail = True
    # Find `struct Name` and inspect its body. Enums are not listed: their variants carry their
    # fields publicly in Rust, and the opaque wrapper is the listed struct around them.
    m = re.search(rf'\bstruct\s+{re.escape(name)}\b[^{{;]*\{{', text)
    if not m:
        # Tuple structs have no named fields; a private tuple field is the intended shape.
        if re.search(rf'\bstruct\s+{re.escape(name)}\s*\(', text):
            print(f"ok    {rel}:{name} is an opaque tuple struct")
            continue
        print(f"FAIL  {rel}: listed type {name} was not found as a struct", file=sys.stderr)
        fail = True
        continue
    depth = 0
    i = m.end() - 1
    body = []
    while i < len(text):
        ch = text[i]
        if ch == '{':
            depth += 1
        elif ch == '}':
            depth -= 1
            if depth == 0:
                break
        if depth >= 1:
            body.append(ch)
        i += 1
    body_text = ''.join(body)
    if re.search(r'(?m)^\s*pub\s+[A-Za-z_][A-Za-z0-9_]*\s*:', body_text):
        print(f"FAIL  {rel}: state struct {name} has a public field", file=sys.stderr)
        fail = True
        continue
    print(f"ok    {rel}:{name} keeps its fields private")
sys.exit(1 if fail else 0)
PY

echo "ok    the hardened state types are listed and private"
