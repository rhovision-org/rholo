# ertp-copybag-20261206

**Evidence locality.** `local-devnet`

## Scope

The ERTP `copyBag` surface of issue #735 (the follow-up to PR #738): the native ledger's third asset
kind and its canonical map/count representation, the bounds and count normalisation, the bag
algebra and totals, the object API's `makeIssuerKit(name, "copyBag")` kit, `amountMath` and
purse paths, the CapTP map-shape non-claim, and the nat bridge regression. The question is whether
the new kind behaves as the contract and the Lean model say, not whether a production network, a
foreign peer or a typed copy-bag wire format exists.

## Provenance

| | |
|---|---|
| gate | `ERTP-COPYBAG-SUBSET` |
| source | `0fd203ea9942510e3831e39853f9544f90d68cba` |
| binary | `090220a2fddf0fbe735f2ace81750a0a037f0b8e82401e757c1fe0e0da46b8b8` |
| run | local drill `tools/ertp-copybag-drill.sh`; the issue is <https://github.com/rhovision-org/rholo/issues/735> |
| reference | dckc's 2026-12-06 note on #735 (the copyBag request this slice answers) |
| packaged | `2026-12-06T11:24:07+00:00` |
| verdict | **PASS** |

Every file listed in `manifest.json` is hashed in `SHA256SUMS.json`. **`execution_proven` is
false**: the digests prove the bytes are the bytes, not that the run happened or that its verdict is
sound.

## Result

- `raw/ledger_unit.log`: 30 passed. The native ERTP unit tests, including the new copy-bag cases:
  kind registration and refusal, canonical map round trip, zero-count normalisation, non-canonical
  leaf and duplicate-canonical-label refusal, label/count/bounds refusals, count addition and
  withdrawal, the live total and the nat-only total refusal, overflow, and the dispatcher's bag
  algebra, malformed-bag refusal and payload pricing. `copySet` is still refused by name.
- `raw/ertp_contract.log`: 20 passed. The object API: the legacy and named kit forms, the
  accessors, `receive`, the set algebra, the new copy-bag kind/name/math, its count-adding algebra,
  the `(x + y) - y = x` inverse, non-idempotence, comparable `min`/`max`, the incomparable refusal,
  purse deposit/withdraw and `isLive`, burn, and the pre-existing nat/REV tests unchanged.
- `raw/ocapn_value_map.log`: 15 passed. The CapTP value map, including the new assertion that a
  string-labelled copyBag-shaped map crosses as a Syrup `Struct` and not a tagged record, and the
  non-string-key refusal.
- `raw/ocapn_nat_regression.log`: 12 passed. The nat path over the bridge — a peer holds an issuer
  and calls it, passes a capability back, sends an amount — is unchanged.

The assertions are mapped to their log lines in `raw/assertions.md`.

## What this does not establish

A finite local witness, not a universal safety theorem. One host, one debug build, one run; no
production timing, multi-host or TLS claim. **No typed copy-bag wire form is claimed:** a
string-labelled bag crosses as an ordinary Syrup `Struct`, a non-string label is refused, and the
bridge does not infer a bag from a map. Set amounts still do not cross CapTP. `copySet`,
arbitrary-precision `NAT`, brand facets, `displayInfo`, notifiers and recovery sets are not
delivered. The Lean law (129) is `provedModel`, not `provedTied`, and was built separately; this pack
does not re-run it. The `PREFIX_ERTP` kind tag and the genesis ERTP content are consensus-visible but
pre-mainnet, as recorded in `spec/GENESIS.md` and
`docs/src/contributor/decision-record-735.md`; this pack makes no mainnet or fork claim.

## Reproduce

```sh
tools/ertp-copybag-drill.sh
python3 tools/evidence-pack.py verify --record spec/audit/evidence/ertp-copybag-20261206 --require-pins
```

The drill builds `target/debug/rnode`, pins the source (`source-sha.txt`), the binary
(`binary-sha256.txt`) and the test binaries (`test-binaries.txt`), and runs each suite one process
at a time. The raw logs, command and pins are under `raw/`.
