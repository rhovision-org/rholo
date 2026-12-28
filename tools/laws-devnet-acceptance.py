#!/usr/bin/env python3
"""Docker devnet acceptance scenarios for Laws 130-133, including issue #803.

Why this exists. The register's Rust witnesses for Laws 130-133 are in-process
(rspace property tests, the supervisor/typed corpus, the merge-progress property test).
Those tie the laws to the code; they do not observe a running network. This tool drives a
disposable four-validator devnet (``tools/devnet.sh``) through the externally visible
promise of each law and records a JSON result per scenario:

  * ``law130`` — two waiting peeks are served and a published datum survives for a later
    linear consumer; a validator restart reproduces the same finalised state and markers
    (play/replay parity). The exactly-once firing is pinned in-process by Law 130b's
    execution tests; the live arm checks survival and replay agreement.
  * ``law131`` — with one of four validators stopped (the remaining three keep a
    supermajority) the chain does not stop silently: finality continues under work, the
    survivors stay responsive and ``/health`` names its state; the stopped validator can rejoin.
  * ``law132`` — ``/health`` is the projection of the node's phase (a not-ready answer
    always names a reason; a catching-up sample carries its coordinates), and malformed
    bytes sent to the gRPC port do not wedge or kill the node.
  * ``issue803`` — runs ``tools/conflicting-deploy-race-drill.py`` (the issue's
    four-validator race) and requires PASS, then restarts a validator and requires the
    agreement and the rejected-deploy settlement reading to survive the restart.

All scenarios run the devnet with background proposal off (``--no-autopropose
--no-propose-on-deploy`` and ``--no-attest-on-new-blocks``, which is otherwise on by default and
makes every validator propose on every remote block). Every block is driven by the harness: one
deploy is submitted to the bootstrap and then one complete proposal round is made over the live
validators. With no background tap competing, each round is one partition of sibling blocks on
the round's shared parents, so the scenario observes the law it names rather than merge fork
resolution, which the ``issue803`` controlled-fork drill covers.

Every scenario brings its own fresh devnet up and always tears it down. The result
classification is explicit: PASS / FAIL / PRECONDITION / ENVIRONMENT; "not run" is never
PASS. A contradiction is FAIL; no Docker runtime is ENVIRONMENT.

Usage:
    python3 tools/laws-devnet-acceptance.py --scenarios law130,law131,law132,issue803 \
        --out target/laws-devnet

Run the offline controls first (no Docker needed):
    python3 -m unittest tests/test_laws_devnet_acceptance.py -v
"""
from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import time
from datetime import datetime, timezone
from pathlib import Path
from typing import Any, Callable

ROOT = Path(__file__).resolve().parents[1]
TOOLS = ROOT / "tools"
DEVNET = TOOLS / "devnet.sh"
RACE_DRILL = TOOLS / "conflicting-deploy-race-drill.py"
DEPLOYER_KEY = "a68a6e6cca30f81bd24a719f3145d20e8424bd7b396309b0708a16c7d8000b76"
SHARD = "/root"
DEFAULT_PREFIX = "laws-acc"
VALIDATORS = 4
SCENARIOS = ("law130", "law131", "law132", "issue803")


class PreconditionNotMet(RuntimeError):
    """The run could not reach the state the scenario must observe."""


class EnvironmentUnavailable(RuntimeError):
    """The venue (Docker, the devnet) is unavailable; not a product failure."""


# --- pure assertions (unit-tested offline in tests/test_laws_devnet_acceptance.py) --------


def require(condition: bool, message: str) -> None:
    if not condition:
        raise AssertionError(message)


def check_finalized_agreement(
    views: dict[str, dict[str, Any]], label: str = "finalized", expected: int = VALIDATORS
) -> None:
    """Every live validator reports the same finalized block hash and post-state hash."""
    require(len(views) >= expected, f"{label}: expected {expected} validator views, got {len(views)}")
    hashes = {node: view.get("blockHash") for node, view in views.items()}
    require(all(isinstance(h, str) and h for h in hashes.values()), f"{label}: missing blockHash in {hashes}")
    require(len(set(hashes.values())) == 1, f"{label}: validators disagree on the finalized block: {hashes}")
    states = {node: view.get("postStateHash") for node, view in views.items()}
    require(
        all(isinstance(s, str) and s for s in states.values()),
        f"{label}: missing postStateHash in {states}",
    )
    require(len(set(states.values())) == 1, f"{label}: validators disagree on the finalized state: {states}")


def check_settlement_confirmed(settlement: dict[str, Any], signature: str, label: str) -> None:
    """The kept deploy settled: settlementConfirmed true, never finalizedRejected."""
    require(
        settlement.get("settlementConfirmed") is True,
        f"{label}: kept deploy {signature} did not confirm settlement: {settlement}",
    )
    require(
        settlement.get("stage") != "finalizedRejected",
        f"{label}: kept deploy {signature} was reported rejected: {settlement}",
    )


def check_settlement_rejected(settlement: dict[str, Any], signature: str, label: str) -> None:
    """The dropped deploy is finalizedRejected and is never confirmed as settled."""
    require(
        settlement.get("stage") == "finalizedRejected",
        f"{label}: dropped deploy {signature} is not finalizedRejected: {settlement}",
    )
    require(
        settlement.get("settlementConfirmed") is False,
        f"{label}: dropped deploy {signature} claimed settlement: {settlement}",
    )


