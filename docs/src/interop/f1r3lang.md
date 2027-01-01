# F1R3FLY's f1r3lang to Rholang

[f1r3lang](https://f1r3lang.ai/) is the concurrent language of F1R3FLY's execution layer
(`F1R3FLY-io/f1r3node-rust`). It extends the Rholang core — sends, linear, persistent and peek
receipts, joins, contracts, `new`, `let`, `if`, `match`, bundles, `!?` — with Boolean `where` guards,
channels typed by a declared `Theory` with terms and `${}` holes, conditions on what a term can do
next (`x matches cond`, `<|K|> cond`), and cost membranes `{% P %}[s]`.

This page is the translation view: what an f1r3lang program becomes on rholo, what is refused, and
the two recorded facts about the F1R3FLY side that bound any claim. The translating tool is
`f1r3lang2rho` in [rhovision-org/js2rho](https://github.com/rhovision-org/js2rho), whose
[`docs/f1r3lang.md`](https://github.com/rhovision-org/js2rho/blob/claude/f1r3lang/docs/f1r3lang.md)
is the authority for the feature-by-feature mapping (it arrived in js2rho PR #30, open at the time of
writing; check it for the current branch state).

## What the source is

F1R3FLY's own `status.json` (dated 2026-12-21) describes f1r3lang as "rholang 1.4", code name MeTTaIL,
on `f1r3node-rust` branch `f1r3lang-ca/integration`, a "hand-off candidate; not a release; not merged
to ca-canary; every node of a shard is built from one commit, from a fresh genesis". Its capability
list says what runs on that branch and with which limits (types and theories, Boolean `where` guards,
`where` conditions of the generated logic, cost membranes on the cost-accounted line), and what is
design only (equations interpreted, graded where clauses, quantale containers, a standalone runtime).

So f1r3lang is a **source language with a moving implementation**. Nothing in this repository treats
its feature set as Rholang's.

## What becomes of each feature

From `js2rho`'s `docs/f1r3lang.md` (the translator there is `f1r3lang2rho`; a program is translated or
refused, and a refusal names the line and the construct):

| f1r3lang | On rholo |
|---|---|
| sends, receives, joins, contracts, `new`, `let`, `if`, `match`, bundles, `!?` | the same Rholang |
| `123n` | `BigInt(123)` |
| `where x == v`, `v` a literal or known before the receive | a pattern: `@{x /\ v}` |
| any other Boolean `where` on a receive or join | a **guarded-channel protocol**: messages on a guarded channel get an id (`f1r3_put`), a guarded receive tests a copy without taking it, and when the test holds it takes exactly that message by its id in one Rholang join. Channels with no guarded receive are untouched |
| `where` on a `match` case | an `if` that goes on to the next case |
| `new s : T`, terms, `${x}` | theories compiled in by the translator; a term is a list starting with its constructor, a bound variable is `["^", n]` (so terms equal up to renaming are equal lists); the theory's sort rules 1–7 are checked; a repeated hole is an equality guard; equations are read, not applied |
| `where x matches cond`, `<\|K\|> cond` | one contract per theory, `f1r3_step_NAME`, answering every term one rewrite away; the guard holds if one satisfies `cond`. Refused on sorts that can hold a binder and on a rewrite whose left side repeats a variable |
| `{% P %}[s]`, seals on receives and guards | **refused**: rholo charges only the deployer, so a per-process cost membrane has no counterpart. `--drop-seals` leaves them out with a warning |
| `3i32`, `1.5f64`, `2r`, PathMaps, zippers, functions, token stacks | **refused**: rholo has no such values |
| `rho:ai:…` and other system channels rholo does not serve | a new name that nothing answers on, with a warning |
| `agent`, `try`, collection sorts such as `List(…)` in a theory | not translated yet |

The guarded-channel translation only works when **the channel is the program's own**: every send on
a guarded channel goes through `f1r3_put`, so the translator follows where the name goes and refuses
a guard other than an equality on a channel that has a public name (unless `--closed` says no other
program uses it), is a system channel, is handed out in a bundle, or has a computed name. A guarded
persistent receive takes a persistent send (`x!!(v)`) once, not forever.

rholo needs no change for any translated row. A refused row would need a decision record — a new
primitive, value or charge rule is an architecture change under [the policy](../contributor/contribution-policy.md),
and "f1r3lang has it" is not by itself the reason.

## The guard case, and the lineage claim

Two recorded facts bound what can be said about the relationship:

1. **The "heir to Rholang" claim is disputed.** The f1r3lang site presents f1r3lang as "the heir to
   Rholang". [f1r3lang#2](https://github.com/F1R3FLY-io/f1r3lang/issues/2) (opened 2026-12-28, open)
   asks that the comparative claim be qualified or evidenced: a claim that one language is the
   successor of another requires evidence that it is at least as semantically sound, under a
   methodology at least as strong — not merely an extension of syntax.
2. **A concrete semantic failure is recorded.**
   [f1r3node-rust#1540](https://github.com/F1R3FLY-io/f1r3node-rust/issues/1540) (open) records that,
   under F1R3FLY's legacy protocol, a receive guard that uses a variable bound outside the receive
   (`for (@lim <- @"l") { for (@r <- @"c" where r == lim) { … } }`) never holds — the process is
   silently stuck instead of reducing — while in the rho-calculus semantics the guard evaluates under
   the lifted environment and the COMM exists. The same issue records that guard semantics are
   selected by an instrumentation flag, that sealed guards on `match` cases silently never match, and
   that a method call in a guard is treated as "does not hold". F1R3FLY fixed the captured-variable
   case for its new protocol and kept the old behaviour for the old one (recorded in `f1r3node-rust`
   `docs/f1r3lang-ca/decisions/W-2.md`).

The consequence for a translator: **implement the rho-calculus semantics, not a foreign
implementation's behaviour**. `f1r3lang2rho` does what F1R3FLY's new protocol does — a guard sees the
variables bound outside its receive — and its test programs were run on both rholo and F1R3FLY's
interpreter (`f1r3node-rust` branch `f1r3lang-ca/integration` at `575e9d9`, built with
`f1r3lang-ddl`), printing the same output except that a BigInt prints `6n` there and `BigInt(6)` on
rholo. On the old protocol, the one differing point is the captured-variable guard. The check was
not run on a F1R3FLY public node.

Until the guard semantics agree and the comparative claim is evidenced, this page treats f1r3lang as
a **source language to translate from**, not as Rholang's successor. The oracle for what the emitted
Rholang means is [the law register](../formal/laws.md), not f1r3lang and not f1r3node-rust. The
reverse direction — Rholang to f1r3lang — is the identity on the shared core; anything outside that
core is not translated.

## Non-claims

- No cost-membrane semantics, no sized numbers, no PathMaps, functions or token stacks; cost
  membranes are refused, not approximated.
- Theories are compiled in by the translator; nothing is installed on chain, and
  `rho:f1r3lang:theory:install` is refused.
- No claim that f1r3lang is released, that its design-only features exist, or that any F1R3FLY node
  agrees with rholo on the old protocol's guards.
- The `f1r3lang2rho` translator lives in js2rho and was an open pull request when this page was
  written; the mapping above is only as current as that document.
