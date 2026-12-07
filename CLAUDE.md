# CLAUDE.md

@AGENTS.md

The section **Release campaigns — binding rules** in `AGENTS.md` is binding for any agent that
runs, edits or reports on the release campaign. In particular: do not start a live campaign before
its runner has passed the offline synthetic campaign; do not commit, edit or share the measuring
worktree during a campaign; do not delete or modify an attempt; do not claim a campaign result that
the committed summary does not support; and retarget a stacked PR before merging its base.

The forensic record behind those rules is
[`spec/audit/release-campaign-incident-20261205.md`](spec/audit/release-campaign-incident-20261205.md).

The section **Contribution and interop policy — binding rules** is binding for any agent that opens,
edits or reviews an issue or PR. In particular: the Pareto slice is the default (the smallest change
that makes the exposed surface correct and feasible, not the largest that removes every developer
friction); an FFI surface — Agoric, OCapN, quantum-os or anything else — must be bounded and does not
get a new type by default; a spec change follows an accepted decision record, not a red draft PR; the
law register is the one home for the laws; and "they do X" is not by itself a reason to do X. The
worked checklist is [`docs/src/contributor/contribution-policy.md`](docs/src/contributor/contribution-policy.md).

The method — how the repository decides what is true and when work is done — is indexed at
[docs/src/methodology/README.md](docs/src/methodology/README.md); the papers there are descriptive, and
the precedence order is in [AGENTS.md](AGENTS.md#precedence). The compact agent pre-flight is in
[docs/src/ai-entrypoint.md](docs/src/ai-entrypoint.md#agent-pre-flight).

The oracle is the law register (`spec/Rchain/Laws/Chunk*.lean` → `spec/laws.tsv` / `spec/LAWS.md`)
plus the ρ→CoC type discipline, not the archived Scala code and not another implementation's model.
A law becomes law by entering the register as a row — a Lean statement where formalized, prose where
not — with a status and its claimed declarations and witnesses, and passing the register gate;
changing how a law is stated is a decision, not a refactor. Review a mergeable PR with
request-changes; close a design memo that cannot become mergeable, with a reason and a pointer to
the decision path.
