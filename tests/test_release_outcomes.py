"""The campaign outcome boundary: only a contradiction is FAIL (protocol §1)."""
import importlib.util
import os
import socket
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location(
    "release_claim_common", ROOT / "tests" / "release_claim_common.py")
common = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(common)


def record() -> dict:
    return common.new_record("RC-1", "Truthful settlement", "local", "local-devnet")


class ClassifyTests(unittest.TestCase):
    def test_a_port_bind_is_an_environment_failure(self) -> None:
        error = common.ClaimError(
            "devnet up failed (125): Bind for 0.0.0.0:40403 failed: port is already allocated")
        self.assertEqual(common.classify_outcome(error), common.OUTCOME_ENVIRONMENT)
        self.assertEqual(common.environment_witness(error), "bind for ")

    def test_a_preflight_phase_is_an_environment_failure_even_without_a_witness(self) -> None:
        self.assertEqual(
            common.classify_outcome(RuntimeError("no route"), phase="preflight"),
            common.OUTCOME_ENVIRONMENT)

    def test_a_precondition_label_is_a_precondition(self) -> None:
        self.assertEqual(
            common.classify_outcome(common.ClaimError("precondition: no checkpoint")),
            common.OUTCOME_PRECONDITION)

    def test_a_product_claim_error_is_a_failure(self) -> None:
        self.assertEqual(
            common.classify_outcome(common.ClaimError("the audit DISAGREEs")),
            common.OUTCOME_FAIL)

    def test_an_assertion_is_a_failure(self) -> None:
        self.assertEqual(common.classify_outcome(AssertionError("x")), common.OUTCOME_FAIL)

    def test_a_harness_timeout_with_no_witness_is_a_harness_error(self) -> None:
        self.assertEqual(
            common.classify_outcome(subprocess.TimeoutExpired("cmd", 1)),
            common.OUTCOME_HARNESS_ERROR)

    def test_explicit_harness_and_environment_labels_are_honoured(self) -> None:
        self.assertEqual(
            common.classify_outcome(common.ClaimError("harness_error: deploy failed")),
            common.OUTCOME_HARNESS_ERROR)
        self.assertEqual(
            common.classify_outcome(common.ClaimError("environment: chain did not advance")),
            common.OUTCOME_ENVIRONMENT)

    def test_an_explicit_fail_label_is_a_failure(self) -> None:
        self.assertEqual(
            common.classify_outcome(common.ClaimError("fail: a partitioned node claimed settlement")),
            common.OUTCOME_FAIL)

    def test_a_claim_error_from_another_module_instance_is_still_classified(self) -> None:
        # The claim runners and campaign tools load this file separately, so the class object
        # differs; the classifier must still read its label.
        class ClaimError(RuntimeError):  # noqa: N801 - the name is the contract
            pass

        self.assertEqual(
            common.classify_outcome(ClaimError("environment: devnet up failed (1): stopped")),
            common.OUTCOME_ENVIRONMENT)
        self.assertEqual(
            common.classify_outcome(ClaimError("harness_error: deploy failed")),
            common.OUTCOME_HARNESS_ERROR)


class FinishTests(unittest.TestCase):
    def test_every_outcome_maps_to_a_verdict(self) -> None:
        expected = {
            common.OUTCOME_PASS: "pass",
            common.OUTCOME_FAIL: "fail",
            common.OUTCOME_PRECONDITION: "not run",
            common.OUTCOME_ENVIRONMENT: "not run",
            common.OUTCOME_HARNESS_ERROR: "not run",
        }
        for outcome, verdict in expected.items():
            item = record()
            common.finish_outcome(item, outcome, ["why"])
            self.assertEqual(item["verdict"], verdict)
            self.assertEqual(item["failure_class"],
                             None if outcome == common.OUTCOME_PASS else outcome)

    def test_an_environment_record_keeps_its_witness(self) -> None:
        item = record()
        common.finish_outcome(item, common.OUTCOME_ENVIRONMENT, ["port"], evidence=["bind for "])
        self.assertEqual(item["environment_evidence"], ["bind for "])

    def test_not_run_is_a_precondition(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            item = record()
            common.not_run(tmp, item, "no image")
        self.assertEqual(item["outcome"], common.OUTCOME_PRECONDITION)
        self.assertEqual(item["verdict"], "not run")


class WindowTests(unittest.TestCase):
    def test_the_floor_wins_when_no_interval_is_measured(self) -> None:
        window = common.derive_window("bond-activation", measured_interval_s=None,
                                      blocks=10, floor_s=240, ceiling_s=900,
                                      rationale="test")
        self.assertEqual(window["derived_s"], 240)
        self.assertEqual(window["source"], "floor")
        self.assertTrue(window["clamped"])

    def test_a_measured_interval_scales_the_window(self) -> None:
        window = common.derive_window("bond-activation", measured_interval_s=10.0,
                                      blocks=10, floor_s=240, ceiling_s=900,
                                      rationale="test")
        self.assertEqual(window["source"], "measured")
        self.assertEqual(window["derived_s"], 240)  # 100 + max(30, 20) is clamped to the floor
        self.assertTrue(window["clamped"])

    def test_the_ceiling_wins(self) -> None:
        window = common.derive_window("bond-activation", measured_interval_s=100.0,
                                      blocks=20, floor_s=240, ceiling_s=900,
                                      rationale="test")
        self.assertEqual(window["derived_s"], 900)
        self.assertTrue(window["clamped"])

    def test_the_interval_is_the_median_of_distinct_heights(self) -> None:
        ticks = iter([1, 1, 2, 3, 4])
        clock = iter(range(0, 10))
        with mock.patch.object(common.time, "monotonic", side_effect=lambda: next(clock)), \
                mock.patch.object(common.time, "sleep", return_value=None):
            interval = common.measure_finality_interval(lambda: next(ticks), samples=3,
                                                        timeout=100)
        self.assertIsNotNone(interval)


class EnvironmentTests(unittest.TestCase):
    def test_the_campaign_gate_is_off_by_default(self) -> None:
        with mock.patch.dict(os.environ, {}, clear=True):
            self.assertEqual(common.campaign_environment_problems(), [])

    def test_port_free_distinguishes_a_bound_port(self) -> None:
        sock = socket.socket()
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
        try:
            self.assertFalse(common.port_free(port))
        finally:
            sock.close()
        self.assertTrue(common.port_free(port))

    def test_published_ports_cover_every_validator(self) -> None:
        devnet = common.Devnet("x", validators=2, http_base=11403, admin_base=11405,
                               grpc_base=11402)
        self.assertEqual(devnet.published_ports(),
                         [11402, 11403, 11405, 12402, 12403, 12405])


if __name__ == "__main__":
    unittest.main()
