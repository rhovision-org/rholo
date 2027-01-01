# Agoric JavaScript (Jessie and Endo) to Rholang — the js2rho mapping

Agoric contracts are written in an object-capability JavaScript dialect (Jessie, with `@endo/*` and
`@agoric/*` helpers). [js2rho](https://github.com/rhovision-org/js2rho) compiles that JavaScript to
Rholang for rholo; `smalltalk2rho`, in the same tool, compiles Pharo and Cuis Smalltalk.

**The authority for the subset is js2rho's own
[`docs/subset.md`](https://github.com/rhovision-org/js2rho/blob/master/docs/subset.md).** This page
is the reading: the shape of the translation, the constructs a contract writer meets most, and what
is not translated. Where this page and that document disagree, that document is right. js2rho is
work in progress and marks its own gaps.

The translation is **continuation-passing**, after section 3 of [Policies as
Types](https://arxiv.org/abs/1307.7766). js2rho parses with [acorn](https://github.com/acornjs/acorn)
(ESTree) and prints Rholang. Anything outside the subset is a compile error that names the line and
the construct.

## Values and variables

| JavaScript | Rholang |
|---|---|
| numbers, strings, booleans, `null` / `undefined` | the same literal, `Nil` for null/undefined |
| arrays, objects, `harden({})` | lists, maps; an empty map is a record |
| `Far('x', {})` | a fresh unforgeable name — an identity with no methods |
| `const x = e` | a process variable bound to the value |
| `let x = e`, later assigned | a **cell**: a channel holding one value (peek to read, consume-and-send to write) |
| destructuring, patterns | `match` |
| `o.k`, `o["k"]`, `xs[0]`, `xs.length` | `o.get("k")`, `xs.nth(0)`, `xs.length()` |
| `+`, `-`, `*`, `/`, `%`, `<` … | the same operator (`+` with a string literal is `++`) |
| `Error(m)`, `TypeError(m)`, `RangeError(m)` | data: `{"name": "Error", "message": m}` |
| `Number.isInteger(x)` | `x matches Int` |

## Turns and vats

A compiled program is a **vat**: it runs one turn at a time, as a JavaScript event loop does.

- A message from outside, or `E(x).m()` from inside, gets a turn of its own; the turn ends when the
  method returns. In Rholang, a turn is one message and one process hands it to whoever is next
  (`lib/vat.js` in js2rho).
- A call without `E` runs in the caller's turn: `f()`, `this.self.m()`, `store.get(k)`.
- `await` ends the turn; the rest of the function runs in a later one, so others may have changed
  things after an `await` — and only then.
- An `async` function runs to its first `await` and answers a promise; so does `E(x).m()`, at once.
- Promises work with `await`, `return` and `await Promise.all([...])`. `.then` is a compile error, and
  a promise cannot be sent to another program: `await` it first.
- **`E` is required for anything outside the vat.** Calling another vat's object without `E` throws a
  TypeError; js2rho warns at compile time about a call without `E` to a value that can come from
  another vat. Messages from one sender may be taken in another order than they were sent.

## Functions, objects and exos

| JavaScript | Rholang |
|---|---|
| `const f = (a, b) => …`, `function f(a, b) { … }` | `contract F(@a, @b, ret) = { … ret!(result) }`, where `F` is a channel only this program can make |
| `f(1, 2)` | a fresh reply channel, a send, and a wait on the reply |
| `harden({ m(a) { … } })`, `Far('x', { … })` | a name `o` with two contracts per method: `O(@"m", @a, ret)` for calls in the vat and `o(@"m", @a, ret)` for messages, which waits for a turn and then calls the first |
| `await E(o).m(a)` | the message send, give up the turn, wait on the answer, wait for a turn |
| `await Promise.all([f(), g()])` | start both, give up the turn, then join on both replies |
| `zone.exoClass(tag, guard, init, methods)`, `defineExoClass`, `zone.exo`, `makeExo`, `exoClassKit` | a contract that makes an instance: a new name with a contract per method, and one state cell holding a map of its fields; a kit has a name per facet sharing the state cell |
| `this.state.f`, `this.state.f = e` | `st.get("f")` / `st.set("f", e)` on the map in the cell |
| `M.interface(...)` | checked at the start of each method and on each result; a call that does not fit gets a throw (e.g. `In "withdraw" method of (Purse): arg 0: must be nat`) and the method does not run |

State is safe between awaits because only one turn runs at a time. Others get `bundle+{*name}` —
sending to an exo, not listening in its place. **An exo's state lasts as long as the tuple space**;
changing an exo's code after deployment (a new vat incarnation) has no counterpart.

## Zones, stores and the WeakMap

`makeHeapZone()` gives `makeOnce`, `mapStore`, `weakMapStore`, `subZone` and `detached`. A store has
`init`, `set`, `get`, `has`, `delete`, `keys`, `values`, `entries`, `getSize` and `readOnly`.

`new Map()` and `new WeakMap()` currently compile alike, to a cell holding a Rholang map with
`get`, `set`, `has`, `delete`. That is a **strong** map: nothing releases its entries. The node now
offers the correct target for a translator that wants weak semantics — the keyed WeakMap on the fixed
`rho:weak` channel ([Law 137](../formal/laws.md#weak-references--the-weakmap-and-its-deterministic-sweep-law-137)):

- the key is a name the program made with `new`, and its entry is kept while that name is held by
  the committed state (the ephemeron closure over state, Law 137a);
- `set`, `get`, `has`, `delete` are keyed reads and writes; there is **no listing**;
- an unheld entry is removed only at an explicit, gas-paid `collect` at the end of a deploy, and the
  sweep is a deterministic function of the state and the table (Law 137b). No clear happens on a
  node's memory-GC schedule (Law 137c: after the sweep no stored term names an unheld key).

js2rho's compiler has not yet been switched to emit `rho:weak` for `new WeakMap()` or
`weakMapStore`; until it is, a compiled weak map is strong and the entries last as long as the tuple
space. `WeakRef`, `FinalizationRegistry`, `WeakSet` and listable `WeakArray` are **not** translated
and are not in `rho:weak`. They would make clearing observable, which is a separate decision with its
own visibility law; closing issue #812 named them as non-claims.

## Errors

Rholang has no exceptions, so js2rho carries them on the return channel:

- `Error(msg)`, `TypeError(msg)` and `RangeError(msg)` are data maps (above).
- `throw e` sends the marked value `(*js2rhoThrow, e)` on the function's return channel instead of a
  result; `js2rhoThrow` is an unforgeable name the program declares at its top, so no value JS code
  makes can pass for a throw. Every call site matches the answer it gets and passes a marked value
  on up the chain.
- `try { … } catch (err) { … }` catches it; `finally` is not supported yet.
- One process at the top catches whatever no `try` did and prints `["uncaught", e]` on
  `rho:io:stderr`; a `main` function answers the deploy with `{"js2rho:throw": e}`.
- A throw in an `async` function rejects its promise; `await` throws it again. An assignment
  interrupted by a throw puts its cell back as it was.

## Modules, libraries and size

The `js2rho` command (and `linkFile(entry)`) links the entry module and everything it imports into
one Rholang program — one vat. Each module is compiled once, as ES modules are singletons; only named
imports and exports, no cycles. Bundled libraries live under `@rhovision-org/js2rho/ertp/`,
`.../endo/` and `.../jessie-lib/`; the ERTP library is the one Agoric contracts reach for
(`makeIssuerKit`), and what it supports on this node is the [ERTP compatibility
matrix](../developer/ertp-compatibility.md).

- **Code can be shared.** Deploy the modules as a library (`js2rho --library …`, which answers a
  registry URI) and link programs against it (`js2rho --use rho:id:…=…`). Only *code* is shared: each
  program sets the modules up in its own vat and has its own instances. The program names the exact
  code by a hash of its compiled output; js2rho recompiles from your source to find it. You rely on
  whoever deployed the library for that code being what its hash says (the registry stores any value
  and checks nothing), so use a URI you deployed.
- **Size is real.** A node accepts at most 128 KiB in a deploy (js2rho's figure). `js2rho -o main.rho
  main.js` writes a compact program with short names; the ERTP example drops from 270 KB to 59 KB
  that way. If that is still too much, the Smalltalk part is split across several deploys.
- **Smalltalk classes** can be imported too (`import { Stack } from './stack.st'`); the imported
  classes run beside the vat rather than in its turns, so every call takes `E`.

## A typical Agoric contract

A module that exports `buildRootObject({ Far, E, M, zone })` and has no `main` is a **vat**: js2rho
makes the root object and answers it on `rho:rchain:deployId` (the deploy's reply). That root is what
an OCapN peer would reach through a capability ([CapTP and OCapN](captp-ocapn.md)). Read the full
mapping — the guards, the exo state cell, `Promise.all`, modules and the Smalltalk importer — in
[`docs/subset.md`](https://github.com/rhovision-org/js2rho/blob/master/docs/subset.md).

## Non-claims

- This is a translator's reading, not a specification of Jessie or Endo, and not a claim that every
  Agoric contract compiles.
- What is not translated (`.then`, `finally`, `WeakRef`/`FinalizationRegistry`/`WeakSet`, vat
  incarnations, dynamic `eval` where absent from the subset) is refused, not approximated.
- A vat that calls through the `js2rho_ours` fallback map pays a peek per call; nothing removes
  entries from that map.
- The [law register](../formal/laws.md) is the oracle for what the emitted Rholang means; js2rho is a
  source of programs, not of truth.
