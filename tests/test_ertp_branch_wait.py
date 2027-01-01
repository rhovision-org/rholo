#!/usr/bin/env python3
"""The branch-accounting drill requires an agreed finalized state containing the required tips."""
import importlib.util
from pathlib import Path
import socket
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


class PortChoiceTests(unittest.TestCase):
    @staticmethod
    def _non_loopback_address():
        try:
            with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as probe:
                probe.connect(("192.0.2.1", 9))  # UDP connect sends nothing; reads the route's source
                ip = probe.getsockname()[0]
        except OSError:
            return None
        return None if ip.startswith("127.") else ip

    def test_port_probe_sees_a_listener_on_a_non_loopback_address(self):
        # A listener on a specific non-loopback address leaves 127.0.0.1 free; docker binds
        # 0.0.0.0 and the container start fails "address already in use" (hosted run 2027-01-01).
        ip = self._non_loopback_address()
        if ip is None:
            self.skipTest("no non-loopback IPv4 address on this host")
        holder = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        try:
            holder.bind((ip, 0))
        except OSError:
            holder.close()
            self.skipTest(f"cannot bind a listener on {ip}")
        with holder:
            holder.listen(1)
            port = holder.getsockname()[1]
            self.assertFalse(drill.port_free(port))

    def test_find_base_skips_ports_an_earlier_range_claimed(self):
        every = {b + i * 1000 for b in range(21000, 31000, 1000) for i in range(4)}
        free = {24000, 25000, 26000, 27000}  # only base 24000's four slots
        reserved = frozenset(every - free)
        with patch.object(drill, "port_free", lambda _: True):
            self.assertEqual(drill.find_base(4, 21000, 31000, reserved), 24000)

    def test_find_base_refuses_when_no_range_is_free(self):
        with patch.object(drill, "port_free", lambda _: False), \
                self.assertRaisesRegex(drill.DrillError, "free host-port range"):
            drill.find_base(4, 21000, 31000)

    def test_start_retries_a_port_conflict_on_a_new_choice(self):
        with patch.object(
            drill, "find_base", side_effect=[21000, 32000, 42000, 22000, 33000, 43000]
        ):
            devnet = drill.Devnet(Path("/nonexistent"), validators=4, autopropose=True)
            attempts = []

            def start_once():
                attempts.append((devnet.grpc_base, devnet.http_base, devnet.admin_base))
                if len(attempts) == 1:
                    raise drill.DrillError(
                        "devnet.sh up failed (125): failed to bind host port for "
                        "0.0.0.0:51000:40405/tcp: address already in use"
                    )

            with patch.object(devnet, "_start_once", side_effect=start_once), \
                    patch.object(drill.time, "sleep", lambda _: None):
                devnet.start()
        self.assertEqual(
            attempts, [(21000, 32000, 42000), (22000, 33000, 43000)]
        )

    def test_start_does_not_retry_a_non_port_failure(self):
        with patch.object(drill, "find_base", side_effect=[21000, 32000, 42000]):
            devnet = drill.Devnet(Path("/nonexistent"), validators=4, autopropose=True)
            calls = {"n": 0}

            def start_once():
                calls["n"] += 1
                raise drill.DrillError("devnet.sh up failed (125): genesis did not commit")

            with patch.object(devnet, "_start_once", side_effect=start_once), \
                    patch.object(drill.time, "sleep", lambda _: None), \
                    self.assertRaisesRegex(drill.DrillError, "genesis did not commit"):
                devnet.start()
        self.assertEqual(calls["n"], 1)


if __name__ == "__main__":
    unittest.main()
