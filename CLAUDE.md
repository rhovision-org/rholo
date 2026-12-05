# CLAUDE.md

@AGENTS.md

The section **Release campaigns — binding rules** in `AGENTS.md` is binding for any agent that
runs, edits or reports on the release campaign. In particular: do not start a live campaign before
its runner has passed the offline synthetic campaign; do not commit, edit or share the measuring
worktree during a campaign; do not delete or modify an attempt; do not claim a campaign result that
the committed summary does not support; and retarget a stacked PR before merging its base.

The forensic record behind those rules is
[`spec/audit/release-campaign-incident-20261205.md`](spec/audit/release-campaign-incident-20261205.md).
