# Alpha-testnet recurrence evidence dossier — 2026-12-26

**Pinned revision:** `0f14a7e9d01f0b18da98bb2b44a30f2e254dbf07` (`dev`; includes #792 and #797).
**Scope:** committed repository records, GitHub issues/PRs/comments and CI artifacts only. No live
testnet request, host restart or deployment was performed for this dossier.

The public Testnet below is treated as the repeated alpha-testnet under study; the tree contains no
`alpha` label that independently identifies the network.

## Incident facts used by the study

| Evidence | Fact | Grade |
|---|---|---|
| [#789](https://github.com/rhovision-org/rholo/issues/789) comments 8063689746 / 8064261780 | Four validators stopped proposing after height 17 (2026-12-24 13:25:42Z); blocks 15–17 carried faucet funding and the 21 KB deploy; `/health` was `ready=true`, `readyReasons=[]`, `proposalHalted=false`; restarts on the same data did not help. | Observed in issue logs/API extracts |
| [#789](https://github.com/rhovision-org/rholo/issues/789) comment 8063929930 | `/health` on the four validators showed `proposalHalted=false` and no fringe refusal; the log showed `cost accounting would take a vault to -98686`. | Observed |
| [`c414-unfunded-spend-halt-20261225.md`](../c414-unfunded-spend-halt-20261225.md); #792; `casper/src/merging.rs` | A spender whose funding chain lost conflict resolution made `compose_cost_accounting` refuse; before #792 the refusal named the host block, whose `CloseBlock` chain cannot be dropped, so every validator refused the same persisted blocks. | Reproduced locally; Testnet attribution is consistent but **not replayed from archived blocks** |
| #792 (`60abd7d9ed62c8d7239e43828a3e09e760597a5d`) | Cost accounting names the spending chains; the spender and its dependents are rejected while independent same-host user and close chains survive. A dependent system chain still refuses the merge (C344). | Merged; tests in `casper/src/merging.rs` |
| [#788](https://github.com/rhovision-org/rholo/issues/788) | A restarted lone validator loaded 7 blocks at tip 6, had an own signed record for block 7 without its body, asked peers 30 times at 2 s, retired the record, then produced no block before 120 s. Testnet/CI evidence on `7127bb54`; qualification open. | Observed CI log; exact restart condition **not independently reproduced** |
| #797 (`8092bad5dab886c4cb033a723bb95955090294d5`); `casper/src/engine/node_launch.rs`; `node/src/instances/proposer_instance.rs` | The own-record reconciler is bounded; the proposer retries a `OwnSeqNotReconciled` wait at 2 s; `reconcile_own_record` tests cover retirement and adoption. The final candidate's CI passed the shard-lifecycle job. | Merged candidate; exact #788 acceptance bound still unqualified |
| [#785](https://github.com/rhovision-org/rholo/issues/785), #797, #798 | The ERTP branch-accounting drill read a finalized block before it contained the reconnected branch; it now requires the branch's finalized ancestry and records losing branch tips. | Reproduced in CI; drill defect, not a node defect |
| [#793](https://github.com/rhovision-org/rholo/issues/793/#795), `docs/src/node/operating.md` | An idle chain whose finality rests behind the tip is the expected resting state; no runtime defect is claimed. | Observed/decided; used to separate resting tail from a real stall |
| `docs/src/node/incident-history.md`, `docs/src/spec/stall-coverage.md`, `docs/src/spec/failure-hazop.md` | Prior recurring wedge families: #73, #83, #70/#105, #157, #213/#215, #223, #280/C248/TE-1, #315, #405, #420/#479/#485/#522, #477/#487, #564/C357–C361, #647, #763/#766/#764. | Historical records; cited in the worksheet |

## Evidence gaps stated as gaps

- Testnet blocks 15–17 have not been replayed from archival state to prove the funding-chain
  exclusion or block 17's close-chain dependencies; the Testnet cause is consistent with C414, not
  conclusively attributed.
- #788 has no disposable exact-revision qualification with retained evidence inside the 120 s bound;
  the merged recovery candidate is not a reproduction of the original restart condition.
- The tree contains no literal `alpha` network label; treating the 2026-12-24 public Testnet as the
  alpha net is an assumption of this study.
- No node log from the 2026-12-24 Testnet beyond the quoted issue excerpts is committed here.

## Code and proof observations at the pinned revision

- `casper/src/engine/node_launch.rs::reconcile_own_record` logged and returned if
  `clear_own_latest` or `read_own_latest` failed, leaving the proposer waiting on the same sequence
  with no named health state. It also reconciles after a 300 s phase wait if the node is still not
  `Running`.
- `casper/src/blocks/proposer/block_creator.rs` wrote the signed own record before the proposer
  validated, stored the block body and accepted its DAG entry; a crash or refusal in between could
  leave an orphan record (structurally possible; not proven as #788's cause). `write_own_latest` was
  an unconditional put despite its monotone contract.
- `casper/src/blocks/proposer/proposer.rs` logs `create_block`/merge `Err` as `BugError`;
  `BugError` is `ProposalDisposition::Refused` with no instance-scheduled retry, and the generic
  merge refusal is not a `/health` readiness reason. `primaryFringeMergeRefused` covers only
  `finalised_floor`.
- `shared/src/typed/node.rs` had production transitions (`Restart`, `LaunchRunning`,
  `LaunchCatchingUp`, `Block`) that were absent from `spec/Rchain/Typed/Node.lean`; the 35-row typed
  corpus covered a strict subset of the production table. `BlockReceiverState::claim_reoffer`
  claimed a waiting entry while `spec/Rchain/Typed/Consensus.lean` modelled no waiting claim.
- `casper/src/interpreter_util.rs::note_finality_stall` deterministically cleared the sustained
  stall and reset the refusal run on `AlreadyPublished`, although finality did not advance.
- `docs/src/contributor/decision-record-131.md` and `spec/Rchain/Supervisor.lean` described #789 as
  a "fringe refusal whose process-local flag cleared on restart"; the observed #789 log is a
  vault cost-accounting refusal.

## Changes landed with this pass

- The reconciler retries a failed own-record read/clear at its tick, then publishes a typed
  `BlockReason::own_record` blocked phase; it runs under the shared task supervisor. Monotone
  own-record writes refuse lower or conflicting sequences. The proposer writes the record after
  body persistence and DAG insertion and before broadcast. Tests:
  `a_transient_own_record_retirement_failure_is_retried_then_retired`,
  `a_persistent_own_record_retirement_failure_blocks_loudly`,
  `the_own_sequence_record_never_regresses_or_conflicts`.
- `AlreadyPublished` is a neutral finality-stall transition; test
  `already_published_does_not_clear_or_split_a_sustained_stall`.
- The Lean node model now has the production `Restart`, `LaunchRunning`, `LaunchCatchingUp` and
  `Block` transitions (41 typed corpus rows), and the consensus model has the waiting re-offer
  claim; the Rust consumer passes. The Kani transition harness now covers every phase/BlockReason shape; the Rust unit test
  `typed::node::tests::health_is_derived_from_phase` asserts the exact projection for every reason
  constructor (formatting symbolic strings is outside CBMC). This is a corpus tie, not a refinement
  proof; the negative `i64` sentinel and refusal outcomes remain Rust-side.
- Law 131's #789 attribution is corrected in `docs/src/contributor/decision-record-131.md`,
  `spec/Rchain/Supervisor.lean`, its register row and the emitted register.
- `docs/src/spec/failure-hazop.md` now carries U28–U31 and the T-01..T-10 hardening opportunities.

## Sources

See `sources.tsv` for the source index and the committed record paths used to derive each row.
