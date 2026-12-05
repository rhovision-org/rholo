# Release-campaign red-team audit — 2026-12-05

**Review only. This document closes no gate, authorises no release, and is not a waiver.** It
attacks the mechanics of the release-claim campaign: how the local arms are run, classified,
recorded and read. Claim *design* was audited on 2026-11-19
([`release-campaign-red-team-20261119.md`](release-campaign-red-team-20261119.md)); that review is
cited where it already covers a finding, not repeated.

The standard is [`gate-terms.md`](../../docs/src/spec/gate-terms.md) and
[`gate-measurement.md`](../../docs/src/spec/gate-measurement.md): a witness that cannot fail is not
a witness, **PRECONDITION is never PASS**, and a record check is not a campaign.

## Method and authority

- **Static read** of every local harness (`tests/release-claim-1..7.py`, `tests/release_claim_common.py`,
  `tests/admission-finality-stall.py`, `tests/consensus-partition-rejoin.py`,
  `tests/consensus-restart-under-load.py`, `tools/bond-leave-campaign.py`, `tools/stall-campaign.py`)
  and every predicate they feed.
- **Record replay**: every committed `claim.json` read through its current predicate; the tracker's
  reading compared with the newest scratch record.
- **Offline mutation matrix**: the existing tables in `tests/test_release_campaigns.py` and the
  predicate suites, plus the gaps identified below.
- **The recorded 2026-12-05 timeline** from `target/arms/` and `target/final/` (scratch, not
  evidence) and the committed records under `spec/audit/evidence/`.
- **Live environment observation** (`docker ps -a`, `ss -ltn`, `uptime`, `ps`) at the time of the
  audit.

