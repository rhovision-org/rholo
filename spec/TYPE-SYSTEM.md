# Type-system specification for the RNodeRust port (ρ-calculus → Calculus of Constructions)

The **ρ-calculus core** (the grammar with its two sorts, the structural operations, and the
refinements) is defined in [`RHO-CALCULUS.md`](RHO-CALCULUS.md); this document is the *type
discipline* of the Rust port's own code over that core. It is guided by
machine-checked Lean 4 proofs (in [`Rchain/Rho.lean`](Rchain/Rho.lean) and
[`Rchain/Ty.lean`](Rchain/Ty.lean)) that embed the ρ-calculus as the base sort of a Calculus of
Constructions (Lean's CIC) and prove the *fundamentals* below. It is **not** a behavior change and
does not pre-empt Laws 1–29 in [`INVENTORY.md`](INVENTORY.md); it hardens the port against silent
partiality.

---

## Part I — The type system

### 1.1 The base sort: the ρ-calculus

The node executes the **reflective higher-order ρ-calculus** (Meredith & Radestock 2005). Its single
grammar makes a *name* a quoted process (`@Proc`) and lets a *process* dereference a name (`*Name`):

```
Name = @Proc     Proc = *Name | Proc|Proc | !Proc | for(…) { Proc } | new … in Proc | match …
```

The flat `Par` ADT ([`Rchain/Par.lean`](Rchain/Par.lean)) **erases** the quote/eval distinction: a
`Par` in name position *is* a name. `Par` is a flat record of 8 *repeated* fields
(`sends`/`receives`/`news`/`exprs`/`matches`/`unforgeables`/`bundles`/`connectives`), each kept sorted
by the canonical order of Law 1. The reflective core is therefore **recovered in the type layer**,
not by extra `Par` constructors.

### 1.2 The two syntactic sorts

`PSort` ([`Rchain/Ty.lean`](Rchain/Ty.lean)) is the one genuine rholang type distinction:

```lean
inductive PSort where | proc | name
```

- `name` — a term usable in *name* position (a pure name: `Nil`, ground/expressions, bundles,
  unforgeables, connectives);
- `proc` — a term usable in *process* position (anything with a top-level send/receive/new/match).

The structural classification is `isPureName : Par → Bool` (a `Par` with empty
`sends`/`receives`/`news`/`matches`), giving `classify : Par → PSort`.

### 1.3 The de Bruijn context and the typing judgment

Binders use de Bruijn **levels** (`Var.bound`/`Var.free`/`Var.wildcard`,
[`Rchain/Syntax.lean`](Rchain/Syntax.lean)). A context is `Ctx := List PSort` (the sort of each level
in scope), and `varSort Γ v : Option PSort` classifies a variable occurrence:

```lean
def varSort : Ctx → Var → Option PSort
  | Γ, .bound l => Γ.get? l
  | _, .free _  => none
  | _, .wildcard => none
```

The typing judgment has two halves:

- **variable level** — `HasVarSort Γ v s := varSort Γ v = some s`;
- **term level** — `HasSort t s := classify t = s` (the unique structural process/name sort).

`HasVarSort` and `HasSort` are both **functional** and **decidable** (Fundamental 1).

### 1.4 Well-formedness refinements

Three refinements make the interpreter's partiality impossible:

- **`Closed p`** (Law 6) — no free variables. Decidable via the `closed*` family of `Bool` functions,
  and preserved by composition, structural congruence, and canonicalization (Part II).
- **`WellScoped Γ t`** — every bound level of `t` is within `Γ` (the variable half of the judgment,
  enforced by `HasVarSort`).
- **`linear`** (Law 5) — a pattern binds each free variable at most once. It is `Rchain/Match.lean`'s
  `linear` (no repeated level in `freeLevelsOfPar`), and what the *port* enforces is its **normalizer**
  (`normalizer.rs`, `UnexpectedReuseOfNameContextFree`), not its matcher: the matcher refuses a
  twice-bound pattern only on the aggregation path. The `BindsAtMostOnce` axiom this bullet used to name
  was **false as written** (AUDIT C26) and is gone.

### 1.5 Substitution and reduction (minimal)

- **`Subst := Var → Par`**; `subst σ p` is the *minimal* simultaneous substitution: it rewrites free
  `evar (free _)` occurrences in the top-level `exprs` field to `(σ v).exprs` and leaves the process
  constructors (`sends`/`receives`/`news`/`matches`) untouched — visibly sort-preserving. Deep
  capture-avoiding de Bruijn substitution is Coq's Autosubst obligation (`AGENTS.md`).
- **`Reduce (⟶)`** ([`Rchain/Rho.lean`](Rchain/Rho.lean)) — the COMM redex contracts to the receive
  body, and reduction is a congruence under `|`. Replication (`!`/`!!`) and `new` freshness are
  stated as Coq obligations; the redex-contraction fact is all the closedness-preservation proof
  needs.

### 1.6 The totality invariant

The node's own code admits **no silent partiality**: every partial operation is either proven total on
a refinement, or returns `Option`/`Except` at a declared boundary. The Lean spelling is

```lean
def TotalOn (f : Par → Par) : Prop := ∀ p, Closed p → Closed (f p)
```

(see Fundamental 6).

**What the gate can and cannot certify — measured 2026-09-26 (AUDIT C98).** §1.6 is enforced by
`tools/audit-type-system.sh`, and until that date its scope was narrower than the sentence above
reads: the hard classes were `panic`/`unsafe`/`silent`/`escape`, and `cast`/`lax`/`get` were printed
without being compared to anything — so **variable indexing, slice ranges and division had no class at
all**, and a green run was evidence about four classes being read as evidence about totality. The
classes now include `index` (variable indexing and slice ranges), `div`, and `overflow` (unguarded
arithmetic, scoped to the refinement files, where an unchecked operation is a refinement leaving its
own domain rather than a design choice). The counted classes are **reported, not enforced**: from
2026-09-27 the ratchet stopped failing the build, and on 2026-10-09 its baseline
(`tools/type-system-baseline.tsv`) was **deleted** — it had drifted 128 sites below what the gate
measures, nothing read it for a verdict, and its only effect was to print a comparison against a
number that was wrong (AUDIT **C255**, pass §80). The run now prints each class's measured count, and
says what that print does and does not prove. Two limits are worth stating rather than implying: a counted class is a **census, not a
judgement** (it says a site arrived, not that it is wrong — the `EDiv`/`EMod` arms it flagged on its
first run are guarded one line above), and the unscoped overflow question belongs to
`clippy::arithmetic_side_effects`, not to a grep. `#print axioms` on the Lean side is the other half of
this claim and is checked by `tools/check-lean-conformance.sh`.

### 1.7 Refinement types are the security system (no type escape)

The port's own Rust types carry the refinements of §1.6 **structurally**. A refinement type `R` over
`T` is the sigma type `{ t : T | P t }` — the invariant `P` is *part of the type* and travels with the
value through the whole domain.

- **Construction** — the only ways to obtain an `R` are a *validated* constructor (`TryFrom<T>`, at a
  boundary) or a *total* constructor on an already-valid input (`R::new`/`From`).
- **Discharge** — exactly one: `From<R> for T`, an explicit, named, one-way conversion, used *only* at
  a declared boundary (prost/wire encode, FFI, external API).
- **No type escape** — a refinement newtype must **not** implement `Deref` or expose a public
  `.get()`. Those silently drop `P` mid-domain and re-introduce the exact silent-cast bug the
  refinement exists to prevent; they are the Rust analogue of projecting `.1` from `{ t // P t }`
  without the proof.
- **Domain arithmetic** uses the newtype's own `Add`/`Sub`/`Ord`/`Eq` impls that preserve `P`; where a
  result may leave the invariant (e.g. a height *difference*), the operator's output is the raw
  **signed** type, so the signedness is again visible in the type.

`models::decimal::Decimal` **was the AST's refinement-carrying scalar and is retired** (issue #527,
2026-10-31): its private coefficient and scale, the four canonicalising constructors, and the
`Result`-returning arithmetic that made `1d / 3d` an explicit `InexactDivision` are archived in
`models/src/decimal.rs` — commented, not compiled. What the refinement could not establish is the
reason it went: it guaranteed *representability*, not the value algebra, and the algebra it did have
was a fixed-point one isomorphic to a scale-38 integer. The record, with what a future fractional
type would have to do differently (model and corpus first, a versioned activation, a rational rather
than a fixed-point value): `docs/src/formal/decimal-removed.md`.

