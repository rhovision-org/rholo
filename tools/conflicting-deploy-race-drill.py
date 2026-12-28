#!/usr/bin/env python3
"""Issue #803: two conflicting deploys sent to two validators stop no chain.

Disposable four-validator Docker devnet only. Start one with:

    DEVNET_PREFIX=devnet DEVNET_NODE_MEMORY=4g tools/devnet.sh up --validators 4 --fresh \
        --no-autopropose --no-propose-on-deploy --epoch-length 10

The drill drives every proposal itself. In particular, after the two conflicting deploys are
submitted it proposes on the two holding validators at the same moment, so their blocks are built
on the same parent rather than one being included after the other by an autopropose timer.

Then run:

    DEVNET_PREFIX=devnet tools/conflicting-deploy-race-drill.py --out /tmp/race-803.json

The drill seeds `@"race"!(0)`, sends the two conflicting linear consumers to two validators at the
same moment, keeps proposing, and requires: all four validators agree on the finalized block, one
deploy is recorded in a finalized block's `rejectedDeploys`, and the settlement route reports the
dropped deploy as `finalizedRejected` with `settlementConfirmed: false`.
"""
from __future__ import annotations

import argparse
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import threading
import time

TOOLS = Path(__file__).resolve().parent
SPEC = importlib.util.spec_from_file_location("fork_point_803", TOOLS / "n420-fork-point.py")
fork = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(fork)

PREFIX = os.environ.get("DEVNET_PREFIX", "devnet")
NETWORK = os.environ.get("DEVNET_NETWORK", "devnet")
CONTAINERS = [
    f"{PREFIX}-bootstrap",
    f"{PREFIX}-validator-1",
    f"{PREFIX}-validator-2",
    f"{PREFIX}-validator-3",
]
SEED = '@"race"!(0)'
TERM_A = 'for(@x <- @"race"){ @"won"!("A") }'
TERM_B = 'for(@x <- @"race"){ @"won"!("B") }'


def request(node, path):
    return fork.request(node, path)


_TICKS = [0]


def tick_deploy(node, height):
    """Submit a fresh trivial deploy so a round-limited proposer still has new work to propose.

    With autopropose and propose-on-deploy off (the controlled race), manual proposals reach a
    point where every validator has the same tip and refuses "must wait for more blocks" / no new
    deploys; observed stalled at height 14. A new deploy per retry keeps blocks (and therefore
    finality of the rejection record) moving without re-enabling background production.
    """
    _TICKS[0] += 1
    try:
        fork.deploy(node, f'@"law803-tick"!({_TICKS[0]})', height)
    except Exception:
        pass


def propose(node):
    """Propose with a bound: a gRPC propose call can wait on a node that is between rounds, and
    an unbounded docker exec would stall the whole drill's retry loop (observed in CI at height 14)."""
    try:
        return subprocess.run(
            ["docker", "exec", node, "rnode", "propose"],
            text=True,
            capture_output=True,
            check=False,
            timeout=20,
        )
    except subprocess.TimeoutExpired:
        return None


def finalized(node):
    response = request(node, "/api/last-finalized-block")
    return response.get("blockInfo", response)


def blocks(node, depth=50):
    response = request(node, f"/api/blocks/{depth}")
    if isinstance(response, dict):
        response = response.get("blocks")
    return response if isinstance(response, list) else []


def block_info(node, block_hash):
    return fork.block_info(node, block_hash)


def find_carrier(node, term, minimum_height):
    for block in sorted(blocks(node, 50), key=lambda b: int(b.get("blockNumber", 0))):
        if int(block.get("blockNumber", 0)) <= minimum_height or int(block.get("deployCount", 0)) < 1:
            continue
        body = request(node, f"/api/block/{block['blockHash']}")
        if not isinstance(body, dict) or not isinstance(body.get("deploys"), list):
            continue
        for deploy in body["deploys"]:
            if isinstance(deploy, dict) and deploy.get("term") == term:
                return block, deploy.get("sig")
    return None, None


def wait_finalized_above(nodes, height, timeout):
    """Wait until every node reports the **same** finalized block above `height`.

    Returning as soon as each node is merely above the height reads a node that has not caught up
    with the others (observed in CI: two nodes at block 3 and two at block 4) and reports it as
    disagreement. Agreement is the property; wait for it rather than assert at the first poll.
    """
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        try:
            views = {node: finalized(node) for node in nodes}
            hashes = {v.get("blockHash") for v in views.values()}
            states = {v.get("postStateHash") for v in views.values()}
            if (
                all(int(v.get("blockNumber", 0)) > height for v in views.values())
                and len(hashes) == 1
                and len(states) == 1
                and None not in hashes
                and None not in states
            ):
                return views
        except Exception:
            pass
        for node in nodes:
            propose(node)
        time.sleep(2)
    raise AssertionError(f"no agreed finalized block above {height} within {timeout}s")


