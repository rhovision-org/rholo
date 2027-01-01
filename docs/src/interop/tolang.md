# ALUX's Tolang to Rholang

[ALUX](https://alux.network/) is building a concurrent language, **Tolang**, and its stack (a TVM
bytecode runtime, ReplayTrie, BlockGit). The ALUX programming book —
[`programming.alux.network`](https://programming.alux.network/), source in
[`alux-network/alux-programming`](https://github.com/alux-network/alux-programming) — is the public
account of it. It carries a standing notice: *the ALUX codebase is under active development and is
not yet publicly available*. What the book publishes is the semantic sketch, and that is what this
page maps.

## What the book says the language is

The book's compiler-pipelines chapter "uses a simplified concurrent language shaped like Tolang" and
gives its base as the **reflective higher-order calculus** (Meredith and Radestock, *A Reflective
Higher-order Calculus*, 2005):

```
0              inactive process
P | Q          parallel composition
x!(v)          send a value on a channel
?(y ← x) P     receive a value and continue as P
```

Tolang extends that base compositionally. One extension the book publishes is the surface form

```
let x in P     fresh channel binding scoped over P
```

which the book calls *restriction* and notes is **not** a primitive of the reflective core. The
operational machine may realise these with a tuple space, queues, matching indexes, continuation
records and concurrent tasks — the book is explicit that "those mechanisms are not the language
definition". The method around it is meaning-first (Denotational Design, after Conal Elliott): the
four layers are source syntax, normalized language, executable representation and machine execution,
with the meaning fixed before the representation.

The book also lists candidate laws — `P | 0 ≡ P`, `P | Q ≡ Q | P`, `(P | Q) | R ≡ P | (Q | R)` for
parallel composition, and for `let` alpha-renaming, commutation of distinct bindings and scope
extrusion — with the caveat that they become laws only when the chosen observational equivalence
validates them.

## The mapping to Rholang

Because the base is the same ρ-calculus, the translation is direct on the core; there is no
continuation-passing pass like js2rho's ([the JavaScript page](javascript.md)), because a process
calculus is already in the shape Rholang is written in.

| Tolang (the book's sketch) | Rholang | Notes |
|---|---|---|
| `0` | `Nil` | the inactive process |
| `P \| Q` | `P \| Q` | parallel composition |
| `x!(v)` | `x!(v)` | send; Rholang's `!!` is the persistent form |
| `?(y ← x) P` | `for (y <- x) { P }` | receive; Rholang's `for (y <- x; z <- w)` is the join |
| `let x in P` | `new x in P` | fresh unforgeable name, scope extrusion by the same rule |
| the candidate parallel laws | Laws 1–6 | canonicalisation, α-equivalence, substitution, COMM, matching, closedness |
| the candidate `let` laws | `new` binder of Laws 1–6 | alpha-renaming and scope extrusion are the `new` cases of the same laws |

Notes for a translator:

- **Map the normalized language, not a bytecode.** The book separates the meaning-bearing layer from
  the executable representation; a translation that starts from TVM bytecode or a machine layout has
  already left the language definition. The target is the rho-calculus core.
- **Put the guard-style extensions in the core or refuse them.** `let` maps to `new` with no residue;
  any other Tolang surface form has to be checked against the book's published calculus before it is
  claimed, and a construct with no Rholang counterpart is refused with a named error rather than
  given a new Rholang primitive ([the policy](../contributor/contribution-policy.md)).
- **Name the observational equivalence.** The book says its candidate laws become laws only under a
  chosen equivalence, and that it must be chosen rather than assumed. Rholang's equivalence and its
  laws are stated in [the formal layer](../formal/laws.md); a translation claim should say which
  equivalence on the Tolang side it preserves, because "same syntax" is not a theorem.

## What is not mapped

- TVM bytecode, the ReplayTrie, BlockGit consensus, agents and any platform machinery: those are the
  operational and consensus layers, not the language, and Rholang has its own node for them.
- Sized numbers, collections and other surface forms the ALUX book has not published as part of the
  calculus.

## Non-claims

- The ALUX codebase is not public; no released Tolang compiler was read to write this page. The
  mapping is from the published sketch in the ALUX programming book and is only as current as that
  book.
- No claim of compatibility with Tolang: no concrete syntax is frozen here, and the page will say so
  if the ALUX book publishes one.
- [The law register](../formal/laws.md) is the oracle for the emitted Rholang; the ALUX book is the
  source for what Tolang is said to be.