Concrete newtypes live in [`../shared/src/refined.rs`](../shared/src/refined.rs) (`Port`, `Hash32`,
`BlockHeight`, `SeqNum`, `WireLen`, `NonNegI64`; `ByteLen`/`ShortLen` reserved for 1c); domain-specific
serialized refinements (`SerializedNode`, `SerializedRandom`) live with their deserializers. The Lean
spelling is `def Refined α P := { a : α // P a }` with `totalOn_lifts_to_refined`
([`Rchain/Ty.lean`](Rchain/Ty.lean)).

---

## Part II — The fundamentals (proven in Lean)

Each theorem is named and `sorry`-free; `#print axioms` on `Rchain.Rho`/`Rchain.Ty` reports only the
core axioms `propext`, `Classical.choice`, `Quot.sound` (no residual custom axioms — those live in
`Rchain.Sort`'s comparator laws, which `Ty.lean` does **not** import; the register's law 1b row carries
the current count, and this sentence used to carry a stale one).

### F1. Sort classification is functional and decidable

A term has a unique sort, and the judgment is runnable as a checker.

| Lean name | Statement |
|---|---|
| `Rchain.HasSort_functional` | `HasSort t s → HasSort t s' → s = s'` |
| `Rchain.HasSort_decidable` | `Decidable (HasSort t s)` |
| `Rchain.hasVarSort_functional` | `HasVarSort Γ v s → HasVarSort Γ v s' → s = s'` |
| `Rchain.hasVarSort_decidable` | `Decidable (HasVarSort Γ v s)` |

