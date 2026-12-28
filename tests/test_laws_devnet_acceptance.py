"""Offline controls for tools/laws-devnet-acceptance.py (Laws 130-133, issue #803).

The devnet scenarios need Docker and run in the `laws-devnet` CI job. These controls run
without Docker: they pin the assertions the live arms rely on (an assertion that never fails
would make a live PASS meaningless), and they pin that a failed scenario still tears the
devnet down and records FAIL rather than passing.
"""

import importlib.util
import json
from pathlib import Path
import tempfile
import types
import unittest
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location("laws_devnet_acceptance", ROOT / "tools" / "laws-devnet-acceptance.py")
acceptance = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(acceptance)


def views(block="aa", state="ss", nodes=acceptance.VALIDATORS):
    return {f"n{i}": {"blockHash": block, "postStateHash": state} for i in range(nodes)}


class FinalizedAgreementControls(unittest.TestCase):
    def test_agreement_passes(self):
        acceptance.check_finalized_agreement(views())

    def test_missing_validator_fails(self):
        with self.assertRaisesRegex(AssertionError, "expected 4"):
            acceptance.check_finalized_agreement(views(nodes=3))

    def test_different_block_fails(self):
        v = views()
        v["n3"]["blockHash"] = "bb"
        with self.assertRaisesRegex(AssertionError, "disagree on the finalized block"):
            acceptance.check_finalized_agreement(v)

    def test_different_state_fails(self):
        v = views()
        v["n2"]["postStateHash"] = "tt"
        with self.assertRaisesRegex(AssertionError, "disagree on the finalized state"):
            acceptance.check_finalized_agreement(v)

    def test_missing_hash_fails(self):
        v = views()
        del v["n1"]["blockHash"]
        with self.assertRaisesRegex(AssertionError, "missing blockHash"):
            acceptance.check_finalized_agreement(v)


class ControlledProposerControls(unittest.TestCase):
    def test_agreement_accepts_the_declared_live_subset(self):
        acceptance.check_finalized_agreement(views(nodes=3), expected=3)
        with self.assertRaisesRegex(AssertionError, "expected 4"):
            acceptance.check_finalized_agreement(views(nodes=3))

    def test_devnet_defaults_disable_background_proposers(self):
        with tempfile.TemporaryDirectory() as tmp:
            devnet = acceptance.Devnet(Path(tmp), "laws-acc", "law130")
        self.assertFalse(devnet.autopropose)
        self.assertFalse(devnet.propose_on_deploy)
        self.assertIn("--no-attest-on-new-blocks", devnet.env["DEVNET_EXTRA_FLAGS"])

    def test_propose_round_asks_every_live_validator_once(self):
        class FakeDevnet:
            containers = ["n0", "n1", "n2"]

            def __init__(self):
                self.proposed = []

            def propose(self, node):
                self.proposed.append(node)
                return f"block-{node}" if node != "n2" else None

        fake = FakeDevnet()
        produced = acceptance.propose_round(fake, fake.containers)
        self.assertEqual(produced, ["block-n0", "block-n1"])
        self.assertEqual(fake.proposed, ["n0", "n1", "n2"])

    def test_all_validators_ready_requires_running_and_ready_for_four(self):
        ready = [{"phase": "running", "ready": True} for _ in range(4)]
        self.assertTrue(acceptance.all_validators_ready(ready))
        self.assertFalse(acceptance.all_validators_ready(ready[:3]))
        catching = [dict(h) for h in ready]
        catching[0] = {"phase": "catching-up", "ready": False}
        self.assertFalse(acceptance.all_validators_ready(catching))

    def test_finalized_height_falls_back_to_zero_before_a_finalized_block(self):
        class NoFinalized:
            def finalized(self, _container):
                raise RuntimeError("Finalized fringe is not available")

        class HasFinalized:
            def finalized(self, _container):
                return {"blockNumber": 7}

        self.assertEqual(acceptance.finalized_height_or_zero(NoFinalized(), "n0"), 0)
        self.assertEqual(acceptance.finalized_height_or_zero(HasFinalized(), "n0"), 7)