The candidate state at audit time: `origin/dev` `01cc83a8ab` (contains #739, the RC-6 audit fix);
the two harness commits are on `fix/rc-stall-arms` (`ecb01a939c`, `983151c6c7`), rebased but not
merged. The image used for the measured runs embedded the commit string, so every commit moves the
binary digest; the two observed families are `0bf30e35…` at `9e82eab06b` and `259ead2c…` at
`01b325e5fa` (a Python-only commit).

## What the campaign measured today

| time (UTC) | arm | recorded | disposition |
|---|---|---|---|
| 17:02 | RC-1/local, RC-2/local, RC-3/local, bond-leave consumers | `fail`/`not run` on port bind | environment; not a node result |
| 17:08 | RC-2/stall-denominator | `pass` at `9e82eab06b` | harness fix from `9e82eab06b`; valid for that harness |
| 17:15 | RC-4/local | `pass` at `9e82eab06b` | same code later failed; not a regression |
| 17:21 | RC-6/local | `fail`, audit `DISAGREE` | real node defect; fixed by #739 on dev |
| 17:26–17:40 | RC-1/local, bond-leave consumers, RC-2/local, RC-3/local, RC-3/stall | retries; RC-2/local `fail` once | partition control race, fixed by `983151c6c7` |
| 17:47–17:49 | RC-1/local | `pass` at `01b325e5fa` | current |
| 17:49–18:04 | RC-1/bond-leave | `not run`: newcomer bond absent | fixed 600 s window; not a code regression |
| 18:10 | RC-2/local | `pass` at `01b325e5fa` | current |
| 18:10–18:18 | RC-2/stall, RC-3/local, RC-3/stall | `pass` | current |
| 18:18–18:25 | RC-4/local | `fail`: timeout, no certificate, no boot trace | fixed 240 s window; not a code regression |
| 18:26–18:34 | RC-5/local, RC-5/transport, RC-6/local | two `pass`, RC-6 `fail` | RC-6 fixed on dev, not in the measured commit |
| all day | RC-7/local | not measured | old image unavailable |

**The "3 then 5" is not an oscillation of the node.** Three original failures were two harness
model defects and one real node bug. The later five were: one fixed-window campaign failure
cascading to three arms, one fixed-window restart timeout, the still-unfixed RC-6 on the measured
commit, and one transient port environment. The binary digest differences between the runs are
explained by the embedded commit string (F21), not by a Rust change.

## Findings

Each finding states severity and class, then evidence and a reproduction. Disposition is the
priority in the remediation table at the end.

### Classification of failures

**F1 — [Critical] [false-negative, process] Every claim runner turns environment and harness
failures into a claim `fail`.**

- `tests/release-claim-1.py:399`, `release-claim-2.py:399`, `release-claim-3.py:313,426`,
  `release-claim-4.py:410`, `release-claim-5.py:612`, `release-claim-6.py:246`,
  `release-claim-7.py:228` catch `Exception` and finish `"fail"`.
- Evidence: `target/arms/log-RC-1-local.log` (`Bind for 0.0.0.0:40403 failed`),
  `log-RC-2-local.log`, `log-RC-3-local.log` (`43402`), `log-RC-1-bond-leave.log` (`40402`). All are
  recorded as claim failures/`not run`, never as environment.
- Reproduction: `grep -n "except Exception" tests/release-claim-*.py` and
  `grep -n "Bind for 0.0.0.0" target/arms/log-*.log`.

**F2 — [Critical] [false-negative] The bond-leave arm's own defect shape becomes `not run`.**

- `tools/bond-leave-campaign.py:225-244` defines `deploy_status` as `ProcessedWithSuccess`, and
  `:579` records `bond_settled: True`; the activation scan at `:581-608` raises when the bond never
  appears. `tests/release_claim_common.py:1250-1268` turns any campaign error into `ClaimError` and
  the runner stores `not run`.
- Evidence: `target/final/run/RC-1/bond-leave/claim.json` is `not run` with
  `"the newcomer's bond never appeared in a block's bonds"`; the same campaign passed at
  `9e82eab06b` (`target/arms/bond-leave-campaign/result.json`, activation height 30).
- A settled-bond-with-no-activation is the RC-1 fail shape, yet the arm cannot emit `fail` for it.

**F3 — [High] [false-negative] RC-4/local treats a fixed-window timeout as a safety `fail` and
does not require a victim boot trace locally.**

- `tests/release-claim-4.py:325` passes `--window 240`; `:358-408` stores a certificate absence or
  timeout as `fail`; `:119-141` evaluates boot traces only when present and `:146-180` makes the
  missing-trace problem public-only.
- Evidence: `target/final/run/RC-4/local/claim.json` reasons name the missing certificate and
  `"evidence-insufficient: victim 1 carries no boot trace"`; the same arm passed at `9e82eab06b`.

**F4 — [High] [false-negative, tracker] A `fail` without a trace reads as missing evidence, not as
an unsafe point.**

- `tools/build-mainnet-gates.py:607-658` maps a trace-less `fail` to `evidence-insufficient`.
  RC-6's real defect (audit `DISAGREE`) therefore reads as missing evidence, not as a false
  predicate.
- Evidence: `python3 tools/release-check.py check --claim RC-6 --record target/final/run/RC-6/local/claim.json`
  includes `"evidence-insufficient: the failure carries no decision trace"`.

**F5 — [High] [provenance] A `not run` record can carry no provenance.**

- `tests/release_claim_common.py:1250-1268` sets provenance only after `payload["ok"] is True`.
- Evidence: `target/final/run/RC-1/bond-leave/claim.json`, `RC-2/validator-set/claim.json`,
  `RC-4/returner/claim.json` all carry `provenance: {}`.

### Windows and scheduling

**F6 — [Critical] [flakiness] Fixed wall-clock windows govern host-speed-dependent work.**

- Bond-leave certificate 420 s (`tools/bond-leave-campaign.py:560`), activation 600 s (`:583`),
  payout 600 s (`:678`); RC-4 restart 240 s (`tests/release-claim-4.py:325`); RC-1 acceptance 240 s
  (`tests/release-claim-1.py:300`); partition base window 150 s
  (`tests/consensus-partition-rejoin.py:723`).
- The two good models in the tree are the healing window
  (`tests/consensus-partition-rejoin.py:37-39,343-350`) and the stall-episode window derived from
  the gate's partition (`tests/admission-finality-stall.py:505-552`).
- Evidence: bond-leave passed at `9e82eab06b` and failed under load at `01b325e5fa`; RC-4 did the
  same. Neither is a code change between the commits.

**F7 — [High] [process] Window derivation is not recorded.**

- Only the stall harness records `window_s`, `refusals_needed`, `partition`, `episode_after_s`.
  RC-4 and bond-leave records carry no floor, ceiling, measured interval, gap or margin, so a
  timeout cannot be told from a protocol limit apart from host speed.

**F8 — [Critical] [flakiness, process] Port and name collisions are structural.**

- `tests/release_claim_common.py:259-265` expands a base by 1000 per validator. Overlaps:
  `acceptance` (RC-1/RC-2, `tests/release-claim-1.py:366`, `release-claim-2.py:357`) and
  `restartload` (RC-4, `release-claim-4.py:298`) both default to 40402/40403/40405; bond-leave
  defaults to the same range (`tools/bond-leave-campaign.py:45-53`) and its validator 3 holds 43402,
  colliding with RC-3 (`release-claim-3.py:307`); stall and RC-7 mixed both use 44403/44405/44402
  (`tools/stall-campaign.py:36-39`, `tests/release-claim-7.py:386-388`); RC-6 (`release-claim-6.py:214-216`)
  and the RC-5 transport arms (`tests/release-claim-5.py:399-445`) overlap at 58403.
- Evidence: the three port-bind failures at 17:02–17:15 match the bond-leave ladder exactly.

**F9 — [High] [process] One campaign feeds three arms and one failure cascades.**

- `spec/audit/release-claims.json` binds RC-1/bond-leave, RC-2/validator-set and RC-4/returner to
  the single `ok` at `tools/bond-leave-campaign.py:525-827`.
- Evidence: the activation failure appears in all three `target/final/run/.../claim.json` records
  although only RC-1/bond-leave's subject was reached.

**F10 — [High] [process] The image tag and devnet up-state are shared.**

- `tools/devnet.sh:20` defaults to `rnode:local`; `:984` hardcodes `target/devnet-up-state` per
  checkout. `tests/release_claim_common.py:526-548` checks only the image revision label and a clean
  tree, not the image digest, tag owner or up-state age.

**F11 — [High] [process] There is no environment gate, lock or teardown verification.**

- `tests/release_claim_common.py:503-565` has no load ceiling, port registry, campaign lock or
  residue check. At 19:24 the audit found four `bondleave-*` containers up 49 minutes with no
  campaign driver, load average 16–34, and the 404xx–434xx ports held; they were removed during the
  audit. `--keep` (`tools/release-check.py:127-128`) leaves exactly this state for the next arm.

### Predicates

**F12 — [Critical] [false-positive] `bond_settled` is not finality.**

- `tools/bond-leave-campaign.py:225-244,579` sets `bond_settled: True` on `ProcessedWithSuccess`;
  `tests/release_claim_common.py:1291-1327` accepts the boolean. A processed-but-unfinalised bond
  passes that component.

**F13 — [High] [false-positive] RC-1 checks a subset of settlements and does not cross-check the
label.**

- `tests/release-claim-1.py:201-235` builds `confirmed` only from rows that already carry the right
  stage and flag; a row with `settlementConfirmed: true` on a non-final stage is invisible, and
  `blockHash`/`blockNumber` are not type-checked.

**F14 — [High] [false-positive] RC-2 does not validate containment identity.**

- `tests/release-claim-2.py:103-130` checks `answers` but never requires a 64-hex `hash`, an integer
  `height`, or a row validator in the at-or-above set. A row with a missing hash and all
  `finalized: true` answers passes.

**F15 — [High] [false-positive] RC-3 trusts a stored `disagreement` flag and ignores public state
traces.**

- `tests/release-claim-3.py:82-98` fails only when the stored flag is truthy; `:380-431` computes it
  in the runner. The public arm stores `state_traces` but `_check_baseline` never requires them.

**F16 — [High] [false-positive] RC-4 locally accepts a missing victim boot trace; the returner
requires none at all.**

- `tests/release-claim-4.py:119-141` evaluates traces only if present; `:178-180` is public-only.
  `tests/release_claim_common.py:1419-1443` never requires a boot trace for the returner.

**F17 — [High] [false-positive, provenance] RC-7's "two distinct binaries" is trivially satisfied.**

- `tests/release-claim-7.py:150-151` requires only that the digests differ. Because
  `node/src/web/version_info.rs:15` embeds `GIT_HEAD_COMMIT`, any commit — including a Python-only
  one — changes the digest. Observed `0bf30e35…` vs `259ead2c…` across a harness-only commit.

**F18 — [Medium] [false-positive] Stall predicates accept partial coverage and missing baselines.**

- `tests/release-claim-3.py:165-198` accepts any validator row that moved and compares baseline
  rows only when both values are integers; `tests/release-claim-2.py:169-193` depends on stored
  series with the same gap.

**F19 — [Critical] [false-positive, provenance] The tracker reads unverified records and selects by
`finished_at`.**

- `tools/build-mainnet-gates.py:539-552` loads every `claim.json` with no manifest/digest check;
  `:700-701` selects the newest by `finished_at`; rehearsal records are not excluded; an invalid
  newest record is not a fallback trigger.
- Evidence: `python3 tools/release-check.py list` currently reports RC-6 `safe@2315ef3`, while the
  newer scratch record at `target/final/run/RC-6/local/claim.json` checks `fail` with the audit
  `DISAGREE`.

**F20 — [High] [process] Scratch visibility is hardcoded to one directory.**

- `tools/release-check.py:32,84` scans only `target/release-claims`. Today's runs are under
  `target/final/run/` and `target/arms/run/`, so `list` shows no scratch disagreement and no `*`.

### Provenance and process

**F21 — [High] [provenance] Source and binary pins are not independent.**

- The commit string is baked into the binary (`node/src/web/version_info.rs:15`, emitted by
  `node/build.rs`), so `binary_sha256` is a function of `source_sha` plus build inputs. RC-7 treats a
  digest difference as compatibility evidence; the two observed digests differ only in the embedded
  commit.

**F22 — [Medium] [provenance] `image_id` is a container ID; apt packages are unpinned; there is no
double-build check.**

- `tests/release_claim_common.py:349-366` labels `docker inspect -f '{{.Id}}' <container>` as
  `image_id`. `docker/rnode/Dockerfile` installs `protobuf-compiler`, `libprotobuf-dev`,
  `ca-certificates` and `curl` without versions. No tool builds the same source twice and compares.

**F23 — [High] [process] There is no attempt or stability policy, and CI runs no release arms.**

- No record carries `campaign_id`, `attempt`, `attempts_planned` or `flakiness_rate`;
  `grep -rn "release-check.py\|release-claim-" .github/workflows` returns nothing. A single green run
  is treated as stable.

## False-positive / false-negative matrix

| arm | false-positive hazard | false-negative hazard |
|---|---|---|
| RC-1/local, public | subset of settlement rows; no label cross-check (F13) | environment → `fail` (F1) |
| RC-1/bond-leave | `bond_settled` is not finality (F12) | activation absence → `not run` (F2) |
| RC-2/local | containment identity unvalidated (F14) | environment/timeout → `fail` (F1); producing control has no inconclusive class (F3-adjacent) |
| RC-2/validator-set | partial boundary rows | campaign abort → `not run` (F2/F9) |
| RC-2/stall-denominator | stored series; partial coverage (F18) | harness timeout → `fail`; trace-less fail → evidence-insufficient (F4) |
| RC-3/local | stored `disagreement`; public traces unused (F15) | environment → `fail` (F1) |
| RC-3/stall-episode | partial baseline/restore coverage (F18) | harness timeout → `fail` (F1) |
| RC-4/local | boot trace optional; certificate map (F16) | timeout/no certificate → `fail` (F3) |
| RC-4/returner | no boot-trace witness (F16) | campaign abort → `not run` (F2) |
| RC-5/local, transport | pressure trusts driver verdict; transport is exact | port bind → `fail` (F1) |
| RC-6/local | stale pass can mask a current failure (F19) | trace-less defect reads evidence-insufficient (F4) |
| RC-7/local | distinct-binary vacuous (F17) | missing old image is `not run` (correct) |
| tracker | unverified newest record; no rehearsal exclusion; pass can supersede a fail (F19) | a real fail without a trace reads evidence-insufficient (F4) |

## What the 2026-11-19 audit already covers

- The record-overstates-evidence finding
  ([`release-campaign-red-team-20261119.md`](release-campaign-red-team-20261119.md) §§22-78)
  already requires raw `(height, hash)` probes, settlement samples and lineage. F19/F20 generalise
  it to every record and add the missing digest/manifest check; cite it, do not present it as new.
- The provenance table and currentness rule (§§293-300) already cover source/binary/image pins;
  F21 is new only in that the embedded commit makes the pins non-independent and RC-7's difference
  predicate vacuous.
- The fixture/rehearsal and local-vs-public non-claims (§§311-314) become exclusion rules in the
  protocol.
- Bond/leave and host-loss are already recorded as missing user-visible arms (§§279-282); F2/F9 add
  the shared-campaign and phase-propagation defect.
- Not covered before: the outcome taxonomy, fixed windows, attempt/stability policy, port/name
  isolation, load/lock gates and tracker digest verification.

## Reproduction index

| finding | command | expected |
|---|---|---|
| F1 | `grep -n "except Exception" tests/release-claim-*.py` | seven catch-all sites |
| F1/F8 | `grep -n "Bind for 0.0.0.0" target/arms/log-*.log` | 40402, 40403, 43402 failures |
| F2/F12 | `python3 tools/release-check.py check --claim RC-1 --record target/final/run/RC-1/bond-leave/claim.json` | `not run` |
| F2 | `python3 -c "import json;d=json.load(open('target/arms/bond-leave-campaign/result.json'));print(d['bond_leave']['bond_settled'],d['bond_leave'].get('activation_height'))"` | `True 30` |
| F3/F16 | `python3 tools/release-check.py check --claim RC-4 --record target/final/run/RC-4/local/claim.json` | `fail`; names the certificate and missing trace |
| F5 | `python3 -c "import json;print(json.load(open('target/final/run/RC-1/bond-leave/claim.json'))['provenance'])"` | `{}` |
| F19/F20 | `python3 tools/release-check.py list`; `check --claim RC-6 --record target/final/run/RC-6/local/claim.json` | `safe@2315ef3` versus `fail` |
| F21 | `sed -n '1,30p' node/src/web/version_info.rs`; compare the two records' `binary_sha256` | embedded commit; two digests |
| F22 | `grep -n "def provenance" -A18 tests/release_claim_common.py`; `grep -n "apt-get install" docker/rnode/Dockerfile` | container ID; unpinned packages |
| F23 | `grep -rn "release-check.py\|release-claim-" .github/workflows` | no invocation |

## Dispositions

- **P0 (this campaign):** F1, F2, F3, F5, F6, F8, F9, F10, F11, F12, F14, F18, F19, F20 —
  outcome taxonomy, environment gate, derived windows, bond-leave and RC-4 classification, tracker
  verification, complete-coverage predicates.
- **P0 (predicate):** F13 (RC-1 settlement cross-check). F16 local boot trace is P0.
- **P1:** F4 trace-required fail mapping is part of P0; F15 public state traces, F17/F21 RC-7
  code digest and prior-release binding, F22 reproducible-build hardening, F23 CI campaign job.
- **Documented, not fixed here:** the live/public arms remain `not-observed` and are not inferred
  from local runs.

## Remediation status (2026-12-05)

- **PR #743** implements the P0 mechanics: the outcome taxonomy and campaign gate, derived windows,
  the bond-leave processed/finalized split and activation/payout classification, the RC-4
  certificate/boot classification, the RC-1/RC-2/RC-3 predicate fixes, tracker pack verification,
  the scratch-root visibility fix, and the three-attempt stability runner.
- **PR #744** (recovered to `dev` by #747) carries the harness diagnostics: the restart-anchor
  reset, jemalloc stderr capture, cross-module `ClaimError`, devnet-up classification, the gate
  abort and the environment wait.
- **The stability campaign did not complete.** The independent forensic record
  [`release-campaign-incident-20261205.md`](release-campaign-incident-20261205.md) reports seven
  campaign IDs, six source freezes, one complete twelve-arm sweep and no three-attempt campaign; no
  campaign directory was committed and no evidence was packed. The earlier sentence in this section
  that said a three-attempt campaign was running was false when merged and is superseded by the
  incident record.
- **P1, documented not implemented:** reproducible-build hardening (apt pinning, double-build),
  RC-3 public per-validator state traces, RC-7 `code_digest`/prior-release binding, and the CI
  campaign job. `test_mainnet_gates.py` has two pre-existing failures on `dev`
  (`test_a_non_gate_row_is_not_a_met_gate`, `test_register_dev_sha_must_be_an_ancestor`) that this
  change does not touch.

## Non-claims

- This audit does not fix the node, does not re-run an arm as evidence, and does not close a gate.
- A local devnet is not a public testnet; passing local arms does not establish any public arm.
- The recorded timeline is scratch output, not committed evidence.
- The audit is reproducible from tracked files and read-only commands; it is not a substitute for a
  campaign.
- No release authorisation, qualification or go/no-go is recorded.