def rejected_pair(blocks: list[dict[str, Any]], sig_a: str, sig_b: str) -> tuple[str, str]:
    """Return (winner, loser) from the blocks' rejectedDeploys; exactly one of the pair is rejected."""
    rejected: set[str] = set()
    for info in blocks:
        for deploy_id in info.get("rejectedDeploys") or []:
            rejected.add(deploy_id)
    losers = [sig for sig in (sig_a, sig_b) if sig in rejected]
    require(
        len(losers) == 1,
        f"expected exactly one conflicting deploy in rejectedDeploys, got rejected={sorted(rejected)} pair=({sig_a},{sig_b})",
    )
    loser = losers[0]
    winner = sig_b if loser == sig_a else sig_a
    return winner, loser


def check_health_contract(health: dict[str, Any], label: str) -> None:
    """Law 132c: /health is the projection of one owned phase; a false ready names its reason."""
    require(isinstance(health, dict), f"{label}: /health is not an object: {health!r}")
    if health.get("phase") == "unavailable" or (
        "error" in health and "readyReasons" not in health
    ):
        # The 503 unavailable body: it still carries ready=false and an error, never a silent ok.
        require(health.get("ready") is False, f"{label}: unavailable body must be not ready")
        return
    require("ready" in health, f"{label}: /health has no ready field")
    ready = health.get("ready")
    reasons = health.get("readyReasons")
    require(isinstance(ready, bool), f"{label}: ready is not a boolean: {ready!r}")
    require(isinstance(reasons, list), f"{label}: readyReasons is not a list: {reasons!r}")
    require(
        all(isinstance(r, str) and r for r in reasons),
        f"{label}: readyReasons carries an empty reason: {reasons!r}",
    )
    if ready:
        require(reasons == [], f"{label}: ready=true carries reasons {reasons!r}")
    else:
        require(reasons, f"{label}: ready=false names no reason")
    phase = health.get("phase")
    if phase == "catching-up":
        require(ready is False, f"{label}: a catching-up shard must not be ready")
        coords = health.get("catchUp")
        require(isinstance(coords, dict), f"{label}: catching-up has no catchUp coordinates: {coords!r}")
        for key in ("supported", "own", "peerTip"):
            require(isinstance(coords.get(key), int), f"{label}: catchUp.{key} missing: {coords!r}")
    if phase in ("starting", "syncing"):
        require(ready is False, f"{label}: a {phase} shard must not be ready")


def stall_is_named(health: dict[str, Any], baseline_episodes: int) -> bool:
    """A stalled node says so: sustained flag set, or a new stall episode recorded."""
    if health.get("finalityStalled") is True:
        return True
    episodes = health.get("finalityStallEpisodes")
    return isinstance(episodes, int) and episodes > baseline_episodes


def check_peek_markers(values: dict[str, list[int]], label: str) -> None:
    """Both waiting peeks observed 42, and the datum survived for the linear consumer."""
    for marker in ("law130-peek-one", "law130-peek-two", "law130-consumed"):
        require(42 in values.get(marker, []), f"{label}: marker {marker} did not observe 42: {values}")


def all_validators_ready(healths: list[Any]) -> bool:
    """Every validator reports running and ready before a scenario submits its first deploy."""
    return len(healths) >= VALIDATORS and all(
        isinstance(h, dict) and h.get("phase") == "running" and h.get("ready") is True
        for h in healths
    )


def expr_ints(expr: Any) -> list[int]:
    """Extract ExprInt values from an explore-deploy reply (the node's JSON expr shape)."""
    found: list[int] = []

    def walk(value: Any) -> None:
        if isinstance(value, dict):
            if "ExprInt" in value:
                data = value["ExprInt"].get("data")
                if isinstance(data, int) and not isinstance(data, bool):
                    found.append(data)
            for child in value.values():
                walk(child)
        elif isinstance(value, list):
            for child in value:
                walk(child)

    walk(expr)
    return found


# --- docker/devnet plumbing ---------------------------------------------------------------


def docker(*args: str, check: bool = True, timeout: float = 120) -> subprocess.CompletedProcess:
    return subprocess.run(["docker", *args], check=check, text=True, capture_output=True, timeout=timeout)


