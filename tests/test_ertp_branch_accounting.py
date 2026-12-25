"""Replay partition histories through the actual consensus drill, without Docker."""
import importlib.util
from pathlib import Path
import unittest
from unittest.mock import Mock, patch

script = Path(__file__).resolve().parents[1] / "tools" / "ertp-docker-e2e.py"
spec = importlib.util.spec_from_file_location("ertp_drill", script)
drill = importlib.util.module_from_spec(spec)
spec.loader.exec_module(drill)


def key(n):
    return f"{n:064x}"


class BranchAccounting(unittest.TestCase):
    def setUp(self):
        self.blocks = {}
        self.receipts = {}

        def block(n, height, parents, *fixtures):
            info = dict(blockHash=key(n), blockNumber=height, postStateHash=key(100 + n),
                        justifications=[key(p) for p in parents], rejectedDeploys=[])
            body = self.blocks[key(n)] = dict(blockInfo=info, deploys=[])
            for fixture in fixtures:
                sig = key(len(self.receipts) + 1) * 2
                body["deploys"].append(dict(sig=sig, errored=False))
                self.receipts[fixture + ".rho"] = dict(
                    fixture=fixture + ".rho", signature=sig, block_number=height,
                    status={"ProcessedWithSuccess": {"block": info}},
                )

        block(1, 14, [], "s6_setup")
        block(2, 15, [1], "s5_setup")
        block(10, 16, [2])
        block(11, 17, [10])
        block(3, 18, [11], "s5_online_dep")
        block(4, 19, [3], "s5_online_cap")
        block(5, 16, [2], "s5_victim_dep", "s5_victim_cap")
        block(12, 19, [3])
        block(6, 20, [12])       # Height qualifies, online maximum absent.
        block(7, 21, [4, 6])    # Holdings look right, isolated branch still absent.
        block(8, 22, [7, 5])    # Both histories, including both signatures in block 5.
        block(9, 23, [8])
        block(13, 18, [11])
        block(14, 19, [13])
        block(15, 20, [14])     # Neither online receipt has arrived on this path.
        self.probes = []
        self.disagree = set()
        self.pending = {key(15)}
        self.broken = {key(6)}

    def run_history(self, *tips):
        dev = drill.Devnet.__new__(drill.Devnet)
        dev.validators = 4
        dev.genesis_hash = key(0)
        dev.http_base = 32000
        for method in ("start", "reset_node", "disconnect_node", "connect_node",
                       "_wait_finalized_at_least", "wait_public", "probe_fixture"):
            setattr(dev, method, Mock())
        dev.deploy_auto = lambda i, paths, **kw: [self.receipts[p.name] for p in paths]
        clock = Mock()
        elapsed = 0

        def sleep(seconds):
            nonlocal elapsed
            elapsed += seconds

        clock.time.side_effect = clock.monotonic.side_effect = lambda: elapsed
        clock.sleep.side_effect = sleep
        poll = 0

        def finalized(index, **kwargs):
            nonlocal poll
            h = key(tips[min(poll, len(tips) - 1)])
            poll += index == 3
            info = self.blocks[h]["blockInfo"]
            root = key(999) if index == 3 and h in self.disagree else info["postStateHash"]
            return info["blockNumber"], h, root

        def probe(index, term, *, block_hash, **kwargs):
            self.probes.append((index, block_hash))
            if "s5-dep-setup" in term and block_hash in self.pending:
                value = ["PENDING"]
            elif "s5-cap-online" in term:
                value = [] if block_hash in self.broken else ["LIVE_MAX"]
            elif "aggregate supply limit exceeded" in term and block_hash in self.broken:
                value = ["FAIL:capacity-exhausted"]
            else:
                value = ["PASS"]
            return [{"ExprString": {"data": s}} for s in value]

        dev._finalized_info = finalized
        dev.probe = probe
        results = []
        with patch.object(drill, "time", clock), patch.object(drill, "docker_image_id"), \
             patch.object(drill, "http_json", lambda url, timeout: self.blocks[url.rsplit("/", 1)[1]]):
            drill.run_consensus(Path("."), dev, results)
        return results[-1]

    def test_earliest_agreement_can_omit_the_online_mint(self):
        result = self.run_history(6, 7, 8)
        self.assertEqual(result["status"], "PASS")
        self.assertEqual(result["finalized"]["block"], key(8))
        self.assertCountEqual(self.probes, [(i, key(8)) for i in range(4)] * 3)

    def test_earliest_agreement_can_omit_deposits(self):
        result = self.run_history(15, 8)
        self.assertEqual(result["finalized"]["block"], key(8))
        self.assertFalse(any(h == key(15) for _, h in self.probes))

    def test_pending_at_complete_state_fails_without_reprobing(self):
        self.pending.add(key(8))
        with self.assertRaisesRegex(drill.DrillError, "PENDING"):
            self.run_history(8, 9)
        # First failed deposit, then both capacity checks on all four.
        self.assertCountEqual(self.probes, [(0, key(8))] + [(i, key(8)) for i in range(4)] * 2)

    def test_missing_isolated_branch_fails_even_with_passing_balances(self):
        with self.assertRaisesRegex(drill.DrillError, "s5_victim"):
            self.run_history(7)
        self.assertFalse(self.probes)

    def test_disagreement_on_state_root_prevents_accounting(self):
        self.disagree.add(key(8))
        result = self.run_history(8, 9)
        self.assertEqual(result["finalized"]["block"], key(9))
        self.assertEqual({h for _, h in self.probes}, {key(9)})

    def test_complete_but_broken_state_cannot_be_skipped(self):
        self.broken.add(key(8))
        with self.assertRaisesRegex(drill.DrillError, "FAIL:capacity-exhausted"):
            self.run_history(8, 9)
        self.assertEqual({h for _, h in self.probes}, {key(8)})

    def test_two_deploys_in_one_block_require_both_signatures(self):
        self.blocks[key(5)]["deploys"].pop()
        with self.assertRaisesRegex(drill.DrillError, "s5_victim_cap"):
            self.run_history(8)
        self.assertFalse(self.probes)


if __name__ == "__main__":
    unittest.main()
