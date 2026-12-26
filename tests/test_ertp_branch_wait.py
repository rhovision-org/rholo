#!/usr/bin/env python3
"""The branch-accounting drill requires an agreed finalized state containing the required tips."""
import importlib.util
from pathlib import Path
import unittest
from unittest.mock import patch

root = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location("ertp_drill", root / "tools/ertp-docker-e2e.py")
drill = importlib.util.module_from_spec(spec)
spec.loader.exec_module(drill)


BLOCKS = [
    {"blockHash": "a", "blockNumber": 1, "justifications": ["genesis"]},
    {"blockHash": "v", "blockNumber": 2, "justifications": ["a"]},
    {"blockHash": "b", "blockNumber": 3, "justifications": ["a"]},
    {"blockHash": "m", "blockNumber": 4, "justifications": ["b", "v"]},
]


class FakeDevnet:
    def __init__(self, finalized_height, finalized_hash, blocks, blocks_error=None):
        self.finalized_height = finalized_height
        self.finalized_hash = finalized_hash
        self.blocks = blocks
        self.blocks_error = blocks_error
        self.block_reads = 0

    def _finalized_info(self, index, via_container=False):
        return self.finalized_height, self.finalized_hash, "state-root"

    def _blocks_by_height(self, index, start, end):
        self.block_reads += 1
        if self.blocks_error is not None:
            raise self.blocks_error
        return self.blocks


class BranchWaitTests(unittest.TestCase):
    def test_ancestry_walks_justifications(self):
        self.assertEqual(drill.block_ancestry("m", BLOCKS), {"m", "b", "v", "a", "genesis"})

    def test_conflicting_victim_branch_tips_are_not_required_ancestors(self):
        # The victim's conflicting payment/capacity blocks may be rejected by the merge; the
        # quorum-produced online branch is the required accounting ancestry.
        self.assertEqual(
            drill.branch_accounting_required_tips({"online-1", "online-2"}, {"victim"}),
            {"online-1", "online-2"},
        )

    def test_missing_branch_is_rejected_then_a_later_containing_block_is_accepted(self):
        missing = FakeDevnet(3, "b", BLOCKS)
        with patch.object(drill.time, "sleep", lambda _: None), \
                self.assertRaisesRegex(drill.DrillError, r"missing branch tips \['v'\]"):
            drill.Devnet.wait_agreed_finalized_containing(
                missing, [0], 2, {"b", "v"}, timeout=0.01
            )

        containing = FakeDevnet(4, "m", BLOCKS)
        agreed = drill.Devnet.wait_agreed_finalized_containing(
            containing, [0], 2, {"b", "v"}, timeout=1.0
        )
        self.assertEqual(agreed["block"], "m")
        self.assertEqual(agreed["height"], 4)

    def test_disagreeing_validators_are_not_an_agreement(self):
        class Disagree(FakeDevnet):
            def _finalized_info(self, index, via_container=False):
                return self.finalized_height, f"hash-{index}", "state-root"

        disagree = Disagree(4, "m", BLOCKS)
        with patch.object(drill.time, "sleep", lambda _: None), \
                self.assertRaisesRegex(drill.DrillError, "did not agree on a finalized block"):
            drill.Devnet.wait_agreed_finalized_containing(
                disagree, [0, 1], 2, {"m"}, timeout=0.01
            )

    def test_same_block_with_different_state_roots_is_not_agreement(self):
        devnet = FakeDevnet(4, "m", BLOCKS)
        # The height, hash and ancestry qualify on both polls; only the roots differ.
        observations = [
            (4, "m", "root-a"), (4, "m", "root-b"),
            (4, "m", "agreed-root"), (4, "m", "agreed-root"),
        ]
        with patch.object(devnet, "_finalized_info", side_effect=observations), \
                patch.object(drill.time, "sleep"):
            agreed = drill.Devnet.wait_agreed_finalized_containing(
                devnet, [0, 1], 4, {"m"}, timeout=1.0
            )
        self.assertEqual(agreed["state_root"], "agreed-root")

    def test_a_block_list_failure_is_retried_then_reported(self):
        failing = FakeDevnet(4, "m", BLOCKS, blocks_error=drill.DrillError("unavailable"))
        with patch.object(drill.time, "sleep", lambda _: None), \
                self.assertRaisesRegex(drill.DrillError, "missing branch tips"):
            drill.Devnet.wait_agreed_finalized_containing(
                failing, [0], 2, {"m"}, timeout=0.02
            )
        self.assertGreater(failing.block_reads, 0)


if __name__ == "__main__":
    unittest.main()