### F2. Structural congruence is an equivalence and a congruence

`≡` (par order, `| Nil`, associativity, congruence) is reflexive/symmetric/transitive and respected by
every constructor.

| Lean name | Statement |
|---|---|
| `Rchain.strCong_equivalence` | `Equivalence StrCong` |
| `Rchain.strCong_comm` / `_assoc` / `_ident` / `_nil_left` | the `≡` laws |

### F3. Substitution preserves sort

Well-typedness is stable under (minimal) substitution — the type-side of Law 3.

| Lean name | Statement |
|---|---|
| `Rchain.subst_classify` | `classify (subst σ p) = classify p` |
| `Rchain.subst_preserves_sort` | `HasSort t s → HasSort (subst σ t) s` |

### F4. Reduction preserves sort and closedness

COMM never introduces free variables or an ill-sorted term — the type-side of Laws 4 & 6.

| Lean name | Statement |
|---|---|
| `Rchain.Reduce` (inductive) | minimal `⟶`: `comm` + `parLeft` + `parRight` |
| `Rchain.reduce_closed` | `Reduce p p' → Closed p → Closed p'` |
| `Rchain.Closed_receivePar_iff` | `Closed (receivePar c b) ↔ Closed c ∧ Closed b` |

*(The `proc`-sort half is stated: a closed `proc` reduces to a closed term that is still well-sorted;
a COMM body may be a `name`, which `HasSort` classifies accordingly.)*

### F5. Canonicalization commutes with typing

`sortList`/`≡`/`parMerge` preserve `Closed` and the sort classification — links Law 1 to the type
layer.

| Lean name | Statement |
|---|---|
| `Rchain.sortList_mem_pred` | `(∀ x ∈ l, P x) → (∀ x ∈ sortList C l, P x)` (instantiate `P := Closed`) |
| `Rchain.strCong_closed` | `StrCong p q → Closed p → Closed q` |
| `Rchain.Closed_parMerge_iff` | `Closed (parMerge p q) ↔ Closed p ∧ Closed q` |

### F6. Totality (effect) soundness

A `Total` operation composed from `Total` parts is `Total` — the formal "no `.unwrap()`" guarantee.

| Lean name | Statement |
|---|---|
| `Rchain.TotalOn` | `TotalOn f := ∀ p, Closed p → Closed (f p)` |
| `Rchain.TotalOn_id` | `TotalOn id` |
| `Rchain.TotalOn_comp` | `TotalOn f → TotalOn g → TotalOn (g ∘ f)` |

