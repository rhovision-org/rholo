# Paper D — The Rho Calculus Machine: a reflective calculus, with an application to the Rholo node

> **A synthesis, not a new result.** This paper sets the reflective higher-order ρ-calculus, the Rholo
> node that executes it, and the release gates above it in Turing's numbered-definition form. It reports
> no new Lean declaration, no new measurement and no arm's current reading. The authority is the law
> register ([`spec/LAWS.md`](../../../spec/LAWS.md)) and the release-claim register
> ([`spec/audit/release-claims.json`](../../../spec/audit/release-claims.json)); where this paper and a
> register disagree, the register is right. Every unproved premise is named as a hypothesis, and §10
> states what is proved, what is measured, and what is missing.

## Abstract

Turing's 1936 paper answered "what is a computable number?" by defining a machine, proving that the
machine's reach is the reach of effective calculation, and then applying the result to a decision
problem. This paper does the same for a different question: what is a **concurrent, reflective
computation**, and when is an implementation of one proven? The machine is the reflective higher-order
ρ-calculus of Meredith and Radestock (2005), whose defining move is that a name is a quoted process. We
define its configurations, its sorts and its step relation from the tree's own Lean definitions; we
show how one reducer handles quoted processes; we lift the machine to a network of nodes, where
finality is a strict supermajority of bonded stake and agreement safety is an arithmetic theorem; we
separate the rooted namespace from shard identity and shard-local ingress; we specify cross-shard
two-phase commit and its blocking caveat; and we state the durability and recovery laws. The proof
half is a register of <!-- counts:laws -->137 laws<!-- counts:end --> across <!-- counts:entries -->207 entries<!-- counts:end -->,
machine-checked in Lean 4 and Coq: <!-- counts:proved-tied-entries -->38<!-- counts:end --> entries are
proved and tied to the Rust node by an emitted conformance corpus, the rest are proved over the model,
and the register names the witnesses and states which rows are still prose-only. The application is the release gate: seven claims, each carried by named
laws and closed by a committed record in its declared environment. We conclude with the precise sense in
which the Rholo node is a proven implementation — proved over the model, with named-case corpus and
witness ties to the binary, and with liveness and release closure conditional on hypotheses the tree
names and measures.

## 1. Introduction

Turing began with a question about numbers and answered it with a machine. The form matters as much as
the answer: definitions first, a transition table, a universal machine, a diagonal argument, and only
then an application. The form is what makes the claim checkable by a reader who does not trust the
author.

This paper takes the last row of the comparison in [Models of computation](../rholang/models-of-computation.md)
and gives it that form. The table scores six models on six capabilities and concludes

> **ρ = π + reflection.**

Five of the six capabilities are inherited from the π-calculus. The sixth, reflection, is the one a
blockchain language needs and the one only ρ has natively: a name is a quoted process, so a running
system can be told about a new contract, protocol or rule without a serialization boundary in the way.
The cost is that comparing two names is comparing two processes, so α-equivalence and canonicalization
become load-bearing; and the type discipline has to say what a quoted process *is*. Those costs are
where the proofs live.

The subject is the **Rholo node**, the Rust implementation in this repository. The claim is narrow and
deliberate:

> The Rholo node is the implementation the register proves about on named cases: its calculus laws are
> machine-checked, its consensus **safety** is exact arithmetic proved over the model, its cross-shard
> atomicity and conservation are proved over the model, and its release claims are closed by committed
> records in declared environments — conditional on the hypotheses the tree names.

The claim is **not** that every Rust path has been refined from Lean, that liveness is unconditional, or
that the implementation is free of trusted components. Those limits are stated where they arise and
collected in §10.

The contributions are six. First, a machine definition that starts from the calculus and makes the step
relation explicit (§2). Second, the universal reducer and the port's chosen linearization (§3). Third,
the network of machines: the tuple space, the fringe, the finality gate, agreement safety and
conditional liveness (§4). Fourth, the distinction between the rooted namespace and shard identity, and
the shard-local ingress that makes the DAG safe per shard (§5). Fifth, cross-shard two-phase commit, its
safety, its blocking caveat, and the refutations that corrected its first statements (§6). Sixth, the
resilience and recovery laws, and the map from the proof register to the seven release claims (§7–§9).

The paper reports no new reading. The registers are the authority; the paper is the argument for why
the registers are shaped the way they are.

## 2. The machine

### 2.1 Configurations, sorts and the canonical form

**Definition 1 (Term).** A term is a `Par`, the flat record of eight repeated fields: `sends`,
`receives`, `news`, `exprs`, `matches`, `unforgeables`, `bundles` and `connectives`. The grammar is
sorted:

```
Name  ::=  @Proc | Nil | Ground | Expr | Bundle | Unforgeable | Connective
Proc  ::=  *Name | Name!(Name, …) | for( Name ← Name, … ){ Proc }
        |  new … in Proc | match Name { Name ⇒ Proc, … }
        |  Proc | Proc | !Proc
```

The reflective `@` and `*` make the two sorts mutually recursive but not identical. `@` injects a
process into name position; `*` evaluates a name back into a process. This is the whole of reflection.
[`spec/RHO-CALCULUS.md`](../../../spec/RHO-CALCULUS.md) §1 is the authoritative grammar.

**Definition 2 (Sort judgment).** `PSort := proc | name`. A term has a sort by structural
classification:

```
HasSort t s  :=  classify t = s
```

A `Par` with empty `sends`/`receives`/`news`/`matches` classifies as a `name`; otherwise it is a
`proc`. The variable half is `HasVarSort Γ v s`, where `Γ` is a list of sorts and a de Bruijn level is
classified by `Γ.get?`. Both halves are total and decidable. The Lean statements are
`Rchain.HasSort_functional`, `Rchain.HasSort_decidable`, `Rchain.hasVarSort_functional` and
`Rchain.hasVarSort_decidable` ([`spec/TYPE-SYSTEM.md`](../../../spec/TYPE-SYSTEM.md) F1).

**Definition 3 (Canonical form).** Let `sortPar : Par → Par` be the sorter, and let
`Canonical p := sortPar p = p`. The flat representation is canonical when its fields are sorted by the
comparator order. The machine's configurations are canonical `Par`s; canonicalization is how the
machine forgets the order in which a parallel composition was written.

**Theorem 1 (Law 1a, proved over the model).** Canonicalization is idempotent and commutes with
parallel composition:

```
sortPar (sortPar p) = sortPar p
sortPar (parMerge p q) = sortPar (parMerge q p)
```

The Lean declarations are `Rchain.sortPar_idempotent` and `Rchain.sortPar_comm`. Law 1b is the
companion statement that each element comparator (`cmpPar`, `cmpSend`, …, `cmpConnective`) is a lawful
total order — `eq_iff`, `swap`, `lt_trans` — so the sorter is well defined on every canonical shape it
can build. The register's row is [`Law 1`](../../../spec/LAWS.md).

### 2.2 Structural congruence and substitution

**Definition 4 (Structural congruence).** `≡` is the least congruence containing parallel
commutativity, `p | Nil ≡ p`, associativity, and congruence under every constructor. It is Law 2.
Its Lean form is `Rchain.StrCong`, and F2 records the theorem that it is an equivalence and a
congruence: `Rchain.strCong_equivalence`, with `strCong_comm`, `strCong_assoc`, `strCong_ident` and
`strCong_nil_left`.

Because de Bruijn levels make α-equivalence equality, the remaining content of `≡` is the sorted
parallel structure. That is the first place reflection costs something: if names are quoted processes,
then name equality is process equality up to `≡`, and the machine cannot treat canonicalization as a
convenience. It is part of the semantics.

**Definition 5 (Substitution).** `subst σ p` is minimal simultaneous capture-avoiding substitution over
de Bruijn levels. It is Law 3, and its type-side statement is F3:

```
classify (subst σ p) = classify p
HasSort t s → HasSort (subst σ t) s
```

The Lean declarations are `Rchain.subst_classify` and `Rchain.subst_preserves_sort`.

### 2.3 Reduction: the machine table

