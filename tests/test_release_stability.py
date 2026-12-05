"""The stability bar: three pre-registered attempts, and any non-PASS quarantines (protocol §4)."""
import importlib.util
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location(
    "release_check", ROOT / "tools" / "release-check.py")
release_check = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(release_check)


def summary(outcomes, environment_abort=None):
    return {
        "arms": {
            "RC-1/local": {
                "attempts": [{"attempt": i + 1, "outcome": outcome}
                             for i, outcome in enumerate(outcomes)]
            }
        },
        "environment_abort": environment_abort,
    }


class CampaignSummaryTests(unittest.TestCase):
    def test_three_pass_attempts_are_safe(self) -> None:
        document = summary(["pass", "pass", "pass"])
        self.assertTrue(release_check.summarize_campaign(document, 3))
        self.assertEqual(document["arms"]["RC-1/local"]["attempts_safe"], 3)
        self.assertEqual(document["arms"]["RC-1/local"]["flakiness_rate"], 0)

    def test_one_failure_quarantines_the_arm(self) -> None:
        document = summary(["pass", "fail", "pass"])
        self.assertFalse(release_check.summarize_campaign(document, 3))
        self.assertEqual(document["arms"]["RC-1/local"]["attempts_safe"], 2)
        self.assertEqual(document["arms"]["RC-1/local"]["flakiness_rate"], 0.333)

    def test_a_missing_attempt_is_not_safe(self) -> None:
        document = summary(["pass", "pass"])
        self.assertFalse(release_check.summarize_campaign(document, 3))

    def test_an_environment_abort_is_not_safe(self) -> None:
        document = summary(["pass", "pass", "pass"], environment_abort={"arm": "RC-1/local"})
        self.assertFalse(release_check.summarize_campaign(document, 3))

    def test_every_non_pass_outcome_counts_as_flaky(self) -> None:
        for outcome in ("fail", "precondition", "environment", "harness_error"):
            document = summary(["pass", outcome, "pass"])
            release_check.summarize_campaign(document, 3)
            self.assertGreater(document["arms"]["RC-1/local"]["flakiness_rate"], 0, outcome)


if __name__ == "__main__":
    unittest.main()
