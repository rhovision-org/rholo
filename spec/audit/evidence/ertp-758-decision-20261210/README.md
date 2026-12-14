# ERTP #758: measured decision candidate

Historical measurements for the December 10 eight-method candidate, preserved
at `d3d27d7892ff6c26710f1d34342431f37cc6cbfe`. The current test-only pooled
issuer in `casper/tests/fixtures/ertp_758.rho` is a different program. These
costs and roots do not describe it. Neither the shipped genesis nor the native
dispatch table selects the test fixture.

Baseline: c9465acd20c5dd1557fe1106336fb1ae4f2ecd9e.
This is an evidence-only draft for the pre-genesis decision; not an adopted
architecture or a merge-ready contribution. The accepted Law 129 and register
remain unchanged in this branch.

The runtime candidate moves Nat issuer state into Rholang and retains native
REV holdings. The candidate's 16 private payment buckets share a serializing
supply/purse state cell. Native dispatch admits eight names, not the four
named in the proposal. Fifteen old method names are refused; their bodies
and existing leaf encodings remain. No native code-deletion or TCB-reduction
claim follows from admission narrowing.

The [digest-verified source bundle](https://github.com/aixaria0/rev-settlement-spec/tree/f46d3c32759ae7375ccf1d9a3fc0163b3d2ebdcb/ci-candidate/evidence)
contains the full selected data, provenance, archive hashes and reproduction
script. The [architectural review](https://github.com/aixaria0/rev-settlement-spec/blob/dc450d42ccfe145ed34dcaeb9986fae5dac248c4/ci-candidate/review/ARCHITECTURAL-REVIEW.md)
records outstanding obligations. Raw CI archives have retention limits;
selected measurements and manifest are copied here.

| Gate | Result |
| --- | --- |
| [Runtime](https://github.com/aixaria0/rev-settlement-spec/actions/runs/48550687721) | 72 passing test executions across multiple configurations, not distinct tests |
| [Abstract Lean](https://github.com/aixaria0/rev-settlement-spec/actions/runs/48550687964) | 31 declaration audits; no sorryAx in the audited dependencies |
| [Sibling merge](https://github.com/aixaria0/rev-settlement-spec/actions/runs/48555512421) | two independent in-memory replicas; one seven-unit credit, identical root/rejection set |
| [Proposed law](https://github.com/aixaria0/rev-settlement-spec/actions/runs/48557669080) | full imported library and five deterministic emissions in an isolated candidate |

The three-way operation benchmark covers 144 phase samples. The growth
experiment covers 6,000 cycles and 24 points across six campaigns, capped
at 1,000 payments per campaign. It does not measure mainnet throughput or
prove constant cost. The bucketed contract hash matches the qualified
growth and sibling merge inputs. The law proposal and generated register
patch are separately available in the research repository, pending a
recorded decision.

Eight legacy tests were filtered in the narrowed qualification; they are
not claimed as passing on this candidate. They remain intact in this draft
rather than silently revising the oracle. Upstream CI may expose the
expected legacy-interface mismatch. The exact draft commit is not yet
fully qualified. No deployment, production finality, complete concrete
refinement, or new genesis reserve grant is claimed.

Copied CSVs normalize CRLF to LF for repository whitespace hygiene;
original byte-exact artifacts remain available by the manifest.