**Definition 6 (Reduction).** `Reduce : Par → Par → Prop` is generated by three rules:

| Rule | Premise | Step |
|---|---|---|
| `comm` | a send and a matching receive on one channel | `Name!(x) ∣ for(Name ← …){P} ⟶ P[σ]` |
| `parLeft` | `p ⟶ p'` | `p ∣ q ⟶ p' ∣ q` |
| `parRight` | `q ⟶ q'` | `p ∣ q ⟶ p ∣ q'` |

This is Law 4. The full law also carries replication (`!P ⟶ P ∣ !P`), persistent sends (`!!`), and the
freshness of `new`. The Lean inductive is `Rchain.Reduce`; the reader-facing account is
[Concurrency: the model, the calculus, and the soundness theorems](../formal/concurrency.md) §"Reduction".

**Definition 7 (Closedness and spatial matching).** `Closed p` means that `p` has no free de Bruijn
level (Law 6). `spatialMatches t p := spatialMatch t p = true` means that the pattern `t` matches the
process `p`; a pattern binds each free variable at most once (Law 5). The Lean statement
`Rchain.spatialMatch_implies_linear` ties matching to the linearity refinement, and the matcher's
partiality is excluded before it runs by the normalizer.

**Theorem 2 (The type discipline is preserved; F3–F5, proved).**

```
Reduce p p' → Closed p → Closed p'
StrCong p q → Closed p → Closed q
Closed (parMerge p q) ↔ Closed p ∧ Closed q
(∀ x ∈ l, P x) → (∀ x ∈ sortList C l, P x)
```

The declarations are `Rchain.reduce_closed`, `Rchain.strCong_closed`,
`Rchain.Closed_parMerge_iff` and `Rchain.sortList_mem_pred`. Together they say that reduction never
introduces a free variable, that congruence preserves closedness, and that canonicalization commutes
with the type layer. That is what makes a canonical `Par` a safe configuration.

### 2.4 The machine is a relation, not a function

A run is a finite sequence of `Reduce` steps. The calculus does not choose which redex to take, and
this is a theorem, not an implementation accident:

**Theorem 3 (No canonical schedule; proved).**

```
∃ p q r, Reduce p q ∧ Reduce p r ∧ ¬ StrCong q r
```

`Rchain.reduce_not_deterministic`. An isolated redex, by contrast, is deterministic:

**Lemma 1 (RedeX uniqueness; proved).**

```
Reduce (parMerge (sendPar c [d]) (receivePar c body)) q' → StrCong q' body
```

`Rchain.reduce_redex_unique`.

The distinction is the one Turing's machine table makes explicit: a machine has a next step because
its control is part of the machine. The ρ-calculus has a next *relation*; a scheduler is a separate
object that chooses within it. The flat calculus is therefore not confluent, and this paper does not
claim that it is. That absence is the reason the port's scheduler is itself specified (§3.3) rather
than assumed.

## 3. The universal reducer

### 3.1 Reflection is the encoding

**Definition 8 (Quote and evaluate).** `@P` is the name that quotes the process `P`; `*N` is the
process that evaluates the name `N`. In the flat representation the `@`/`*` distinction is erased: a
`Par` in name position *is* a name. The distinction is recovered in the type layer by `classify`, and in
the Rust realization by the phantom sorts `Par<NameSort>` and `Par<ProcSort>` with
`quote : Par<ProcSort> → Par<NameSort>` and `eval : Par<NameSort> → Par<ProcSort>`
([`spec/RHO-CALCULUS.md`](../../../spec/RHO-CALCULUS.md) §3, §6; [Names are quoted processes](../rholang/names-are-processes.md)).

This is the difference from the π-calculus, and it is a difference in what the machine can be told.
A π-process can send a channel; an ρ-process can send a *process*, quoted as a name, and the receiver
can run it. There is no separate object language and no serialization boundary between code and data.

### 3.2 What "universal" means here

**Definition 9 (Reflective universal reducer).** The machine has one term language `Par` and one step
relation `Reduce`. A run is a sequence of `Reduce` steps. The reducer is universal in the **reflective**
sense: it consumes any `Par`, including quoted processes, and evaluates `*N` by the same `Reduce`
relation that evaluates any other process.

It is important to say what this does **not** claim. The tree has no Gödel encoding, no arithmetization
of the machine, and no theorem that one reducer simulates every other machine. "Universal" here is a
statement about the calculus's own term language, not a recursion-theoretic universality result. The
distinction is the same one Turing drew between a machine and the universal machine; this paper claims
only the former's reflective analogue.

### 3.3 The port's linearization

A relation does not say when a step is taken. The port therefore chooses a linearization, and the
choice is specified in Lean rather than left to the scheduler's code:

**Theorem 4 (Scheduler linearization; Laws 20–21, proved over the model).**

```
ReflTransGen QueueStep q0 q → ∀ ch, ∃ pre, q0 ch = pre ++ q ch
TransGen (GateAwaits n) j i → j < i
```

The declarations are `Rchain.queue_commit_path_ordered` and `Rchain.gate_await_closure_orders`.
`Rchain.one_hop_depth2_diverges` is the counterexample to one-hop pruning: the gate must await the
transitive closure of the dependency path, not just its immediate successors.

This is the port's linearization, not a claim that all linearizations agree. The theorem says that a
run of the queue commits in depth-first path order; it does not say that a different scheduler would
produce the same canonical state. That stronger claim is false, by Theorem 3.

### 3.4 The typed realization

The Rust realization makes the calculus's sorts into types. `Par<S>` is parameterized by
`S ∈ {NameSort, ProcSort}`; `quote` and `eval` move between them; `Closed(Par)` is a refinement
newtype whose construction is validated and whose discharge is an explicit boundary. The refinements
are sigma types `{ t : T | P t }`: construct by `TryFrom` or by a total `new`, discharge only by
`From<R> for T` at a declared boundary, and neither implement `Deref` nor expose a public `.get()`.
The rules are in [`spec/TYPE-SYSTEM.md`](../../../spec/TYPE-SYSTEM.md) §1.7.

The six fundamentals are the machine's type-theoretic spine:

| Fundamental | Statement | Lean name |
|---|---|---|
| F1 | sort classification is functional and decidable | `HasSort_functional`, `HasSort_decidable` |
| F2 | `≡` is an equivalence and a congruence | `strCong_equivalence` |
| F3 | substitution preserves sort | `subst_preserves_sort` |
| F4 | reduction preserves sort and closedness | `reduce_closed` |
| F5 | canonicalization commutes with typing | `sortList_mem_pred`, `Closed_parMerge_iff` |
| F6 | total operations compose | `TotalOn_comp` |

F6 is the formal half of "no silent partiality": `TotalOn f := ∀ p, Closed p → Closed (f p)`, and
`TotalOn f → TotalOn g → TotalOn (g ∘ f)`. It is a property of the modelled operations, not of every
line of Rust; the static gate that refuses `unwrap`/`expect`/`panic!` in production paths is a review
discipline, not a theorem.

### 3.5 The boundary of the claim

The tree proves that the model's operations preserve the model's invariants. It does not prove that
every Rust path is the image of a Lean step. The connection is the corpus and the witness: a
conformance corpus is emitted from the Lean definition, a Rust consumer runs it 1:1, and a named test
witnesses the law (`§8.4`). That is a tie on named cases, not a full refinement proof. The paper says
so wherever a reader might otherwise infer more.

## 4. Networks of machines

### 4.1 The tuple space as a shared machine

A node is not a single `Par`. It is a reducer over a **tuple space**, and the tuple space is itself
specified. Laws 7–11 are the shared-machine laws:

| Law | What it guarantees |
|---|---|
| 7 | join commutativity: channel keys are hashed in sorted order, so the join key is invariant under permutation |
| 8 | deterministic COMM: candidates are sorted by content hash and produce references are sorted, so the trace is content-addressed |
| 9 | merge is a monoid, and non-conflicting logs commute — strengthened to disjoint **closure**, not footprint |
| 10 | Merkle determinism: the radix trie is content-addressed and collision-free on the nodes it can build |
| 11 | replay determinism: every recomputed COMM has a recorded occurrence and no recorded COMM is unconsumed |
| 130 | reverse join index: a join stays indexed while an ordinary waiter remains; every matching peek is served once and the datum survives; play and replay share the rule and the schedule selects it |

