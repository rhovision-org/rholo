#!/usr/bin/env python3
"""Docker end-to-end checks for the ERTP surface (Law 129 production gaps).

This drill starts real `rnode` containers through `tools/devnet.sh` and drives
the public ERTP surface across blocks.  It complements the in-process ERTP
suite: the finite Law 129 model abstracts gas, canonical encodings, real
concurrency/DAG merge and durable replay, so those are exercised here.

Usage:
    python3 tools/ertp-docker-e2e.py --profile core
    python3 tools/ertp-docker-e2e.py --profile consensus
    python3 tools/ertp-docker-e2e.py --profile all

Build a current image first (`tools/devnet.sh build`), or set `RNODE_IMAGE`
to an image carrying the current binary; a stale `rnode:local` runs the
previous ERTP contract.
"""

from __future__ import annotations

import argparse
import json
import os
import random
import re
import shutil
import socket
import subprocess
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
DEVNET = ROOT / "tools" / "devnet.sh"
FIXTURES = ROOT / "tests" / "fixtures" / "ertp-docker"

VALIDATOR_PRIV = [
    "a68a6e6cca30f81bd24a719f3145d20e8424bd7b396309b0708a16c7d8000b76",
    "b8a48b02757c0cfc9325498a93c3b28582e3967072f8fab0cdc8bd04d0d401ee",
    "d78ff60a424d71ce99d6b7d7f44a8c49b38a3757ff9e6fa9b32fcba8aa2c973b",
    "f484e1c24de228819213904c7da8999a94cfdd20e0c70f47a37ae0b6b8c9feb7",
]
DEPLOYER_PRIV = VALIDATOR_PRIV[0]
SHARD_ID = "/root"


class DrillError(RuntimeError):
    pass


def clean_env(extra: dict[str, str]) -> dict[str, str]:
    """Environment for host subprocesses, without a shadowing conda libcurl.

    The interactive shell can put miniforge's libcurl ahead of the system one,
    which makes `tools/devnet.sh`'s curl calls fail before they reach the node.
    """
    env = os.environ.copy()
    ld = env.get("LD_LIBRARY_PATH", "")
    parts = [p for p in ld.split(":") if p and "miniforge" not in p]
    if parts:
        env["LD_LIBRARY_PATH"] = ":".join(parts)
    else:
        env.pop("LD_LIBRARY_PATH", None)
    env.update(extra)
    return env


def docker_image_id(image: str) -> str:
    p = subprocess.run(
        ["docker", "image", "inspect", "--format", "{{.Id}}", image],
        capture_output=True,
        text=True,
    )
    if p.returncode != 0:
        raise DrillError(f"cannot inspect image {image}: {p.stderr.strip() or p.stdout.strip()}")
    return p.stdout.strip()


def port_free(port: int) -> bool:
    """Whether Docker can publish this host port.

    Docker publishes on the wildcard address (`0.0.0.0:host:container`), so the probe binds the
    wildcard address too.  Binding `127.0.0.1` only reported a port free while another interface
    held it (on Linux a listener bound to a specific non-loopback address leaves the loopback
    bind free), and the container start then failed with `address already in use` — the hosted
    run of 2027-01-01 died on `0.0.0.0:51000:40405/tcp`.
    """
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        try:
            s.bind(("0.0.0.0", port))
            return True
        except OSError:
            return False


def find_base(n: int, low: int, high: int, reserved: frozenset[int] = frozenset()) -> int:
    """A base port whose ``n`` stride-1000 slots are free and outside ``reserved``.

    The grpc, http and admin candidate ranges overlap at their upper ends (a grpc base of 30000
    places a slot at 33000, inside the http range), so the caller passes the ports earlier bases
    already claimed.
    """
    candidates = list(range(low, high, 1000))
    random.Random(os.getpid()).shuffle(candidates)
    for base in candidates:
        ports = [base + i * 1000 for i in range(n)]
        if any(port in reserved for port in ports):
            continue
        if all(port_free(port) for port in ports):
            return base
    raise DrillError("could not find a free host-port range")


def http_json(url: str, timeout: float = 10.0):
    with urllib.request.urlopen(url, timeout=timeout) as response:
        return json.loads(response.read().decode())


def http_post_json(url: str, payload, timeout: float = 60.0):
    data = json.dumps(payload).encode()
    request = urllib.request.Request(
        url, data=data, headers={"Content-Type": "application/json"}, method="POST"
    )
    with urllib.request.urlopen(request, timeout=timeout) as response:
        return json.loads(response.read().decode())


def expr_strings(expr) -> list[str]:
    found: list[str] = []

    def walk(value):
        if isinstance(value, dict):
            if "ExprString" in value:
                data = value["ExprString"].get("data")
                if isinstance(data, str):
                    found.append(data)
            for child in value.values():
                walk(child)
        elif isinstance(value, list):
            for child in value:
                walk(child)

    walk(expr)
    return found


def expr_ints(expr) -> list[int]:
    found: list[int] = []

    def walk(value):
        if isinstance(value, dict):
            if "ExprInt" in value:
                data = value["ExprInt"].get("data")
                if isinstance(data, int):
                    found.append(data)
            for child in value.values():
                walk(child)
        elif isinstance(value, list):
            for child in value:
                walk(child)

    walk(expr)
    return found


def status_block(status) -> tuple[int | None, str | None]:
    """The (blockNumber, blockHash) of the block that processed a deploy, if resolved."""
    if isinstance(status, dict):
        for key in ("ProcessedWithSuccess", "ProcessedWithError"):
            entry = status.get(key)
            if isinstance(entry, dict):
                block = entry.get("block")
                if isinstance(block, dict):
                    number = block.get("blockNumber")
                    block_hash = block.get("blockHash")
                    return (
                        number if isinstance(number, int) else None,
                        block_hash if isinstance(block_hash, str) else None,
                    )
    return None, None


def status_block_number(status) -> int | None:
    return status_block(status)[0]


def branch_accounting_required_tips(
    online_hashes: set[str], victim_hashes: set[str]
) -> set[str]:
    """The branch blocks whose ancestry the agreed finalized block must contain.

    The online branch is produced by the three-validator quorum and is the branch the canonical
    chain justifies. The isolated victim's two fixtures deliberately conflict with it (the same
    payment and the same capacity maximum), so the losing victim blocks may be rejected by the
    merge and need not be ancestors of the winning block. Their accounting is asserted by the
    merged-state probes instead; recording the victim hashes remains evidence, not a required tip.
    """
    del victim_hashes
    return set(online_hashes)