class Devnet:
    def __init__(self, out_dir: Path, prefix: str, scenario: str):
        self.out_dir = out_dir
        self.prefix = prefix
        self.scenario = scenario
        self.network = f"{prefix}-net"
        self.log_path = out_dir / f"devnet-up-{scenario}.log"
        self.env = dict(os.environ)
        self.env.update(
            {
                "DEVNET_PREFIX": prefix,
                "DEVNET_NETWORK": self.network,
                "DEVNET_NODE_MEMORY": os.environ.get("DEVNET_NODE_MEMORY", "4g"),
                "DEVNET_UP_STATE": f"target/{prefix}-{scenario}-up-state",
            }
        )
        # Attest-on-new-blocks is on by default and makes every validator propose on every remote
        # block even when autopropose and propose-on-deploy are off (observed in CI: four sibling
        # blocks per height, and the merge rejecting the deploy's chain as a fork). The scenarios
        # drive every proposal themselves.
        extra = self.env.get("DEVNET_EXTRA_FLAGS", "")
        if "--no-attest-on-new-blocks" not in extra:
            self.env["DEVNET_EXTRA_FLAGS"] = f"{extra} --no-attest-on-new-blocks".strip()
        self.containers = [
            f"{prefix}-bootstrap",
            f"{prefix}-validator-1",
            f"{prefix}-validator-2",
            f"{prefix}-validator-3",
        ]
        self._deploy_counter = 0
        # Controlled production: the harness proposes one validator at a time after its deploy.
        # Concurrent timers from four validators fork on nearly every block (seen in CI: the law130
        # linear consumer landed in a block the merge then rejected as a fork).
        self.autopropose = False
        self.propose_on_deploy = False

    # lifecycle
    def up(self, timeout: float = 600) -> None:
        self.down()  # a previous scenario's leftovers cannot share a prefix
        args = [
            str(DEVNET),
            "up",
            "--validators",
            str(VALIDATORS),
            "--fresh",
            "--autopropose" if self.autopropose else "--no-autopropose",
            "--propose-on-deploy" if self.propose_on_deploy else "--no-propose-on-deploy",
            "--epoch-length",
            "10",
        ]
        with self.log_path.open("w") as log:
            proc = subprocess.run(
                args,
                cwd=str(ROOT),
                env=self.env,
                text=True,
                stdout=log,
                stderr=subprocess.STDOUT,
                timeout=timeout,
            )
        if proc.returncode != 0:
            tail = self.log_path.read_text(errors="replace")[-2000:]
            raise EnvironmentUnavailable(f"devnet.sh up failed ({proc.returncode}):\n{tail}")
        deadline = time.monotonic() + 300
        while time.monotonic() < deadline:
            try:
                if not all(self.status(c).get("latestBlockNumber", 0) >= 1 for c in self.containers):
                    time.sleep(1)
                    continue
                if not self.autopropose:
                    # No background production: a validator still catching up or not yet ready
                    # would build its first proposal on a stale fringe, and the merge then rejects
                    # that round's deploy chain as a fork. Wait until all four report running/ready.
                    if all_validators_ready([self.health(c) for c in self.containers]):
                        return
                    time.sleep(1)
                    continue
                # With autopropose on the chain is producing; wait until every validator has a
                # finalized block so a scenario's first read is a block, not the genesis-absent answer.
                views = [self.finalized(c) for c in self.containers]
                if all(isinstance(v, dict) and v.get("blockHash") for v in views):
                    return
            except Exception:
                pass
            time.sleep(1)
        raise EnvironmentUnavailable("the devnet started but its four validators never became ready")

    def down(self) -> None:
        try:
            subprocess.run(
                [str(DEVNET), "down", "-v"],
                cwd=str(ROOT),
                env=self.env,
                text=True,
                capture_output=True,
                timeout=120,
            )
        except Exception:
            pass

    def stop(self, container: str) -> None:
        proc = subprocess.run(
            [str(DEVNET), "stop", container],
            cwd=str(ROOT),
            env=self.env,
            text=True,
            capture_output=True,
            timeout=90,
        )
        if proc.returncode != 0:
            raise AssertionError(f"could not stop {container}: {proc.stdout + proc.stderr}")

    def start(self, container: str) -> None:
        proc = subprocess.run(
            [str(DEVNET), "start", container],
            cwd=str(ROOT),
            env=self.env,
            text=True,
            capture_output=True,
            timeout=90,
        )
        if proc.returncode != 0:
            raise AssertionError(f"could not start {container}: {proc.stdout + proc.stderr}")

    def capture_logs(self) -> dict[str, str]:
        captured: dict[str, str] = {}
        evidence = self.out_dir / "evidence" / self.scenario
        evidence.mkdir(parents=True, exist_ok=True)
        for container in self.containers:
            try:
                proc = subprocess.run(
                    ["docker", "logs", "--tail", "400", container],
                    text=True,
                    capture_output=True,
                    timeout=60,
                )
                text = proc.stdout + proc.stderr
            except Exception as error:
                text = f"docker logs failed: {error!r}"
            (evidence / f"{container}.log").write_text(text)
            captured[container] = str(evidence / f"{container}.log")
        return captured

    # HTTP through docker exec (works for a container without host port assumptions)
    def request(self, container: str, path: str, payload: Any = None, timeout: float = 60) -> Any:
        args = [
            "docker",
            "exec",
            "-i",
            container,
            "curl",
            "-sS",
            "--max-time",
            str(max(5, int(timeout) - 5)),
            "-X",
            "POST" if payload is not None else "GET",
        ]
        if payload is not None:
            args += ["-H", "content-type: application/json", "--data-binary", "@-"]
        args.append(f"http://127.0.0.1:40403{path}")
        proc = subprocess.run(
            args,
            input=json.dumps(payload) if payload is not None else None,
            text=True,
            capture_output=True,
            timeout=timeout,
        )
        if proc.returncode != 0:
            raise RuntimeError(f"HTTP {path} on {container} failed: {proc.stdout + proc.stderr}")
        return json.loads(proc.stdout)

    def status(self, container: str) -> dict[str, Any]:
        return self.request(container, "/api/status")

    def health(self, container: str) -> dict[str, Any]:
        return self.request(container, "/health")

    def finalized(self, container: str) -> dict[str, Any]:
        response = self.request(container, "/api/last-finalized-block")
        if not isinstance(response, dict):
            raise RuntimeError(f"{container}: no finalized block yet: {response!r}")
        info = response.get("blockInfo", response)
        if not isinstance(info, dict):
            raise RuntimeError(f"{container}: malformed last-finalized-block: {response!r}")
        return info

    def blocks(self, container: str, depth: int = 50) -> list[dict[str, Any]]:
        response = self.request(container, f"/api/blocks/{depth}")
        if isinstance(response, dict):
            response = response.get("blocks", [])
        return response if isinstance(response, list) else []

    def deploy(self, container: str, term: str, valid_after: int) -> str:
        self._deploy_counter += 1
        remote = f"/tmp/laws-acceptance-{self.prefix}-{self._deploy_counter}.rho"
        write = subprocess.run(
            ["docker", "exec", "-i", container, "sh", "-c", f"cat > {remote}"],
            input=term,
            text=True,
            capture_output=True,
            timeout=60,
        )
        if write.returncode != 0:
            raise RuntimeError(f"could not stage deploy on {container}: {write.stderr}")
        proc = subprocess.run(
            [
                "docker",
                "exec",
                "-i",
                container,
                "rnode",
                "--grpc-host",
                "localhost",
                "deploy",
                "--phlo-limit",
                "5000000",
                "--phlo-price",
                "1",
                "--private-key",
                DEPLOYER_KEY,
                "--shard-id",
                SHARD,
                "--valid-after-block-number",
                str(valid_after),
                remote,
            ],
            text=True,
            capture_output=True,
            timeout=120,
        )
        out = proc.stdout + proc.stderr
        match = __import__("re").search(r"DeployId is: ([0-9a-f]+)", out)
        if proc.returncode != 0 or not match:
            raise AssertionError(f"deploy was not accepted on {container}: {out[-1500:]}")
        return match.group(1)

    def propose(self, container: str) -> str | None:
        """Ask one validator to propose; return the new block hash when it reports success.

        The CLI prints ``Success! Block <hash> created and added.`` on a produced block and a
        refusal sentence otherwise (for example ``NoNewDeploys``). A refusal is returned as
        ``None`` so a caller can record it rather than treating it as a block.
        """
        try:
            proc = subprocess.run(
                ["docker", "exec", "-i", container, "rnode", "--grpc-host", "localhost", "propose"],
                text=True,
                capture_output=True,
                timeout=60,
            )
        except subprocess.TimeoutExpired:
            return None
        match = re.search(r"Success! Block ([0-9a-f]{64}) created and added", proc.stdout + proc.stderr)
        return match.group(1) if match else None

    def read_marker(self, container: str, name: str, block_hash: str) -> list[int]:
        term = f'new result in {{ for (@x <<- @"{name}") {{ result!(x) }} }}'
        response = self.request(
            container,
            "/api/v1/explore-deploy-by-block-hash",
            {"term": term, "blockHash": block_hash, "usePreStateHash": False},
            timeout=60,
        )
        return expr_ints(response.get("expr", []))


