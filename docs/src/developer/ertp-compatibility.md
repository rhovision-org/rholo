# ERTP client compatibility matrix

**How-to / contract.** This page is for a client shaped like `@agoric/ertp` talking to a rholo node.
It records the translations that remain after the on-chain ERTP work (#735 and #762), and the
bounded limits that are not hidden.

It is a **shape test**, not a claim that the Agoric npm packages run unchanged. The executable
transcript is `node/tests/ertp_client_compat.rs`: a local validator serves the ERTP contract, an
Agoric-shaped adapter submits through the HTTP deploy API, waits with the bounded long-poll, and
translates the raw replies. The matrix and the test are the evidence; the gist that opened #735 is
the origin of the request, not the oracle.

## Deploy and status boundary

| Operation | Agoric-shaped expectation | What rholo returns | Client translation | Evidence |
|---|---|---|---|---|
| Submit a deploy | an id the client can keep | default `POST /deploy` is a JSON **string** `"Success!\nDeployId is: <hex>"`; opt-in `POST /deploy?response=structured` is `{ "deployId": "<hex>", "message": "…" }` | prefer the structured form; a legacy client extracts the id from the string | `node/src/web/http.rs` tests; `node/tests/ertp_client_compat.rs` |
| Wait for the outcome | one poll that resolves when the deploy is processed | `GET /deploy-status/{id}?wait=<seconds>` waits up to 30 s (200 ms poll), returns early on `ProcessedWithSuccess`/`ProcessedWithError`, and returns the latest `NotProcessed` on timeout | switch on the **PascalCase** variant key; treat a timeout as "still pending", not an error | same; `node/src/api/dto.rs` wire-shape test |
| Read the status shape | tagged variants | `{ "ProcessedWithSuccess": { "deployResult": [...], "block": {...} } }`, `{ "ProcessedWithError": { "deployError": "...", "block": {...} } }`, `{ "NotProcessed": { "status": "..." } }` | use the tag; fields are camelCase. The served OpenAPI document now says this too | `node/src/web/http.rs` OpenAPI test |

## ERTP shapes and translations

| ERTP surface | Agoric-shaped expectation | What rholo returns | Client translation | Status / evidence |
|---|---|---|---|---|
| Issuer kit | `{ brand, mint, issuer }` | a 3-tuple `(brand, mint, issuer)` | map tuple positions to the record fields; the capability handles stay unforgeable names | supported; `casper/tests/ertp.rs`, client transcript |
| Amount | `{ brand, value }` | a 2-tuple `(brand, value)` | map tuple positions to the record fields; do not compare raw maps | supported; client transcript |
| Operation reply | a value or a rejection | `(true, value)` or `(false, reason)` | resolve on `true`; turn `false` into a thrown refusal with the reason | supported; client transcript |
| `getCurrentAmount`, `getAmountOf`, deposit/`receive` | an amount | `(true, (brand, value))` | after the reply translation, map the inner tuple to the amount record | supported; client transcript. The earlier bare-`Int` wrapper in the #735 report is no longer needed |
| `makeIssuerKit` | name and asset kind | `makeIssuerKit(name, "nat" \| "set" \| "copyBag")`; the no-argument legacy form is still accepted | pass the name and kind explicitly; read `getAssetKind` if unsure | supported; #735/#762 |
| On-chain accessors | name, kind, issuer, brand, liveness, burn | `getAllegedName`, `getAssetKind`, `getIssuer`, `getAllegedBrand`, `isLive`, `burn` (optional expected amount) | call the accessor; no local shadow needed for these | supported; `casper/tests/ertp.rs` |
| Deposit facet | `receive(payment)` | `depositFacet.receive` is an alias of `deposit`; a deposit answers `(true, (brand, value))` | use `receive` directly; the reply is the new balance | supported; client transcript |
| `displayInfo` | a brand/issuer display record | not stored or served | omit it or keep it in the client/UI layer; the node does not own it | non-claim; decision record #735 |
| Notifiers and recovery | `getCurrentAmountNotifier`, `getRecoverySet`, `recoverAll` | named `(false, "not supported by rholo ERTP: …")` refusals | surface the refusal; do not poll a notifier | not delivered |
| Asset kinds | `nat`, `set`, `copyBag` | `nat` is `NonNegI64`-bounded; set addition is disjoint union; copyBag is a count map with bounded ground labels | enforce the `NonNegI64` bound; treat an overlapping set add as a refusal; preserve bag counts | supported within those bounds; Law 129 |
| Unforgeable/remotable amount values | object identity as a value or label | refused; amounts/labels are bounded ground data | use an unforgeable as a capability handle, not as an amount element or bag label | explicit non-claim |
| CapTP transport of `set` | amount crosses a foreign peer | refused: `ESet` has no Syrup counterpart | use HTTP/Rholang for set amounts; nat crosses; a string-labelled copyBag crosses as an ordinary map, with no typed wire form | `ocapn/src/par_value.rs::a_set_is_refused`; #735 non-claim |
| Node-signed deploys over OCapN | an OCapN client that asks the node to sign | not provided by this API; the client signs its own deploys | keep the deploy key at the client | not claimed |

## What the matrix does not say

- It does not claim `@agoric/ertp`, `@endo/ocapn`, or an Agoric vat runs unchanged. The test is a
  shape adapter written in Rust against the local node.
- It adds no new asset kind, state leaf, consensus rule, or CapTP wire form. `displayInfo`,
  notifiers, recovery, arbitrary-precision `BigInt`, unforgeable amount values, CapTP set amounts
  and a typed copyBag wire form remain outside the surface.
- The deploy-status wait is an HTTP convenience over the same read: a timeout is not a verdict, and
  inclusion still requires a produced block.