def block_ancestry(finalized_hash: str, blocks: list[dict]) -> set[str]:
    """Every block hash reachable from ``finalized_hash`` through ``justifications``."""
    by_hash = {
        block["blockHash"]: block
        for block in blocks
        if isinstance(block, dict) and isinstance(block.get("blockHash"), str)
    }
    seen: set[str] = set()
    stack = [finalized_hash]
    while stack:
        current = stack.pop()
        if current in seen:
            continue
        seen.add(current)
        block = by_hash.get(current)
        if block is None:
            continue
        for parent in block.get("justifications") or []:
            if isinstance(parent, str):
                stack.append(parent)
    return seen


class Devnet:
    def __init__(self, out_dir: Path, validators: int, autopropose: bool):
        self.out_dir = out_dir
        self.validators = validators
        self.autopropose = autopropose
        self.prefix = f"ertp-e2e-{os.getpid()}"
        self.network = f"{self.prefix}-net"
        self.grpc_base = 0
        self.http_base = 0
        self.admin_base = 0
        self.env: dict[str, str] = {}
        self._choose_ports()
        self.proc: subprocess.Popen | None = None
        self.log_path = out_dir / "devnet-up.log"
        self.genesis_hash: str | None = None
        self._tick_counter = 0
        self._remote_counter = 0

    # --- node addressing -------------------------------------------------
    def node_name(self, index: int) -> str:
        return f"{self.prefix}-bootstrap" if index == 0 else f"{self.prefix}-validator-{index}"

    def http_base_for(self, index: int) -> str:
        return f"http://127.0.0.1:{self.http_base + index * 1000}"

    def http(self, index: int, path: str) -> str:
        return self.http_base_for(index) + path

    # --- lifecycle -------------------------------------------------------
    def _run(self, args: list[str], timeout: float = 120.0) -> subprocess.CompletedProcess:
        return subprocess.run(
            args,
            env=self.env,
            text=True,
            capture_output=True,
            timeout=timeout,
        )

    def _container_running(self, name: str) -> bool:
        p = self._run(["docker", "inspect", "-f", "{{.State.Running}}", name], timeout=15)
        return p.returncode == 0 and p.stdout.strip() == "true"

    def _try_propose(self, index: int) -> bool:
        p = self._run(
            ["docker", "exec", "-i", self.node_name(index), "rnode", "--grpc-host", "localhost", "propose"],
            timeout=60,
        )
        out = p.stdout + p.stderr
        return "Response: Success!" in out

    def _status(self, index: int, via_container: bool = False) -> dict:
        if via_container:
            return self.container_http(index, "/api/v1/status")
        return http_json(self.http(index, "/api/v1/status"), timeout=5)

    def container_http(self, index: int, path: str, payload=None, timeout: float = 45.0):
        cmd = [
            "docker",
            "exec",
            "-i",
            self.node_name(index),
            "curl",
            "-fsS",
            "--max-time",
            str(max(5, int(timeout) - 5)),
        ]
        if payload is not None:
            cmd += [
                "-X",
                "POST",
                "-H",
                "Content-Type: application/json",
                "--data-binary",
                "@-",
            ]
        cmd.append(f"http://127.0.0.1:40403{path}")
        p = subprocess.run(
            cmd,
            input=json.dumps(payload) if payload is not None else None,
            text=True,
            capture_output=True,
            env=self.env,
            timeout=timeout,
        )
        if p.returncode != 0:
            raise DrillError(f"container HTTP {path} on node {index} failed: {p.stdout + p.stderr}")
        return json.loads(p.stdout)

    def _choose_ports(self) -> None:
        """Pick the three disjoint host-port bases and the devnet environment that names them.

        Each category claims ``validators`` stride-1000 ports (validator 0 = the bootstrap at the
        base, validator i at base + i*1000), and the three candidate ranges overlap at their upper
        ends; pass each earlier category's ports as reserved so no validator maps two host ports
        to the same number.
        """
        n = self.validators
        self.grpc_base = find_base(n, 21000, 31000)
        claimed = {self.grpc_base + i * 1000 for i in range(n)}
        self.http_base = find_base(n, 32000, 41000, frozenset(claimed))
        claimed |= {self.http_base + i * 1000 for i in range(n)}
        self.admin_base = find_base(n, 42000, 51000, frozenset(claimed))
        self.env = clean_env(
            {
                "DEVNET_PREFIX": self.prefix,
                "DEVNET_NETWORK": self.network,
                "DEVNET_GRPC_BASE": str(self.grpc_base),
                "DEVNET_HTTP_BASE": str(self.http_base),
                "DEVNET_ADMIN_BASE": str(self.admin_base),
            }
        )

    # A port the probe saw free can be taken before `docker run` publishes it; the bind error is
    # the only place that shows up (2027-01-01: `0.0.0.0:51000:40405/tcp: address already in use`).
    # The bring-up is retried on a fresh port choice; nothing of the acceptance logic changes.
    PORT_CONFLICT_WITNESSES = ("address already in use", "port is already allocated")

    def start(self) -> None:
        for attempt in range(1, 4):
            try:
                self._start_once()
                return
            except DrillError as error:
                conflict = any(w in str(error) for w in self.PORT_CONFLICT_WITNESSES)
                if not conflict or attempt == 3:
                    raise
                self._choose_ports()
                time.sleep(1)

    def _start_once(self) -> None:
        args = [str(DEVNET), "up", "--validators", str(self.validators), "--fresh"]
        if not self.autopropose:
            args += ["--no-autopropose", "--no-propose-on-deploy"]
        log = self.log_path.open("w")
        self.proc = subprocess.Popen(
            args, env=self.env, stdout=log, stderr=subprocess.STDOUT, text=True
        )
        try:
            if not self.autopropose:
                # A fresh no-autopropose node has no block producer; devnet.sh waits
                # for genesis to commit, so drive the first proposal ourselves.
                deadline = time.time() + 240
                proposed = False
                while time.time() < deadline:
                    if self.proc.poll() is not None:
                        # It may have completed because our proposal landed.
                        break
                    if self._container_running(self.node_name(0)):
                        try:
                            if not proposed:
                                proposed = self._try_propose(0)
                            if self._status(0).get("latestBlockNumber", 0) > 0:
                                break
                        except Exception:
                            pass
                    time.sleep(1)
                else:
                    raise DrillError("timed out waiting for bootstrap genesis")
            rc = self.proc.wait(timeout=300)
            if rc != 0:
                tail = self.log_path.read_text(errors="replace")[-2000:]
                raise DrillError(f"devnet.sh up failed ({rc}):\n{tail}")
        finally:
            log.close()

        text = self.log_path.read_text(errors="replace")
        match = re.search(r"^([0-9a-f]{64})$", text, re.M)
        if match:
            self.genesis_hash = match.group(1)

        # Every node must answer and have committed genesis.
        deadline = time.time() + 180
        for index in range(self.validators):
            while True:
                try:
                    if self._status(index).get("latestBlockNumber", 0) > 0:
                        break
                except Exception:
                    pass
                if time.time() > deadline:
                    raise DrillError(f"node {index} never became ready")
                time.sleep(1)

    def stop(self) -> None:
        try:
            self._run([str(DEVNET), "down", "-v"], timeout=120)
        except Exception:
            pass

    def capture_evidence(self) -> None:
        """On failure, retain every node's log and own /health before teardown.

        `result.json` alone cannot tell an early read from lost accepted work: the node logs
        carry `ProposerInstance` and refusal lines, and `/health` carries `readyReasons`,
        `primaryFringeMergeRefused` and `proposalHalted`. Written beside the run's result.
        """
        evidence = self.out_dir / "evidence"
        evidence.mkdir(parents=True, exist_ok=True)
        for index in range(self.validators):
            try:
                p = self._run(["docker", "logs", self.node_name(index)], timeout=60)
                (evidence / f"node-{index}.log").write_text(p.stdout + p.stderr)
            except Exception as error:
                (evidence / f"node-{index}.log.error").write_text(repr(error))
            try:
                health = http_json(self.http(index, "/health"), timeout=10)
                (evidence / f"node-{index}-health.json").write_text(
                    json.dumps(health, indent=2) + "\n"
                )
            except Exception as error:
                (evidence / f"node-{index}-health.error").write_text(repr(error))

    # --- deploy / propose ------------------------------------------------
    def _copy_fixture(self, index: int, path: Path) -> str:
        self._remote_counter += 1
        remote = f"/tmp/ertp-e2e-{self._remote_counter}-{path.name}"
        p = self._run(["docker", "cp", str(path), f"{self.node_name(index)}:{remote}"], timeout=30)
        if p.returncode != 0:
            raise DrillError(f"docker cp failed: {p.stderr}")
        return remote

    def _submit(
        self, index: int, path: Path, phlo_limit: int = 5_000_000, via_container: bool = False
    ) -> str:
        remote = self._copy_fixture(index, path)
        latest = self._status(index, via_container=via_container)["latestBlockNumber"]
        p = self._run(
            [
                "docker",
                "exec",
                "-i",
                self.node_name(index),
                "rnode",
                "--grpc-host",
                "localhost",
                "deploy",
                "--phlo-limit",
                str(phlo_limit),
                "--phlo-price",
                "1",
                "--private-key",
                DEPLOYER_PRIV,
                "--shard-id",
                SHARD_ID,
                "--valid-after-block-number",
                str(latest),
                remote,
            ],
            timeout=120,
        )
        out = p.stdout + p.stderr
        match = re.search(r"DeployId is: ([0-9a-f]+)", out)
        if p.returncode != 0 or not match:
            raise DrillError(f"deploy {path.name} was not accepted: {out[-2000:]}")
        return match.group(1)

    def _propose(self, index: int) -> None:
        p = self._run(
            ["docker", "exec", "-i", self.node_name(index), "rnode", "--grpc-host", "localhost", "propose"],
            timeout=120,
        )
        out = p.stdout + p.stderr
        if "Response: Success!" not in out:
            raise DrillError(f"propose on node {index} failed: {out[-1500:]}")

    def _wait_latest_above(self, index: int, before: int, timeout: float = 120.0) -> int:
        deadline = time.time() + timeout
        while time.time() < deadline:
            latest = self._status(index).get("latestBlockNumber", 0)
            if latest > before:
                return latest
            time.sleep(0.5)
        raise DrillError(f"node {index}: block height did not advance past {before}")

    def _finalized_number(self, index: int) -> int:
        p = self._run(
            ["docker", "exec", "-i", self.node_name(index), "rnode", "--grpc-host", "localhost", "last-finalized-block"],
            timeout=60,
        )
        out = p.stdout + p.stderr
        if "Finalized fringe is not available" in out:
            return 0
        start = out.find("{")
        if start < 0:
            raise DrillError(f"no last-finalized-block JSON from node {index}: {out[-1000:]}")
        info, _ = json.JSONDecoder().raw_decode(out[start:])
        return int(info["blockInfo"]["blockNumber"])

    def _tick(self, index: int) -> int:
        self._tick_counter += 1
        tick_path = self.out_dir / f"tick-{self._tick_counter}.rho"
        tick_path.write_text(f"new t in {{ t!({self._tick_counter}) }}\n")
        before = self._status(index)["latestBlockNumber"]
        self._submit(index, tick_path)
        self._propose(index)
        return self._wait_latest_above(index, before) - 1

    def _settle(self, index: int, target_block: int, timeout: float = 180.0) -> None:
        deadline = time.time() + timeout
        while self._finalized_number(index) < target_block:
            if time.time() > deadline:
                raise DrillError(
                    f"node {index}: block {target_block} not finalized (last {self._finalized_number(index)})"
                )
            self._tick(index)

    def deploy_block(
        self,
        index: int,
        paths: list[Path],
        *,
        phlo_limit: int = 5_000_000,
        expect_status: str = "ProcessedWithSuccess",
        error_contains: str | None = None,
        settle: bool = True,
    ) -> list[dict]:
        before = self._status(index)["latestBlockNumber"]
        signatures = [self._submit(index, path, phlo_limit=phlo_limit) for path in paths]
        self._propose(index)
        latest = self._wait_latest_above(index, before)
        block_number = latest - 1
        if settle:
            self._settle(index, block_number)
        records = []
        for signature, path in zip(signatures, paths):
            status = self._wait_deploy_status(index, signature)
            records.append(
                {
                    "fixture": path.name,
                    "signature": signature,
                    "block_number": block_number,
                    "status": status,
                }
            )
            text = json.dumps(status)
            if expect_status == "ProcessedWithSuccess":
                if status != "ProcessedWithSuccess" and "ProcessedWithSuccess" not in text:
                    raise DrillError(f"{path.name}: expected success, got {status}")
            elif expect_status == "ProcessedWithError":
                if "ProcessedWithError" not in text:
                    raise DrillError(f"{path.name}: expected deploy error, got {status}")
                if error_contains and error_contains not in text:
                    raise DrillError(f"{path.name}: error missing {error_contains!r}: {status}")
            else:
                raise DrillError(f"unknown expect_status {expect_status}")
        return records

    def _finalized_info(
        self, index: int, via_container: bool = False
    ) -> tuple[int, str, str]:
        if via_container:
            response = self.container_http(index, "/api/last-finalized-block")
        else:
            response = http_json(self.http(index, "/api/last-finalized-block"), timeout=10)
        info = response.get("blockInfo", response) if isinstance(response, dict) else None
        if not isinstance(info, dict):
            raise DrillError(f"node {index}: malformed last-finalized-block: {response!r}")
        state_root = info.get("postStateHash") or info.get("post_state_hash")
        if not state_root:
            raise DrillError(
                f"node {index}: last-finalized-block has no state root: {info!r}"
            )
        return int(info["blockNumber"]), info["blockHash"], state_root

    def _wait_finalized_at_least(
        self, index: int, target: int, via_container: bool = False, timeout: float = 180.0
    ) -> None:
        deadline = time.time() + timeout
        while time.time() < deadline:
            try:
                height, _, _ = self._finalized_info(index, via_container=via_container)
                if height >= target:
                    return
            except Exception:
                pass
            time.sleep(1)
        raise DrillError(f"node {index}: finalized height never reached {target}")

    def wait_agreed_finalized(
        self, indices: list[int], min_height: int, timeout: float = 300.0
    ) -> dict:
        """Wait until every validator reports the same finalized block and state root."""
        deadline = time.time() + timeout
        last = None
        while time.time() < deadline:
            try:
                infos = [self._finalized_info(index) for index in indices]
                last = [
                    {"height": h, "block": b, "state_root": s}
                    for h, b, s in infos
                ]
                if (
                    all(h >= min_height for h, _, _ in infos)
                    and len({item["block"] for item in last}) == 1
                    and len({item["state_root"] for item in last}) == 1
                ):
                    return last[0]
            except Exception:
                pass
            time.sleep(1)
        raise DrillError(
            f"validators did not agree on finalized block/state at height {min_height}: {last!r}"
        )

    def _blocks_by_height(self, index: int, start: int, end: int) -> list[dict]:
        """Fetch a height range in pages the block API's depth limit accepts.

        `/api/blocks/{start}/{end}` refuses a range wider than `max-blocks-limit` (50 by default),
        so a later finalized block cannot be read in one request; the ancestry walk pages by 40
        heights and deduplicates by block hash.
        """
        if end < start:
            return []
        page = 40
        by_hash: dict[str, dict] = {}
        cursor = start
        while cursor <= end:
            upper = min(end, cursor + page)
            response = http_json(self.http(index, f"/api/blocks/{cursor}/{upper}"), timeout=15)
            if not isinstance(response, list):
                raise DrillError(f"node {index}: malformed blocks response: {response!r}")
            for block in response:
                if isinstance(block, dict):
                    key = block.get("blockHash") or f"anon-{len(by_hash)}"
                    by_hash[key] = block
            cursor = upper + 1
        return list(by_hash.values())

    def wait_agreed_finalized_containing(
        self,
        indices: list[int],
        min_height: int,
        required_tips: set[str],
        timeout: float = 300.0,
    ) -> dict:
        """Wait until every validator agrees on one finalized block, at or above ``min_height``,
        whose justification ancestry contains every hash in ``required_tips``.

        A common finalized block can precede the required tips. Only the caller's required
        tips must be in its ancestry; conflicting tips retained as evidence need not be.
        """
        deadline = time.time() + timeout
        last = None
        last_missing: list[str] | None = None
        last_error: Exception | None = None
        while time.time() < deadline:
            try:
                infos = [self._finalized_info(index) for index in indices]
                last = [
                    {"height": h, "block": b, "state_root": s}
                    for h, b, s in infos
                ]
                if (
                    all(h >= min_height for h, _, _ in infos)
                    and len({item["block"] for item in last}) == 1
                    and len({item["state_root"] for item in last}) == 1
                ):
                    height, block_hash, _ = infos[0]
                    ancestry = None
                    ancestry_error = None
                    for index in indices:
                        try:
                            blocks = self._blocks_by_height(index, 0, height)
                            ancestry = block_ancestry(block_hash, blocks)
                            break
                        except Exception as error:
                            ancestry_error = error
                    if ancestry is None:
                        raise DrillError(
                            f"no validator served blocks 0..{height} for the finalized ancestry: "
                            f"{ancestry_error!r}"
                        )
                    last_missing = sorted(required_tips - ancestry)
                    if not last_missing:
                        return last[0]
            except Exception as error:
                last_error = error
            time.sleep(1)
        raise DrillError(
            f"validators did not agree on a finalized block at height {min_height} containing the "
            f"reconnected branch; missing branch tips {last_missing!r}; last={last!r}; "
            f"last error={last_error!r}"
        )

    def reset_node(self, index: int, min_finalized: int, timeout: float = 300.0) -> None:
        p = self._run([str(DEVNET), "reset", str(index)], timeout=180)
        if p.returncode != 0:
            raise DrillError(f"devnet reset {index} failed: {p.stdout + p.stderr}")
        deadline = time.time() + timeout
        while time.time() < deadline:
            try:
                self._status(index)
                height, _, _ = self._finalized_info(index)
                if height >= min_finalized:
                    return
            except Exception:
                pass
            time.sleep(1)
        raise DrillError(f"node {index} did not LFS-sync to finalized height {min_finalized}")

    def disconnect_node(self, index: int) -> None:
        p = self._run(
            ["docker", "network", "disconnect", self.network, self.node_name(index)], timeout=30
        )
        if p.returncode != 0:
            raise DrillError(f"disconnect node {index} failed: {p.stdout + p.stderr}")

    def connect_node(self, index: int) -> None:
        p = self._run(
            ["docker", "network", "connect", self.network, self.node_name(index)], timeout=30
        )
        if p.returncode != 0:
            raise DrillError(f"connect node {index} failed: {p.stdout + p.stderr}")

    def deploy_auto(
        self,
        index: int,
        paths: list[Path],
        *,
        phlo_limit: int = 5_000_000,
        expect_status: str = "ProcessedWithSuccess",
        via_container: bool = False,
        wait_final: bool = True,
        timeout: float = 180.0,
    ) -> list[dict]:
        signatures = [
            self._submit(index, path, phlo_limit=phlo_limit, via_container=via_container)
            for path in paths
        ]
        records = []
        block_numbers = []
        for signature, path in zip(signatures, paths):
            status = self._wait_deploy_status(
                index, signature, timeout=timeout, via_container=via_container
            )
            text = json.dumps(status)
            if expect_status == "ProcessedWithSuccess":
                if status != "ProcessedWithSuccess" and "ProcessedWithSuccess" not in text:
                    raise DrillError(f"{path.name}: expected success, got {status}")
            elif expect_status == "ProcessedWithError":
                if "ProcessedWithError" not in text:
                    raise DrillError(f"{path.name}: expected deploy error, got {status}")
            block_number = status_block_number(status)
            if block_number is not None:
                block_numbers.append(block_number)
            records.append(
                {
                    "fixture": path.name,
                    "signature": signature,
                    "block_number": block_number,
                    "status": status,
                }
            )
        if wait_final and block_numbers:
            target = max(block_numbers)
            self._wait_finalized_at_least(index, target, via_container=via_container, timeout=timeout)
        return records

    def _wait_deploy_status(
        self, index: int, signature: str, timeout: float = 120.0, via_container: bool = False
    ):
        path = f"/api/v1/deploy-status/{signature}"
        deadline = time.time() + timeout
        last = None
        while time.time() < deadline:
            try:
                if via_container:
                    last = self.container_http(index, path)
                else:
                    last = http_json(self.http(index, path), timeout=10)
            except urllib.error.HTTPError as error:
                if error.code != 404:
                    raise
            except Exception:
                pass
            if last is not None:
                not_processed = last == "NotProcessed" or (
                    isinstance(last, dict) and set(last.keys()) == {"NotProcessed"}
                )
                if not not_processed:
                    return last
            time.sleep(0.5)
        raise DrillError(f"deploy {signature} status never resolved: {last!r}")

    # --- read-only probes ------------------------------------------------
    def probe(
        self,
        index: int,
        term: str,
        via_container: bool = False,
        block_hash: str | None = None,
    ) -> list:
        if block_hash is not None:
            response = http_post_json(
                self.http(index, "/api/v1/explore-deploy-by-block-hash"),
                {"term": term, "blockHash": block_hash, "usePreStateHash": False},
                timeout=60,
            )
        elif via_container:
            response = self.container_http(index, "/api/v1/explore-deploy", term)
        else:
            response = http_post_json(self.http(index, "/api/v1/explore-deploy"), term, timeout=60)
        return response.get("expr", [])

    def probe_expect(
        self,
        index: int,
        term: str,
        expected: str = "PASS",
        timeout: float = 30.0,
        *,
        fail_fast: bool = True,
        via_container: bool = False,
        block_hash: str | None = None,
    ) -> None:
        deadline = time.time() + timeout
        last = None
        while time.time() < deadline:
            try:
                last = self.probe(
                    index, term, via_container=via_container, block_hash=block_hash
                )
            except (urllib.error.HTTPError, urllib.error.URLError, OSError):
                time.sleep(0.5)
                continue
            strings = expr_strings(last)
            bad = [s for s in strings if s.startswith("FAIL")]
            if bad and fail_fast:
                raise DrillError(f"probe reported conflicting failure: {bad}")
            if expected in strings:
                return
            time.sleep(0.5)
        raise DrillError(f"probe never returned {expected!r}; last expr={last!r}")

    def probe_fixture(
        self,
        index: int,
        name: str,
        expected: str = "PASS",
        timeout: float = 60.0,
        *,
        fail_fast: bool = True,
        via_container: bool = False,
    ) -> None:
        term = (FIXTURES / name).read_text()
        self.probe_expect(
            index,
            term,
            expected,
            timeout,
            fail_fast=fail_fast,
            via_container=via_container,
        )

    def restart_node(self, index: int, min_latest: int) -> None:
        name = self.node_name(index)
        p = self._run([str(DEVNET), "stop", name], timeout=60)
        if p.returncode != 0:
            raise DrillError(f"devnet stop {name} failed: {p.stdout + p.stderr}")
        deadline = time.time() + 120
        while self._container_running(name):
            if time.time() > deadline:
                raise DrillError(f"{name} did not stop")
            time.sleep(0.5)
        p = self._run([str(DEVNET), "start", name], timeout=60)
        if p.returncode != 0:
            raise DrillError(f"devnet start {name} failed: {p.stdout + p.stderr}")
        deadline = time.time() + 180
        while time.time() < deadline:
            try:
                if self._status(index).get("latestBlockNumber", 0) >= min_latest:
                    return
            except Exception:
                pass
            time.sleep(1)
        raise DrillError(f"{name} did not recover to height {min_latest}")

    def read_public(self, index: int, name: str) -> list:
        term = f'new result in {{ for (@x <<- @"{name}") {{ result!(x) }} }}'
        return self.probe(index, term)

    def wait_marker(self, index: int, name: str, expected: str, timeout: float = 60.0) -> None:
        deadline = time.time() + timeout
        last = None
        while time.time() < deadline:
            try:
                last = self.read_public(index, name)
                strings = expr_strings(last)
                bad = [s for s in strings if s.startswith("FAIL")]
                if bad:
                    raise DrillError(f"marker {name} reported conflicting failure: {bad}")
                if expected in strings:
                    return
            except (urllib.error.HTTPError, urllib.error.URLError, OSError):
                pass
            time.sleep(0.5)
        raise DrillError(f"marker {name} never showed {expected!r}; last expr={last!r}")

    def marker_value(self, index: int, name: str, timeout: float = 60.0) -> str:
        deadline = time.time() + timeout
        last = None
        while time.time() < deadline:
            try:
                last = self.read_public(index, name)
                strings = expr_strings(last)
                if strings:
                    return strings[0]
            except (urllib.error.HTTPError, urllib.error.URLError, OSError):
                pass
            time.sleep(0.5)
        raise DrillError(f"marker {name} never appeared; last expr={last!r}")

    def wait_public(self, index: int, name: str, timeout: float = 60.0) -> None:
        deadline = time.time() + timeout
        last = None
        while time.time() < deadline:
            try:
                last = self.read_public(index, name)
                if last:
                    return
            except (urllib.error.HTTPError, urllib.error.URLError, OSError):
                pass
            time.sleep(0.5)
        raise DrillError(f"public {name} never appeared; last expr={last!r}")


