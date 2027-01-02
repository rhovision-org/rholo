# The translation matrix

One table of the constructs a translator meets most. Each cell is shorthand for the page linked in
its column header, which is the authority for the qualification:

- **JS** — [Agoric JavaScript via js2rho](javascript.md) (its
  [`docs/subset.md`](https://github.com/rhovision-org/js2rho/blob/master/docs/subset.md) is the
  authority for the subset);
- **f1r3lang** — [F1R3FLY's f1r3lang](f1r3lang.md) (js2rho's `docs/f1r3lang.md` is the authority for
  the mapping);
- **Tolang** — [ALUX's Tolang](tolang.md) (from the ALUX programming book's published sketch);
- **Rholang** — the target, with the law or artefact it rests on. The oracle is
  [the law register](../formal/laws.md).

ASI:Chain is not a source language in this table: it executes Rholang on the same lineage, so the
Rholang column is its column — see [ASI:Chain and F1R3FLY shards](asi-chain.md).

| Construct | JS (js2rho) | f1r3lang | Tolang | Rholang | Anchored in |
|---|---|---|---|---|---|
| inactive process | `;` / empty block | the same | `0` | `Nil` | Laws 1–2 |
| parallel composition | separate sends / concurrent processes | `P \| Q` | `P \| Q` | `P \| Q` | Law 1 |
| send | `E(ch)(a);` as a statement (a send with no return channel); `E(x).m()` for a call | `x!(v)`, `x!!(v)` persistent, `x!?(v)` peek | `x!(v)` | `x!(v)`, `x!!(v)`, `x!?(v)` | Laws 1, 4, 7 |
| receive | `for (@v <- ch)` in the emitted Rholang; JS gets a turn | `for (…)` | `?(y ← x) P` | `for (y <- x) { P }` | Laws 4, 7 |
| join | `for (@a <- r1; @b <- r2)` | joins | — | `for (a <- x; b <- y) { … }` | Laws 7–8 |
| fresh name | `Far('x', {})`, `new u` | `new x` | `let x in P` | `new x in P` | Law 4 |
| contract / function | `contract F(@a, @b, ret) = { … ret!(r) }` (the function is `@{[*js2rho_vat, *f]}`) | contract | — | `contract C(a, b) = { … }` | Laws 4–5 |
| pattern match | `match e { [a, b ...r] => … }`; `const` destructuring | `match` | — | `match` | Laws 4, 6 |
| guard / condition | `M.interface` guards (checked per method) | `where` (pattern or guarded-channel protocol); `where x matches cond` via per-theory step contracts | — | pattern guards; `if`; no general `where` on a receive | — (see the f1r3lang page for the guard limits) |
| mutable variable | `let x` → a **cell**: peek to read, consume-and-send to write | `let` | — | a cell channel | Law 49 (storage is charged) |
| object state | a state cell holding a map; `this.state.f` → `st.get("f")` | — | — | the same pattern | Law 49 |
| attenuation | others get `bundle+{*name}` | bundles | — | `bundle+{*name}` (send, not listen) | Law 5, [principles](principles.md#9-capability-hygiene-attenuate-do-not-leak-revoke-by-not-serving) |
| failure | `throw e` → the marked value `(*js2rhoThrow, e)` on the return channel; `try`/`catch` (no `finally`) | `try` (not translated yet) | — | no exceptions; an error is data on the reply channel | — |
| weak collection | `new WeakMap()` currently → a strong map cell; the target is `rho:weak` | — | — | `rho:weak` keyed `set`/`get`/`has`/`delete` and a paid `collect`; no listing | Law 137 |
| remote call | `await E(o).m(a)` — send, end the turn, wait for a turn | (within the calculus: send + reply) | (send + receive) | `o!("m", a, *r)` then `for (@v <- r)` | Laws 4, 7 |
| promise / answer | `await`; `Promise.all`; `.then` is a compile error | — | — | the answer channel | — |
| number | JS number / `BigInt` | `123n`, `3i32` (sized numbers refused) | — | `BigInt(123)`; integers are arbitrary-precision outside a guard | — |
| cost | charged by the node | `{% P %}[s]` cost membranes are **refused** on rholo | — | deployer pays the whole deploy | Law 49 |
| persistent code | `contract` is persistent | `contract`, `x!!`, `x!?` | — | `contract`, `!!`, `!?` | Laws 4–5 |