def wait_until(predicate: Callable[[], Any], timeout: float, description: str, interval: float = 1.0) -> Any:
    deadline = time.monotonic() + timeout
    last_error: Any = None
    while time.monotonic() < deadline:
        try:
            value = predicate()
            if value:
                return value
        except Exception as error:  # noqa: BLE001 - recorded and retried until the deadline
            last_error = error
        time.sleep(interval)
    raise AssertionError(f"timed out after {timeout}s waiting for {description} (last error: {last_error!r})")


def propose_round(devnet: Devnet, containers: list[str]) -> list[str]:
    """One round: every live validator is asked to propose once.

    Each validator's proposal is built on the round's parent snapshot, so a complete round is a
    full partition of sibling blocks, not a fork. Proposing on one validator alone cannot move
    the round; delaying the next validator until it has ingested the last block does not make the
    chain linear either, because its parent set is the round snapshot, and it leaves the round
    incomplete. Background taps are off, so these are the only proposals in flight.
    """
    produced: list[str] = []
    for node in containers:
        block_hash = devnet.propose(node)
        if block_hash is not None:
            produced.append(block_hash)
    return produced


def wait_finalized_above(
    devnet: Devnet, containers: list[str], height: int, timeout: float, propose: bool = False
) -> dict[str, dict[str, Any]]:
    def all_above() -> dict[str, dict[str, Any]] | None:
        views: dict[str, dict[str, Any]] = {}
        for node in containers:
            try:
                view = devnet.finalized(node)
            except Exception:
                return None
            if int(view.get("blockNumber", 0)) <= height:
                return None
            views[node] = view
        hashes = {view.get("blockHash") for view in views.values()}
        states = {view.get("postStateHash") for view in views.values()}
        if len(views) < 2 or len(hashes) != 1 or len(states) != 1 or None in hashes or None in states:
            return None
        return views

    def attempt() -> dict[str, dict[str, Any]] | None:
        views = all_above()
        if views is not None:
            return views
        if propose:
            propose_round(devnet, containers)
        return None

    result = wait_until(attempt, timeout, f"finalized height above {height}", interval=2.0)
    assert result is not None
    return result


def warm_up(devnet: Devnet, containers: list[str], timeout: float = 240) -> dict[str, dict[str, Any]]:
    """Drive proposal rounds until the fresh devnet has agreed on a finalized block.

    The first round after genesis is still establishing the round's full-partition fringe; a
    deploy placed in that round can land in a chain the merge then rejects as a fork. Let the
    network reach an agreed finalized block first, then submit work.
    """
    views = wait_finalized_above(devnet, containers, 0, timeout, propose=True)
    check_finalized_agreement(views, "warm-up", expected=len(containers))
    return views