def run_core(out_dir: Path, devnet: Devnet) -> list[dict]:
    results = []
    devnet.start()
    devnet.deploy_block(0, [FIXTURES / "s1_setup.rho"])
    devnet.wait_public(0, "s1-setup")
    results.append({"scenario": "cross-brand", "status": "setup-ok"})

    for case in ("mint", "withdraw", "split", "burn"):
        devnet.deploy_block(0, [FIXTURES / f"s1_{case}.rho"])
        devnet.wait_marker(0, f"s1-{case}", "PASS")
        results.append({"scenario": f"cross-brand-{case}", "status": "PASS"})

    # Phlo-aborted deploys: the operation succeeds, then the remaining phlo is
    # exhausted. The failed deploy must leave no effect and the retry must work.
    devnet.deploy_block(0, [FIXTURES / "s2_setup.rho"])
    devnet.wait_public(0, "s2-setup")
    devnet.wait_public(0, "s2-max-setup")
    results.append({"scenario": "phlo-abort", "status": "setup-ok"})

    s2_prefix = (
        'for (@(brand, mint, issuer, am, purse, payDep, payBurn, paySplit, '
        'a2, a3, a5) <<- @"s2-setup") { '
    )
    deposit_probe = (
        "new result in { "
        + s2_prefix
        + 'new lc, bc in { @issuer!("isLive", payDep, *lc) | '
        + '@purse!("getCurrentAmount", *bc) | '
        + "for (@l <- lc & @b <- bc) { match (l, b) { "
        + '((true, true), (true, (_, 0))) => { result!("PASS") } '
        + '_ => { result!("FAIL:deposit-state") } } } } } }'
    )
    burn_probe = (
        "new result in { "
        + s2_prefix
        + 'new lc in { @issuer!("isLive", payBurn, *lc) | for (@l <- lc) { '
        + 'match l { (true, true) => { result!("PASS") } '
        + '_ => { result!("FAIL:burn-state") } } } } } }'
    )
    split_probe = (
        "new result in { "
        + s2_prefix
        + 'new lc in { @issuer!("isLive", paySplit, *lc) | for (@l <- lc) { '
        + 'match l { (true, true) => { result!("PASS") } '
        + '_ => { result!("FAIL:split-state") } } } } } }'
    )

    for name, probe in (
        ("deposit", deposit_probe),
        ("burn", burn_probe),
        ("split", split_probe),
    ):
        devnet.deploy_block(
            0,
            [FIXTURES / f"s2_{name}_abort.rho"],
            phlo_limit=500_000,
            expect_status="ProcessedWithError",
            error_contains="out of phlogistons",
        )
        devnet.probe_expect(0, probe)
        devnet.deploy_block(0, [FIXTURES / f"s2_{name}_retry.rho"])
        devnet.wait_marker(0, f"s2-{name}-retry", "PASS")
        results.append({"scenario": f"phlo-abort-{name}", "status": "PASS"})

    devnet.deploy_block(
        0,
        [FIXTURES / "s2_mint_abort.rho"],
        phlo_limit=500_000,
        expect_status="ProcessedWithError",
        error_contains="out of phlogistons",
    )
    devnet.deploy_block(0, [FIXTURES / "s2_mint_retry.rho"])
    devnet.wait_marker(0, "s2-mint-retry", "PASS")
    results.append({"scenario": "phlo-abort-mint", "status": "PASS"})

    # Two deploys in one block: one payment spent once, one capacity slot
    # consumed once. The block must contain both deploys; a deploy left in the
    # pool for a later block would not exercise the same-block case.
    devnet.deploy_block(0, [FIXTURES / "s3_setup.rho"])
    devnet.wait_public(0, "s3-dep-setup")
    devnet.wait_public(0, "s3-cap-setup")
    dep_records = devnet.deploy_block(
        0, [FIXTURES / "s3_deposit_a.rho", FIXTURES / "s3_deposit_b.rho"]
    )
    dep_blocks = [status_block_number(r["status"]) for r in dep_records]
    if None in dep_blocks or len(set(dep_blocks)) != 1:
        raise DrillError(f"same-block deposit deploys landed in blocks {dep_blocks}")
    dep_values = {
        devnet.marker_value(0, "s3-dep-a"),
        devnet.marker_value(0, "s3-dep-b"),
    }
    if dep_values != {"OK", "REFUSED"}:
        raise DrillError(f"same-block deposit outcomes were {dep_values!r}")
    dep_probe = (
        "new result in { for (@(brand, issuer, am, purseA, purseB, payment) <<- @\"s3-dep-setup\") { "
        'new aCh, bCh, lCh in { @purseA!("getCurrentAmount", *aCh) | '
        '@purseB!("getCurrentAmount", *bCh) | @issuer!("isLive", payment, *lCh) | '
        'for (@a <- aCh & @b <- bCh & @l <- lCh) { match (a, b, l) { '
        '((true, (_, 5)), (true, (_, 0)), (true, false)) => { result!("PASS") } '
        '((true, (_, 0)), (true, (_, 5)), (true, false)) => { result!("PASS") } '
        '_ => { result!("FAIL:same-block-deposit") } } } } } }'
    )
    devnet.probe_expect(0, dep_probe)
    results.append({"scenario": "same-block-deposit", "status": "PASS", "block": dep_blocks[0]})

    cap_records = devnet.deploy_block(
        0, [FIXTURES / "s3_cap_a.rho", FIXTURES / "s3_cap_b.rho"]
    )
    cap_blocks = [status_block_number(r["status"]) for r in cap_records]
    if None in cap_blocks or len(set(cap_blocks)) != 1:
        raise DrillError(f"same-block capacity deploys landed in blocks {cap_blocks}")
    cap_values = {
        devnet.marker_value(0, "s3-cap-a"),
        devnet.marker_value(0, "s3-cap-b"),
    }
    if cap_values != {"OK", "LIMIT"}:
        raise DrillError(f"same-block capacity outcomes were {cap_values!r}")
    cap_probe = (
        "new result in { for (@(brandC, mintC, issuerC, amC, maxAmount, a1) <<- @\"s3-cap-setup\") { "
        'new mCh in { @mintC!("mintPayment", a1, *mCh) | for (@r <- mCh) { match r { '
        '(false, "aggregate supply limit exceeded") => { result!("PASS") } '
        '_ => { result!("FAIL:capacity-exhausted") } } } } } }'
    )
    devnet.probe_expect(0, cap_probe)
    results.append({"scenario": "same-block-capacity", "status": "PASS", "block": cap_blocks[0]})

    # REV native settlement: concurrent redeems of one bearer payment, then
    # over-balance/zero/partial edge cases. The payee is a fresh address, so its
    # vault balance is a clean read of what the native reserve actually paid.
    payee = "1111XuaDWqJtFmeR132nX6xY6rfMQrgNDjkmizUwDMRZzkvKmatY1"
    payee_probe = (
        'new result in { new vault(`rho:rchain:revVault`), ch in { '
        f'vault!("getBalance", "{payee}", *ch) | for (@b <- ch) {{ result!(b) }} }} }}'
    )

    def payee_balance() -> int:
        ints = expr_ints(devnet.probe(0, payee_probe))
        if not ints:
            raise DrillError("revVault getBalance returned no integer")
        return ints[0]

    devnet.deploy_block(0, [FIXTURES / "s4_setup.rho"])
    devnet.wait_public(0, "s4-rev-setup")
    before = payee_balance()
    rev_records = devnet.deploy_block(
        0, [FIXTURES / "s4_redeem_a.rho", FIXTURES / "s4_redeem_b.rho"]
    )
    rev_blocks = [status_block_number(r["status"]) for r in rev_records]
    if None in rev_blocks or len(set(rev_blocks)) != 1:
        raise DrillError(f"same-block REV redeems landed in blocks {rev_blocks}")
    rev_values = {
        devnet.marker_value(0, "s4-rev-a"),
        devnet.marker_value(0, "s4-rev-b"),
    }
    if rev_values != {"OK", "REFUSED"}:
        raise DrillError(f"same-block REV redeem outcomes were {rev_values!r}")
    after = payee_balance()
    if after - before != 10:
        raise DrillError(f"the payee vault moved by {after - before}, expected 10")
    results.append(
        {"scenario": "rev-concurrent-redeem", "status": "PASS", "block": rev_blocks[0], "paid": after - before}
    )

    devnet.deploy_block(0, [FIXTURES / "s4_redeem_edge.rho"])
    devnet.wait_marker(0, "s4-rev-edge", "PASS")
    after_edge = payee_balance()
    if after_edge - after != 5:
        raise DrillError(f"the REV edge cases paid {after_edge - after}, expected 5")
    results.append({"scenario": "rev-edge-cases", "status": "PASS", "paid": after_edge - after})

    # Durable state: balances, liveness, issuer capacity and the append-only
    # consumed liveness for a spent payment must survive a bootstrap restart.
    devnet.deploy_block(0, [FIXTURES / "s6_setup.rho"])
    devnet.wait_public(0, "s6-setup")
    for probe_name in ("s6_probe_state.rho", "s6_probe_capacity.rho", "s6_probe_deposit.rho"):
        devnet.probe_fixture(0, probe_name)
    latest_before_restart = devnet._status(0)["latestBlockNumber"]
    devnet.restart_node(0, latest_before_restart)
    for probe_name in ("s6_probe_state.rho", "s6_probe_capacity.rho", "s6_probe_deposit.rho"):
        devnet.probe_fixture(0, probe_name)
    results.append({"scenario": "restart-persistence", "status": "PASS"})
    return results