The Lean modules are [`spec/Rchain/RSpace/`](../../../spec/Rchain/RSpace/): `Join`, `Comm`, `Merge`,
`Merkle`, `ReplayOrder`, `JoinCleanup`. The Rust realization is the `rspace` crate. The point of the set is that a
network of reducers can agree on a state even though each reducer's schedule is a relation: the tuple
space's keys and traces are content-addressed, so the state is a function of the set of committed
effects rather than of the order in which a node happened to take steps.

### 4.2 Blocks, justifications and the fringe

A validator publishes a **block**: a message with an identifier, a height, a sender, a sequence number,
a set of parents, and a **seen** set. The seen set records what the sender had observed. The **fringe**
is the antichain of the newest message each bonded validator has produced, and it is the object whose
advance is finality.

**Definition 10 (Message and fringe).** A `Message` is the tuple above; a `Fringe` is a layer of
messages, one per bonded sender, closed under the justification relation. The Lean definitions are in
[`spec/Rchain/Casper/Fringe.lean`](../../../spec/Rchain/Casper/Fringe.lean) and
[`spec/Rchain/Casper/Dag.lean`](../../../spec/Rchain/Casper/Dag.lean); the reader-facing account is
[Consensus (Casper)](../node/consensus.md) §"Blocks and justifications" and §"The fringe".

The first attempts to state the fringe's properties as universal axioms were false, and the tree
publishes the refutations rather than hiding them: `fringe_antichain_is_false`,
`fringe_monotone_is_false`, `seen_monotone_is_false`, and
`cross_sender_height_monotone_is_false`. The corrected statements are scoped to the derivation the
node publishes. This is a recurring method in the paper: a law is stated over the function that
implements it, not over a freely constructible record type (`§6.7`).

**Theorem 5 (Fringe monotonicity; Law 15, proved over the model).**

```
Reaches a b → a.seen ⊆ b.seen
```

`Rchain.seen_monotone_of_reaches`; the one-step fact is `seen_subset_of_mem_seen`, and the
one-per-bonder fact is `derivedFringe_holds_one_per_bonded`. The contents — block number, sequence
number, content addressing, bonds cache — are Laws 16a–16d, and the height map's contiguity is Law 18.

### 4.3 The finality gate

**Definition 11 (Supermajority and the gate).**

```
isSuperMajority s t  :=  3 · s > 2 · t
calculateFringe supp partition bonds  :=
  decide (isSuperMajority (fullPartitionStake supp partition bonds) (totalStake bonds))
nextFringe prev next supp partition bonds  :=
  if calculateFringe supp partition bonds ∧ next ≠ prev then some next else none
```

The arithmetic is exact integer arithmetic — no floating point and no rounding. The denominator
`totalStake bonds` is the **whole bonded map**; `partition` is the set a candidate must have been seen
by. Passing the same map twice is what the gate did before the 2026-09-29 correction.

**Theorem 6 (The finality gate; Law 14a, proved over the model).**

```
nextFringe prev next supp partition bonds = some next
  ↔ isSuperMajority (fullPartitionStake supp partition bonds) (totalStake bonds)
    ∧ next ≠ prev
```

`Rchain.finality_iff_supermajority` ([`spec/Rchain/Casper/Fringe.lean`](../../../spec/Rchain/Casper/Fringe.lean)).
The equivalence's shape is the gate's own `if`; the weight is in `calculateFringe` — the full-partition
filter, the skip for a non-bonded sender, and the exact comparison — which the boundary theorems pin
against the port's named tests.

### 4.4 Agreement safety

The safety of finality is a theorem about arithmetic before it is a theorem about a node.

**Theorem 7 (Two supermajorities overlap; Law 52a, proved over the model).**

```
isSuperMajority s₁ t → isSuperMajority s₂ t → t < s₁ + s₂
```

`Rchain.supermajorities_overlap`. The consequence is the safety argument: if two groups each finalise
against the same bonded total `t`, their supporting stakes cannot be disjoint. The two-sided
counterexample on the four-bond fixture is `the_live_denominator_lets_two_sides_finalise`: each side
reaches 200 of 200 *of itself*, while neither reaches a supermajority of the 400-bond total. The
positive half, `the_quorum_is_the_whole_bonded_map`, keeps the counterexample from being read as "the
gate never fires": a partition over all four validators advances at 300 of 400.

**Theorem 8 (A safe advance; Laws 14/15, proved over the model).**

```
finalitySafe d → d.advanced = true → isSuperMajority d.supporting d.quorumTotal
finalitySafe d → d.quorumTotal = d.bondedTotal
```

`Rchain.a_safe_advance_has_a_supermajority` and `Rchain.finality_safe_denominator`
([`spec/Rchain/Casper/Liveness.lean`](../../../spec/Rchain/Casper/Liveness.lean)). Together with
Theorem 7, this is the agreement-safety result: over the model, a finalisation is a strict
supermajority of the whole bonded stake, and two such finalisations on one total cannot be disjoint.

The result is conditional on the cryptographic primitives, which are Law 19's axiom-by-design rows:
`blake2b256_collision_free`, `sign_verify_roundtrip`, `curve25519_roundtrip`, and the merge-randomness
law. Those are assumed, not proved; the tree names them as the trusted base rather than treating them
as folklore.

### 4.5 Liveness is conditional

Safety is unconditional over the model. Liveness is not, and the paper is explicit about why.

**Definition 12 (The liveness hypotheses).**

```
Participation bonds latest tip w  :=
  ∀ v ∈ bondedSenders bonds, ∃ h, latest v = some h ∧ h + w ≥ tip
Delivery sent received            := ∀ a b, sent a b → received a b
StalenessBound tip h w            := h + w ≥ tip
```

`Participation` says every bonded validator's latest message is within the window of the tip;
`Delivery` says a message an honest validator sends reaches another; `StalenessBound` makes "current"
a bounded claim about the view rather than an appeal to history. The definitions are in
[`spec/Rchain/Casper/Liveness.lean`](../../../spec/Rchain/Casper/Liveness.lean).

**Theorem 9 (A full partition publishes; Law 58, proved and tied).**

```
Participation bonds latest tip w → (bondedSenders bonds).filter (currentOf latest tip w) = bondedSenders bonds
```

`Rchain.participation_all_current`; and with a strictly new layer,
`Rchain.nextFringe_publishes_of_a_full_partition` ([`spec/Rchain/Casper/Rounds.lean`](../../../spec/Rchain/Casper/Rounds.lean)).
This is the **forward dual** Law 52 lacks: the gate publishes on a fully-participating set.

What is not a theorem is the step from "the system is live" to "a full partition is reached within `N`
rounds". That statement quantifies over a schedule, and the calculus fixes no schedule (Theorem 3).
The `Fair` hypothesis is named and not modelled, and the `3 × LIVENESS_WINDOW` factor in the
implementation is **measured**, not proved. The tree states this in the Law 58 row and in
[Progress: the shapes of non-progress](../formal/progress.md) §"The hypotheses, and what each one is
worth".

The negative witness is equally important. If one bonded validator never speaks, the whole-bonded
partition is unsatisfiable, not merely slow:

```
the_whole_bonded_partition_is_unsatisfiable
```

(Law 52b; `Rchain.the_whole_bonded_partition_is_unsatisfiable`). This is the shape the live acceptance
page measures at N = 8: the chain reaches 112–120 blocks across all eight validators and never
finalises, because the supporting stake is "400 of 800", not a supermajority
([Testnet acceptance specification](../spec/testnet-acceptance.md) §3.1, A1.3).

### 4.6 What the network machine is not

It is not an unconditional liveness result. It is not a proof of the transport layer beyond the named
`Delivery` hypothesis. It is not a refinement of every Rust path. It is a safety result over the model
plus a conditional liveness result whose premises the release campaign measures. The distinction
between a blocked wait and a permanent stall belongs to
[Progress](../formal/progress.md), and it is kept sharp: in the closed calculus a lone receive is
silent forever; at the protocol level delivery is itself a step, so the same shape is a wait.

