# The public testnet — `testnet.rhobot.net`

A small public RChain testnet running this codebase, used by the [r-wallet](https://rhovision-org.github.io/r-wallet) and the quantum-os room agents. **Four bonded validators at equal stake, two per host** — A and D on the first, B and C on the
second — funded dev wallets, and an **idle** chain that produces a block only when a deploy arrives.

The **generalised** procedure — standing up a testnet of your own, from the stake split to a rebuild —
is [Running a node: testnet now, mainnet later](validator-observer-setup.md). This page is the concrete instance: the live
hosts, the genesis, the wallets.

> **Historical status (2026-10-29, prior genesis).** Both hosts have 16 GiB RAM and two validators each: A has
> 2 vCPU / 25 GB disk, B has 4 vCPU / 80 GB disk. The nominal memory share is 8 GiB per validator,
> not a dedicated cgroup, and CPU and storage remain below the full per-validator profile.
> The rebuild produced on A while B/C/D stayed at height 6 after receiver exhaustion (1024 pending
> entries); a shared early finalised block and `degraded: normal` are not evidence of consensus.
> The episode, its limits and the earlier measurements are in
> [Incident history](incident-history.md#testnet-rebuild-and-receiver-exhaustion). Capacity
> requirements are in
> [hardware requirements](validator-requirements.md#the-minimum-is-per-validator-a-host-running-two-must-size-for-both).
>
> Four bonded validators at equal stake make the loss arithmetic simple: **losing one is survivable**
> (the survivors hold 75 %), and **losing two leaves 50 %**, which is not a quorum under the strict
> supermajority rule, so finality stops until one returns. The chain is deliberately **idle**
> (no `--autopropose`): blocks appear when a deploy arrives. A CLI deploy needs a **funded** key, or it
> is accepted and mined and then reports `processedWithError` for phlo. Not production, holds no value,
> and its chain can be reset at any time.

---

# Part 1 — For users

## What it is

| | |
|---|---|
| Chain | Network ID `testnet-b8ff68fc33437e42`, shard **`/testnet`**, four equal stakes. The 2026-12-24 deployment created a fresh chain. See the [trusted genesis](#genesis). |
| Validators | **four, at equal stake — 250 each, pool 1000**, two per host. Equal stakes are the point: every validator is 25 %, so **any one of them can be lost and the survivors still finalise** — measured 2026-10-04 by stopping A, the genesis master and the endpoint's own node (finality 65 → 90 with the height 69 → 94, three survivors in lockstep), and A rejoined to the tip in under 20 s. Joiners are capped by the chain (`--bond-maximum 250`) and the active set is bounded at 4, so the quarter-share survives growth. See [Recovery](#recovery) |
| Hosts | A `164.90.140.144` (nyc3), `m-2vcpu-16gb`; B `167.99.43.214` (**ams3**), `s-4vcpu-16gb-amd`. Two validators per host; see the dated capacity declaration above |
| Cost | Two DigitalOcean hosts; the current sizes are in the status banner above |
| Binary | Since 2026-12-25 all four validators run `9c108dc299905992e50d0410cd645ef9009185f5` from [the build artifact](https://github.com/rhovision-org/rholo/actions/runs/51781733163/artifacts/17847661172). SHA-256 `2cafbcd5760ef6ffc97051e26d7d5ef4035e22c4b2436630b1610a63e97d69c2`. The `99-686-recand.conf` systemd drop-in selects `/usr/local/bin/rnode-9c108dc2`. The live gate approved all four services. This build carries the #792 merge fix and replaced `c3e15ee8` on the same chain, with its data kept ([operator record](https://github.com/rhovision-org/rholo/issues/789#issuecomment-8067002965)). The SHA-256 is the durable binary pin; the authenticated Actions download expires. The deployed source commit is an ancestor of `dev`, through the merge of #792. The [2026-10-30 operator record](https://github.com/rhovision-org/rholo/issues/479#issuecomment-6519197344) identified the stale base-unit command `/usr/local/bin/rnode-d1af45d1`; the December cutover does not establish that the base unit was rewritten. Retain the overriding drop-in and verify the effective executable before restarting. |
| Endpoint | **https://testnet.rhobot.net** (nginx → node A's HTTP API) |

Short hashes in this document are the first twelve hex characters of the value they name, and each is
labelled with what it is a digest *of*: `sha256:` is `sha256sum` over the `rnode` artifact as shipped,
so it can be recomputed from the release; the bare ones are block hashes and addresses as the node
prints them. (Before the September 2026 audit the binary's digest was written unlabelled, which made it
indistinguishable from a commit and unverifiable either way.)

The quorum is measured against the **whole bond pool** (including stake sitting in withdrawal
quarantine), with no inactivity leak, no decay and no eviction — so an absent validator's stake goes on
counting. That is why the *shape* is chosen for what it can lose rather than for who proposes: at four
equal stakes each validator is a quarter and any one of them can stop ([Recovery](#recovery)).

**There is no single-proposer mode, and this page no longer claims one.** With
`--propose-on-deploy --attest-on-new-blocks` on each node, any bonded validator that receives a deploy
proposes, and a deploy addressed to **any one** of them finalises. That this net *looks* single-proposer
is the public endpoint's routing, and it has a cost if A dies — see
[Routing, and what it costs if A dies](#routing-and-what-it-costs-if-a-dies).

## Connect

| | |
|---|---|
| HTTP API | **https://testnet.rhobot.net** (nginx → node A's `40403`) |
| Health snapshot | `https://testnet.rhobot.net/health` — JSON, refreshed by each node every 60 s |
| Direct, if you prefer | `GET http://164.90.140.144:40403/api/status`, `POST http://164.90.140.144:40403/api/explore-deploy` (eval a read-only term) |
| Admin | Host-local loopback listener on `127.0.0.1:40405`; keep it private. The read-only snapshot confirms the A/D admin listeners are loopback-bound |

Ports `40400` (protocol), `40404` (discovery), `40401` (external gRPC) and `40403` (HTTP) serve the
validators, with the `414xx` family for nodes D and C. An allow rule does not make the loopback admin
listener public. What each port is for is in
[the setup guide § Network and firewall](validator-observer-setup.md).

## Use it from r-wallet

[r-wallet](https://rhowallet.org) can select this net directly: in the wallet's network list, choose
**RChain testnet**. Balances, transfers and deploys then go to `https://testnet.rhobot.net`, which is
node A's HTTP API.

Two entries in that list are easy to confuse, and they are different chains:

| entry in r-wallet | what it actually is |
|---|---|
| **RChain testnet** | this net — `testnet.rhobot.net` |
| **Rholang playground** | the playground node at `playground.rhobot.net` (formerly `rnodeapi.rhobot.net`) — a separate dev-mode chain: one validator on rhobot-2, shard **`/playground`**, genesis `edd277849ea96848f983d854fa8eb92d942fda2e6b9d4937d4827da423a9f8d9`, recorded at its 2026-10-24 rebuild. Its current executable was not checked by the 2026-10-29 validator snapshot |

Until 2026-09-22 the wallet's only "testnet" entry pointed at the playground, so picking it put you on
the wrong chain, with a dead faucet link; that is fixed in the wallet's network list.

Two practical notes:

- the wallet needs a key holding REV to deploy or transfer — fund that key's address from the **faucet**
  ([Getting REV](#getting-rev--the-faucet) below), rather than importing a funded key that belongs to
  someone else;
- it does not need a node's admin API: both testnet nodes run `--propose-on-deploy`, so the node that
  receives a deploy proposes it.

## Getting REV — the faucet

Test REV comes from a **faucet**, not from an account someone hands you. There are two doors to it, and
both sign the same `revVault` transfer.

**From r-wallet, or any client: the node's own faucet.**

```
POST https://<node>/api/faucet   {"address": "<your REV address>"}
→ {"deployId":"3045…","amount":30000000,"to":"1111…",
   "status":"pending","deployError":null}                    # 30,000,000 drops = 0.3 REV
```

**Read `status`.** A submission is not a delivery, and the response now says which it is: `pending`
(a deploy was submitted, outcome not yet known — poll `deploy-status/{deployId}`), `resubmitted` (the
same, except it is the original signed drip replayed after a crash, so the ID is unchanged), or
`failed` — the drip named by `deployId` was processed **with an error** and nothing was delivered, with
the reason in `deployError`. A `failed` response has submitted nothing new, so call again to retry; the
allocation was refunded either way. This is the field that would have made an **unfunded** signing key
visible: signing with a key whose vault is empty produces a deploy that is accepted and then fails the
phlo pre-charge, which without `status` would be indistinguishable from a drip on its way.

That is the endpoint r-wallet calls against whichever node it is pointed at, and it is all the wallet
needs to fund a fresh address. It is a **dev-mode** endpoint: the node must be started with
`--dev-mode --deployer-private-key`, and it signs the transfer from that key's vault. **Without the key
the route is not mounted at all, so a keyless node answers `404`**, and it reports `faucet: false` in
its capability list. `faucetRemaining` reports the remaining allocation in drops, and a dry faucet
reports `faucet: false`. The 10,000 REV allocation and unresolved deploy reservations
are stored in the node's data directory so ordinary process restarts preserve both. After a crash,
an unresolved drip is retried with its original signed deploy and deploy ID; the reservation remains
until its chain outcome can be reconciled.

| node | faucet |
|---|---|
| `testnet.rhobot.net` (node A) | Historical delivery verified on the 2026-10-06 chain using a funded dev-mode key from `/etc/rnode/faucet.env`, **0.3 REV per drip, ten drips per address per process**. On the 2026-12-24 genesis a 30,000,000-drop drip was delivered: the request returned `pending` and the deploy settled `finalizedSuccess` (deploy `304402201d005e2a…`, block 6). See [Genesis](#genesis). |
| `playground.rhobot.net` | ✅ **works** — dev-mode plus a deployer key |

Two facts a client needs and neither is obvious: the faucet's **`deployId` is the deploy signature**, so
`GET /api/v1/deploy-status/<signature>` reports what became of the drip (`ProcessedWithSuccess`, or the
error); and a drip is only visible in a **finalised** block, so read the recipient's balance once
`/api/last-finalized-block` has passed the drip's `blockNumber`. The endpoint is also rate-limited —
two quick requests earn `HTTP 429 "faucet rate limit exceeded"`.
The previously verified faucet policy was ten drips per address per process, with eligibility
requiring the recipient's finalized balance to remain below one drip. The December cutover
verified deploy settlement, not a faucet transfer. Check the current capability and signer funding
before relying on that policy or declaring the faucet operational.

**In a room: `/facil faucet`.**

A quantum-os facilitator started with `--key <funded deploy key>` answers

```
/facil faucet <your REV address>     # or just /facil faucet, once it has remembered your address
```

and signs a fixed **10 REV** transfer to it. This facilitator surface is separate from the node HTTP
faucet; do not describe the node faucet as unlimited: its public HTTP surface has a fixed-window rate
limiter and its own address/total budgets. The facilitator refuses to move anything if it was started
without a key. Plain English works too: `/facil ask give me some test rev` routes to the same function,
never to an LLM decision to move funds.

To put that faucet on **this** net, give a facilitator a funded testnet key and point it here; it will
also answer over HTTP, in the same wire shape as the node's own endpoint:

```sh
node scripts/qos-cli/agent.mjs --room <room> --role facilitator \
  --rnode https://testnet.rhobot.net --key <a funded key on this net> --faucet-http 8080
```

**The one thing the faucet needs is your REV address**: `/rholang key show` prints it in the playground,
and r-wallet shows the address of the key you hold. Test REV holds no value — never send a faucet an
address whose key you care about.

## What works today

| | |
|---|---|
| `eval` / `explore-deploy` | ✅ works — the full Rholang/QLF macro surface |
| Reads of chain state (`getBonds`, `getActiveValidators`) | ✅ works |
| `GET /api/status` | ✅ works |
| `/health` monitoring snapshot | ✅ works |
| **Deploys — browser, room agents, `rnode deploy` CLI** | ✅ works (the CLI needed `--valid-after-block-number` before the 2026-09-21 binary) |
| Transfers, including funding a brand-new key | Historical verification: a fresh key's balance went `0` → `100000000000`, and it could then deploy. Not requalified by the December cutover record. |
| **Becoming a validator** | ✅ verified end to end on the 2026-09-22 chain: `trust` → `(true)`, `bond` → `(true)`, bond pool 2 → 3, active set 3. The procedure is in [Onboarding an observer into the validator pool](#onboarding-an-observer-into-the-validator-pool) |

## Monitoring

`https://testnet.rhobot.net/health` is refreshed every 60 seconds by each node and answers with
that node's snapshot (node A's, since nginx fronts A):

```json
{ "host": "testnet-a", "ok": true, "rnode_unit": "active", "api_reachable": true,
  "blocks": 135, "blocks_since_last_tick": 0, "peers": 3, "nodes": 4,
  "finalized_fringe": true, "autopropose": false,
  "mem_available_mb": 300, "disk_free_mb": 20000 }
```

`ok: false` means the unit is down, the API is unreachable, or the height is zero. **`finalized_fringe:
false` is a fault on this net**: with four validators attesting, the fringe advances, and a `false` here
means finality has stopped and wants investigating. Note the snapshot is refreshed every 60 s, so it can
lag the chain by up to a minute — read `/api/last-finalized-block` for the current value. DigitalOcean's dashboard also graphs CPU/RAM/disk for both hosts
(`do-agent`).

## Limits to expect

- **Idle chain, by design.** No `--autopropose` and no injected dummy deploy: a block is produced
  when a deploy arrives (`--propose-on-deploy`). Heights stay put while nobody is doing anything, and
  finality rests a few heights below the tip (3 in the rounds measured on 25 December 2026):
  [why](operating.md#finality-and-why-an-idle-chain-can-report-no-fringe).
- **A rebuild resets everything.** Changing `bonds.txt`/`wallets.txt` means a new genesis and a new
  chain.
- Disk now grows with real usage only (~6.6 KB per block) instead of ~140 MB/day.
- **Start-up is the expensive part.** Replay costs about **0.25 MB of RAM and ~0.2 s per existing
  block** before the API opens at all (a 1142-block chain: ~285 MB, ~3.5 minutes), while *producing*
  blocks is nearly free. Budget ≥2 GB for ~1k blocks, ≥4 GB to be comfortable — see

Restart cost is proportional to the length of the chain, not to activity — that is the constraint to
- No SLA, no backups of chain state beyond the genesis files.

---

# Part 2 — For maintainers

## Related pages

Where this page and the generalised ones overlap, prefer those: this one is the record for **this** net —
our hosts, keys, genesis and health checks.

| page | what lives there |
|---|---|
| [Running a node: testnet and future mainnet](validator-observer-setup.md) | the generalised procedure: roles, prerequisites, the canonical port map, genesis ceremony, joining, live admission, monitoring, recovery, and the testnet-vs-mainnet delta |
| [Operating the node](operating.md#deploying-and-block-production) | `--shard-id`, the deploy-anchor rule, reading a term's return value, the block production modes, finality and withdraw behaviour |
| [Running a validator: hardware requirements](validator-requirements.md) | host sizing, including the [start-up replay floor](validator-requirements.md) |
| [Incident history](incident-history.md) | the start-up replay measurements and reproductions, the validator-lifecycle transcript, and the deploy-anchor fix |

## Topology

```
testnet.rhobot.net ──► node A 164.90.140.144 (10.108.0.3)   genesis master, stake 250  (ports 40400-40405)
                        └─ nginx + Let's Encrypt (cert to 2026-12-20), /health from a timer
                        └─ rnode: -s --dev-mode --propose-on-deploy --attest-on-new-blocks
                       node D 164.90.140.144 (10.108.0.3)   validator, stake 250      (ports 41400-41405)
                        └─ rnode: --dev-mode --propose-on-deploy --attest-on-new-blocks --bootstrap A
                       node B 167.99.43.214 (ams3)         validator, stake 250      (ports 40400-40405)
                        └─ rnode: --dev-mode --propose-on-deploy --attest-on-new-blocks --bootstrap A
                       node C 167.99.43.214 (ams3)         validator, stake 250      (ports 41400-41405)
                        └─ rnode: --dev-mode --propose-on-deploy --attest-on-new-blocks --bootstrap A
```

A is in `nyc3`, in the same VPC as rhobot-2, so A and rhobot-2 can also talk over private addresses
(`10.108.0.0/20`). B is in **`ams3`** — a different region and a different VPC — so every A↔B exchange
crosses the public internet, and every 3-of-4 quorum crosses an ocean. B's two nodes share a host and
are told apart by their port families.

### Where each node is

| node | IP address | protocol | gRPC ext | HTTP API | discovery | shard | role | public name |
|---|---|---|---|---|---|---|---|---|
| **A** `rnode` | `164.90.140.144` (nyc3) | 40400 | 40401 | **40403** | 40404 | `/testnet` | genesis master, validator | **https://testnet.rhobot.net** |
| **A** `rnode-d` | `164.90.140.144` (nyc3) | 41400 | 41401 | **41403** | 41404 | `/testnet` | validator | — |
| **B** `rnode` | `167.99.43.214` (ams3) | 40400 | 40401 | **40403** | 40404 | `/testnet` | validator | — |
| **B** `rnode-c` | `167.99.43.214` (ams3) | 41400 | 41401 | **41403** | 41404 | `/testnet` | validator | — |
| **observer** | `138.197.65.34` (rhobot-2) | 42400 | 42401 | **42403** | 42404 | `/testnet` | observer — follows, never votes | — (firewalled to one client) |
| **playground** | `138.197.65.34` (rhobot-2) | 40400 | 40401 | **40403** | 40404 | `/playground` | its own one-validator chain | **https://playground.rhobot.net** |
| **history** | `138.197.65.34` (rhobot-2) | 43400 | 43401 | **43403** | 43404 | `/history` | genesis-only snapshot, 13,946 wallets | **https://history.rhobot.net** |

Each row is reachable at `IP:port` on that address — node A's HTTP API is
`http://164.90.140.144:40403`, the observer's is `http://138.197.65.34:42403`. Within a row the
ports are fixed offsets from the **protocol** port: `+1` gRPC external, `+2` gRPC internal (not
shown), `+3` HTTP API, `+4` discovery, `+5` admin HTTP. Admin is **disabled on every node**, so
nothing listens on `…+5`.

`…/api/status` and `…/api/last-finalized-block` work on every row, so a single node can always be
diagnosed without going through the public name.

**What is exposed.** A and B publish `40400–40405` and `41400–41405` to the world, so every
validator's HTTP and gRPC API is reachable **without TLS** — use `testnet.rhobot.net` unless you are
diagnosing one node. The observer's `42403` is open to a single client address, and `43403` is
reachable only through its own nginx vhost.

**Why four equal stakes, a cap of 250, and no `--autopropose`.** The split and the cap were both
learned by breaking it; the host lesson is the third item.

1. **Finality needs >⅔ of the whole pool, and the shape is chosen for what it can lose.** The quorum
   denominator is the **whole bonded pool**, with no inactivity leak and no eviction, so an absent
   validator's stake goes on counting. At **four equal stakes of 250**, each validator is 25 % and the
   remaining three are 75 %, so **any single validator can stop and the chain keeps finalising**. That is
   the property no three-validator split can have: three stakes each below ⅓ cannot sum to the whole, and
   three equal stakes fail *exactly* on the boundary, since ⅔ is not `> ⅔`. Measured on this net
   2026-10-04 by stopping **A** — the genesis master and the node the public endpoint routes to — and then
   addressing deploys to D, B and C: finality ran **65 → 90** while the height ran **69 → 94**, all three
   survivors in lockstep, and A rejoined to the tip in **under 20 s** when started again.
2. **`--bond-maximum 250` keeps that property as the pool grows.** It is a **genesis parameter**, so the
   chain refuses a joining bond above it; the active set is bounded at 4. A fifth validator at the cap
   takes the pool to 1250 with everyone at 20 %, which still tolerates any single loss. An earlier shape on
   this net (a single 800 core plus two 100 joiners) tolerated the loss of both joiners but made the core's
   own loss **fatal**; four equal stakes remove that asymmetry, because no single key is worth more than a
   quarter. This is why the *key material* matters more than any one host: any validator can be rebuilt
   from its key and a data directory, and none of them is irreplaceable on its own. **That is a
   rebuild from a backup, not from empty** — a validator started with its key and no store can sign
   a second block at a sequence the chain already used, because the parent set it derives from does
   not yet contain its own pre-reset blocks ([#576](https://github.com/rhovision-org/rholo/issues/576)).
   With no backup, the supported order is to stage the node passively until it has caught up and
   only then give it the key; on a disposable devnet that is `tools/devnet.sh reset` with
   `DEVNET_RESET_PASSIVE=1` followed by `tools/devnet.sh activate`.
3. **Start-up is the expensive part, so the chain is idle.** Replay costs roughly **0.25 MB and ~0.2 s per
   existing block** before the API opens, and a chain that produces continuously grows that cost with
   wall-clock time rather than with use: on a 1 GB host a long enough chain cannot be restarted at all — the
   kernel kills rnode mid-replay and every restart repeats it. Omitting `--autopropose` and
   `--deployer-private-key` makes blocks arrive only when deploys do, keeping restart cost proportional to
   real usage. Sizing guidance: [Running a validator: hardware requirements](validator-requirements.md).

## Routing, and what it costs if A dies

**Every bonded validator proposes; what looks like one proposer is routing.** Every node runs
`--propose-on-deploy --attest-on-new-blocks`, so any validator that receives a deploy proposes — and
a deploy addressed to **any one** of them finalises: the acceptance run sent every deploy to a single
validator, one arm per validator, and all three finalised
([Incident history](incident-history.md#four-equal-stakes-and-losing-a)). The public hostname proxies to node A's `40403`, so an
HTTP-only client reaches A. The three **gRPC deploy ports are open, and each one is a valid way in**:

| validator | stake | deploy endpoint |
|---|---|---|
| A | 250 | `164.90.140.144:40401` |
| D | 250 | `164.90.140.144:41401` |
| B | 250 | `167.99.43.214:40401` |
| C | 250 | `167.99.43.214:41401` |

A client that addresses B or C directly gets that validator's proposal, and its block finalises the same
way. Spreading deploys across the three is a supported configuration, not a workaround.

**If A stops, the endpoint stops — the chain does not.** A is a quarter of the pool like the other
three, so its absence costs the chain nothing in finality: measured by stopping A and addressing deploys to
D, B and C, which kept finalising (f 65 → 90). What A's absence *does* cost is the public hostname, which
proxies to A, so an HTTP-only client cannot submit until A is back. That is precisely why the table above
lists all four deploy endpoints: admission should not depend on one node's availability, and finality no
longer does.

The routing point stands on its own merits: publish every validator's deploy port (the table above) or
round-robin the endpoint across them, keeping `--propose-on-deploy` on each. Then a client's *admission*
does not depend on one node's availability, whatever the pool's arithmetic does about finality.

## Recovery

The rows distinguish quorum arithmetic from recovery. Restarting replays the stored state; it is not a
guarantee that an inconsistent or diverged state will recover. The restart-under-load and
proposer-wedge records are in
[Incident history](incident-history.md#testnet-rebuild-and-receiver-exhaustion). A node that is still
advertising `acceptsDeploys` during a finality stall is saying only that its local pool has room, not
that the network can settle; see [Finality is not admission](admission.md#finality-is-not-admission).

| what failed | what happens | action |
|---|---|---|
| **validator restarted during a block burst** | The 2026-10-29 restart test showed an overflowed receiver refusing further block hashes and a persistent split, even though peers still appeared connected | Preserve logs and stores; do not repeat restarts under load as a recovery strategy. Apply and verify a receiver fix under controlled conditions before a four-validator restart acceptance arm; see [Incident history](incident-history.md#testnet-rebuild-and-receiver-exhaustion) |
| **one** validator unavailable, with the survivors on a healthy common DAG | The survivors have 750 of 1000 = 75 %, enough stake to finalise. A healthy-store outage/rejoin was measured on 2026-10-04; its sub-20-second return is a historical observation | Follow the operator recovery procedure for that store and binary. The restart-under-load split in [Incident history](incident-history.md#testnet-rebuild-and-receiver-exhaustion) is not covered by the earlier healthy-store result |
| **two** validators unavailable (50 %) | 500 of 1000 is not `> ⅔`; the old chain's frozen-finality occurrence is in [Incident history](incident-history.md#testnet-rebuild-and-receiver-exhaustion) | A node that successfully rejoins the same valid chain can restore 75 % available stake. That arithmetic does not repair a persisted proposer rejection or prove a stalled joiner has caught up |
| **all four** | production stops; restart replays persisted state, including any persisted inconsistency | The healthy-store restart was measured on the previous shape on 2026-10-04 (h 59 → 78, finality 53 → 72). It is not a remedy for every persisted wedge: see the single-head failure below and [Incident history](incident-history.md#testnet-rebuild-and-receiver-exhaustion) |
| a validator's **key or host** permanently | as above, while its stake still sits in the pool | restore that validator's `validator.key` and data directory, or its host from the provider's backup. Because no stake exceeds a quarter, **no single loss is fatal** — but two simultaneous permanent losses are, since 50 % can never reach a quorum |
| a validator's **store is lost** (no data directory, key retained) | starting it with the key on an empty store lets the proposer derive a sequence the chain already used; honest peers refuse the clone and the validator's key has genuinely equivocated ([#576](https://github.com/rhovision-org/rholo/issues/576)) | restore the data directory from a backup. With none, stage the node as a passive replicator until it has caught up, then activate the key, and check its log for `equivocation detected` before trusting it (on a disposable devnet: `DEVNET_RESET_PASSIVE=1 tools/devnet.sh reset`, then `tools/devnet.sh activate`) |
| the chain **diverges** — several heads, finality frozen | nothing in-protocol recovers it: `docs/src/spec/testnet-acceptance.md` §TE-1 states the verdict as *"Recovery from the divergent finality itself: none."*, and the live occurrence is witnessed at `spec/audit/evidence/te-1-2026-10-09-four-divergent-heads.md` | **the store-level restore** — see below. It is the only recovery demonstrated for this state |
| **one agreed head, but the proposer rejects its own child** with `JustificationRegression` | A clean restart reproduced the rejection on the old 3,122-block chain. `/health` `selfValidationRefusal` now names the reason and the refused block's height/seq, so the wedge is visible without the log; the field is process-local and cleared by a successful propose | Preserve the store and logs and follow the restart-under-load record in [Incident history](incident-history.md#testnet-rebuild-and-receiver-exhaustion). A divergence-only restore is not an established remedy for this state. The 2026-10-29 rebuild restored service on a fresh chain; it did not prove the original proposer defect fixed. The preserved snapshot replay remains owed |
| **one agreed head, but the proposer rejects its own block on replay** (`ReplayCostMismatch`, `ReplayStatusMismatch`, `UnusedCommEvent`) | **Its own replay failure is a local fault, not a peer-view divergence** (Law 92), and the node no longer rebuilds the same block. On the first refusal it broadcasts an **attestation-only block over the same pre-state** with no user deploy, so its latest message advances and finality is not capped by this validator; the refused set stays pooled and is held out only at the refusing pre-state. A later pre-state retries it once; a second pre-state quarantines it. If the attestation also fails, the fault is node-level: the refused block body (capped), verdict and ids are written durably, one reset to the **last finalised block** is requested (`casper.self-replay-reset`, on by default), and the node halts proposing **and** attesting — the latch is read by the autopropose timer, the attest tap and every propose. **The halt clears automatically once the reset's catch-up walk passes the finalised anchor**; the operator's `POST /api/v1/autopropose/resume` remains the fallback when the reset is disabled, no finalised anchor exists, or this anchor has already had its one reset. The operator surface carries the code, cost pair, up to 16 ids, attempts, `excluded`, `refusedBodyAvailable`/`refusedBodyLen` (read from the durable record, so they survive a restart), `resetAttempted`/`resetAnchor`, and `selfReplayFaultHalted`/`selfReplayFaultReason`; `/health` keeps the four-field summary and the code. The deploys stay valid for every other node and expire with the pool at height + 50 | Preserve the store and logs. **Do not restart to clear the record**: the durable stage is re-read at boot, and a `ResetRequested`/`Halted` record latches the halt again. Capture `/api/v1/status/operator` and report the ids and cost pair on #564. If the node is still proposing, it has already attested: **repost the stuck set** with `tools/recover-pool.sh <A-api> --ids <ids> --apply <healthy-api> --wait` (it reconstructs each signed deploy from the pool's `signature`, `sigAlgorithm`, attachments and shard). If `selfReplayFaultHalted` is set, check `resetMarker` and the stores. A completed reset and catch-up clears the latch **automatically**; if it does not, the reset was disabled (`--no-self-replay-reset`), no finalised anchor existed, or the anchor already had its one attempt — then `POST /api/v1/autopropose/resume` is the explicit way out (it clears both the timer halt and the self-replay record, store-first). The exclusion is a liveness bound, **not the RC-b fix**: a peer block carrying the same deploy is still judged by this node's ordinary replay path |

### Recovering a diverged chain

### Running the self-replay drill

`tools/self-replay-drill.sh` runs the three recovery arms on a fresh three-validator devnet, driving
the devnet-only `--self-replay-injection` instrument (refused without `--dev-mode`):

```sh
tools/self-replay-drill.sh            # ~5–10 minutes; evidence under target/self-replay-drill/
tools/self-replay-drill.sh --keep     # leave the last network up for inspection
```

| arm | injection | what the run must show |
|---|---|---|
| 1 | `deploy:1` | the deploy-bearing block is refused; the attestation-only block is broadcast; `selfReplayFaultHalted` is false; finality advances; no reset |
| 2 | `all:2` | both builds are refused; `reset complete: rewound to`; `automatic post-catch-up resume`; the latch clears **without any POST**; the marker is null; finality advances |
| 3 | `all:2 --no-self-replay-reset` | the node halts, the height is frozen, `resetMarker` is null; `POST /api/v1/autopropose/resume` clears the latch and the node advances |

A run that does not find its own `[SELF-REPLAY INJECTION]` line exits 3 — nothing staged is not a
pass. The script writes `source-sha.txt`, the image digest, per-node logs and a `campaign.json`; pack
it with `tools/evidence-pack.py` after review. **A script run is tooling until the packed evidence is
committed**; the register rows close on the evidence, not on the script.

**The trigger (RC-B, the 274-phlo delta) is separate and still open.** It is a measurement only the
incident's validator can discriminate: `systemctl show -p Environment,ExecStart rnode` — in
particular `RNODE_CROSS_DEPLOY_BATCHING`, `RNODE_CROSS_DEPLOY_BATCH_VERIFY` and the effect-scheduler
mode — plus the binary digest. Batched play with verification off is a confirmed play/replay
divergence on the incident binary; the effect-scheduler cells were never measured. The recovery
above is not a fix for the trigger and must not be presented as one.

The divergence row is the recovery demonstrated for several heads with frozen finality, and it is worth
stating what it does and does not do, because **it is not a sync**.

- **It copies state.** `tools/reconcile-network.sh --restore-from-master` stops the whole network — the
  survivor included, because a filesystem-level copy of a live LMDB is a torn snapshot — and copies the
  survivor's *chain state* (`blockstorage`, `dagstorage`, `rspace/history`, `rspace/cold`) onto the other
  nodes. It **never copies identity**: a joiner holding the survivor's key would be an equivocator, and no
  agreement check would see it until the two later signed conflicting blocks.
- **It is a fiat, and the tool prints that before it applies.** The joiners adopt the survivor's view of the
  chain, including the blocks above the reconciliation point that only the survivor accepted — so running it is
  the operator choosing a winner. That is why the plan is printed first, why `--apply` is required, and why the
  tool refuses outright where it cannot **prove** its point: an attestation that does not verify, an ancestry
  walk that does not close, or a stake fraction that is not a strict supermajority all stop it at the plan
  phase.
- **The anchor is computed: the meet.** Every listed node is asked to **attest** the block it has finalised
  (`/api/v1/finality-attestation`, bound to a nonce the tool draws for the run, signed by the node's validator
  key), and every block the tool touches is fetched as the **preimage of its hash**
  (`/api/v1/block/{hash}/raw`) and verified: the bytes must hash to the claimed hash, and the signature must
  verify under the claimed sender. Both checks are the node's own rules, reached through
  `rnode verify-block` / `rnode verify-attestation`, so nothing here re-derives a rule the node owns — a
  second implementation that disagrees with the first is its own failure class. The reconciliation point is
  then **the deepest block a strict supermajority of stake has finalised** (`3 * stake > 2 * total` on
  integers, so exactly two thirds is not one), which tolerates the ordinary lag between honest nodes —
  measured on this net: three survivors reading finalised 102 / 97 / 110 — and can neither be dragged back by
  a laggard nor vetoed by one. Ancestry is checked by walking **verified** justifications; where the counted
  nodes' blocks are not on one branch, the walk steps down until they meet, bounded, and refuses at the bound
  rather than guessing below it. The tool prints the fraction it computed, the nodes it counted, and the ones
  it left out and why. It does not require every node to report the *identical* finalised block, which is
  not a property a producing chain has.
- **It states the snapshot it audits, and reports movement.** Section 1 prints
  `snapshot: MAXH=<n> taken at <utc>`; section 2 audits heights `0..MAXH`, and section 4 prints
  `(heights <meet+1>..<MAXH>; snapshot …)`. A producing chain legitimately advances while the audit
  runs: after section 4, and before either the plan or the apply path, the tool re-samples every node
  and prints `NOTE: <name> advanced <sampled> → <now> since the snapshot; the audit above covers only
  heights 0..<n>` for each node that moved. Movement is **not** a failure — the plan remains bounded to
  the snapshot — and section 10, which verifies finality and may read above `MAXH`, says so when it
  does. The tool also refuses to audit a subset: if a transport consumed the node table (the old `ssh`
  without `-n` defect), the rows read no longer match the rows listed and it exits 2 naming both counts.
- **Where nothing is finalised, you name the block.** A net with no usable finalised block anywhere is
  exactly the state where a computed anchor is impossible — there is nothing to meet *on*. It takes
  `RECONCILE_ANCHOR=<block hash>`: the block you know the net last agreed on. The tool
  checks only that your master holds it, says in the plan that this is **your** root and not a meet it
  computed, reports what each node claimed rather than resolving it, and enumerates what is above your point.
  Configure the joiners with `--sync-anchor <the same hash>` and the wipe path resyncs to it;
  `--restore-from-master` does not need the flag, because it copies the master's chain state. Nothing above
  your anchor is taken on trust either way: every block above it is validated, not installed.
- **Its equivocation check proves what it can.** Section 2 still **reports** a sender with two distinct blocks
  at one height, read from the block API's own `sender` field — one endpoint's word, and nothing is decided on
  it. Section 3 **proves** an equivocation where the artefacts reach: two distinct blocks by one sender at one
  height, *each fetched and verified*, with the sender read from the verified bytes rather than from the
  summary that suggested where to look. A proven equivocator's stake leaves the numerator **and** the
  denominator, which is the only way a pool may legitimately shrink — never by silence, because a threshold
  that drops when a validator goes quiet would let whoever can silence honest nodes finalise with a minority.
  The proof scans a bounded window of heights around the deepest attested block and says which, so the absence
  of a proof is read as a bound rather than a clean bill of health. A validator that is merely quiet, slow or
  absent keeps its weight: silence is not evidence. The on-chain slash is still the node's.
- **What it does not do.** It does not repair the discarded heads' deploys: they are enumerated **one record
  per unique block** — the block's own hash, the endpoints that served it, its accepted deploy count, and the
  **signatures of the deploys its merge rejected** (`rejectedDeploys`, base16; a deploy's id *is* its
  signature) — and their owners re-submit. The record is per block, not per observation: a block held by every
  node is one line, because `/api/blocks/{h}/{h}` answers per node and counting answers inflated the work list
  by the replication factor. It is also **not** the protocol answer, though the protocol answer now exists
  beside it: a node-side path that syncs to an agreed anchor is **built and measured** — `--sync-anchor`
  names the root *in the request*, the responder builds that block's fringe **and its whole ancestry**
  (the windowed catch-up pattern), and the **windowed catch-up** walks the gap upward, a wiped
  joiner 300 heights below the tip reaching it in 98 s with no drops
  (`spec/audit/evidence/n-anchor-drill/run-3-windowed-catchup.txt`). **The no-finality case** — a net with
  no usable finalised block anywhere — is recovered by
  `--restore-from-master`, measured on that exact state (meet at genesis, one head, identical per-height
  hashes, finality resumed on one hash: `spec/audit/evidence/n-reconcile-drill/restore-disarmed.txt`).
- **Two costs the state-restore tool still pays, stated rather than implied.** `--restore-from-master`
  hydrates the tuple space of every block from its root down to genesis, so it is **O(chain)**
  (`Requesting tuple-space data for 316 approved block state roots`, ~2.5 minutes on the control) —
  a checkpoint join does not pay this: it hydrates the anchor post-state and the certified validation
  window only.
  And the **sidecar stores a merge needs** (`mergeable-channel-cache`, `native-changes-cache`) are *not* part
  of the state a sync transfers, so a restored block regenerates them: either by extending the sync or by
  bounding that regeneration once, and that is an open decision rather than a defect. Neither is a recovery
  limit; both are what a restore costs.
- **It verifies the fourth clause, and refuses without it.** After restarting, the tool compares each height's
  **block-hash set** across the nodes (not their heights, where four nodes at zero are equal), and then
  requires every node to have **finalised past the reconciliation point**, on a block the nodes' own DAGs
  hold — a converged chain that cannot finalise is **not** a recovery, and the run exits 9 saying so rather
  than printing a reading that looks like success. Both assertions, and the four clauses, are in the tool's own
  output: `spec/audit/evidence/n-reconcile-drill/run-4-restore.txt`.
- **Nothing is deleted.** Data directories are moved aside or tarred before anything is removed, and the
  genesis inputs are preserved across it — a joiner without them cannot validate what it pulls.

What this shape gives up is nothing structural: with no stake above a quarter, the tolerance is
symmetric — the property a validator set needs before the *join and leave* questions can be answered on
it. The acceptance is in [Incident history](incident-history.md#four-equal-stakes-and-losing-a).

## Genesis

Built once with `scripts/localnet/keys.mjs` — which lives in the **quantum-os** repository, not this
one, as do `scripts/qos-cli/agent.mjs` and `scripts/localnet/pk.txt`. The operator inventory includes the following public genesis inputs and restricted configuration paths.
The faucet environment file is retained as a historical reference until the effective unit and
configuration are checked; the cutover evidence does not establish whether the signer moved.
Check the effective service configuration on the host without printing or publishing key values:

```
/var/lib/rnode/genesis/bonds.txt       4 lines: <65-byte pubkey> <stake>  (four validators at 250 each)
/var/lib/rnode/genesis/wallets.txt     9 funded REV addresses in the 2026-12-24 genesis
/etc/rnode/validator.key               node A's validator key        (0600 rnode:rnode)
/etc/rnode-d/validator.key             node D's validator key        (host A runs two validators)
/etc/rnode-c/validator.key             node C's validator key        (host B runs two)
/etc/rnode/faucet.env                  historical faucet signing-key environment file (confirm active reference)
/etc/rnode/686-recand.conf             node A's restricted network and dev deployer configuration
```

**Current trusted genesis (2026-12-24)**

`b8ff68fc33437e42528a340d8e69b13ccc4fc6be25b6bb8848362d7e77e38919`.

All four validators returned this block at height zero. The four bonds remain 250 each. Each of the
nine published test wallets receives 1,000,000,000,000 drops (10,000 REV) at genesis. These are
initial allocations. Current balances depend on subsequent activity. The [reset record](https://github.com/rhovision-org/rholo/issues/729#issuecomment-8029825884)
records the build, genesis, seed deploy and faucet settlement. The 2026-12-04 genesis
`c21611d1de2d748727489cca89fdaed7e9187f0235e7e10f41bff6ec6b7acdd3` is historical: the 2026-12-24
fresh-genesis rebuild carries the #762 ERTP changes and drops the old chain's balances and contracts.

The [client release manifest](../../../spec/audit/runbooks/client-release/testnet.json)
publishes the same operator pins in machine-readable form. Clients should take a reviewed
copy at a pinned repository revision and compare its network, shard and genesis with the
node before signing. An endpoint's response is an observation to compare against those
pins. A reset requires a reviewed manifest update. The binary digest identifies the
released artifact and cannot be measured from a node's version string.

Validate a proposed manifest with `python3 tools/check-client-release.py <manifest.json>`.
The checker validates its structure. The evidence links identify the operator record and
root verification. A root belongs in `roots` only after verification on the pinned chain.


The 2026-10-29 deployment used genesis
`133b1d307b1750129cf0cfb69c4c8f950da21c4e8db2a6a076464d0ccfd98d44`. Five additional
wallets in that chain received 10,000 drops each. The 2026-12-04 genesis corrects those inputs.
The legacy stores and verified backups were retained for recovery.

The 2026-10-24 hash
`c596bef4bb678b3ac0cdb931b5b6968653209ca40bc35b6fec0050254d479b26`
is historical; preserved old-chain evidence refers to that chain, not the rebuilt one.

Historical 2026-10-04 genesis hash `713c0ebb0eb4ce866ae118aa1177a498b4edb2d431dd8b77d28abcdd4da9ea91` (four bonds at 250). This is **not** the current testnet genesis.

**Node ids are deliberately not written down here.** A rebuild regenerates them — both changed twice on
2026-09-29 alone — so a page that pins them is wrong within the hour. Read the live ones per host from
`GET /api/status` → `address`.

The genesis block depends on the canonical inputs: bonds, wallets, parameters, contract
content **and the genesis ceremony identity**. Under the first-bond rule (Law 84), the
ceremony identity is deterministically the **first entry in bonds-file order**: its public key
is the block sender and its private key signs the blessed governance deploys. Nodes without
that identity refuse to create a new genesis unless the matching generated ceremony key
is available. Previously, using each node's local key could produce different genesis blocks
from otherwise identical inputs, as the `rnode-c` fork demonstrated.

A joining node must import the network's existing signed genesis rather than recreate it.
Use `--expected-genesis-hash` with the **full canonical genesis block hash from an independently
trusted network record**. The node refuses to enter Running when an imported or persisted
DAG starts with another genesis; this guard is **opt-in**, not an identity guarantee when the
flag is omitted. `--sync-anchor` identifies a recovery block, **not** the network genesis.

**The old single-bond hash is not reachable again**: the genesis content moved, so the same bond set
no longer gives the same block. The current hash is pinned above; the rebuild chronology and the
earlier hashes are in [Incident history](incident-history.md#genesis-identity-and-rebuild-churn).

### Rebuilding: the four things that are not obvious

A rebuild is a fresh data directory and a new genesis. These are the steps that are not obvious, each
one from the day's own failures:

1. **The data directory owns the shard.** `/var/lib/rnode/shard-id` is a marker. A directory stamped
   with one shard refuses to start under another — *"data directory /var/lib/rnode belongs to shard
   '/root', but this node is configured for shard '/playground'; remove the directory or fix
   `casper.shards`"*. Move the old directory aside; do not reuse it, and check the marker is gone
   before starting.
2. **A drop-in can override `ExecStart`.** `rnode.service.d/faucet.conf` does `ExecStart=` followed by
   its own line, so editing the base unit changes nothing — the node keeps running the old binary. Edit
   both, and confirm with `systemctl show -p ExecStart --value rnode.service` rather than trusting the file.
3. **The node identity lives in the data directory** (`node.key.pem`, 0600). A fresh directory generates
   a new `address`, and every joiner's `--bootstrap rnode://<id>@…` is then stale — they retry
   `PeerUnavailable` ten times and exit. Either copy `node.key.pem` into the new directory, or re-point
   the joiners.
4. **A fresh chain needs a finalized block before the faucet can transfer.** `POST /api/faucet` anchors on the last *finalized*
   block, and at genesis nothing is finalized: it answers *"Finalized fringe is not available."* Seed the
   first block with a direct deploy — `rnode --grpc-host <host> --grpc-port 40401 deploy --shard-id
   /testnet --phlo-limit … --phlo-price … <term-file>`, where the term is a **file path**, not a term
   string. After a finalized block exists, a configured, funded and eligible faucet can transfer;
   verify the resulting deploy settlement.

`rnode-health` is a monitor, not a keepalive: it writes a health snapshot and warns, and produces no
deploys, so it does not keep a quiet chain moving.

**Contract and governance content is genesis state too.** The blessed contract set and the governance
deploys are genesis *state*, so a change to any of them moves the hash exactly as a bond change does —
and unlike a bond change, nothing about it is obvious to a node operator. Publishing the master
directory's grant capability, for example, adds a registered capability and a native registry entry,
so every chain built after it has a different genesis hash. An existing net is untouched — its
genesis is already committed history — but a rebuilt data directory is a *different* chain, and a
node pointed at the old bootstrap will not join it. Any change under `casper/src/genesis/` belongs on
the hard-fork tracker before it lands.

A node id is **not** derived from the validator key — a rebuilt data directory gets a fresh node
identity — so every joiner's `--bootstrap` URI must be retargeted after a rebuild, and genesis
artefacts are produced once, at genesis.

Both nodes start with `--pos-multi-sig-public-keys <dave's pubkey> --pos-multi-sig-quorum 1`, which
puts **dave** — a `wallets.txt`-funded key that can actually pay phlo — into the trusted set at
genesis. That is what makes live admission possible: dave is the key that can `trust` others.
Give the same list to every node, or a joiner's own view of the genesis PoS spec will not match the
chain it is joining.

**This net sets bond parameters explicitly; none of them is a default.** The shipped defaults are
`bond-minimum 1`, `bond-maximum 9223372036854775807`, `number-of-active-validators 100`,
`epoch-length 10000` and `quarantine-length 50000` (`node/src/configuration/defaults.conf`). This net
runs `--bond-minimum 1 --bond-maximum 250 --number-of-active-validators 4 --epoch-length 10
--quarantine-length 10`. The active set (4) equals the number of bonds, so every bonded validator is
active — no top-N truncation to reason about. `--executor-share`, `--absence-slack` and
`--participation-grace` are also **genesis parameters** and are at their defaults here; every node must
agree on all of them or it will not join.

`--validator-private-key-path` (a file, not a flag value) works because the fix merged
2026-09-21; on older binaries it is silently ignored and the key must be passed inline.

### Genesis wallets

The 2026-12-24 genesis inputs hold **nine** entries, each allocated 1,000,000,000,000
drops (10,000 REV). The five additional public test-key accounts received only 10,000 drops
(0.0001 REV) on the previous chain. See [Genesis](#genesis). These are initial allocations,
not a proof of current balances or faucet availability.

| key | role on this net |
|---|---|
| `dave` (`7707a3e0…`) | Historically the faucet signer via `/etc/rnode/faucet.env`, and the trusted key seeded by `--pos-multi-sig-public-keys`. Verify the effective signer after the recandidate cutover; do not disclose the key value. |
| `deployer` (`3554e876…`) | A published test account allocated 10,000 REV in the December genesis. Check its current finalized balance before deploying. |
| the developer keys in `scripts/localnet/pk.txt` | Publicly known test accounts; the five corrected genesis allocations now each provide 10,000 REV. |

Throwaway development keys, published on purpose. Never use them for anything real. Users are not sent
here — they get REV from the faucet.

## Operating the nodes

```bash
systemctl status rnode                          # node A (also: rnode-d on host A, rnode-c on host B)
systemctl restart rnode
journalctl -u rnode -n 50                       # `systemctl log` is not a command
systemctl list-timers rnode-health.timer        # monitoring
journalctl -t rnode-health -n 20                # health warnings only
```

Rebuild / re-key (the whole network):

```bash
# node A — the genesis master. Example using the active chain identity and recorded genesis parameters;
# verify the effective systemd unit/drop-ins and restricted config before using it.
# the bond parameters are genesis inputs, so changing any of them gives a different genesis.
rnode --profile docker run -s --dev-mode --propose-on-deploy --no-upnp --network-id testnet-b8ff68fc33437e42 \
  --host 164.90.140.144 \
  --protocol-port 40400 --api-port-grpc-external 40401 --api-port-grpc-internal 40402 \
  --api-port-http 40403 --discovery-port 40404 --api-port-admin-http 40405 \
  --data-dir /var/lib/rnode \
  --bonds-file /var/lib/rnode/genesis/bonds.txt \
  --wallets-file /var/lib/rnode/genesis/wallets.txt \
  --pos-multi-sig-public-keys <dave pubkey> --pos-multi-sig-quorum 1 \
  --epoch-length 10 --quarantine-length 10 \
  --bond-minimum 1 --bond-maximum 250 --number-of-active-validators 4 \
  --validator-private-key-path /etc/rnode/validator.key
# a joining validator: same flags minus -s, its own ports/data-dir/key, plus
#   --bootstrap rnode://<A's id from /api/status>@164.90.140.144?protocol=40400&discovery=40404
# D: ports 414xx, --data-dir /var/lib/rnode-d, --validator-private-key-path /etc/rnode-d/validator.key
# B: host B, ports 404xx, /var/lib/rnode, /etc/rnode/validator.key
# C: host B, ports 414xx, --data-dir /var/lib/rnode-c, /etc/rnode-c/validator.key
#
# --attest-on-new-blocks is ON by default; the control is the opt-out --no-attest-on-new-blocks.
```

The network ID must agree in both the protocol server and client configuration sections;
use the same genesis-derived value in every validator and observer. Use only one standalone flag
form, not both short and long forms. The initial December cutover rolled back when both forms
were supplied; the corrected effective startup arguments passed the boot probes.

There is **no `--no-autopropose` flag** — you omit `--autopropose`. (`tools/devnet.sh` accepts
`--no-autopropose` because that is *its* CLI; it only omits the node flag.) Passing it makes the
node exit 1 in a restart loop. The production-mode matrix and the finality consequences of an idle chain
are in [Operating the node](operating.md#block-production-modes).

## Adding a node (observer)

An observer is any node without a bonded key. It replicates the chain and can be started
anywhere:

For releases with independent recovery replay, obtain the network's
canonical **public** `bonds.txt`, `wallets.txt` and genesis parameters from the operator.
Keep those files outside the new, empty data directory. The signed genesis contains
the block history, but native PoS descriptors and initial vault balances are also needed
to reproduce its state when rebuilding missing sidecars. A genesis hash pin checks
identity; it does not provide those inputs. Do not supply a validator private key or
copy an existing chain database for this observer procedure.

```bash
rnode --profile docker run --dev-mode --no-upnp \
  --host "<its-ip>" --api-host 127.0.0.1 --data-dir "<new-empty-data-dir>" \
  --network-id testnet-b8ff68fc33437e42 --shard-name testnet --parent-shard-id / \
  --bonds-file "<public-genesis-dir>/bonds.txt" \
  --wallets-file "<public-genesis-dir>/wallets.txt" \
  --pos-multi-sig-public-keys "<dave pubkey>" --pos-multi-sig-quorum 1 \
  --epoch-length 10 --quarantine-length 10 \
  --bond-minimum 1 --bond-maximum 250 --number-of-active-validators 4 \
  --expected-genesis-hash "<independently-trusted-full-genesis-hash>" \
  --bootstrap "rnode://<A's node id from /api/status>@164.90.140.144?protocol=40400&discovery=40404"
```

The public files, multisig and parameters must match the original genesis configuration,
not a later validator set. Record their checksums with the binary/source identity. A
`regenerated mergeable channels ... replay computed ... instead of ...` failure naming
genesis is a reason to check these inputs; do not bypass the hash comparison. See
[Genesis](#genesis) and `casper/src/genesis/mod.rs::genesis_descriptors_from_config`.

The generalised procedure — prerequisites, the firewall rule below, the genesis ceremony, live
admission and recovery — is [Running a node: testnet now, mainnet later](validator-observer-setup.md).
This section records **this live net's own run**.

The historical genesis-only run logged these markers in order (it used the approved-genesis
fringe):

```
INFO [casper.engine.NodeSyncing] Blocks for approved state added to DAG.
INFO [casper.engine.NodeSyncing] LFS state is successfully restored.
INFO [casper.engine.NodeLaunch] Making a transition to Running state.
```

The current checkpoint join logs the certificate acceptance instead — the anchor, the signing stake,
the published headers, the one downloaded genesis body and `replayed none` — and does not replay
non-genesis history. The historical genesis-only join took about 15 seconds and ~19 MB; that
measurement does not bound a mature-chain join, whose cost is the header walk plus the certified
window hydration.

See the [source-pinned public-genesis recovery evidence](../../../spec/audit/evidence/n457-public-genesis-20261029/README.md) for the missing-input refusal and the limits of the current mature-history campaign.

**Bootstrap reachability and LFS.**
The earlier height-1 run only restored the approved genesis fringe. A subsequent fresh join
of the populated chain stalled at `h=0` after receiving the finalized fringe, store items and
block gossip. A controlled A/B at height 58 (same binary `2745dbb3`, same chain, same flags)
isolated the joiner's inbound firewall rule as the cause:

| Allowed inbound peers on the joiner | Observed result |
|---|---|
| All validators (A in nyc3 and B in ams3) | Joined at `h=58` with `peers=5`, entered Running, and followed deploy 58 → 59 |
| Bootstrap only | Stalled at `h=0` despite `peers=6` and incoming gossip; LFS timed out after three 30 s rounds |

For that revision, the joiner needed inbound protocol and discovery traffic from every validator
on its configured ports. The ancestry walk now
uses its configured bootstrap, which must be able to deliver replies. Full peer connectivity still
matters for discovery and post-sync consensus; the historical all-validator requirement above
is not the current ancestry-request selection rule.
A nonzero `peers` count in `/api/status` does **not** demonstrate reverse reachability.
Check `ufw status verbose` and the host/provider firewall **before** attributing a stalled
join to LFS or genesis. Limit allowed sources to the known validator peers; there is no
reason to expose administrative APIs or unrelated ports.

That October 25 comparison isolated reachability. The later October 27 logs also exposed
duplicate-driven ancestry request amplification; the current mechanism and bootstrap selection
correct that. The [native historical-chain record](../../../spec/audit/evidence/n479-native-join-20261029/README.md)
separates those mechanisms, private acceptance, and the current live failure. The walk had
a separate latent defect: it consumed a key before validating the received block hash,
so a refused body could strand the key in `Received` and prevent retries. The fix checks
membership and content hash before updating state, retries `Received` keys, and records the
`init/requested/received` breakdown (Law 81). The 28-block in-process join
and local reset regression passed ([evidence](../../../spec/audit/evidence/n457-mature-join-20261025/README.md)).
The later hash-specific request/delivery diagnostic is on `dev`; the asymmetric firewall regression
and live re-check are in [Incident history](incident-history.md#testnet-rebuild-and-receiver-exhaustion). A joiner's trust boundary is
described in [what a joining node trusts](../spec/trust-model.md): content is checked,
but finality is not thereby proven.

If inbound access from the entire validator set cannot be established, an observer can
instead be seeded from a synced node's data directory and reconnect:

```bash
# on the synced node (A) — the chain was ~1.3 MB at 109 blocks in the recorded run
tar czf /tmp/seed.tgz -C /var/lib/rnode --exclude=node.key.pem --exclude=node.certificate.pem .
# on the new node
tar xzf /tmp/seed.tgz -C /var/lib/rnode-c
```

Excluding the two identity files is the load-bearing part: keeping them would hand the observer the
seed node's node id, and peers would see two nodes claiming one identity (and every joiner's
`--bootstrap` would then be ambiguous). With a fresh identity it logs `Reconnecting to existing
network… republished CURRENT_ROOT at the latest accepted block <hash>` and follows from there —
verified by a faucet deploy that took the net 28 → 29 and the observer with it.

## Adding a validator — what to watch

Adding one is supported. The three blockers that once justified refusing it are fixed, and the join/leave
rows A2.1–A2.4 pass on this net; the evidence is
[the acceptance specification](../spec/testnet-acceptance.md) §3.2, which owns that question.

What still bites when a validator is added, and is worth knowing before you try:

- **a bonded key needs a running node.** The pool counts its stake whether or not anything is producing
  with it, so a bonded key with no node dilutes everyone who is contributing rather than merely failing to
  help. Run that node with `--propose-on-deploy`.
- **the pool shape decides how much can be lost.** Each of the four holds 250 of 1000; a joiner at the cap
  takes the pool to 1250 with everyone at 20 %, which still tolerates any single loss. There is no
  inactivity leak and no eviction, so an absent validator's stake goes on counting until it speaks again.
- **two funding prerequisites and one ordering rule**, all in
  [Onboarding an observer into the validator pool](#onboarding-an-observer-into-the-validator-pool): the
  trusted key pays for its own `trust` deploy, the newcomer's vault must cover its stake, and only a
  trusted key can confer `trust`.

## Onboarding an observer into the validator pool

The generalised procedure — the admission routes, the funding prerequisites and a verified transcript — is
in [Running a node: testnet now, mainnet later](validator-observer-setup.md).
What follows is this net's version, with the keys and addresses actually in play here.

**Public validators on home or dynamic-IP hosts:** configure reachability *before* bonding. A bonded
validator that is unreachable is silent stake and can stall finality. Use a static-IP VPS (recommended:
WireGuard tunnel), a DNS name as `--host`, or `--host` unset with `--dynamic-ip` (peer-observed
endpoint corroborated by the external probe updates in place; the probe-only fallback needs a service
manager configured to restart the node); the three setups and their trade-offs are in
[the setup guide §3](validator-observer-setup.md#dynamic-ip-home-hosts-and-public-validators). An IP
change does not require re-`trust` or re-`bond` — identity is the validator key, not the address.

The implementation models the full lifecycle natively (`rholang/src/native_state.rs`):

> **observer** — any key that is not bonded · **trusted** — admission into the validator
> stakeholder group; only a trusted key may bond · **bonded / pool** — a bond within
> `[minimum, maximum]`, deducted from the validator's REV vault · **active** — the consensus set,
> recomputed only at an epoch boundary: the whole eligible pool when it fits under
> `number_of_active_validators`, otherwise a seeded **stake-weighted** draw from it (`select_active` —
> proportional to stake, *not* a ranking) · **withdrawing** — deactivation, stake escrowed until the quarantine deadline ·
> **removed** — `slash`/`untrust`, stake confiscated. What each state earns and risks:
> [Validator economics](validator-economics.md).

Bonding is done through the `rho:rchain:pos` **system process** (native methods `bond`,
`withdraw`, `trust`, `untrust`, `getBonds`, `getActiveValidators`). There is no CLI or HTTP
endpoint for it: it is a deploy. `bond` takes the *caller's own* `rho:rchain:deployerId` as an
unforgeable capability, so **a key can only bond itself** — nobody can bond it on its behalf.

`native_state.rs::bond` enforces, in order:

| check | failure string |
|---|---|
| not already in pool/active | `Public key is already bonded.` |
| **is trusted** | `Validator is not trusted: observer admission is required before bonding.` |
| `minimum ≤ stake ≤ maximum` | `Bond is less than minimum (…)` / `greater than maximum (…)` |
| `vault_balance ≥ stake` | `insufficient funds to bond … (have …)` |

### Two admission routes

**(a) At genesis** — `bonds.txt`, plus `--pos-multi-sig-public-keys` to pre-trust keys that are
not themselves bonded. `trusted` is seeded as *genesis bond keys ∪ that list*. Changing either
means a **new genesis and a new chain**.

**(b) Live, on a running chain** — a trusted key confers trust, then the newcomer bonds:

```
1. a trusted key deploys        pos!("trust", [*deployerId, "<newcomer 65-byte pubkey>".hexToBytes(), *ret])
2. the newcomer deploys         pos!("bond",  [*deployerId, <stake>, *ret])      # 1..250 here
```

Two funding prerequisites, both easy to miss and both **verified working here** (the general form, with
the reasoning, is upstream):

- the **trusting key must hold REV**, because it pays for the `trust` deploy's phlo from its own vault. A
  genesis-trusted key that is not in `wallets.txt` cannot deploy at all — which is why **dave** is the
  trusted key on this net (`--pos-multi-sig-public-keys`);
- the **newcomer must hold REV ≥ stake**, because the bond is deducted from its vault.

Funding either one is an ordinary transfer. There is **no `pos` method to read a vault balance**: the
native dispatcher implements `getBonds`, `getActiveValidators`, `getTrusted`, `getDelegations`,
`bond`, `withdraw`, `trust`, `untrust`, `delegate` and `undelegate` — and **no balance read** — so
`pos!("getBalance", …)` fails with
`pos: unknown method getBalance` (`rholang/src/system_processes.rs`). A balance read has to go through
the REV vault contract, or a client macro that wraps it — not `pos`. The terms this net uses are below.

### The exact terms

Every term must bind the names it uses — a raw deploy/eval does **not** get `return` for free
(the browser and macro path adds it via `wrapProgram`, which merges
`new return, stdout(\`rho:io:stdout\`), …zfa/grant/verify/fuse… in { … }`). Omitting it fails
with `Top level free variables are not allowed`.

```
// read the pool (works today)
new return, pos(`rho:rchain:pos`), ret in {
  pos!("getBonds", [*ret]) | for (@b <- ret) { return!(b) }
}
// → four entries, one per validator, each {"ExprInt":250}

// read the consensus set (works today)
new return, pos(`rho:rchain:pos`), ret in {
  pos!("getActiveValidators", [*ret]) | for (@v <- ret) { return!(v) }
}
// → {"expr":[{"ExprSet":[…four ExprBytes…]}]}

// confer trust on a newcomer (deploy signed by a trusted, funded key)
new return, pos(`rho:rchain:pos`), deployerId(`rho:rchain:deployerId`), ret in {
  pos!("trust", [*deployerId, "<65-byte hex pubkey>".hexToBytes(), *ret]) |
  for (@r <- ret) { return!(r) }
}

// bond yourself (deploy signed by the newcomer; stake 1..250 on this net)
new return, pos(`rho:rchain:pos`), deployerId(`rho:rchain:deployerId`), ret in {
  pos!("bond", *deployerId, 100, *ret) | for (@r <- ret) { return!(r) }
}

// withdraw (a request: the bond leaves the pool at the next epoch boundary, then is escrowed)
new return, pos(`rho:rchain:pos`), deployerId(`rho:rchain:deployerId`), ret in {
  pos!("withdraw", *deployerId, *ret) | for (@r <- ret) { return!(r) }
}
```

Deploy them with:

```bash
# `--grpc-host`/`--grpc-port` are GLOBAL options, so they go BEFORE the subcommand. Put them after
# it and the CLI exits with `unexpected argument '--grpc-host' found` and prints jemalloc statistics
# on the way out, which reads like a crash. On the node's own host, omit both.
rnode --profile docker --grpc-host 164.90.140.144 --grpc-port 40401 deploy \
  --phlo-limit 90000 --phlo-price 1 --shard-id /testnet --private-key <hex> term.rho
# (D: 41401 on host A.  B: 40401, C: 41401, both on host B.)
rnode --profile docker --grpc-host 164.90.140.144 --grpc-port 40401 deploy-status \
  --deploy-signature <deployId>
```

Two easy-to-miss details:

- `--shard-id /testnet`, or the node answers
  `Deploy shardId '' is not a member of this node's shards: [/testnet]`;
- `--valid-after-block-number <current height>` **only on a binary built before 2026-09-21** — the
  current testnet binary is anchored at the node's height automatically. If `deploy-status`
  answers `notProcessed / Unknown`, the deploy was swept from the pool as expired.

## Status

| | |
|---|---|
| Shape | four bonded validators at 250 each, pool 1000, two per host, all four attesting |
| Losing one | **survivable** — historical public run: with A stopped the other three held 75 % and kept finalising (f 65 → 90). The exact December release also finalized with one validator offline in isolated N4 (95.6 s); the returning validator confirmed the same deploy. |
| Losing two | 50 % is not a quorum, so finality stops until one of the two speaks again *(arithmetic on this shape, not measured)* |
| Losing all four | production stops, state sits on disk; start them and the chain resumes |
| Last verified on this chain | 2026-12-25, on `9c108dc2`: after the [height-17 stall](https://github.com/rhovision-org/rholo/issues/789), all four validators restarted on their existing data, finalized two test deploys and agreed on the finalized block at height 25. [Evidence](https://github.com/rhovision-org/rholo/issues/789#issuecomment-8067002965). Before that, 2026-12-24: fresh genesis from `dev` `c3e15ee8`; all four validators on the new binary agree on network id, genesis and finalized height; a seed deploy and a faucet drip settled `finalizedSuccess`; the public HTTPS endpoint and the rhobot-2 observer follow the new chain. [Evidence](https://github.com/rhovision-org/rholo/issues/729#issuecomment-8029825884) |

The measurements behind each row, the blockers that were fixed to make them true, and the regressions
found along the way are in [Incident history](incident-history.md) and
[the acceptance specification](../spec/testnet-acceptance.md).

### Genesis wallet units — preflight before rebuilding

Wallet amounts are **drops**, not REV: `1 REV = 100,000,000 drops`.
For an allocation of **10,000 REV per account**, the `wallets.txt` entry
must contain **1,000,000,000,000 drops**. A literal `10000` funds only
`0.0001 REV`, insufficient for a normal deploy's phlo precharge.

On 2026-10-29 the previous four-validator genesis was inspected on both
hosts: four validator vaults contained `1000000000000` drops each, but
five quantum-os example accounts contained only `10000` drops each.
The historical claim that those five accounts received 10,000 REV is
incorrect. Changing a local genesis input file **does not change the
already-running chain**. Correct funding requires on-chain transfers
from funded accounts or a coordinated new genesis; neither is done by
this check.

Before any future genesis build, run:

```sh
python3 tools/verify-testnet-wallets.py /path/to/genesis/wallets.txt --minimum-rev 10000
python3 tools/test-verify-testnet-wallets.py
```

Do not proceed if the first command fails. This verifies the public
testnet's intended **minimum** allocation for every listed account;
it does not fund accounts, sign transactions or modify chain state.

## Using it from quantum-os

The room agents and the playground both take a node URL, so pointing them at this net is one flag:

```sh
# the qos-cli agents (facilitator, observer) talk to whichever node the room is on
node agent.mjs --rnode https://testnet.rhobot.net …

# the playground's console takes the same thing interactively
/rholang rnode https://testnet.rhobot.net
```

That is the whole integration. The agents sign with a local key and read each term's return value out of
the registry result slot — the same path the verified transcripts on this page were produced with.

## Housekeeping

- Snapshots/rollback: unit files are backed up in place (`rnode.service.bak-<epoch>`), node binaries as
  `/usr/local/bin/rnode.old-<sha>`, and each rebuild left the previous data dir as
  `/var/lib/rnode.bak-<timestamp>`. The genesis files are the source of truth and are tiny; those old
  data dirs (4.5 MB each) can be deleted once the new chain is confirmed.
- Firewall: `ufw` allows `22`, `40400`, `40401`, `40403`, `40404`, `40405`, **the `414xx` family
  (`41400`–`41405`, with `41404/udp`)**, plus `80`/`443` on A. The `414xx` ports are what nodes D and C
  listen on and what the deploy table above publishes.
  Nothing else — the old rhobot box's 36-rule ruleset was pruned to what actually has listeners.
- Certificates renew via `certbot.timer` on A (nginx authenticator), first expiry 2026-12-20.
- To move the testnet to another host: copy `bonds.txt`, `wallets.txt`, the validator key and the
  static musl `rnode` binary. The binary is self-contained (no Docker, no runtime deps).

**A merge write-loss at an epoch boundary is fixed, and carrying the fix needs a rebuild.** The
merge now reports and logs a rejected chain instead of dropping it silently; read
`journalctl -u rnode | grep 'merge:'` on a stall or a state surprise. Because `rejected_deploys` is
part of the hashed block body, a chain that ran with the old rule must be rebuilt from genesis. The
cause, the evidence and what the fix does not repair are in
[Incident history](incident-history.md#k8-write-loss-at-an-epoch-boundary) and
[block merging](block-merge.md).