def wait_settlement_confirmed(devnet: Devnet, container: str, signature: str, timeout: float) -> Any:
    def settled() -> Any:
        try:
            settlement = devnet.request(container, f"/api/v1/deploy-settlement/{signature}", timeout=30)
        except Exception:
            return None
        if isinstance(settlement, dict) and settlement.get("settlementConfirmed") is True:
            return settlement
        return None

    return wait_until(settled, timeout, f"deploy {signature} to settle in a finalized block")


def wait_deploy_status_processed(devnet: Devnet, container: str, signature: str, timeout: float) -> Any:
    def processed() -> Any:
        try:
            status = devnet.request(container, f"/api/v1/deploy-status/{signature}", timeout=30)
        except Exception:
            return None
        if isinstance(status, dict) and set(status.keys()) == {"NotProcessed"}:
            return None
        if status == "NotProcessed":
            return None
        return status

    return wait_until(processed, timeout, f"deploy {signature} to resolve")


def finalized_height_or_zero(devnet: Devnet, container: str) -> int:
    """The finalized height to anchor a deploy at; 0 before the first finalized block exists."""
    try:
        return int(devnet.finalized(container).get("blockNumber", 0))
    except Exception:
        return 0


def submit_and_finalize(
    devnet: Devnet,
    container: str,
    term: str,
    timeout: float = 240,
    viewers: list[str] | None = None,
) -> dict[str, Any]:
    """Submit one deploy and drive proposal rounds until it settles in agreed finalized state.

    ``viewers`` is the set of live validators whose finalized views must agree; by default all
    four. A scenario that has stopped a validator passes the surviving set. Proposals continue
    while the deploy is pending: stopping after the first agreed finalized block can leave the
    deploy out of that block and wait forever for a settlement nobody is proposing.
    """
    live = list(devnet.containers if viewers is None else viewers)
    base = finalized_height_or_zero(devnet, container)
    signature = devnet.deploy(container, term, base)
    deadline = time.monotonic() + timeout
    last_settlement: Any = None
    last_error: Any = None
    while time.monotonic() < deadline:
        try:
            propose_round(devnet, live)
            settlement = devnet.request(container, f"/api/v1/deploy-settlement/{signature}", timeout=30)
            last_settlement = settlement
            if isinstance(settlement, dict) and settlement.get("settlementConfirmed") is True:
                views = wait_finalized_above(
                    devnet, live, base, max(30.0, deadline - time.monotonic()), propose=True
                )
                check_finalized_agreement(views, f"after deploy {signature}", expected=len(live))
                status = wait_deploy_status_processed(devnet, container, signature, 60)
                return {
                    "signature": signature,
                    "height": int(views[container].get("blockNumber", 0)),
                    "status": status if isinstance(status, (str, dict)) else str(status),
                    "settlement": settlement,
                }
        except Exception as error:  # noqa: BLE001 - recorded on timeout; keep driving rounds
            last_error = error
        time.sleep(2)
    raise AssertionError(
        f"timed out after {timeout}s waiting for deploy {signature} to settle in a finalized "
        f"block (last settlement: {last_settlement!r}; last error: {last_error!r})"
    )


def restart_and_rejoin(devnet: Devnet, container: str, min_height: int, timeout: float = 300) -> None:
    devnet.stop(container)
    wait_until(
        lambda: docker("inspect", "-f", "{{.State.Running}}", container, check=False).stdout.strip() == "false",
        60,
        f"{container} to stop",
        interval=0.5,
    )
    devnet.start(container)
    wait_until(
        lambda: int(devnet.status(container).get("latestBlockNumber", 0)) >= min_height,
        timeout,
        f"{container} to catch up to height {min_height}",
        interval=1.0,
    )


# --- scenarios ---------------------------------------------------------------------------


