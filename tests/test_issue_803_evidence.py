"""Issue #803 close-condition evidence check.

The issue's close condition is a live observation on a four-validator network: the
conflicting-deploy race runs without stopping, every validator agrees on the finalised block
and state, and the settlement route does not confirm the dropped deploy. The
`laws-devnet` CI job produces that observation; once a passing run is committed under
`spec/audit/evidence/conflict-race-803/`, this test refuses a record that does not evidence
each part of the condition.

Until the live record exists the committed-evidence test is skipped, not passed. With a path
argument the same validator checks a CI artifact directly:

    python3 tests/test_issue_803_evidence.py target/laws-devnet/issue803.json
"""

import importlib.util
import json
from pathlib import Path
import sys
import unittest

ROOT = Path(__file__).resolve().parents[1]
EVIDENCE_DIR = ROOT / "spec" / "audit" / "evidence" / "conflict-race-803"
RECORD = EVIDENCE_DIR / "record.json"

SPEC = importlib.util.spec_from_file_location("laws_devnet_acceptance", ROOT / "tools" / "laws-devnet-acceptance.py")
acceptance = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(acceptance)


def steps_by_name(drill: dict) -> dict:
    return {step.get("stage"): step.get("value") for step in drill.get("steps", [])}


def validate_record(record: dict) -> None:
    """Refuse anything that does not evidence all three parts of the #803 close condition."""
    acceptance.require(isinstance(record, dict), "record is not an object")
    acceptance.require(record.get("result") == "PASS", f"record result is {record.get('result')!r}, not PASS")
    acceptance.require(bool(record.get("commit")), "record does not name the commit it ran on")
    details = record.get("details") or {}
    drill = details.get("drill_record") or {}
    acceptance.require(drill.get("result") == "PASS", f"the four-validator drill did not pass: {drill.get('error')}")

    steps = steps_by_name(drill)
    agreement = steps.get("finalized_agreement") or {}
    views = agreement.get("views") or {}
    acceptance.check_finalized_agreement(views, "drill finalized_agreement")

    rejection = steps.get("rejection") or {}
    acceptance.require(
        isinstance(rejection.get("winner"), str) and rejection.get("winner"),
        "the drill record names no kept deploy",
    )
    acceptance.require(
        isinstance(rejection.get("loser"), str) and rejection.get("loser"),
        "the drill record names no dropped deploy",
    )
    acceptance.require(
        rejection["winner"] != rejection["loser"],
        "the kept and dropped deploys are the same id",
    )
    acceptance.require(
        rejection["loser"] in (rejection.get("rejected") or []),
        "the dropped deploy is not in the recorded rejectedDeploys",
    )

    settlement = steps.get("settlement") or {}
    acceptance.check_settlement_rejected(
        settlement.get("loser") or {}, rejection["loser"], "drill settlement"
    )
    acceptance.check_settlement_confirmed(
        settlement.get("winner") or {}, rejection["winner"], "drill settlement"
    )

    # The restart half: all four validators still agree, and every validator still reads the
    # dropped deploy as rejected and the kept deploy as settled.
    after = details.get("views_after_restart") or {}
    acceptance.check_finalized_agreement(after, "after restart")
    settlement_after = details.get("settlement_after_restart") or {}
    acceptance.require(
        len(settlement_after) >= acceptance.VALIDATORS,
        f"no settlement reading after restart on all four validators: {sorted(settlement_after)}",
    )
    for node, readings in settlement_after.items():
        acceptance.check_settlement_rejected(
            readings.get("loser") or {}, rejection["loser"], f"after restart on {node}"
        )
        acceptance.check_settlement_confirmed(
            readings.get("winner") or {}, rejection["winner"], f"after restart on {node}"
        )


def passing_record() -> dict:
    """A minimal record with every required fact, used to prove the validator rejects mutations."""
    nodes = [f"node-{i}" for i in range(acceptance.VALIDATORS)]
    view = {"blockHash": "ff", "postStateHash": "ss"}
    winner_s = {"stage": "finalizedSuccess", "settlementConfirmed": True}
    loser_s = {"stage": "finalizedRejected", "settlementConfirmed": False}
    return {
        "result": "PASS",
        "commit": "abc123",
        "details": {
            "drill_record": {
                "result": "PASS",
                "steps": [
                    {"stage": "finalized_agreement", "value": {"views": {n: dict(view) for n in nodes}}},
                    {"stage": "rejection", "value": {"winner": "win", "loser": "lose", "rejected": ["lose"]}},
                    {"stage": "settlement", "value": {"winner": winner_s, "loser": loser_s}},
                ],
            },
            "views_after_restart": {n: dict(view) for n in nodes},
            "settlement_after_restart": {
                n: {"winner": winner_s, "loser": loser_s} for n in nodes
            },
        },
    }


class Issue803EvidenceControls(unittest.TestCase):
    def test_minimal_record_passes(self):
        validate_record(passing_record())

    def test_disagreement_fails(self):
        record = passing_record()
        first = next(iter(record["details"]["views_after_restart"]))
        record["details"]["views_after_restart"][first]["postStateHash"] = "other"
        with self.assertRaisesRegex(AssertionError, "disagree on the finalized state"):
            validate_record(record)

    def test_confirmed_dropped_deploy_fails(self):
        record = passing_record()
        for readings in record["details"]["settlement_after_restart"].values():
            readings["loser"]["settlementConfirmed"] = True
        with self.assertRaisesRegex(AssertionError, "claimed settlement"):
            validate_record(record)

    def test_missing_rejection_fails(self):
        record = passing_record()
        for step in record["details"]["drill_record"]["steps"]:
            if step["stage"] == "rejection":
                step["value"] = {"winner": "win", "loser": "lose", "rejected": []}
        with self.assertRaisesRegex(AssertionError, "not in the recorded rejectedDeploys"):
            validate_record(record)

    def test_missing_restart_readings_fails(self):
        record = passing_record()
        record["details"]["settlement_after_restart"] = {}
        with self.assertRaisesRegex(AssertionError, "no settlement reading after restart"):
            validate_record(record)

    def test_committed_record_evidences_the_close_condition(self):
        if not RECORD.exists():
            self.skipTest(
                "no live four-validator record is committed yet; run the laws-devnet CI job and "
                "commit its issue803.json as spec/audit/evidence/conflict-race-803/record.json"
            )
        validate_record(json.loads(RECORD.read_text()))


if __name__ == "__main__":
    if len(sys.argv) > 1:
        try:
            validate_record(json.loads(Path(sys.argv[1]).read_text()))
        except AssertionError as error:
            print(f"FAIL: {error}", file=sys.stderr)
            sys.exit(1)
        print(f"ok: {sys.argv[1]} evidences the issue #803 close condition")
    else:
        unittest.main()
