# a6-d6-outbox-sigkill-correction-20261206

**Evidence locality.** `single-host`

## Scope

This record corrects the A6/D6 evidence pack after issue #745. The original pack
(`spec/audit/evidence/a6-d6-native-outbox-20261205/`) claims the `#[ignore]` SIGKILL recovery arm
passed, but its committed `raw/outbox_sigkill.log` shows `running 0 tests` / `0 passed ... 6 filtered
out`: `tools/a6-d6-outbox-drill.sh` passed the prefix `a_sigkilled_node_resumes` with `--exact`, and
libtest requires a whole-name match, so the arm never ran and the drill recorded the exit-0 run as a
pass.

The drill now spells out the full test name and rejects a log without `test result: ok. 1 passed`.
This record is the complete corrected drill run over the same source. Every arm ran; the previously
skipped SIGKILL arm is `raw/outbox_sigkill.log`.

The original 0-test log is deliberately preserved in the original record: it is evidence of the
tooling defect, not something to erase.

## Provenance

| | |
|---|---|
| gate | `A6-D6-SIGKILL-CORRECTION` |
| source | `baeda4fd018a78bce092647438acf409029203cd` |
| binary | `e5840f9af2e5b6228570c25453dcc87e33a33a10cd6e04f54415b86a39656117` |
| run | local drill; no CI run URL (see `raw/command.txt`) |
| reference | issue [#745](https://github.com/rhovision-org/rholo/issues/745) |
| packaged | `2026-12-05T22:13:37+00:00` |
| verdict | **PASS** |

Every file listed in `manifest.json` is hashed in `SHA256SUMS.json`. **`execution_proven` is
false**: the digests prove the bytes are the bytes, not that the run happened or that its verdict is
sound.

## Result

`tools/a6-d6-outbox-drill.sh` ran all suites one process at a time and reported `PASS`. The correction
arm, `raw/outbox_sigkill.log`, says:

```
running 1 test
test a_sigkilled_node_resumes_the_committed_intent_without_resending_a_delivered_effect ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 5 filtered out; finished in 19.80s
```

The other logs in `raw/` are the same drill's arms unchanged: the consensus codec and limits, the
native-state and system-process arms, the worker and ledger arms, the CapTP bridge agreement, the
end-to-end delivery matrix, the fixture round trip, and the intent/effect post-state witness. Their
assertions are mapped in `raw/assertions.md`.

## What this does not establish

- This is a nine-suite local drill on one host with in-process nodes and a loopback fixture peer. It
  is not an off-host positive and carries no public-network claim.
- The foreign peer is the in-tree `ocapn-outbox-peer` fixture on `tcp-testing-only`; a real foreign
  implementation remains #734.
- Exactly-once is claimed only relative to a peer that persists and dedupes operation keys.
- No foreign transactional participant adapter and no foreign atomicity; no session-to-deployer
  binding (Law 63a / AUDIT C221); no outbox or delivery-record garbage collection.
- One node and one peer; no multi-shard or multi-validator sizing claim.
- No consensus, genesis, block-format, reducer, fee-rule or system-process change; no Lean law; no
  RC arm; no D7 change.

## Reproduce

```sh
tools/a6-d6-outbox-drill.sh
```

The corrected arm can be run alone:

```sh
cargo test -p rchain-node --test outbox \
  a_sigkilled_node_resumes_the_committed_intent_without_resending_a_delivered_effect \
  -- --ignored --exact --test-threads=1 --nocapture
```

Pins: source `baeda4fd018a78bce092647438acf409029203cd`; `rnode`
`e5840f9af2e5b6228570c25453dcc87e33a33a10cd6e04f54415b86a39656117`; the fixture peer and test
binaries are listed in `raw/binary-sha256.txt` and `raw/test-binaries.txt`.
