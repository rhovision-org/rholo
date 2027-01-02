# Contribution and interop policy

**Status:** explanatory. The binding rules are in [`AGENTS.md`](../../../AGENTS.md) under
*Contribution and interop policy — binding rules*; the precedence order is in
[`AGENTS.md` § Precedence](../../../AGENTS.md#precedence). This page is the worked version for humans
and agents.

## The one sentence

A change should be the **smallest slice that makes the exposed surface correct and feasible for a
named consumer** — not the largest slice that removes every possible friction for every possible
developer.

That is the repository's Pareto rule. It is not a preference for doing less; it is a rule about what
the node is obligated to maintain. Every added kind, state field, wire form, accessor or formal
layer is a promise someone must keep, in consensus code, for as long as the chain runs.

## The oracle, and how a law becomes law

"The oracle" names a concrete artefact and a concrete process, not a preference.

**What it is.** The law register: the hand-edited rows in `spec/Rchain/Laws/Chunk*.lean`, emitted to
[`spec/LAWS.md`](../../../spec/LAWS.md) and [`spec/laws.tsv`](../../../spec/laws.tsv), together with
the ρ→CoC type discipline in [`spec/TYPE-SYSTEM.md`](../../../spec/TYPE-SYSTEM.md). The status words
and the per-law reading are in [the laws reading](../formal/laws.md); the method is
[Paper A](../methodology/law-first-port.md).

**What it is not.** It is not the archived Scala implementation, and it is not Agoric's model. The
Scala tree is a source of test vectors; a foreign model is an input to interop. Where the repository
text and the register disagree, the register is right.

**How a law becomes law.** The same path for every row:

1. state the invariant — a Lean proposition where the row is formalized, prose where it is not;
2. for a formalized row, give it a mutant and a falsifier that can fail it;
3. enter it as a register row with a status and whatever declarations and witnesses the row claims;
4. run the register gate — `lake build Rchain.LawsMain` and the emission check;
5. where the row claims a tie to the node, name the executable Rust witness that the witness gate runs.

Changing how a law is stated — a new class, a second formalization, a different home — changes the
oracle. That is a decision, and it is decided before it is implemented.

## The four-question test

Ask these in order. The first **no** stops the slice.

1. **Is it a defect in a surface we already publish?** Does it correct a false, ambiguous or
   missing behaviour in an existing kind, operation, reply shape, law or documented claim? If not, it
   is an extension, not a fix.
2. **Does it change only that surface's semantics?** No new asset kind, state field, wire form,
   accessor family or authority domain? If it adds one, it is an architecture decision, not a bug
   fix.
3. **Is the consumer named, and is the gain real over what already exists?** A concrete client, a
   concrete use, a concrete before/after. If the answer is "a developer might want it" or "Agoric has
   it", it is speculative.
4. **Can the existing shapes carry it with a documented translation?** If yes, that is the default
   implementation. If no, it is a new-type proposal, and the exception process below applies.

A normal, welcome PR answers yes to all four. A **yes** to 1 and **no** to 2 is not a bigger bug fix;
it is a different decision wearing a bug fix's clothes.

## What "done" means

A change is done when the bad state it describes is no longer representable — the tree carries the
citation that forbids it — or when the outcome is a recorded decision. A green test is a snapshot,
not a close.

Three consequences for a contributor:

- **Evidence is committed, not cited.** A claimed run has a home under `spec/audit/evidence/`;
  `target/` is never evidence.
- **Close against the bar the plan named.** When the bar is not met, say so first and in one word;
  no "yes but no".
- **Re-run a commit's green.** A green result is a claim about the tree it ran on; before repeating
  a verification claim, run the check against the tree as it stands.

The method is [Paper A §3.4](../methodology/law-first-port.md#34-close-by-construction),
[Paper A §3.7](../methodology/law-first-port.md#37-evidence-is-committed-not-cited), and
[Paper B §3.2–3.6](../methodology/agentic-assurance.md#32-done-means-no-longer-representable).

## Defect fix, or architecture change?

Both can be legitimate. They are not the same PR.

A **defect fix** changes the behaviour of an already-stated law so that it matches the law and the
published surface. It can strengthen a proof or correct an arm; it normally amends the register row
in place.

An **architecture change** changes how the law is stated: a generic class, a second formalization, a
different home for the same invariant. It may be the right long-term move, but it is a decision about
the oracle, not a larger defect fix.

The ERTP set slice (#753) is the first kind: it amended Law 129 in place and changed only the set
arm's semantics. A generic `AmountMath` class is the second kind: it changes where and how the law
lives. That is why it needs a decision proposal, not a review cycle on a red draft.

## FFI surfaces are bounded

An FFI surface is any published boundary to a foreign system: Agoric ERTP, OCapN, quantum-os, or
something else. The rule is the same for all of them. The surface is an **adapter, not an embassy**:
it translates the subset it publishes; it does not adopt the foreign system's whole law, and it does
not become an open-ended obligation to serve that system's feature set.

A bounded surface has, in the repository:

- a documented **subset** — the kinds, operations and reply shapes it actually supports;
- a documented **wire/state form** — how the subset is encoded, and where it lives;
- explicit **non-claims** — what does not cross, what is not stored, what is refused by name;
- an **executable subset** — tests that make the documented behaviour fail when it changes;
- an **owner** and a next action for the remaining gaps.

It does not have:

- a promise that every feature of the foreign implementation will eventually be served;
- a new consensus state field for every foreign request;
- "compatibility" as an open-ended obligation on the release;
- a second formalization of an existing law, purely to mirror the foreign abstraction.

The last point is the one that matters most for rholo. The law register is the oracle. A foreign
implementation's typeclass, helper library or test corpus is an **input** to interop, not a new home
for the oracle. How the current surfaces map onto the node — CapTP/OCapN, Agoric JavaScript via
js2rho, f1r3lang, Tolang, and the Rholang-family chain ASI:Chain with its F1R3FLY shards — is
[Part IX — Interoperability](../interop/README.md), whose
[principles](../interop/principles.md) are the explanation of this section.

## New types are the exception, not the method

A "new type" here includes any of:

- a new Lean/Coq class, typeclass or abstraction layer in `spec/`;
- a new asset kind, state leaf or state field;
- a new wire form;
- a new accessor family on an existing object.

The default answer is **no**. The normal way to satisfy an interop request is an existing shape plus
a documented translation. The proposal carries the burden of showing why an existing shape cannot
carry the gain.

When a new type is genuinely needed:

- it starts with a decision record, or an issue that becomes one — not a pull request;
- it names the consumer and the bounded domain;
- it states the non-claims;
- it preserves the register as the one home, or argues explicitly why a second home is required;
- it lands as a green PR after the decision, not as a red draft before it.

### The Agoric exception

Agoric and rholo share a long legacy and a history of co-development. An exception to the "no new
types for FFI" rule may be granted for Dan Connolly and Agoric where the case is made. The exception
is:

- **explicit and recorded**, per decision, not inferred from the history;
- **bounded exactly like any other surface** — subset, wire/state form, non-claims, tests, owner;
- **not a precedent** for OCapN, quantum-os, or any other foreign surface;
- **still subject to the spec, the register, the gates and the non-claims.**

The rule stays the rule. The exception is a door, not a hole in the wall.

## What a proposal must contain

A decision proposal — whether an issue or a decision record — answers:

1. **Consumer and use.** Who needs this, and for what concrete task?
2. **Gain over what exists.** What exactly is missing after the current surface? Give a before/after
   or a failed use case, not a preference.
3. **Surface and semantics.** Which existing kind, op, reply or document changes? What are the new
   behaviours, including refusal strings and reply shapes?
4. **Type impact.** Does it add a type, kind, wire form, state field or accessor? If yes, why can no
   existing shape carry the gain?
5. **Bounded domain and non-claims.** What is explicitly in, and what is explicitly out?
6. **Law/register impact.** Name the row. In-place amendment, or a second home? Why?
7. **Evidence plan.** Which tests, which gates, and what a green result will look like.
8. **Owner and next action.** Who is doing the work, and what happens next?

A proposal with no consumer is a wish. A proposal with no non-claims is a warranty.

## What a PR must contain

A PR is an **answer**, not a question. It should be usable as the record of a decision already made.

- one concern;
- the four-question test answered in the body;
- the surface and the before/after behaviour;
- the non-claims;
- the law/register impact, with an in-place amendment preferred;
- the evidence: targeted tests, the gates that ran, and a green CI result;
- the named bar and the verdict against it;
- evidence committed to the tree, not under `target/`;
- one close-out per PR; split only when the parts can never conflict;
- no red-by-design test used as an argument;
- stacked branches retargeted before the base merges;
- no roadmap or speculative design in the PR description — that belongs in `~/.claude/plans/` or a
  decision record;
- not a design memo. If the artifact is asking a question, the vehicle is an issue or a decision
  record.

The repository's PR template (`.github/PULL_REQUEST_TEMPLATE.md`) asks for these fields.

## What the gates do not prove

A green gate is a boundary, not a blank cheque:

- A law is not a release claim. A proof over the model does not close an arm.
- A local run is not a public arm. A local pass is a mechanism check.
- A record pins bytes, not execution. `execution_proven` is false: the record says the bytes are the
  bytes, not that the campaign ran.
- An authored test is not coverage. A test that was never observed to fail is not a negative control.

The boundaries are collected in [Paper D §9.5](../methodology/rho-calculus-machine.md#95-what-the-gate-does-not-prove);
the release-claim method is
[Paper C §3.4](../methodology/release-claims.md#34-the-record-provenance-pinned-execution-not-proven).

## If you disagree

Disagreement is welcome; the vehicle matters.

- If a PR can become mergeable, ask for changes. Say what would make it acceptable.
- If the artifact is a design memo or decision proposal, ask for it to be converted to an issue or
  decision record. If it is closed, that is a statement about the vehicle, not a ban on the idea.
- If you are the reviewer or agent: request changes for the first case; close the second with a
  reason and a pointer to the decision path. Do not let a red draft sit as an implicit decision.
- If you are asking "why not?", answer the four questions and the proposal fields. The default is no
  new type, no second home, no new surface; the proposal has to show why an existing shape cannot
  carry the gain. The maintainer is not required to justify the default.

A "why not" that contains no failed existing shape is a preference, not a proposal.

## Examples

**Welcome: the set fix (#753).** It corrected a false claim in an already-published surface (set
`add` was plain union, which is not Agoric's set algebra); it changed only that surface's semantics;
it added no kind, state field, wire form or accessor; it amended Law 129 in place; and it landed
green. That is the shape to copy.

**Not a PR: a design memo with red gates.** A branch that adds a second formalization, a new corpus
layer and deliberately failing tests is asking a question. Questions belong in an issue or a decision
record; a PR is an answer.

**Not a PR: parity as a goal.** "Agoric has X, so rholo should have X" is not a specification. It
becomes one only when a named consumer needs X for the published subset, the domain is bounded, and
the existing shapes are shown not to carry it.

## Anti-patterns

- Growing the slice to cover hypothetical developers.
- A second home for a law.
- A new state field added to avoid writing a translation.
- A red test as an argument.
- A draft PR as a decision vehicle.
- An unbounded compatibility promise.
- "It is just like Agoric" as a specification.

## See also

- [`AGENTS.md`](../../../AGENTS.md) — the binding rules and the rest of the repository's discipline.
- [Methodology: the papers and how to use them](../methodology/README.md) — the index and entry points.
- [Paper A — the law-first port](../methodology/law-first-port.md) — why the register, not the
  Scala code, is the oracle.
- [Paper B — auditable development by AI agents](../methodology/agentic-assurance.md) — why claims
  have one home and a machine that reads it.
- [Paper C — release claims](../methodology/release-claims.md) — how a release reading is derived
  from committed evidence.
- [Paper D — the Rho Calculus Machine](../methodology/rho-calculus-machine.md) — what the proofs and
  the gate do and do not establish.
- [The laws reading](../formal/laws.md) — the status words and the per-law reading.
- [Decision record: ERTP interop (#735)](decision-record-735.md) — the set fix, the nat boundary,
  the declined generic layer, and the label-domain non-claim.
- [Decision record: ERTP issuer ledgers in Rholang (#758)](decision-record-758.md) — the parcel
  model, issuer capacity, REV bearer settlement, and the conformance tie.
- [The laws → Rust code](laws-to-rust.md) — how a law's Rust witness is named and run.