def query_settlement(node, signature):
    return request(node, f"/api/v1/deploy-settlement/{signature}")


def main(argv):
    parser = argparse.ArgumentParser()
    parser.add_argument("--out", default="/tmp/race-803.json")
    parser.add_argument("--timeout", type=int, default=300)
    args = parser.parse_args(argv)
    out = Path(args.out)
    out.parent.mkdir(parents=True, exist_ok=True)
    record = {"issue": 803, "result": "INCOMPLETE", "steps": [], "containers": CONTAINERS}

    def step(name, value):
        record["steps"].append({"stage": name, "value": value})
        out.write_text(json.dumps(record, indent=2, sort_keys=True) + "\n")
        print("STAGE:", name, flush=True)

    try:
        fork.wait_all(CONTAINERS, args.timeout)
        baseline = fork.tip(CONTAINERS[0])
        seed_height = int(baseline.get("blockNumber", 0))
        step("baseline", {"height": seed_height, "hash": baseline.get("blockHash")})

        fork.deploy(CONTAINERS[0], SEED, seed_height)
        for node in CONTAINERS:
            propose(node)
        seed, seed_sig = None, None
        deadline = time.monotonic() + args.timeout
        while time.monotonic() < deadline and seed is None:
            seed, seed_sig = find_carrier(CONTAINERS[0], SEED, seed_height)
            if seed is None:
                for node in CONTAINERS:
                    propose(node)
                time.sleep(2)
        if seed is None:
            raise AssertionError("the race seed never landed in a block")
        step("seed", {"block": seed, "sig": seed_sig})
        final_before = wait_finalized_above(CONTAINERS, int(seed.get("blockNumber", 0)) - 1, args.timeout)
        step("seed_finalized", final_before)
        race_start_height = max(int(v.get("blockNumber", 0)) for v in final_before.values())

        target_a, target_b = CONTAINERS[0], CONTAINERS[2]

        # Hold both validators on the same tip first: a race between two different parents is not
        # the conflicting-consumer case.
        def common_tip():
            tips = {}
            for node in CONTAINERS:
                info = fork.tip(node)
                if not isinstance(info, dict) or not info.get("blockHash"):
                    return None
                tips[node] = info["blockHash"]
            return tips if len(set(tips.values())) == 1 else None

        tip_deadline = time.monotonic() + args.timeout
        while time.monotonic() < tip_deadline and common_tip() is None:
            time.sleep(2)
        if common_tip() is None:
            raise AssertionError("the validators did not settle on one common tip before the race")
        step("common_tip", common_tip())

        # Isolate target_b while the two blocks are built. Without the partition, propose-on-deploy
        # or gossip ordering lets the second proposal see the first block and build on it, so the
        # "conflict" is sequential execution and nothing is rejected (observed in CI: block 6 on
        # top of block 5). Each side now builds on the same parent; healing reconnects them.
        disconnect = fork.run(["docker", "network", "disconnect", NETWORK, target_b], check=False)
        if disconnect.returncode != 0:
            raise AssertionError(f"could not isolate {target_b}: {disconnect.stderr}")

        barrier = threading.Barrier(2)
        errors = []

        def send(node, term):
            try:
                barrier.wait(timeout=30)
                fork.deploy(node, term, seed_height)
            except Exception as exc:  # recorded below
                errors.append(f"{node}: {exc}")

        try:
            threads = [
                threading.Thread(target=send, args=(target_a, TERM_A)),
                threading.Thread(target=send, args=(target_b, TERM_B)),
            ]
            for thread in threads:
                thread.start()
            for thread in threads:
                thread.join(timeout=args.timeout)
            if errors:
                raise AssertionError(f"race deploy submission failed: {errors}")

            # Build the two blocks on the same parent on the two isolated sides at the same moment.
            propose_barrier = threading.Barrier(2)
            propose_errors = []

            def propose_target(node):
                try:
                    propose_barrier.wait(timeout=30)
                    propose(node)
                except Exception as exc:  # recorded below
                    propose_errors.append(f"{node}: {exc}")

            proposers = [
                threading.Thread(target=propose_target, args=(target_a,)),
                threading.Thread(target=propose_target, args=(target_b,)),
            ]
            for thread in proposers:
                thread.start()
            for thread in proposers:
                thread.join(timeout=args.timeout)
            if propose_errors:
                raise AssertionError(f"race block proposal failed: {propose_errors}")
        finally:
            fork.run(["docker", "network", "connect", NETWORK, target_b], check=False)

        # Keep the network producing while both blocks are found.
        block_a, sig_a = None, None
        block_b, sig_b = None, None
        deadline = time.monotonic() + args.timeout
        while time.monotonic() < deadline:
            block_a, sig_a = find_carrier(CONTAINERS[0], TERM_A, seed_height)
            block_b, sig_b = find_carrier(CONTAINERS[0], TERM_B, seed_height)
            if sig_a and sig_b:
                break
            tick_deploy(CONTAINERS[0], seed_height)
            for node in CONTAINERS:
                propose(node)
            time.sleep(2)
        if not (sig_a and sig_b):
            raise AssertionError("the two conflicting deploys did not both enter blocks")
        step("race_deploys", {"a": {"block": block_a, "sig": sig_a},
                              "b": {"block": block_b, "sig": sig_b}})

        race_target = max(
            int(block_a.get("blockNumber", 0)),
            int(block_b.get("blockNumber", 0)),
            race_start_height,
        )

        # The rejection is recorded when the finalising merge includes the sibling pair, which can
        # be several blocks after the carriers are first visible. Poll for the record rather than
        # failing at the first look; fresh deploys keep the manually-driven proposers producing.
        def collect_rejected():
            seen = set()
            for node in CONTAINERS:
                for info in blocks(node, 50):
                    for rejected_id in info.get("rejectedDeploys", []):
                        seen.add(rejected_id)
            return seen

        deadline = time.monotonic() + args.timeout
        loser = winner = None
        rejected = set()
        while time.monotonic() < deadline:
            rejected = collect_rejected()
            if sig_a in rejected or sig_b in rejected:
                loser = sig_a if sig_a in rejected else sig_b
                winner = sig_b if loser == sig_a else sig_a
                break
            tick_deploy(CONTAINERS[0], seed_height)
            for node in CONTAINERS:
                propose(node)
            time.sleep(2)
        if loser is None or winner is None:
            raise AssertionError(
                f"neither conflicting deploy was recorded rejected; rejected={sorted(rejected)}"
            )
        step("rejection", {"winner": winner, "loser": loser, "rejected": sorted(rejected)})

        # Wait until the rejection record itself is finalized before reading settlement, and keep
        # proposing so finality reaches the block that carries it.
        deadline = time.monotonic() + args.timeout
        loser_settlement = None
        winner_settlement = None
        while time.monotonic() < deadline:
            loser_settlement = query_settlement(CONTAINERS[0], loser)
            winner_settlement = query_settlement(CONTAINERS[0], winner)
            if loser_settlement.get("stage") == "finalizedRejected":
                break
            tick_deploy(CONTAINERS[0], seed_height)
            for node in CONTAINERS:
                propose(node)
            time.sleep(2)
        if loser_settlement.get("stage") != "finalizedRejected":
            raise AssertionError(f"the dropped deploy was not finalizedRejected: {loser_settlement}")
        if loser_settlement.get("settlementConfirmed") is not False:
            raise AssertionError(f"the dropped deploy claimed settlement: {loser_settlement}")
        if winner_settlement.get("settlementConfirmed") is not True:
            raise AssertionError(f"the kept deploy did not settle: {winner_settlement}")
        for node in CONTAINERS:
            loser_view = query_settlement(node, loser)
            winner_view = query_settlement(node, winner)
            if loser_view.get("stage") != "finalizedRejected" or loser_view.get("settlementConfirmed") is not False:
                raise AssertionError(f"node {node} does not report the dropped deploy rejected: {loser_view}")
            if winner_view.get("settlementConfirmed") is not True:
                raise AssertionError(f"node {node} does not report the kept deploy settled: {winner_view}")
        step("settlement", {"winner": winner_settlement, "loser": loser_settlement})

        # Finality must be past the carriers and all validators must agree on what settled.
        views = wait_finalized_above(CONTAINERS, race_target - 1, args.timeout)
        hashes = {v.get("blockHash") for v in views.values()}
        post_states = {v.get("postStateHash") for v in views.values()}
        if len(hashes) != 1 or None in hashes:
            raise AssertionError(f"validators disagree on the finalized block: {views}")
        if len(post_states) != 1 or None in post_states:
            raise AssertionError(f"validators disagree on the finalized state: {views}")
        step("finalized_agreement", {"views": views})
        record["result"] = "PASS"
    except Exception as exc:
        record["result"] = "FAIL"
        record["error"] = f"{type(exc).__name__}: {exc}"
        raise
    finally:
        out.write_text(json.dumps(record, indent=2, sort_keys=True) + "\n")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
