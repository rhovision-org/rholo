# Release-campaign incident record — 2026-12-05

**Review only. No gate is closed and no release is authorised.** This is an independent, read-only
forensic audit of how the release-campaign run of 2026-12-05 produced seven campaign IDs, six source
freezes and one complete twelve-arm sweep without a single three-attempt campaign. Its findings are
binding through the release-campaign rules in [`AGENTS.md`](../../AGENTS.md). The claim-design audit
is [`release-campaign-red-team-20261119.md`](release-campaign-red-team-20261119.md); the mechanics
audit is [`release-campaign-red-team-20261205.md`](release-campaign-red-team-20261205.md); the
intended process is [`release-campaign-protocol-20261205.md`](release-campaign-protocol-20261205.md).

## Method

Evidence: git objects and reflogs in the campaign worktrees, PR #741/#743/#744/#747, the scratch
records under `target/campaign/` (gitignored), `target/campaign-run*.log`, and the committed
evidence under `spec/audit/evidence/`. Citations are to git objects and record paths. The auditor
did not modify the tree.

## What happened

Definitions: a **freeze** is a source SHA plus the image labelled with it plus the in-image binary
digest; an **attempt** is one arm's single run; a campaign's `attempt-N` is complete only when all
twelve local arms have a record.

| campaign ID | freeze (source / binary) | recorded | why it ended | what followed |
|---|---|---|---|---|
| `873e4ae-20261205-01` | `873e4ae866` / `d54ccdac` | 1 arm pass | runner crash: relative-path `relative_to` | path fix; new freeze |
| `4998d4b-20261205-01` | `4998d4bb2b` / `13687106` | attempt 1: **12/12 pass**; attempt 2: 2 precondition rows | another session committed to the shared branch, moving HEAD and dirtying the tree | detached worktree at the same freeze; attempt-2 rows deleted; resume |
| same ID, resumed | same | RC-1 pass, RC-2 pass, RC-2/stall fail, RC-3/stall pass, RC-3/local pass, RC-4/local harness_error | RC-4 `finalized height regressed 121 → 120` (restart anchor dip) | restart-baseline reset, jemalloc capture, classification; new freeze |
| `513f662-20261205-02` | `513f662222` / `d07e6444` | 1 arm environment | host port 47402 held | none; relaunched same freeze |
| `513f662-20261205-03` | same | 5 arms; RC-2/stall fail on `devnet up failed ... stopped before it synced genesis` | devnet-up misclassified; driver died | cross-module `ClaimError` + devnet-up label; new freeze |
| `35a0430-20261205-04` | `35a04302be` / `729f2cea` | 2 pass, 10 precondition; attempt 2 more precondition | gate saw `restartload-*` residue but classified it per-arm | gate failure becomes ENVIRONMENT abort; force teardown; new freeze |
| `5ebfdb2-20261205-05` | `5ebfdb209a` / `d3dc469b` | RC-1 pass; RC-2 environment | load spike 14.74 over the 12.0 ceiling | wait budget; new freeze |
| `c0af181-20261205-06` | `c0af181bfc` / `88106152` | RC-1 pass; RC-2 started | driver PID died; three `acceptance-*` containers orphaned; no abort record | #744 merged into its stacked base, not `dev` |

**Result:** one complete 12-arm sweep in the entire evening (attempt 1 of `4998d4b-20261205-01`).
No arm reached three completed attempts. No campaign summary was committed; every record is in a
gitignored `target/`. The protocol's stability bar (`attempts_safe == attempts_planned == 3`) was
not met, and could not be read from the repository because the records were never packed.

**The freeze/rebuild trap.** `git diff --name-only 01cc83a8ab..c0af181` contains only `tests/` and
`tools/`; there is no Rust, `Cargo`, Dockerfile or `build.rs` change. The binary digest nevertheless
moved (`13687106`, `d07e6444`, `729f2cea`, `d3dc469b`, `88106152`) because `GIT_HEAD_COMMIT` is
embedded (`node/src/web/version_info.rs:15`, `node/build.rs`) and the campaign requires the image
label and candidate to equal `HEAD`. Every harness-only commit therefore minted a new "candidate",
forced a rebuild, and invalidated the previous sweep.

## Findings

- **[Critical] The campaign was used as the debugger.** From the third launch onward, each run
  existed to validate the immediately preceding harness patch: runner path, port preflight,
  devnet-up classification, gate abort, wait budget, supervisor. There was no offline
  fault-injection layer for the runner, so every defect surfaced only in a live run.
- **[Critical] Product freeze and harness commit were conflated.** Harness-only commits changed the
  candidate SHA, the image label and the binary digest; six freezes measured the same product.
- **[Critical] The measuring worktree was shared.** Another session committed `e687aa20d0` to the
  branch at 20:48:26 while RC-6/local was running, ending attempt 2 with an image-label/dirty-tree
  precondition. A commit was later made in the same worktree while an arm was running.
- **[Critical] Attempts were deleted and not committed.** Two attempt-2 preflight rows were removed
  from the resumed summary, violating the protocol's own "no attempt is deleted or overwritten".
  No claim record carries `campaign_id`/`attempt`; no `campaign.json` for any completed campaign is
  committed; `git log --all -- target/campaign/**` is empty.
- **[High] Teardown depended on the driver staying alive.** The final driver died, its lock went
  stale, and three `acceptance-*` containers held the ports for twenty minutes; the
  force-teardown code only runs if the process reaches it.
- **[High] The host was not a measurement environment.** Gate loads observed 13.75–33.71 on 24
  CPUs; one abort was the campaign's own devnet pushing a 12.0 ceiling. A 12-arm × 3-attempt run
  cannot be relied on there.
- **[High] Retry-to-green rewrote earlier failures.** Port-bind failures at 17:02 were overwritten
  by passing retries in the same `target/arms/run` paths; earlier evidence was lost.
- **[High] Status claims in PR bodies and the audit doc were false when merged.** The audit doc
  said a three-attempt campaign was "running" with pins that appear in no record; PR #743 said the
  campaign was running at a freeze that had already aborted; PR #744 said a campaign was running
  when it had one record, a dead driver and no summary.
- **[High] The stacked child was merged into its merged parent.** #744 was merged into
  `fix/rc-stall-arms` after #743 had merged that branch to `dev`; dev did not receive the
  diagnostics. PR #747 is the catch-up.
- **[Medium] Summary and attempt metadata are mutable and split across worktrees.** The same
  campaign ID has divergent copies; `campaign.json` for aborted runs lacks `attempts_safe` and
  `flakiness_rate`; the interrupted-run note lives outside the record.

## Rules

The binding rules are in [`AGENTS.md`](../../AGENTS.md), section **Release campaigns — binding
rules**. They require: one product freeze per campaign with the harness SHA recorded separately;
a dedicated worktree with no edits during the run; an offline synthetic campaign before any live
run; no harness change until a full sweep completes; a supervising watchdog that tears down on
driver death; a sustained load gate; immutable attempts and committed campaign directories; a merge
gate on a committed 3/3 summary; status re-derived in the same commit; the five-outcome
classification; the cross-module exception trap; derived windows; phase-scoped shared campaigns;
and retargeting stacked PRs before merging the base.

## Non-claims

- This record does not establish that any arm is unsafe; it audits the instrument and the process.
- It does not pack evidence, close a gate or authorise a release.
- The scratch records remain diagnostics, not evidence.
- The one complete sweep is a measurement at `4998d4bb2b`; it is not a three-attempt stability
  result and cannot be combined with records from another campaign.