class SettlementControls(unittest.TestCase):
    def test_rejected_dropped_deploy_passes(self):
        acceptance.check_settlement_rejected(
            {"stage": "finalizedRejected", "settlementConfirmed": False}, "sig", "test"
        )

    def test_confirmed_dropped_deploy_fails(self):
        with self.assertRaisesRegex(AssertionError, "claimed settlement"):
            acceptance.check_settlement_rejected(
                {"stage": "finalizedRejected", "settlementConfirmed": True}, "sig", "test"
            )

    def test_wrong_stage_fails(self):
        with self.assertRaisesRegex(AssertionError, "not finalizedRejected"):
            acceptance.check_settlement_rejected(
                {"stage": "finalizedSuccess", "settlementConfirmed": False}, "sig", "test"
            )

    def test_kept_deploy_confirmed_passes(self):
        acceptance.check_settlement_confirmed(
            {"stage": "finalizedSuccess", "settlementConfirmed": True}, "sig", "test"
        )

    def test_kept_deploy_unconfirmed_fails(self):
        with self.assertRaisesRegex(AssertionError, "did not confirm"):
            acceptance.check_settlement_confirmed(
                {"stage": "finalizedSuccess", "settlementConfirmed": False}, "sig", "test"
            )


class RejectedPairControls(unittest.TestCase):
    def test_one_rejected_names_winner_and_loser(self):
        blocks = [{"rejectedDeploys": ["a"]}]
        self.assertEqual(acceptance.rejected_pair(blocks, "a", "b"), ("b", "a"))

    def test_no_rejection_fails(self):
        with self.assertRaisesRegex(AssertionError, "exactly one"):
            acceptance.rejected_pair([{"rejectedDeploys": []}], "a", "b")

    def test_both_rejected_fails(self):
        with self.assertRaisesRegex(AssertionError, "exactly one"):
            acceptance.rejected_pair([{"rejectedDeploys": ["a", "b"]}], "a", "b")


class HealthControls(unittest.TestCase):
    def test_ready_true_with_no_reasons_passes(self):
        acceptance.check_health_contract({"ready": True, "readyReasons": [], "phase": "running"}, "h")

    def test_not_ready_without_a_reason_fails(self):
        with self.assertRaisesRegex(AssertionError, "names no reason"):
            acceptance.check_health_contract({"ready": False, "readyReasons": [], "phase": "blocked"}, "h")

    def test_empty_reason_fails(self):
        with self.assertRaisesRegex(AssertionError, "empty reason"):
            acceptance.check_health_contract({"ready": False, "readyReasons": [""], "phase": "blocked"}, "h")

    def test_ready_true_with_reasons_fails(self):
        with self.assertRaisesRegex(AssertionError, "ready=true carries reasons"):
            acceptance.check_health_contract(
                {"ready": True, "readyReasons": ["shard_not_running"], "phase": "running"}, "h"
            )

    def test_catching_up_with_coordinates_passes(self):
        acceptance.check_health_contract(
            {
                "ready": False,
                "readyReasons": ["shard_not_running"],
                "phase": "catching-up",
                "catchUp": {"supported": 198, "own": 198, "peerTip": 335},
            },
            "h",
        )

    def test_catching_up_without_coordinates_fails(self):
        with self.assertRaisesRegex(AssertionError, "no catchUp coordinates"):
            acceptance.check_health_contract(
                {"ready": False, "readyReasons": ["shard_not_running"], "phase": "catching-up"}, "h"
            )

    def test_catching_up_ready_is_a_contradiction(self):
        with self.assertRaisesRegex(AssertionError, "must not be ready"):
            acceptance.check_health_contract(
                {
                    "ready": True,
                    "readyReasons": [],
                    "phase": "catching-up",
                    "catchUp": {"supported": 1, "own": 1, "peerTip": 9},
                },
                "h",
            )

    def test_unavailable_body_passes(self):
        acceptance.check_health_contract(
            {"ok": False, "ready": False, "phase": "unavailable", "error": "status read failed"}, "h"
        )

    def test_stall_named_by_sustained_flag_or_new_episode(self):
        self.assertTrue(acceptance.stall_is_named({"finalityStalled": True}, 0))
        self.assertTrue(acceptance.stall_is_named({"finalityStalled": False, "finalityStallEpisodes": 2}, 1))
        self.assertFalse(acceptance.stall_is_named({"finalityStalled": False, "finalityStallEpisodes": 1}, 1))
        self.assertFalse(acceptance.stall_is_named({}, 0))


