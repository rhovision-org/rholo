# Methodology: the papers, and how to use them

`docs/src/methodology/` holds four descriptive papers. They explain how this repository decides what
is true, what a claim is, and what "done" means. They are **not** the authority: the law register and
the audit/release registers are. A paper reports no current reading; a dated statement in a paper
defers to the register. The binding process rules are in [`AGENTS.md`](../../../AGENTS.md); the
worked contributor version is [the contribution policy](../contributor/contribution-policy.md).

**Precedence.** These papers are descriptive; for the authoritative order between a register row,
`AGENTS.md` and this page, see [`AGENTS.md` § Precedence](../../../AGENTS.md#precedence).

## Where to enter

| If you need to… | Read |
|---|---|
| Change Rust against a law, or add one | [Paper A](law-first-port.md) §3.2–3.4, §3.7, §4 |
| Close a finding or report "done" | [Paper A](law-first-port.md) §3.4; [Paper B](agentic-assurance.md) §3.2–3.4 |
| Open, review or split a PR | [Paper B](agentic-assurance.md) §3.3, §3.7–3.8 |
| Start an agent session | [Paper B](agentic-assurance.md) §4; [agent pre-flight](../ai-entrypoint.md#agent-pre-flight) |
| Claim a release result | [Paper C](release-claims.md) §3.1–3.6 |
| Understand what the proofs do and do not establish | [Paper D](rho-calculus-machine.md) §3.5, §8.4, §8.7, §9.5 |

## The four papers

| Paper | The question it answers |
|---|---|
| [A — The law-first port](law-first-port.md) | What is the oracle, and how does a law become checked data? |
| [B — Auditable development by AI agents](agentic-assurance.md) | Where does a claim live, and what does "done" mean? |
| [C — Release claims](release-claims.md) | How is a release reading derived from committed evidence? |
| [D — The Rho Calculus Machine](rho-calculus-machine.md) | What does the formal model prove, and what does it not? |

## What this folder does not contain

No current status, reading, count or failure catalogue. Those live in
[`spec/LAWS.md`](../../../spec/LAWS.md),
[`spec/audit/release-claims.json`](../../../spec/audit/release-claims.json),
[`spec/audit/release-campaigns.md`](../../../spec/audit/release-campaigns.md) and
[`spec/AUDIT.md`](../../../spec/AUDIT.md). If a paper and a register disagree, the register is right.

## See also

- [`AGENTS.md`](../../../AGENTS.md) — the binding rules, the precedence order and the methods screen.
- [Contribution and interop policy](../contributor/contribution-policy.md) — the worked version.
- [Navigation for AI agents](../ai-entrypoint.md) — goal-indexed entry, including the agent pre-flight.
- [Laws reference for AI agents](../ai/laws-reference.md) — the register's columns, statuses and commands.
