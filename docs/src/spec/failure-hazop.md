# Failure-mode HAZOP and disposition

**Reviewed revision.** `dev` at the merge of #281 (`5fc591e33`) — the tree every `file:line` below was
**re-derived** against. The pass began on that branch (`410af4cbf`, the tip of
`fix/n280-merge-loses-a-write`), and the citations were re-derived a second time after the branch was
squash-merged, because the fix for CI's hang moved `casper/src/merging.rs` by ~28 lines and this
repository's rule is that a citation is re-derived, never remapped by a delta
(`spec/audit/evidence/ocapn-hazop.md` §6, hypothesis **R4**). That rule paid for itself here: the drift
was 26 lines at one end of the file and 28 at the other, so a delta would have been wrong in both
directions.

**Why this study exists.** A merge lost a committed deploy's write at an epoch boundary, **unanimously,
with no counter and no log line anywhere moving** — four nodes agreeing on a state that three rounds
earlier had contained the deploy (#280 / C248). On 2026-10-08 the same class produced **four divergent
heads** on the public testnet with finality frozen at 101 for more than thirteen hours, and *nothing in
this tree recovered it*. Both were found by an operator reading a live chain, not by a test.

The property every row below is dispositioned against is the requirement, stated as the target:

> These failure modes should ideally be **unrepresentable**. Where they are not, they must **fail loudly
> and hard**, and then **hard-reset to a safe state and catch up** — never wedge silently.

**Method.** The worksheet format is this repository's own (`testnet-acceptance.md` §1): per study node,
a design intent, the eleven IEC 61882 guide words each dispositioned, and a row per credible deviation.
The study nodes **U1–U10 are reused verbatim**, so a hazard appears once and is dispositioned here.

**Extended 2026-10-13 — the durability nodes U11–U16.** This pass studied the node's *functions*. A later
one studies its **durability** — every place it discards or rewinds durable state — which is a different
grain and needed its own nodes. U11–U16 are this pass's own, derived against `dev` at the merge of #340
(`9b88b0825`); the citations above are unchanged and remain against `5fc591e33`. Each new node carries a
**Table C — law coverage** naming the law a deviation instantiates, or the law it owes. That column is the
**Lean4-first rule**: a deviation an existing law does not already capture is a deviation whose law is
written — as a theorem, in `spec/Rchain/`, with a `witness` and a bumped `lawCeiling` — **before** any Rust
changes. A `candidate:` slug would be the register's marker that the property has *no theorem*, which this
pass does not accept where the state is representable.

**Extended 2026-10-29 — the validator liveness node U18.** U17 studies resource admission and
degradation; U18 studies the **validator/operator layer** above it: what a stuck or under-provisioned
validator does to finality and quorum, what the protocol does not slash, and what the operator must
accept. It reuses the local mechanisms in U8/U9/U17 rather than duplicating them. The acceptance
worksheet's H-U series is U1–U10 and has no U17 sibling, so U18 cites **H-U2-04** and **H-U7-02**
rather than inventing a partially populated H-U18 table.

**Extended 2026-10-29 — the block-acceptance and isolation nodes U19–U20.** U19 studies a received
block whose parents every validator holds but which is stored and never accepted or refused; U20
studies a proposer that extends a chain no peer accepts after finality stops advancing. The two are
the follower and proposer ends of one transition. The live build is `d1af45d1`; HEAD's #486 buffer/
lock fixes are named where they narrow a row. The detailed RCA is §9, and the existing F-U4-01
(Internal/no-requeue), F-U8-02/F-U8-03 (ingress/retriever) and F-U9-01/F-U9-02 (insert lock) rows
are cited rather than copied.

**Extended 2026-11-11 — the self-replay recovery node U23.** U22 studied the *trigger* (a cost verdict
before the state verdict). U23 studies the **incident**: after a self-built block failed its own
replay, the proposer rebuilt the same deterministic input for ~45 hours, never broadcast, and finality
froze at #1110. The root cause is not the 274-phlo delta; it is that the fault handler had **no safe
exit** — no transition that changes the input, produces an attestation, resets to a finalised anchor,
or halts every trigger loudly. U23 is the recovery state machine and its safety case, and it cites
(F-U5-01/F-U5-02, U11–U16, F-U17-07/10/11, F-U18-11, U20) rather than duplicating the reset lifecycle.

**Extended 2026-11-23 — the durable-state census U26.** U1–U25 study the node's **functions**; U26
studies its **durable states** — every record, marker, ledger and quarantine that outlives the
process — and asks, for each, what writes it, what clears it, and what a stuck node does next. The
node may be left in one of these states indefinitely without any function node naming the exit, so
the census's completeness is itself machine-checked: `tools/emit-durable-states.sh` derives the set
from the tree, and `tools/check-durable-state-census.py` refuses any identifier that Table D does
not classify or Table F does not exclude with a reason. The review revision is `dev` at
`f9e509038`; every citation below was re-derived against it.

**Companion, not a replacement.** The hazards and their root-cause analysis live in
`testnet-acceptance.md` §1 as rows `H-U*-*`; this page does not restate them. What it adds is the
**disposition** — which rung of the ladder below the deviation lands on, what the node does today, and
what would prove it fixed. Its rows are prefixed `F-U*` so the two worksheets compose, and each names its
`H-` sibling where one exists. A guide word this pass has not reached is declared **`owed`** rather than
left blank, and the debt is counted in §7 where a check reads it.

## 1. The disposition ladder

- **R1 — unrepresentable.** The bad state cannot be constructed: a refinement type, or an operation
  deleted rather than narrowed (`spec/TYPE-SYSTEM.md` §1.7; `tools/audit-type-system.sh`). The worked
  precedent is **C248**, which did not narrow `reject_whole_blocks` but *deleted* it, so "reject every
  chain of a block because of a write the block made" has no operation left to express it, and moved the
  relation onto the chain (`DeployChainIndex::native_effects`, `casper/src/merging.rs`).
- **R2 — fail loudly.** The failure is representable but must not be silent: a report struct + counters +
  a rate-limited log that re-fires on change + a named test. The `MergeReport` (invariants I1/I2,
  `casper/src/merging.rs:274`) and `NoAdvance<S>` + `describe_no_advance`
  (`block-storage/src/dag/finalizer.rs:61`, `casper/src/interpreter_util.rs:428`) are the shape.
- **R3 — hard reset, then catch up.** Detect a node that cannot self-heal, say so, then reset to a
  known-safe state and re-sync. **The rung landed 2026-10-10 for the per-node case** (#320, register
  C274): behind `casper.self-reset`, a spent restore budget rewinds to the last finalised block, drops
  the bodies, resets the runtime and restarts the catch-up walk. The net-wide case is the reconciliation
  utility (§5). What is still owed on the rung is named in F-U5-01's row and C274.
- **R4 — runbook.** Nothing better is affordable yet; the operator step is documented and made
  observable.

**What this ladder found.** Almost every path below already **fails loudly** — the merge refusal is a
`log.error` (`casper/src/blocks/block_processor.rs:172`), an I1/I2 violation a non-rate-limited `log.warn`
(`casper/src/interpreter_util.rs:535`), a finality stall a `log.warn` that re-fires on change
(`casper/src/interpreter_util.rs:519`), an ingress drop a `log.warn`
(`casper/src/engine/node_running.rs:664`). **Two paths were genuinely silent** (F-U8-01 and F-U9-03; both now have their source half — the one
reports its error, the other counts the recovery). So the
gap is not mostly loudness: it is that the loud line has **no action behind it** — nothing re-queues the
dropped block, nothing restores the refused one, nothing resets the wedged node. R2 is largely won;
**R3 is entirely unbuilt**, and §5 names where it is owed.

## 2. Top events

`testnet-acceptance.md` §2 fixes four. Two are added here because the 2026-10-08 witness is a shape those
four do not separate, and the distinction is what decides the disposition.

| id | top event | source |
|---|---|---|
| **TE-1** | The chain halts and cannot recover | `testnet-acceptance.md` §2. **Live-witnessed 2026-10-08**: four divergent heads, finality frozen at 101 — `spec/audit/evidence/te-1-2026-10-09-four-divergent-heads.md`, **in this tree** since PR #298 (this cell read *"on branch `spec/te-1-witness` (not in this tree)"* for as long as that was true) |
| **TE-2** | A fragment of the net reaches finality that the rest rejects | `testnet-acceptance.md` §2 |
| **TE-3** | An outsider validator cannot safely join or leave | `testnet-acceptance.md` §2 |
| **TE-4** | State, disk or memory exhaustion halts the net | `testnet-acceptance.md` §2 |
| **TE-5** | **Node wedge** — a single node degrades and can neither progress nor recover itself, while the net runs on | new: the witness's restart experiments (a restart restores *production* and not *finality*), `AUDIT` C181 |
| **TE-6** | **Rewind-forcing divergence** — a state difference no local restore heals, so *the chain* must be rewound rather than a node | new: #280/#287 |

TE-5 and TE-6 are the two that R3 answers, and they are separated because TE-5 is per-node (a reset
heals it) while TE-6 is net-wide (only a reconciliation heals it — §5).

## 3. The worksheet

### U1 — Block production / proposal

**Design intent.** When and only when a trigger fires, the node builds at most one block per round per
validator, whose number and sequence are determined by its justification set, and offers it.

**Guide words.** row: PART OF · folded: LATE → NO, BEFORE → EARLY, AFTER → MORE · vacuous: REVERSE · owed: NO, MORE, LESS, AS WELL AS, OTHER THAN, EARLY

The REVERSE vacuity is the acceptance sheet's (`testnet-acceptance.md` §1 U1: the node has one directed
action, and `block_num`/`seq_num` are refined non-negative types whose validation refuses any parent at
or above the block's own number). The folds are its folds.

### Table A — deviations

| ID | Guide word | Deviation | RCA → causal chain | Current behaviour | Class | Disposition | Falsifier |
|---|---|---|---|---|---|---|---|
| **F-U1-01** | PART OF | The block is built, self-validated and inserted, but the **broadcast leg is fire-and-forget** — a proposal that reaches no peer while the node logs it as proposed (H-U1-05) | the callee returns no status and logs success unconditionally (`casper/src/protocol/comm_util.rs:182`) → the send error is swallowed one frame down in `send_to_peers` (`casper/src/protocol/comm_util.rs:83`), which drops `TransportLayer::broadcast`'s `Vec<CommErr<()>>` (`comm/src/transport/transport_layer.rs:18`) → the round cannot close on a block no peer holds | loud but false: the only line is a **success** log; nothing reports the drop | Drift | R2 | owed: a test that a failed broadcast is surfaced (no re-queue exists to ticket) |

### U2 — Attestation, round closure, quorum

**Design intent.** A validator answers a remote block at most once per sender per height; a round closes
only when every live bonded sender has a message above the boundary; the quorum that closes it is a
strict supermajority of the whole bonded map.

**Guide words.** row: LATE · folded: AS WELL AS → MORE, BEFORE → LESS, EARLY → LESS, NO → LATE, AFTER → LATE, PART OF → OTHER THAN · vacuous: REVERSE · owed: MORE, LESS, OTHER THAN

The folds and the REVERSE vacuity are the acceptance sheet's (§1 U2).

### Table A — deviations

| ID | Guide word | Deviation | RCA → causal chain | Current behaviour | Class | Disposition | Falsifier |
|---|---|---|---|---|---|---|---|
| **F-U2-01** | LATE | The **attestation guard is node-local while the finalizer's partition is per-block** — the guard suppresses on *this* node's seen view, the partition is derived from the block's own justifications, and the two can disagree (H-U1-01/03's root cause) | the guard reads `fringe_seen` from `pre_state.prev_fringe` and decides `nothing_to_finalize` (`casper/src/blocks/proposer/proposer.rs:955`, `:1037`) → the finalizer's live set is deterministic per block (`block-storage/src/dag/liveness.rs:153`, whose comment says "every node validating the same block derives the same live set") → a node can suppress where the partition has work, freezing the fringe while production continues | loud: the stall reason is logged (`casper/src/interpreter_util.rs:519`), rate-limited and re-firing on change | **Drift, not Split** | R2 | owed: the suppression must be counted on a surface (see F-U10-01) |

**This row corrects the seed catalogue.** The programme's plan called this "a `Split` risk". The two
surfaces *can* disagree, but validity is recomputed deterministically from the block's own justifications
by every peer — so the disagreement produces a **liveness stall, never a validity split**. Class is
`Drift`; the fix is not "make both readers ask one side".

### U3 — Finality / fringe / estimator

**Design intent.** The fringe advances only over a full partition whose every member has seen every
other, and a finalised block is never undone.

**Guide words.** row: NO · folded: MORE → AS WELL AS, PART OF → AS WELL AS, OTHER THAN → AS WELL AS, AFTER → LATE, BEFORE → EARLY · owed: LESS, AS WELL AS, LATE, REVERSE, EARLY

No word is vacuous at this node (the acceptance sheet's §1 U3 contests its own EARLY/BEFORE vacuity in
CH-U3-03, which this pass does not reopen). The folds are its folds.

### Table A — deviations

| ID | Guide word | Deviation | RCA → causal chain | Current behaviour | Class | Disposition | Falsifier |
|---|---|---|---|---|---|---|---|
| **F-U3-01** | NO | **While finality is stalled there is no fringe to sync from**, so the *only* path that restores a node is closed for exactly as long as the chain is broken — a restoring or joining node answers `"Finalized fringe is not available."` | the restore/sync path reads the **finalised** fringe → finality frozen at 101 means no new fringe is minted (`spec/audit/evidence/te-1-2026-10-09-four-divergent-heads.md`, "The dependency this exposes") → the node's recovery and the chain's recovery are the same dependency, so a stalled chain cannot be repaired by restarting nodes into it | **the operator route is delivered and tested**: with finality frozen no peer has a fringe, so automatic recovery would have to name an anchor the network has not agreed — the consensus-safety line. `restore_chain_state_from_master` restores from an operator-named anchor; the drill wiped and re-anchored validator 1 while the net stayed frozen | Terminal | R3 — **the tool is delivered** (#287 closed); automatic recovery is deliberately not offered | tools/reconcile-network.sh::restore_chain_state_from_master, tests/reconcile-regression.py::run_restore, spec/audit/evidence/n-anchor-drill/frozen-finality-recovery.txt — the live-testnet drill remains a release-campaign item |

### U4 — Merge & DAG search

**Design intent.** The merge of a branch set is deterministic, order-independent, and declines safely
when its budget is exhausted.

**Guide words.** row: MORE, AS WELL AS, OTHER THAN, PART OF · folded: NO → MORE, BEFORE → LATE, AFTER → LATE · vacuous: REVERSE, EARLY · owed: LESS, LATE

The vacuity reasons are the acceptance sheet's (§1 U4: a `min` over a materialised `BTreeSet` has no
order to reverse; the search is a synchronous pure function metered in work units, not time).

### Table A — deviations