---

## Part III — The vertical map and the partiality catalogue

### 3.1 Vertical map (top → low)

| Layer | Crate(s) | Type-of-truth | Partiality boundary |
|---|---|---|---|
| Rholang AST | `models` | `Rchain.Par` (`Par`/`Expr`/…), `HasSort`, `Closed` | protobuf decode → `Result` |
| Interpreter | (rholang, later) | `subst`, `Reduce`, `TotalOn` | reduction is `TotalOn` on `Closed` |
| Storage | `block-storage`, `rspace` | content-addressed trie (Law 10) | `Map` lookup → `Option`/`Except` |
| Crypto | `crypto` | Blake2b/Curve25519/secp256k1 (**axiom**, Law 19) | fixed-width coercion → `TryFrom` |
| Wire | `comm`, `shared` | `Packet`/`Protocol` (protobuf) | decode/optional fields → `Except` |

### 3.2 Partiality catalogue — **historical** (the sites below were production panic sources)

**Read this table as the record of a sweep, not as a list of current sites.** It was written in the
present tense ("each site below *is* a production panic source") and then went stale in the worst
direction: the sites were fixed, and the table kept claiming they existed. The live answer is the
gate — `tools/audit-type-system.sh` reports zero hard violations (`panic`/`unsafe`/`silent`/`escape`)
plus a counted baseline for `index`/`div`/`overflow`/`cast`/`lax`/`get` that may only move by commit
(§1.6, C98), which is the only statement about the tree that anything re-checks; this table says what
the sweep found and how each class was typed, and a reader looking for *current* partiality should run
the gate rather than read it. (The tense was the defect, not the content: the same information as a record is
what makes the remediation auditable.)

**And what that gate cannot see, said here rather than left for the next reader to assume: `dead-code`
is suppressed workspace-wide.** `-A dead-code` is the first item in CI's `CLIPPY_DEBT` list
(`.github/workflows/ci.yml:29-68` — the declaration and its thirty-nine `-A` items; CI's own invocation is
`:90`), and the fields of a configuration surface are typically `pub` in the
library target as well — so **a config surface, a field, an enum variant or a helper that nothing
consumes is invisible to the compiler here, by construction**. That is not hypothetical: the
`metrics { prometheus, influxdb, influxdb-udp, zipkin, sigar }` block was parsed and never consulted, and
no lint could have said so — it took the §6 sweep, not CI, to find it (AUDIT §6, since refused at
startup). **So a green CI says nothing about whether a knob is wired**: the coverage for this class is
the §6 register and its sweep, and a new configuration surface should be read as unverified by the gate
until something consumes it. (The same discipline as this file's own rule for the partiality catalogue —
the gate is the live answer for what it scans, and every claim about what it does not scan has to be
written down, or a green light reads as a statement about everything.)

Each entry was a **production** panic source (test-only `assert!`/`assert_eq!`/`unwrap()` in
round-trip tests were excluded). The typed fix is either a proven-total refinement (per Part I) or an
`Option`/`Except` at a declared boundary.

**The line numbers are as of the sweep and are deliberately not maintained.** They are not citations to
follow: most of the code they name has since been rewritten into its typed form, so a number here may
resolve to the *fixed* site, to a renamed function, or to nothing. Re-pointing them at today's code
would be the worse repair — it would make a record of a defect read as a list of current sites, which
is the exact failure the paragraph above describes. The tree is the authority for where those functions
are now, and the gate is the authority for what is partial in it.

#### `models`
| Site | Partiality | Typed fix |
|---|---|---|
| `models/build.rs:13` | protobuf codegen `.expect` | build-time `?` (return `Result`) |

#### `block-storage`
| Site | Partiality | Typed fix |
|---|---|---|
| `block_store.rs:26` | `decompress_size_prepended` `.expect` | `Result` (decompression boundary) |
| `dag/message_map.rs:14` | `get(id).cloned().expect("message not found")` | `Option`/`Except` (content-addressed lookup) |
| `dag/finalizer.rs:52,166` | `get(id)`, `.last()` `.expect` | `Except` (DAG invariant, or prove non-empty) |
| `dag/message_state.rs:104,118` | `expect("empty latest messages")` | `Except` (fringe invariant) |