## 5. Namespaces and shards

### 5.1 The rooted namespace

**Definition 13 (Rooted path and namespace state).** A rooted path is a pair
`NsPath := { owner : Nat, name : Nat }`, the meaning of the port's `<revAddr>/<name>` string. The
namespace state carries an append-only version log, a sealed set, a per-path write-key epoch, an alias
tier, and the root authority's identity:

```lean
structure NsPath  where owner : Nat; name : Nat
structure NsState where
  versions : List (NsPath × List Nat) := []
  sealed   : List NsPath              := []
  epoch    : List (NsPath × Nat)      := []
  aliases  : List (Nat × NsPath)      := []
  root     : Nat                      := 0
```

The Lean model is [`spec/Rchain/Namespace.lean`](../../../spec/Rchain/Namespace.lean); the contract
surface is `casper/src/genesis/resources/rgov/MasterDictionary.rho`.

**Law 56 (the rooted namespace).** A publish is accepted iff the caller has a derived identity and the
path is rooted in it: `publish(path, value)` succeeds only when the path's owner prefix equals the
caller's derived REV address. A stranger publishing under another's root is refused
(`Rchain.a_stranger_publishing_under_alices_root_is_refused`); the owner is accepted
(`Rchain.alice_publishing_under_her_own_root_is_accepted`); a forged identity is refused. Versions
append (`a_second_publish_appends`); `seal` closes a path and keeps its versions
(`a_sealed_path_refuses_a_further_version_and_keeps_its_versions`); only the root authority may set a
short name (`a_non_root_may_not_set_a_short_name`); a revoked write key is refused
(`a_revoked_writekey_is_refused`). The mutable pointer lives only in the alias tier.

This is a **naming** law. It says who may publish where and how versions behave. It does not say
anything about shards.

### 5.2 Shard identity

**Definition 14 (Shard id).** `ShardId(String)` is a validated, ordered, `/`-separated path newtype:
non-empty, ASCII, with a `parent-shard-id`/`shard-name` hierarchy resolved by `ShardSpec`. The default
shard is `/root`; a child is `/root/child`; the depth is unbounded. A node's `ShardMemberships` is a
non-empty, duplicate-free list. The Rust definitions are in `shared/src/refined.rs`, `casper/src/conf.rs`,
and the admission boundary is `node/src/web/http.rs` and `casper/src/validate.rs`.

**Law 26 (shard scope).** A deploy or block's effects bind to exactly one shard; a leg carries a
validated shard id (`admitLeg`); a child sorts after its parent (`a_child_sorts_after_its_parent`).
The Lean model is [`spec/Rchain/CrossShard.lean`](../../../spec/Rchain/CrossShard.lean), and the law's
refutation is discussed in §6.7. The row's third clause (RNG and unforgeable names are shard-scoped) is
**retired**: the port scopes neither to a shard, and the paper does not repeat the design claim as a
property.

### 5.3 Membership and shard-local ingress

**Law 100 (shard-local scope).** Membership is checked before a record opens; a phase is anchored at
the target shard's head, and an unreadable head refuses the phase; block and deploy ingress is
shard-local; and a deploy is dispatched to the named member or refused, never relayed.

| Clause | Statement | Lean declaration |
|---|---|---|
| 100a | an empty or foreign leg list opens no record; every opened record names only members | `a_non_member_leg_opens_no_record`, `an_opened_record_names_only_members` |
| 100b | a phase is anchored at the target shard's head; an unreadable head refuses a ready vote | `an_unreadable_head_refuses_the_phase`, `a_genesis_anchor_is_born_expired` |
| 100c | every accepted block and merge input is one shard | `an_accepted_block_is_the_nodes_shard`, `a_merge_input_of_accepted_blocks_is_one_shard` |
| 100d | dispatch to the named member or refuse; never relay | `a_deploy_is_dispatched_only_to_its_named_member`, `a_non_member_deploy_is_refused` |

The Rust anchors are `casper/src/blocks/block_receiver.rs`, `casper/src/validate.rs`,
`node/src/api/shard_routing.rs` and `node/src/runtime/node_runtime.rs`. Law 100c is the reason the
shard-blind DAG is safe per shard: safety comes from ingress, not from the DAG knowing about shards.

### 5.4 The distinction the tree does not prove

It is tempting to read "namespace sharding" as a theorem that partitions the namespace across shards.
The tree does not contain that theorem. It has two adjacent structures — a rooted namespace (Law 56)
and shard identity with shard-local ingress (Laws 26 and 100) — and no proven isomorphism between
them. There is no `NsPath`-to-`ShardId` mapping, no partition of a namespace by shard, and no
"nth sharding" model. [Concurrency: the model, the calculus, and the soundness theorems](../formal/concurrency.md)
§"Scope and deferrals" records the absence as a deferral.

The honest reading is the one the paper adopts: **shard identity and shard-local ingress** are
implemented and specified; **namespace partitioning** is not. A reader who needs the latter should read
the absence as a design boundary, not as an omitted sentence. The distinction also matters for the
cross-shard section: what is atomic across shards is the transaction layer of §6, not a namespace
operation.

## 6. Cross-shard transactions

### 6.1 The primitive is a deploy