def scenario_law130(devnet: Devnet, record: dict[str, Any]) -> None:
    devnet.up()
    nodes = devnet.containers
    record["details"]["warm_up"] = warm_up(devnet, nodes)
    record["details"]["baseline_status"] = {node: devnet.status(node) for node in nodes}

    peeks = [
        'for (@x <<- @"law130-export") { @"law130-peek-one"!(x) }',
        'for (@x <<- @"law130-export") { @"law130-peek-two"!(x) }',
    ]
    for term in peeks:
        record["details"].setdefault("deploys", []).append(
            {"term": term, **submit_and_finalize(devnet, nodes[0], term)}
        )
    record["details"].setdefault("deploys", []).append(
        {"term": '@"law130-export"!(42)', **submit_and_finalize(devnet, nodes[0], '@"law130-export"!(42)')}
    )
    record["details"].setdefault("deploys", []).append(
        {
            "term": 'for (@x <- @"law130-export") { @"law130-consumed"!(x) }',
            **submit_and_finalize(
                devnet, nodes[0], 'for (@x <- @"law130-export") { @"law130-consumed"!(x) }'
            ),
        }
    )

    views = wait_finalized_above(devnet, nodes, 0, 120, propose=False)
    check_finalized_agreement(views)
    final_hash = views[nodes[0]]["blockHash"]
    markers: dict[str, dict[str, list[int]]] = {}
    for node in nodes:
        values = {name: devnet.read_marker(node, name, final_hash) for name in
                  ("law130-peek-one", "law130-peek-two", "law130-consumed")}
        check_peek_markers(values, f"before restart on {node}")
        markers[node] = values
    record["details"]["markers_before_restart"] = markers

    # The merge must not have rejected any of the deploys whose effects the markers show.
    deploys = record["details"]["deploys"]
    settlement_before: dict[str, dict[str, Any]] = {}
    for node in nodes:
        row: dict[str, Any] = {}
        for deploy in deploys:
            signature = deploy["signature"]
            settlement = devnet.request(node, f"/api/v1/deploy-settlement/{signature}")
            check_settlement_confirmed(settlement, signature, f"law130 before restart on {node}")
            row[signature] = settlement
        settlement_before[node] = row
    record["details"]["settlement_before_restart"] = settlement_before

    # Restart one validator: the replayed state must carry the same markers and finalised state.
    min_height = int(views[nodes[0]].get("blockNumber", 0))
    restart_and_rejoin(devnet, nodes[1], min_height)
    # Drive one more agreed block so the restarted validator's replay is compared at a block
    # produced after it rejoined, not only at the block it caught up to.
    record["details"]["after_restart_deploy"] = submit_and_finalize(
        devnet, nodes[0], '@"law130-after-restart"!(1)', timeout=300
    )
    after = wait_finalized_above(devnet, nodes, min_height, 300, propose=False)
    check_finalized_agreement(after, "after restart")
    after_hash = after[nodes[0]]["blockHash"]
    replayed = {}
    for node in nodes:
        values = {name: devnet.read_marker(node, name, after_hash) for name in
                  ("law130-peek-one", "law130-peek-two", "law130-consumed")}
        check_peek_markers(values, f"after restart on {node}")
        replayed[node] = values
    record["details"]["markers_after_restart"] = replayed

    settlement_after: dict[str, dict[str, Any]] = {}
    for node in nodes:
        row: dict[str, Any] = {}
        for deploy in deploys:
            signature = deploy["signature"]
            settlement = devnet.request(node, f"/api/v1/deploy-settlement/{signature}")
            check_settlement_confirmed(settlement, signature, f"law130 after restart on {node}")
            row[signature] = settlement
        settlement_after[node] = row
    record["details"]["settlement_after_restart"] = settlement_after


def scenario_law131(devnet: Devnet, record: dict[str, Any]) -> None:
    devnet.up()
    nodes = devnet.containers
    record["details"]["warm_up"] = warm_up(devnet, nodes)
    survivors = nodes[:3]
    lost = nodes[3]
    record["details"]["baseline_deploy"] = submit_and_finalize(
        devnet, nodes[0], '@"law131-baseline"!(0)'
    )
    baseline_height = int(devnet.finalized(nodes[0]).get("blockNumber", 0))
    baseline = {node: devnet.health(node) for node in survivors}
    for node, health in baseline.items():
        check_health_contract(health, f"baseline {node}")
    record["details"]["baseline_health"] = baseline
    record["details"]["baseline_finalized"] = devnet.finalized(nodes[0])
    record["details"]["baseline_height"] = baseline_height

    # One of four validators is lost. The remaining three still hold a supermajority (>2/3 of the
    # 400 bonded stake), so finality must continue under admitted work — no silent stoppage — and
    # their health must keep naming its state. Losing a supermajority is a different case:
    # continuous production above MAX_PROPOSAL_FINALITY_LAG sets the deliberate operator-resume
    # isolation latch, so that arm is not a no-operator-action liveness test and is not driven here.
    devnet.stop(lost)
    record["details"]["stopped"] = [lost]
    ticks = []
    for index in range(3):
        ticks.append(
            submit_and_finalize(
                devnet,
                nodes[0],
                f'@"law131-tick"!({index})',
                viewers=survivors,
            )
        )
    record["details"]["survivor_deploys"] = ticks
    resumed = wait_finalized_above(
        devnet, survivors, baseline_height + 2, 240, propose=False
    )
    check_finalized_agreement(resumed, "one validator stopped", expected=len(survivors))
    health = {node: devnet.health(node) for node in survivors}
    for node, h in health.items():
        check_health_contract(h, f"one validator stopped: {node}")
    require(any(h.get("ready") is True for h in health.values()), "no surviving validator reports ready")
    record["details"]["finalized_without_validator"] = resumed
    record["details"]["health_without_validator"] = health
    record["details"]["stops_named"] = True

    # Bring it back and record its health projection; the survivors need not wait for it to pass
    # the scenario (a caught-up validator is not Law 131's claim here).
    devnet.start(lost)
    restart_health: list[dict[str, Any]] = []
    deadline = time.monotonic() + 20
    while time.monotonic() < deadline:
        try:
            h = devnet.health(lost)
        except Exception:
            time.sleep(0.5)
            continue
        if isinstance(h, dict) and "phase" in h:
            check_health_contract(h, "restarted validator")
            restart_health.append(h)
            if h.get("phase") == "running" and h.get("ready") is True:
                break
        time.sleep(0.5)
    record["details"]["restarted_health"] = restart_health[:5]