class PeekAndExpressionControls(unittest.TestCase):
    def test_all_markers_present_passes(self):
        acceptance.check_peek_markers(
            {"law130-peek-one": [42], "law130-peek-two": [42], "law130-consumed": [42]}, "m"
        )

    def test_missing_consumed_marker_fails(self):
        with self.assertRaisesRegex(AssertionError, "law130-consumed"):
            acceptance.check_peek_markers(
                {"law130-peek-one": [42], "law130-peek-two": [42]}, "m"
            )

    def test_expr_ints_walks_the_reply_shape(self):
        expr = [{"ExprInt": {"data": 42}}, {"ExprList": {"data": [{"ExprInt": {"data": 7}}]}}]
        self.assertEqual(acceptance.expr_ints(expr), [42, 7])


class RunnerControls(unittest.TestCase):
    class FakeDevnet:
        instances = []

        def __init__(self, out_dir, prefix, scenario):
            self.down_calls = 0
            self.logs_captured = 0
            self.out_dir = out_dir
            type(self).instances.append(self)

        def capture_logs(self):
            self.logs_captured += 1
            return {"fake": "log"}

        def down(self):
            self.down_calls += 1

    def run_with(self, scenario_fn, scenario="law130"):
        with tempfile.TemporaryDirectory() as tmp, mock.patch.object(
            acceptance, "Devnet", self.FakeDevnet
        ), mock.patch.dict(acceptance.SCENARIO_FUNCS, {scenario: scenario_fn}):
            record = acceptance.run_one(scenario, Path(tmp), "test-prefix")
            written = json.loads((Path(tmp) / f"{scenario}.json").read_text())
        return record, written, self.FakeDevnet.instances[-1]

    def test_failure_records_fail_captures_logs_and_tears_down(self):
        def fail(_devnet, _record):
            raise AssertionError("expected contradiction")

        record, written, devnet = self.run_with(fail)
        self.assertEqual(record["result"], "FAIL")
        self.assertIn("expected contradiction", record["error"])
        self.assertEqual(devnet.logs_captured, 1)
        self.assertEqual(devnet.down_calls, 1)
        self.assertEqual(written["result"], "FAIL")

    def test_unexpected_error_is_fail_not_pass(self):
        def boom(_devnet, _record):
            raise RuntimeError("driver died")

        record, _written, devnet = self.run_with(boom)
        self.assertEqual(record["result"], "FAIL")
        self.assertEqual(devnet.down_calls, 1)

    def test_environment_error_is_recorded_not_fail(self):
        def noisy(_devnet, _record):
            raise acceptance.EnvironmentUnavailable("no daemon")

        record, _written, devnet = self.run_with(noisy)
        self.assertEqual(record["result"], "ENVIRONMENT")
        self.assertEqual(devnet.down_calls, 1)

    def test_success_tears_down_and_passes(self):
        def ok(_devnet, record):
            record["details"]["checked"] = True

        record, written, devnet = self.run_with(ok)
        self.assertEqual(record["result"], "PASS")
        self.assertEqual(devnet.down_calls, 1)
        self.assertTrue(written["details"]["checked"])

    def test_no_docker_is_environment_and_never_pass(self):
        with tempfile.TemporaryDirectory() as tmp, mock.patch.object(
            acceptance, "docker_available", return_value=False
        ):
            code = acceptance.main(["--out", tmp, "--scenarios", "law130"])
            summary = json.loads((Path(tmp) / "result.json").read_text())
        self.assertEqual(code, 2)
        self.assertEqual(summary["result"], "ENVIRONMENT")
        self.assertEqual(summary["scenarios"]["law130"]["result"], "ENVIRONMENT")


if __name__ == "__main__":
    unittest.main()