A cross-shard invoke is not a special consensus message. It is an ordinary, caller-signed deploy
submitted to the target shard's deploy service, and `deployerId` is shard-independent, so the same key
is the same account on every shard. The invoke primitive expands to a signed deploy, the reply is data
on the deploy's channel, and failure is a value. This is **Layer 1**, and it is deliberately not
atomic: a remote deploy is a separate transaction on the far shard, and the client orchestrates the
order and retries on crash
([Cross-shard invoke is a remote deploy](../node/shard-invoke.md) §"Honest consequence: no single
home-shard closure").

Atomicity is **Layer 2**, the two-phase commit specified next. The distinction is not pedantic: Layer 1
can reach another shard; only Layer 2 can make a pair of legs commit or abort together.

### 6.2 The two-phase-commit machine

**Definition 15 (Transactions).**

```lean
inductive TxnState where | prepared | committed | aborted
inductive Vote     where | ready | abort
inductive Outcome  where | committed | aborted

structure Leg where
  shard        : ShardId
  effect       : Nat   -- opaque content-addressed effect handle
  compensation : Nat   -- opaque content-addressed compensation handle

structure Txn where
  txn_id : Nat
  legs   : List Leg

structure CoordRecord where
  txn   : Txn
  state : TxnState
  votes : List (ShardId × Vote)

abbrev Run := List Outcome
```

The Lean model is [`spec/Rchain/CrossShard.lean`](../../../spec/Rchain/CrossShard.lean); the Rust
realization is `casper/src/txn_coordinator.rs` and `casper/src/gateway/` for the coordinator, and
`rholang/src/system_processes.rs` (`rho:txn`) plus `rholang/src/native_state.rs` for the participant.

The protocol is a Git pull request. Opening a transaction is opening a PR; PREPARE locks a leg and
votes; the coordinator collects votes as CI collects checks; COMMIT is the merge commit; ABORT is the
close without merge, and each participant compensates. Each message is a signed remote deploy and is
idempotent under `txn_id`, so re-delivery and client retry are safe.

### 6.3 Safety over prepared legs

**Definition 16 (Uniform run).**

```
uniform r := (∀ o ∈ r, o = committed) ∨ (∀ o ∈ r, o = aborted)
```

**Theorem 10 (One decision; Law 27, proved).**

```
∀ o ∈ runPhaseTwo replies,
  o = .error "not prepared" ∨ o = .value (decisionOf replies)
```

`Rchain.every_leg_reaches_the_one_decision`. Every leg that prepared reaches the single decision the
coordinator made; a leg that did not prepare is never locked and has no outcome to be uniform about.
When every reply is ready, every prepared leg commits:

**Theorem 11 (All prepared commit; Law 27, proved).**

```
replies.all voteFromReply = true → runPhaseTwo replies = replies.map (fun _ => .value "commit")
```

`Rchain.all_prepared_legs_commit`. The retry case is a theorem too:
`an_already_committed_leg_still_commits` — a leg answering `committed` and a leg answering `ready`
still commit together, so a re-run cannot flip a transaction whose compensation has already run into
an abort.

### 6.4 The blocking caveat

The model is atomic over prepared legs, and it is **blocking**. A prepared participant that loses the
coordinator holds its lock and recovers the decision from the coordinator's durable record. Recovery
terminates because a record exists to finish, not because a non-blocking protocol exists. There is no
3PC and no presumed-abort, because those trade atomicity for liveness. The paper states this as the
classic 2PC caveat rather than as a defect: the design chose atomicity over non-blocking recovery.

### 6.5 Idempotency and the durable decision

**Theorem 12 (Leg idempotency; Law 28, proved over the model).**

```
applyEffect (applyEffect st l) l = applyEffect st l
```

`Rchain.leg_idempotent`. The port's verbs achieve it by an early return on an existing record, before
the balance check; commit-after-abort and abort-after-commit are errors.

**Theorem 13 (The decision is a function of the votes; Law 29, proved over the model).**

```
coordinatorDecision votes = committed ↔ ∀ v ∈ votes, v = ready
```

`Rchain.coordinator_decision_committed_iff`. The recorded decision is therefore re-derivable on
replay. The durability half — a prepared participant can recover the record — is modelled by
`CoordRecord.recordVote` and the absorbing theorems: a terminal record ignores a later vote (the C160
fix). Law 99 carries the operational ordering: no phase-two effect without a terminal decision; every
drive reaches a terminal state, including the no-legs abort; a terminal record is returned untouched
and contacts nobody; a resume never re-prepares a leg that already voted.

### 6.6 Conservation

**Definition 17 (Escrow and leg total).** For a record in state `prepared`, the escrow is the amount;
otherwise it is zero. The leg total is payer vault plus payee vault plus escrow.

**Theorem 14 (Law 98, proved over the model).**

```
prepare escrows exactly the amount and conserves the leg total
commit credits the payee exactly the escrow and conserves it
abort refunds the payer exactly the escrow and conserves it
```

The declarations are `prepare_escrows_exactly`, `prepare_conserves_the_leg_total`,
`commit_credits_the_payee_exactly`, `commit_conserves_the_leg_total`, `abort_refunds_the_payer_exactly`
and `abort_conserves_the_leg_total`, with the instance form
`a_committed_instance_conserves_the_totals` and `an_aborted_instance_conserves_the_totals`
([`spec/Rchain/CrossShardAcceptance.lean`](../../../spec/Rchain/CrossShardAcceptance.lean)). The
defect shapes are theorems too: `a_prepare_that_does_not_debit_creates_value`,
`a_commit_that_keeps_the_escrow_creates_value`, `a_double_credit_creates_value`, and
`a_mixed_instance_is_not_one_decision`. Commit is not a mint; abort is not a second payment.

### 6.7 The refutation lemma

Three of the cross-shard laws were first stated as universal axioms over freely constructible model
types, and all three statements were false. The tree deletes them and publishes the refutations in
their place:

**Theorem 15 (The old universal forms are false).**

```
¬ (∀ l : Leg, ValidShardId l.shard)          -- witness: Leg.mk "" 0 0
¬ (∀ r : Run, uniform r)                     -- witness: [committed, aborted]
¬ (∀ r : CoordRecord, r.state = committed ↔ ∀ v ∈ r.votes, v.2 = ready)
```

`Rchain.shard_scope_deterministic_is_false`, `Rchain.txn_atomic_is_false` and
`Rchain.commit_record_deterministic_is_false`. The lesson is the method: the laws are about the port's
functions — the leg admission function, `run_2pc`'s outcomes, the record's `recordVote` — not about
arbitrary inhabitants of a record type. A false axiom is worse than an owed one, because anything
follows from it; the corrected rows are `proved-model` and name the function they are about.

### 6.8 Scope

Law 100 governs the layer boundary: membership is checked before a record opens; a phase is anchored at
the target shard's head; ingress is shard-local; and a deploy is dispatched to its named member rather
than relayed. The 2PC layer is for a node that is a member of the shards involved; a foreign shard is a
caller error. Layer 1 remains non-atomic, and the missing home-shard closure is stated rather than
papered over. The cross-shard acceptance is the register — Laws 26–29 and 98–100 — not a separate
M1–M6 gate.

## 7. Resilience and recovery

### 7.1 Three failure shapes

The resilience vocabulary is shared by the reducer and the protocol. A non-progress has one of three
shapes (Law 51a):

| Shape | Meaning |
|---|---|
| `Void` | no state satisfies the requirement |
| `Terminal` | a satisfying state was left, and no continuation restores it |
| `Drift` | a run whose measure never moves |

`Rchain.void_is_silent`, `Rchain.terminal_blocks_the_wait`, `Rchain.unrestorable_lost_is_never_regained`
and `Rchain.persistent_blocks_the_goal` are the corresponding theorems
([`spec/Rchain/Progress.lean`](../../../spec/Rchain/Progress.lean)). The vocabulary is a
classification, not a claim that every law is one theorem: the register's crosswalk assigns each law a
role and refuses an unclassified Progress row.

### 7.2 Two causes

The cause says where the fix goes (Law 51b): a **Historic** predicate reads a map that keeps history;
a **Split** makes two readers of one state disagree. Law 54 makes both precise:
`Rchain.everSpoke_is_historic` and `Rchain.the_retention_reader_counts_a_stale_sender` for the historic
cause; `Rchain.the_separate_steps_can_split` and `Rchain.the_atomic_order_cannot_split` for the split
([`spec/Rchain/Casper/Views.lean`](../../../spec/Rchain/Casper/Views.lean)). The repair discipline is
the one [Progress](../formal/progress.md) records: shrink the partition, never the denominator.

### 7.3 Stranding and its inverses

**Law 53.** An attribution is terminal: the refusal persists and the rule refuses the validator's
children, until a restoring rule or a rewind removes the state.

- 53a — the refusal is persistent; `persistent_blocks_the_goal` (`spec/Rchain/Casper/Stranding.lean`).
- 53b — the unmark inverse; `Rchain.MergeRepair.law53b_statement` (`spec/Rchain/Casper/MergeRepair.lean`).
- 53c — the rewind to the last finalised anchor; the rewind step drops a prefix.

The distinction matters: unmark removes one refusal; rewind re-synchronises to an anchor. Both are
inverses, and a law that has no inverse is the shape C173 measured.

### 7.4 Durability

Laws 72–77 bracket durable effects:

| Law | Statement |
|---|---|
| 72 | a completion record brackets every durable reset effect |
| 73 | a reset request is not spent until the act commits |
| 74 | a checkpoint folds an overlay before it drains it |
| 75 | a dependent action is taken only on a committed record |
| 76 | a concluded stop stops — the report and the stop are one step, and it is the last |
| 77 | a reset is a projection onto its root |

The Lean modules are `spec/Rchain/{Durability,Requests,Checkpoint,Stop,Reset}.lean`; the Rust anchors
are `casper/src/engine/reset.rs`, `rspace/src/rspace.rs` and `rspace/src/history/`. The laws are the
reason a half-applied reset is recoverable: the completion record says what was applied, and boot
repair re-applies the whole set from any half-applied state.

### 7.5 Join, catch-up and certified sync

Laws 69–71 specify the join path: a state-page walk need not terminate as written, and a give-up rule
makes it paced and bounded (`the_fixed_walk_cannot_run_for_ever`); importing the walk of a root yields
exactly the trie rooted there (`import_reads_the_rooted_trie`); a catch-up window bounds what a joiner
holds, so progress does not depend on the peer standing still
(`windowPending_independent_of_tip`).

Laws 101–108 make sync a verification path rather than a replay path: a verified answer is
peer-independent (101); replay reconstructs the chain's states, and the genesis post-state is the only
external one (102); a checkpoint certificate is attributable with strict `3s > 2t` (104); sync and
verification are separate, so a failed audit is an alarm on an accepted state rather than a rewind
(105); audit equivalence means agreement implies the replay derived the claimed root (106); history
availability is a service with a check (107); a running node is anchored (108). The Lean modules are
[`spec/Rchain/Sync/`](../../../spec/Rchain/Sync/), with `JoinCatchUp` and `JoinContinuous` for the join
window.

### 7.6 Recovery preserves accepted work

**Law 128 (proved over the model).** A restart resolves every accepted deploy: a pool replay preserves
it, and a reset to a finalised anchor returns accepted deploys above the anchor to the pool or leaves
them finalised. The declarations are `Rchain.RecoveryPreservation.a_pool_replay_preserves`,
`a_reset_preserves` and `law128` ([`spec/Rchain/RecoveryPreservation.lean`](../../../spec/Rchain/RecoveryPreservation.lean)).
The claim is precise: recovery preserves accepted work; it does not rewind finalised history.

### 7.7 What resilience does not cover

The model does not contain a scheduler or a fairness assumption (Theorem 3; Law 51's `Fair` is named
and undefined). It does not retry a phase-two delivery failure (the C161 residual; Law 99a's row). It
does not model garbage collection. And it does not prove that every binary path is a model step. Those
are the boundaries a recovery claim must carry, and the paper carries them.

## 8. The machine-checked proofs

### 8.1 The register

The register is a Lean list of `Law` rows, emitted to `spec/laws.tsv` and `spec/LAWS.md`. Its first
line is the authoritative count:

> <!-- counts:summary -->137 laws, 207 entries: 38 proved and tied to the node by a conformance corpus, 155 proved over the model — of which 165 carry a Rust witness the gate runs (541 witness entries, 503 distinct tests, a test being able to witness two laws) — 2 proved but vacuous (the statement restates its own definition), 1 axiomatized by design (the cryptographic primitives), 0 owed, 0 deferred, 1 open, 8 retired (the port has no rule of that shape — the row says what was read), 2 orphaned. 54 rows name their proposition and a falsifier; 139 proved rows are still prose-only (ceiling 139); 16 proved rows carry neither a corpus nor an executable Rust witness.<!-- counts:end -->

A **law** is a numbered invariant. A law whose clauses differ in status or proof burden is split into
**entries**: `number` plus `clause` (`""`, `"a"`, `"b"`, …). Law 16 carries four clauses; Law 1 two.
The entry is the unit of status, because "Law 1 is proved, residually thirty axioms" was the sentence
that hid the truth.

A `Law` row carries the number, clause, layer, statement, status, Lean declarations, axioms, corpus,
Rust anchors, Rust witnesses, Coq anchors, a falsifier, a witness declaration, and a note. The register's
own executable, `rchain-laws`, enforces three compile-time invariants: every law number `1..ceiling` is
present with no gaps; every declaration and witness name resolves in the elaborated environment; and
the axioms cited by rows are exactly the `axiom` declarations in the tree.

### 8.2 The Lean tower

The formalization is grouped by layer:

| Layer | Modules |
|---|---|
| core calculus | `spec/Rchain/{Par,Sort,Rho,Ty,Subst,Reduce,Match,FreeVars,Concurrent,Scheduler}.lean`, with the surface model in `{Surface,Syntax,Lex,Parse,Print,Json}.lean` |
| tuple space | `spec/Rchain/RSpace/{Join,Comm,Merge,Merkle,ReplayOrder,JoinCleanup}.lean` |
| consensus | `spec/Rchain/Casper/{Stake,Fringe,FringeState,Dag,Validate,Bonds,Lifecycle,Liveness,LivenessLeak,MergeAccounting,MergeDecision,MergeProgress,MergeScope,FinalizedMerge,MergeRepair,PhaseDiagnosis,Provenance,ReadVersion,Record,RecordJoin,Recovery,ReplayEvidence,Rounds,Stranding,Views,Acceptance,StoreFormat}.lean` |
| progress and typed protocol state | `spec/Rchain/{Progress,Silence,Attempts,FinalityRead,Bounded,Perimeter,Supervisor}.lean`, `Progress/Classification.lean`, and the typed kernel `spec/Rchain/Typed/{Law,State,Consensus,Messaging,Node,Merge,Corpus}.lean` |
| durability, join and sync | `spec/Rchain/{Durability,Checkpoint,Stop,Reset,Requests,RecoveryPreservation,Join,JoinCatchUp,JoinContinuous,JoinCleanupCheck}.lean` and `spec/Rchain/Sync/{Admission,Anchor,Audit,Availability,Checkpoint,Claim,Deferred,Join,JoinInputs,LeafRead,PageExport,Progress,Redundancy,ReplayState,Separation,Serve,Service,Settlement,Transfer,Trust,Walk,Window}.lean` |
| names, shards and value | `spec/Rchain/{Namespace,CrossShard,CrossShardAcceptance,Generalized2PC,SplitAccounting,DeploySettlement,ERTP,ERTPCorpus,Amount,Pos,Vesting,Genesis,GenesisAnchor,HostList,Disposition}.lean` |
| interop, weak references and the wire | `spec/Rchain/{Interop,Attribution,Protocol,Session,Proto,Syrup,Install}.lean`, `spec/Rchain/Weak.lean` |

`spec/Rchain/Laws/ChunkNN.lean` carries the declaration anchors the register names; the law row is the
citation of record, not a hand-maintained line number.

### 8.3 The Coq second track

The Coq development ([`spec/coq/`](../../../spec/coq/)) formalizes Laws 2, 3, 5 and 6 in
`Laws.v`, `Sort.v` and `Syntax.v`. It is a second formalization of the substitution and α-equivalence
metatheory, not a translation of the Lean. `tools/check-lean-conformance.sh` builds it (step 4), so a
change that breaks the Coq half fails the gate.

### 8.4 The tie to Rust

The connection between a Lean law and the Rust node is one of two artifacts:

- a **conformance corpus** emitted from the Lean definition (`lake exe rchain-corpus`), committed under
  `spec/conformance/`, and consumed 1:1 by a Rust test that fails on disagreement;
- a **Rust witness**, a `path.rs:symbol` entry in the register, which `tools/check-rust-witnesses.sh`
  runs by name.

The witness checker's core rule is the zero-match refusal: `cargo test <filter>` exits zero on an empty
match, so a witness whose symbol is not in its file is refused before cargo runs. That is what makes
the witness column executable rather than prose. The census is in the tool's header; the paper does
not hand-copy it.

The tie is on named cases. It is not a proof that the model's `Nat` is the node's `i64` or `i128` on
every path, and the paper does not claim that it is.

### 8.5 The formal gate

`tools/check-lean-conformance.sh` is the single entry point. It enforces, in order: the library builds;
nothing is admitted (`sorry`, `admit`, `opaque`, `unsafe`, `partial`, `extern`, `implemented_by`); the
library is complete; the Coq builds; the corpora are current; the Rust agrees 1:1; the static audits
pass; and the register is current. A separate ratchet counts `native_decide` against a ceiling. The
counts in prose are re-derived by `tools/emit-lean-counts.sh`, which rewrites every marked span from
the register and fails on a hand-written total.

### 8.6 What a status means

- **proved-tied** — proved, and tied to the node by a conformance corpus the Rust consumer runs.
  <!-- counts:proved-tied-entries -->38<!-- counts:end --> entries.
- **proved-model** — proved about a model a person keeps in sync with the Rust.
  <!-- counts:proved-model-entries -->155<!-- counts:end --> entries.
- **axiom-by-design** — a primitive assumed rather than proved (cryptography):
  <!-- counts:axioms -->10 axioms<!-- counts:end --> across the tree.
- **vacuous** — proved but restating its own definition. Kept visible, never counted as coverage.
- **retired** — the port has no rule of that shape; the row says what was read.
- **orphaned** — out of scope (the Rosette rows).
- **owed / deferred / open** — stated with the proof or the decision outstanding; an `open` row is a
  recorded design question, not a proof gap.

### 8.7 What the proofs do not establish

There is no full functional-correctness or refinement proof of the Rust binary. The model is kept in
sync by people and by corpora, not extracted from the Rust. There is no proof that the numeric widths
coincide on every path. There is no transport proof. There is no unconditional liveness proof. The
trusted base is large and named: the Lean kernel, the Coq kernel, the Rust compiler, the cryptographic
primitives of Law 19, and the laws themselves. "Who checks the laws?" is answered by the type
discipline, the emitted corpora and the register — a mitigation, not a discharge.

## 9. From proofs to release gates

### 9.1 The seven claims

The release gate is not a green dashboard. It is seven **claims**, each an observable product
behaviour with a pass condition, a fail condition, an observable, a negative control, an owner, and
explicit non-claims. The register is [`spec/audit/release-claims.json`](../../../spec/audit/release-claims.json);
the method is [Paper C](release-claims.md).

| Claim | Assertion |
|---|---|
| RC-1 Truthful settlement | a confirmed settlement is present at every validator's finalised head and retained across two epoch boundaries |
| RC-2 Safety | no two conflicting finalised histories; no finalised regression across restart, replay or partition |
| RC-3 State agreement across a merge | the same accepted block derives the same pre/post state and kept/rejected ledger on every validator |
| RC-4 Recovery without loss | survivors keep finalising, accepted work survives, the victim rejoins the common finalised head, and no spurious halt fires |
| RC-5 Overload refusal | at the admission bound the node refuses explicitly with a retry signal, with no 5xx and no accepted-work loss |
| RC-6 Join and audit | an off-host joiner applies the certified anchor and reaches the same finalised head; audit reproduces the checkpoint claim |
| RC-7 Upgrade compatibility | a mixed-version fleet keeps one finalised chain or refuses on the consensus path; a store migrates; a newer format is refused |

A claim is not stored with a status. Its reading is derived from the newest committed record by
re-running the claim test's own `check(record)`. Closure is environment-typed: a local record cannot
close a public arm, and a rehearsal is not evidence.

### 9.2 Claim-to-proof map

| Claim | Carrying laws and declarations | Empirical arms |
|---|---|---|
| RC-1 | 14a, 15, 16c, 17a–c, 18, 113, 119, 125, 126; `finality_iff_supermajority`, `seen_monotone_of_reaches`, `a_safe_advance_has_a_supermajority` | local, public, bond-leave; A1.1, A1.2, A1.5, A2.5 |
| RC-2 | 14a, 52a, 15, 18, 19; `supermajorities_overlap`, `finalitySafe`, `finality_safe_denominator` | local, public, multi-host, equivocation, validator-set |
| RC-3 | 9, 10, 11, 17a–c, 18, 113, 119; `mergeChanges_assoc`, `mergeChanges_comm`, `replays_iff_same_occurrences`, `MergeAccounting`, `MergeDecision`, `MergeScope` | local, public, availability |
| RC-4 | 51–54, 58, 69–77, 101–108, 121–123, 128; `Progress`, `Stranding`, `Views`, `Rounds`, `Durability`, `Checkpoint`, `Stop`, `Requests`, `RecoveryPreservation`, `JoinCatchUp`, `Sync/*` | local, public, multi-host, failover, returner; A2.1–A2.4 |
| RC-5 | 50, 55; the `429`/`Retry-After`/`RESOURCE_EXHAUSTED` vocabulary is empirical | local, public, transport |
| RC-6 | 69–71, 101–108, 112, 114, 117, 121, 123; `Sync/*`, `JoinCatchUp`, `JoinContinuous` | local, public, off-host, availability; A2.4 |
| RC-7 | 118 (`storeSafe`, `a_newer_store_is_never_opened`, `store_decision_is_total`, `law118`); mixed-fleet safety additionally 14a/52a | local (mixed-store), public (fleet-upgrade) |

Two rows are deliberately absent. Law 17d is vacuous — it restates its own definition — and is not a
carrier. Law 26c is retired and is not a shard-scoping claim. A true law does not make a claim pass:
the seam is one-directional, and `unsafe-point` names both a Rust symbol and a Lean declaration.

### 9.3 The conditional release theorem

The release argument is an inference rule, not a Lean theorem. It is stated here as a **methodological
theorem (conditional; not machine-checked)**:

> Fix a build `B` and the register at `B`'s pin. Suppose:
>
> 1. every law row a claim cites is `proved-tied` or `proved-model`, and its named corpus or witness
>    passes on `B`;
> 2. every required arm of the claim has a newest committed record in its declared environment that
>    reads `safe` under the claim test's own `check(record)`;
> 3. every public arm is closed by a `public-live` or `off-host-claim` record, never a rehearsal; and
> 4. the claim-specific hypotheses hold — for RC-2, Laws 14a and 52a; for RC-4, Law 58's
>    `Participation`, `Delivery` and `StalenessBound` and the schedule premise; for RC-5, the
>    configured admission bound; for RC-7, the mixed-version arm.
>
> Then the claim holds in its declared environment, subject to §9.5.

The theorem is conditional because liveness is conditional, 2PC is blocking, the binary is tied rather
than refined, and RC-5 and RC-7 are empirical. It is a method inference because the registers and the
committed records are the authority; the paper reports no reading.

### 9.4 The empirical arms

The acceptance page's own status is part of the record, and the paper reports it without adopting a
disposition. Criterion 1 (bounded production) passes A1.1 (N = 3), A1.2 (N = 5), A1.4 (block count, not
height delta) and A1.5 (no silent deploy loss), and fails A1.3 (N = 8): the chain reaches 112–120 blocks
across all eight validators and never finalises because the supporting stake is 400 of 800. Criterion 2
(join and leave) passes A2.1–A2.5, including the live-testnet rejoin at `777953de6`
([Testnet acceptance specification](../spec/testnet-acceptance.md) §3.1–§3.2).

The failure is not an implementation accident to be waved away. It is the shape Law 52b describes: with
the whole bonded set as the partition, a silent bonded validator makes the filter *empty* rather than
slow. The design decision that follows — the partition may shrink, the denominator may not — is the
safety–liveness trade the tree records, and it is the reason A1.3 is a boundary rather than a bug.

### 9.5 What the gate does not prove

A law is not a claim. A local record cannot close a public arm. No status is authored. Evidence pins
bytes, not execution: the record tools report `execution_proven: false` by construction. A test is
authored, and mutation sensitivity is not coverage. "Public" is a four-host fleet, not mainnet and not
an adversary. And the release theorem is an inference over registers, not a machine-checked statement
about the world.

## 10. Evaluation: proved, measured, missing

### 10.1 The inventory

**Proved over the model.** The type discipline F1–F6 and Laws 1–6; the tuple-space laws 7–11; the
finality gate 14a, supermajority overlap 52a, fringe monotonicity 15, and the safe-advance theorems;
2PC uniformity over prepared legs, idempotency, the decision function, and conservation (26–29,
98–100); durability and reset (72–77); progress classification (51–54); recovery preservation (128).

**Measured.** The `3 × LIVENESS_WINDOW` sufficiency; A1.1, A1.2, A1.4, A1.5 pass and A1.3 fails at
400 of 800; A2.1–A2.5 pass; the witness census the checker runs.

**Hypothesized.** The schedule and fairness needed to turn Law 58's premise into a theorem; `Delivery`;
`ReadsTheView`; `Participation` when a bonded validator is absent.

### 10.2 The failure catalogue

A paper that reports only its successes is an advertisement. This one's failures are in the tree:

- **Three cross-shard laws were false as first stated** (`§6.7`), and three fringe statements were
  false (`fringe_antichain_is_false`, `fringe_monotone_is_false`, `seen_monotone_is_false`). The
  corrected rows are scoped to the derivation, not to the raw type.
- **One row is vacuous** (Law 17d): it restates its own definition. It is kept visible and is not
  counted as coverage.
- **One row is retired** (Law 26c): the port has no shard-scoped RNG or unforgeable rule, and the row
  says what was read.
- **The liveness theorem is missing a premise.** Law 58's schedule premise is named, and the
  `3 × LIVENESS_WINDOW` factor is measured.
- **2PC is blocking.** The model is atomic over prepared legs, not non-blocking, and phase-two delivery
  is not retried in the model.
- **The shard/namespace distinction is unproved.** There is no namespace-partition model (§5.4).

### 10.3 The evaluation gap

The paper is a synthesis and reports no new measurement. Five measurements would change it:

1. a refinement proof from Lean to Rust, rather than corpus and witness ties;
2. a schedule and fairness model that turns Law 58's premise into a theorem;
3. a non-blocking cross-shard protocol, if the blocking window is judged too costly;
4. a namespace-partition model linking `NsPath` ownership to `ShardId`;
5. a reading history or pass/fail counterfactual, which Paper C names.

### 10.4 Threats to validity

- **n = 1, and no baseline.** This is one project's account, not a controlled study.
- **The model–binary gap.** The tie is on named cases, not a refinement of every path.
- **The crypto axioms.** Law 19 is assumed by design; conclusions are conditional on it.
- **Liveness is conditional.** Law 58's hypotheses are named and measured, not proved.
- **2PC is blocking.** Atomicity and non-blocking recovery are different properties.
- **Shard identity is not namespace partitioning.** The tree implements the former, not the latter.
- **"Public" is not mainnet.** A four-host fleet is a real environment, not an adversary.

## 11. Related work

Turing's 1936 paper supplies the form: a machine definition, a universal machine, a diagonal argument,
and an application. This paper does not claim a new computational model; it claims a faithful
machine-theoretic account of one.

The calculus is Meredith and Radestock, *A Reflective Higher-Order Calculus* (2005). Reflection is
the step from the π-calculus of Milner, Parrow and Walker (1992); the higher-order π-calculus of
Sangiorgi is the neighbouring theory. CBC Casper (Zamfir, 2017) supplies the finality-gate shape; the
strict-supermajority arithmetic is the standard quorum argument. Two-phase commit is Gray and Reuter's;
the Git-pull-request framing is this tree's presentation. The assurance style owes to Newcombe et al.,
*How Amazon Web Services Uses Formal Methods* (CACM 2015), and the verified-blockchain shape to Kaizen
(FMCAD 2019). The in-tree companions are [Paper A](law-first-port.md) (the law-first port),
[Paper B](agentic-assurance.md) (auditable development by agents) and [Paper C](release-claims.md)
(release claims).

What is not novel: reflection, the ρ-calculus, two-phase commit, supermajority finality, Lean and Coq
verification, and release claims. What this paper adds is the synthesis: one numbered account from the
calculus definitions through the reducer, the network, the shard layer, the transaction layer, the
recovery laws, the proof register, and the gate — with every claim tied to a register row and every
unproved premise named. If prior art for the combination is found, the paper survives as an experience
report.

## 12. Conclusion

The machine is the reflective higher-order ρ-calculus: one term language, one step relation, and a
name that can be a quoted process. Its configurations are canonical `Par`s; its step relation is
`Reduce`; its runs are sequences of reductions; its universal reducer consumes quoted processes in the
same relation. Above it sit the tuple space, the fringe, the finality gate, the shard boundary, the
transaction layer and the recovery laws.

The theory proves what the machine does over the model. Canonicalization is idempotent and commutative
(Law 1); the type discipline is preserved by substitution and reduction (F3–F5); finality is a strict
supermajority of the whole bonded stake (Law 14a); two supermajorities overlap (Law 52a); a safe
advance has a supermajority of the bonded total (Law 14/15); 2PC reaches one decision over the prepared
legs (Law 27), its legs are idempotent (Law 28), its decision is a function of the votes (Law 29), and
its escrow conserves value (Law 98); durable effects are bracketed (Laws 72–77); recovery preserves
accepted work (Law 128). The Lean register holds
<!-- counts:laws-entries -->137 laws and 207 entries<!-- counts:end -->:
<!-- counts:proved-tied-entries -->38<!-- counts:end --> entries are proved and tied to the Rust node
by an emitted corpus, the rest are proved over the model and carry named witnesses where the register
provides them, and the register states which rows are still prose-only. The Coq half re-proves the
substitution and α-equivalence metatheory.

The theory does not prove what the machine does unconditionally. Liveness is conditional on
`Participation`, `Delivery` and `StalenessBound`, and the schedule premise is named rather than
modelled. 2PC is blocking. The binary is tied, not refined. The namespace/shard distinction is not a
partition theorem. The cryptographic primitives are axioms by design. Those limits are not omissions
in the paper; they are the shape of the result.

The application is the release gate. Seven claims, each carried by named laws and closed by committed
records in declared environments, under a conditional release theorem that is a method inference rather
than a machine-checked statement. The gate's honesty is the register's honesty: a true law does not
make a claim pass, a local record cannot close a public arm, and no status is authored.

The conclusion is therefore precise:

> **The Rholo node is a proven implementation of the ρ-calculus in the sense the register supports:
> its calculus and protocol laws are machine-checked over the model, its consensus safety is exact
> arithmetic, its cross-shard transaction and conservation laws are proved, and its release claims
> are closed by committed evidence — on named cases, with liveness and release closure conditional on
> hypotheses the tree names and measures.**

That is the claim Turing's form makes possible and the stronger claim it forbids. The machine is
proven; the implementation is tied to it; the gate is where the remaining hypotheses are measured. The
registers are the authority, and the paper is the argument for why they are shaped this way.

## References

In-tree:

- [`spec/RHO-CALCULUS.md`](../../../spec/RHO-CALCULUS.md) — the core calculus specification
- [`spec/TYPE-SYSTEM.md`](../../../spec/TYPE-SYSTEM.md) — the ρ→CoC type discipline, F1–F6
- [`spec/LAWS.md`](../../../spec/LAWS.md), [`spec/laws.tsv`](../../../spec/laws.tsv),
  [`spec/INVENTORY.md`](../../../spec/INVENTORY.md) — the law register and its catalogue
- [`spec/Rchain/`](../../../spec/Rchain/) — the Lean formalization
- [`spec/coq/`](../../../spec/coq/) — the Coq second track
- [`spec/audit/release-claims.json`](../../../spec/audit/release-claims.json) — the release-claim register
- [`spec/conformance/`](../../../spec/conformance/) — the emitted conformance corpora
- [Concurrency: the model, the calculus, and the soundness theorems](../formal/concurrency.md)
- [Progress: the shapes of non-progress](../formal/progress.md)
- [Cross-shard transactions: two-phase commit](../formal/cross-shard-transactions.md)
- [Cross-shard invoke is a remote deploy](../node/shard-invoke.md)
- [Consensus (Casper)](../node/consensus.md)
- [Models of computation](../rholang/models-of-computation.md)
- [Testnet acceptance specification](../spec/testnet-acceptance.md)
- [Paper A — the law-first port](law-first-port.md)
- [Paper B — auditable development by AI agents](agentic-assurance.md)
- [Paper C — release claims](release-claims.md)
- `tools/check-lean-conformance.sh`, `tools/check-rust-witnesses.sh`, `tools/emit-lean-counts.sh`,
  `tools/check-docs-links.sh`

External:

- A. M. Turing, *On Computable Numbers, with an Application to the Entscheidungsproblem*, 1936.
- L. G. Meredith and M. Radestock, *A Reflective Higher-Order Calculus*, 2005.
- R. Milner, J. Parrow and D. Walker, *A Calculus of Mobile Processes*, 1992.
- D. Sangiorgi, *π-Calculus, Internal Mobility, and Agent-Passing Calculi*, 1996.
- V. Zamfir, *CBC Casper*, 2017.
- J. Gray and A. Reuter, *Transaction Processing: Concepts and Techniques*, 1992.
- C. Newcombe et al., *How Amazon Web Services Uses Formal Methods*, CACM 58(4), 2015.
- Kaizen: *Building a Performant Blockchain System Verified for Consensus and Integrity*, FMCAD 2019.
- L. de Moura and S. Ullrich, *The Lean 4 Theorem Prover and Programming Language*, 2021.
- The Coq development team, *The Coq Proof Assistant*.
