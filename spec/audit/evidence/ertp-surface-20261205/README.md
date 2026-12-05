# ertp-surface-20261205

**Evidence locality.** `local-devnet`

## Scope

The ERTP `nat` + `set` surface of issue #735: the native ledger's brand/holding kinds and set
algebra, the object API's kit forms, accessors, `receive` facet, deposit/withdraw/burn and
incomparable-set refusal, and the nat path over the CapTP bridge as a regression. The question is
whether the new surface behaves as the contract and the Lean model say, not whether a production
network or a foreign peer does.

## Provenance

| | |
|---|---|
| gate | `ERTP-SURFACE-SUBSET` |
| source | `87103a28f174ec5a235b933a8f277caf210a5286` |
| binary | `1dbd45bd57f5323ffc87af06a1f64b9402749d57a450a1ea4081e1197232679b` |
| run | local drill `tools/ertp-surface-drill.sh`; the CI gate for the same commit is <https://github.com/rhovision-org/rholo/actions/runs/47541168151> |
| reference | <https://github.com/rhovision-org/rholo/pull/738> |
| packaged | `2026-12-05T16:24:18+00:00` |
| verdict | **PASS** |

Every file listed in `manifest.json` is hashed in `SHA256SUMS.json`. **`execution_proven` is
false**: the digests prove the bytes are the bytes, not that the run happened or that its verdict is
sound.

## Result

- `raw/ledger_unit.log`: 21 passed. The native ERTP unit tests (brand kind registration and
  refusal, canonical set round trip, union/difference/subset, burn/isLive, the set total) and the
  dispatcher tests (kind-aware `makeKit`, set mint/deposit/withdraw/burn, `setSubset`, the
  unsupported-kind refusal, the payload-priced set write, the leaf charge).
- `raw/ertp_contract.log`: 17 passed. The object API tests: the legacy and named kit forms, the
  accessors, `receive`, the set algebra and its incomparable minimum, set deposit/withdraw and
  `isLive`, burn with a wrong and a right expected amount, the unsupported kind, and all twelve
  pre-existing nat/REV tests unchanged.
- `raw/ocapn_nat_regression.log`: 12 passed. The nat path over the bridge — a peer holds an issuer
  and calls it, passes a capability back, sends an amount — is unchanged.

The assertions are mapped to their log lines in `raw/assertions.md`.

## What this does not establish

A finite local witness, not a universal safety theorem. One host, one debug build, one run; no
production timing, multi-host or TLS claim. Set amounts do not cross CapTP (Syrup has no set), so
there is no set-over-bridge claim. `copySet`/`copyBag` are refused by name and not exercised. The
Lean law (129) is `provedModel`, not `provedTied`, and was built separately; this pack does not
re-run it. The `PREFIX_ERTP` leaf format and the genesis ERTP content are consensus-visible but
pre-mainnet, as recorded in `spec/GENESIS.md` and
`docs/src/contributor/decision-record-735.md`; this pack makes no mainnet or fork claim.

## Reproduce

```sh
tools/ertp-surface-drill.sh
```

The drill builds `target/debug/rnode`, pins the source (`source-sha.txt`), the binary
(`binary-sha256.txt`) and the test binaries (`test-binaries.txt`), and runs each suite one process
at a time. The raw logs, command and pins are under `raw/`.