def run_consensus(out_dir: Path, devnet: Devnet, results: list[dict]) -> None:
    devnet.start()
    results.append(
        {
            "scenario": "accounting-provenance",
            "status": "recorded",
            "image": os.environ.get("RNODE_IMAGE", "rnode:local"),
            "image_id": docker_image_id(os.environ.get("RNODE_IMAGE", "rnode:local")),
            "candidate": os.environ.get("GITHUB_SHA", "local"),
            "genesis": devnet.genesis_hash,
        }
    )

    # Fresh-validator sync: establish committed ERTP state, then wipe a
    # validator's store so it must rebuild Rholang state and the native
    # guard-keyed holding state from the chain before it is probed.
    sync_records = devnet.deploy_auto(0, [FIXTURES / "s6_setup.rho"], timeout=240)
    sync_block = status_block_number(sync_records[0]["status"])
    if sync_block is None:
        raise DrillError(f"s6 setup status carried no block: {sync_records[0]['status']}")
    for index in range(devnet.validators):
        devnet._wait_finalized_at_least(index, sync_block, timeout=300)
    devnet.wait_public(0, "s6-setup", timeout=180)
    for probe_name in ("s6_probe_state.rho", "s6_probe_capacity.rho", "s6_probe_deposit.rho"):
        devnet.probe_fixture(0, probe_name)
    devnet.reset_node(1, sync_block, timeout=300)
    for probe_name in ("s6_probe_state.rho", "s6_probe_capacity.rho", "s6_probe_deposit.rho"):
        devnet.probe_fixture(1, probe_name, timeout=120)
    results.append({"scenario": "fresh-validator-sync", "status": "PASS"})

    # Shared pre-state before the cut. Each validator must have finalized it so
    # both branches start from the same capabilities and no branch is missing
    # the fixture that the other branch writes to.
    setup_records = devnet.deploy_auto(0, [FIXTURES / "s5_setup.rho"], timeout=240)
    setup_block = status_block_number(setup_records[0]["status"])
    if setup_block is None:
        raise DrillError(f"setup deploy status carried no block: {setup_records[0]['status']}")
    for index in range(devnet.validators):
        devnet._wait_finalized_at_least(index, setup_block, timeout=300)
    for public in ("s5-dep-setup", "s5-cap-setup", "s5-reg-setup"):
        devnet.wait_public(0, public, timeout=180)

    victim = devnet.validators - 1
    devnet.disconnect_node(victim)

    # Online branch: independent deposit, conflicting deposit, capacity race.
    online_records = devnet.deploy_auto(
        0, [FIXTURES / "s5_online_dep.rho"], wait_final=False, timeout=180
    )
    online_cap_records = devnet.deploy_auto(
        0, [FIXTURES / "s5_online_cap.rho"], wait_final=False, timeout=180
    )
    online_branch = [
        status_block(r["status"]) for r in online_records + online_cap_records
    ]
    online_hashes = {h for _, h in online_branch if h is not None}
    results.append({"scenario": "partition-online", "status": "PASS"})

    online_height = max(
        n for n, _ in online_branch if n is not None
    )
    # Let the three live validators finalize the online branch while the
    # isolated validator is away. A hosted runner can need longer than the
    # local default for this finality step.
    devnet._wait_finalized_at_least(0, online_height, timeout=900)

    # Isolated branch: only the conflicting deposit and the competing maximum
    # mint. The online branch already carries both independent deposits, so a
    # rejected stale branch cannot take them with it.
    victim_records = devnet.deploy_auto(
        victim,
        [
            FIXTURES / "s5_victim_dep.rho",
            FIXTURES / "s5_victim_cap.rho",
        ],
        via_container=True,
        wait_final=False,
        timeout=180,
    )
    victim_branch = [status_block(r["status"]) for r in victim_records]
    victim_hashes = {h for _, h in victim_branch if h is not None}
    victim_height = max((n for n, _ in victim_branch if n is not None), default=0)
    results.append({"scenario": "partition-victim", "status": "PASS"})

    devnet.connect_node(victim)

    # Use an agreed finalized block and state root containing the quorum-produced online
    # tips in its ancestry. Record the conflicting victim tips without requiring inclusion.
    target = max(online_height, victim_height) + 1
    required_tips = branch_accounting_required_tips(online_hashes, victim_hashes)
    if not required_tips:
        raise DrillError("branch deploy statuses carried no block hashes")
    agreed = devnet.wait_agreed_finalized_containing(
        list(range(devnet.validators)), target, required_tips, timeout=300
    )
    results.append(
        {
            "scenario": "agreed-finalized-state",
            **agreed,
            "required_branch_tips": sorted(required_tips),
            "victim_branch_tips": sorted(victim_hashes),
        }
    )

    violations: list[str] = []
    merge_probe = (FIXTURES / "s5_probe_dep_merge.rho").read_text()
    try:
        for index in range(devnet.validators):
            devnet.probe_expect(
                index, merge_probe, "PASS", timeout=120, block_hash=agreed["block"]
            )
    except DrillError as error:
        violations.append(f"deposit accounting: {error}")

    cap_probe = (FIXTURES / "s5_probe_cap_online.rho").read_text()
    live_max = 0
    try:
        for index in range(devnet.validators):
            strings = expr_strings(
                devnet.probe(index, cap_probe, block_hash=agreed["block"])
            )
            if "LIVE_MAX" in strings:
                live_max += 1
            else:
                violations.append(f"capacity live max missing on node {index}: {strings}")
    except Exception as error:
        violations.append(f"capacity live max: {error!r}")
    if live_max != devnet.validators:
        violations.append(f"capacity max payment seen on {live_max}/{devnet.validators} nodes")

    # The maximum issuance must fill the nat aggregate; a further mint is
    # refused at the same pinned state.
    cap_exhausted_probe = (FIXTURES / "s5_probe_cap_exhausted.rho").read_text()
    try:
        for index in range(devnet.validators):
            devnet.probe_expect(
                index,
                cap_exhausted_probe,
                "PASS",
                timeout=120,
                block_hash=agreed["block"],
            )
    except DrillError as error:
        violations.append(f"capacity exhaustion: {error}")

    final_agreed = agreed
    results.append({"scenario": "accounting-state", **final_agreed})

    if violations:
        for violation in violations:
            results.append({"scenario": "branch-merge-accounting", "status": "FAIL", "error": violation})
        raise DrillError("branch accounting failed: " + "; ".join(violations))

    results.append(
        {
            "scenario": "branch-merge-accounting",
            "status": "PASS",
            "independent_deposits": "both",
            "same_payment_credit": "at_most_once",
            "cap": "exhausted",
            "surviving_max_mints": live_max,
            "finalized": final_agreed,
        }
    )


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--profile", choices=["core", "consensus", "all"], default="core")
    parser.add_argument("--keep", action="store_true", help="leave the devnet running for inspection")
    parser.add_argument(
        "--only",
        choices=["cross-brand"],
        help="run one scenario (development aid)",
    )
    args = parser.parse_args()

    out_dir = ROOT / "target" / "ertp-docker-e2e" / time.strftime("run-%Y%m%d-%H%M%S")
    out_dir.mkdir(parents=True, exist_ok=True)

    results: list[dict] = []
    failures = 0
    if args.profile in ("core", "all"):
        devnet = Devnet(out_dir, validators=1, autopropose=False)
        try:
            results.extend(run_core(out_dir, devnet))
        except Exception as error:
            failures += 1
            devnet.capture_evidence()
            results.append({"profile": "core", "status": "FAIL", "error": repr(error)})
            print(f"FAIL core: {error}", file=sys.stderr)
        finally:
            if args.keep:
                print(f"kept devnet prefix: {devnet.prefix}")
            else:
                devnet.stop()
    if args.profile in ("consensus", "all"):
        devnet = Devnet(out_dir, validators=4, autopropose=True)
        try:
            run_consensus(out_dir, devnet, results)
        except Exception as error:
            failures += 1
            devnet.capture_evidence()
            results.append({"profile": "consensus", "status": "FAIL", "error": repr(error)})
            print(f"FAIL consensus: {error}", file=sys.stderr)
        finally:
            if args.keep:
                print(f"kept devnet prefix: {devnet.prefix}")
            else:
                devnet.stop()

    (out_dir / "result.json").write_text(json.dumps({"results": results}, indent=2) + "\n")
    print(json.dumps({"results": results}, indent=2))
    print(f"artifacts: {out_dir}")
    return 1 if failures else 0


if __name__ == "__main__":
    raise SystemExit(main())