def scenario_law132(devnet: Devnet, record: dict[str, Any]) -> None:
    devnet.up()
    nodes = devnet.containers
    record["details"]["warm_up"] = warm_up(devnet, nodes)
    establish = submit_and_finalize(devnet, nodes[0], '@"law132-baseline"!(0)')
    baseline = {node: devnet.health(node) for node in nodes}
    for node, health in baseline.items():
        check_health_contract(health, f"baseline {node}")
    record["details"]["baseline_deploy"] = establish
    record["details"]["baseline_health"] = baseline

    # Malformed bytes at the gRPC port: the node must keep serving and the chain must keep
    # finalising with every validator agreeing.
    before = int(devnet.finalized(nodes[0]).get("blockNumber", 0))
    attempts = []
    bash = (
        "timeout 3 bash -c \"exec 3<>/dev/tcp/127.0.0.1/40401; "
        "printf 'not-a-grpc-frame\\r\\n' >&3; exec 3<&-\""
    )
    p = docker("exec", nodes[0], "bash", "-c", bash, check=False, timeout=30)
    attempts.append({"kind": "raw-bytes", "returncode": p.returncode})
    if p.returncode != 0:
        p2 = docker(
            "exec",
            nodes[0],
            "curl",
            "-sS",
            "--max-time",
            "3",
            "--http1.1",
            "-X",
            "POST",
            "--data-binary",
            "not-a-grpc-frame",
            "-H",
            "content-type: application/grpc",
            "http://127.0.0.1:40401/bad.Malformed",
            check=False,
            timeout=30,
        )
        attempts.append({"kind": "http1.1-to-grpc", "returncode": p2.returncode})
    record["details"]["malformed_attempts"] = attempts
    health = devnet.health(nodes[0])
    check_health_contract(health, "after malformed wire bytes")
    require(health.get("ok") is not False, f"node reports not ok after malformed bytes: {health}")
    record["details"]["after_malformed_deploy"] = submit_and_finalize(
        devnet, nodes[0], '@"law132-after-malformed"!(1)'
    )
    views = wait_finalized_above(devnet, nodes, before, 240, propose=False)
    check_finalized_agreement(views, "after malformed wire bytes")
    record["details"]["finalized_after_malformed"] = views

    # Restart one validator and sample its health while it rejoins. This is observational for the
    # catching-up coordinates; the contract is checked on every sample that answers with a phase.
    lagging = nodes[3]
    devnet.stop(lagging)
    devnet.start(lagging)
    phases: list[str] = []
    catching_up_samples: list[dict[str, Any]] = []
    last_health: dict[str, Any] | None = None
    deadline = time.monotonic() + 20
    while time.monotonic() < deadline:
        try:
            h = devnet.health(lagging)
        except Exception:
            time.sleep(0.2)
            continue
        if isinstance(h, dict) and "phase" in h:
            check_health_contract(h, "restarted validator")
            last_health = h
            phase = str(h.get("phase"))
            if not phases or phases[-1] != phase:
                phases.append(phase)
            if phase == "catching-up":
                catching_up_samples.append(h)
            if phase == "running" and h.get("ready") is True:
                break
        time.sleep(0.2)
    record["details"]["observed_phases"] = phases
    record["details"]["last_health"] = last_health
    record["details"]["catching_up_samples"] = catching_up_samples[:3]


def scenario_issue803(devnet: Devnet, record: dict[str, Any]) -> None:
    # No background producer and no propose-on-deploy: the drill proposes the seed and then the two
    # race blocks itself, at the same moment on the same parent, so the conflict is not left to
    # autopropose timing.
    devnet.autopropose = False
    devnet.propose_on_deploy = False
    devnet.up()
    nodes = devnet.containers
    drill_out = devnet.out_dir / "issue803-drill.json"
    env = dict(os.environ)
    env.update(devnet.env)
    proc = subprocess.run(
        [sys.executable, str(RACE_DRILL), "--out", str(drill_out), "--timeout", "300"],
        cwd=str(ROOT),
        env=env,
        text=True,
        capture_output=True,
        timeout=900,
    )
    drill = json.loads(drill_out.read_text()) if drill_out.exists() else {"result": "INCOMPLETE"}
    record["details"]["drill_returncode"] = proc.returncode
    record["details"]["drill_record"] = drill
    require(
        proc.returncode == 0 and drill.get("result") == "PASS",
        f"the #803 four-validator drill did not pass: result={drill.get('result')} error={drill.get('error')}",
    )

    steps = {step.get("stage"): step.get("value") for step in drill.get("steps", [])}
    rejection = steps.get("rejection") or {}
    winner, loser = rejection.get("winner"), rejection.get("loser")
    require(isinstance(winner, str) and isinstance(loser, str), f"drill record has no winner/loser: {rejection}")
    record["details"]["winner"] = winner
    record["details"]["loser"] = loser

    base = devnet.finalized(nodes[0])
    base_height = int(base.get("blockNumber", 0))

    # The fix's recovery claim: a validator restarted on the same data agrees with the others.
    # This devnet has no autopropose, so wait for agreement at the current finalized height
    # (`> base_height - 1`) rather than for a new block to be produced.
    restart_and_rejoin(devnet, nodes[1], base_height)
    views = wait_finalized_above(devnet, nodes, base_height - 1, 360, propose=False)
    check_finalized_agreement(views, "after restart of validator-1")
    record["details"]["views_after_restart"] = views

    settlements = {}
    for node in nodes:
        loser_s = devnet.request(node, f"/api/v1/deploy-settlement/{loser}")
        winner_s = devnet.request(node, f"/api/v1/deploy-settlement/{winner}")
        check_settlement_rejected(loser_s, loser, f"after restart on {node}")
        check_settlement_confirmed(winner_s, winner, f"after restart on {node}")
        settlements[node] = {"loser": loser_s, "winner": winner_s}
    record["details"]["settlement_after_restart"] = settlements


