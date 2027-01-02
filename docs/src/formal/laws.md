# The laws — what they guarantee

rholo's behaviour is pinned by **<!-- counts:laws -->137 laws<!-- counts:end -->** — one invariant per layer of
the system. A law says what must be true of the node (or of the model it is proved over), why it matters,
and what would falsify it. This page is the **reading**: one line per law, grouped by layer. The checked
register is the authority for status, declarations and falsifiers; where this page and the register
disagree, the register is right.

> **How to read a law number**
>
> - **`Law N`** — a stable number, 1–<!-- counts:law-max -->137<!-- counts:end -->. Numbers are never reused; a new law takes the next one.
> - **`Law Nx`** — a *clause* of a law whose parts have different proofs or statuses (`16a`, `16b`, …).
>   <!-- counts:clause-laws -->38<!-- counts:end --> laws carry clauses; the register has one **entry** per clause.
> - **Entry** — one row of the register. **<!-- counts:laws -->137 laws<!-- counts:end --> = <!-- counts:entries -->207 entries<!-- counts:end -->**, and the
>   status counts are per entry. Laws 14, 16, 51, 86 and 88 have clauses on both sides of
>   `proved-tied`/`proved-model`, which is why the number of *laws* proved is smaller than the sum of
>   the two status columns.
> - **`C###`** — an audit finding (`spec/audit/passes.md`), never a law. HAZOP rows are `F-U…`/`H-U…`,
>   wargame rows `W-N…`, and an audit pass is `§N`. They are different namespaces.
> - **`formal` / `mutant` / `falsifier`** — where a row has been retrofitted, `formal` names the law's
>   proposition as a Lean `Prop`, `mutant` the rule being weakened, and `falsifier` the theorem that
>   breaks the mutant. The register is the authority; <!-- counts:formal-missing -->139<!-- counts:end -->
>   proved rows are still prose-only, while the remaining rows name their proposition (and, where
>   applicable, the mutant and falsifier) — for example 104, 72b, 63b, 74b, 113 and 130a–b.
>
> The machine-readable register is [`spec/laws.tsv`](../../../spec/laws.tsv); the rendered tables, with every
> law's status and falsifier, are [`spec/LAWS.md`](../../../spec/LAWS.md). Both are emitted from
> [`spec/Rchain/Laws.lean`](../../../spec/Rchain/Laws.lean) and refused stale by the gate.

## The set at a glance