#### `crypto`
| Site | Partiality | Typed fix |
|---|---|---|
| `encryption/curve25519.rs:57` | `try_into().expect("32-byte public key")` | `TryFrom<&[u8]>` (axiom boundary) |
| `hash/blake2b512_block.rs:171,206,208,209` | `u64::from_le_bytes(…try_into().unwrap())` | `TryFrom<[u8; 8]>` (fixed-width, provable) |
| `hash/blake2b512_random.rs:99,101,252` | `try_into().unwrap()`, `.pop().unwrap()` | `TryFrom` / `Option` |
| `hash/blake2b256_hash.rs:19,25` | `try_into().unwrap()` | `TryFrom<[u8; LENGTH]>` (provable) |
| `signatures/secp256k1.rs:46,57` | `from_slice(…).expect("valid secret key")` | `Result` (key-material validation) |
| `signatures/secp256k1_eth.rs:25` | `sign_bytes(…).expect("valid secret key")` | `Result` |
| `signatures/ed25519.rs:19,25` | `try_into().expect("32-byte secret key")` | `TryFrom` |

#### `shared`
| Site | Partiality | Typed fix |
|---|---|---|
| `base16.rs:21` | `parse_hex_padded(…).expect("filtered digits…")` | `Except` (or prove `filter` invariant) |
| `serialize.rs:28` | `try_into().unwrap()` | `TryFrom` |
| `typed_store.rs:64,100,101` | codec `.expect("decode …")` | `Result` (codec boundary) |

#### `comm`
| Site | Partiality | Typed fix |
|---|---|---|
| `transport/stream_handler.rs:81` | `sender.as_ref().expect("chunk header sender")` | `Except` (protobuf optional field) |
| `transport/grpc_transport_client.rs:66,70` | URI/DNS-name `.expect` | `Result` (endpoint parsing) |
| `rp/protocol_helper.rs:30` | `header.as_ref().expect("header").sender.as_ref().expect("sender")` | `Except` |
| `discovery/peer_table.rs:100,118,137,144,161,173,188` | `lock().unwrap()` (7 sites) | poison-aware error (`PoisonError`) |

#### `rspace`
| Site | Partiality | Typed fix |
|---|---|---|
| `serializers/scodec_serialize.rs:222,236,238,372` | `decode(…).expect("decode …")` | `Result` (codec boundary) |
| `concurrent/multi_lock.rs:100` | `h.await.unwrap()` | poison-aware error |
| `history/radix_tree.rs:135,140,155,161,172,181,202,213` | `lock().unwrap()`, `.expect("cached key…")` | poison-aware / `Option` |
| `history/radix_tree.rs:470` | `.head_option().expect("prefix must be non-empty")` | prove non-empty, or `Except` |
| `history/instances/radix_history.rs:80` | `panic!("history commit failed")` | `Result` (storage commit) |
| `history/instances/rspace_history_reader_impl.rs:78,86,94` | `panic!("unexpected leaf …")` | `Result` (sum-type invariant) |