SCENARIO_FUNCS: dict[str, Callable[[Devnet, dict[str, Any]], None]] = {
    "law130": scenario_law130,
    "law131": scenario_law131,
    "law132": scenario_law132,
    "issue803": scenario_issue803,
}

SCENARIO_LAWS = {
    "law130": ["130a", "130b"],
    "law131": ["131a"],
    "law132": ["132b", "132c"],
    "issue803": ["133a", "133b", "issue-803"],
}


def image_id(image: str = "rnode:local") -> str | None:
    try:
        proc = subprocess.run(
            ["docker", "image", "inspect", "--format", "{{.Id}}", image],
            text=True,
            capture_output=True,
            timeout=30,
        )
        return proc.stdout.strip() if proc.returncode == 0 else None
    except Exception:
        return None


def run_one(scenario: str, out_dir: Path, prefix: str) -> dict[str, Any]:
    out_dir.mkdir(parents=True, exist_ok=True)
    record: dict[str, Any] = {
        "scenario": scenario,
        "laws": SCENARIO_LAWS[scenario],
        "result": "INCOMPLETE",
        "started_at": datetime.now(timezone.utc).isoformat(),
        "commit": os.environ.get("GITHUB_SHA") or git_head(),
        "image": image_id(),
        "prefix": prefix,
        "details": {},
        "error": None,
        "evidence_logs": {},
    }
    devnet = Devnet(out_dir, prefix, scenario)
    try:
        SCENARIO_FUNCS[scenario](devnet, record)
        record["result"] = "PASS"
    except EnvironmentUnavailable as error:
        record["result"] = "ENVIRONMENT"
        record["error"] = str(error)
    except AssertionError as error:
        record["result"] = "FAIL"
        record["error"] = str(error)
        record["evidence_logs"] = devnet.capture_logs()
    except Exception as error:  # noqa: BLE001 - a harness/driver error is never a pass
        record["result"] = "FAIL"
        record["error"] = f"{type(error).__name__}: {error}"
        record["evidence_logs"] = devnet.capture_logs()
    finally:
        devnet.down()
        record["finished_at"] = datetime.now(timezone.utc).isoformat()
        (out_dir / f"{scenario}.json").write_text(json.dumps(record, indent=2, sort_keys=True) + "\n")
    return record


def git_head() -> str | None:
    try:
        return subprocess.run(
            ["git", "rev-parse", "HEAD"], cwd=str(ROOT), text=True, capture_output=True, check=True
        ).stdout.strip()
    except Exception:
        return None


def docker_available() -> bool:
    if shutil.which("docker") is None:
        return False
    try:
        return subprocess.run(
            ["docker", "info"], text=True, capture_output=True, timeout=30
        ).returncode == 0
    except Exception:
        return False


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--scenarios", default=",".join(SCENARIOS), help="comma-separated scenario names or 'all'")
    parser.add_argument("--out", default="target/laws-devnet")
    parser.add_argument("--prefix", default=os.environ.get("LAWS_DEVNET_PREFIX", DEFAULT_PREFIX))
    args = parser.parse_args(argv)
    selected = list(SCENARIOS) if args.scenarios == "all" else [s.strip() for s in args.scenarios.split(",") if s.strip()]
    unknown = [s for s in selected if s not in SCENARIO_FUNCS]
    if unknown:
        parser.error(f"unknown scenario(s): {unknown}; choose from {SCENARIOS}")

    out_dir = Path(args.out)
    if not out_dir.is_absolute():
        out_dir = ROOT / out_dir
    out_dir.mkdir(parents=True, exist_ok=True)

    summary: dict[str, Any] = {
        "schema": "laws-devnet-acceptance/1",
        "generated_at": datetime.now(timezone.utc).isoformat(),
        "commit": os.environ.get("GITHUB_SHA") or git_head(),
        "image": image_id(),
        "scenarios": {},
    }
    if not docker_available():
        for scenario in selected:
            summary["scenarios"][scenario] = {
                "scenario": scenario,
                "laws": SCENARIO_LAWS[scenario],
                "result": "ENVIRONMENT",
                "error": "no Docker runtime available",
            }
        summary["result"] = "ENVIRONMENT"
        (out_dir / "result.json").write_text(json.dumps(summary, indent=2, sort_keys=True) + "\n")
        print("ENVIRONMENT: no Docker runtime available; no scenario was run", file=sys.stderr)
        return 2

    for scenario in selected:
        record = run_one(scenario, out_dir, args.prefix)
        summary["scenarios"][scenario] = record
        print(f"{scenario}: {record['result']}" + (f" — {record['error']}" if record.get("error") else ""), flush=True)

    results = [record["result"] for record in summary["scenarios"].values()]
    if all(r == "PASS" for r in results):
        summary["result"] = "PASS"
    elif any(r == "FAIL" for r in results):
        summary["result"] = "FAIL"
    elif any(r == "ENVIRONMENT" for r in results):
        summary["result"] = "ENVIRONMENT"
    else:
        summary["result"] = "PRECONDITION"
    (out_dir / "result.json").write_text(json.dumps(summary, indent=2, sort_keys=True) + "\n")
    return 0 if summary["result"] == "PASS" else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