| Laws | Layer | What it covers |
|---|---|---|
| 1–6 | **Rholang** | the calculus: canonicalization, α-equivalence, substitution, reduction, matching, closedness |
| 7–11 | **RSpace** | the tuple space: joins, the comm event, merge, the Merkle trie, replay |
| 12–13 | **Rosette** | the actor VM — orphaned, out of scope for this port |
| 14–19 | **Casper, storage, crypto** | finality and the fringe, the DAG, block validity, merge determinism, the height map, the primitives |
| 20–25 | **Scheduler** | effect scheduling: the claim queue, the DFS gate, on-chain validated speculation |
| 26–29 | **Cross-shard** | two-phase commit: scope and validated shard ids (26a–b; 26c retired), atomicity, idempotency, the durable decision |
| 30–43 | **The surface** | what a client writes and a matcher reads: grammar, lexing, normalization, matching, replies, JSON |
| 44–47 | **Proof of Stake** | the epoch gate, the reward split, its dust, staged withdrawal |
| 48–49 | **Charging** | 48 is retired (a denied deploy's effects are excluded by construction and its fee consequence is a design question shared with Scala); 49 charges storage up front and refunds consumed storage before event and COMM costs |
| 50 | **Depth guards** | the AST and value depth budgets |
| 51–54 | **Progress** | the shapes and causes of non-progress, the finality gate's two answers, terminal refusal, which view a rule reads |
| 55–56 | **Bounds and names** | bounded work per step; a rooted namespace |
| 57–58 | **Delegation and participation** | a delegator's stake; the gate publishes on a fully-participating set |
| 59–65 | **Wire and sessions** | the CapTP bridge, install totality, the session loop, dial policy, attribution, interop, literal printing |
| 66–71 | **Distributed state and sync** | the record key (66), the retired record join (67), versioned reads, the page walk, import, the catch-up window |
| 72–77 | **Durability** | the reset bracket, its request, checkpoints, dependent actions, the stop, the reset's projection |
| 78–79 | **Genesis** | the developer allocation and its vesting schedule |
| 80–85 | **The join and the chain's identity** | root publication, the verified-answer join, the validator lifecycle, the content-transfer trust model (its finality residual is closed on the checkpoint path by 105/108), the genesis anchor, the fringe state |
| 86 | **Admission and the pool** | the pool is the throttle: a bounded queue, no silent loss, independent work in parallel, one permit progresses, pending work relays |
| 87 | **Decimal — retired** | the exact value algebra was **removed before mainnet** (issue #527); the clause rows are `retired` in the register and the record is [the decimal type, withdrawn](decimal-removed.md) |
| 88–90 | **Disposition, liveness, hostlist** | a stored body is accounted for and the proposal gate is total in its anchor (88); jail before any vote reaches a bond (89); the published hostlist is earned, bounded and fresh (90) |
| 91 | **The cost model** | a canonicalisation and a union charge their elements, `censure` its cubic fold, a tally its option lists; the register and the census that keep the shapes honest are [here](cost-model.md) |
| 92–97 | **Replay evidence and split accounting** | a cost verdict is not a state verdict (93) and a replay failure's cause is provenance-dependent (92); a local fault has a bounded exit (94); the replay record is the play's order (95); a split execution does not change the accounting (96); a merge's accounting is total and single-counted (97) |
| 98–100 | **Cross-shard acceptance** | the escrow moves exactly and conserves value (98); the decision is durable before its effects and recovery closes (99); every phase is a shard-local deploy and the DAG is single-shard (100) |
| 101–112 | **Certified sync, history and its service** | peer-independent verified answers (101); replay's chain and its one external state (102); bounded concurrent serving (103); an attributable checkpoint certificate (104); sync separated from verification (105); audit equivalence (106); history as a checked service (107); a running node is anchored (108); a post-anchor block reads only certified roots (109); a served range is accounted before it leaves (110); settlement follows the possession challenge (111); an accepted audit claim is one this node reproduced (112) |
| 113 | **Merge and finality** | a merge above a finalised base preserves a tuple-space datum unless a kept chain consumes it; the native absolute-write half is refuted and its guard named (§170) |
| 114–128 | **Join, recovery and the checked release path** | complete join inputs (114); a deterministic, dependency-closed fork rule (115); an honest pre-replay gate (116) and checkpoint statement (117); store-format admission (118); loss accounting (119); joining-validator exclusion (120); catch-up, signing and announcement continuity (121–124); node-local finality and total settlement reads (125–126); recomputed fringe metadata (127); recovery that preserves accepted work (128) |
| 129 | **ERTP amounts and lifecycle** | the amount algebra is an ordered commutative monoid per brand, with the empty amount as minimum, subtraction as the order's partial inverse, set addition a disjoint union (an overlap refused), copy-bag addition adding multiplicities and satisfying `(x + y) - y = x`, and a foreign brand refused; the issuer, purse, payment and REV lifecycle conserves supply, consumes payments once and authenticates pure-Rholang capability proofs |
| 130 | **Reverse join index and peek service** | a reverse join is dropped only when the last ordinary waiter leaves, leaving persistent and peek waiters indexed (130a); every matching peek is served once and the datum survives, with play and replay sharing the cleanup rule, production using it from genesis (130b) |
| 131 | **No silent stoppage; safe fallback and reset** | no reachable state with admitted work is silent and a bounded refusal has an enabled fallback step (131a); the fallback resets to the last finalized anchor preserving accepted work, never re-signs at or below the own record, takes one automatic reset per episode, then halts loudly (131b) |
| 132 | **Typed protocol state** | a phase-indexed state family has only declared transitions and every non-advancing outcome names a reason (132a); raw wire values cross a validated boundary and only a complete stream has a result (132b); health is a projection of the one owned state, never a side flag (132c) |
| 133 | **Merge progress and local-only failure** | a finalising merge resolves conflict in the layer it finalises and records every rejected deploy with a reason (133a); every valid stored view has an enabled next block and merge failures are local faults only (133b) |
| 134–136 | **The state-sync boundary** | a byte-bounded export page is lossless and validates with its own node count (134a–134b); an over-budget value is deferred as validated parts and imported only when whole (135a–135b); a cold leaf absent from the store is a named read error, never an empty channel (136) |
| 137 | **Weak references — the WeakMap** | a weak-map entry is kept while its key is held, by the ephemeron closure over the committed state; the sweep is deterministic and idempotent and leaves the strong state and reachability unchanged (137a–137b); after a sweep no stored term names an unheld key (137c) |

## Rholang — the language (Laws 1–6)

| Law | What it guarantees |
|---|---|
| 1 | `Par`/`ESet`/`EMap` are commutative; canonical sorting is idempotent and commutes with composition. |
| 2 | α/name equivalence: par order, `\| Nil`, top-level arithmetic, α, and quote/eval. |
| 3 | Capture-avoiding substitution; sorting commutes with it, and closed terms stay closed. |
| 4 | COMM: a send and a matching receive reduce to the receive's body; `new` is fresh; the first match wins. |
| 5 | Spatial matching; a free variable is bound at most once (linearity, enforced before and at the matcher). |
| 6 | A program has no globally free variables. |

## RSpace — the tuple space (Laws 7–11)

| Law | What it guarantees |
|---|---|
| 7 | A join key hashes its channels in sorted order, so it is invariant under permutation. |
| 8 | COMM is deterministic: candidates and produce refs are sorted by content hash, so the trace is content-addressed. |
| 9 | Merge is a monoid, and non-conflicting logs commute — disjoint **closure** is enough. |
| 10 | The Merkle trie is content-addressed and collision-free on well-formed nodes, with one empty root. |
| 11 | The replay check holds exactly when recomputed and recorded COMMs agree on occurrences. |

## Rosette (Laws 12–13)

The actor VM is **orphaned** — `rosette`/`roscala` is out of scope for this port. The rows are kept so the
catalog does not silently shrink; they state the two properties the port did not carry:

| Law | What it guarantees |
|---|---|
| 12 | Actor atomicity: a `mbox.nextMsg` turn runs single-threaded (orphaned). |
| 13 | Reflection: everything is an `Ob`, with a meta/parent chain and a fork-join barrier (orphaned). |

## Casper, storage, crypto (Laws 14–19)

| Law | What it guarantees |
|---|---|
| 14 | The fringe advances iff its supporting stake is a strict supermajority (`3·s > 2·t`) of the **whole bonded** stake. |
| 15 | The fringe is monotone by height and the seen set never regresses (under the ingress rules the row names). |
| 16 | Block number = max(parent)+1, seqNum strictly +1, content addressing, and the bonds cache is the PoS state. |
| 17 | Merge is deterministic: the rejection is the unique minimum of `(cost, size, set)`, over checked arithmetic; a native write that leaves a slot unchanged is not a write (17e), and ordered event-log interference is a dependency, not a conflict (17f). |
| 18 | The height map has no holes; fringe identity is order-independent. |
| 19 | Blake2b256 is canonical; the RNG merge is n-ary and order-sensitive; signatures verify and Curve25519 round-trips. |

## The scheduler (Laws 20–25)

| Law | What it guarantees |
|---|---|
| 20 | Same-channel operations commit in DFS path order through a per-channel claim queue; the head is path-smallest. |
| 21 | The DFS gate refines sequential effect application; one-hop next-step pruning is unsound. |
| 22 | The next-step closure is computable at dispatch — but that does not make cross-channel pruning sound. |
| 23 | An effect's candidate, outcome and trace are a deterministic function of the state it reads. |
| 24 | A concurrent execution is sound iff every commit read the state the DFS-earlier effects produced. |
| 25 | Effects may reorder only if each commit validates Law 24; otherwise the run falls back to the gate. |

## Cross-shard (Laws 26–29)

| Law | What it guarantees |
|---|---|
| 26a | A deploy/block's effects bind to exactly one shard, and the leg a gateway admits carries a validated shard id. |
| 26b | The shard id is a validated, ordered value; naming a child under a valid shard yields a valid id whose path extends its parent's. |
| 26c | (retired) RNG seed and unforgeable names were not shard-scoped in the port; recorded as a design claim rather than a gap. |
| 27 | Two-phase commit: every leg that prepared reaches the coordinator's single decision. |
| 28 | The leg verbs are idempotent under the transaction id; terminal verbs refuse a reversal. |
| 29 | The decision is a function of the votes and a durable record a prepared participant can recover. |

The acceptance language these four rows leave open — that the escrow moves exactly once and conserves
value, that the decision is durable before its effects and recovery closes, and that every phase is a
shard-local deploy — is Laws 98–100 ([below](#cross-shard-acceptance-laws-98100)).

## The surface a client writes and a matcher reads (Laws 30–43)

| Law | What it guarantees |
|---|---|
| 30 | Every accepted term is in the grammar, modulo Law 31's documented deviations. |
| 31 | Every grammar production is accepted, modulo that data list. |
| 32 | Each lexical construct (comments, `_`, `bundle0`, numbers, operators) lexes one way. |
| 33 | Printing then parsing returns the same `Par` (`parse (print p) ≡ p`). |
| 34 | A value position normalizes against an empty par; only a statement continuation inherits what precedes it. |
| 35 | `connective_used` is sound: connective, free variable, wildcard or remainder, per collection form. |
| 36 | The normalizer's output is well-scoped and closed. |
| 37 | Matching is sound and complete over the shapes the clauses cover. |
| 38 | Silence is specified: an unmatched receive or `match` is no step and no error. |
| 39 | Every `rho:*` urn's reply arity and shape equals its `spec/API-SCHEMA.md` row. |
| 40 | Every call in the protocol catalog has an accepting receive at the target's arity. |
| 41 | A replicable reader restores what it consumes (channel balance). |
| 42 | The JSON round trip, including the `0 → absent`, `1 → unwrapped`, `n → ExprPar` envelope rule. |
| 43 | Each endpoint's serialized shape equals the schema's: camelCase keys, `[]` semantics, error precedence. |

## The validator lifecycle — the Proof-of-Stake epoch (Laws 44–47)

| Law | What it guarantees |
|---|---|
| 44 | Membership moves only at an epoch boundary; off one, a bond is pooled but not activated and a withdrawal is staged but not moved. |
| 45 | The epoch split: `pot · (bondᵢ / minBond) / (activeBonds / minBond)` per active validator. |
| 46 | The split does **not** conserve: `Σ rewards ≤ pot`, and the dust stays in the pot for the next epoch. |
| 47 | A withdrawal stages a deadline, is escrowed out of the pool at the next boundary, and is paid `bond + committed` after quarantine. |

## Charging (Law 49; Law 48 retired)

| Law | What it guarantees |
|---|---|
| 48 | (retired) A denied deploy's effects are excluded from the merged state by construction and its cost still counts in the merge objective; the RCHIP-02 fee consequence is a design question shared with Scala, not a proof gap. |
| 49 | For a matched deploy, storage is charged up front and the consumed storage is refunded before the event and COMM costs. |

## Depth guards (Laws 50a–50b)

| Law | What it guarantees |
|---|---|
| 50a | A term's AST depth is bounded: `parDepth ≤ maxAstDepth` (768), and the parser refuses a deeper source before any consumer recurses over it. |
| 50b | A runtime-built value is depth-bounded on the produce path: `Par`-nesting is bounded by `maxValueDepth` (256), so a folding contract cannot reach a consumer with more than 256 `Par` levels. |

## Progress — the shapes of non-progress (Laws 51–54)

| Law | What it guarantees |
|---|---|
| 51 | Non-progress has three shapes (void requirement, terminal refusal, drift) and two causes (a historic predicate, two split readers). A time-gated action (51d) consumes its permit: a banked permit fires on every tick rather than pacing. |
| 52 | Finality's denominator is the whole bonded stake; only the partition may shrink — two disjoint groups cannot both be a strict supermajority. |
| 53 | An attribution is terminal: the refusal persists and the rule refuses the validator's children, until a restoring rule or a rewind removes the state. |
| 54 | A liveness predicate reads the current view, not a history; and two views of one set written in separate steps can split their readers. |

## Bounds, names, delegation, participation (Laws 55–58)

| Law | What it guarantees |
|---|---|
| 55 | The guard is before the work: a step's cost is bounded by a quantity the protocol bounds, and a spent budget carries no partial answer. |
| 56a | A name is rooted in the caller's derived identity; versions append; `seal` closes a path. |
| 57 | A delegator's stake is attributed to the operator's key; rewards split pro-rata; a slash reaches it; unbonding is staged. |
| 58 | A fully-participating view is the whole bonded set, so the finality gate publishes (the forward dual of Law 52). |

## The wire and the session (Laws 59–65)

| Law | What it guarantees |
|---|---|
| 59 | The CapTP value bridge round-trips its domain, is injective, and never emits a lossy shape (the tuple is tagged). |
| 60 | An install is total on a channel: replacing a different continuation is refused; an identical re-install is a no-op. |
| 61 | A delivery in flight does not stall the session loop, and a deferred answer is still written. |
| 62 | A peer cannot extend this node's reach: the dial policy judges the peer's origin, not only the target. |
| 63 | A bridged delivery's consensus footprint is attributable to a payer. **Open** — the close is a cross-implementation relay. |
| 64 | Where references disagree, the port speaks the implementations' reading and accepts every reading they produce. |
| 65 | The printer refuses a value it cannot write as a faithful literal. |

## Distributed state and sync (Laws 66–71)

| Law | What it guarantees |
|---|---|
| 66 | The value stored at a fringe key is not determined by that key: the merge's base is part of the claim. |
| 67 | (retired) The record join was a commutative idempotent semigroup at one key — not a monoid; retired with the map it described, as per-block claims now union. |
| 68 | A read is a function of the version it names; that needs an append-only store (or content addressing). |
| 69 | A state-page walk need not terminate as written; a give-up rule makes it paced and bounded. |
| 70 | Importing the walk of a root yields exactly the trie rooted there; the page checks are sound. |
| 71 | A catch-up window bounds what a joiner holds, so progress does not depend on the peer standing still. |

## Durability (Laws 72–77)

| Law | What it guarantees |
|---|---|
| 72 | A completion record brackets every durable reset effect: rewind, body purge, runtime root and derived indexes. |
| 72b | A completion record is released only from the completed phase, so cleanup cannot hide a partial reset. |
| 73 | A reset request is not spent until the act commits. |
| 74 | A checkpoint folds an overlay before it drains it. |
| 74b | A soft checkpoint reverts only over the base it was taken over; a moved base is refused rather than applied over new state. |
| 75 | A dependent action is taken only on a committed record. |
| 76 | A concluded stop stops: the report and the stop are one step, and it is the last. |
| 77 | A reset is a projection onto its root: an install before it is unobservable after it. |

## Genesis (Laws 78–79)

| Law | What it guarantees |
|---|---|
| 78 | The genesis credits one developer allocation derived from the wallets file's total: `max(20 000 000 REV, 2% of it)`. |
| 79 | The allocation vests linearly, never ahead of schedule; `0` means no schedule. |

## The join and the chain's identity (Laws 80–85)

| Law | What it guarantees |
|---|---|
| 80 | `CURRENT_ROOT` names only an accepted block: a candidate post-state is a *known* root until its block is accepted. |
| 81 | A join walk accepts a verified answer for any **known** key and re-asks every outstanding key — a refused body cannot strand one. |
| 82 | The validator lifecycle has six transitions; trust is admission, not membership; revocation does not confiscate. |
| 83 | The join is **content-trustless, not finality-trustless**: every byte is checked against a hash, and the assumed inputs are enumerated. |
| 84 | The genesis anchor is a function of the genesis inputs: the first bond signs and is the sender, and any other key refuses to create a genesis. |
| 84a | A deploy signature is bound to the shard's genesis identity: the chain domain is part of the signed statement, so a signature for one network does not verify on another. |
| 85 | The finalized fringe's root is a **claim about a fringe** (the one a member finalises), not a field of the named block — so it cannot be pinned to that block's pre/post-state. |

## Admission and the pool (Law 86)

| Law | What it guarantees |
|---|---|
| 86a | Admission is a bounded queue: a free slot admits, a full pool refuses with a reason; the memory word is not an input to the decision. |
| 86b | No admitted work is silently lost: a step advances a status and never removes the row; a refusal changes nothing. |
| 86c | Independent work commutes and may run concurrently (disjoint **closures**, not footprints); conflicting work serialises. |
| 86d | One permit progresses; the permit budget bounds the batch, never the admission answer. |
| 86e | Pending work is relocatable: a relay copies to a peer and leaves the sender's row intact. |

## Decimal (Law 87) — retired

**Rholang has no decimal value type.** The exact fixed-point decimal added on 2026-10-19 was removed
before mainnet on 2026-10-31 (issue #527, option R): it was isomorphic to a scale-38 integer, it could
not carry a ratio (`1d / 3d` was an error), no contract in the tree used it, and its wire tag and sort
rank were irreversible commitments. The five clauses are `retired` in the register — kept, not
deleted, so the decision travels with the number — and the archived algebra is
`spec/Rchain/Decimal.lean`. What was built, why it went, and what a future attempt must do differently:
[the decimal type, withdrawn](decimal-removed.md).

## Disposition and PoS liveness (Laws 88–89)

| Law | What it guarantees |
|---|---|
| 88a | A stored body is accounted for or visible: it is either a DAG block or carries an unsettled `Pending`/`Faulted` row, and the startup audit adopts every unaccounted body before `Running`; an outstanding pipeline fault fails closed to `Blocked` and gates deploy admission and proposal. |
| 88b | A proposal is admitted only in `Running` and within the finality lag bound; the gate is total in the anchor (no anchor measures from genesis), the phase is per shard, and `Starting` is a bounded wait rather than an immediate refusal. |
| 88c | An overflow refusal is a deferral, not an orphan: the body and its `Pending` row are written before capacity can refuse; a runtime sweep re-offers an aged `Stored` row once its justifications are in the DAG, never re-dispatches an in-flight row, takes the claim once, and moves a re-offer to `Retry`. |
| 88d | An unresolvable justification is named, not silently folded into an unclassified fault: a missing justification passes the regression check by the recorded rule, `Unresolved` is distinct from `Pass` and `NoOwnJustification`, and a later height/sequence failure is recorded under `missing justification`. |
| 89 | Liveness enforcement is jail first; only a stake-weighted vote reaches the bond: absence across `J` boundaries removes a validator from the active set and pays nothing while leaving its bond and delegators' principal intact; a vote of strictly more than two thirds of active stake, opened only against an already-jailed validator, can slash and permanently eject it; presence is derived from an authored finalised-fringe block or a signed included deploy, and a stalled or off-boundary view changes nothing. A validator that speaks without covering the finality partition is reached instead by the inactivity leak: after `J` consecutive boundaries it is retired from the pool and active snapshot and its bond is forfeited to the Coop vault. |

## The node hostlist (Law 90)

| Law | What it guarantees |
|---|---|
| 90a | A served entry is earned: the peer answered a probe of its derived client endpoint, named itself, matched this network and a member shard, and reported `proposer: true`. An observer, a silent peer or another chain's node is never served. |
| 90b | The list is bounded, deduplicated and ordered: at most `maxEntries`, one entry per node id, self first when it can propose, the rest ascending by node id. |
| 90c | The list is fresh: it is derived only from the current probe cycle, so a peer that stopped answering disappears on the next cycle. |

## The cost model (Law 91)

| Law | What it guarantees |
|---|---|
| 91a | A canonicalisation charges the elements it canonicalises — three phlo per element of the output it is about to build, computed from the operand before the work — and a union charges **both** operands, so the charge does not depend on which operand is which. |
| 91b | `rho:gov:censure` charges `(U+1)³` for a member universe of `U`: a charge that covers every member and grows with the universe, bounding the fold's `U+1`-round fixed point. |
| 91c | A tally charges the option lists it scans: a ranked tally the worst case of one scan per entry per round, an approval tally every approved entry. The member maps keep the universe bound; the lists are priced, not refused. |

## Replay evidence and its two verdicts (Laws 92–94)

Replay produces two independent pieces of evidence: whether the declared post-state matched, and
whether the recorded cost matched. These rows fix what a failure of either means for provenance and
for the node's next move; the enforcing path's `ReplayCostMismatch` is an accounting verdict, not an
assertion that the state failed.

| Law | What it guarantees |
|---|---|
| 92 | A replay failure's cause depends on the block's provenance: an inbound block's replay disagreement may be a view difference (`Divergence`), while a block this node built has no peer view and the same failure is a local fault (`SelfReplayFailed`), never `Divergence`. |
| 93 | A cost verdict is not a state verdict: a replay's state evidence (`matched`, `mismatched`, `notComputed`) and its cost verdict are independent; a cost-only refusal read before the checkpoint does not show that the state failed, so the shadow replay computes both. |
| 94 | A local fault has a bounded exit: the refused state has no transition back to itself — the next step changes the proposal input (attest-only or hold the refused set out), resets a finalized anchor, or halts — and the reset resumes after catch-up; every durable write precedes its observable transition. |

## Split execution and its accounting (Laws 95–97)

| Law | What it guarantees |
|---|---|
| 95a | The replay record is built in the play's execution order: RSpace's newest-first log is walked in reverse, so a consume's candidate list is the play's own sequence. |
| 95b | The inverted build changes the binding and the cost: the later request's COMM is offered first, the earlier request is suppressed, and the replayed cost differs (the 5576/5302 class). |
| 96a | Verification is not optional: no effective batch policy has an enabled batch with verification off. |
| 96b | A certified split equals the sequential fold on per-deploy cost, COMM log, failure flag and post-state; an unverified split can change all four (C360). |
| 96c | Concurrent validation of a dependency-free block batch agrees with serial validation, because each block replays on its own fork at its committed pre-state; a shared runtime would not. |
| 96d | A cross-node verdict disagreement is not published: only agreement is reconciled; a difference is attributed and bounded, never silently published. |
| 97a | Every conflict-scope chain is classified (kept, rejected with a reason, or final-scope rejected); every rejection carries a non-zero reason. |
| 97b | No kept effect is silently lost: the coverage check is multiset-sensitive, so a duplicate occurrence cannot pass as a set. |
| 97c | A cost move is applied at most once, and only when the winning native write does not already contain it: in one block a write at a later deploy ordinal contains it, and a deploy's own body write contains its charge but not its refund (C417); a move a block that saw the host already contains is skipped; an overdraft is refused, not invented. |
| 97d | Independent chains commute (Law 86c's state half) and their charges add (the cost half). |

## Cross-shard acceptance (Laws 98–100)

The cross-shard protocol's shape is Laws 26–29. These rows carry the **acceptance language** that
shape leaves open: what the escrow verbs do to balances, the ordering between a decision and its
effects, and the shard-local scope that makes the rest safe. There is no M1–M6 gate for cross-shard
transactions; acceptance is the register plus issue #33's resolution (closed 2026-09-13 by
caller-signed remote deploys).

| Law | What it guarantees |
|---|---|
| 98a | A prepare debits the payer by exactly the amount, leaves the payee untouched and records the escrow; the payer + payee + escrow total is unchanged. |
| 98b | A commit credits the payee exactly the escrow; an abort refunds the payer exactly it; each releases the escrow, so the total is unchanged. Commit is not a mint and abort is not a second payment. |
| 98c | A multi-shard instance applies one decision to every leg and its totals are the legs': committed credits sum, aborted refunds sum, and a mixed decision is the failure shape. |
| 99a | No phase-two effect without a terminal decision: an undecided record applies nothing; a decided one applies the one verb to the legs that voted ready. |
| 99b | Every drive reaches a terminal state, including the no-legs abort; a record cannot be left in flight by a failure to decide. |
| 99c | A terminal record is returned untouched and contacts nobody, so a retry or restart cannot move funds again. |
| 99d | A resume never re-prepares a leg that already voted; votes are monotone, so a crash mid-phase-one cannot escrow twice. |
| 100a | Membership is admitted before a record opens: an empty or foreign leg list opens no record and submits no deploy, and every opened record names only members. |
| 100b | A phase is anchored at the target shard's head; an unreadable head refuses the phase (it cannot vote ready), and a genesis anchor is born expired once `head ≥ lifespan` (C166/C64). |
| 100c | Block and deploy ingress is shard-local, so every accepted block and every merge input is one shard — the reason the shard-blind DAG and Law 97's accounting are safe per shard. |
| 100d | A deploy is dispatched to its named member or refused with the membership, never relayed; a keyed lookup probes the primary first. |

## Certified sync, history and its service (Laws 101–112)

The sync/verification split. These laws replace the replay-based join as the *acceptance* path:
replay remains, as the audit's counterweight. The design and its safe fallbacks are stated in
[Sync, checkpoints and history](../node/sync-and-history.md); the machine forms are in
`spec/Rchain/Sync/`.

| Law | What it guarantees |
|---|---|
| 101 | A verified sync answer is peer-independent: a body is accepted only when it hashes to the key it was requested under, a hedge completes no key of its own, and the per-key fan-out is bounded. |
| 102 | Replay reconstructs the chain's states, and the genesis post-state is the only external one: a block whose pre-state is not the previous post-state is refused, not filled from a downloaded state. |
| 103 | Concurrent serving preserves answer identity and bounds the pool: the answer is a read of immutable state, another request does not change it, and the in-flight set is bounded. |
| 104 | A checkpoint certificate is attributable: strict `3s > 2t`, so two quorate certificates for one parent share a signer; the digest binds the anchor, post-state, fringe, shard, parent and metadata commitment. |
| 105 | Sync and verification are separate: acceptance is a function of the certificate, the metadata walk and the checkpoint state; a failed audit is an alarm on an accepted state, never a rewind. |
| 106 | Audit equivalence: agreement implies the replay derived the claimed root and the commitments matched the bodies; a covered difference is a disagreement; missing history is **not** agreement. |
| 107 | History availability is a service with a check: a challenge proves possession at challenge time, a sample detects a gap, and a nonzero floor is reported `unavailable`, never `available`. |
| 108 | A running node is anchored: the genesis pin or a verified quorum checkpoint; the current root is the anchor's root; a failed sync is not running; a genesis anchor names the pinned genesis. |
| 109 | A post-anchor block validates only against certified roots: the statement commits the validation window, the joiner hydrates exactly it, and an uncertified root is refused, never guessed. |
| 110 | A served history range is accounted before it leaves: the durable credit pays for its bytes, the debit is exact, an account short of the range is refused without a partial debit, and invoices and nonces are single-use. Bodies are metered; headers and checkpoint metadata are not, so joins stay cheap. |
| 111 | Settlement is determined by the possession-challenge outcome: a pass carries the unused fee, a failure forfeits the period and marks the peer, and neither is a consensus event. |
| 112 | An accepted audit claim is one this node reproduced: the claim names the checkpoint, the derived root, the replay head and a nonce; a node stores it only when its own replay agrees and the claim extends its signer's chain, so a mismatched or unchained claim is refused. |

## Merge and finality (Law 113)

| Law | What it guarantees |
|---|---|
| 113 | A merge above a finalised base preserves a tuple-space datum unless a kept chain consumes it; the rejected half is never applied. The native absolute-write half is refuted and bounded by the guarded final-scope rule (a non-descendant conflict block is a fork); the base must agree across finalisers. |

## Join, recovery and the checked release path (Laws 114–128)

These laws make a joiner's inputs and verdicts deterministic and bounded: what a certificate obliges
it to hold (114), which forks it rejects (115), which blocks it admits to replay (116) and what a
signed statement says (117), how it opens a store (118), accounts for merge loss (119), excludes a
joining validator (120), keeps catch-up, signing and announcement continuous (121–124), reads
finality and settlement without overclaiming (125–126), recomputes a block's fringe claim (127), and
preserves accepted work across recovery (128).

| Law | What it guarantees |
|---|---|
| 114 | The certificate statement fixes the join input set: the expanded replay layer's bodies and roots, plus the deploy-window headers above the anchor floor; an incomplete joiner is not representable, and a certificate pinned before broadcast targets only its anchor. |
| 115 | A conflict-scope block that has not seen the whole final fringe is a fork; the rule rejects it and every dependent chain by a deterministic least-closure computation, independent of hydration or arrival order. |
| 116 | The pre-replay gate admits exactly two arms — the anchor or a derived root, or nonempty justifications that are all the anchor or validated blocks; it never faults when a validation window is installed, defers a block whose inputs are unavailable instead of condemning it, and refuses only an empty-justification block. |
| 117 | A signed checkpoint statement is honest about every field the joiner verifies — shard, anchor, height, post-state, fringe, metadata root, validation-window root and fringe-headers root; each is re-derived and a differing field is refused (an absent fringe-headers root is the legitimate v2 statement). |
| 118 | A build opens only a store format it can read: the data-directory marker is stamped, accepted, advanced from an older version, or refused as newer or unreadable before any store is opened. |
| 119 | A duplicate or effect-free rejection is not a lost deploy: a rejected id that is also in a kept chain, or whose chain has no state effect, is excluded from the lossy rejection ledger. |
| 120 | At an armed epoch boundary a joining validator absent from the participation map is excluded from the active draw and therefore from the finality denominator until it participates; an unarmed network excludes nobody. |
| 121 | A joined node is never `running` while its own validated tip is behind an observed peer tip beyond the catch-up window; the quorum-supported height is diagnostic, not the test, and the watchdog fails closed to `blocked`. |
| 122 | A validator never re-signs a sequence: the proposer derives its next sequence from a durable record of the highest sequence it has signed and waits while the round snapshot is behind that record. |
| 123 | Catch-up is continuous: a `running` phase whose view leaves the window re-enters `catchingUp` after bounded hysteresis, a current view restores it, `blocked` is terminal, and only a `running` shard proposes. |
| 124 | Between signature and announcement the broadcast decision re-reads the observed claims and refuses when a different hash owns that sequence; same-hash claims do not block, and claims come only from signature-checked blocks. |
| 125 | `is_finalized(h)` is node-local membership in the latest fringe's seen closure, not a quorum verdict; a later fringe member having seen `h` is what makes it finalized. While one validator has been the whole active set since genesis, its newest block counts as a member, from that validator's third block on (`Rchain.FinalityRead.sole_validator`). |
| 126 | Settlement is finalized kept inclusion and successful execution: `ProcessedWithSuccess` is execution only; `includedUnfinalized` and `finalityUnknown` do not confirm settlement; `finalizedError` is terminal execution failure; a finalized rejection record yields `finalizedRejected` and never confirms (#803). |
| 127 | A block's declared fringe is a claim: the node recomputes it from the justifications and stores that in validated metadata, and finality reads the recomputed metadata rather than the wire field. |
| 128 | Recovery preserves accepted work: a restart re-reads the persisted pool, and a reset to a finalized anchor returns accepted deploys above the anchor to the pool (or leaves them finalized below it) rather than dropping them. |

## ERTP — the amount algebra (Law 129)

`Rchain/Amount.lean` models a brand, its asset kind (`nat`, `set` or `copyBag`), and a
`(brand, value)` amount. It proves the properties Agoric's `amountProperties.test.js` states:
`isEqual` is an equivalence; `isGTE` is a partial order with the empty amount as minimum; `add` is
commutative and associative, has `empty` as identity, is monotone, and is partial where a kind's
values cannot be combined; `subtract` is defined exactly when the subtrahend is at most the minuend
and inverts `add`; a set's addition is a **disjoint union** — `add x y = x ∪ y` exactly when the
sets are disjoint (`set_add_eq_some_union_iff_disjoint`), an overlap is refused
(`set_add_overlap_refused`), and on that domain `(x + y) - y = x`
(`set_subtract_add_of_disjoint`); a copy-bag's addition adds multiplicities and satisfies the same
identity (`copyBag_subtract_add`), with `copyBag_add_not_idempotent` as the witness that a bag counts
what a set refuses; `min`/`max` agree with the order and refuse two incomparable amounts; and a
foreign brand is refused. The Agoric test's arbitrary is a `copyBag`; the set identity on the plain
union is the weaker `(x ∪ y) \ y = x \ y` (`set_subtract_add`), and the nat identity is
`(x + y) - y = x`.

`Rchain/Amount.lean` also states the total cancellative, conical commutative monoid class
(`AmountAlgebra`) with Nat and finitely supported multiplicity instances and the fixed-brand fibre;
set is the counts-at-most-one predicate over multiplicity and copyBag is the bounded-count predicate.
The checked interface (`checkedValueAdd`/`checkedAmountAdd`) is tied to the total algebra: its Nat
arm agrees with `Value.add` on representable inputs and refuses sums above `i64::MAX`; the corpus
runs both outcomes through production `amountMath.add`. `Rchain/ERTP.lean` supplies the complete issuer and
lifecycle model: one holding cell with payment and purse facets, an issuer capacity cell, one
authoritative record whose quoted payment value is never read, guard-keyed proof and responder
identity checks (keyless and relayed proofs refused), refusals that leave every record
unchanged in the model, a spent amount query that refuses rather than returning zero, staged
children that are not counted, versioned branch footprints with independent cell-pair merges that
commute and preserve supply, rejection of a branch that reads a tuple-space datum the merge base has already changed, and REV reserve backing. Each asset kind owns a checked algebra and `makeEmpty`; authoritative amount replies are branded for all kinds. A shared mutable issuer index is proved to lose independence, so record lookup is carried by the payment capability. The model's refusal result is definitional (the
`observedState` helper returns the pre-state on an error), not a proof of production rollback; the
contract rollback and combined purse/payment/capacity transition are exercised on the production
and Docker paths. The register's falsifiers name distinct mutants: wrong-purse credit
(`law129_wrong_purse_falsifier`), credit without consumption (`law129_falsifier`), crediting a
payment's quoted value instead of its authoritative record (`record_quote_falsifier`), accepting a
relayed proof (`record_relay_falsifier`) and consuming a purse like a payment
(`holding_facet_falsifier`). The aggregate nat mint cap, unique set elements with the aggregate 256-element
cardinality bound, and bounded copyBag counts with the aggregate 256-label cardinality bound are
modelled as capacity transitions; the production canonicaliser's additional 16 KiB encoded-byte
bound is production-only and has a contract boundary test pinning a 16,384-byte amount acceptance,
a 16,385-byte amount refusal before payment construction, and exact 16,385-byte combined-aggregate
refusal for both Set and CopyBag after a disjoint part below the bound is accepted. The accepted
payment burns back to its exact original contents; for Set the post-burn re-mint shows the refused
element was not recorded, while CopyBag counts are additive and no residual-count claim is made.
Authentication is pure-Rholang rights amplification: the kit's private unforgeable guard keys a
compound channel `(guard, nonce)` on which a payment answers with its own identity; there is no
native authenticity registry or retained per-payment leaf. The model does not mechanize Namespace
Logic, SLMC, a full pi-calculus firewall, or Rholang's name-freshness/compound-channel equality
laws; the production ERTP and compound-channel regression tests pin that boundary.

The model does not cover the canonical `ParSet`/`ParMap` wire encoding, the copy-bag label domain's
size/depth bounds, gas, `copySet`, `displayInfo`, the 32-byte brand identity, or durable
cross-block operation receipts. The tie is the `rustWitness` map and the emitted `ertp` corpus:
the nat/set/copyBag algebra, the lifecycle and capacity rows (with the kind and brand columns
checked by the consumers), a REV bearer split row, deposit/withdraw/burn/split, the
independent-deposit merge reading actual merged balances and liveness, and the public REV bearer
path in `casper/tests/ertp.rs`, plus the real-validator deploy in `node/tests/ertp_node.rs`.

## The reverse join index and peek service (Laws 130a–130b)

`Rchain/RSpace/JoinCleanup.lean` models the RSpace waiting table: ordinary waiter rows keyed by
the channel set, the installed continuation row, the ordinary reverse join index, and the
separate installed join index.

- **130a — reverse join cleanup.** The ordinary index names a waiter group on every channel of that
  group exactly while the ordinary row is non-empty (`join_removed_iff_row_empty`). `PreserveWaiting`
  removes one waiter and removes the group's join from all its channels iff the ordinary row becomes
  empty; `Legacy` always removes the join and strands a remaining waiter, while never removing it
  leaks a stale join. An installed continuation's join is never touched by an ordinary match
  (`match_leaves_installed_untouched`).

- **130b — peek service and replay agreement.** For any finite number of peeks on a channel and one
  produced datum, the `PreserveWaiting` produce/re-produce run serves each peek exactly once and
  ends with the datum stored, the ordinary row and its reverse join empty; the selection order does
  not change that. Under `Legacy` the two-peek witness serves only the first and strands the rest
  (`peeks_all_served_once_and_datum_survives`, `legacy_two_peeks_cannot_serve_both`). Play and replay
  use the same cleanup rule (`replay_mirrors_play_cleanup`); production uses `PreserveWaiting`
  from genesis, and `Legacy` is only the formal/test counterexample falsifier.

The strengthened finite model also proves that a selected match leaves other joins and rows
untouched, preserves data and installed joins, and serves a stable enabled peek under an explicitly
stated conditional fairness assumption (`law130b_multi_channel`, `conditional_peek_service_fairness`).
The executable counterpart is `spec/conformance/join_cleanup.jsonl`, emitted by the Rust adapter and
checked against the Lean finite model by `Rchain.JoinCleanupCheck`; the kernel theorems and the
executable trace check are deliberately reported separately. The Rust tie is the block-path and
RSpace tests (`ordinary_waiters_keep_the_shared_join_until_the_last_match`,
`installed_and_ordinary_waiters_keep_separate_join_indexes`,
`two_waiting_peeks_keep_one_published_datum_in_play_and_replay`,
`block_path_serves_both_peeks_under_preserve_waiting`). The law does not repair waiters already
stranded in pre-reset historical state; production uses `PreserveWaiting` from genesis and the
pre-mainnet network is reset.

## No silent stoppage; safe fallback and reset (Law 131)

`Rchain/Supervisor.lean` models a validator supervisor whose non-progress phases carry a named
`Stall` (a reason and a fallback). A refusal is never "refused and idle": the phase type has no such
constructor, and a reachable state with admitted work always either produces a block or names its
reason in `health` (`no_silent_stoppage`). A bounded wait ticks only below its fallback bound; at the
bound a fallback step is enabled (`fallback_at_bound_enabled`) and no tick can keep the stall past
it (`no_tick_at_bound`).

The fallback is safe: it resets local unfinalized state to the last finalized anchor and returns
accepted unfinalized deploys to the pool, preserving accepted work (`reset_preserves_accepted_work`,
composing Law 128), and it never re-signs at or below the own record
(`fallback_never_re_signs`, composing Law 122). One automatic reset is taken per episode
(`reset_used_stays_until_progress`); a second refusal escalates to a halt that names its reason and
has no automatic exit (`halted_named_and_final`). The three pre-fix shapes are the mutants:
`MutantStep.ownRecordRetiredNoWake` (#788), `refusedNoRecovery`, and `silentMergeRefusal` (#789).
As in Law 51, the transition relation fixes no schedule: the law states a fallback step is enabled
and no silent state is reachable, not that a fair scheduler takes it.

## Typed protocol state (Law 132)

`Rchain/Typed/State.lean` places the three slice models on one kernel: a phase type, a family of
state types indexed by that phase, phase-indexed events, and a total reducer whose `Outcome` either
advances or carries a non-empty `Reason`. An observation that changes nothing is an `Observed`
outcome with a reason, not a silent no-op (`Outcome.advances_or_names_a_reason`); an advancing step
preserves the invariant (`Machine.advance_preserves_invariant`). The kernel does not restate the
progress vocabulary of Law 51 or the fallback policy of Law 131.

The node slice (`Rchain/Typed/Node.lean`) makes the catch-up state carry its out-of-window witness
(`Node.within_window_cannot_be_catching_up`): a `CatchingUp` value with a known peer tip inside the
window is not constructible, and the unknown-probe sentinel is the one legal in-window coordinate.
The blocked state carries a non-empty reason, and health is read from the phase state rather than a
side flag (`Node.blocked_health_names_its_reason`), which is Law 132c and the `Split` shape of
Law 51.

The messaging slice (`Rchain/Typed/Messaging.lean`) splits the raw wire shape from an admitted
envelope: a missing or empty header/payload is a named rejection
(`Messaging.a_rejected_envelope_names_its_reason`), an uncompressed receiving stream cannot hold
more bytes than its declared length (`Messaging.bytes_beyond_the_length_cannot_be_receiving`; a
compressed stream is bounded at restore), and only the complete phase has a result
(`Messaging.only_a_complete_stream_has_a_result`). The consensus slice
(`Rchain/Typed/Consensus.lean`) replaces three correlated maps with one phase-indexed block entry;
a waiting state exists only with a non-empty missing-parent set
(`Consensus.an_empty_missing_set_is_not_waiting`). The mutants are the unchecked phase setter, the
parallel-map disagreement, the headerless wire, and the side flag that can disagree with its state.

The Rust tie is the `typed` conformance corpus (`spec/conformance/typed.tsv`) consumed by
`node/tests/lean_typed_corpus.rs` plus direct proofs of the production Rust reducers. The node phase
cell, admitted envelope and stream state, and block receiver one-hot entries run the same cases, and
the `rustProof` Kani harnesses in `shared/src/typed/node.rs` and `shared/src/typed/stream.rs` prove
the transition invariants, catch-up window, bounded arithmetic, health projection and receiving
length on the code the node runs. Invalid shapes are kept private and compile-fail doctests pin the
constructors.

## Merge progress and local-only failure (Law 133)

Issue #803 showed a class rather than one bug: two concurrent deploys consuming the same linear datum
could be finalised together, and `finalised_floor` then refused the only merge that could drop one of
them, so every validator refused every later proposal over the same stored blocks. The decision
(`docs/src/contributor/decision-record-803.md`) is that a finalising merge keeps the deterministic
winner and records the loser in the rejection ledger; a deploy is final only when the finalising
merge keeps it.

`Rchain/Casper/MergeProgress.lean` models a finite finalising layer, a deterministic winner order,
and a total `resolve` returning kept chains plus a reason-carrying rejection ledger
(`kept_or_rejected`, `kept_rejected_disjoint`, `no_silent_drop`). The issue's two-chain race resolves
to one winner and one recorded loser (`a_conflicting_pair_in_the_finalising_layer_resolves`), while
the old same-layer floor (`oldFloorMerge`) is the stuck mutant (`old_floor_merge_is_stuck_on_the_race`).
Over a `Rchain.Progress.System` of valid views, `next_block_exists` and
`a_valid_view_is_not_stuck` state that every valid stored view has an enabled next block; a merge
result has no consensus-refusal constructor and `only_local_faults_fail` makes every failure a named
machine-local fault. This is local enabledness and totality, not a fairness claim: delivery and
scheduling remain hypotheses in the Law 51 vocabulary.

`Rchain/Typed/Merge.lean` gives the decision the phase-indexed shape: `open → resolved → published`,
with only a named `localFault` event able to halt and no consensus-refusal phase; the rejected loser
lives in the resolved state's ledger, and `publish` exists only at `resolved`. The emitted `typed`
corpus and the shared Rust kernel (`shared/src/typed/merge.rs`) tie this to the production path, and
`casper/tests/merge_progress_property.rs` generates random layers and histories requiring a next
decision on every one. The Rust consensus change is the protected-scope floor
(`AlreadyFinalHosts` from `MergeScope::already_final_hosts`) and the protected-scope trace predicate;
the settlement half is amended Law 126.

## The state-sync boundary — pages, deferred values, strict reads (Laws 134–136)

**Law 134 — a byte-bounded state-export page is lossless and the walk makes progress.** A page cut
by a byte budget is the longest prefix of the walk within the budget, always including the first
node: page ++ remainder is the whole listing, a multi-node page is within budget, every node is
emitted exactly once across pages, and the walk terminates in at most one page per node. The mutant
is the Rust `traverse_history` post-processing as written (pop the last entry, re-add a history
node only when there is one), which loses the last leaf of a leaf-only page (f1r3node #1335). A
cut page validates as a prefix with its own node count (`page_take`; 0 = the request's take) — the
mutant validates with the request take and rejects every cut page. Model:
`Rchain/Sync/PageExport.lean`; Rust: `rspace/src/state/mod.rs`, `rspace/src/state/exporters.rs`.

**Law 135 — an oversized state value is deferred as validated parts and imported only when
whole.** Deferral removes over-budget data items and records their keys — a partition, never a
silent drop; history items are never deferred. A part is accepted only at the buffered offset with
a consistent, positive size inside the claimed value; a gap, stale or over-reaching part is
ignored; a value is imported only when the buffer reaches the claimed size and hashes to its leaf
key; splitting a value into consecutive parts and feeding them completes with exactly that value.
Model: `Rchain/Sync/Deferred.lean`; Rust: `rspace/src/state/exporters.rs`,
`casper/src/engine/deferred_values.rs`, `casper/src/engine/lfs_tuple_space_requester.rs`.

**Law 136 — a cold leaf absent from the store is a named read error, never an empty channel.**
Under strict reads, a trie pointer to a leaf the cold store lacks is a `MissingLeaf` error; an
empty read happens exactly when the trie has no pointer for the key; a wrong-kind leaf is refused
by name. The permissive rule (the old shape) reads the miss as empty — the mutant witness. Model:
`Rchain/Sync/LeafRead.lean`; Rust: `rspace/src/history/instances/rspace_history_reader_impl.rs`,
`rspace/src/history/history_repository.rs`.

## Weak references — the WeakMap and its deterministic sweep (Law 137)

**Law 137 — a weak-map entry is kept while its key is held, and the sweep is a function of the
committed state.** Issue #812 asks for weak references for compilers of dynamic languages (js2rho
compiles JavaScript, Smalltalk and Newspeak to Rholang); the slice is a WeakMap on the fixed
`rho:weak` channel with keyed `set`/`get`/`has`/`delete` and a gas-paid `collect`. A key is held
when it occurs in a stored term of the strong state or in the value of an entry whose key is
already held — the ephemeron closure; a sweep keeps exactly the held entries (137a). The sweep
never changes reachability or the strong state, is idempotent, and a held key reads the same value
after it (137b). After a sweep no stored term names an unheld key, so no state-resident program
can pass it to a keyed read, and the interface has no listing (137c); an off-chain holder of the
key bytes is the named residual observer. Model: `Rchain/Weak.lean`; Rust:
`rholang/src/weak_map.rs`, `rholang/src/weak_sweep.rs`, `rholang/src/runtime.rs`,
`rholang/src/system_processes.rs`.

## Proved, assumed, and open

The register classifies every entry; the words mean different things:

- **proved-tied** — proved, *and* tied to the node by a conformance corpus the Rust consumer runs;
  a row may also carry direct Kani proof harnesses in `rustProof`, run by
  `tools/check-rust-proofs.sh` against the production Rust state machine.
  <!-- counts:proved-tied-entries -->38<!-- counts:end --> entries.
- **proved-model** — proved about a model that a person keeps in sync with the Rust.
  <!-- counts:proved-model-entries -->155<!-- counts:end --> entries.
- **axiom-by-design** — a primitive assumed rather than proved (cryptography): <!-- counts:axioms -->10 axioms<!-- counts:end --> across the tree.
- **owed / deferred** — stated, with the proof or the decision outstanding; **open** — a recorded design
  question, not a proof gap; **vacuous** — proved but restating its own definition (kept visible, never
  counted as coverage); **orphaned** — out of scope (the Rosette rows); **retired** — the port has no
  rule of that shape, evidenced by naming the code that was read.

The count arithmetic, in one sentence: **<!-- counts:laws -->137 laws<!-- counts:end -->, <!-- counts:entries -->207 entries<!-- counts:end -->**, because <!-- counts:clause-laws -->38<!-- counts:end --> laws
carry clauses; **<!-- counts:proved-laws -->130<!-- counts:end --> laws are proved in at least one clause**, split over entries as
<!-- counts:proved-tied-entries -->38<!-- counts:end --> tied and <!-- counts:proved-model-entries -->155<!-- counts:end --> over the model. The two status columns overlap on
laws 14, 16, 51, 86 and 88, which is why they do not add up to the law-level union. No total on this page is
hand-written: the spans are emitted from the register.

## Where the detail lives

- [`spec/LAWS.md`](../../../spec/LAWS.md) — the generated tables: every entry's status, declarations,
  axioms, witnesses and falsifier. **The authority.**
- [`spec/INVENTORY.md`](../../../spec/INVENTORY.md) — the long-form catalogue with the Rust realization per
  law. Its long-form table ends at **Law 77** and its backfill index covers 78–<!-- counts:law-max -->137<!-- counts:end -->;
  the register covers 1–<!-- counts:law-max -->137<!-- counts:end -->, and where the two disagree the register is right.
- [The laws → Rust code](../contributor/laws-to-rust.md) — per-law Lean/Rust anchors and tests, scoped to
  Laws 1–29 by design.
- [Laws reference for AI agents](../ai/laws-reference.md) — the register's columns, status vocabulary,
  commands and the Lean-first protocol.

The proof scripts are in [`spec/Rchain/`](../../../spec/Rchain/) (Lean) and [`spec/coq/`](../../../spec/coq/)
(Coq). The gate that keeps this page honest — every marker, every corpus, every witness — is
`tools/check-lean-conformance.sh`.