| ID | Guide word | Deviation | RCA → causal chain | Current behaviour | Class | Disposition | Falsifier |
|---|---|---|---|---|---|---|---|
| **F-U4-01** | MORE | A **search-budget refusal, a native-relation refusal and a number-channel overflow become one `Internal` fault** — the node cannot advance at that height until the scope shrinks; the fault is retried on a schedule, not dropped (H-U4-01) | the three refusals are `Err(String)` inside `MergeScope::merge` (`casper/src/merging.rs:2432`, `:2055`, `:2708`) → `validate_block_checkpoint` carries them out (`casper/src/interpreter_util.rs::validate_block_checkpoint`) → `validate_block` maps them to `ValidateError::Internal` (`casper/src/multi_parent_casper.rs::validate_block`) → `block_processor::apply` records them through `record_block_fault` (`casper/src/blocks/block_processor.rs::record_block_fault`) → the durable ledger retries `retry_faulted_blocks` (`casper/src/block_disposition.rs::retry_faulted_blocks`) on `retry_delay_ms` up to `MAX_FAULT_RETRIES`, then quarantines the row | **loud and retried**: a `Faulted` row at `validation internal`, the pipeline-fault latch outstanding, and the row due on the backoff schedule; after the budget the row is quarantined and the latch withholds production until an operator reset or reconcile | Drift | R2 + R3 | casper/src/blocks/block_processor.rs::the_three_merge_refusals_are_recorded_for_retry |
| **F-U4-02** | AS WELL AS | **The merge's two invariants are computed, reported and not enforced** — a merge that violates I1 or I2 still returns a state hash | I1 (every rejected chain conflicts with a kept one) and I2 (every kept chain's write is in the batch) are computed into `MergeReport` (`casper/src/merging.rs:1957`, `:1974`) and `MergeOutcome` is returned unconditionally right after (`casper/src/merging.rs:1981`) → the only consumer is `describe()`/`is_quiet()` (`casper/src/merging.rs:299`, `:322`) → the caller logs it when non-quiet (`casper/src/interpreter_util.rs:534`) | loud (`log.warn`, not rate-limited) but **informational**: the violating state is used. **Counted now** — a non-quiet report increments `non_quiet_merge_reports` (`casper/src/interpreter_util.rs:595`), so the event is a number on the operator status and not only a line (`/api/v1/status/operator` on the admin listener since 2026-10-13 — W-N3-01 moved the divergence counters off the public one) | Void | R2 | node/src/api/conversion.rs::to_api_status_maps_fields |
| **F-U4-03** | OTHER THAN | **Historical / closed — the R1 precedent.** `reject_whole_blocks` propagated one rejected chain to its *whole block*, so a rejection took chains that wrote no contended slot; the fix **deleted** the operation rather than narrowing it (C248) | the native relation was keyed on the host block (`NativeRelations::conflicting`), so at an epoch boundary every concurrent pair conflicted → the rejection closed over the block → chains died with their host | (closed) the operation no longer exists; the relation is on the chain (`DeployChainIndex::native_effects`) | Terminal | **R1** (worked precedent) | casper/src/merging.rs::a_rejected_boundary_chain_does_not_take_its_blocks_other_chains |
| **F-U4-04** | PART OF | **Historical / closed — the second R1 precedent, and it came from #281's review, not from this pass.** A block's native effects were drained **one action per slot, credited to that slot's last writer**, so when two deploys of one block wrote the same slot the earlier deploy's write was a value no chain could reconstruct | `NativeStoreAction`'s drain kept one action per key (the trie refuses two), so the sidecar's per-chain effects held the **last** writer only → had resolution rejected that later chain and kept the earlier, the merged state could not have rebuilt the earlier's value: rejecting one chain would have silently dropped a *different* deploy's write, one layer below the defect this fix was for (and I2 could not see it, the earlier chain's slot set already having been emptied) | (closed) `Slot` carries per-deploy write **history** now, and the drain produces two views — `by_deploy`, each deploy's own last write per slot, and `all`, the checkpoint's one action per slot | Terminal | **R1** (worked precedent) | rspace/src/native_store.rs::two_deploys_writing_one_slot_keep_their_own_writes |
| **F-U4-05** | MORE | **A type whose order disagreed with its equality made two distinct chains one key** — `DeployChainIndex` ordered by `(host_block, post_state_hash)` and compared by `deploys_with_cost`, which Rust forbids because `BTreeMap`/`BTreeSet`/`sort` read the order as the identity | the port carried the Scala split deliberately and **pinned it as a known hazard** ("visible rather than latent"); the chain-level native relation is what made it fire on an ordinary block, since two chains of one block share both host and post-state → a set of chains silently held one of them, and the dependency map it built held a key whose own value looked that key up again | realized **twice**: as a hang (how it was found — CI's job limit, not a failing assertion) and, with the loop fixed alone, as a merge that keeps one of two distinct chains — a **silent** lost chain | Terminal | **R1** (one key for `Eq`/`Ord`/`Hash`) | casper/src/merging.rs::a_chains_order_agrees_with_its_equality |
| **F-U4-06** | PART OF | **A finalised tuple-space write is dropped by a later merge** and the deploy id is carried in later blocks' `rejectedDeploys` | the routes were: a stale winning claim from `max_by_key((height, id))` over the finalisers' `fringe_state_hash` (R1); a finalised block classified as a non-descendant fork and its chain force-rejected at the **fringe** merge (R2); the finaliser's rejection set carried forward union-style beside a boundary `blockHash ++ 02` CloseBlock id (R6) | **Closed by construction 2026-11-20.** `choose_base_claim` refuses a disagreement (the certified base still wins); `from_fringes_guarded(Fringe, …)` names no fork blocks, because every conflict-scope block of that merge is in `seen(merge_fringe)`; `finalised_floor` refuses a rejection hosted in a block the fringe merge finalises. The decision trace (`MergeTrace`, emitted under `RNODE_TRACE_DIR`) carries the claims, base source, scopes, fork set, rejected hosts and the predicate results. The pre-fix failure is retained in `spec/audit/evidence/rc1-local-20261120-0669419/` and `…/rc1-merge-retention-20261120/`; the next claim run is the confirmation | Terminal | **R1** | casper/src/merging.rs::a_fringe_merge_never_names_a_fork |

**Table C — law coverage**

| deviation | law that captures it, or the law owed | why |
|---|---|---|
| U4-06 | Law 113, extended (`Rchain.FinalizedMerge`, `Rchain.MergeScope`) | the retention clause is proved; the guard is the definition: `pickBase` returns `none` on disagreement and `pickBase_agrees` is the consequence; `guardedForkBlocks true = ∅` (`finalising_merge_has_no_forks`); `guardedRejected` excludes the accepted set (`a_finalised_deploy_is_not_in_the_ledger`). The Rust witnesses are `choose_base_claim`, `from_fringes_guarded` and `finalised_floor`. |

### U5 — LFS sync & join / bootstrap

**Design intent.** A node with no state restores a consistent prefix (the finalized fringe plus
tuple-space) from a peer, then replays its own blocks to the same state hashes the rest of the network
holds.

**Guide words.** row: NO, REVERSE · folded: AS WELL AS → MORE, OTHER THAN → REVERSE, BEFORE → EARLY, AFTER → LATE · owed: PART OF, LATE, EARLY, MORE, LESS

No word is vacuous at this node — the acceptance sheet's §1 U5 has an empty vacuous set and was flagged
for a second pass for exactly that reason. The folds are its folds. **This node carries the R3 gap.**

### Table A — deviations

| ID | Guide word | Deviation | RCA → causal chain | Current behaviour | Class | Disposition | Falsifier |
|---|---|---|---|---|---|---|---|
| **F-U5-01** | NO | **There is no reset-and-resync path for a running node.** `NodeSyncing` is entered only at boot, when the DAG is empty; once running, a permanent divergence has no way back but deleting the shard data dir by hand | the boot guard is an `if` chain — `repr.dag_set.is_empty() && standalone` → genesis, `else if repr.dag_set.is_empty()` → `NodeSyncing::new` (`casper/src/engine/node_launch.rs:249`, `:265`), `else` → straight to `NodeRunning` (`:316`) — and `NodeSyncing::new` is called **nowhere else**; a running node that diverges stays in `NodeRunning` and permanently refuses the block and its descendants (`casper/src/multi_parent_casper.rs:883`, neglected-invalid rule), while `populate_dag` is reachable only from the sync task the boot branch starts (`casper/src/engine/node_syncing.rs:515`) | **The failure it is about has since been designed out — see §8.** The producer was retired, not guarded (the fringe-record `min` tie-break, law 66/67/68); the merge became a pure function of the parent set, so a *view* difference no longer diverges at all; and three instruments built to re-create the state could not (§110, §113) — the last producing the divergence and the spent budget 96 times and then finding no anchor to rewind to. So the arm's being unrun is the hardening rather than a gap. **And the node's own behaviour where the state is reachable:** loud (`log.warn` per refused block) and **permanent** — unless the node resets itself. **The acting half landed 2026-10-11 (#325, register C274, law 53c)**: with `casper.self-reset` on, a spent restore budget raises a reset — rewind to the last finalised block, remove the dropped bodies, reset the runtime to that state, restart the catch-up walk from the anchor (row 168's numbers are the dry run's, now also the action's). It refuses where it cannot name a height, and stays off by default. ****Not owed — unstatable, and that is the honest treatment.** The deviation this row names (*there is no reset-and-resync path*) is **closed**: the path landed, and its falsifier is the crash-repair test above. What is *not* closed — and is **not owed either** — is the *arm*: the claim *a diverged running node re-enters sync* has no **statable failure mode on this build**. The producers it had are gone (the fringe-record tie-break retired with law 66/67/68; the merge is now a pure function of the parent set), and three instruments built to re-create one could not (§110, §113 — the last producing the divergence and the spent budget 96 times and then finding no anchor to rewind to). **A failure mode nobody can name is a nebulous risk, not a register item**: this repository's own rule is that a statement nothing can falsify is not a statement (the register's `vacuous` status), and an item that cannot be reproduced, named or falsified is that shape. It is therefore recorded as a risk and kept out of the debt. What *is* verified is the backstop's own pieces — the durable half, the crash marker, the boot repair, the fatal stop and the ordering (laws 72–76, `casper/tests/reset.rs`); the `apply`-level wiring remains read rather than run. | Terminal / Unrestorable | **R3** (owner: **#328**) | `casper/tests/reset.rs::a_crash_after_the_rewind_is_repaired_at_boot_by_the_marker` |
| **F-U5-02** | REVERSE | **The divergence has no inverse.** The refusal rules are absorbing: the only local undo is capped at three attempts and then the refusal is permanent for the process lifetime | `restore_is_warranted` requires `stored.restore_attempts < RESTORE_ATTEMPT_LIMIT` (`casper/src/multi_parent_casper.rs:478`, the constant `= 3` at `:434`), the count is persisted so it survives restart (`:430`), and `restore_divergent_justifications` (`:652`) is the only rule that could clear the refusal — after three it never fires again | loud, bounded, and then **absorbing** (C173's shape: `Persistent`) | Terminal / Persistent | **R3** | spec/Rchain/Casper/Stranding.lean::the_refusal_is_persistent — *the guard on the fix*: the theorem is stated over the rule set **without** a restoring rule, so adding one (which is what R3 is) reddens it by construction |
| **F-U5-03** | NO | **The block walk consumed a key before checking the block, and no request selected it again.** One refused answer — a forged or corrupt body — moved a `Requested` key to `Received`; `get_next(resend)` re-asked only `Init`/`Requested`, so no transition could ever make the key `Done` and `is_finished` (which requires the request map empty) could never hold. An answer that overtook its request turn was dropped for the same gate | `validate_received_block` called `guard.received` **before** `validate::block_hash` (`casper/src/engine/lfs_block_requester.rs:73-108`); `received` moved `Requested -> Received` (`casper/src/engine/mod.rs:146-147`); `get_next` selected `Init`, or `Requested` on a resend, **never `Received`** (`:102-114`); `is_finished = latest.is_empty() && d.is_empty()` (`:178-180`). The same counts appeared live (3 finished of 28), but a controlled A/B (2026-10-25) found that instance was **inbound reachability**; this defect is the shape the state admits and the code path a refused body reaches | before the fix **silent**: the walk failed after three idle rounds reporting only a count, so the log could not distinguish init/requested/received. After the fix: the key is not consumed until the body passes, a rejection resends immediately, a resend re-asks `Received`, and the give-up error names the breakdown and the peers that never answered | Void (a key no step can complete, law 51) | **R1** — the stranded key is no longer reachable: validate-before-consume and a resend that re-asks `Received` (Law 81, `Rchain/Sync/Join.lean`; #457, register **C337**) | `casper/src/engine/lfs_block_requester.rs::a_mature_chain_join_completes`, `::a_forged_body_does_not_consume_the_key_and_is_re_requested`, `casper/src/engine/mod.rs::resend_re_requests_a_received_key`, `spec/Rchain/Sync/Join.lean::the_written_walk_cannot_finish_from_a_stranded_key`; devnet arm in `spec/audit/evidence/n457-mature-join-20261025/` (a reset validator restored a 28+ block chain in 39.3 s, sync cleared, no failures) |
| **F-U5-04** | REVERSE | **The join path trusted the bootstrap's per-block fringe metadata.** `populate_dag` copied each `BlockFringe` into `BlockMetadata`; `dag.insert` used the `fringe` for `member_of_fringe`/`fringe_diff`, and `close_block` folds `fringe_state_hash` into the epoch seed. A row the block's own justifications do not derive was written as the block's history | `casper/src/engine/node_syncing.rs::populate_dag`'s `fringe_of.get(&hash)` arm built the metadata from the wire with no check; `dag.insert` (`:771`) then writes `BlockMetadata`, whose `fringe`/`fringe_state_hash` the validators' `get_pre_state_for_parents` and `close_block` read | before the fix **silent**. After: the derivable `fringe` must equal the fringe the finality gate derives from the block's justifications and bond map (refused when it does not); ancestry rows for undownloaded or duplicated blocks are refused. The fringe's **state hashes** (root and per-block) are not derivable on this path — they are kept and logged, and are **C339** | REVERSE (the peer chooses a value the block does not carry) | **R1 + R2** — the derivable field is refused and the residual is logged and named (Law 83, `Rchain/Sync/Trust.lean`; **C338 closed**, **C339 open**) | `casper/src/engine/node_syncing.rs::an_ancestry_fringe_that_is_not_the_derived_fringe_is_refused`, `::an_ancestry_entry_for_an_unknown_block_is_refused`, `spec/Rchain/Sync/Trust.lean::a_lying_ancestry_state_hash_changes_replay` |

**F-U5-02 is the programme's sharpest instrument.** The Lean module is named `Stranding.lean`, and its
own comment records that `the_refusal_is_persistent` is *false by construction* once a step unmarks in
the relation. So the R3 fix has a falsifier that is red on the old behaviour **before it is written** —
which is the plan's verification requirement, already satisfied.

**Corrected 2026-10-10 (#320).** The sentence above was written as though R3's *first* fix would do the
reddening. It did not, and it cannot: the reddening came from **#125's restoring rule**
(`restore_divergent_justifications`, modelled as `restoreStep`, the exact inverse of `strandStep`), and
`the_refusal_is_not_persistent_once_a_rule_restores` is that falsifier *already fired*. **#320's step is
not an unmark** — a reset does not clear a refusal, it discards the state the refusal was about and
re-enters sync below it — so on the `Strand` model (`failed : List Nat`) it is a **prefix** step, a
coarsening, not the inverse. Reddening `the_refusal_is_persistent` by adding a rewind would therefore be
a false falsifier: it would assert a rule the port does not have for that hash. What the model owes for
#320 is a step **and** a theorem of its own (`rewindStep`, `the_refusal_is_not_persistent_once_a_rule_
rewinds`), **guarded by the anchor precondition** — because an unguarded `rewindStep` would certify a
relief the port deliberately withholds in one of its two arms. **Delivered 2026-10-11**: `rewindStep`,
`strandSystemRewinding`, `the_refusal_is_not_persistent_once_a_rule_rewinds` and the guard
`a_rewind_is_not_available_without_an_anchor` are in `Stranding.lean` as law 53 clause c, and register row
**C274** records it.

### U6 — Bonding, epoch boundary, PoS

**Design intent.** A bond or withdrawal takes effect exactly once, at the next epoch boundary, on every
node identically.

**Guide words.** row: EARLY · folded: LESS → NO, PART OF → NO, BEFORE → EARLY, AFTER → LATE · vacuous: REVERSE · owed: NO, MORE, AS WELL AS, LATE, OTHER THAN

The REVERSE vacuity is the acceptance sheet's (§1 U6: no inverse transition exists — a bond cannot debit
the pool, and finality/state undo is a stated deferral).

### Table A — deviations

| ID | Guide word | Deviation | RCA → causal chain | Current behaviour | Class | Disposition | Falsifier |
|---|---|---|---|---|---|---|---|
| **F-U6-01** | EARLY | At an epoch boundary the concurrent boundary chains each compute a pot, and **which sibling's effect survives still depends on which chains are in scope** — so a boundary that carried a deploy computes a different pot from its empty siblings | C248 moved the native relation onto the chain and deleted `reject_whole_blocks`, which stopped the *whole-block* loss; the boundary chains *themselves* still contend, so the merged pot is scope-dependent (C248's residue clause 1, stated there as "Aria's criterion 2 is NOT met and must not be read as met") | loud only if a violation lands in `MergeReport`; the scope-dependence itself is **unreported**. **The arrival-order half is measured, and it is not a fork** (§102, 2026-10-11): with one block set in two orders the round snapshot really differs (`{a2,b1}` vs `{a2,b2}`) and `MergeScope::from_dag` really gives two scopes for it — but a block carries its own justifications and every node derives its pre-state from those, so the two nodes derive the *same* scope for each block. What differs is what a node would **propose**, not what it computes. What is left here is the boundary-chain contention itself | Split | R1 | `casper/tests/merge_determinism.rs::an_arrival_order_moves_the_round_snapshot_and_not_the_scope_a_block_derives` — and what it does **not** reach is named in §102: a boundary chain that carried a deploy against its empty siblings, which needs an epoch-running fixture |

### U7 — Deploy pool, gas & admission

**Design intent.** A deploy is admitted once, held while valid, included exactly once or expired; the
cost of admitting is bounded per unit time.

**Guide words.** row: LATE · folded: NO → MORE, AS WELL AS → LESS, AFTER → LATE · vacuous: OTHER THAN · owed: MORE, LESS, PART OF, REVERSE, EARLY, BEFORE

The OTHER THAN vacuity is the acceptance sheet's (§1 U7: the signature verifier refuses any non-canonical
spelling, so a deploy cannot be admitted under a sig the pool keys on *other than* the one `repeat_deploy`
dedups on).

### Table A — deviations

| ID | Guide word | Deviation | RCA → causal chain | Current behaviour | Class | Disposition | Falsifier |
|---|---|---|---|---|---|---|---|
| **F-U7-01** | LATE | **A deploy expiring at the boundary can make the proposer reject its own block and stall permanently** (#284, found by the #144 campaign's void arm) | the frozen campaign at `74cda38f1` processed 95–99 of 200 deploys and exposed a deploy-expiry boundary wedge; the proposer's own self-validation then refuses the block it just built, which is the shape the 2026-10-08 witness records as `the block's rejected-deploy set does not match its parent` | **closed by #284 / PR #285** (`bbb63ccad`): `casper/src/validate.rs::deploy_expired_at_block` is the single boundary predicate, used by both selection and validation; the tests pin both sides of the boundary | Historic | R2 | casper/src/blocks/proposer/proposer.rs::expiry_boundary_selection_and_validation_advance_together, casper/src/validate.rs::deploy_expiration_boundary_is_inclusive |

**A hypothesis, stated as one.** #284's mechanism and the `#106` self-validation failure in the
2026-10-08 witness share a shape — a block whose rejected-deploy set disagrees with its parent — and #280
remains open on that failure. This pass does **not** claim they are one defect; the falsifier that would
settle it is #280's log at `#100–#106`, which the witness partly supplies (§6).

### U8 — Wire protocol, transport, discovery

**Design intent.** A message from a bounded-adversary peer is authenticated, bounded in size and rate, and
cannot make the node do unbounded work.

**Guide words.** row: PART OF, MORE, NO · folded: LESS → MORE, OTHER THAN → PART OF · owed: REVERSE, AS WELL AS, BEFORE, AFTER, EARLY, LATE

No word is vacuous at this node — the acceptance sheet's §1 U8 contests its own REVERSE vacuity (CH-U8-02)
and records a candidate deviation instead; this pass does not reopen it. The folds are its folds.

### Table A — deviations

| ID | Guide word | Deviation | RCA → causal chain | Current behaviour | Class | Disposition | Falsifier |
|---|---|---|---|---|---|---|---|
| **F-U8-01** | PART OF | **`send_to_validate` swallowed a store-read error** — an unreadable block in the batch was dropped with no log, no re-queue and no counter. **The class was wider than this row**: the rule the fix motivated found **five more sites** of "an awaited read whose error is erased into an absence", all fixed, and it now gates (C251) | `block_store.get(&[*hash]).await.ok()` discarded the `Err`; only `Some(block)` reached `put_to_incoming_queue`, so the hash was consumed by the batch and never re-requested. **Fixed**: the read propagates and the caller logs it — the third site of **C67's class**, beside `parents_not_stored` and `not_validated`. The other five (`block_receiver`'s `contains`, the LFS pump, the genesis read a joiner uses, and two in `multi_parent_casper` including the restore rule) are fixed the same way: **log the error, keep the branch** | **was silent** — no `log` call at all on the error arm. **Now loud**, and the *shape* is gated: `tools/audit-type-system.sh`'s `silent` class carries `\.await…\.ok\(\)` and `\.await…\.unwrap_or_default\(\)` as **hard** violations with no allow-list, so a new instance fails the build rather than being found by the next audit | Terminal | R2 | casper/src/blocks/block_receiver.rs::a_store_that_cannot_be_read_is_not_a_parent_with_nothing_to_re_send/tools/audit-type-system.sh |
| **F-U8-02** | MORE | **A full ingress queue drops the block with a warning** — `try_send(...).is_err()` covered "full" and "receiver dropped" alike | the BlockMessage and HasBlock arms now distinguish tokio's `TrySendError`: a **full** queue re-admits the hash in the block retriever (which requests it from the peer) instead of dropping it; a closed receiver is still logged and dropped | a full queue now re-requests; the bounded queue remains `MAX_PENDING_BLOCKS`, and the retriever path is the back-pressure | Terminal | R2 | casper/src/engine/node_running.rs::a_full_ingress_queue_re_requests_the_block |
| **F-U8-03** | NO | **The block retriever forgot a hash at capacity** — `CapacityReached` returned the state unchanged | `admit_hash` now records a capacity refusal in a bounded overflow queue with its source peer, increments `capacity_refusals`, and `ack_received` re-admits the oldest retained hash when a slot frees | a capacity-reached hash is retained and re-requested; the overflow itself is bounded at 4,096, so it cannot become a second unbounded map | Terminal | R2 | casper/src/blocks/block_retriever.rs::a_capacity_refused_hash_is_retained_and_readmitted |

### U9 — State, storage & DAG residency

**Design intent.** The DAG and its stores retain exactly what the liveness and finality rules may still
need, at a residency an operator can size for.

**Guide words.** row: MORE, PART OF · folded: NO → MORE, AS WELL AS → MORE, REVERSE → MORE, OTHER THAN → MORE, EARLY → PART OF, BEFORE → PART OF, AFTER → LATE · owed: LATE, LESS

The folds are the acceptance sheet's (§1 U9 — absence of a release path *is* the over-retention; the
leaf-before-root commit *is* the partial-atomicity deviation). Its own LESS reason is recorded there as
false and reopened as `owed` here rather than inherited.

**A note on scope.** The acceptance sheet's node list has no *process-resource* node, so this pass rows
the node's retention and resource bounds here as well. The memo caches, the lock's poison policy and the
blocking pool are not stores — but they are the same question the design intent asks ("at a residency an
operator can size for"), and a node that dies of any of them reaches TE-4 identically.

### Table A — deviations

| ID | Guide word | Deviation | RCA → causal chain | Current behaviour | Class | Disposition | Falsifier |
|---|---|---|---|---|---|---|---|
| **F-U9-01** | MORE | **The global insert lock was held across all store I/O and both representation locks**, so one slow insert serialized *all* block admission | `insert` now reserves the block hash and `(sender, seq_num)` under the global lock, releases it for the deployer-index/metadata/deploy-store writes, and reacquires only for the representation commit; the pending-hash and pending-equivocation cells keep the H-1 and duplicate checks atomic across the gap | a slow store no longer holds the global admission lock through its I/O; the representation commit remains serialized | Drift → Terminal | R2 | casper/src/dag.rs::insert_does_not_hold_the_global_lock_across_store_io |
| **F-U9-02** | PART OF | **`update_metadata` held the representation write lock across a store read**, against the discipline `insert` documents | the guard was taken before `repr.height_map = self.block_metadata_store.height_map().await`; the store read is now hoisted before the guard, and the whole body is serialized by `self.lock`, so the read-after-add ordering is unchanged | a guard-scope source lint now pins the read-before-write order | → Terminal | R2 | casper/src/dag.rs::update_metadata_reads_height_map_before_the_write_guard |
| **F-U9-03** | MORE | **A poisoned-lock recovery was invisible.** The recovery itself is **deliberate** — `shared/src/lock.rs`'s module doc and `spec/TYPE-SYSTEM.md` §3.2 record it as the remedy that closed the port's production panic sources, so "refuse the torn state" is **not** the intent and this row does not claim it. The deviation is the **event**: a poison means a panic happened while shared state was held | `rlock`/`wlock`/`mlock` (`shared/src/lock.rs:79`, `:84`, `:89`) each recover via `PoisonError::into_inner`; the stores funnel through these accessors, so the policy is one function rather than a scatter. **Fixed at the source**: a process-wide counter and `poison_recoveries()` (`shared/src/lock.rs:48`) | **was silent**; **now counted and published** — `poison_recoveries` on the operator status (`/api/v1/status/operator`; public until W-N3-01 moved it, 2026-10-13), read from the process-wide counter at the node's status gather | Terminal | R2 | shared/src/lock.rs::a_poisoned_recovery_is_counted |
| **F-U9-04** | MORE | **The memo caches have no count bound** — the radix read/write caches and the hot-store channel memo grow until a checkpoint clears them, in a struct with no eviction path | `RadixTreeImpl`'s `cache_read`/`cache_write` are plain `HashMap`s (`rspace/src/history/radix_tree.rs:152`), the write cache cleared only at the end of `save_and_commit` (`:660`) and the read cache only from `RadixHistory::process` (`rspace/src/history/instances/radix_history.rs:73`); the channel memo is a `HistoryStoreCache` behind a `Mutex` with **no** `clear` method (`rspace/src/hot_store.rs:80`, `:137`), dropped only when the whole `InMemHotStore` is rebuilt at `create_checkpoint`/`reset`/`revert_to_soft_checkpoint` (`rspace/src/rspace.rs:627`, `:649`, `:702`) | not loud: the growth is invisible until memory is exhausted (TE-4) | Drift | R2 | owed: a count bound per cache, with the bound as an observable |
| **F-U9-05** | MORE | **The blocking pool is uncapped** — `spawn_blocking` runs on tokio's 512-thread default, each thread on the runtime's 32 MiB stack | the runtime is built without `max_blocking_threads` (`node/src/main.rs:91`; `thread_stack_size(32 * 1024 * 1024)` at `:92`), the setting appears **nowhere** in the workspace, and the production sites are `node/src/runtime/node_main.rs:45`, `:69` | the runtime is built with `max_blocking_threads(blocking_thread_cap(workers))` (16..=64, 32 MiB × cap worst case); a bound, not a measured optimum | Drift → Terminal | R2 | node/src/main.rs::the_blocking_thread_cap_is_bounded |

### U10 — Operator surface

**Design intent.** An operator can observe block production, finality and the proposer-halt state, and
restart the node back to the same chain state.

**Guide words.** row: NO, AFTER, OTHER THAN · folded: REVERSE → NO, EARLY → LESS, AS WELL AS → PART OF, BEFORE → LATE · owed: MORE, LESS, PART OF, LATE

No word is vacuous at this node (the acceptance sheet's §1 U10 has none; its BEFORE/AFTER fold is
contested there in CH-U10-03 and this pass does not reopen it). The folds are its folds.

### Table A — deviations

| ID | Guide word | Deviation | RCA → causal chain | Current behaviour | Class | Disposition | Falsifier |
|---|---|---|---|---|---|---|---|
| **F-U10-01** | NO | **The wedge had no machine-readable surface**: the finality-stall *reason* (`NoAdvance`'s three exits) was log-only, so `/api/status` could not say *why* finality had stopped | `describe_no_advance` (`casper/src/interpreter_util.rs:588`) had exactly one call site, the rate-limited warn beside it; the reason is carried on `ParentsMergedState.finality_stall` (`casper/src/merging.rs:419`, assigned `casper/src/multi_parent_casper.rs:347`) and reached no response type — `ApiStatus` (`node/src/api/dto.rs:74`, since 2026-10-13 the operator half `OperatorStatus` at `node/src/api/dto.rs:137` — the public status no longer carries it, W-N3-01) had no field for it. **Fixed**: a second cell written on **every** observation — *not* the log's rate limiter, because a surface inheriting that would report a stale reason for up to `STALL_LOG_INTERVAL` heights, exactly while an operator is looking — exposed as `finality_stall` and `finality_stall_episodes` (`casper/src/interpreter_util.rs:313`, `:333`) | loud (`log.warn`, rate-limited, re-firing on change) and **only** in the log; **now** on the surface a probe can ask, with the numbers that make it a diagnosis. **Refined 2026-10-10 (#318, register C273):** the counter this row exposed counted every single refusal, and on a producing net most blocks are refused — so it read as an alarm while liveness was fine. It now counts a *sustained* run (twice the partition, from the gate's own payload), reports `finalityStalled` for "stalled now", and says in the reason string which partition the layer was partial against | Terminal | R2 | casper/src/interpreter_util.rs::a_stall_is_a_run_of_refusals_and_the_run_scales_with_the_partition/node/src/api/conversion.rs::to_api_status_maps_fields |
| **F-U10-02** | AFTER | **The halt is sticky and not persisted**, so a restart makes the surface forget a halt it just reported | `ProposeHealth` is five `Arc<Atomic*>` fields (`casper/src/api/block_api.rs:101`); `note_timer_halted` is the only write (`:148`, called from `node/src/runtime/node_runtime.rs:1791`) and there is **no `store(false)` anywhere**; the process reads a fresh `false` after a restart. **The row is not closed by the 2026-10-13 work, and the first draft of that work said it was**: `autopropose_timer_halt_episodes` (`casper/src/api/block_api.rs:76`) is an in-memory counter, so it too is `0` after a restart, and the ambiguity this row names — `false` on a node that never halted versus `false` on one that halted and restarted — is untouched. Its fix is a **durable record on the halt path**, the shape the reset marker already has (`ResetMarker`, `block-storage/src/dag/dag_storage.rs`) | loud while the process lives; **forgotten after a restart** — an operator restarting to clear an alarm gets a false all-clear. **Closed 2026-10-14**: the halt is a durable record, **obeyed** — `HaltRecord` (16 fixed bytes, one reserved key beside the reset marker's in the store they share, `block-storage/src/dag/dag_storage.rs`) is written where the timer halts (`node/src/runtime/node_runtime.rs`), read at boot and seeded into the shard's cell, and a shard under it **does not start its timer**; the surface carries `autoproposeHalt { at, durable }` so "unknown" is distinguishable from "never halted"; and the one way out is `POST /api/v1/autopropose/resume` on the admin listener, which clears the record and wakes the parked timer in-process | Historic | R2 | casper/tests/reset.rs::a_halt_written_before_the_restart_is_read_at_the_next_boot/node/src/runtime/node_runtime.rs::a_halted_timer_does_not_tick_until_the_halt_is_cleared |
| **F-U10-03** | OTHER THAN | **`[pos]` diagnostics bypass the log sink** — three sites write to stderr with `eprintln!`, not the `Log` source, so they are outside rate-limiting, log routing and any scrape | `casper/src/blocks/proposer/proposer.rs:232`, `:861`, `:897` all call `eprintln!` where the module has a `log` in scope | loud on the terminal, invisible to every surface that reads the `Log` sink | —  | R2 | owed: route the three `[pos]` sites through the module's `Log` source |

### U11 — The reset request's lifecycle

**Design intent.** A spent restore budget raises exactly one request for a shard; the request reaches the
driver that can act on it; and it is consumed only at the point of commitment, so a failure before any
durable effect leaves it actionable rather than spent.

**Guide words.** row: NO, AS WELL AS, EARLY · folded: MORE → NO, LESS → NO, PART OF → NO, AFTER → NO, OTHER THAN → AS WELL AS, BEFORE → EARLY, LATE → EARLY · vacuous: REVERSE (the lifecycle is one directed sequence — raise, deliver, take, act — so there is no inverse to deviate from)

The consolidation is the node's own. A request that cannot name a height is not raised at all
(`reset_decision`'s two refusing arms), so PART OF and LESS collapse into "no request"; an out-of-order
delivery (BEFORE, LATE, AFTER) is the same failure as no delivery; and MORE is *not* a deviation — a
second request while one is pending changes nothing that matters, because `notify_one` **stores a permit**
when no driver is waiting, so the first request's single wake is not lost. (That the guarantee rests on
the primitive's permit retention rather than on this module is why it is folded here and stated, not
left to be rediscovered.)

### Table A — deviations

| ID | Guide word | Deviation | RCA → causal chain | Current behaviour | Class | Disposition | Falsifier |
|---|---|---|---|---|---|---|---|
| **F-U11-01** | NO | **A request raised before a driver is installed was stranded**: the detector records it, but nothing wakes a driver, and the later request that would re-wake it is refused because the slot is already occupied | `request_reset` stores the request and notifies only when a waker is present (`casper/src/interpreter_util.rs:429-441`) → before #340 `install_reset_waker` overwrote the cell without observing the pending slot (`:423-425`), and a duplicate request returns `false` at the `slot.is_some()` guard (`:432`) *before* any notify → a request raised between a detector scan and the waker's installation had no wake at all | **loud** (the detector's `log.error` fires) but the node never resets; **closed 2026-10-13 (#340, register C275)**: installation now takes the request lock before the waker lock and notifies when the slot is occupied | Drift | R2 | casper/src/interpreter_util.rs::a_reset_request_is_raised_once_taken_once_and_wakes_the_driver |
| **F-U11-02** | AS WELL AS | **The cells were process-global while the reset state is per-shard**: a request raised in shard A woke whichever shard installed the waker last | `RESET_REQUEST`/`RESET_WAKE` were process statics, and `install_reset_waker` runs once per shard (`casper/src/engine/node_launch.rs`, from the shard loop at `node/src/runtime/node_runtime.rs`) — so the last shard won and `take_reset_request` consumed A's request for B | silent: shard A never saw its own request; shard B refused it (A's anchor is not in its block store). **Closed 2026-10-13 (C280)**: both cells are keyed by the shard's lane (`ShardId::to_string()`), so a request reaching another shard's driver is unrepresentable rather than refused — and with the fatal stop of F-U12-03 landed, a misdelivery that refused would have been a whole-node kill | Drift | R1 | casper/src/interpreter_util.rs::a_reset_request_is_raised_once_taken_once_and_wakes_the_driver |
| **F-U11-03** | EARLY | **The request is consumed before the act**: `act_on_reset_request` took it, then `perform_reset` could fail before touching any store (the anchor body may be absent), spending the request with nothing done | `take_reset_request()` was the first statement; the anchor read that can fail was inside `perform_reset` | loud (`apply` returns the error) but the request was gone and there was no in-process retry; recovery was a restart, re-derivable only because `restore_attempts` is persisted. **Closed 2026-10-13 (law 73, C276)**: the act peeks (`reset_request()`), runs the anchor pre-flight, and only takes the request once `perform_reset` has returned — so a failure that destroyed nothing leaves the request pending and the detector's next scan can act on it | Unrestorable | R2 | casper/tests/reset.rs::a_reset_request_rewinds_the_stores_when_the_switch_is_on_and_does_nothing_when_it_is_off |

### Table C — law coverage

| deviation | law that captures it, or the law owed | why |
|---|---|---|
| U11-01 | law 53c (`rewindStep`, `strandSystemRewinding`) | the rewind's *availability* (anchored) and *effect* (a refusal is removed); the delivery half is Rust-only and not a state relation |
| U11-02 | **R1 — unrepresentable, and no theorem is owed.** The lane *is* the key (`ShardId::to_string()`), so "a request raised for shard A is taken by shard B" has no state to write; a per-lane model would make the bad state unwritable, and a law about an unwritable state restates its own definition — the register's `vacuous` status, which exists to stop exactly that | the shard lane is a Rust partition, and the doctrine is to make the bad state unrepresentable rather than to guard (or prove) against it |
| U11-03 | owed, and written first as law 73: **a raised request is not spent until the act commits** | idempotent retry of a pre-commit failure — law 53c models the rewind as an *effect*, not as a retryable transaction |

### U12 — The durable rewind (metadata, bodies, marker)

**Design intent.** A rewind either completes and is recorded, or is repaired at boot — never half-applied
and unrecorded — and the bodies it drops go with the metadata so nothing can serve or re-inject them.

**Guide words.** row: PART OF, AFTER, NO · folded: MORE → PART OF, LATE → AFTER, EARLY → PART OF, LESS → PART OF, BEFORE → PART OF, AS WELL AS → PART OF, OTHER THAN → PART OF · vacuous: REVERSE (a rewind is a one-way truncation)

### Table A — deviations

| ID | Guide word | Deviation | RCA → causal chain | Current behaviour | Class | Disposition | Falsifier |
|---|---|---|---|---|---|---|---|
| **F-U12-01** | PART OF | **The rewind is two store operations with no transaction between them**, so a crash between them leaves bodies the DAG does not hold — the receiver's own re-injection set | `drop_above` rewrites `block-metadata` in the `dagstorage` LMDB environment while `block_store.delete` removes bodies from the separate `blockstorage` environment (`casper/src/storage.rs:47-56`; no cross-store batch or two-phase commit exists anywhere in `shared/src/lmdb.rs` — **superseded 2026-10-30, C350**: `shared/src/lmdb.rs::put_across` writes two databases in one transaction, and the body/disposition pair uses it; the rewind's pair still spans environments and still uses the marker) → the window → **closed 2026-10-11 (#328, C274)**: a two-phase `ResetMarker` brackets the pair and `resume_after_reset` repairs a `Rewinding` at boot | **loud and repaired**: the marker is read at boot, the rewind re-applied, and the bodies purged by predicate (`casper/src/engine/reset.rs:105-186`) | Drift | R3 | casper/tests/reset.rs::a_crash_after_the_rewind_is_repaired_at_boot_by_the_marker |
| **F-U12-02** | AFTER | **The marker's lifetime is unbounded on a node that cannot catch up**: it is cleared only when the catch-up frontier passes the anchor, so a node that resets and never catches up re-enters the boot guard at every restart | `clear_reset_marker` has exactly one caller, `run_catchup`, and only when `frontier > marker.height` (`casper/src/engine/catchup.rs:276-296`); a walk that times out or ends below the anchor leaves it → intended (the doc says the condition is the walk's result, not its exit reason) — but the residue is a durable artifact that outlives its reset with no bound and no surface | loud (the boot guard warns each time) and **unbounded**: nothing reported how long a marker had stood. **Closed 2026-10-13 (C287, §111)**: the marker is on the status surface — `resetMarker` renders its phase, anchor and height, written by every marker write, read and clear (`casper/src/dag.rs`) so it cannot go stale behind the store — and a standing marker read beside `unrestorableRecords` and a height that does not move is the operator's signal that the repair is not converging | Historic | R2 | casper/src/interpreter_util.rs::the_reset_marker_surface_follows_the_store |
| **F-U12-03** | NO | **A failed reset does not stop the node**: the "fatal on purpose" error is a `return Err` from a task nobody joins, so the block receiver, processor, proposer and API keep serving a node whose stores may have moved under a view that was not rebuilt | `engine::reset` propagates its error (`casper/src/engine/reset.rs`) and the spawn wrapper only logs it (`node/src/runtime/node_runtime.rs`), while `main`'s wait selects on the listeners and a signal only (`node/src/main.rs`) — so the process does not end and the other tasks are not signalled. The same gap makes the LFS terminal path's "this node is stopping" (`casper/src/engine/node_launch.rs`) a logged sentence | loud (the line is logged) but **not a stop** — the outcome the reset's own comment says must not happen. **Closed 2026-10-13 (C279)**: `shutdown::report_fatal` sets a latch the wrapper writes and `main`'s wait selects on, so a failed reset — and the terminal path that shares the sentence — stops the process without draining | Terminal | R2 | node/src/runtime/shutdown.rs::a_reported_fatal_resolves_the_wait_with_the_first_reason |

### Table C — law coverage

| deviation | law that captures it, or the law owed | why |
|---|---|---|
| U12-01 | **law 72**, a completion record brackets every durable effect (`Rchain/Durability.lean`) | `rewindStep` (law 53c) gives the rewind's *effect*; law 72 gives its *durability* |
| U12-02 | **law 72b**, the release condition — a record may be released only from the completed phase | law 72 states that the record is written and what it brackets; 72b states when it may be cleared, and the unguarded mutant is the falsifier |
| U12-03 | owed, and written first as **law 76**: a concluded stop stops (`Rchain/Stop.lean`) | the fault's response is the process's own liveness, stated over law 51's system |

### U13 — The runtime root

**Design intent.** When the reset completes, the runtime's durable root names the anchor's state, so the
node validates and serves from the state it rewound to.

**Guide words.** row: AFTER, PART OF · folded: LATE → AFTER, EARLY → PART OF, NO → PART OF, LESS → PART OF, MORE → PART OF, BEFORE → PART OF, AS WELL AS → PART OF, OTHER THAN → PART OF · vacuous: REVERSE (the root is a single pointer, not a directed operation)

### Table A — deviations

| ID | Guide word | Deviation | RCA → causal chain | Current behaviour | Class | Disposition | Falsifier |
|---|---|---|---|---|---|---|---|
| **F-U13-01** | AFTER | **The runtime root is written *after* the completion marker**, so a crash between the two leaves the record claiming the stores agree while `CURRENT_ROOT` still names the dropped tip | `rewind_and_purge` wrote `Rewound` and only then did `perform_reset` call `runtime().reset()` → `HistoryRepository::reset` → `roots_repository.validate_and_set_current_root` (`rspace/src/history/history_repository.rs:337`), a durable write; `reset_volatile`'s own doc (`:346-358`) names this exact class for the merge ("a crash between the two leaves `CURRENT_ROOT` naming an ancestor … resumes from neither state") | **silent** before the fix: `resume_after_reset` on a `Rewound` marker re-applies nothing, so the disagreement was permanent within the marker protocol. **Closed 2026-10-13 (law 72, C277)**: the two marker writes moved to the callers, around all three effects, so a `Rewound` record is now written only once the root has moved — the state is gone by construction | Split | R1 | casper/tests/reset.rs::the_guard_refuses_a_rewinding_whose_anchor_body_is_absent |
| **F-U13-02** | PART OF | **The boot repair covered two of the three durable effects**: the `Rewinding` branch re-applied the rewind and the body purge but not the root, because the guard held no `RuntimeManager` | `resume_after_reset`'s signature took `dag`, `block_store`, `log`, `source` only (`casper/src/engine/reset.rs:105-110`); its caller (`casper/src/engine/node_launch.rs:401-402`) *does* hold the `RuntimeManager` | loud at the point of failure, but a node that crashed after the rewind and before the root write repaired two-thirds of its reset and then served from the wrong base. **Closed 2026-10-13 (law 72, C277)**: the guard now takes the manager and re-establishes the root, and refuses an anchor whose body it cannot read | Drift | R2 | casper/tests/reset.rs::a_crash_after_the_rewind_is_repaired_at_boot_by_the_marker |

### Table C — law coverage

| deviation | law that captures it, or the law owed | why |
|---|---|---|
| U13-01 | **law 72** — a completion record brackets every durable effect (four effects, one record) | the record may be written only once every effect it brackets has been applied |
| U13-02 | **laws 72 and 72b** — the repair clause and the release condition | the guard's repair is total over the effects the record brackets, and release starts only from `rewound` |

### U14 — The refusal budget

**Design intent.** An attempt is spent exactly once per revalidation; the cap bounds the process; and the
count survives a restart rather than handing the record a fresh budget.

**Guide words.** row: MORE, AS WELL AS · folded: LATE → MORE, NO → MORE, LESS → MORE, PART OF → AS WELL AS, OTHER THAN → AS WELL AS, BEFORE → MORE, AFTER → MORE, EARLY → MORE · vacuous: REVERSE (the count is monotone; it is never decremented)

### Table A — deviations

| ID | Guide word | Deviation | RCA → causal chain | Current behaviour | Class | Disposition | Falsifier |
|---|---|---|---|---|---|---|---|
| **F-U14-01** | MORE | **The read-modify-write of `restore_attempts` is two separately-locked operations**, so two concurrent restores of one hash can both read `n` and both write `n + 1` — two revalidations spending one attempt | the read is `dag.lookup` (`casper/src/multi_parent_casper.rs:726`, `:1138`) and the write is `dag.update_metadata` (`:797`, `:1214`), and the insert lock is taken only *inside* `update_metadata` (`casper/src/dag.rs:961-974`) → the pair is crash-atomic (one `store.put`) but not concurrent-atomic | silent: the cap is reached one revalidation early or late, and nothing counts the discrepancy | Drift | R2 | owed: the read-modify-write under one lock, with the test that a concurrent double-restore spends two attempts |
| **F-U14-02** | AS WELL AS | **The reset request was raised on the uncommitted record**: `note_unrestorable_if_exhausted` ran with the incremented-but-unpersisted `restore_attempts`, so a request could be raised for a count the store then failed to record | the call sites ran *before* the `update_metadata` that persists the record, so if the write failed the node had already asked for a reset on a record whose stored count is one lower | loud (the detector logged) but the request's premise was not durable. **Closed 2026-10-13 (law 75, C281)**: the note now runs *after* the write in both paths, so a request raised by it names a count the store holds | Drift | R2 | owed: the write's failure path has no fault-injection point here, so the ordering is pinned by reading rather than by a test |

### Table C — law coverage

| deviation | law that captures it, or the law owed | why |
|---|---|---|
| U14-01 | law 73's shape — a two-phase operation on a cell is one step — applied to the count | the cap is a count, not a state, so the concurrency half is the split-read-write shape law 73 already states, and the fix is the Rust one-lock section |
| U14-02 | owed, and written first as law 75: **a dependent action is taken only on a committed record** | the request must be raised on the committed count, not on the value the store has not accepted |

### U15 — The RSpace checkpoint

**Design intent.** A checkpoint commits the hot-store overlay and the native overlay together, or
neither.

**Guide words.** row: PART OF, EARLY, AFTER · folded: MORE → PART OF, LESS → PART OF, NO → PART OF, AS WELL AS → PART OF, OTHER THAN → PART OF, BEFORE → EARLY, LATE → AFTER · vacuous: REVERSE (a checkpoint is a one-way commit)

### Table A — deviations

| ID | Guide word | Deviation | RCA → causal chain | Current behaviour | Class | Disposition | Falsifier |
|---|---|---|---|---|---|---|---|
| **F-U15-01** | EARLY | **`create_checkpoint` drains the native overlay before the trie fold**, so a fold failure loses it while the hot-store side is left untouched — the two sides do not commit or fail together | `native_store.drain_native()` clears the overlay (`rspace/src/native_store.rs:477`) at `rspace/src/rspace.rs:604-609`, and `last_native_changes`/`last_native_drain` are written there — all *before* `checkpoint_with_native`, the only `?` in the function (`:616-621`) | **silent**: on a fold error the native mutations were gone from memory and not in the trie, and `last_native_*` held the failed checkpoint's drain. **Closed 2026-10-13 (law 74, C278)**: the overlay is snapshotted before the drain and restored if the fold fails, and `last_native_*` is written only once the fold has committed — the state a failed fold leaves is the state it started in | Split | R1 | owed: a fault-injection point for the fold, which the rspace tests do not yet have |
| **F-U15-02** | PART OF | **A `SoftCheckpoint` carries no root**, so a revert rebuilds the snapshot over the history base *at revert time* — a hard checkpoint between the snapshot and the revert silently restores old overlay over a new base | `SoftCheckpoint` holds the cache snapshot, log, produce counter and native snapshot, no root (`rspace/src/checkpoint.rs:14-21`); `revert_to_soft_checkpoint` re-reads `history.root()` at revert time (`rspace/src/rspace.rs:698-707`) | silent but **latent**: no production caller runs a hard checkpoint between a soft checkpoint and its revert (the per-deploy fallback is taken and reverted inside one `validate`) | Historic | R2 | owed: either a root on the soft checkpoint, or a guard, with a test of the interleaving |
| **F-U15-03** | AFTER | **The hard commit is leaf-before-root**: the new root is recorded last, so an interrupted commit leaves orphaned leaves and trie nodes that are not reachable from any root | leaves are written (`rspace/src/history/history_repository.rs:302-313`), then trie nodes (`:316`), then the root (`:317`) — three independent transactions in one LMDB environment, not one | not loud; the orphans are harmless because content-addressed, but the record's partial state is the programme's **named atomicity deviation** | Drift | R2 | owed: the deviation is documented (`docs/src/spec/failure-hazop.md` §1's ladder target); a test would pin the reachability, not the write order |

### Table C — law coverage

| deviation | law that captures it, or the law owed | why |
|---|---|---|
| U15-01 | owed, and written first as law 74: **a checkpoint does not drain an overlay it has not folded** | no existing law models the overlay's drain against its fold; `Rchain/RSpace/*.lean` models the trie, not the clear |
| U15-02 | **law 74b** — a soft checkpoint reverts only over the base it was taken over | the base is now a modelled field (`SoftState`, `guardedRevert`); adding the root to `SoftCheckpoint` and checking it at revert is the remaining code change |
| U15-03 | law 49 / `Rchain/RSpace/Merkle.lean` cover content addressing; the *ordering* is owed | content-addressing makes the orphans harmless; the write order is not a modelled state |

### U16 — The operator's reconciliation

**Design intent.** A recovery the operator runs is resumable, never overwrites its own asides, and states
what it adopted rather than implying a quorum it did not compute.

**Guide words.** row: PART OF, MORE, AFTER · folded: AS WELL AS → MORE, NO → PART OF, LESS → PART OF, EARLY → PART OF, LATE → PART OF, BEFORE → PART OF, OTHER THAN → PART OF · vacuous: REVERSE (the tool performs one directed recovery)

### Table A — deviations

| ID | Guide word | Deviation | RCA → causal chain | Current behaviour | Class | Disposition | Falsifier |
|---|---|---|---|---|---|---|---|
| **F-U16-01** | MORE | **The aside names collided at minute resolution**, so a retry within the same minute **overwrote the only good backup** on the docker path — the operator's one guarantee ("never deleted") failing exactly when it is needed | `TS` was `%Y%m%d-%H%M`; the docker branch's `tar cf "$backup"` wrote the same-named file again, so a second same-minute run re-tarred the *already-cleared* volume over the first (good) backup. **Closed 2026-10-13 (C282)**: the name is to the second *and* the branch refuses an existing target (`tools/reconcile-network.sh`) | loud on the terminal, but the data was gone; the systemd branch `mv`s into the existing dir instead (mangled, not lost) | Unrestorable | R2 | `tests/reconcile-docker-lifecycle.sh::test_backup_collision_is_refused` |
| **F-U16-02** | AFTER | **The systemd `--restore-from-master` branch overwrote in place and printed "unchanged"**: a mid-stream `tar` failure left the joiner partially written while the message said it was not | the branch streamed a `tar` into the live data dir, never removing envs the master lacks (joiner-only files survived → divergence residue), and printed `"the copy failed — $n is unchanged"` on failure; the docker branch was already the careful copy-beside-then-swap. **Closed 2026-10-13 (C283)**: the systemd branch stages beside the data dir and swaps each environment only once the whole copy has arrived, so "unchanged" is true when it is printed (`tools/reconcile-network.sh`) | loud but **false**, the message contradicting the state | Drift | R2 | `tests/reconcile-systemd-restore-regression.sh::test_mid_stream_failure_leaves_joiner_unchanged` |
| **F-U16-03** | PART OF | **The tool keeps no durable intent journal**, so a partial application is reconstructible only from the timestamped asides — unlike the node's own reset, there is no phase record a later run can read | the step-5 move loop (`tools/reconcile-network.sh:953-958`) and the step-5b copy loop (`:906-935`) write no marker; a crash mid-loop leaves some nodes moved and others not, with nothing on disk saying so | loud (each refusal names itself and exits with its own code) but **not resumable**: a retry recomputes the meet against a half-mutated net and may refuse | Drift | R4 | owed: a journal or a `--resume`, stating which nodes were already applied |

**`dagstorage` travels in `CHAIN_ENVS`** (`tools/reconcile-network.sh:180`), and the reset marker lives in
a `reset-marker` DB inside `dagstorage` — so step 5b copies a marker onto a joiner and step 5's docker
`rm -rf` clears one. Recorded in F-U16-03's RCA rather than given a row: it is a consequence of the same
absence of a phase record.

### Table C — law coverage

| deviation | law that captures it, or the law owed | why |
|---|---|---|
| U16-01 | owed: nothing in the register speaks of an operator's asides | the register is the node's mathematics and the tool is not modelled — the fix is a shell refusal, not a theorem |
| U16-02 | owed: — | same; the fix is a copy-beside-then-swap |
| U16-03 | owed: — | the tool's phases are not modelled, and this row is not fixed here either |

**Reading this table.** The U16/U17/U18 “owed law” cells do **not** mark mathematical debt. They are
operator/tool policy — a shell refusal, a copy-beside-then-swap, a preflight, a restart loop — and the
Lean4-first rule applies where a *state relation* is at stake. Their fixes are the falsifiers in Table A,
not theorems; counting them as owed laws would make the register's arithmetic look worse and say less.

### U17 — Resource admission and degradation

**Design intent.** A node starts only where it can replay and serve, sheds work before it is out of
memory, and degrades into a defined, observable, recoverable state rather than being killed — while never
acknowledging work it has not durably accepted.

**Guide words.** row: NO, MORE, LESS, AS WELL AS, PART OF, OTHER THAN, REVERSE, EARLY, LATE, BEFORE, AFTER

### Table A — deviations

| ID | Guide word | Deviation | RCA → causal chain | Current behaviour | Class | Disposition | Falsifier |
|---|---|---|---|---|---|---|---|
| **F-U17-01** | NO | **No start-up preflight**: a host below the chain's replay floor starts, replays into OOM and never opens its API | nothing reads `/proc/meminfo`, cgroups or disk free; the expensive `BlockMetadataStore::create` rebuild runs before any check; the documented replay model is unenforced | silent until the kernel OOM-kills `rnode`; the service still reports `active` | Terminal | R2 | node/tests/resource_preflight_arming.rs::the_preflight_refuses_a_validator_warns_an_observer_and_honours_the_override |
| **F-U17-02** | MORE | **More in-flight work than memory allows**: the node accepts more than the host can execute; HTTP can decode 2 MiB per request, gRPC 16 MiB, explores fork runtimes | admission is the pool's count/byte/share/rate bounds and does **not** read memory; headroom bounds **execution permits** (`casper/src/budget.rs`, Law 86d); #426's memory semantics are not the gate | a full pool refuses **429 + `Retry-After`**; the **exploration** permit is wired, and the proposer now acquires the **execution** permits (C341): a `Throttled` host's batch is capped by the acquired permit count when batching is enabled, while the sequential path is already one-at-a-time; zero headroom withholds. The replay/merge peak remains H-RS-04 | Drift | R2 | node/src/instances/proposer_instance.rs::a_throttled_proposer_takes_a_smaller_batch_and_releases_the_lease |
| **F-U17-03** | LESS | **Less headroom than the floor and no ringfence**: no cgroup limit/CPU-quota read, two validators per 1 GB host, `available_parallelism` ignores `cpu.max` | no cgroup awareness; no co-location detection | silent; the operator sees only the external monitor | Drift | R2 | node/src/resources/cgroup.rs::parses_v2_memory_cpu_and_events |
| **F-U17-04** | AS WELL AS | **Alongside the pressure the node keeps accepting and advertising healthy**: a pool-full node still says it accepts, or a throttled node hides its word | `acceptsDeploys` is the pool's count/byte capacity (Law 86a) and `degraded` is the advisory fallback word; the autopropose halt remains the production gate | accepting under memory pressure is **correct**; a full pool reports `acceptsDeploys: false`, and a throttled node reports `degraded: throttled` while still serving | Drift | R2 | node/src/api/conversion.rs::degraded_is_advisory_and_accepts_deploys_is_pool_capacity |
| **F-U17-05** | PART OF | **Only part of the path is bounded**: per-peer rate and pool count yes; bytes, duplicates and gRPC no | the term bound is applied after body decode (`multi_parent_casper.rs:99,120`); the pool has a byte budget; a fixed term-byte rate budget bounds each deployer and ingress peer; a full pool/share/rate is **429**; the duplicate reservation runs before the parse | unauthenticated amplification is bounded by the byte pool, the fixed term-byte rate budget and the 128 KiB term; the decode caps remain above it | Drift | R2 | casper/src/dag.rs::a_pool_at_its_byte_cap_refuses_before_the_store |
| **F-U17-06** | OTHER THAN | **The node does work other than requested**: a byte-identical duplicate is parsed and committed again; a 16 MiB wire form is decoded before the 128 KiB term bound; a large term is parsed before the block phlo check | the duplicate reservation runs before the parse; decode caps are above the term bound | CPU amplification on a duplicate is closed; the decode/term asymmetry remains | Drift | R2 | casper/tests/deploy_reparse_once.rs::a_byte_identical_resubmission_is_refused_before_the_parse |
| **F-U17-07** | REVERSE | **Restart reverses the failure into a loop**: a node killed during replay restarts and replays into the same OOM | no crash-loop marker or preflight; `Restart=on-failure` repeats the replay | the unit stays `active` while the API never opens | Terminal | R3 | spec/audit/evidence/n420-restart-20261024/restart.json |
| **F-U17-08** | EARLY | **The guard fires early on a healthy node**: a shared cgroup or page-cache accounting can make `MemAvailable`/`memory.current` look critically low and lower the permits | the fallback thresholds/hysteresis exist; the permit budget reads the same sample | an early word lowers the execution permits and keeps the node serving; it does not refuse admission | Drift | R2 | node/src/resources/fallback.rs::a_reading_at_the_boundary_does_not_oscillate |
| **F-U17-09** | LATE | **The guard fires late**: a watchdog on the tokio runtime or a long sample interval misses a fast allocation spike, and the node OOMs before the permits close | the watchdog is a dedicated `std::thread`; a stale sample is `unavailable`, not normal | a late word lowers permits late; the pool still holds and relays work, so the residual is the replay/merge peak, not admission | Terminal | R2 | node/src/resources/fallback.rs::a_stale_watchdog_is_unavailable_not_normal |
| **F-U17-10** | BEFORE | **`CURRENT_ROOT` is published before the block is accepted**: replay reaches `create_checkpoint` → `record_root` before `dag.insert`, so a refused or dropped block can leave the node's current root at a state no accepted block references | checkpoints now record the root as **known only** (`rspace/src/rspace.rs`, `rspace/src/history/history_repository.rs`); an accepted block publishes at the insert site (`casper/src/blocks/block_processor.rs`), and boot republishes the latest accepted root (`casper/src/engine/node_launch.rs`) | observable after restart: `CURRENT_ROOT` names an unaccepted state | Drift | R2 | casper/tests/current_root_publication.rs::a_failed_insert_leaves_the_current_root_where_it_was |
| **F-U17-11** | AFTER | **Derived-index cleanup after a metadata drop is skipped**: `drop_above` returns on an empty metadata drop before cleaning the deploy/deployer indexes, so a crash between the two leaves rows pointing at unknown blocks and a pooled deploy can be silently skipped | early return removed; stale rows are now derived from the **surviving** block set, and the reset bracket and boot both run the audit (`casper/src/dag.rs:410`, `casper/src/engine/reset.rs:110`, `casper/src/engine/node_launch.rs:458`) | silent skip of a pooled deploy | Drift | R3 | casper/src/dag.rs::repair_removes_stale_entries_and_releases_the_pool_slot |

### Table C — law coverage

| deviation | law that captures it, or the law owed | why |
|---|---|---|
| U17-02, U17-04, U17-05, U17-08, U17-09 | **Law 86a–e** — admission is a bounded queue, nothing admitted is silently lost, independent work commutes, one permit progresses, pending work relays | `spec/Rchain/Admission.lean`: the pool, the certified batch, the permit budget and the copy-relay are the contract these rows dispose against |
| U17-01, U17-03, U17-06, U17-07 | owed: node-local operating policy — preflight, ringfence, duplicate parse, restart loop | these are not consensus state relations; the Lean4-first rule applies where a state relation is at stake |
| U17-10 | law 80 — `CURRENT_ROOT` names only an accepted block | `Rchain.Publication`: `record` writes a known root, `accept` publishes one, and `a_current_root_is_an_accepted_state` rules out the orphan; `an_early_publish_reaches_an_orphan_root` is the replay-checkpoint shape |
| U17-11 | law 72 (extended) — a rewind's completion record brackets its derived indexes as its fourth effect | `a_rewound_record_implies_every_effect_applied` now concludes `indexed = true`, and `a_skipped_index_cleanup_reaches_a_record_that_lies` is the early-return shape the extension rules out |

### U18 — Validator liveness, load bearing and quorum risk

**Design intent.** A validator is a bonded role: it must keep enough hardware and headroom to produce,
attest and serve, and its operator must know that a stuck node is a network liveness risk even when the
protocol does not slash it. The node should degrade visibly and safely; the operator should accept the
risk explicitly; and a network should not be one host, one upgrade or one absent key away from losing
quorum.

**Guide words.** row: NO, MORE, LESS, AS WELL AS, PART OF, OTHER THAN, REVERSE, EARLY, LATE, BEFORE, AFTER

### Table A — deviations

| ID | Guide word | Deviation | RCA → causal chain | Current behaviour | Class | Disposition | Falsifier |
|---|---|---|---|---|---|---|---|
| **F-U18-01** | NO | **No operator risk notice or acceptance**: a validator can bond and run below the floor without a ToS/risk notice; the only trace is a log line | before B43/B44 the repository has AGPL-3.0 but no operator terms; preflight's `--allow-under-minimum` is logged but not an acceptance of the bond/quorum risk | the new B43 notice and B44 `--accept-under-minimum-risk` make a below-floor validator's acceptance explicit and logged; observers are unaffected | Drift | R2 | node/tests/resource_preflight_arming.rs::the_preflight_refuses_a_validator_warns_an_observer_and_honours_the_override |
| **F-U18-02** | MORE | **More load than headroom but full-rate execution**: a `Throttled` host keeps proposing and executing at full rate because the execution permit is never acquired; pressure reaches `Critical`, production is withheld, attestations are missed and finality lags | the proposer checks only `fallback.stops_production()` (`node/src/instances/proposer_instance.rs:161-190`); `CapacityBudget.execution` is created in HTTP and read for metrics (`node/src/web/http.rs:1977, 2004-2007`), never acquired on the block path (C341) | the fallback word is visible; the proposer now acquires the execution permits, so a `Throttled` host's batch is capped by them when batching is enabled and zero headroom withholds; the sequential path is inherently serial | Drift | R2 | node/src/instances/proposer_instance.rs::a_throttled_proposer_takes_a_smaller_batch_and_releases_the_lease |
| **F-U18-03** | LESS | **Less hardware than the validator floor**: an operator overrides the preflight, runs a capacity-limited validator, misses attestations and stays in the whole-map denominator | the floor is a policy table and the override is a boolean; the public testnet already runs ~2 GiB per validator, a quarter of the documented minimum (`docs/src/node/validator-requirements.md:31-44`) | B31 refuses a below-floor validator; B44 now requires the explicit acceptance; the observer role is allowed below the floor with a warning | Drift | R2 | node/tests/resource_preflight_arming.rs::the_preflight_refuses_a_validator_warns_an_observer_and_honours_the_override |
| **F-U18-04** | AS WELL AS | **Alongside a host or common failure, co-located validators fail together** and remove more than one third of the bonded stake, so the strict quorum cannot be reached | the node cannot enforce anti-affinity; co-location is only an advisory (`resource-safety-case.md` H-RS-07); the testnet runs two validators per host; #428 M1 owns the failure-domain math | the co-location counter is advisory; the whole-map denominator keeps every silent validator's stake; two equal validators on one host are half the pool | Terminal | R4 | owed: #428 M1 — failure-domain math and operator anti-affinity |
| **F-U18-05** | PART OF | **Only part of the degradation is acted on**: `Throttled` is advisory for production, the execution permit is unwired, so a partially degraded node looks alive and keeps working at a rate its host cannot carry | the same C341 gap; the fallback state machine gates only `Critical`/`Unavailable`, and work is shed at the HTTP pool/explore paths, not at block execution | `/health` reports `degraded`; the proposer now acquires the execution permits and caps the batch when batching is enabled, so partial degradation is acted on; the sequential path is inherently one-at-a-time | Drift | R2 | node/src/instances/proposer_instance.rs::a_throttled_proposer_takes_a_smaller_batch_and_releases_the_lease |
| **F-U18-06** | OTHER THAN | **The role is other than the one the hardware supports**: a low-power host runs a validator instead of an observer, entering the bond and the finality denominator | the preflight's `auto` mode enforces validators and warns observers; the operator chooses the key; the hardware page says a laptop runs the node but is a poor validator (`validator-requirements.md:230-250`) | a below-floor validator is refused unless B44 is accepted; an observer below the floor starts with a warning; the notice points at the risk | Drift | R2 | node/tests/resource_preflight_arming.rs::the_preflight_refuses_a_validator_warns_an_observer_and_honours_the_override |
| **F-U18-07** | REVERSE | **Silence is free and still paid**: an absent validator's bond is intact, it remains in the denominator and, with `absence-slack = 0`, is paid if drawn; the network bears the finality stall | slashing is behavioural only; the income-only participation rule is a genesis parameter and off by default; the opt-in liveness mechanism (RCHIP #55, law 89 and its leak clause) adds a bond-preserving jail for height-absence and, from 2026-11-22, the priced inactivity leak for a message that does not cover the finality partition — both inert unless a network arms them at genesis (#149, `docs/src/node/validator-economics.md:119-145, 166-215`) | a silent validator is a drag, not an offence; the network can lose finality while the operator loses no bond **on an unarmed network** | Terminal | R4 | owed: #149 — the instrument exists and is modelled (law 89's leak clause); what is owed is the armed-network measurement and the mainnet arming decision (#428) |
| **F-U18-08** | EARLY | **The preflight is early and start-only**: a host that becomes under-provisioned later (co-tenant, disk fill, CPU quota) is not re-admitted; the start verdict is treated as a permanent fact | B31 is a start-up barrier; the runtime fallback watches memory and OOM, not disk fill or CPU quota; disk is checked at start (`resource-safety-case.md` H-RS-05/08) | a running node can degrade after start; the fallback word/status is the only runtime signal | Drift | R2 | owed: B31 is start-up only — runtime disk/CPU re-admission is unmeasured |
| **F-U18-09** | LATE | **Detection is late**: finality can be frozen before the operator notices; there was no peer-facing liveness signal (the local resource gauges existed, but a validator could not tell a peer it was stalled) | finality-stall counters, resource gauges and operator status exist; there was no peer-facing route, and a peer may see height advancing while finality does not | the node now reports `finalityStalled`/`finalityStallEpisodes` on the peer `/health` route and `/metrics` (B38); the operator still owns the external alert and escalation | Terminal | R4 | node/src/web/http.rs::health_publishes_the_peer_liveness_projection |
| **F-U18-10** | BEFORE | **The bond comes before the risk acceptance and the hardware declaration**: the lifecycle admits the bond; the preflight runs at node start, not at bonding; no on-chain hardware/risk commitment exists | Law 82 admits `bonded` on the bond transaction; B44 is a start-up flag, not a consensus field; the operator can bond first and discover the floor later | the bond is accepted without a hardware attestation; the start-up notice/flag is the only commitment | Drift | R4 | owed: the bond path has no hardware or risk commitment |
| **F-U18-11** | AFTER | **After `Critical` or a stall there is no automatic unjail/recovery**: the node withholds production by design and finality stays frozen until the operator acts; reset/rewind repairs state, not liveness | `fallback.stops_production()` withholds propose/attest at `Critical`/`Unavailable`; recovery is operator-driven; the reset/rewind inverses are bounded but do not restore an absent validator | the node can sit degraded indefinitely; the operator must fix the host, restart and rejoin; a finality stall is visible but not self-healing | Terminal | R3 | owed: no automatic liveness recovery — operator runbook only |

### Table C — law coverage

| deviation | law that captures it, or the law owed | why |
|---|---|---|
| U18-02, U18-05 | Law 86d — one permit progresses; the permit budget bounds the batch | the **execution half is now wired (C341)**: the proposer acquires the permits and the batch cap uses them; the sequential path is inherent, not a batch claim |
| U18-03, U18-06, U18-10 | Law 82 — the validator lifecycle is admission, not membership; the bond is a separate act | the bond does not read hardware; the preflight and the operator notice are node-local admission |
| U18-04, U18-07 | Law 14a/52 — strict >2/3 of the whole bonded map; only the partition shrinks | the silent validator remains in the denominator; co-location can remove a failure domain |
| U18-08, U18-09 | Law 51/54 — non-progress is classified; a liveness predicate reads the current view | no universal alarm; the gauges and the current-view read are the control |
| U18-11 | Law 53 — a refusal is terminal until a restoring rule or rewind removes it | the reset/rewind inverses exist; they do not create a live validator |
| U18-01 | owed: operator policy — a notice and an explicit acceptance | this is an operator contract, not a consensus state relation |

### Risk allocation

| consequence | network bears | operator bears | control | residual |
|---|---|---|---|---|
| finality lag or stall | the chain stops finalising while height may continue | missed production/attestation income; no bond loss for silence today | admission/fallback; monitoring; notice; staged income policy | no inactivity leak; absence can remain free |
| quorum unreachable | the network cannot finalise | reputation; income; a buggy invalid block can still slash | whole-map denominator; operator anti-affinity guidance | co-location and correlated upgrades are operator choices (#428 M1) |
| invalid block or equivocation | safety/attribution event | bond, accrued rewards and escrow at a graded share | behavioural slashing, every node re-derives | an overloaded/buggy node can produce one; hardware is part of the risk |
| late detection | the stall is discovered after the fact | missed income; recovery time | status/metrics; finality-stall counters | B38 gauges and a universal liveness alarm are owed |

### Provenance

This node is a desk study, not an independent certification. It re-read U17 and the existing
load/concurrency rows (F-U8-02/F-U8-03, F-U9-01/-02/-05) rather than duplicating them. The acceptance
worksheet's H-U series is U1–U10 and has no U17 sibling, so no H-U18 table is manufactured; the closest
root-cause rows are **H-U2-04** (round closure on a proper subset) and **H-U7-02** (a block the
proposer rejects after admission), and they are cited here rather than copied. Read:
`docs/src/spec/resource-safety-case.md`, `docs/src/node/validator-economics.md`,
`docs/src/node/validator-requirements.md`, `node/src/instances/proposer_instance.rs`,
`node/src/resources/policy.rs`, `node/src/web/http.rs`, `casper/src/budget.rs`.
Ran: `tools/check-hazop-worksheet.sh --gate`. Not read: the whole of `casper/src/merging.rs` and
`casper/src/dag.rs`; the historical H-U challenge bodies beyond the named rows.

### U19 — Block acceptance

**Design intent.** A block whose parents are in the DAG is accepted or refused with a reason, its
body has an owner/terminal disposition, and a node cannot serve as healthy with an unresolved
orphan.

**Guide words.** row: NO, MORE, LESS, AS WELL AS, PART OF, OTHER THAN, REVERSE, EARLY, LATE, BEFORE, AFTER

### Table A — deviations

| ID | Guide word | Deviation | RCA → causal chain | Current behaviour | Class | Disposition | Falsifier |
|---|---|---|---|---|---|---|---|
| **F-U19-01** | NO | **No disposition for a node fault**: a panicked/`Internal`/insert-error block is logged and dropped; its body remains stored and its children wait | `block_processor::apply`'s no-insert arms (`casper/src/blocks/block_processor.rs:261-298`) `continue` without a DAG record or a lease; the receiver's `PendingValidation` then refuses re-delivery; `ack_received` already removed the retriever entry | every no-insert arm now records a durable `Faulted` row (stage, reason, attempts) through `record_block_fault`; the retry loop re-offers it with backoff, and a spent budget quarantines it visibly. A verdict settles the row | Terminal | R2 + R3 | casper/src/blocks/block_processor.rs::a_hung_validation_times_out_and_faults_the_pipeline |
| **F-U19-02** | MORE | **Two insert attempts for one hash**: the idempotence check is a metadata-store read and the in-flight reservation is the only atomic bridge | `dag.insert`'s `contains` short-circuit (`casper/src/dag.rs:1284-1290`) returns `Ok(())`; the reservation pair is the serialization | the short-circuit now also requires the representation, so a duplicate accepted insert is a no-op but a partial one is completed on retry; the in-flight duplicate is covered by the reservation | Terminal | R1 | casper/src/dag.rs::insert_rejects_equivocation_same_seq_num |
| **F-U19-03** | LESS | **A partial insert**: metadata is written before the deploy index, pool release, fringe marks and representation commit | the writes are separate (`casper/src/dag.rs:1436-1515`); a failure after `add` leaves a row the representation does not contain | retry now requires the representation and completes the missing steps; a still-torn insert is still logged and the boot repair is owed | Terminal | R3 | casper/tests/current_root_publication.rs::a_failed_insert_leaves_the_current_root_where_it_was |
| **F-U19-04** | AS WELL AS | **Alongside acceptance the release/notify can fail**: only the `Ok(())` arm sent to `validated_tx`; the failed-block arm inserted but never ran `finished` | `block_processor::apply`; `BlockReceiverState::finished` is the only child-release event; a child already waiting on a failed parent stayed parked | a refused insert now uses a separate release stream and `finished_if_present`; accepted blocks keep the taps | Drift | R2 | casper/src/blocks/block_receiver.rs::finished_if_present_releases_a_waiting_child_and_ignores_an_unknown_block |
| **F-U19-05** | PART OF | **Only parents are revalidated**: `send_to_validate` re-injects stored parents; the block itself has no repair path | `block_receiver::incoming_blocks`; the retriever already acked the block before the DAG entry | the receiver writes a `Pending` row when the body is stored (**in the same transaction since §149/C350**, so the row cannot be lost to a crash between the two); `reoffer_unsettled` sends every unsettled row back to the processor at start-up, skips one whose justification is not in the DAG, and settles one already inserted; the test drives a real block store and DAG | Drift | R2 | casper/src/block_disposition.rs::a_stored_body_without_a_dag_entry_is_reoffered |
| **F-U19-06** | OTHER THAN | **The published root can be other than the accepted block's**: replay records a candidate root and only `publish_accepted_root` publishes; a same-height sibling may publish either post-state | law 80/B40; `block_processor::publish_accepted_root` is gated on `status.is_ok()` | the accepted path is split; the failed path does not publish | Drift | R2 | casper/tests/current_root_publication.rs::a_candidate_checkpoint_records_the_root_without_publishing_it |
| **F-U19-07** | REVERSE | **A restart reverses the repair**: a body written before the DAG entry is never scanned; the receiver state that would re-offer it is in memory | `NodeLaunch` checks the reset marker and pending recovery, not the block store's orphans (`casper/src/engine/node_launch.rs:373-416`); `BlockReceiverState` is rebuilt empty | the disposition row is durable and `reoffer_unsettled` sends it back at pipeline start; a body written by a pre-ledger build is named by the marker-gated **keys-only** scan, adopted as `Pending`, and re-offered — the scan never decodes the whole store. An undecodable body stays the periodic count audit's signal; the marker is written last so a crash rescans | Terminal | R3 | casper/src/block_disposition.rs::the_legacy_scan_adopts_every_unaccounted_body_and_writes_its_marker |
| **F-U19-08** | EARLY | **Validation starts before the state it needs is available**: recovery replays before every per-block root/sidecar is hydrated, and its test fixture has no user deploy | `RecoveryReplay::verify` (`casper/src/engine/recovery.rs:142-282`) replays the downloaded history; `casper/tests/recovery_replay.rs` builds blocks with `&[]` deploys | recovery fails closed with a log; the first user deploy is untested | Drift | R2 | casper/tests/recovery_replay.rs::independent_recovery_replays_epoch_boundaries_and_refuses_forged_claims |
| **F-U19-09** | LATE | **Acceptance is late or never**: the processor awaited a validation future with no deadline; the receiver keeps storing until its 1024 bound | `block_processor::apply` awaited `handle`; `block_receiver::end_stored_awaiting` is the only receiver bound | `BLOCK_VALIDATION_TIMEOUT` aborts a replay that has produced no verdict, records a pipeline fault naming the block and stage, and latches the readiness/propose refusal; the receiver bound is unchanged | Terminal | R2 + R3 | casper/src/blocks/block_processor.rs::a_hung_validation_times_out_and_faults_the_pipeline |
| **F-U19-10** | BEFORE | **The lease came before the DAG entry**: `begin_stored` was written before every fallible store/parent/end step and was not reverted | `block_receiver::incoming_blocks`; in the live build the error `continue`s left `BeginStoreBlock`, and every later delivery was refused by `begin_stored` | **fixed in dev by #494**: `abort_stored` returns the hash on every error path and the dependency-headroom rule keeps a missing-parent request admissible; the test is the regression | Terminal | R2 | casper/src/blocks/block_receiver.rs::capacity_refusal_does_not_poison_the_hash_for_later_retry |
| **F-U19-11** | AFTER | **After the fault there is no retry, halt or readiness change**: the node keeps serving as healthy while the orphan persists | no disposition ledger, no phase, no pipeline-fault surface; `/api/v1/status` has `degraded` (resource) and pool capacity only | `/health` reports `pipelineFaults`, `ready:false`, `phase:blocked`, and deploy/propose are refused; the fault is durable and retried; the aggregate backlog surface and a true `Blocked` phase remain owed | Terminal | R3 + R4 | casper/src/blocks/block_receiver.rs::capacity_refusal_does_not_poison_the_hash_for_later_retry |

### Table C — law coverage

| deviation | law that captures it, or the law owed | why |
|---|---|---|
| U19-03/U19-06 | Law 80 — a candidate checkpoint is known; acceptance publishes | the root-pair split is the accepted/failed boundary |
| U19-02/U19-03 | Law 72 — a completion record brackets durable effects; Law 18 — height contiguity | the store/index repair is the durable half |
| U19-01/U19-04/U19-05/U19-07/U19-09/U19-11 | **Law 88a** — a stored body is a DAG block or carries a live `Pending`/`Faulted` row; the start-up audit adopts every unaccounted body before `Running` (`spec/Rchain/Disposition.lean`) | the row's property is now the register's 88a; the live block-6 evidence stays external |
| U19-08 | Law 85 / 83 — the recovery claim is checked against a local replay | the first user-deploy block is the untested witness |

### U20 — Proposer isolation

**Design intent.** A validator proposes only on a chain it can finalise on; a private chain is
bounded, loud and requires an operator to resume.

**Guide words.** row: NO, MORE, LESS, AS WELL AS, PART OF, OTHER THAN, REVERSE, EARLY, LATE, BEFORE, AFTER

### Table A — deviations

| ID | Guide word | Deviation | RCA → causal chain | Current behaviour | Class | Disposition | Falsifier |
|---|---|---|---|---|---|---|---|
| **F-U20-01** | NO | **No finality-distance gate**: `TooFarAheadOfLastFinalized` existed as a status variant but no code produced it | `casper/src/blocks/proposer/proposer.rs` never compared the tip to the last finalized height before `create_block` | the height-gap gate and latch are implemented; `/health` reports `proposalHalted`; the local devnet halt drill passed (`tools/proposer_isolation_drill.py`, `spec/audit/evidence/c343-proposer-isolation-20261114/`), the live B/C/D arm is still owed | Terminal | R2 | casper/src/blocks/proposer/proposer.rs::the_proposal_finality_bound_passes_at_the_bound_and_refuses_beyond_it |
| **F-U20-02** | MORE | **More blocks beyond finality**: each empty attestation/proposal adds height with no peer acceptance signal | the proposer had no peer-DAG-acceptance input; finality-stall health was a metric, not a gate | A ran 267 heights against finality 3 | Terminal | R2 | casper/src/blocks/proposer/proposer.rs::the_proposal_finality_bound_passes_at_the_bound_and_refuses_beyond_it |
| **F-U20-03** | LESS | **Less than a peer acceptance signal**: the proposer sees transport acceptance, not remote DAG admission | `CommUtil::send_block_hash` logs transport acceptance; no ack of validation | a private chain looks like a successful proposal | Drift | R2 | owed: a peer-acceptance/isolation signal |
| **F-U20-04** | AS WELL AS | **Proposing alongside a sync/blocked phase or a finality stall**: the proposer had no phase input | `ProposerInstance` checked only the resource `stops_production()` gate | launch writes this shard's `NodePhaseCell` (`Starting`/`Syncing`/`Running`/`Blocked`); the proposer waits for the decision, refuses with `ResourcePressure("not-running")` outside `Running`, and the attestation path shares the queue; the unit test drives a `Syncing` cell directly | Drift | R2 | node/src/instances/proposer_instance.rs::a_syncing_cell_does_not_propose |
| **F-U20-05** | PART OF | **Only transport is observed**: a hash broadcast to a peer is not a block acceptance | `casper/src/protocol/comm_util.rs` summary says transport acceptance is not remote DAG admission | the local height advances while the network refuses | Drift | R2 | owed: admission-aware evidence |
| **F-U20-06** | OTHER THAN | **The node treats its own chain as the network's** | no comparison of tip to finalized at proposal time; local `ProposeSuccess` is the only outcome | a private chain is indistinguishable from progress to the proposer | Terminal | R2 | casper/src/blocks/proposer/proposer.rs::the_proposal_finality_bound_passes_at_the_bound_and_refuses_beyond_it |
| **F-U20-07** | REVERSE | **Local acceptance with no peer acceptance** remains unbounded | the block is inserted locally before the hash is announced; no follow-up acceptance evidence | the node keeps building on it | Drift | R3 | measured on a local devnet by `tools/proposer_isolation_drill.py` (a lone validator stops at the bound instead of extending a private chain; `spec/audit/evidence/c343-proposer-isolation-20261114/README.md`); the remote-admission signal itself remains owed |
| **F-U20-08** | EARLY | **An early gate could halt a healthy net**: finality-stall counters fire on a producing four-validator net | `ShardHealth::finality_stall_sustained` records 136–152 episodes over ~212 blocks while finality advanced | do not use the stall counter as the primary gate; use the height gap with hysteresis | Drift | R2 | casper/src/blocks/proposer/proposer.rs::the_proposal_finality_bound_passes_at_the_bound_and_refuses_beyond_it |
| **F-U20-09** | LATE | **Detection is late**: no operator-visible isolation status | the status has `finalityStalled` on the newer build but no `proposalHalted`/phase | `/health` now has `proposalHalted`/`phase`; the local drill observed both `/health` and `GET /api/v1/status/operator` carrying the gate and the reason (`tools/proposer_isolation_drill.py`), the live B/C/D operator evidence is still owed | Terminal | R2 | casper/src/blocks/proposer/proposer.rs::the_proposal_finality_bound_passes_at_the_bound_and_refuses_beyond_it |
| **F-U20-10** | BEFORE | **Proposal before the finality bound/quorum signal** | `create_block` had no finality comparison | a private chain starts with the first unattested block | Terminal | R2 | casper/src/blocks/proposer/proposer.rs::the_proposal_finality_bound_passes_at_the_bound_and_refuses_beyond_it |
| **F-U20-11** | AFTER | **After a halt there is no operator resume** | no halt action exists; only the autopropose/resource resume paths | `POST /api/v1/proposer/resume` clears the latch; the next proposal re-checks the bound; the local drill observed the cleared moment and the immediate re-halt while finality was frozen (`tools/proposer_isolation_drill.py`) | Drift | R4 | casper/src/blocks/proposer/proposer.rs::the_proposal_finality_bound_passes_at_the_bound_and_refuses_beyond_it |

### Table C — law coverage

| deviation | law that captures it, or the law owed | why |
|---|---|---|
| U20-01/U20-02/U20-06/U20-10 | **Law 88b** — a proposal is admitted only in `Running` and within `MAX_PROPOSAL_FINALITY_LAG` (`spec/Rchain/Disposition.lean`) | the policy predicate is now the register's 88b; peer acceptance is still outside the model |
| U20-03/U20-05/U20-07 | Law 51/54 — progress/non-progress is classified; a liveness predicate reads the current view | the tip/finality gap is the local view; remote admission is not a theorem here |
| U20-04/U20-08/U20-09/U20-11 | **owed:** operator policy — an isolation halt and an explicit resume | local policy, not a consensus state relation |

### Provenance

This is a desk study of the transition that produced the private chain, not an independent
certification. It reuses the existing F-U4-01 (Internal drop/no requeue), F-U8-02/F-U8-03
(ingress/retriever bounds), F-U9-01/F-U9-02 (insert lock/height map) and F-U10-01 (finality
surface) rows rather than duplicating them. It records the first user-deploy block and the
proposer's unbounded tip as the two ends of the same transition. Read: `casper/src/blocks/
block_processor.rs`, `block_receiver.rs`, `casper/src/dag.rs`, `casper/src/engine/node_launch.rs`,
`node_syncing.rs`, `recovery.rs`, `casper/src/blocks/proposer/proposer.rs`,
`docs/src/spec/resource-safety-case.md`. Ran: `tools/check-hazop-worksheet.sh --gate`.

### U21 — Liveness enforcement, jail and vote

**Design intent.** A sustained absentee is removed from consensus without losing its bond, and only a strict supermajority of the active stake can confiscate and permanently eject it; a partitioned or stalled chain changes nothing.

**Guide words.** row: NO, MORE, LESS, AS WELL AS, PART OF, OTHER THAN, REVERSE, EARLY, LATE, BEFORE, AFTER

### Table A — deviations

| ID | Guide word | Deviation | RCA → causal chain | Current behaviour | Class | Disposition | Falsifier |
|---|---|---|---|---|---|---|---|
| **F-U21-01** | NO | **No action without an advancing boundary**: a chain that cannot finalise must not jail | liveness counters and vote windows advance only at an epoch boundary whose quorum-supported tip moved; `apply_liveness_prelude` skips an empty participation map or an unchanged tip | a stall freezes both clocks | Terminal | R4 | rholang/src/native_state.rs::a_stall_freezes_the_jail_clock |
| **F-U21-02** | MORE | **A colluding supermajority can eject a dissenter**: a passing vote slashes and permanently bans, with no unban path | the vote threshold is strict `3·for > 2·total` of the active stake; a capture above it is the fixed policy decision, mitigated by jail-first, one open window per target, default-off and TERMS disclosure | the risk is stated and accepted; no unban in this pass | Terminal | R4 | rholang/src/native_state.rs::a_passing_vote_slashes_and_permanently_ejects |
| **F-U21-03** | LESS | **Less than two thirds leaves a jailed validator jailed**: the liveness problem is priced (no income, no active membership) but the bond stays and the finality denominator does not shrink | `passes` is strict; a failed window expires and the target stays jailed until it speaks | a jailed validator can return; the network may have to wait for it or withdraw | Terminal | R3 | rholang/src/native_state.rs::a_vote_below_two_thirds_does_not_slash |
| **F-U21-04** | AS WELL AS | **Alongside a partition, the finalising side may jail the minority**: jail is automatic and bond-preserving; a vote could then slash | the advance test reads the quorum-supported tip, so the side that cannot finalise counts nothing; the side that can, counts the other's silence | the 2026-11-17 arms show the finalising side jailing the stopped validator (jail-vote) and the exactly-two-thirds ballot not slashing (exact-threshold) | Terminal | R4 | `casper/src/merging.rs::a_finalized_boundary_noop_does_not_reject_a_concurrent_ballot` pins the shape the arm exposed — a finalised boundary's unchanged rewrite of `pos:slash-votes` vetoed the concurrent vote chain, and the effective-write filter (Law 17e) keeps both ballots. The anchor persistence is repaired (C344, 2026-11-16) and C402 is closed; the 2026-11-17 capstone passes jail-vote, exact-threshold and stall, and the restart/release clause is Law 89's state machine with its named witnesses (the arm's jail half read as expected; its restart/release half needs a new test) |
| **F-U21-05** | PART OF | **Only the finalised-fringe participation is read**: a stale reachable fringe can shift a reading | participation is the receiver-derived `latest_heights` of the boundary's finalised fringe; a one-boundary omission is not enough because `jail_after` is at least 2 | a one-boundary lapse does not jail | Drift | R3 | rholang/src/native_state.rs::one_boundary_omission_does_not_jail |
| **F-U21-06** | OTHER THAN | **Stake, not node count, decides**: one large staker can decide for many operators | the tally sums pool bonds of active voters, not keys | the threshold is stated in stake | Terminal | R4 | rholang/src/native_state.rs::a_passing_vote_slashes_and_permanently_ejects |
| **F-U21-07** | REVERSE | **One message releases the jail**: a validator can oscillate absent N−1 / present 1 to avoid it | a present boundary resets the counter; the jail term then runs and a present validator is released at expiry | the jail is not a sentence; continued silence renews it | Drift | R4 | rholang/src/native_state.rs::a_jailed_validator_returns_after_the_term |
| **F-U21-08** | EARLY | **Jail is early relative to the vote**: a false positive costs income and active membership for J boundaries | the first automatic step is non-confiscatory; the vote is the only bond path; the term expires | the bond is untouched by the automatic step | Drift | R3 | rholang/src/native_state.rs::a_sustained_absence_jails_without_touching_the_bond |
| **F-U21-09** | LATE | **Tally is late relative to withdrawal**: a bond can leave the pool before the vote closes | `vote_window × epoch_divisor ≤ quarantine_length` is validated at genesis; a paid claim leaves no bond and the window drops | the genesis invariant is enforced; a vote reaching a staged withdrawal is owed as a test | Terminal | R4 | `rholang/src/native_state.rs::a_passing_vote_removes_a_staged_withdrawal` pins the removal (a characterization: the removal is inherited from `slash`, so it is green before the test as well) |
| **F-U21-10** | BEFORE | **The bond is at risk before the vote**: an implementation that slashes on jail burns a bond through no fault | `stepJail` writes only the counter leaf; `NativeSystemState::slash` is called only from the passing-vote arm | the automatic step moves no stake | Terminal | R4 | rholang/src/native_state.rs::a_sustained_absence_jails_without_touching_the_bond |
| **F-U21-11** | AFTER | **After a long stall the jail term and vote window freeze**: the network may be unable to clear a jail until finality resumes | the prelude returns without decrementing when the quorum tip does not advance | a stall freezes the clocks; no automatic recovery | Terminal | R4 | rholang/src/native_state.rs::a_stall_freezes_the_jail_clock |

### Table C — law coverage

| deviation | law that captures it, or the law owed | why |
|---|---|---|
| U21-01/U21-04/U21-09 | **Law 89** — a stalled boundary changes nothing; only an advancing boundary counts (`spec/Rchain/Liveness.lean`); Law 52 keeps the denominator whole | the advance test is the quorum-supported tip, not the local height |
| U21-02/U21-03/U21-06 | **Law 89** — a vote is admitted only above `3·for > 2·total` and a passing vote slashes/ejects | the threshold is the model's `passes` |
| U21-05/U21-07/U21-08/U21-10 | **Law 89** — jail never touches the bond; one lapse is not sustained; a returning validator is released; continued silence renews | the automatic step is non-confiscatory |
| U21-11 | **Law 89** — no action without an advancing boundary | the clock is finality progress, not wall time |

### Provenance

This is a desk study of the liveness-enforcement design (RCHIP #55), not a live measurement. Read:
`rholang/src/native_state.rs` (`apply_liveness_prelude`, `close_block`, `cast_vote`),
`rholang/src/pos_liveness.rs`, `rholang/src/system_processes.rs` (`voteSlash`/`getVotes`),
`casper/src/genesis/mod.rs`, `block-storage/src/dag/liveness.rs`,
`docs/src/node/validator-economics.md`, `docs/src/node/operator-risk.md`, `TERMS.md`. Ran
`tools/check-hazop-worksheet.sh --gate`.

**Devnet follow-up, 2026-11-16.** The first operational arm (2026-11-14) jailed nothing: the
`pos:liveness-anchor` write set at a boundary was not visible in the next boundary's merged
pre-state. That was repaired (`final_scope_rejections` no longer propagates 33-byte system-deploy
ids, and the merge refuses to reject a system-deploy chain), and the follow-up run reached the vote:
its exact-threshold arm lost validator 1's ballot while the target stayed jailed. The cause was
reduced to a merge fixture — a finalised boundary's **unchanged** rewrite of `pos:slash-votes`
counted as a slot and forced the concurrent vote chain out — and fixed by Law 17e's effective-write
filter (`casper/src/merging.rs::effective_native_effects`, with the red-then-green fixture
`a_finalized_boundary_noop_does_not_reject_a_concurrent_ballot`). The drill now pins every read to a
finalised block and follows each ballot to its block and its finalised state. The 2026-11-17 capstone passes
jail-vote, exact-threshold and stall; the restart/release clause is Law 89's state machine and its
named witnesses, and the arm's jail half read as expected; its restart/release half needs a new test.
The partition arm and the live-testnet discharge remain owed; the coverage table is
`spec/audit/evidence/c344-law-coverage-20261116.md` and the run record is
`spec/audit/evidence/c344-capstone-20261117.md`.

### U22 — Self-built block replay and the recorded cost

**Design intent.** A block this node built is replayed by this node before broadcast; a disagreement
is a local fault, carries both the state verdict and the cost/trace evidence, and cannot retry without
bound.

**Guide words.** row: NO, MORE, LESS, AS WELL AS, PART OF, OTHER THAN, REVERSE, EARLY, LATE, BEFORE, AFTER

### Table A — deviations

| ID | Guide word | Deviation | RCA → causal chain | Current behaviour | Class | Disposition | Falsifier |
|---|---|---|---|---|---|---|---|
| **F-U22-01** | NO | **The replay does not compare the declared post-state hash when the recorded cost differs first** | `replay_deploy_eval` returns `ReplayCostMismatch` before `handle_errors` compares the hash; the trace check runs after the early return | the refusal is decided on cost; the state verdict is not computed | Drift | R2 | casper/tests/determinism.rs::a_cost_only_tamper_is_refused_before_the_state_hash_is_compared |
| **F-U22-02** | EARLY | **The cost check runs before the trace check and the state check** | the cost comparison is inside `replay_deploy_eval`; `check_replay_data_with_fix` runs only after it returns | a trace difference can surface as a cost difference and never as `UnusedCommEvent` | Drift | R2 | measured by `casper/tests/determinism.rs::a_cost_refusal_masks_the_trace_check_and_the_shadow_reports_it` (the enforcing path reports only the cost; the cost-ignoring shadow reports the unused COMM) |
| **F-U22-03** | AS WELL AS | **A state hash and a cost pair are both computable, and the early return discards the first** | the shadow replay exists because the enforcing path cannot reach the checkpoint on a cost failure | the operator now gets `state_hash_matched` and the replayed hash when a self-built block is refused | Drift | R2 | casper/tests/determinism.rs::a_cost_only_tamper_is_refused_before_the_state_hash_is_compared |
| **F-U22-04** | PART OF | **The recorded `PCost` is one block field and is not part of the post-state hash; refusal treats it as a state verdict** | the refund and executor payment use the recorded cost, not the replayed evaluation cost, and the evaluation cost is not an RSpace leaf | a state-correct block can be refused on accounting alone | Structural | R2 | owed: a refund-versus-state test proving the evaluation cost is not a state input |
| **F-U22-05** | OTHER THAN | **A self-built failure is classified as a peer-view divergence** | `handle_errors` collapsed every non-internal failure to `InvalidStateHash`; fixed by `ValidationOrigin` and Law 92 | a self-replay failure is a local fault, never `Divergence` | Historic | R2 | casper/src/multi_parent_casper.rs::a_self_built_replay_failure_is_classified_as_a_local_fault |
| **F-U22-06** | MORE | **The proposer retried the identical set more than the bound** | pre-fix there was no tracker; a deploy-scoped refusal now rebuilds once as an attestation, never as the same block (U23) | the loop is bounded by construction, not by the operator noticing | Historic | R2 | casper/src/blocks/proposer/proposer.rs::a_self_replay_failure_is_bounded_and_not_counted_as_divergence |
| **F-U22-07** | LESS | **Less evidence than the diagnosis needs: no cost breakdown, no state verdict, no trace counters** | the refusal carried only a code and a block; the census, shadow and trace counters are new | the operator record now names the category, the state verdict and the trace shape | Drift | R2 | rholang/src/accounting.rs::the_census_records_each_charge_without_moving_the_total |
| **F-U22-08** | LATE | **Detection is late: three refusals, and with autopropose off no halt at all** | the counted path bumped only the autopropose counter; the timer is off on the testnet | a shard-level self-replay latch stops propose and attest, is read by the timer and the attest tap, and is cleared only by the operator resume (U23) | Drift | R2 | casper/src/blocks/proposer/proposer.rs::a_self_replay_failure_with_no_pool_deploy_is_counted |
| **F-U22-09** | BEFORE | **The block is refused before its state is checked, and the refused body is not stored, so the evidence is gone** | `put_block` runs only after validation succeeds | the refused body (capped), the verdict and the suspect ids are written durably before the recovery transition (U23) | Terminal | R2 | block-storage/src/dag/dag_storage.rs::a_self_replay_record_round_trips_and_refuses_truncation_and_unknown_versions |
| **F-U22-10** | AFTER | **After exclusion there is no durable record, no pool prune and no cap; a restart forgets the set** | the tracker was process-local; `excluded` only extended | the exclusion is pruned against the pool, capped, and the recovery stage is durable (U23) | Drift | R2 | casper/src/blocks/proposer/proposer.rs::the_tracker_counts_only_identical_sets_and_keeps_exclusions_on_success |
| **F-U22-11** | REVERSE | **A state-correct block is refused while the protocol treats the cost field as a state verdict** | C16; the port follows the Scala oracle, so accepting on a state match is a hard fork | the refusal is kept; the decision is recorded, not encoded | Structural | R2 | decided **A — keep the refusal** in `spec/audit/evidence/n564-self-replay/cost-criticality.md` (no hard fork); witnessed by `casper/tests/determinism.rs::a_cost_only_tamper_is_refused_before_the_state_hash_is_compared` and `::a_cost_refusal_masks_the_trace_check_and_the_shadow_reports_it` |
| **F-U22-12** | REVERSE | **A peer block carrying an excluded deploy is still refused as `Divergence`; the exclusion is proposer-local** | `refusal_for(Peer, Failed) -> InvalidState`; the peer path is unchanged | the node excludes the deploy from its own proposals; it cannot accept it from a peer while its replay disagrees | Structural | R4 | owed: a peer-block-carrying-an-excluded-deploy test |

### Table C — law coverage

| deviation | law that captures it, or the law owed | why |
|---|---|---|
| U22-05 | **Law 92** (`spec/Rchain/Casper/Provenance.lean`) — a self-built replay failure is a local fault, never divergence | provenance decides the cause |
| U22-01/U22-02/U22-03/U22-04/U22-11 | **Law 93** (`spec/Rchain/Casper/ReplayEvidence.lean`) — a cost verdict is not a state verdict; the state verdict is independent of the recorded cost | the shadow computes the hash the enforcing path skips |
| U22-06/U22-08/U22-09/U22-10/U22-12 | **Operating policy**, not a consensus law: bounded retry, durable record, prune/cap, runbook | proposer-local state; another validator may include the deploy |

### Provenance

Read: `casper/src/runtime_replay.rs` (`replay_deploy_eval`, `check_replay_data_with_fix`),
`casper/src/interpreter_util.rs` (`handle_errors`, `validate_block_checkpoint`),
`casper/src/runtime_manager.rs` (`validate_relaxed_block`, `play_deploys_batched_with`),
`casper/src/blocks/proposer/proposer.rs` (the self-replay arm, the tracker, `select_deploys`),
`rholang/src/accounting.rs` (the census), `rspace/src/replay_rspace.rs` (the trace census),
`models/src/casper/protocol/casper_message.rs` (`refund_amount`/`burned_amount`). Ran:
`cargo test -p rchain-casper --lib`, `--test determinism`; `tools/check-hazop-worksheet.sh`.
The incident's own store, terms and refused body are unavailable; the incident binary is
`0a1e02362`. The 5576/5302 pair is a reported fact, not re-derived here.

### U23 — Self-replay fault recovery and reset

**Design intent.** A self-replay refusal takes the node to a state from which it continues within one
transition: the next build has a **different input** — the refused set is held out at the refusing
pre-state and the immediate rebuild is an **attestation-only block** over the same pre-state — so the
node's latest message advances and finality is not capped by this validator. If the attestation also
fails, the fault is node-level: the node requests a reset to the **last finalised anchor**, at most
once per anchor, or halts proposing **and** attesting, loudly, with the refused body, the verdict and
the recovery stage stored durably. No state retries an unchanged deterministic input.

**Guide words.** row: NO, MORE, LESS, AS WELL AS, PART OF, OTHER THAN, REVERSE, EARLY, LATE, BEFORE, AFTER

### Table A — deviations

| ID | Guide word | Deviation | RCA → causal chain | Current behaviour | Class | Disposition | Falsifier |
|---|---|---|---|---|---|---|---|
| **F-U23-01** | NO | **No recovery transition exists**: the only modelled response is a rebuild of the same `(pre-state, deploy set)`; play/replay determinism makes the refusal reproducible, so the rebuild cannot succeed | `SelfReplayFailed` → `Ok(NotEnoughNewBlocks)` (`casper/src/blocks/proposer/proposer.rs`) → `needs_retry` re-queues (`node/src/instances/proposer_instance.rs`) → `create_block` re-selects the same canonical prefix; no attest-only mode existed | the refusal now rebuilds once as `AttestOnly`, over the same pre-state with no user deploy, and returns `SelfReplayRecovered`; the refused block is never rebuilt | Terminal | R1 | casper/src/blocks/proposer/proposer.rs::a_self_replay_failure_is_bounded_and_not_counted_as_divergence |
| **F-U23-02** | MORE | **More attempts than the fault tolerates**: three identical refusals before any input change; `NotEnoughNewBlocks` has no retry cap; the cap overflow counted one failure and needed the timer to reach three | `SELF_REPLAY_EXCLUSION_AFTER = 3` and `record` keyed by `(ids, code)` treated a new pre-state as the same attempt; `needs_retry` always re-queued `NotEnoughNewBlocks` | the three-strike constant is deleted; the stage is keyed by `(pre_state, set, code)`; one refusal produces one different input | Terminal | R1 | casper/src/blocks/proposer/proposer.rs::the_tracker_counts_only_identical_sets_and_keeps_exclusions_on_success |
| **F-U23-03** | LESS | **Less recovery than the fault needs**: the halt counter was read only by the autopropose timer; the attest-on-new-blocks tap and the explicit path never consulted it; the deploy-scoped path set no counter at all | `consecutive_failures` was written by the refusal arm and read only in the timer loop (`node/src/runtime/node_runtime.rs`); the attest tap had no halt input | a shard-level self-replay latch is read at the top of `do_propose` — so the timer, the attest tap, the not-due retry and an explicit propose all stop — and the timer parks on it | Terminal | R2 | casper/src/blocks/proposer/proposer.rs::a_self_replay_failure_with_no_pool_deploy_is_counted |
| **F-U23-04** | AS WELL AS | **Recovers the proposal while the same refused set returns**: the exclusion happened only at three, and a successful attestation cleared the run without holding the set | `clear_attempts` kept the exclusion but the set was never added before the threshold; the success arm cleared the refusal record | the first refusal marks the set suspect at the refusing pre-state; selection skips it there; the recovery success keeps both the suspect mark and the refusal record | Drift | R1 | casper/src/blocks/proposer/proposer.rs::a_self_replay_failure_is_bounded_and_not_counted_as_divergence |
| **F-U23-05** | PART OF | **Only part of the node recovers**: the proposer's tracker, selection, DAG view and runtime are separate; a runtime reset moves the root but not the tracker, and a tracker exclusion does not survive the reset or a restart | the tracker was process-local; `perform_reset` moves DAG, bodies and root with no proposer input | the durable `SelfReplayRecord` carries the stage and the fault's anchor; the boot read seeds the halt from a `ResetRequested`/`Halted` record; the proposer re-derives its selection after catch-up | Split | R3 | casper/tests/reset.rs::a_self_replay_reset_record_latches_the_next_boot |
| **F-U23-06** | OTHER THAN | **The recovery acts on the wrong state**: excluding the deploy from the *pool* (censorship) instead of selection; resetting the DAG when the fault is deploy-scoped; rebuilding at the same `(sender, seq)` and broadcasting both | exclusion is selection-only; a refused block is never stored or inserted; the sequence is `pre_state.seq + 1` | the exclusion is selection-only and pruned against the pool; only the attestation is broadcast; the refused body is recorded, never inserted | Structural | R1 | casper/src/blocks/proposer/proposer.rs::a_self_replay_failure_is_bounded_and_not_counted_as_divergence |
| **F-U23-07** | REVERSE | **The recovery reverses the intended direction**: after a refusal the node withholds the attestation (`suppress_attestation` sees nothing to finalise), making the cap permanent; or a reset rewinds past the finalised anchor | `attestation_suppressed` returns true when `nothing_to_finalize`, and the failed block left no work-bearing block; reset anchoring is `rewind_plan`'s finalised arm | `AttestOnly` bypasses the pace rule through `suppress_attestation_for`; the reset anchors at `rewind_plan.anchor`, the last finalised block | Terminal | R1 | casper/src/blocks/proposer/proposer.rs::an_attestation_only_build_is_not_withheld_by_the_pace_rule |
| **F-U23-08** | EARLY | **Recovery before the fault is established**: an attestation-only block on the first refusal defers a deploy that a changed pre-state would have carried; a reset on the first failure drops unfinalised blocks for nothing | no policy existed (the opposite: three strikes) | the set is suspect only at the refusing pre-state; a later pre-state retries it once, and a second different pre-state quarantines it | Structural | R2 | casper/src/blocks/proposer/proposer.rs::the_tracker_counts_only_identical_sets_and_keeps_exclusions_on_success |
| **F-U23-09** | LATE | **Recovery after the harm**: no time bound at a frozen height; the reset trigger was a divergence budget a self-replay fault never spends; the halt was the timer only; and the "one reset per anchor" bound was written but never read, so a recurrence would have reset again — a loop once the resume is automatic | the reset was raised only from an exhausted divergence record (`casper/src/multi_parent_casper.rs`); the timer halt lived in the node loop; `reset_attempted` had no reader | the node-level rung raises one finalised-anchor `ResetReason::SelfReplayFault` request, writes `ResetRequested` with the anchor first, and halts; a recurrence at the same anchor is `Halted` without a second reset, because the refusal carries the prior attempt across its record overwrite and the closure refuses it | Terminal | R3 | casper/src/blocks/proposer/proposer.rs::a_reset_at_an_anchor_already_attempted_is_refused |
| **F-U23-10** | BEFORE | **Recovery before evidence capture**: the refused body is never stored; the record is process-local; a reset or halt destroys the only copy | the refusal arm returned without writing any store; `put_block`/`insert` run only on `Ok` | `SelfReplayRecord` (capped body, verdict, cost pair, suspect ids) is written before the recovery transition; the codec refuses truncation, an unknown version and trailing bytes | Terminal | R2 | casper/src/blocks/proposer/proposer.rs::a_self_replay_fault_raises_one_reset_and_records_the_halt |
| **F-U23-11** | AFTER | **No post-recovery verification**: the reset was reported as success without re-deriving; only the autopropose halt was seeded at boot; restart re-entered the refusal; and the latch waited for an operator POST even after the reset had completed and the node had caught up | `perform_reset` returns the act, not the next proposal; the tracker was fresh on every process; the catch-up walk cleared only the reset marker | `seed_self_replay_from_store` latches `ResetRequested`/`Halted` before the timer spawn; a completed reset's catch-up moves the record to `Recovered` store-first and clears the latch with the operator route's own wake; the operator POST remains the fallback (reset disabled, no anchor, or the anchor's one attempt already spent) | Drift | R1 | casper/tests/reset.rs::a_caught_up_self_replay_reset_resumes_without_an_operator_post |

### Table C — law coverage

| deviation | law that captures it, or the law owed | why |
|---|---|---|
| U23-01/U23-02/U23-04/U23-07/U23-11 | **Law 94** — a local fault has a bounded exit: no transition retries an unchanged input (`Recovery.lean`) | the recovery is a state machine, not a retry policy; the theorem is `no_unchanged_retry` |
| U23-05/U23-09 | **Law 94** — `every_fault_reaches_safe`, and a reset anchors only at a finalised block (`reset_only_to_finalised`); composes with laws 72/73/76 | the reset record exists, the request is spent by the act, a stop stops |
| U23-03/U23-06/U23-08/U23-10 | **Operating policy**, not a consensus law: the halt is shard-local, the exclusion is proposer-local, the body is diagnostic | no state relation is changed; State-C rows in the register, not Lean |

### Provenance

Read: `casper/src/blocks/proposer/proposer.rs` (the refusal arm, the tracker, `create_block`'s
`AttestOnly` branch, `do_propose`'s latch), `node/src/instances/proposer_instance.rs`
(`needs_retry`), `node/src/runtime/node_runtime.rs` (the timer and attest taps, the boot seeds),
`casper/src/api/block_api.rs` (the latch and the snapshot), `casper/src/engine/reset.rs`
(`act_on_reset_request`, `perform_reset`, `return_unfinalised_deploys`),
`casper/src/interpreter_util.rs` (`ResetRequest`, `ResetReason`),
`block-storage/src/dag/dag_storage.rs` (`SelfReplayRecord`). Ran: the proposer, record, latch and
reset tests; `tools/check-hazop-worksheet.sh`. The incident's store, terms and refused body are
unavailable; the 45-hour timeline is a reported fact.

### U24 — The anchored join, the metered archive and the attested audit

**Design intent.** A running node's state is anchored and its post-anchor validation reads only the
certified window; a history range is debited before a body leaves; and an audit claim is stored only
after the node reproduces it. Every deviation lands in a refusal or a defined fallback — Syncing, a
terminal stop, a `402`/`429`, or a conflict record — never in a served state the node cannot
attribute.

**Guide words.** row: NO, MORE, LESS, OTHER THAN, REVERSE, BEFORE, AFTER · folded: AS WELL AS → MORE, PART OF → LESS, EARLY → BEFORE, LATE → AFTER

**Table A — deviations**

| ID | Guide word | Deviation | RCA → causal chain | Current behaviour | Class | Disposition | Falsifier |
|---|---|---|---|---|---|---|---|
| **F-U24-01** | NO | **A populated DAG with no verified certificate is booted as if it had an anchor** — the removed `CURRENT_ROOT` heuristic republished a DAG/tip root and ran | the running phase read the root from the tip rather than from the accepted anchor → a node could run one finality step behind the state it accepted, and nothing named the missing anchor | silent: the node serves and proposes from an unattributable state. **Closed 2026-11-15 (Laws 105/108, §168)**: `AcceptedState` is the only way into Running and the boot refuses a non-genesis DAG with no verified stored certificate | Drift | R1 | casper/src/engine/anchor.rs::a_genesis_anchor_must_match_the_pin |
| **F-U24-02** | MORE | **A peer serves more headers than the certificate committed to** — an extra ancestor, a sibling fringe member, or a fabricated branch | the metadata walk admits headers from several peers → without the statement's `metadataRoot` the extra header is indistinguishable from the committed set | loud: the walked set recomputes to another root and is refused. The joiner retries another peer and then stops in Syncing/terminal | Drift | R2 | casper/src/checkpoint.rs::a_metadata_commitment_is_bound_and_verifies |
| **F-U24-03** | LESS | **A range answer omits an ancestor the walk needs**, or a validation-window root cannot be hydrated | a peer answers the range but drops a parent → the hash-frontier fallback asks for it by hash; a window root that cannot be hydrated is a refusal before Running | loud: fallback for the transport case, refusal for the window case; the window is never widened | Drift | R2 | casper/src/engine/lfs_metadata_requester.rs::a_peer_that_ignores_the_range_is_reported_as_unsupported |
| **F-U24-04** | OTHER THAN | **An audit claim signed by another key, for another checkpoint, or with a derived root the local replay did not produce** | a signed claim is not a fact → acceptance is reproduction: the verifier compares every claimed fact with the node's own run and the signature with the named signer | loud: refused and recorded as conflict evidence; the accepted store's type has no public constructor | Drift | R2 | casper/src/audit.rs::an_attestation_from_another_key_is_refused |
| **F-U24-05** | REVERSE | **A credit invoice or a range nonce is replayed** to credit or serve twice | the meter's read-modify-write is serialized and the invoice/nonce sets are durable → a second use is refused | loud: `ReplayedInvoice`/`ReplayedNonce`; no second debit or credit | Drift | R2 | block-storage/src/history_meter.rs::a_replayed_range_nonce_is_refused |
| **F-U24-06** | BEFORE | **A body leaves before its range is debited** — the charge placed after the response is built and sent | the route built the range, then charged; a failure after the body was sent is uncollectable | closed by construction: the handler builds, charges, and only then answers, so a refused range sends nothing | Drift | R1 | block-storage/src/history_meter.rs::a_range_without_credit_is_refused_before_a_body_is_read |
| **F-U24-07** | AFTER | **A failed possession challenge settles nothing**, so the archive keeps its fee and stays selected | the challenge outcome was not wired to settlement → an archive that cannot serve keeps its place | loud: `settle_period(false)` forfeits the period and marks the peer; the selector excludes it for a cooldown | Drift | R2 | block-storage/src/history_meter.rs::a_failed_challenge_forfeits_the_period_and_marks_the_peer |
| **F-U24-08** | MORE | **The metadata commitment admitted a header's fringe membership and fringe state root uncommitted** — a peer could change consensus-relevant metadata under the same certificate | the commitment projection hashed only body-carried fields, though the fringe fields feed finality and were published as validated → the projection now includes sorted fringe and the fringe state root, and the producer/joiner/audit check the set's shape | closed: the per-header commitment detects a changed member, an older fringe state and a swap of recent fringe states | Drift | R2 | casper/src/checkpoint.rs::the_fringe_claim_is_committed_per_header |
| **F-U24-09** | OTHER THAN | **A metadata-only statement and a history-only statement with the same root shared a signed digest** | both optional fields appended the same `0x01 || root` bytes → a presence bitmap and per-slot domain tags make the four shapes distinct; the neither-present shape keeps v1 | closed: the shared Rust/Python fixture pins the shapes and a signature over one does not verify the other | Drift | R2 | casper/src/checkpoint.rs::the_optional_slots_cannot_be_transposed |
| **F-U24-10** | LESS | **The validation window was committed but only the sync used it** — nothing at acceptance refused an uncertified historical root that happened to be in the state store | `AcceptedState::window()` had no reader and the boot passed an empty set → `AcceptedWindow` is enforced by a pre-replay gate and rebuilt/verified at boot | closed: the gate consults the window, not the store, and a historical root is refused as `UncertifiedPreState` | Drift | R2 | casper/src/blocks/block_processor.rs::the_pre_replay_gate_refuses_an_uncertified_historical_pre_state |
| **F-U24-11** | AFTER | **The genesis pin was checked after the acceptance writes and `CURRENT_ROOT` publication** | the genesis-only branch hydrated state and wrote the body/DAG/approved/history floor before constructing the anchor; the boot published before its pin check → the pin is checked immediately after content verification, the accepted state is held through the writes, and the boot checks before publishing | closed: a wrong pin writes nothing and never publishes; a later correct pin succeeds without a reset | Drift | R2 | casper/src/engine/node_syncing.rs::a_wrong_genesis_pin_is_refused_before_any_acceptance |
| **F-U24-12** | BEFORE | **The audit checked commitments over body-derived headers before authenticating the fringe fields** | a body has no fringe or fringe state root, so the reconstructed header was zero-filled and the window could falsely disagree → the audit hydrates every closure header, checks its state roots against the body, and verifies both commitments over the hydrated set | closed: a missing header is INCOMPLETE, a served mismatch is a disagreement, and the genesis header is checked against its body | Drift | R2 | casper/src/checkpoint.rs::the_genesis_header_must_agree_with_its_body |
| **F-U24-13** | LESS | **A benchmark counted a digest string and a log line as signature evidence** | Python cannot verify secp256k1, so `PASS` rested on attestations naming a digest and a quorum log line — an unsigned statement could pass → the node exposes `POST /api/v1/checkpoint/verify` (digest recompute, signatures over bonded stake, `3s > 2t`); the benchmark posts both served certificates and requires the verdict | closed: an unsigned attestation is refused structurally, a missing verdict is INCONCLUSIVE, a verifier refusal is FAIL, and the log line is corroboration only | Drift | R2 | tools/tests/test_c339_acceptance.py::test_an_unsigned_attestation_is_never_a_pass |
| **F-U24-14** | LESS | **The accepted audit record was written as three separate KV operations** | a crash between the attestation, head and nonce writes left a visible claim with an outdated head or an unconsumed nonce → one store writes all four rows (claim, head, nonce, answer) in one batch, with monotonic head/nonce checks under one gate | closed: a failed batch leaves none of the rows, and a reopen sees the claim, head, nonce and answer together or not at all | Drift | R2 | block-storage/src/audit_store.rs::a_failed_batch_writes_none_of_the_claim |
| **F-U24-15** | AFTER | **A same-nonce retry after a restart could not return the answer it had already been given** | idempotency was a process-local map, while the durable nonce was spent → the answer is persisted with the claim and read before any replay; a spent nonce with no stored answer is a defined `409` | closed: a new process returns the original report and claim for the same nonce, and a spent nonce without an answer is refused by name | Drift | R2 | node/src/runtime/audit_service.rs::a_retry_after_restart_returns_the_stored_answer |
| **F-U24-16** | NO | **A restarting validator finds a populated DAG but no stored checkpoint certificate, so the correct boot refusal becomes a permanent inability to run** — `/health` never answers | the collector's attestation set is its own plus `comm_util.connected_peers()` (`node/src/runtime/checkpoint_collector.rs:354-394`) and certificates are not gossiped; the sync branch fetched and used a verified certificate but did not persist it, so the store could be empty at restart, and `casper/src/engine/node_launch.rs` refused a non-genesis DAG with no certificate | **Closed 2026-11-20.** The sync branch records and adopts the verified certificate before the engine uses it; the reconnect branch calls `acquire_boot_certificate`, which re-verifies a stored head or pulls the configured source, verifies against the genesis bonds, shard-checks, records and adopts, and refuses by name (no stored certificate / no source / fetch or verify error); a fetched anchor outside this node's DAG is `fetched-certificate-anchor-not-held`. The pre-fix failure is retained in `spec/audit/evidence/rc4-local-20261120-0669419/` | Terminal | **R1** | casper/src/engine/node_launch.rs::no_stored_certificate_and_no_source_leaves_the_decision_to_the_dag |
| **F-U24-17** | OTHER THAN | **A subcommand other than `run` reaches a builder that only accepts `run`**, so `rnode audit` cannot build a node configuration at all | `node/src/main.rs:295` passes an `Audit` `Options` to `Configuration::build`, which returns "`run` subcommand is required" for every other variant (`node/src/configuration/configuration.rs:81-86`); the audit's own `--data-dir`/`--config-file` never reach the builder | loud exit 1 with a Configuration error, before any replay; no `audit.json`. Dead since the audit feature landed. Observed in `spec/audit/evidence/rc6-local-20261120-0669419/`. **Closed by construction 2026-11-20:** `build_run` and `build_audit` are distinct; the audit's genesis must be named, so the defaults cannot be silently substituted. The full replay is the RC-6 release check | Structural | **R1** | node/tests/audit_cli.rs::the_audit_subcommand_builds_the_audited_chains_config |
| **F-U24-18** | AFTER | **The audit's replay target names a different anchor shape than the one requested**, so the replay stops before deriving a root | `casper/src/engine/recovery.rs:133` requires an anchored reply to be `hashes = [anchor]`; the audit built the target from the certificate's whole `fringe_hashes` and set `anchor = Some(anchor)` → `DISAGREE` with 101 bodies consumed and `derivedRoot: null` | **Closed 2026-11-20.** `anchored_target` builds the reply shape the protocol serves (`finalized_fringe_response`: `[anchor]`, anchor post-state); the certificate digest's `AnchorNotInFringe` check is the membership guard. `check_target` is unchanged — the caller was wrong, not the C259 guard. The pre-fix failure is retained in `spec/audit/evidence/rc6-fixed-local-20261120/` | Terminal | **R1** | node/src/runtime/audit.rs::anchored_target |

**Table C — law coverage**

| deviation | law that captures it, or the law owed | why |
|---|---|---|
| U24-01 | Law 108 and Law 105 | the running state carries its anchor and root by construction; a failed sync is not running |
| U24-02, U24-03 | Law 105 and Law 109 | the metadata set and the validation window are the statement's commitments; the joiner refuses rather than widening |
| U24-04 | Law 112 | an accepted claim is one this node reproduced; the claim chains to its signer's head |
| U24-05, U24-06 | Law 110 | a served range is accounted before it leaves; invoices and nonces are single-use |
| U24-07 | Law 111 | settlement is determined by the possession-challenge outcome |
| U24-13 | Law 104 | a certificate is attributable only when its signatures are checked against the bond set; the node's verifier is that check |
| U24-14, U24-15 | Law 112 | an accepted claim is one this node reproduced and recorded; its head, nonce and answer are one record |
| U24-16 | Law 108 is the safety half; **availability is `owed` as a design requirement, not a law** | a liveness/availability property is not a state relation; the refusal is correct and the availability path is the row's control |
| U24-17 | not a law — **R1 by construction** | the bad dispatch is a type error once the run and audit builders are distinct; there is no state relation to prove |
| U24-18 | Law 106's replay soundness assumes a complete history; **no law covers the fetch protocol** | the deviation is the transport that supplies the history, not the verdict relation the law proves |

### U25 — The RC-2 fringe/dedup node (2026-11-20)

**Design intent.** A fringe merge finalises a layer only when every user deploy in it either survives
in the merged state or was a duplicate of a kept deploy (or an effect-free dummy); a duplicate
rejection is not a lost write, and a genuine finalised write is never dropped. The node must not turn
a harmless dedup into a halt, and must not hide a genuine loss behind an exemption.

**Why this node exists.** RC-2's local arm stalled deterministically at the height-30→31 fringe. The
same signed `Nil` deploy (an autopropose dummy, `3045022100933e…`) was gossiped into several
validators' pools and included in more than one concurrent block. The merge correctly deduplicated
it; `finalised_floor` classified the duplicate's host as a finalised-write loss and refused every
retry (129 identical merge traces). RC-1 local passes at the same source; the failure is RC-2's.

**Guide words.** row: NO, MORE, AS WELL AS, PART OF, OTHER THAN, REVERSE, EARLY, LATE, BEFORE, AFTER · vacuous: LESS

LESS is vacuous: the loss classification is a set difference; there is no quantity to compare.

| ID | Guide word | Deviation | RCA → causal chain | Current behaviour | Class | Disposition | Falsifier |
|---|---|---|---|---|---|---|---|
| **F-U25-01** | OTHER THAN | A **duplicate** rejection (the deploy id is also in a kept chain) is classified as a user-write loss | `rejected_user_hosts` tests only `!is_system_deploy_id(first_id)` (`casper/src/merging.rs`); it never checks the kept deploy set; `DeployChainIndex::deploys_are_conflicting` treats a shared id as a conflict → the merge keeps one copy and rejects the other | the lossy ledger excludes the duplicate; the floor no longer fires on it | Terminal | R1 (the lossy ledger is the constructor) | casper/src/merging.rs::a_duplicate_rejection_is_not_a_loss |
| **F-U25-02** | MORE | The floor refuses **more** than the invariant: host overlap is refused even when the rejected effect survives | `finalised_floor(&conflict_scope, &rejected_user_hosts)` (`casper/src/multi_parent_casper.rs`; `merging.rs`) consumes the lossy set | issue #803: the floor protects only already-final hosts (`already_final_hosts`); a unique loss in the layer being finalised is resolved and recorded (Law 133), while duplicates remain excluded from the lossy set | Terminal | R2 (the protected-final floor remains the guard) | casper/src/merging.rs::a_unique_user_rejection_is_a_loss |
| **F-U25-03** | OTHER THAN | `ledger_ok=false` reports a false ledger violation | the same duplicate-blind set (`casper/src/multi_parent_casper.rs`) | a safe duplicate trace reads `ledger_ok=true` | Drift | R2 (the trace is the loud surface) | casper/src/merging.rs::a_duplicate_rejection_is_not_a_loss |
| **F-U25-04** | AFTER | A fringe rejection is written into the next block's `rejectedDeploys`; a duplicate could become a historical row | `casper/src/blocks/proposer/block_creator.rs` copies `fringe_rejected_deploys`; `casper/src/interpreter_util.rs` compares the block's ledger | the lossy ledger excludes the duplicate before the write | Drift | R2 (the ledger is the surface) | casper/tests/n420_boundary_merge.rs::sibling_hot_cell_merges_keep_one_value_and_name_a_rejection |
| **F-U25-05** | NO | The floor calls D933 “a finalised deploy” though it is an autopropose dummy `Nil`, never settled or finalised | `node/src/runtime/node_runtime.rs` injects the signed `Nil`; `casper/src/blocks/proposer/proposer.rs` signs it; `is_system_deploy_id` only excludes 33-byte ids | the effect-free exemption removes the dummy from the loss set | Terminal | R1 (the effect-free construct is the guard) | casper/src/merging.rs::an_effect_free_rejection_is_not_a_loss |
| **F-U25-06** | AS WELL AS | RC-2's “shared” drill runs autopropose; RC-1's does not | `tools/devnet.sh` defaults autopropose on; `tests/release-claim-2.py` does not pass `--no-autopropose`; `tests/release-claim-1.py` does | the two claims exercise different rigs; the dummy path is RC-2-only | Drift | R4 (rig assertion owed) | owed: the RC-2 rig assertion |
| **F-U25-07** | OTHER THAN | A node stall was recorded as `not run / precondition`, not as a safety/consensus failure | `tests/release-claim-2.py` mapped any drill failure with no cycles to the precondition verdict | a partition-phase failure is now a `fail` with the phase and error | Drift | R4 (verdict mapping) | owed: the RC-2 verdict test |
| **F-U25-08** | PART OF | RC-1's `rejectedDeploys` scan is id-level, not effect-level | `tests/release-claim-1.py` fails on `found=True` without checking the effect; the marker id appears in conflict-mode `rejectedDeploys` with the effect retained | the scan is not yet scoped to the confirmed deploy | Drift | R4 (scope, no new claim id) | owed: the scoped RC-1 scan test |
| **F-U25-09** | BEFORE | The precondition path does not attach the merge traces it already has | `tests/release-claim-2.py` copies only the stdout/stderr tail on the drill failure; the traces are in `RNODE_TRACE_DIR` | the failure can still read as evidence-insufficient | Drift | R2 (the trace is the surface) | owed: the RC-2 trace attachment |
| **F-U25-10** | LATE | A fringe may co-finalise mutually deploy-incompatible blocks; the conflict is discovered only at the merge | `block-storage/src/dag/finalizer.rs` checks sender coverage + supermajority only; `finalitySafe` (`spec/Rchain/Casper/Liveness.lean`) has no compatibility clause | issue #803: a conflicting pair in the finalising layer now resolves deterministically with the loser recorded; `finalised_floor` protects only already-final hosts; Law 133 (`Rchain.MergeProgress`) proves total resolution and a next block | Drift | R1 (finalising-layer conflict resolution; Law 133) | casper/src/merging.rs::a_conflicting_pair_in_the_finalising_layer_resolves_and_records_the_loser |
| **F-U25-11** | EARLY | Finality is granted early (whole layer), the conflict is discovered late, the refusal is last | `casper/src/multi_parent_casper.rs`; `MergeDecision.Safe` (`spec/Rchain/Casper/MergeDecision.lean`) has no `finalising` set | issue #803: the old same-layer floor refusal is removed; a conflict in the layer being finalised yields a safe exit (keep winner, record loser) and `next_block_exists` (`Rchain.MergeProgress.law133b`) | Drift | R3 (safe exit landed; Law 133) | casper/src/merging.rs::a_conflicting_pair_in_the_finalising_layer_resolves_and_records_the_loser |
| **F-U25-12** | REVERSE | The user-host floor ignores system chains; a rejected CloseBlock chain may drop the liveness anchor | the floor reads `rejected_user_hosts` only; the conflict-scope resolution has no system filter | C344 regression while fixing RC-1 | Drift | R2 (the C344 guard is the surface) | casper/src/merging.rs::a_system_rejection_is_not_a_loss |
| **F-U25-13** | AS WELL AS | A finalized-but-rejected deploy is reported as `finalizedSuccess` with `settlementConfirmed: true`, because settlement checked only its inclusion block's finality | the deployment endpoint reads only `is_finalized(inclusion)`; the merge's `rejected_deploys` was not consulted | issue #803: the rejection record is read through a durable rejected-deploy index and the typed stage reports `finalizedRejected` with `settlementConfirmed: false` | Drift | R2 (the settlement surface is the guard; amended Law 126) | node/src/web/http.rs::issue_803_a_finalized_rejected_deploy_is_not_confirmed |

**Table C — law coverage**

| deviation | law that captures it, or the law owed | why |
|---|---|---|
| U25-01, U25-02, U25-03, U25-05 | **Law 119 (landed)** — a duplicate or effect-free rejection is not a lost deploy | `Rchain.MergeDecision.law119` / `law119_falsifier` prove the lossy set excludes a kept or effect-free id; the Rust witness is `rejected_user_hosts` with the four `rc1_guard_tests` cases (duplicate, unique loss, dummy, system). |
| U25-10, U25-11 | **Law 133 (landed)** — a finalising merge resolves conflict in the layer it finalises and every valid view has an enabled next block | `Rchain.MergeProgress.law133a`/`law133b`; the old same-layer floor is the stuck mutant, and the new floor protects only already-final hosts. |
| U25-12 | Law 113 and C344 | a finalised close chain is consensus-mandated; the user/system split and the existing C344 tests are the guard. |
| U25-13 | **Law 126 (amended)** | settlement is finalized kept inclusion; a finalized rejection record yields `finalizedRejected` and never confirms. |
| U25-06, U25-07, U25-08, U25-09 | not a law — **R4 / R2** | the deviations are in the harness, claim scope and evidence capture; the falsifiers are the rig assertion, the trace-derived verdict, and the scoped scan. |

### U26 — Durable state and its inverse (2026-11-23)

**Design intent.** Every durable state the node writes has a named writer, a named clearer or a named
reason it is never cleared, a resolution class, a test, and a surface; no state is left with neither
an inverse nor a report.

**Why this node exists.** The function nodes say what the node does; none says what it is left
*holding* when it stops. A record written before a destructive act, a ledger row whose verdict never
arrives, or a counter that only grows can persist for ever while every function node reads "handled".
The census makes that set explicit, classes each state by how it is allowed to end, and links each to
the function row that already dispositions its hazard. It adds no release claim and changes no
consensus rule.

**Guide words.** row: NO, AFTER · folded: MORE → NO, LESS → NO, PART OF → NO, AS WELL AS → NO, OTHER THAN → NO, REVERSE → NO · vacuous: EARLY (state, not timing), LATE (state, not timing), BEFORE (state, not timing)

**Table A — deviations**

| ID | Guide word | Deviation | RCA → causal chain | Current behaviour | Class | Disposition | Falsifier |
|---|---|---|---|---|---|---|---|
| **F-U26-01** | NO | **A durable state can exist with no named clearer and no report**, and nothing refused the omission | the store list, the literal keys and their maintenance paths were prose only; `tools/check-hazop-worksheet.sh` reads Table A and cannot see a record that has no row | fixed by the census: every DB, key and marker emitted by `tools/emit-durable-states.sh` is a D26 row or an X26 exclusion, and the checker refuses an unclassified identifier | Drift | R2 | tools/check-durable-state-census.py::the_census_is_total |
| **F-U26-02** | NO | **`unrestorableRecords` is published but no trigger stops a divergent view**: with `casper.self-reset` off and no safe anchor the reset request is consumed and the proposer keeps proposing | `note_unrestorable_if_exhausted` writes a durable `DivergenceHalt` store-first and notes the process registry (`casper/src/multi_parent_casper.rs`); `Proposer::do_propose` and `park_while_halted` consult it, so every trigger refuses; `clear_autopropose_halt` requires the refused block hash to clear it (`casper/src/api/block_api_impl.rs`) | production stops on every trigger, serving continues, and the operator's acknowledgement is the only exit | Terminal | R2 + R3 | casper/tests/divergence_halt.rs::a_spent_restore_budget_halts_every_proposal_trigger_and_survives_a_restart |
| **F-U26-03** | AFTER | **A halt recorded after the latch is observed leaves a crash window** in which a restart silently resumes production | the latch must be store-first: a process that crashes between the in-memory flag and the durable record is not halted on the next boot | the durable record is written before the registry is noted, and the surface reports `durable: false` when the write did not land | Drift | R2 | casper/tests/divergence_halt.rs::the_halt_record_is_durable_before_the_latch_is_observed |
| **F-U26-04** | NO | **An unreadable divergence-halt record read as "no halt on record"**, so a fresh process could propose on a view whose durable halt it could not read | `seed_divergence_halt_from_store` returned `Err` without installing anything and `setup_shard_runtime` only logged; the registry was empty, which the proposer could not tell from absence | fixed (C409, #658): the registry carries `HaltCell::Unreadable`, `ProposeHealth::with_shard_id` marks the shard unknown at construction, the boot seed marks it before and on a failed read, and `Proposer::do_propose` refuses with `DivergenceHaltUnreadable`; a successful read retires it; serving continues | Drift | R2 | casper/tests/divergence_halt.rs::a_failed_boot_read_stops_every_proposal_trigger_until_a_successful_read |
| **F-U26-05** | NO | **An acknowledgement of an older halt could delete a newer one**: read A → acknowledge A → delete → registry-clear were separate awaits, so a halt B recorded between them was removed | the clear path had no transaction lock and consulted only the record it read, not the newest standing halt | fixed (C409, #658): a per-shard transition lock serialises `record_halt` against `acknowledge_divergence_halt`; the acknowledgement names the newest standing halt; a newer halt survives and a restart still finds it | Drift | R2 | casper/tests/divergence_halt.rs::an_acknowledgement_of_an_older_halt_does_not_clear_a_newer_halt |

**Table D — durable-state census**

| ID | Durable state (key/DB) | Writer → clearer (path::symbol) | Resolution class | Test | Surface | HAZOP/law link |
|---|---|---|---|---|---|---|
| **D26-01** | `RESET_MARKER_DB` + `RESET_MARKER_KEY` | `casper/src/dag.rs::write_reset_marker` → `casper/src/engine/catchup.rs::run_catchup` | auto-recover | `casper/tests/reset.rs::a_crash_after_the_rewind_is_repaired_at_boot_by_the_marker` | `field:resetMarker` | F-U12-01 · Law 72/72b |
| **D26-02** | `OWN_LATEST_KEY` | `casper/src/dag.rs::write_own_latest` → `casper/src/dag.rs::clear_own_latest` | auto-recover | `casper/src/dag.rs::the_own_sequence_record_round_trips_and_clears` | `field:ownSequenceRecord` | candidate:own-sequence-record · Law 122 |
| **D26-03** | `HALT_RECORD_KEY` | `casper/src/dag.rs::write_halt_record` → `casper/src/api/block_api_impl.rs::clear_autopropose_halt` | operator-action | `casper/tests/reset.rs::a_halt_written_before_the_restart_is_read_at_the_next_boot` | `field:proposalHalted` | F-U10-02 · vacuous: operator policy |
| **D26-04** | `HEALTH_COUNTERS_KEY` | `casper/src/dag.rs::write_health_counters` → none: three monotone counters; clearing one would falsify the shard's own history | operator-action | `casper/tests/reset.rs::the_shard_health_counters_survive_a_restart` | `field:finalityStallEpisodes` | F-U10-01 · vacuous: monotone history |
| **D26-05** | `LEGACY_BODY_SCAN_KEY` | `casper/src/dag.rs::write_legacy_body_scan_marker` → none: a one-time completion record; a crash before the write rescans on the next boot | auto-recover | `casper/src/block_disposition.rs::the_legacy_scan_adopts_every_unaccounted_body_and_writes_its_marker` | `field:orphanBodies` | F-U19-07 · Law 88a |
| **D26-06** | `SELF_REPLAY_RECORD_KEY` | `casper/src/dag.rs::write_self_replay_record` → `casper/src/dag.rs::clear_self_replay_record` | auto-recover | `casper/tests/reset.rs::a_self_replay_reset_record_latches_the_next_boot` | `field:selfValidationRefusal` | F-U23-09 · Law 94 |
| **D26-07** | `BLOCK_DISPOSITION_DB` + `LEGACY_BLOCK_DISPOSITION_DB` + `V3_MIGRATION_KEY` + `V3_MIGRATION_COMPLETE` | `casper/src/block_disposition.rs::BlockDispositionStore::mark_pending` → `casper/src/block_disposition.rs::BlockDispositionStore::settle` | auto-recover | `casper/src/block_disposition.rs::a_stored_body_without_a_dag_entry_is_reoffered` | `field:pipelineFaultsOutstanding` | F-U19-01 · Law 88a |
| **D26-08** | `block-metadata` | `casper/src/multi_parent_casper.rs::mark_failed` → `casper/src/multi_parent_casper.rs::restore_divergent_justifications` | operator-action | `casper/src/multi_parent_casper.rs::the_attempt_cap_is_reached_not_exceeded` | `field:divergenceHalt` | F-U5-02 · Law 53c |
| **D26-09** | `finalized-store` + `FINALIZED_FRINGE_KEY` + `RECOVERY_PENDING_KEY` | `casper/src/engine/node_syncing.rs::mark_recovery_pending` → `casper/src/engine/node_syncing.rs::report_restored_checkpoint` | auto-recover | `casper/src/engine/node_syncing.rs::checkpoint_readback_and_pending_marker_removal_are_required` | `field:finalizedHeight` | F-U3-01 · Law 108 |
| **D26-10** | `checkpoint-certificates` + `checkpoint-anchors` + `checkpoint-head` + `checkpoint-history` + `CHECKPOINT_HEAD_KEY` + `HISTORY_FROM_KEY` | `block-storage/src/checkpoint_store.rs::record` → none: the served head is monotone and certificates are retained evidence | operator-action | `block-storage/src/checkpoint_store.rs::a_record_is_found_by_its_digest_anchor_and_as_the_head_after_a_reopen` | `field:checkpoint` | F-U24-01 · Law 105 |
| **D26-11** | `audit-claims` + `audit-conflicts` | `block-storage/src/audit_store.rs::accept` → none: accepted claims and refused conflicts are retained evidence | operator-action | `block-storage/src/audit_store.rs::a_failed_batch_writes_none_of_the_claim` | `field:audit` | F-U24-14 · Law 112 |
| **D26-12** | `blocks` + `BLOCKS_DB` | `casper/src/block_disposition.rs::BodyDispositionWriter::store_body_and_mark_pending` → `casper/src/block_disposition.rs::BlockDispositionStore::settle` | auto-recover | `casper/src/block_disposition.rs::a_stored_body_without_a_dag_entry_is_reoffered` | `field:orphanBodies` | F-U19-05 · Law 88a |
| **D26-13** | `EQUIVOCATION_EVIDENCE_DB` | `casper/src/dag.rs::record_equivocation` → none: durable offence evidence; deleting it would destroy the only copy of the offence | operator-action | `casper/src/dag.rs::the_equivocation_evidence_survives_a_restart` | `field:equivocationEvidence` | candidate:equivocation-evidence · Law 52 |
| **D26-14** | `GATEWAY_TXN_DB` | `casper/src/gateway/ledger.rs::TxnLedger::put` → none: coordinator records reach a terminal state and are never deleted | operator-action | `casper/src/gateway/ledger.rs::record_vote_overwrites_a_repeated_shard_vote` | `field:gatewayTxn` | vacuous: node-local records, not consensus state |
| **D26-15** | `rspace-history` + `rspace-roots` + `rspace-cold` + `CURRENT_ROOT` | `rspace/src/history/roots_store.rs::record_root` → none: the root is a single pointer, rewritten by a reset and never deleted | auto-recover | `casper/tests/current_root_publication.rs::a_failed_insert_leaves_the_current_root_where_it_was` | `field:rspaceRoot` | F-U15-03 · Law 80 |
| **D26-16** | `SHARD_ID_MARKER` | `node/src/runtime/node_runtime.rs::write_marker_durably` → `node/src/runtime/node_runtime.rs::check_shard_data_dir` | safe-halt | `node/src/runtime/node_runtime.rs::setup_refuses_a_directory_owned_by_another_shard` | `log:node/src/runtime/node_runtime.rs::check_shard_data_dir` | vacuous: boot refusal is the guard |
| **D26-17** | `STORE_FORMAT_MARKER` | `node/src/runtime/node_runtime.rs::check_store_format` → none: a newer-format marker refuses to open; only an operator upgrade or downgrade changes it | safe-halt | `node/src/runtime/node_runtime.rs::a_store_from_a_newer_build_is_refused_and_this_build_stamps_what_it_opens` | `log:node/src/runtime/node_runtime.rs::check_store_format` | W-N11-03 · vacuous: boot refusal is the guard |
| **D26-18** | `DIVERGENCE_HALT_KEY` | `casper/src/divergence_halt.rs::record_halt` → `casper/src/divergence_halt.rs::acknowledge_divergence_halt` | operator-action | `casper/tests/divergence_halt.rs::a_failed_boot_read_stops_every_proposal_trigger_until_a_successful_read` | `field:divergenceHalt` | F-U26-02 · F-U26-04 · F-U26-05 · Law 76 |
| **D26-19** | `OUTBOX_DB` | `casper/src/outbox/ledger.rs::OutboxLedger::put` → none: terminal delivery records are retained; there is no outbox or delivery GC by design | operator-action | `casper/src/outbox/ledger.rs::a_delivery_record_survives_a_reopen_and_the_marker_round_trips` | `route:/api/v1/outbox` | candidate:outbox-delivery · vacuous: node-local, never consensus state |

**Table E — resolution classes**

| class | what it means | required mechanism | required proof | ladder |
|---|---|---|---|---|
| **auto-recover** | the node clears or repairs the state on boot or on the next advance, with no operator | a named detector, a named clearer, and a restart/crash test | the test names both the write and the clear | R1 (designed out) or R3 (detected reset + catch-up) |
| **operator-action** | the state is correct to persist until an authenticated operator acts; this includes append-only evidence and monotone counters, which the node must not clear | the route or command, the authority check, and a store-first clear | a route/command test, or a counted `owed:` | R2 (loud) + R4 (runbook) |
| **safe-halt** | the node must stay halted — or refuse to open — to protect consensus | the invariant or law, a surface, and the documented exit (itself an operator-action) | the law and a refusal test | R2, with the halt as the safeguard |

A state that is never cleared by design (a monotone counter, an append-only evidence store) is
classed **operator-action**: the node must not clear it, and only an operator may archive or remove
it. The class is about who is allowed to end the state, not whether an end is desirable.

**Table F — excluded look-alikes**

| ID | Literal / path | Why it is not a recovery state |
|---|---|---|
| **X26-01** | `deploy-index` | an index derived from `blocks` and block metadata; `casper/src/dag.rs::repair_derived_index_rows` re-derives stale rows, so a wrong entry is repaired, not exited (F-U17-11) |
| **X26-02** | `deployer-index` + `DEPLOYER_INDEXED_FROM_KEY` + `DEPLOYER_INDEX_COUNT_KEY` | a resumable backfill cursor and count over the surviving block set; a restart resumes or re-derives it, and it is not read to decide what the node does |
| **X26-03** | `work-seen-store` | a proposer work-licence cache pruned below finality; a stale row delays a proposal, it does not strand the node |
| **X26-04** | `history-meter` | archive accounting per paying peer; a lost or stale meter costs service revenue, not node recovery |
| **X26-05** | `deploy-pool` | deploy work, self-clearing on inclusion or expiry; the expiry boundary is F-U7-01's |
| **X26-06** | `eval-history` + `eval-roots` + `eval-cold` | the evaluator's scratch RSpace, rebuilt from the committed roots and never read as consensus |
| **X26-07** | `mergeable-channel-cache` | a merge-time cache rebuilt from the blocks it is asked about |
| **X26-08** | `native-changes-cache` | a merge-time cache rebuilt from replayed blocks (issue #74) |
| **X26-09** | `reporting-cache` | trace/reporting output; losing it costs observability, not recovery |
| **X26-10** | `transaction` | mapped in `rnode_db_mapping()` but never opened anywhere in this tree; a dead mapping, recorded so a later pass does not count it as coverage |
| **X26-11** | `rejected-deploy-index` | an index derived from each block body's `rejected_deploys` ledger; `casper/src/dag.rs::repair_derived_index_rows` removes rows naming a block the DAG no longer holds, and a missing row is reconstructed by the next attached body |

**The grep recipe.** The census's completeness is re-derived by
`tools/emit-durable-states.sh`, which runs exactly these scans and stops at the first `#[cfg(test)]`
in each file:

```
git grep -n 'Db::new(' -- casper/src/storage.rs
git grep -n 'Db {' -- casper/src/storage.rs
git grep -nE 'pub const [A-Z0-9_]*_DB: &str' -- casper/src/storage.rs block-storage/src/block_store.rs
git grep -nE '(pub )?const [A-Z0-9_]*(_KEY|_MARKER|_COMPLETE|CURRENT_ROOT):' -- \
  block-storage/src/dag/dag_storage.rs casper/src/dag.rs casper/src/block_disposition.rs \
  block-storage/src/approved_store.rs block-storage/src/audit_store.rs \
  block-storage/src/checkpoint_store.rs rspace/src/history/roots_store.rs rspace/src/state/instances.rs
```

The scan's limit is stated rather than implied: it is the set of store files named here, so a new
store module is added to the recipe deliberately. A durable identifier added to one of these files
fails `tools/check-durable-state-census.py` until it has a Table D row or a Table F exclusion.

**Provenance.** read: the files and symbols named in Tables D and F, the diagnostics standard
(`docs/src/spec/node-diagnostics.md` §3–§5), and the existing U11–U25 rows linked above. ran:
`tools/emit-durable-states.sh`, `tools/check-durable-state-census.py`, and
`tools/check-hazop-worksheet.sh` against `dev` at `f9e509038`. not read: the whole of
`casper/src/dag.rs`, `casper/src/multi_parent_casper.rs` and `casper/src/block_disposition.rs` — the
named functions only; the LMDB environment internals; and the evidence runs behind the linked
`F-U*` rows. The derivation record is
`spec/audit/evidence/658-durable-state-census-20261123/`.

## 4. The fault tree

```
                    the node cannot repair itself
                                │
    ┌────────────┬──────────────┼──────────────┬──────────────┐
    │            │              │              │              │
 the merge    the file       the lock      the operator   the buffers
 refuses      ingests       serializes     cannot see     never shrink
    │            │              │              │              │
 F-U4-01..05  F-U8-01        F-U9-01        F-U10-01       F-U9-04 caches
 F-U1-01      F-U8-02        F-U9-02        F-U10-02       F-U9-05 pool
 F-U5-02      F-U8-03        F-U9-03        F-U10-03       F-U2-01 guard
    │         F-U2-01           │              │          vs partition
    │            │              └──────┬───────┘              │
    └────────────┴─────────────────────┤                      │
                                       │                      │
                     ┌─────────────────┼──────────────────────┘
                     │                 │
                a NODE stalls     the CHAIN stalls       the net runs out
                 (TE-5)            (TE-1, TE-6)              (TE-4)
                     │                 │                       │
                F-U5-01 no reset   F-U3-01 no fringe      R2's bounds —
                path once running  to restore from, and    the three
                     │             F-U5-01's absence is    unbounded ones
                   ── R3 ──        what makes it permanent  are the whole
                (owner: #328)             │                 finding
                                      ── R3 ──
                                   (owner: #328)
```

**The tree's one sentence.** Every branch ends in the same place: a state the node cannot leave, or a
resource no rule releases — reached with a log line at most, and with no operation to undo it. The
loudness is nearly all won; the undoing is entirely owed.

## 5. The R3 gap, and its owner

**The gap.** A node that cannot locally heal has, today, exactly one way back: an operator stops it and
deletes the shard data dir by hand, so `dag_set` empties and `NodeSyncing` runs. That path is written
down — as a *comment*, in `casper/src/dag.rs:534` ("the only way back is deleting the shard data dir so
`dag_set` empties and `NodeSyncing` runs") — and it is the only one. For the *chain* (TE-6) there is no
path at all: the 2026-10-08 witness recorded four divergent heads, one restart experiment on two nodes
(which restored production and added two more heads), and finality frozen at 101 throughout.

**The owner, and what it became.** The reconciliation utility is **#287** — "bring a busted network back
to one chain without a genesis" — and its design has been corrected twice by measurement since this page
was written, which is why the paragraph here describes what it *does* rather than what it was first asked
for:

- the first form was "read `last-finalized-block` from every node and **stop if they disagree**", which
  the issue replaced with a **meet** — the deepest block a strict supermajority of *stake* has finalised,
  because stopping leaves the operator to choose a winner by hand and an operator choosing is how a stall
  becomes a lie;
- the second form was a **unanimous-anchor gate** (identical finalised height *and* hash on every node),
  which is honest and unusable where the tool is needed: on a four-validator net with two stopped, the
  three survivors read finalised 102 / 97 / 110, which is an ordinary producing chain rather than a
  disagreement. That gate was #287's design "as it stands" for a while, and the tool said so everywhere it
  printed;
- what is in the tree now (§98) is the **meet over artefacts**: every node *attests* its finalised block
  (`/api/finality-attestation`, signed by its validator key and bound to the run's nonce), every block the
  tool touches is verified from the preimage of its hash (`/api/block/{hash}/raw`), the point is the
  deepest block a strict supermajority of stake has finalised, and a *proven* equivocator's stake leaves
  both sides of the fraction. Where nothing is finalised at all there is nothing to meet on, and the
  operator names the block (`RECONCILE_ANCHOR`), which the tool labels as their root rather than a meet it
  computed.

Its invariants are this page's TE-5/TE-6 separation in one line: *never* treat an unfinalised block as the
truth, and *never* drop a deploy silently — and, after §98, a third: *never* weigh a report it has not
verified.

**What stays in the tree when #287 lands.** The utility is the operator's tool (R4's runbook, made
executable), and it is delivered — the operator path exercised on a frozen net, the meet exercised on a
devnet. The *node-side* rung — a running node that detects its own unrecoverable divergence and resets
itself — is F-U5-01, and it is a separate unit: #287 repairs a chain from outside, while F-U5-01 would let
a node rejoin one from inside. They share the detection (a divergence record that exhausts its restore
budget) and the reset primitive; they do not share a deliverable, and F-U5-01's acting half is **#320**.

**Ships dark.** A reset is destructive. If F-U5-01 is built, it ships detect + log + count first, so an
operator sees what it *would* have done before it is allowed to do it — and F-U10-01's stall-reason
surface is the prerequisite, not a nicety.

**The second owner, 2026-11-11 (#564).** The self-replay fault is the rung's other running-node case,
and it is a different safety argument: the refused block was **never inserted, stored or broadcast**,
so rewinding to the last finalised anchor drops nothing this node published, and the refused deploys
are returned to the pool before the rewind. It is therefore on by default (`casper.self-replay-reset`)
rather than behind `casper.self-reset`, attempted at most once per finalised anchor, and with the
switch off the node halts proposing and attesting instead. The reset lifecycle it reuses is U11–U16's;
the automatic post-catch-up resume (F-U23-11) and the refused-body surface are wired and tested
(`a_caught_up_self_replay_reset_resumes_without_an_operator_post`; `a_self_replay_reset_record_latches_the_next_boot`
for the boot-seeded surface; `an_over_cap_refused_body_is_visible_as_unavailable_with_its_length` for
the cap), and the one-reset-per-anchor bound now has a reader
(`a_reset_at_an_anchor_already_attempted_is_refused`). The three-arm drill's packed, digest-verified
evidence is `spec/audit/evidence/n564-self-replay-recovery-drill-20261111/raw/drill-readout.md`. What
remains is **RC-B**, which is Aria's.

**Built, 2026-10-10 (#320, register C274).** Dark first was the rule and it was kept: the detector, the
`unrestorableRecords` count and the dry run shipped in §82, and the acting half came after, **off by
default** behind `casper.self-reset` — so the two-key shape this paragraph asks for is what landed (the
node detects, counts and logs; the operator consents). The prerequisite is in the tree too
(F-U10-01's surface, refined by #318). See F-U5-01's row for what the rung still owes (the engine-level
test, the restart-surviving marker, and the Lean step + companion theorem).

## 6. What this pass corrects in the record

1. **The 2026-10-08 incident had two faces, and the register carries one.** C248's row says *"It is not
   C215: no two-node divergence, no `InvalidPreStateHash` between peers"*. The TE-1 witness for the same
   incident records the opposite above the write loss: `state-hash disagreement on pre-state: block
   #104` with three different `#104` hashes cited, and four distinct `#106` blocks. **Adjudication**: the
   clause is true of the *write-loss mechanism* (which is why no node refused a block at height 103) and
   false as a statement about the incident. #280 remains open on the second failure, and this is recorded
   rather than silently corrected.
2. **The log C248's residue clause 4 asked for now exists.** That clause says *"#280's second failure
   (validators stopping production) is not causally closed — it needs node A's log around #106."* The
   witness contains exactly that line — `ERROR Self-created block #106 (seq 106) failed validation: the
   block's rejected-deploy set does not match its parent` — and the two restart experiments that show the
   pre-restart failure was transient *process* state. The register's residue is therefore narrower than
   it reads.
3. **The witness mis-cites the reconciliation issue.** It says *"a candidate mechanism is proposed in the
   reconciliation issue (#283)"*. #283 is `perf(#144): measure soft-checkpoint cost before choosing the
   first TPS lever`; the reconciliation utility is **#287**. A citation defect in a committed artifact —
   the class the OCapN HAZOP recorded as R4, and the reason §7's provenance is a list rather than a
   gesture.
4. **The two documents label the same validators with different letters.** The #280 capture fixes
   `A 0410b8c5, B 041ed2a2, C 04d7707c, D 04dce59b`; the witness calls `041ed2a2` **D**, `04d7707c`
   **B** and `04dce59b` **C**. Same keys, rotated letters — so a reader cannot join the two by name, and
   the witness's "A and D share a host" conclusion is about `0410b8c5` and `04dce59b`, not about the
   capture's A and D. Worth fixing in the witness before it merges.
5. **The programme's own seed catalogue carries a claim this pass refutes.** It listed *"Unbounded
   merge-scope search — measured (`search_census`) but not bounded"* as an R1/R2 candidate. The
   measurement is real and **the bound is too**: `SearchBudget::NODE` (10,000,000 steps / 1,000,000
   options, `sdk/src/dag/merging.rs:280`) is applied to the merge search at `casper/src/merging.rs:1851`,
   and *exceeding* it is precisely the drop F-U4-01 rows. What is unbounded is the **neighbouring fold**,
   which the acceptance sheet already records: `fold_rejection`/`traverse_tree` take no budget and
   `traverse_tree` walks with no visited set (H-U4-04, U4's `PART OF`, `owed` here). So the seed's
   conclusion was right about the node and wrong about the site — it pointed at the one place a budget
   already exists.
6. **Two of the rows above were not found by this pass, and the page says so rather than implying
   otherwise.** F-U4-04 came from #281's review and F-U4-05 from the fix for the CI hang that review led
   to. Both deserve their row and both were missed here, and the reason is specific enough to be useful:
   this pass looked for hazards in **behaviour** — what a node does when a store read fails, a lock is
   poisoned, a search is refused — and neither of these is a behaviour. One is a **sidecar** that kept one
   action per slot; the other is a **type** whose order disagreed with its equality. The class they share
   is the one the ladder's first rung exists for, and it is reachable only by reading the types rather
   than the control flow — which is the pass this page has not yet run.

## 7. Provenance

read: `casper/src/merging.rs` (the three refusal sites, `MergeReport`, I1/I2, `MergeOutcome`),
`casper/src/blocks/block_processor.rs` (the drop arm and the deferral note), `casper/src/multi_parent_casper.rs`
(`ValidateError`, the `:850` funnel, `RESTORE_ATTEMPT_LIMIT`, `restore_is_warranted`, `mark_failed`, the
neglect rule), `casper/src/interpreter_util.rs` (`validate_block_checkpoint`, `describe_no_advance`, the
merge-report warn, the stall warn), `casper/src/dag.rs` (`insert` and its discipline comment,
`update_metadata`, the shard-dir comment), `casper/src/engine/node_launch.rs` (the boot `if` chain),
`casper/src/engine/node_syncing.rs` (`MAX_SYNC_ATTEMPTS`, the terminal stop, `populate_dag`),
`casper/src/blocks/block_receiver.rs`, `casper/src/blocks/block_retriever.rs`,
`casper/src/engine/node_running.rs`, `casper/src/blocks/proposer/proposer.rs`, `casper/src/api/block_api.rs`,
`casper/src/protocol/comm_util.rs`, `block-storage/src/dag/finalizer.rs`, `block-storage/src/dag/liveness.rs`,
`node/src/api/dto.rs`, `node/src/api/conversion.rs`, `node/src/runtime/node_runtime.rs`,
`node/src/runtime/node_main.rs`, `node/src/main.rs`, `sdk/src/dag/merging.rs` (`SearchBudget`),
`rspace/src/lock.rs`, `rspace/src/history/radix_tree.rs`, `rspace/src/history/instances/radix_history.rs`,
`rspace/src/hot_store.rs`, `rspace/src/rspace.rs`, `spec/Rchain/Casper/Stranding.lean`,
`docs/src/formal/progress.md` (the shape/cause vocabulary), `docs/src/spec/testnet-acceptance.md` §1–§2
(the study nodes, the top events, the TE-1 recovery verdict),
`spec/audit/evidence/n280-merge-loses-a-write-results.md`, the TE-1 witness at
`spec/audit/evidence/te-1-2026-10-09-four-divergent-heads.md` — which was on branch `spec/te-1-witness`
when this pass ran and has been **in this tree** since PR #298, so a claim taken from it while it was a
branch says so — and the reconciliation issue **#287**. ·
ran: `git rev-parse HEAD`, `git status`,
`git fetch`, `git show origin/spec/te-1-witness:<path>` (the file is readable in the tree now, so this
was the step it took then), `grep`/`ls`/`sed` over the files above (read
only), and `tools/check-hazop-worksheet.sh`. The anchors were re-derived in this pass; the ones on
`casper/src/dag.rs:489/696/729/736` and the two test names in §3's F-U4-03/F-U5-02 were re-read directly
after the earlier reads, because a citation this page publishes is a claim.

not read: the whole of `casper/src/merging.rs` (3,800+ lines), `casper/src/dag.rs`, and
`casper/src/multi_parent_casper.rs` — the named functions only; `spec/AUDIT.md`'s and
`spec/findings.tsv`'s C248 row in the register's emitted form; the remaining `spec/audit/evidence/`
runs; and the `rspace` history and store internals beyond the named cache and lock sites.

**Debt.** falsifiers owed: 23 · node-words owed: 44 · census tests owed: 0 · census surfaces owed: 0

*(A `F-` row with an `owed` falsifier is a deviation this pass **dispositioned** but did not **prove**;
the number above is checked against the page by `tools/check-hazop-worksheet.sh`, so it cannot rot.
`node-words owed` counts the acceptance worksheet's `row`-declared guide words this pass has not yet
reached.)*

## 8. Why this failure is hard to reach — the hardening, and what the R3 backstop is for

F-U5-01's arm spent three instruments failing to produce the state the reset repairs (the partition, the
state tamper, the perturbed build — §108, §110, §113), and the honest reading of that is not "the arm is
unrun" but **"the state has been designed out".** The hazard was dispositioned against the ladder's target
("ideally **unrepresentable**; where it is not, fail loudly and hard-reset"), and the tree has moved it
towards that first rung by *removing its producers* rather than by handling it better. Each step is
measured:

1. **The producer was deleted, not guarded.** §92's self-reject and TE-1's four heads came from the
   fringe-record store's `min` tie-break: two honest blocks finalising one fringe from two bases wrote one
   key, and the tie-break chose a `state_hash` the node had already built on. Law 66/67/68's per-block
   redesign retired the store, the join and the tie-break — *"two blocks that disagree are two visible
   claims, not one rewritten value"* — so the class has no producer left. **Measured**: `up --validators 4
   --fresh` in ordinary operation produced **zero** `[fringe-divergence]` and **zero** self-rejections over
   ~170 blocks, where the pre-fix build stalled three of four nodes at height 49 (§108, `#344`).
2. **The merge is a pure function of the parent set.** `casper/tests/merge_determinism.rs` is the standing
   property — two arrival orders of one block set merge identically — and **E1 measured it live**: a
   partition's two heads simply *re-converged* on reconnect, because a node with a different block set
   computes the same answer for a delivered block (`e1-partition.md`). So the whole family of
   *view* differences — a lag, a split, a reordered delivery — no longer produces a `Divergence` at all.
3. **What remains is healed before the budget spends.** A view-dependent refusal is revalidated up to three
   times (`restore_divergent_justifications`), and the budget only spends if the node's view is *still*
   divergent — so the counter the reset acts on is a **backstop for a genuine, persistent** disagreement,
   not for the ordinary lag of a producing net. The rule's own doc is explicit that it *"does not
   manufacture agreement"*: a node whose view has converged restores the block, and one that is still
   divergent is right to keep refusing.
4. **And the three instruments' failure is the measurement of (1)–(3).** A partition could not create a
   difference; a state tamper *did* change the computation (it stalls the chain with the merge's own
   documented wrong-base error) but could not be *aimed* at the block the merge selects; a whole-build
   perturbation produced the divergence and the spent budget **96 times** and then found nothing to rewind
   *to* — because a node that diverges before finalising anything has no anchor. The state R3 repairs
   needs a **partial** divergence: one that arises *after* a node has finalised, which is exactly the class
   (1) removed the producer of.

**What the R3 backstop is therefore for.** The deviation's *disposition* is still **R3** — a hard reset and
catch-up is what the node does if it ever gets there — but its *likelihood* is what the hardening changed:
nothing in the tree's own operation produces the state. So the arm being unrun is not a gap in coverage; it
is the **strongest form of the first rung applied to the hazard**, and the rung's remaining duty is not to
drill the reset but to keep it **safe if it ever fires**: the durable half, the two-phase crash marker, the
boot repair, the fatal stop when it cannot carry on, and the ordered request/spend — each pinned by a test
and, where the state is representable, by a law (72–76). That is the same standing a fire escape has: harden
the building so it is never needed, and keep the escape sound and tested in pieces.

**What it is not.** The hazard is not *impossible* — a future regression, or a genuine disagreement no
local restore heals (TE-6, the net-wide case), would still need R3 or the reconciliation. The claim is
narrower and checkable: **the producers this tree had are gone, and the three instruments that tried to
re-create one could not** (§110, §113). Nothing here rests on the arm having run.

**The progression, and the limit that has to be said with it.** An inherently safe design *retires* the
reproducible failure mode — that is what the first rung means, and it is forward motion: the states this
row's own reproductions exhibited (§92's self-reject, TE-1's four heads) **cannot be constructed from before
any more**. But the progression has a limit, and it is the point a reader is owed: **retiring the old
producer says nothing about what this build's failure mode would be.** The old reproduction is evidence
about the old build. **No failure mode is statable for the current one** — every candidate reduces either to
*a future regression that reintroduces a producer* (a statement about a build that does not exist) or to a
net-wide disagreement whose cause is by construction not in the tree (TE-6) — and **a failure mode nobody can
name is a nebulous risk, not a register item.** This repository's own rule is that a statement nothing can
falsify is not a statement (the register's `vacuous` status); an item that cannot be reproduced, cannot be
named and cannot be falsified is that shape, whatever column it sits in. So the arm is recorded here as a
risk and kept **out of the debt**, F-U5-01's row says so in its own words, and what remains checkable is the
backstop's own pieces — which is the whole of what "keep the fire escape sound" means.

## 9. RCA for U19/U20 — every silent path on the acceptance transition

This section is the detailed root-cause matrix behind U19/U20. It is deliberately **not** a Table A
shape (no `F-U*` ten-column rows); it records the state-machine, failure-masking and concurrency
lenses and the adversarial check against the live evidence. The live build is `d1af45d1`; HEAD
adds #486 and is named where a row is narrowed there.

| # | Path / fact | State left behind | Loudness today | P0 response |
|---|---|---|---|---|
| S1 | `block_receiver.rs:429-434` reserves `BeginStoreBlock` before every fallible step; `continue`s at 445/467/478/495/524 never revert | `receive_st[id]=BeginStoreBlock` forever; every re-offer returns `begin_stored=false` and is silently skipped; the retriever keeps asking | one error at the first failure, then silence | revert on every exit; `check_if_known` before begin; bound `receive_st` |
| S2 | `block_processor.rs:261-298` panic/`Internal`/SelfEquivocation/insert error | stored body, no DAG entry, children parked; `ack_received` already removed the retriever entry | one `log.error`; no count/status/retry | disposition ticket + retry/Blocked |
| S3 | `dag.rs:1284-1290` `contains` short-circuit after a partial insert | metadata exists, representation/index may not; retry returns `Ok(())` and never repairs | retry silent | complete the missing steps idempotently; boot repair |
| S4 | `node_runtime.rs` `put_to_incoming_queue` uses `chan::try_send` and discards the bool | a full re-injection of a stored parent is dropped; child waits | now logged; no counter | count/bounded send or fault |
| S5 | `multi_parent_casper.rs:1653-1660` discards `BlockIndex` error | index/regeneration failure invisible at acceptance | silent | warn/count |
| S6 | `node_runtime.rs` relay spawn discards per-peer results | an admitted deploy no peer takes is stranded | silent | count/log; bounded JoinSet |
| S7 | receiver/pump/processor tasks have dropped `JoinHandle`s | a panic/early exit stops the pipeline | silent | supervised JoinSet/panic hook |
| S8 | receiver lock across DAG repr read; `update_metadata` lock across LMDB read | a stalled store read blocks all receiver progress/inserts | hang candidate | hoist reads; no await under guard |
| S9 | `receive_st` has no bound | leaked `BeginStoreBlock` entries grow | silent | bound/fold guard |
| S10 | `check_if_known` after `begin_stored` | ignored old block leaves permanent state | debug line only | reorder |
| S11 | `compute_bonds` fallback to block-carried bonds | finality/fringe can read attacker-chosen bonds after a history fault | silent when maps agree | warn/count |
| S12 | `out_tx` unbounded; pump blocks on bounded processor queue | stalled processor grows memory | silent | bound/count |
| S13 | serial packet loop awaits a peer stream | a stalled peer serializes all inbound handling | silent | per-peer concurrency/stream timeout |
| S14 | `validate_and_add_to_dag` is dead code with a different failure contract | no runtime effect; divergence trap | n/a | deleted in this pass |
| S15 | only `Ok(())` is sent to `validated_tx` | a refused parent's already-waiting child is never released | log only | release event for refused inserts; idempotent `finished_if_present` |
| S16 | receiver-full/retriever-capacity drops can precede `ack` or be unobserved | a stored body is never re-queued/re-requested | live: drop; HEAD: retained but no status | count/retry/fault |

**The live transition, stated without overclaiming.** The evidence proves the body/DAG split
(block store has 6..250; DAG at 5; post-state absent), not the phase. The two surviving branches
are (a) `NodeSyncing` with a failed recovery attempt, and (b) `NodeRunning` with S1/S2/S3 at block
6. The HAZOP and P0 safeguards cover both; the operator `status/operator`/logs remain the
discriminator. A private chain is separately proven by A's 267 heights against finality 3 and is
the U20 side, not a hypothesis.

**Adversarial checks.** The local `rnode:477` four-validator run accepted the exact block shape
and a user-deploy recovery; the code diff #478 does not touch the follower validation path; the
existing `F-U4-01` already owns the Internal/no-requeue row. Claims that do not survive these
checks are not recorded as root causes.

### U27 — Developer rewards: the post-genesis service (2026-11-24)

**Design intent.** A fee-funded developer-reward service is switched on by ordinary deploys, never by
a consensus change, and every manifest, claim and beneficiary change has exactly one disposition.

**Why this node exists.** The protocol's reserved fee share is genesis-only, so the service that
spends it is the part that must be activatable later. Its hazards are contract-layer hazards — a
duplicate epoch, a forged beneficiary, an over-claim — and none of the function nodes above studies
them. `examples/devrewards/` is the implementation; `docs/src/node/developer-rewards.md` is the
operator path.

**Guide words.** row: NO, MORE, LESS, PART OF, AS WELL AS, OTHER THAN, REVERSE, EARLY, LATE, BEFORE, AFTER

**Table A — deviations**

| ID | Guide word | Deviation | RCA → causal chain | Current behaviour | Class | Disposition | Falsifier |
|---|---|---|---|---|---|---|---|
| **F-U27-01** | NO | **A second accepted manifest for an epoch with a different root** would pay two populations from one epoch | `accept` stores one digest per epoch; a differing digest is refused and appended to `conflicts` without replacing the first | refused, and the conflict is readable (`settlement("conflicts")`) | Drift | R2 | casper/tests/devrewards_flows.rs::the_settlement_pays_a_claim_once_and_refuses_a_conflicting_manifest |
| **F-U27-02** | MORE | **A claim for more than the leaf commits** would pay an amount no attestor signed | the leaf commits the key and the amount; a different amount has no leaf under the root and the proof fold cannot reach it | refused as `invalid proof`; the paid balance is unchanged | Authority | R1 | casper/tests/devrewards_flows.rs::the_settlement_pays_a_claim_once_and_refuses_a_conflicting_manifest |
| **F-U27-03** | LESS | **A claim the treasury cannot cover** would be marked paid and lost | the transfer is attempted first; the paid marker is written only on a `(true, …)` reply | refused; the marker is not written; the same claim succeeds after funding | Terminal | R2 | casper/tests/devrewards_flows.rs::an_underfunded_claim_is_refused_and_can_be_retried |
| **F-U27-04** | PART OF | **A partial manifest presented as the epoch's whole** would redefine the root for part of the population | acceptance is all-or-nothing per epoch: one root, one digest, one total; a second root is a conflict | refused; the conflicting evidence is kept | Drift | R2 | casper/tests/devrewards_flows.rs::the_settlement_pays_a_claim_once_and_refuses_a_conflicting_manifest |
| **F-U27-05** | AS WELL AS | **The same attestor signature supplied twice** would count as two signers and meet the threshold alone | `countAtts` keeps a set of seen public keys and counts only a key's first valid signature | the replay reaches the threshold count as one; activation refuses at a threshold of two | Authority | R1 | casper/tests/devrewards_flows.rs::a_replayed_attestation_counts_once |
| **F-U27-06** | OTHER THAN | **A claim for an epoch nobody accepted** would consult the treasury on an empty record | `claim` looks up the accepted entry first and answers `unknown epoch` without calling `pay` | refused before any authority is consulted | Drift | R2 | casper/tests/devrewards_flows.rs::the_settlement_pays_a_claim_once_and_refuses_a_conflicting_manifest |
| **F-U27-07** | REVERSE | **A beneficiary change applied backwards in time** would redirect an already-anchored reward | `register` appends `(height, beneficiary)`; `beneficiaryOf(key, asOfHeight)` returns the latest entry at or below the anchor | a change at height 5 is invisible at height 2 and visible at height 5 | Authority | R1 | casper/tests/devrewards_flows.rs::the_beneficiary_registry_is_self_scoped_and_anchor_versioned |
| **F-U27-08** | EARLY | **A claim before activation** would spend the reserve while the network has not switched the service on | `pay` reads the treasury's active flag and refuses while it is false | refused as `treasury inactive`; the vault balance does not move | Authority | R2 | casper/tests/devrewards_flows.rs::the_settlement_pays_a_claim_once_and_refuses_a_conflicting_manifest |
| **F-U27-09** | LATE | **A claim resolved after a later beneficiary change** would pay the new address for an old anchor | the anchor height stored with the epoch is passed to the registry, not the claim's block height | the anchor's version is paid | Authority | R1 | casper/tests/devrewards_flows.rs::the_beneficiary_registry_is_self_scoped_and_anchor_versioned |
| **F-U27-10** | BEFORE | **A manifest built before its anchor is final** would be attested over a block that can vanish | `build` refuses a non-finalized anchor and refuses a deploy after the anchor | refused by the tool; no manifest is produced | Drift | R2 | tests/test_devrewards_manifest.py::test_an_unfinalized_anchor_is_refused |
| **F-U27-11** | AFTER | **A crash or restart after a paid claim** would pay it again | the paid marker is part of the settlement's state, which is a chain object; a replay re-executes the same deploy log and reaches the same marker | a replayed claim is refused `already paid`; the paying block replays at the recorded cost | Terminal | R2 | casper/tests/devrewards_flows.rs::the_settlement_pays_a_claim_once_and_refuses_a_conflicting_manifest |

## 10. Alpha-testnet recurrence HAZOP and CoC hardening (2026-12-26)

**Reviewed revision.** `dev` at `0f14a7e9d01f0b18da98bb2b44a30f2e254dbf07`; the evidence dossier is
`spec/audit/evidence/alpha-recurrence-20261226/README.md`. The study re-reads the December 2026
episodes as one recurrence, not as isolated bugs: #789's unfunded-spend merge refusal (fixed by
#792) and #788's missing own-record block at restart are the immediate cases; the earlier family is
#73, #70/#105, #157, #213, #223, #280/#51, #315, #405, #420/#479/#485/#522, #477/#487, #564,
#647 and #763/#766. Existing U1–U27 rows remain authoritative where they already own a deviation;
the rows below add only the residue the recurrence analysis found. The cross-cutting causes are
**log-only refusals without a health projection**, **loss-blind/terminal refusal paths**, **stale
or partial durable ordering**, and **a typed model that covered a strict subset of the production
transition table**.

### U28 — Crash-consistent own record and restarted production

**Design intent.** A validator's durable own-sequence record and its locally held block remain
consistent across restart: it never signs at or below the record, a missing recorded block is
adopted or retired inside a bounded evidenced window, retirement wakes a safe re-derivation, and
every wait/refusal names its reason on health or retry surfaces.

**Guide words.** row: NO, MORE, LESS, AS WELL AS, OTHER THAN, REVERSE, LATE, BEFORE, AFTER · folded: PART OF -> BEFORE (the record stores only height:seq:hash, not the block body), EARLY -> LATE (the phase-wait and retirement bounds are one timing obligation)

**Table A — deviations**

| ID | Guide word | Deviation | RCA -> causal chain | Current behaviour | Class | Disposition | Falsifier |
|---|---|---|---|---|---|---|---|
| **F-U28-01** | NO | **A `clear_own_latest` failure ended the reconciler with no continuation, leaving the proposer waiting forever on a record no peer could supply while `/health` stayed ready.** | `reconcile_own_record` logs and returns after one `clear_own_latest` error; proposer retries `OwnSeqNotReconciled`; the reconciler was a bare task. | The clear/read is retried `OWN_RECORD_STORE_RETRIES` times; a persistent failure publishes a named `BlockReason::own_record` blocked phase and the task runs under `spawn_supervised`. | Terminal | R2 | casper/src/engine/node_launch.rs::a_persistent_own_record_retirement_failure_blocks_loudly |
| **F-U28-02** | MORE | **An unreconciled wait retries every 2 s with no backoff or episode bound when the reconciler cannot advance the record.** | `OwnSeqNotReconciled` is `Deferred{retry:true}`; `OWN_RECORD_WAIT_RETRY` wakes the proposer; the pure `supervisor::Fallback` bound is not wired to this loop. | Named warning and a paced 2 s retry; no adaptive bound or operator halt for a permanently unadvanceable wait. | Drift | R3 | node/src/instances/proposer_instance.rs::an_unreconciled_own_record_is_retried_without_external_traffic |
| **F-U28-03** | LESS | **Fewer real peer requests occur than the 30-ask bound claims because the block retriever leases a hash for 30 s.** | The reconciler loops 30 times at 2 s; `BlockRetriever` suppresses re-requests inside its 30 s lease, so a 60 s wait produces about two network actions. | Log says 30 attempts; retriever dedup remains; retirement may rest on two discovery broadcasts. | Drift | R3 | casper/src/engine/node_launch.rs::a_missing_own_record_block_is_asked_for_boundedly_then_retired |
| **F-U28-04** | AS WELL AS | **Alongside a stale read, `clear_own_latest` deletes unconditionally and can remove a newer record written while the reconciler waited.** | The reconciler reads, asks, rechecks then clears; the durable clear has no compare-and-delete and the writer can raise the record between the read and clear. | No stale-write regression after the monotone write guard; compare-and-clear remains the named hardening slice. | Authority | R2 | casper/src/dag.rs::the_own_sequence_record_round_trips_and_clears |
| **F-U28-05** | OTHER THAN | **The reconciler accepts `dag_set.contains(hash)` as reconciled, while the proposer reads the `latest_msgs` snapshot.** | Validation-failed blocks can enter the DAG set but not the latest-message map; the reconciler exits "reconciled" while `own_seq_decision` still waits for the snapshot. | Both predicates remain; the mismatch is not currently distinguished in the reconciler. | Terminal | R3 | casper/src/engine/node_launch.rs::an_adopted_own_record_block_is_kept_and_not_retired |
| **F-U28-06** | REVERSE | **Retirement reverses the record's protection: once cleared, the proposer may reuse the recorded sequence while a disconnected peer still holds the block.** | Retirement accepts the slow-peer risk after 30 asks; `OwnSeqDecision` then derives from the snapshot; a later arrival of the old block is a duplicate. | Bounded retirement remains the liveness choice; the risk is documented but not guarded by a quorum witness. | Authority | R3 | casper/src/engine/node_launch.rs::a_missing_own_record_block_is_asked_for_boundedly_then_retired |
| **F-U28-07** | LATE | **The 300 s phase wait plus 60 s of asks can exceed #788's 120 s restart acceptance window.** | `reconcile_own_record` waits up to five minutes for `Running`, then asks 30 times at 2 s. A disposable restart qualification on 2027-01-02 (`d8414dce78`, see `spec/audit/evidence/788-restart-qualification-20270102/`) restarted a lone validator over a signed own record whose block its DAG did not hold: it reached `Running` in 0.058 s, retired the record at 60.03 s and proposed a new block at 61.10 s after `Running` (62.0 s from launch), inside the 120 s bound. | No production change to the phase-wait/accepted bound; the qualification covers a node that is already `Running`. A node whose catch-up keeps it non-`Running` for a material part of five minutes can still exceed 120 s. | Drift | R4 | node/src/instances/proposer_instance.rs::an_unreconciled_own_record_is_retried_without_external_traffic |
| **F-U28-08** | BEFORE | **The signed own record was written before the block body was stored and its DAG entry accepted.** | `BlockCreator::create` wrote the record before returning; the proposer validated, stored and inserted later; a crash or validation refusal could leave a record with no block (structurally possible; not proven as #788's cause). | The proposer writes the record after block body persistence and DAG insertion and before `propose_effect` broadcasts; an error before that leaves no record and no peer-visible block. | Drift | R2 | casper/src/blocks/proposer/proposer.rs::the_own_record_is_written_after_the_block_body_and_dag_entry |
| **F-U28-09** | AFTER | **After a higher sequence is recorded, a lower or conflicting write could replace it; `write_own_latest` was an unconditional put despite its monotone contract.** | `BlockDagKeyValueStorage::write_own_latest` wrote any height/seq/hash; the own-sequence floor depends on monotonicity. | The store refuses lower sequences and conflicting same-sequence blocks, accepts the equal record idempotently, and raises on a higher record. | Authority | R2 | casper/src/dag.rs::the_own_sequence_record_never_regresses_or_conflicts |

### U29 — Cost-accounting merge and terminal refusal recovery

**Design intent.** A merge rejects an unfundable spend at chain granularity rather than its host
block or a mandatory close/system chain; it recomposes to quiescence, refuses rather than drops a
finalised user-host loss, and makes every residual refusal a typed, witnessed, operator-visible
state that survives restart.

**Guide words.** row: NO, MORE, LESS, AS WELL AS, PART OF, OTHER THAN, REVERSE, LATE, BEFORE, AFTER · vacuous: EARLY (no temporal threshold in this node; ordering risks are BEFORE/AFTER)

**Table A — deviations**

| ID | Guide word | Deviation | RCA -> causal chain | Current behaviour | Class | Disposition | Falsifier |
|---|---|---|---|---|---|---|---|
| **F-U29-01** | NO | **No merge-local exit when a mandatory CloseBlock/system chain depends on the unfundable spender.** | `compose_cost_accounting` names the spender; `refusal_closure` returns none when any closure member is a system deploy; the merge loop returns `Err` if nothing was dropped; every proposal repeats the same deterministic refusal. | Fail-closed refusal, preserving C344; no block is produced and restart re-derives the same inputs. | Terminal | R3 | casper/src/merging.rs::unfundable_spender_with_dependent_system_chain_still_refuses_merge |
| **F-U29-02** | MORE | **A non-underflow accounting error (bad conversion, split/overflow, store/decode error) withholds the whole merge with an empty refused-chain list.** | Early `?` paths in `compose_cost_accounting` leave `refused_chains` empty; `dropped=false` returns the original `Err` rather than a typed refusal witness. | Whole-merge refusal with a string error; no per-slot witness or partial recovery. | Terminal | R2 | casper/src/merging.rs::a_spend_whose_funding_chain_lost_is_rejected_rather_than_halting_the_merge |
| **F-U29-03** | LESS | **Less health than the refusal needs: a cost-accounting refusal never reaches `ShardHealth` or `readyReasons`.** | Only `observe_fringe_floor_result` records a fringe refusal; cost-accounting and other merge errors become `BugError`, while `/health` builds readiness from the five closed reasons and `proposalHalted` is only the height-gap latch. | `/health` can report `ok=true`, `ready=true`, `readyReasons=[]`, `proposalHalted=false`, `primaryFringeMergeRefused=false` while every proposal fails. | Drift | R2 | node/src/diagnostics/health_contract.rs::ready_reasons_is_a_closed_vocabulary |
| **F-U29-04** | AS WELL AS | **Alongside the refusal, no scheduled retry, failure counter or timer halt is set for a proposal-path merge `Err`.** | `create_block` `Err` bypasses the post-build `consecutive_failures` increments and maps to `BugError` with `ProposalDisposition::Refused`; trigger paths still call again, but no instance-scheduled retry or halt latches. | Repeated error log on each external trigger; autopropose timer remains live; no named fail/retry state. | Terminal | R2 | node/src/instances/proposer_instance.rs::a_refused_propose_is_logged_and_not_retried |
| **F-U29-05** | PART OF | **The typed rejection ledger has no cost-accounting reason, so an intentional cost rejection can read as unexplained.** | `ChainRejectionReason` has no cost-accounting variant; `rejection_has_a_reason`/`chain_rejection_reason` know only fork/base/conflict/dependency/final; cost-refused chains only increment `rejected_cost_accounted_chains`. | The report can carry `Unexplained`/an I1 alarm for a deliberate refusal; the structural fix was not changed. | Drift | R2 | casper/src/merging.rs::unfundable_spender_preserves_independent_same_host_system_and_user_chains |
| **F-U29-06** | OTHER THAN | **A deterministic merge refusal is reported as internal `BugError`, not as a typed merge refusal.** | `merge` returns `Result<_, String>`; `create_block` propagates it; `ProposeStatus::BugError(String)` carries no closed cause and has no retry/terminal policy. | Operator sees "internal error"; valid/bug refusal classes are indistinguishable. | Drift | R2 | node/src/instances/proposer_instance.rs::a_refused_propose_is_retried_with_nobody_asking |
| **F-U29-07** | REVERSE | **The finalised-floor refusal has no inverse: the same view refuses on every retry, and a restart loses the process-local flag.** | `finalised_floor` refuses when a rejected user host is finalised; the refusal names the floor but there is no reset/repair transition; `fringe_proposal_refusal` is memory only. | Refusal is named in health while set; restart clears the flag and the next merge re-fires the same refusal. | Terminal | R3 | casper/src/merging.rs::the_finalised_floor_refuses_a_rejected_finalised_host |
| **F-U29-08** | LATE | **Detection is late or absent after restart.** | A cost refusal occurs only on a merge attempt; with `--propose-on-deploy` no attempt follows restart until a new deploy; the refusal is not persisted. | No boot probe or durable refusal; health stays green until the next trigger. | Drift | R2 | node/src/web/http.rs::health_reports_fringe_refusal_without_changing_pool_capacity |
| **F-U29-09** | BEFORE | **No durable witness is written before the refusal returns.** | `refusal_closure` returns only `Option`, losing which system chain blocked; the merge returns `Err(String)`; no typed witness or store write precedes it. | Only the error log names the cost; the blocking close chain and rejected closure are not durable. | Drift | R2 | casper/src/merging.rs::a_system_deploy_in_the_dependent_closure_is_not_dropped |
| **F-U29-10** | AFTER | **After refusal there is no operator clear/resume path for a merge refusal.** | `clear_proposal_isolation` clears only the height-gap latch; there is no merge-refusal record or admin route; a restart re-enters the same refusal. | Repeated attempts log the same error; no state transition, resume or acknowledgement reaches the operator. | Terminal | R4 | casper/src/merging.rs::the_finalised_floor_refuses_a_rejected_finalised_host |

### U30 — Silent-halt detection, health projection and bounded escalation

**Design intent.** With admitted work and no accepted progress, a shard publishes the cause and age
on one operator/public surface, keeps the alarm until progress rather than a local send or restart,
and distinguishes the expected resting tail (#793) from a work-bearing stall.

**Guide words.** row: NO, LATE, AS WELL AS, REVERSE, EARLY, PART OF, LESS, OTHER THAN · folded: MORE -> AS WELL AS (an extra alarm without the work predicate is the same projection gap), BEFORE -> EARLY (clearing before confirmation is the EARLY row), AFTER -> LATE (observation only after a new block is the LATE row)

**Table A — deviations**

| ID | Guide word | Deviation | RCA -> causal chain | Current behaviour | Class | Disposition | Falsifier |
|---|---|---|---|---|---|---|---|
| **F-U30-01** | NO | **A proposer that refuses every attempt (own-record wait, self-replay, key-equivocation, divergence, resource pressure) can still report ready and accept deploys.** | `ready_reasons` has five inputs only; `api_health` never passes `ProposeHealth` or `OwnSeqNotReconciled`; terminal halts appear only on the operator surface. | Public `/health` can say ready while the operator sees a halt/wait; own-record wait logs a warning only. | Silent | R2 | node/src/web/http.rs::health_names_the_reason_it_is_not_ready |
| **F-U30-02** | LATE | **`finalityStalled` is a run of validated-block observations, so a fully stopped node never reaches it and restart clears the current episode.** | `record_finality_stall` runs only while validating a block; the flag needs consecutive refusals; no incoming block means no observation; boot seeds counters but not the current episode. | A node frozen with no ingress can read `finalityStalled=false` with a stale gate; later the age grows. | Historic | R2 | casper/src/interpreter_util.rs::a_fresh_cell_has_no_progress_age_and_only_an_advance_stamps_finality |
| **F-U30-03** | AS WELL AS | **The expected #793 resting tail and a real work-bearing stall project the same health reading.** | `AlreadyPublished` correctly avoids a false stall, but the distinguishing work predicate (`nothing_to_finalize`/`AwaitingFinality`) is proposer-owned and never reaches health; health exposes only lag and the stall boolean. | Operator must know undocumented context to separate an idle tail from unfinalised work. | Drift | R2 | node/src/web/http.rs::health_publishes_the_finalized_fence_and_its_lag |
| **F-U30-04** | REVERSE | **Fringe-merge refusal has no durable inverse: restart clears the process-local reason while nothing changed.** | `fringe_proposal_refusal` is one in-memory cell in `ShardHealth`; no store/seed or episode age; restart loses it. | Ready becomes false while set; after restart ready returns true before any recovery; no durable episode. | Persistent | R2 | node/src/web/http.rs::health_reports_fringe_refusal_without_changing_pool_capacity |
| **F-U30-05** | EARLY | **Readiness is restored when the local broadcast send returns, before confirmation that a peer accepted the block.** | The clear wraps `propose_effect`; the effect is a fire-and-forget hash send; no receipt or finality confirmation is consulted. | `primaryFringeMergeRefused` and ready recover after a local send that may reach no peer. | Drift | R2 | casper/src/blocks/proposer/proposer.rs::fringe_refusal_clears_only_after_publication_returns |
| **F-U30-06** | PART OF | **Proposal isolation and its reason are two process-global cells, not one per-shard state.** | `PROPOSAL_ISOLATED` and `PROPOSAL_ISOLATION_REASON` are separate statics; any shard latches them; health reads the bool and reason separately. | One shard's height gap halts every shard; a reader can pair `proposalHalted=true` with a null/stale reason; reason is free text. | Split | R2 | node/src/diagnostics/health_contract.rs::ready_reasons_is_a_closed_vocabulary |
| **F-U30-07** | LESS | **`/metrics` shows fewer states than `/health`: gauges are push-only and pushed only under `conf.autopropose`.** | `MetricsRegistry` emits only prior `set_gauge` writes; health push functions run only inside the autopropose tap/timer under `if conf.autopropose`. | With `--no-autopropose`, attest-on-new-blocks or manual propose can halt/stall while gauges stay zero/stale. | Silent | R2 | node/src/runtime/node_runtime.rs::a_halted_timer_suppresses_the_tap_and_counts_what_it_refused |
| **F-U30-08** | AS WELL AS | **The public peer-liveness episode count is published without its durability qualifier.** | `finalityStallEpisodes` is public; `finalityCountersDurable` is operator-only; `/health` emits the count alone. | A peer cannot tell shard history from a process total; a store failure or restart can understate it while reading as durable. | Historic | R2 | node/src/web/http.rs::health_publishes_the_peer_liveness_projection |
| **F-U30-09** | OTHER THAN | **A blocked phase maps to the generic `shard_not_running` ready reason rather than naming its blocked cause.** | `ready_reasons` maps every not-running shard to one code; `NodePhase::Blocked` carries a typed reason whose code is not carried into `readyReasons`. | A blocked own-record/merge phase is visible as `ready=false` and a phase label, but the reason remains in logs/detail rather than the closed readiness vocabulary. | Drift | R2 | casper/src/engine/node_launch.rs::a_persistent_own_record_retirement_failure_blocks_loudly |

### U31 — Sync, finality observation and ingress boundary

**Design intent.** A restarting or rejoining validator retries transient acquisition within a named
bound, observes finality stalls even when blocks stop arriving, and preserves progress-guard
observations as neutral rather than mistaking them for a recovery.

**Guide words.** row: NO, OTHER THAN, LATE · folded: EARLY -> NO (a single-shot acquisition loss is the same as no retry), BEFORE -> NO, AFTER -> LATE, REVERSE -> NO (the missing action is retry, not an inverse), PART OF -> NO · vacuous: LESS (no quantity is compared), MORE (no enlargement), AS WELL AS (no independent concurrent cause survives)

**Table A — deviations**

| ID | Guide word | Deviation | RCA -> causal chain | Current behaviour | Class | Disposition | Falsifier |
|---|---|---|---|---|---|---|---|
| **F-U31-01** | NO | **A transient checkpoint-source failure during boot is terminal after one short fetch.** | `acquire_boot_certificate_with` calls each source once; the HTTP source tries seeds once under `ATTESTATION_TIMEOUT = 2 s`; a transient 503/timeout becomes a refused boot. | Loud refusal with no attempt bound or retry window; operator restart required. | Terminal | R2 | casper/src/engine/node_launch.rs::a_fetched_certificate_is_recorded_and_adopted |
| **F-U31-02** | OTHER THAN | **`AlreadyPublished` deterministically cleared the sustained-stall flag and reset the refusal run even though finality did not advance.** | `verdict_partition` returns none for `AlreadyPublished`; the old neutral arm reset `consecutive_refusals`/`sustained`; only `last_advance_at` was spared. | The reflection guard is now neutral: it preserves the run and episode and leaves `lastFinalityAgeMs` untouched; only a real `None` advance clears the stall. | Drift | R1 | casper/src/interpreter_util.rs::already_published_does_not_clear_or_split_a_sustained_stall |
| **F-U31-03** | LATE | **Finality-stall visibility freezes when block validation stops: no validation means no finality observation.** | `record_finality_stall` is called only from the validation path; no timer or ingress-loss observation updates the state; a transport stop silences every writer. | `finalityStalled`/`finalityGate` retain the last value; only `lastFinalityAgeMs` grows; a merge error before `observe_fringe_floor_result` skips the update too. | Drift | R2 | casper/src/interpreter_util.rs::a_stall_is_a_run_of_refusals_and_the_run_scales_with_the_partition |

**Recurrence root-cause matrix.** The rows above do not replace U1–U27; this matrix maps the
recurring episodes to the cause-of-the-cause categories in [stall-coverage.md](stall-coverage.md):
#70/#105/#315/#522 are historical/self-referential projections; #223/#280/#405/#789 are
loss-blind or terminal refusals; #564/#788 are bounded-retry/recovery gaps and durable-ordering;
#157/#793/#789 add the observability projection gap; #785 is a drill/evidence predicate rather
than a node defect. The new **silent-halt detection** class is not a new taxonomy: it is the
projection half of `Historic`/`Drift` (Laws 51, 54, 132c).

**CoC/type-system hardening opportunities.**

| ID | Opportunity | Findings closed | Rust/Lean/Kani artifact | Admissibility / boundary |
|---|---|---|---|---|
| **T-01** | Make every production phase transition appear in the Lean model/corpus and emit the rows 1:1 into the Rust consumer. | F-U28-01, F-U30-09, model gap | `spec/Rchain/Typed/Node.lean`, `Consensus.lean`, `Corpus.lean`; `shared/src/typed/node.rs`; `node/tests/lean_typed_corpus.rs` | Pareto slice; still a sampled corpus tie, **not** a refinement proof; negative `i64` sentinel and `WrongPhase` refusals remain Rust-side |
| **T-02** | Make the own-record store monotone and compare-and-clear by construction; give reconciliation a typed disposition. | F-U28-04, F-U28-09 | `casper/src/dag.rs::write_own_latest`, `shared/src/typed/proposal.rs` (proposed), `casper/src/engine/node_launch.rs` | Monotone write implemented; compare-and-clear remains a proposal |
| **T-03** | One owned health/halt state per shard; derive `/health`, operator status and metrics from one snapshot, never sibling flags. | F-U29-03, F-U30-01/04/06/08 | `casper/src/api/block_api.rs`, `casper/src/interpreter_util.rs`, `casper/src/blocks/proposer/proposer.rs`, `node/src/web/http.rs` | Needs a new state slice/decision; current tests pin the existing surfaces |
| **T-04** | Give `MergeScope::merge` a typed non-empty refusal (`Unfunded`, `Terminal`) and a `ClosureVerdict` (`Drop`/`Mandatory`), with `CostAccounting` in the rejection ledger. | F-U29-01/02/05/06/09 | `casper/src/merging.rs`, `spec/Rchain/Casper/MergeRepair.lean` | Decision-sized; no consensus acceptance rule change without a decision record |
| **T-05** | Make `BugError`/merge refusals a typed `ProposeStatus` arm with named reason and scheduled retry/halt policy; count them in the failure budget. | F-U29-04/06, F-U28-02 | `casper/src/blocks/proposer/propose_result.rs`, `node/src/instances/proposer_instance.rs` | Pareto slice; wire/API representation can stay derived |
| **T-06** | Replace unconditional `commit`/retirement APIs with a staged `PendingOwnRecord` -> `CommittedOwnRecord` typestate and a one-shot retirement token. | F-U28-04, F-U28-06 | `casper/src/blocks/proposer/block_creator.rs`, `casper/src/dag.rs`, `casper/src/engine/node_launch.rs` | Needs crash-injection tests before claiming durability |
| **T-07** | Make `AlreadyPublished` a neutral progress-guard transition and expose the resting-tail/work predicate separately from a stall. | F-U30-03, F-U31-02 | `casper/src/interpreter_util.rs`; existing `NoAdvance` and health tests | Implemented for the neutral transition; work predicate remains a proposal |
| **T-08** | Give boot acquisition a bounded retry/terminal outcome and treat checkpoint verification as an opaque admission witness. | F-U31-01 | `casper/src/engine/node_launch.rs`, `node/src/runtime/checkpoint_collector.rs` | Proposal; no live host change |
| **T-09** | Extend the typed-state gate beyond private fields: reject `pub(crate)` fields, public constructors and mutable setters, and add negative fixtures. | F-U28, F-U29, F-U30 | `tools/audit-typed-state.sh`, `tools/typed-state-scope.tsv` | Pareto slice; compiler/compile-fail checks remain the stronger half |
| **T-10** | Add Kani harnesses over every listed state constructor and all BlockReason variants; assert equality of projections, not merely non-emptiness. | F-U30, Law 132a/c | `shared/src/typed/node_kani_tests.rs`, `shared/src/typed/node.rs`, `tools/check-rust-proofs.sh` | Kani strengthened for symbolic transitions and terminal health; the unit test checks every reason constructor; string-formatting symbolic values remains outside CBMC |

**What this pass corrected in the record.** The earlier decision-record-131 attribution that #789
was a fringe refusal whose process-local flag cleared on restart is corrected: the observed Testnet
diagnostic was a vault cost-accounting refusal, and the #792 fix changed spender-chain rejection;
the Testnet archived-block replay remains an explicit gap. #788's write-ordering window is recorded
as a structurally possible orphan-record path, not as a proven cause of the observed CI failure.
The `AlreadyPublished` finality-stall transition is recorded as deterministic clearing in the old
code and as neutral after this pass. No live testnet or deployment was changed.