> **Completeness note:** the sweep is done. Re-running the grep over the workspace (excluding
> `#[cfg(test)]` modules, `build.rs`, and the parser's `self.expect(Tok)` method) leaves zero
> production `.unwrap()`/`.expect(`/`panic!`/`unreachable!` sites, except the two deliberately-unsafe
> `getUnsafe` helpers in `sdk/src/primitive.rs` (`MapOps::get_unsafe` / `TryOps::get_unsafe`), which
> are the explicit Scala `getUnsafe` escape hatch (panic by design, not silent partiality). The
> storage-layer fallibility (`KeyValueStore`/`KeyValueTypedStore` → `Result`) is part of this pass.
>
> **Machine gate.** `tools/audit-type-system.sh` is the authoritative, re-runnable gate: it strips
> `#[cfg(test)]` blocks (brace-depth aware), then fails on production `.unwrap()`/`.expect(`/`panic!`/
> `unreachable!`/`todo!`/`unimplemented!` (whitelisting `sdk/src/primitive.rs` `getUnsafe`),
> `unsafe {`, silent defaulting of a fallible numeric conversion (`try_into()…unwrap[_or]`,
> `try_from(…)…unwrap_or`, `parse(…)…unwrap_or`), and — the `escape` class — a refinement newtype
> surrendering its invariant (`impl … Deref … for`, or a public tuple field) in the files that hold
> the refinements. That last class is what makes §1.7's "no type escape" rule a *check* rather than a
> promise: it was stated here and verified by nothing until 2026-09-24, and the tree satisfies it
> (no `Deref` on any refinement, every refinement field private), so it is a ratchet. Its
> `cast`/`get` classes are candidate finders. The gate is green (`panic`/`unsafe`/`silent`/`escape`
> clean). The full adversarial-audit findings — the fixed type-system violations, the *faithful*
> casts (Scala `Int`/`Long`/`Byte` fixed-width ports that must **not** be "fixed"), the ρ-calculus
> mirroring notes, the red-team register, and the Scala-deviation register — are recorded in
> [`AUDIT.md`](AUDIT.md) and the pass record [`audit/passes.md`](audit/passes.md).

## Consensus and settlement as typed state (Laws 133, 126)

Issue #803's consensus decision adds two typed boundaries that the CoC/Lean models and the Rust
kernel share:

- **Merge progress (`Rchain.MergeProgress`, `Rchain.Typed.Merge`, `shared/src/typed/merge.rs`).**
  A finalising layer is a finite set of chain records; `resolve_layer` is a total function returning
  kept chains and a rejection ledger whose entries carry non-empty reasons, so a dropped deploy is
  never silent. The phase-indexed Lean machine has `open → resolved → published` phases; only a
  machine-local fault event can halt, with a named reason, and there is no consensus-refusal phase.
  The progress layer states local enabledness (`next_block_exists`, `a_valid_view_is_not_stuck`) over
  a `Progress.System`; fairness and delivery remain named hypotheses (Law 51).
- **Settlement (`Rchain.DeploySettlement`, `shared/src/typed/settlement.rs`).** The stage is a
  function of execution, inclusion finality and a rejection observation
  (`none`/`unfinalized`/`finalized`), total over seven stages. `finalizedRejected` is the
  non-confirming rejection stage; `settlementConfirmed` is true exactly at `finalizedSuccess`. The
  same table is the emitted `typed` corpus and the HTTP route's pure decision, so a finalized but
  rejected deploy cannot report settlement.

**The typed kernel.** The models above share one kernel in `spec/Rchain/Typed/`: `State.lean` (the
common phase-indexed state family, phase-indexed events, a total reducer and an `Outcome` whose
non-advancing branches name a reason), the three Law 132 slices `Consensus.lean`, `Messaging.lean`
and `Node.lean`, `Merge.lean` (Law 133's typed merge state) and `Law.lean` / `Corpus.lean` (the
register statements and the emitted corpus). The Rust counterparts live under `shared/src/typed/`
(`merge.rs`, `settlement.rs`, `node.rs`, `stream.rs`), each with its Kani harnesses.

---

## Verification

- `cd spec && lake build` — green (includes `Rchain.Sort`, `Rchain.Rho`, `Rchain.Ty`).
- `#print axioms Rchain.Rho` / `#print axioms Rchain.Ty` — only `propext`, `Classical.choice`,
  `Quot.sound`; **0 `sorry`** and **0 residual axioms** in `Rho.lean`/`Ty.lean`.
- `Ty.lean` imports only `Par`/`Cmp`/`Rho` (not `Sort`), so it is independent of the element-comparator
  laws in `Rchain/Sort.lean` (law 1b — the register's row carries how many of them are still axioms).
- Each of the six fundamentals has a named theorem (Part II), with no uncited theorem and no
  uncitable claim.

## Out of scope (this pass)

- **No Rust code changes** — Part III is the catalogue; refactoring `crates/` is a follow-on.
- **No self-hosting CoC** — embedded in Lean, not a bespoke type theory as data.
- **No discharge of the element-comparator `Sort.lean` laws** — the type system is independent of Law 1's
  total-order bundle.
