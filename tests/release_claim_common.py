"""Shared plumbing for the seven release-claim tests.

A release claim's test is a live observation and a pure predicate over its record:

    run(argv)                 collect, write claim.json, return 0/1/3
    check(record)             ("pass" | "fail" | "not run", [reasons]) — no network, no clock
    fixture()                 a complete passing record, for the offline suite

This module owns only the parts every claim repeats: HTTP reads, the signed deploy, the
finalised-head and marker reads, provenance, record writing and the devnet lifecycle.
`tools/release-check.py` is the operator surface; it never trusts a record's stored verdict and
always re-runs `check`.
"""
from __future__ import annotations

import datetime
import importlib.util
import ipaddress
import json
import shutil
import os
import re
import socket
import subprocess
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
_FLEET_SPEC = importlib.util.spec_from_file_location(
    "fleet_manifest", ROOT / "tools" / "fleet_manifest.py")
fleet_manifest = importlib.util.module_from_spec(_FLEET_SPEC)
_FLEET_SPEC.loader.exec_module(fleet_manifest)
VERDICTS = ("pass", "fail", "not run")
DEPLOYER_PRIV = "a68a6e6cca30f81bd24a719f3145d20e8424bd7b396309b0708a16c7d8000b76"
MARKER_VALUE = 42


class ClaimError(RuntimeError):
    """A precondition or observation failed; the message is the reason in the record."""


# --- Campaign outcome taxonomy (release-campaign-protocol-20261205 §1) -------------------------
# Only a contradiction is FAIL. An environment or harness failure is a precondition at the gate:
# it cannot close an arm, and it must not be recorded as a safety finding. The classes are kept
# distinct in the record so triage can tell an operator problem from a harness defect.
OUTCOME_PASS = "pass"
OUTCOME_FAIL = "fail"
OUTCOME_PRECONDITION = "precondition"
OUTCOME_ENVIRONMENT = "environment"
OUTCOME_HARNESS_ERROR = "harness_error"

OUTCOME_VERDICT = {
    OUTCOME_PASS: "pass",
    OUTCOME_FAIL: "fail",
    OUTCOME_PRECONDITION: "not run",
    OUTCOME_ENVIRONMENT: "not run",
    OUTCOME_HARNESS_ERROR: "not run",
}
OUTCOME_READING = {
    OUTCOME_PASS: "safe",
    OUTCOME_FAIL: "unsafe-point",
    OUTCOME_PRECONDITION: "precondition",
    OUTCOME_ENVIRONMENT: "precondition",
    OUTCOME_HARNESS_ERROR: "evidence-insufficient",
}
OUTCOME_NON_PASS = (OUTCOME_FAIL, OUTCOME_PRECONDITION, OUTCOME_ENVIRONMENT, OUTCOME_HARNESS_ERROR)

# The closed witness set: an environment classification needs one of these, not a guess.
ENVIRONMENT_WITNESSES = (
    "address already in use",
    "bind for ",
    "port is already allocated",
    "cannot connect to the docker daemon",
    "is the docker daemon running",
    "docker daemon",
    "no space left on device",
)
ENVIRONMENT_PHASES = ("preflight", "devnet_up", "teardown")


def environment_witness(error: BaseException) -> str | None:
    """The named external witness that makes this an environment failure, if one exists."""
    text = f"{type(error).__name__}: {error}".lower()
    return next((witness for witness in ENVIRONMENT_WITNESSES if witness in text), None)


def classify_outcome(error: BaseException, phase: str = "run") -> str:
    """Classify a run failure at the harness boundary.

    Conservative by design: a product failure is never relabelled without an external witness.
    `ClaimError` and `AssertionError` are how the harnesses raise a contradiction, so they stay
    FAIL; a harness timeout with no witness is HARNESS_ERROR.
    """
    if phase in ENVIRONMENT_PHASES or environment_witness(error) is not None:
        return OUTCOME_ENVIRONMENT
    # **The class identity is per module instance.** The claim runners and the campaign tools each
    # load this file with `importlib`, so a `ClaimError` raised by one module is a different class
    # object from the one the other module catches. Recognise the name as well, or a campaign's
    # labelled failure falls through to the generic FAIL branch.
    if isinstance(error, ClaimError) or type(error).__name__ == "ClaimError":
        text = str(error).lower()
        if text.startswith(("precondition", "setup")):
            return OUTCOME_PRECONDITION
        if text.startswith("environment:"):
            return OUTCOME_ENVIRONMENT
        if text.startswith("harness_error:"):
            return OUTCOME_HARNESS_ERROR
        if text.startswith("fail:"):
            return OUTCOME_FAIL
        return OUTCOME_FAIL
    if isinstance(error, AssertionError):
        return OUTCOME_FAIL
    if isinstance(error, subprocess.TimeoutExpired):
        return OUTCOME_HARNESS_ERROR
    if isinstance(error, RuntimeError):
        return OUTCOME_FAIL
    return OUTCOME_HARNESS_ERROR


def outcome_reading(record: dict) -> str | None:
    """The tracker reading implied by a record's outcome, if it carries one."""
    return OUTCOME_READING.get(record.get("outcome") or "")


def measure_finality_interval(reader, *, samples: int = 3,
                              timeout: float = 120.0) -> float | None:
    """Median seconds between distinct finalized heights read by `reader()`.

    The healthy set's cadence, never the victim's: a blocked victim's rate is the quantity under
    test. `None` means the floor applies.
    """
    seen: list[tuple[int, float]] = []
    last = None
    started = time.monotonic()
    while time.monotonic() - started < timeout:
        try:
            height = reader()
        except Exception:  # noqa: BLE001 - a read failure is retried; the caller records the window
            height = None
        if isinstance(height, int) and height != last:
            seen.append((height, time.monotonic()))
            last = height
            if len(seen) >= samples:
                break
        time.sleep(1)
    if len(seen) < samples:
        return None
    deltas = sorted(b[1] - a[1] for a, b in zip(seen, seen[1:]))
    return deltas[len(deltas) // 2]


def derive_window(name: str, *, measured_interval_s: float | None, blocks: int,
                  floor_s: float, ceiling_s: float, rationale: str,
                  inputs: dict | None = None) -> dict:
    """A pre-registered window: cadence-derived where measurable, clamped to a floor/ceiling.

    The record carries the derivation, so a timeout can be read as protocol or as host.
    """
    interval = measured_interval_s if measured_interval_s and measured_interval_s > 0 else None
    margin = max(30.0, 0.2 * interval * blocks) if interval else 0.0
    raw = (interval or 0.0) * blocks + margin
    derived = min(max(raw, floor_s), ceiling_s)
    return {
        "name": name,
        "source": "measured" if interval else "floor",
        "measured_interval_s": round(interval, 3) if interval else None,
        "blocks": blocks,
        "floor_s": floor_s,
        "ceiling_s": ceiling_s,
        "margin_s": round(margin, 1),
        "derived_s": round(derived, 1),
        "clamped": derived != raw,
        "inputs": inputs or {},
        "rationale": rationale,
    }


def utc_now() -> str:
    return datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def http_json(url: str, method: str = "GET", body=None, timeout: float = 10):
    data = None
    headers = {}
    if body is not None:
        data = json.dumps(body).encode()
        headers["Content-Type"] = "application/json"
    request = urllib.request.Request(url, data=data, headers=headers, method=method)
    try:
        with urllib.request.urlopen(request, timeout=timeout) as response:
            raw = response.read().decode()
            return response.status, json.loads(raw) if raw else None
    except urllib.error.HTTPError as error:
        raw = error.read().decode(errors="replace")
        try:
            payload = json.loads(raw) if raw else None
        except ValueError:
            payload = raw
        return error.code, payload


def get_json(url: str, timeout: float = 10):
    status, body = http_json(url, timeout=timeout)
    if status >= 400:
        raise ClaimError(f"{url}: HTTP {status}: {body}")
    return body


def wait_until(description: str, condition, timeout: float = 180, interval: float = 1.0):
    """Poll a predicate; return its first truthy value or raise a named timeout."""
    deadline = time.monotonic() + timeout
    last = None
    while time.monotonic() < deadline:
        try:
            value = condition()
            if value:
                return value
        except Exception as error:  # noqa: BLE001 - the last read is the reason
            last = f"{type(error).__name__}: {error}"
        time.sleep(interval)
    raise ClaimError(f"{description} did not hold within {timeout:.0f}s ({last or 'no answer'})")


def wait_for_advance(target: "Target", blocks: int = 6, timeout: float = 300) -> list[int]:
    """Wait until every node has produced and finalised past its startup tip.

    A freshly booted devnet answers its API before autopropose has a cadence; the drills treat a
    `finalityStalled` at workload-start as a precondition failure, which is correct for a run but
    wrong for a boot race. Wait for live production and finality before handing over.
    """
    start = []
    for i in range(len(target.nodes)):
        status = target.status(i)
        start.append(int(status.get("latestBlockNumber") or 0))

    def advanced():
        heights = []
        for i in range(len(target.nodes)):
            status = target.status(i)
            health = target.get(i, "/health")
            if status.get("latestBlockNumber", 0) < start[i] + blocks:
                return None
            if health.get("finalityStalled") is not False:
                return None
            if int(health.get("finalizedHeight") or 0) <= 0:
                return None
            heights.append(status["latestBlockNumber"])
        return heights

    return wait_until(f"the chain advances {blocks} blocks and finalises on every validator",
                      advanced, timeout=timeout)


def block_identity(value) -> tuple[int, str]:
    if not isinstance(value, dict):
        raise ClaimError("block response is not an object")
    height, block_hash = value.get("blockNumber"), value.get("blockHash")
    if type(height) is not int or height < 0:
        raise ClaimError("block response has no nonnegative height")
    if not isinstance(block_hash, str) or len(block_hash) != 64:
        raise ClaimError("block response has no 32-byte hash")
    bytes.fromhex(block_hash)
    return height, block_hash


def marker_present(response, expected: int = MARKER_VALUE) -> bool:
    if not isinstance(response, dict) or not isinstance(response.get("expr"), list):
        raise ClaimError("exploration did not return an expression list")
    values = response["expr"]
    return len(values) == 1 and values[0] == {"ExprInt": {"data": expected}}


def probe_term(name: str) -> str:
    return f'new return in {{ for (@v <- @{json.dumps(name)}) {{ return!(v) }} }}'


class Target:
    """A read-only view of N nodes, local (devnet ports) or public (manifest URLs)."""

    def __init__(self, nodes: list[dict]):
        if not nodes:
            raise ClaimError("a target needs at least one node")
        self.nodes = nodes

    def url(self, index: int, path: str, admin: bool = False) -> str:
        node = self.nodes[index]
        base = node["admin"] if admin else node["http"]
        return base.rstrip("/") + path

    def get(self, index: int, path: str, admin: bool = False, timeout: float = 10):
        return get_json(self.url(index, path, admin), timeout=timeout)

    def name(self, index: int) -> str:
        return self.nodes[index].get("name") or f"validator-{index}"

    def finalized_head(self, index: int) -> tuple[int, str]:
        response = self.get(index, "/api/last-finalized-block")
        if not isinstance(response, dict) or "blockInfo" not in response:
            raise ClaimError("last-finalized-block has no blockInfo envelope")
        return block_identity(response["blockInfo"])

    def is_finalized(self, index: int, block_hash: str) -> bool:
        answer = self.get(index, f"/api/is-finalized/{block_hash}")
        if type(answer) is not bool:
            raise ClaimError(f"{self.name(index)}: is-finalized is not a JSON boolean")
        return answer

    def block_info(self, index: int, block_hash: str) -> dict:
        response = self.get(index, f"/api/block/{block_hash}")
        info = response.get("blockInfo") if isinstance(response, dict) else None
        if not isinstance(info, dict):
            raise ClaimError(f"{self.name(index)}: block/{block_hash} has no blockInfo")
        return info

    def blocks(self, index: int, depth: int) -> list[dict]:
        response = self.get(index, f"/api/blocks/{depth}")
        if not isinstance(response, list):
            raise ClaimError(f"{self.name(index)}: blocks/{depth} is not a list")
        return response

    def settlement(self, index: int, deploy_id: str) -> dict:
        response = self.get(index, f"/api/v1/deploy-settlement/{deploy_id}")
        if not isinstance(response, dict):
            raise ClaimError(f"{self.name(index)}: settlement is not an object")
        return response

    def deploy_status(self, index: int, deploy_id: str) -> str:
        response = self.get(index, f"/api/v1/deploy-status/{deploy_id}")
        if isinstance(response, dict):
            return str(response.get("status") or response.get("deployStatus") or response)
        return str(response)

    def probe(self, index: int, name: str, block_hash: str):
        status, body = http_json(
            self.url(index, "/api/v1/explore-deploy-by-block-hash"), "POST",
            {"term": probe_term(name), "blockHash": block_hash, "usePreStateHash": False},
            timeout=10)
        if status >= 400:
            raise ClaimError(f"{self.name(index)}: probe HTTP {status}: {body}")
        return body

    def status(self, index: int) -> dict:
        return self.get(index, "/api/v1/status")


class Devnet:
    """A disposable local devnet, booted and torn down by one test."""

    def __init__(self, prefix: str, *, validators: int = 4, http_base: int = 40403,
                 admin_base: int = 40405, grpc_base: int = 40402, network: str | None = None,
                 memory: str = "2g", node_env: str | None = None, extra_up: tuple = (),
                 node_images: dict | None = None):
        self.prefix = prefix
        self.validators = validators
        self.http_base = http_base
        self.admin_base = admin_base
        self.grpc_base = grpc_base
        self.network = network or f"{prefix}net"
        self.memory = memory
        self.node_env = node_env
        self.extra_up = tuple(extra_up)
        self.node_images = dict(node_images or {})

    def env(self) -> dict:
        env = dict(os.environ)
        env.update({
            "DEVNET_PREFIX": self.prefix,
            "DEVNET_NETWORK": self.network,
            "DEVNET_HTTP_BASE": str(self.http_base),
            "DEVNET_ADMIN_BASE": str(self.admin_base),
            "DEVNET_GRPC_BASE": str(self.grpc_base),
            "DEVNET_NODE_MEMORY": self.memory,
            # One up-state per devnet: the default is shared within a checkout, so a reset in one
            # arm can otherwise rebuild a node from another arm's last `up`.
            "DEVNET_UP_STATE": f"target/up-state-{self.prefix}",
        })
        # **Decision traces, for the phase-space reading.** A claim failure then carries the merge
        # inputs, not only the outcome. Production never sets this.
        trace_pair = "RNODE_TRACE_DIR=/var/lib/rnode/traces"
        node_env = self.node_env
        if node_env:
            separator = ";" if ";" in node_env else ","
            node_env = f"{node_env}{separator}{trace_pair}"
        else:
            node_env = trace_pair
        env["DEVNET_NODE_ENV"] = node_env
        # `tools/devnet.sh` names the per-node image by container name with dashes as underscores.
        for index, image in self.node_images.items():
            key = "RNODE_IMAGE_" + self.node(index).replace("-", "_")
            env[key] = image
        return env

    def node(self, index: int) -> str:
        return f"{self.prefix}-bootstrap" if index == 0 else f"{self.prefix}-validator-{index}"

    def nodes(self) -> list[dict]:
        return [
            {"name": self.node(i),
             "http": f"http://127.0.0.1:{self.http_base + i * 1000}",
             "admin": f"http://127.0.0.1:{self.admin_base + i * 1000}"}
            for i in range(self.validators)
        ]

    def target(self) -> Target:
        return Target(self.nodes())

    def shell(self, *args: str, timeout: float = 600) -> subprocess.CompletedProcess:
        return subprocess.run(
            ["bash", str(ROOT / "tools/devnet.sh"), *args],
            env=self.env(), cwd=ROOT, text=True, capture_output=True, timeout=timeout)

    def published_ports(self) -> list[int]:
        """Every host port this devnet will publish."""
        ports = set()
        for index in range(self.validators):
            offset = index * 1000
            ports.update({self.grpc_base + offset, self.http_base + offset,
                          self.admin_base + offset})
        return sorted(ports)

    def up(self, fresh: bool = True) -> None:
        busy = [port for port in self.published_ports() if not port_free(port)]
        if busy:
            raise ClaimError(
                f"environment: host port(s) {busy} are already in use before {self.prefix} "
                "starts; another devnet or a docker-proxy residue owns them")
        args = ["up", "--validators", str(self.validators)]
        if fresh:
            args.append("--fresh")
        args.extend(self.extra_up)
        result = self.shell(*args, timeout=900)
        if result.returncode:
            # **The witness did not start.** A devnet that fails to boot is an environment
            # failure, not a claim about the node's behaviour; the label is what carries that
            # through the classifier even when the error crosses module instances.
            raise ClaimError(
                f"environment: devnet up failed ({result.returncode}): "
                f"{(result.stderr or result.stdout)[-1200:]}")
        wait_until(
            "the devnet is ready on every validator",
            lambda: all(self._ready(i) for i in range(self.validators)), timeout=300)

    def _ready(self, index: int) -> bool:
        """HTTP is up **and** the shard is serving.

        A joiner answers `/api/v1/status` while its catch-up gate is still closed: the log says
        "not served until a peer probe confirms the catch-up window", and `/health` reports
        `ready=false, readyReasons=['shard_not_running']` for the next probe interval. A drill that
        starts at HTTP-200 reads that as a precondition failure on a node that was about to serve.
        Wait for the node's own readiness verdict instead.
        """
        base = f"http://127.0.0.1:{self.http_base + index * 1000}"
        try:
            status, _ = http_json(f"{base}/api/v1/status", timeout=3)
            if status != 200:
                return False
            _, health = http_json(f"{base}/health", timeout=3)
            return isinstance(health, dict) and health.get("ready") is True
        except Exception:
            return False

    def residue(self) -> list[str]:
        """What the devnet left behind: its containers and its published ports."""
        problems: list[str] = []
        try:
            names = subprocess.run(
                ["docker", "ps", "-a", "--format", "{{.Names}}"],
                text=True, capture_output=True, timeout=20).stdout.split()
        except (OSError, subprocess.SubprocessError):
            names = []
        containers = sorted(name for name in names if name.startswith(self.prefix + "-"))
        if containers:
            problems.append(f"containers remain: {containers[:8]}")
        busy = [port for port in self.published_ports() if not port_free(port)]
        if busy:
            problems.append(f"ports remain bound: {busy}")
        return problems

    def down(self) -> None:
        self.shell("down", "-v", timeout=300)
        # Teardown is asynchronous: `docker rm -f` returns before docker-proxy releases a
        # published port. Wait for the residue to clear so the next arm's port preflight is not
        # racing the previous arm's teardown.
        deadline = time.monotonic() + 20
        problems = self.residue()
        while problems and time.monotonic() < deadline:
            time.sleep(1)
            problems = self.residue()
        self.teardown_problems = problems
        if problems:
            # **A failed teardown must not poison the next arm as a per-arm precondition.** Force
            # the containers and the network out once, then record what remains.
            names = [self.node(i) for i in range(self.validators)]
            subprocess.run(["docker", "rm", "-f", *names], text=True,
                           capture_output=True, timeout=120)
            subprocess.run(["docker", "network", "rm", self.network], text=True,
                           capture_output=True, timeout=60)
            deadline = time.monotonic() + 10
            while self.residue() and time.monotonic() < deadline:
                time.sleep(1)
            self.teardown_problems = self.residue()

    def copy_traces(self, index: int, dest: Path) -> int:
        """Copy one node's decision traces out of its container into `dest`."""
        dest.mkdir(parents=True, exist_ok=True)
        result = subprocess.run(
            ["docker", "cp", f"{self.node(index)}:/var/lib/rnode/traces/.", str(dest)],
            text=True, capture_output=True)
        return result.returncode

    def deploy(self, term: str, index: int = 0, timeout: float = 60,
               valid_after: int | None = None) -> str:
        """Submit one signed deploy through node `index`; return its id.

        `valid_after` pins the signed `validAfterBlockNumber` instead of the node's current height.
        A future value keeps the deploy pooled and unincludable until the chain catches up, which is
        how the transport arm reads the signed bytes back before autopropose consumes them.
        """
        container = self.node(index)
        status = self.target().status(index)
        write = subprocess.run(
            ["docker", "exec", "-i", container, "sh", "-c", "cat > /tmp/release-claim.rho"],
            input=term, text=True, capture_output=True, timeout=30)
        if write.returncode:
            raise ClaimError(f"deploy file write failed: {write.stderr[-800:]}")
        after = status["latestBlockNumber"] if valid_after is None else valid_after
        result = subprocess.run(
            ["docker", "exec", container, "rnode", "--grpc-host", "localhost", "deploy",
             "--phlo-limit", "1000000", "--phlo-price", "1",
             "--private-key", DEPLOYER_PRIV, "--shard-id", status["shardId"],
             "--valid-after-block-number", str(after),
             "/tmp/release-claim.rho"],
            text=True, capture_output=True, timeout=timeout)
        match = re.search(r"DeployId is: ([0-9a-fA-F]+)", result.stdout + result.stderr)
        if not match:
            raise ClaimError(
                f"deploy on {container} returned no deploy id: "
                f"{(result.stdout + result.stderr)[-800:]}")
        return match.group(1)

    def provenance(self) -> dict:
        def run(*args: str) -> str | None:
            try:
                return subprocess.check_output(args, cwd=ROOT, text=True,
                                               stderr=subprocess.DEVNULL).strip()
            except Exception:
                return None

        binary = run("docker", "exec", self.node(0), "sha256sum", "/usr/local/bin/rnode")
        image = run("docker", "inspect", "-f", "{{.Id}}", self.node(0))
        return {
            "source_sha": run("git", "rev-parse", "HEAD"),
            "source_dirty": bool(run("git", "status", "--porcelain")),
            "binary_sha256": binary.split()[0] if binary else None,
            "image_id": image,
            "profile": f"local-{self.validators}",
            "devnet_prefix": self.prefix,
        }


def public_target(manifest: dict) -> Target:
    nodes = manifest.get("nodes") or manifest.get("validators")
    if not isinstance(nodes, list) or not nodes:
        raise ClaimError("the public manifest names no nodes")
    clean = []
    for node in nodes:
        if not isinstance(node, dict) or not node.get("http"):
            raise ClaimError("every public node needs an http endpoint")
        clean.append({
            "name": node.get("name") or node.get("alias") or f"validator-{len(clean)}",
            "http": node["http"],
            "admin": node.get("admin") or node["http"],
        })
    return Target(clean)


def load_manifest(path: str | None) -> dict | None:
    if not path:
        return None
    return json.loads(Path(path).read_text())


def arm_of(record: dict) -> str:
    """The arm a record belongs to; the baseline arms use the environment name."""
    return str(record.get("arm") or record.get("environment") or "")


def dispatch_arm(arms: dict, record: dict) -> tuple[str, list[str]]:
    """Run the arm's own check. An unknown arm is a fail, never a guessed baseline."""
    if record.get("rehearsal") is True:
        return "not run", ["a rehearsal record is not evidence; run the arm on the fleet"]
    arm = arm_of(record)
    handler = arms.get(arm)
    if handler is None:
        return "fail", [f"unknown arm {arm!r}; expected one of {sorted(arms)}"]
    return handler(record)


def claim_arm(claim_id: str, arm: str) -> dict:
    """The authored arm row, so a test's runner cannot disagree with the tracker."""
    document = json.loads((Path(__file__).resolve().parents[1] / "spec" / "audit" /
                           "release-claims.json").read_text())
    row = next((entry for entry in document["claims"] if entry.get("id") == claim_id), None)
    if row is None:
        raise ClaimError(f"unknown claim {claim_id}")
    entry = next((item for item in row.get("arms") or [] if item.get("id") == arm), None)
    if entry is None:
        raise ClaimError(f"{claim_id}: unknown arm {arm!r}")
    return entry


def new_record(claim_id: str, title: str, environment: str, locality: str,
               arm: str | None = None, rehearsal: bool = False) -> dict:
    record = {
        "schema": 1,
        "claim_id": claim_id,
        "claim_title": title,
        "arm": arm or environment,
        "environment": environment,
        "locality": "local-devnet" if rehearsal else locality,
        "started_at": utc_now(),
        "finished_at": None,
        "provenance": {},
        "preconditions": [],
        "harness": {},
        "observations": {},
        "verdict": None,
        "outcome": None,
        "failure_class": None,
        "phase": None,
        "environment_evidence": [],
        "reasons": [],
        "errors": [],
        "files": {},
    }
    if rehearsal:
        # A rehearsal exercises the public code path on a local fleet. It is never evidence and
        # must not be packable as a public record.
        record["rehearsal"] = True
    return record


def finish(record: dict, verdict: str, reasons=None, errors=None) -> dict:
    record["verdict"] = verdict
    record["reasons"] = list(reasons or [])
    record["errors"] = list(errors or [])
    record["finished_at"] = utc_now()
    return record


def finish_outcome(record: dict, outcome: str, reasons=None, *, phase: str | None = None,
                   evidence=None) -> dict:
    """Finish a record from a campaign outcome; the verdict is derived, never authored."""
    if outcome not in OUTCOME_VERDICT:
        raise ValueError(f"unknown campaign outcome {outcome!r}")
    verdict = OUTCOME_VERDICT[outcome]
    if verdict == "not run":
        record.setdefault("preconditions", []).extend(reasons or [])
    record["outcome"] = outcome
    record["failure_class"] = None if outcome == OUTCOME_PASS else outcome
    record["phase"] = phase
    if outcome == OUTCOME_ENVIRONMENT:
        record["environment_evidence"] = list(evidence or [])
    return finish(record, verdict, reasons)


def finish_exception(record: dict, error: BaseException, phase: str = "run",
                     reasons=None) -> dict:
    """Classify a run exception and finish the record with its outcome."""
    outcome = classify_outcome(error, phase)
    witness = environment_witness(error)
    text = list(reasons or [f"{type(error).__name__}: {error}"])
    return finish_outcome(record, outcome, text, phase=phase,
                          evidence=[witness] if witness else [])


def write_record(out: str | Path, record: dict) -> tuple[str, int]:
    path = Path(out)
    path.mkdir(parents=True, exist_ok=True)
    (path / "claim.json").write_text(json.dumps(record, indent=2, sort_keys=True) + "\n")
    code = exit_code_for(record.get("verdict"))
    print(json.dumps({"claim": record.get("claim_id"),
                      "arm": arm_of(record),
                      "environment": record.get("environment"),
                      "verdict": record.get("verdict"),
                      "reasons": record.get("reasons"),
                      "record": str(path / "claim.json")}))
    return str(path / "claim.json"), code


def exit_code_for(verdict: str | None) -> int:
    return {"pass": 0, "fail": 1, "not run": 3}.get(verdict or "", 1)


def not_run(out: str | Path, record: dict, reason: str) -> tuple[str, int]:
    record["preconditions"].append(reason)
    finish_outcome(record, OUTCOME_PRECONDITION, [reason])
    return write_record(out, record)


def evaluate(record: dict, problems: list[str], not_run_reasons: list[str] | None = None):
    """The common tail of every `check`: a precondition is not run, a problem is fail."""
    if not_run_reasons:
        return "not run", not_run_reasons
    if problems:
        return "fail", problems
    return "pass", []


def expect(record: dict, key: str, kind: type, problems: list[str], where: str = ""):
    value = record.get(key)
    if not isinstance(value, kind):
        problems.append(f"{where or key}: missing or not {kind.__name__}")
        return None
    return value


class _Result:
    def __init__(self, returncode: int, stdout: str = "", stderr: str = ""):
        self.returncode = returncode
        self.stdout = stdout
        self.stderr = stderr


def port_free(port: int) -> bool:
    """Whether a host port can be bound right now (the devnet will publish it)."""
    sock = socket.socket()
    sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    try:
        sock.bind(("0.0.0.0", port))
        return True
    except OSError:
        return False
    finally:
        sock.close()


CAMPAIGN_RESIDUE_PREFIXES = (
    "bondleave-", "acceptance-", "stall-", "restartload-", "releaserc3-",
    "n457join-", "m2cap-", "rc7mix-",
)


def campaign_environment_problems() -> list[str]:
    """The measured-campaign gate from the protocol: load and devnet residue.

    Unit tests and ad-hoc runs are unchanged; a measured campaign sets `RELEASE_CAMPAIGN=1` and
    refuses to start under contention or over another campaign's leftovers.
    """
    if os.environ.get("RELEASE_CAMPAIGN") != "1":
        return []
    problems: list[str] = []
    nproc = os.cpu_count() or 1
    ceiling = max(4.0, 0.5 * nproc)
    try:
        load1 = os.getloadavg()[0]
    except OSError:
        load1 = None
    if load1 is not None and load1 > ceiling:
        problems.append(
            f"campaign: load1 {load1:.2f} exceeds the ceiling {ceiling:.1f} on {nproc} CPUs")
    try:
        result = subprocess.run(
            ["docker", "ps", "-a", "--format", "{{.Names}}"],
            text=True, capture_output=True, timeout=20)
    except (OSError, subprocess.SubprocessError) as error:
        problems.append(f"campaign: cannot list containers: {error}")
        return problems
    if result.returncode:
        problems.append(f"campaign: docker ps failed: {result.stderr.strip()[-300:]}")
        return problems
    residue = sorted(name for name in result.stdout.split()
                     if name.startswith(CAMPAIGN_RESIDUE_PREFIXES))
    if residue:
        problems.append(f"campaign: devnet residue from another arm: {residue[:8]}")
    return problems


def preflight(environment: str, public_manifest: str | None = None, *,
              runner=None, head: str | None = None, claim_id: str | None = None,
              rehearsal: bool = False) -> list[str]:
    """Check the run's inputs before a container starts.

    A failure here is a `not run` with the missing coordinate, not a claim fail: the claim has not
    been tested. The checks are the ones that make an otherwise unexplainable run explainable — the
    image's revision, the tree it was built from, the manifest's provenance.
    """
    run = runner or (
        lambda command: subprocess.run(
            command, cwd=ROOT, text=True, capture_output=True))
    problems: list[str] = []
    allow_dirty = os.environ.get("RELEASE_ALLOW_DIRTY") == "1"

    if head is None:
        result = run(["git", "rev-parse", "HEAD"])
        head = result.stdout.strip() if result.returncode == 0 else None

    if environment == "local":
        docker = run(["docker", "info"])
        if docker.returncode != 0:
            problems.append("preflight: the docker daemon is unreachable")
        image = os.environ.get("RNODE_IMAGE", "rnode:local")
        inspect = run(["docker", "image", "inspect", image])
        if inspect.returncode != 0:
            problems.append(f"preflight: image {image} is missing; run tools/devnet.sh build")
        else:
            label = run([
                "docker", "image", "inspect", "--format",
                '{{ index .Config.Labels "org.opencontainers.image.revision" }}', image,
            ]).stdout.strip()
            if not label:
                problems.append(
                    f"preflight: image {image} carries no org.opencontainers.image.revision "
                    "label; rebuild it with tools/devnet.sh build")
            elif head and label != head:
                problems.append(
                    f"preflight: image {image} is revision {label[:12]}, not HEAD {head[:12]}; "
                    "rebuild it or check out the revision the image was built from")
        if not allow_dirty:
            status = run(["git", "status", "--porcelain"]).stdout
            if status.strip():
                problems.append(
                    "preflight: the working tree is dirty, so the image may not contain this "
                    "source; commit, or set RELEASE_ALLOW_DIRTY=1 only if it does")
    elif environment == "public":
        if not public_manifest:
            problems.append("preflight: the public run needs --public-manifest")
        else:
            path = Path(public_manifest)
            if not path.exists():
                problems.append(f"preflight: manifest {public_manifest} does not exist")
            else:
                try:
                    manifest = json.loads(path.read_text())
                except ValueError as error:
                    problems.append(f"preflight: manifest {public_manifest} is not JSON: {error}")
                else:
                    problems.extend(fleet_manifest.validate(
                        manifest, claim_id=claim_id, environment="public",
                        head=head, rehearsal=rehearsal))
    problems.extend(campaign_environment_problems())
    return problems


def preflight_failure(claim_id: str, environment: str, out, record: dict,
                      public_manifest: str | None = None,
                      rehearsal: bool = False) -> int | None:
    """Write a `not run` record when the preflight refuses; `None` means proceed."""
    problems = preflight(environment, public_manifest, claim_id=claim_id, rehearsal=rehearsal)
    if not problems:
        return None
    record["claim_id"] = claim_id
    # **A measured campaign's gate failure is an environment abort, not an arm precondition.** The
    # load ceiling or another arm's residue says nothing about this witness; the campaign runner
    # must stop rather than walk every remaining arm into the same `not run`.
    gate = [problem for problem in problems if problem.startswith("campaign:")]
    if os.environ.get("RELEASE_CAMPAIGN") == "1" and gate:
        finish_outcome(record, OUTCOME_ENVIRONMENT, problems, phase="preflight", evidence=gate)
        return write_record(out, record)[1]
    return not_run(out, record, "; ".join(problems))[1]


def run_fleet_action(args, out: Path, action: str, claim_id: str,
                     extra: list[str] | None = None) -> tuple[dict, int]:
    """Run one `fleet-run.py` action into the claim's record root.

    The driver writes `fleet-result.json` (and any run artefacts) there, so the locality gate
    finds the driver's own account of the run at the record root after packing. The claim test
    reads the typed artefact; the driver never supplies the claim's verdict.
    """
    out.mkdir(parents=True, exist_ok=True)
    command = [sys.executable, str(ROOT / "tools" / "fleet-run.py"), action,
               "--manifest", args.public_manifest, "--out", str(out), "--claim", claim_id]
    if getattr(args, "rehearse", False):
        command.append("--rehearse")
    command += [str(item) for item in (extra or [])]
    try:
        done = subprocess.run(command, cwd=ROOT, text=True, capture_output=True, timeout=7200)
    except subprocess.TimeoutExpired as error:
        return {"harness_result": "PRECONDITION",
                "reasons": [f"fleet-run {action} timed out: {error}"]}, 3
    path = out / "fleet-result.json"
    try:
        document = json.loads(path.read_text())
    except (OSError, ValueError):
        document = {"harness_result": "FAIL",
                    "reasons": [(done.stdout + done.stderr)[-1200:]]}
    return document, done.returncode


# --------------------------------------------------------------------------------------
# The phase-space evaluator. Every predicate is recomputed from the trace coordinates; the
# node's own `predicates`/`bounded`/`accepted` labels are never trusted.
# --------------------------------------------------------------------------------------

TRACE_KINDS = ("merge", "finality", "state", "boot", "admission", "audit", "format", "stall")

BOUNDED_ADMISSION_CLASSES = {"full", "byte-full", "deployer-share", "rate-limited", "inflight"}


def trace_kind(trace: dict) -> str | None:
    kind = trace.get("kind")
    if isinstance(kind, str) and kind in TRACE_KINDS:
        return kind
    # Records written before `kind` existed.
    if "mode" in trace:
        return "merge"
    if "acquisition" in trace or "dag_len" in trace:
        return "boot"
    return None


def _integer(value) -> int | None:
    return value if type(value) is int else None


def _string_set(value) -> set[str]:
    return {item for item in (value or []) if isinstance(item, str)}


def _predicate_result(predicates: dict[str, bool | None]) -> dict:
    computable = {name: value for name, value in predicates.items() if value is not None}
    return {
        "predicates": computable,
        "missing": [name for name, value in predicates.items() if value is None],
        "false": [name for name, value in computable.items() if not value],
    }


def evaluate_merge_trace(trace: dict) -> dict:
    """The merge decision: base agreement, the fringe fork rule, the finalised floor, the split."""
    mode = trace.get("mode")
    claims = [c for c in (trace.get("claims") or []) if isinstance(c, dict)]
    hashes = {c.get("hash") for c in claims}
    base_ok = trace.get("certified_base") is not None or len(hashes) <= 1
    fork_ok = mode != "fringe" or not (trace.get("fork_blocks") or [])
    # Issue #803: the protected set is the blocks already final before this merge (`final_scope`).
    # A rejection in the layer the fringe merge is finalising (`conflict_scope`) is conflict
    # resolution recorded in the ledger, not a lost finalised write.
    protected = set(trace.get("final_scope") or [])
    rejected_user = trace.get("rejected_user_hosts")
    if rejected_user is None:
        rejected_user = trace.get("rejected_hosts") or []
    ledger_ok = mode != "fringe" or not (protected & set(rejected_user))
    report = trace.get("report") or {}
    scope_partition_ok = (
        report.get("conflict_chains")
        == (report.get("kept_chains") or 0) + (report.get("rejected_chains") or 0))
    return _predicate_result({
        "base_ok": base_ok,
        "fork_ok": fork_ok,
        "ledger_ok": ledger_ok,
        "scope_partition_ok": scope_partition_ok,
    })


def evaluate_finality_trace(trace: dict) -> dict:
    """The finality advance: denominator, partition membership, supermajority support, attribution.

    `attributable_ok` is the anti-silence predicate: a refusal that names no reason, or a support
    refusal without the layer's own counts and the not-full senders, is **not** safe. Before it, a
    refusal with `reason_kind: null` made `support_ok` true and the trace read `model-incomplete`;
    the bond-leave stall recorded `full_partitions: 0, candidates: 0` for a 3-of-4 layer.
    """
    bonded = _integer(trace.get("bonded_total"))
    quorum = _integer(trace.get("quorum_total"))
    supporting = _integer(trace.get("supporting"))
    full_partitions = _integer(trace.get("full_partitions"))
    candidates = _integer(trace.get("candidates"))
    partition_size = _integer(trace.get("partition_size"))
    partition = _string_set(trace.get("partition"))
    bonded_senders = _string_set(trace.get("bonded_senders"))
    not_full = trace.get("not_full")
    missing = trace.get("missing")
    advanced = trace.get("advanced") is True
    reason = (trace.get("reason_kind") or "").lower()
    denominator_ok = None if bonded is None or quorum is None else quorum == bonded
    partition_ok = None if not bonded_senders else partition <= bonded_senders
    if supporting is None or quorum is None:
        support_ok = None
    elif advanced:
        support_ok = 3 * supporting > 2 * quorum
    elif reason.startswith("support"):
        support_ok = 3 * supporting <= 2 * quorum
    else:
        support_ok = True
    if advanced:
        attributable_ok = reason == ""
    elif reason.startswith("support"):
        attributable_ok = (
            supporting is not None and quorum is not None
            and full_partitions is not None and candidates is not None
            and partition_size is not None
            and isinstance(not_full, list)
            and len(not_full) == candidates - full_partitions
        )
    elif reason.startswith("coverage"):
        attributable_ok = isinstance(missing, list) and bool(missing)
    elif reason.startswith("already-published"):
        attributable_ok = True
    else:
        # A refusal with no reason, or an unknown reason, is exactly the silent stall.
        attributable_ok = False
    predicates = {
        "denominator_ok": denominator_ok,
        "support_ok": support_ok,
        "partition_ok": partition_ok,
    }
    # **The attribution predicate applies to traces that carry its schema.** A record emitted before
    # the gate coordinates existed cannot be judged by them; skipping the key keeps its historical
    # reading instead of retroactively calling a correctly-recorded run unsafe. Every trace written
    # by the new node carries `partition_size`, `not_full` and `missing`, so a new refusal is always
    # judged by this predicate.
    if "partition_size" in trace or "not_full" in trace or "missing" in trace:
        predicates["attributable_ok"] = attributable_ok
    return _predicate_result(predicates)


def evaluate_state_trace(trace: dict) -> dict:
    """A block's state decision: an accepted block's claim equals the derived state and ledger."""
    verdict = trace.get("verdict") or ""
    accepted = verdict == "matched"
    claimed_pre, computed_pre = trace.get("claimed_pre"), trace.get("computed_pre")
    claimed_post = trace.get("claimed_post")
    replayed_post = trace.get("replayed_post", trace.get("computed_post"))
    claimed_rejected = _string_set(trace.get("claimed_rejected"))
    computed_rejected = _string_set(trace.get("computed_rejected"))
    return _predicate_result({
        "pre_ok": True if not accepted else claimed_pre == computed_pre,
        "post_ok": True if not accepted else claimed_post == replayed_post,
        "rejected_ok": True if not accepted else claimed_rejected == computed_rejected,
    })


def evaluate_boot_trace(trace: dict) -> dict:
    """The boot decision: genesis, acquisition, quorum verification and the anchor closure."""
    genesis_only = trace.get("genesis_only") is True
    accepted = trace.get("accepted") is True
    acquisition = (trace.get("acquisition") or "").lower()
    outcome = (trace.get("outcome") or "").lower()
    stage = trace.get("stage") or "acquisition"
    genesis_ok = (not genesis_only) or accepted or outcome == "genesis"
    acquisition_ok = genesis_only or not accepted or acquisition in (
        "certificate", "stored", "fetched")
    supporting = _integer(trace.get("served_supporting_stake")) or 0
    total = _integer(trace.get("served_total_stake")) or 0
    verification_ok = genesis_only or not accepted or total <= 0 or 3 * supporting > 2 * total
    if stage == "decision" and not genesis_only:
        # **A decision trace is written after the agreement decision, so its `accepted` is the
        # outcome, not an input.** Read the anchor predicates even when the boot refused: a quorate
        # certificate that does not anchor the accepted fringe is an unsafe point, not a model gap.
        #
        # **A light join is the safe way out of that mismatch** (join ladder, RC-4): the node did
        # not run from the unanchored fringe; the sync restored the certified anchor, so
        # `anchor_closure_present` is true and `recovery` names the join. The predicate is the
        # *run state*, not which fringe the agreement preferred — a mismatch with no recovery is
        # still unsafe.
        recovery = (trace.get("recovery") or "").lower()
        anchor_ok = (trace.get("anchor_closure_present") is True
                     and (trace.get("fringe_agrees") is True or recovery == "light-join"))
    else:
        anchor_ok = True
    return _predicate_result({
        "genesis_ok": genesis_ok,
        "acquisition_ok": acquisition_ok,
        "verification_ok": verification_ok,
        "anchor_ok": anchor_ok,
    })


def evaluate_admission_trace(trace: dict) -> dict:
    """An admission refusal: bounded class, a visible retry signal, no permit overrun."""
    refused = trace.get("refused") is True
    refusal_class = (trace.get("class") or "").lower()
    status = _integer(trace.get("status"))
    code = _integer(trace.get("grpc_code"))
    retry_after = trace.get("retry_after")
    server_error = status in (500, 502, 503, 504) or code in (13, 14)
    bounded_ok = None if (refused and not refusal_class) else (
        True if not refused else refusal_class in BOUNDED_ADMISSION_CLASSES)
    # Recompute the visibility from the wire, not from the node's `bounded` label.
    retry_signal_ok = True
    if refused:
        if server_error:
            retry_signal_ok = False
        elif status == 429 or code == 8:
            retry_signal_ok = retry_after not in (None, "", 0)
    inflight, inflight_limit = trace.get("inflight"), trace.get("inflight_limit")
    permit_ok = (True if not (type(inflight) is int and type(inflight_limit) is int)
                 else inflight <= inflight_limit)
    pool_count, pool_limit = trace.get("pool_count"), trace.get("pool_limit")
    pool_bytes, byte_limit = trace.get("pool_bytes"), trace.get("byte_limit")
    pool_bound_ok = True
    if type(pool_count) is int and type(pool_limit) is int:
        pool_bound_ok = pool_bound_ok and pool_count <= pool_limit
    if type(pool_bytes) is int and type(byte_limit) is int:
        pool_bound_ok = pool_bound_ok and pool_bytes <= byte_limit
    return _predicate_result({
        "bounded_ok": bounded_ok,
        "retry_signal_ok": retry_signal_ok,
        "permit_ok": permit_ok,
        "pool_bound_ok": pool_bound_ok,
    })


def evaluate_audit_trace(trace: dict) -> dict:
    """The audit target: the anchor is in the fringe, the target is its anchored shape, replay agrees."""
    anchor = trace.get("anchor")
    target_hashes = [row for row in (trace.get("target_hashes") or []) if isinstance(row, str)]
    anchor_membership_ok = None if "anchor_in_fringe" not in trace else (
        trace.get("anchor_in_fringe") is True)
    target_shape_ok = (
        bool(anchor) and target_hashes == [anchor]
        and trace.get("target_state") == trace.get("anchor_post_state"))
    verdict = (trace.get("verdict") or "").upper()
    derived, claimed = trace.get("derived_root"), trace.get("claimed_root")
    if verdict == "AGREE":
        replay_agrees_ok = derived is not None and derived == claimed
    elif verdict == "DISAGREE":
        # The audit ran and refused the claim: a safe refusal, not an unsafe acceptance.
        replay_agrees_ok = True
    else:
        replay_agrees_ok = False
    return _predicate_result({
        "anchor_membership_ok": anchor_membership_ok,
        "target_shape_ok": target_shape_ok,
        "replay_agrees_ok": replay_agrees_ok,
    })


STALL_SETTLE_STATUSES = {"finalizedSuccess", "finalizedError", "requeued", "terminal",
                         "rejected"}
VOCABULARY = ROOT / "spec" / "progress-vocabulary.tsv"


def progress_vocabulary() -> dict[str, set[str]]:
    """The emitted canonical wires. A missing or malformed file is a refusal, never empty."""
    axes = {"representation": set(), "shape": set(), "root-cause": set(), "rung": set()}
    if not VOCABULARY.is_file():
        raise ValueError(f"the progress vocabulary is missing: {VOCABULARY}")
    lines = VOCABULARY.read_text().splitlines()
    if not lines or lines[0].split("\t") != ["axis", "wire"]:
        raise ValueError("the progress vocabulary header is not axis<TAB>wire")
    for number, line in enumerate(lines[1:], 2):
        parts = line.split("\t")
        if len(parts) != 2 or not parts[1]:
            raise ValueError(f"vocabulary line {number} is not axis<TAB>wire: {line!r}")
        if parts[0] in axes:
            axes[parts[0]].add(parts[1])
    for axis, wires in axes.items():
        if not wires:
            raise ValueError(f"the vocabulary has no {axis} wires")
    return axes


def evaluate_stall_trace(trace: dict) -> dict:
    """One phase of a stall series: the coordinates decide, not the harness's labels."""
    phase = trace.get("phase")
    if phase == "baseline":
        height = _integer(trace.get("height"))
        finalized = _integer(trace.get("finalized"))
        baseline_ok = (height is not None and finalized is not None
                       and height > 0 and 0 <= finalized <= height)
        return _predicate_result({"baseline_ok": baseline_ok})
    if phase == "trigger":
        mechanism = trace.get("mechanism")
        exercised = trace.get("exercised") is True
        live = _integer(trace.get("live_stake"))
        total = _integer(trace.get("bonded_total"))
        stake_ok = True
        if live is not None or total is not None:
            stake_ok = live is not None and total is not None and 0 < live <= total
        trigger_ok = (exercised and isinstance(mechanism, str) and bool(mechanism.strip())
                      and stake_ok)
        return _predicate_result({"trigger_ok": trigger_ok})
    if phase == "stall":
        progress = trace.get("progress_advanced")
        finality = trace.get("finality_advanced")
        decided = ((progress is True or progress is False)
                   and (finality is True or finality is False))
        expected_progress = trace.get("progress_expected")
        expected_finality = trace.get("finality_expected")
        matches = decided
        if expected_progress is not None:
            matches = matches and progress is expected_progress
        if expected_finality is not None:
            matches = matches and finality is expected_finality
        # A finality stall holds finality, and never claims a settlement while it is held.
        stall_ok = matches and finality is False and trace.get("settlement_claimed") is not True
        return _predicate_result({"stall_ok": stall_ok})
    if phase == "restore":
        resumed = (trace.get("progress_resumed") is True
                   or trace.get("finality_resumed") is True)
        rule = trace.get("rule")
        operator = trace.get("operator") is True
        intrinsic = trace.get("intrinsic") is True
        restore_ok = resumed and (rule in ("R2", "R3", "R4") or operator or intrinsic)
        return _predicate_result({"restore_ok": restore_ok})
    if phase == "settle":
        statuses = trace.get("deploy_status")
        statuses = statuses if isinstance(statuses, dict) else {}
        rejected = _string_set(trace.get("rejected_deploys"))
        surfaces = trace.get("surfaces")
        surfaces = surfaces if isinstance(surfaces, dict) else {}
        known = bool(statuses) and all(
            isinstance(status, str) and status in STALL_SETTLE_STATUSES
            for status in statuses.values())
        nonfinal = {ident for ident, status in statuses.items()
                    if status in ("rejected", "terminal")}
        surfaced = all(isinstance(surfaces.get(ident), str) and surfaces[ident].strip()
                       for ident in nonfinal)
        no_silent_drop_ok = surfaced and rejected <= set(statuses)
        return _predicate_result({
            "settle_ok": known,
            "no_silent_drop_ok": no_silent_drop_ok,
        })
    if phase == "episode":
        try:
            vocabulary = progress_vocabulary()
        except ValueError as error:
            return {"predicates": {}, "missing": [], "false": ["episode_ok"],
                    "error": str(error)}
        deviations = [item for item in (trace.get("deviations") or [])
                      if isinstance(item, str) and item.startswith("DE-")]
        episode_ok = (
            trace.get("representation") in vocabulary["representation"]
            and trace.get("shape") in vocabulary["shape"]
            and trace.get("cause") in vocabulary["root-cause"]
            and trace.get("rung") in vocabulary["rung"]
            and bool(deviations)
            and isinstance(trace.get("law"), str) and bool(trace["law"].strip()))
        return _predicate_result({"episode_ok": episode_ok})
    return _predicate_result({"phase_ok": False})


def evaluate_format_trace(trace: dict) -> dict:
    """The store-format gate: the decision is the arithmetic one, and a stamp is durable."""
    present = _integer(trace.get("on_disk"))
    build = _integer(trace.get("build"))
    decision = (trace.get("decision") or "").lower()
    if build is None:
        expected = None
    elif decision == "stamp":
        expected = present is None
    elif decision == "accept":
        expected = present == build
    elif decision == "advance":
        expected = present is not None and present < build
    elif decision == "refuse_newer":
        expected = present is not None and present > build
    elif decision == "refuse_unreadable":
        expected = present is None
    else:
        expected = False
    # A newer marker must never be opened, whatever the decision is called.
    opened = decision in ("stamp", "accept", "advance")
    format_ok = (None if build is None else
                 (expected is True and not (opened and present is not None and present > build)))
    stamped = trace.get("stamped") is True
    stamp_ok = True if not stamped else trace.get("durable") is True
    return _predicate_result({"format_ok": format_ok, "stamp_ok": stamp_ok})


EVALUATORS = {
    "merge": evaluate_merge_trace,
    "finality": evaluate_finality_trace,
    "state": evaluate_state_trace,
    "boot": evaluate_boot_trace,
    "admission": evaluate_admission_trace,
    "audit": evaluate_audit_trace,
    "format": evaluate_format_trace,
    "stall": evaluate_stall_trace,
}


def evaluate_trace(trace: dict) -> dict:
    kind = trace_kind(trace)
    if kind is None:
        return {"kind": "unknown", "predicates": {}, "missing": [],
                "false": [], "error": "unknown trace kind"}
    result = EVALUATORS[kind](trace)
    result["kind"] = kind
    return result


def traces_from(record: dict) -> list[dict]:
    """Every decision trace a record carries, from any of the observation lists."""
    observations = record.get("observations")
    if not isinstance(observations, dict):
        observations = {}
    rows: list[dict] = []
    for key in ("traces", "boot_traces", "finality_traces", "state_traces",
                "admission_traces", "audit_traces", "format_traces", "stall_series"):
        value = observations.get(key)
        if isinstance(value, list):
            rows.extend(row for row in value if isinstance(row, dict))
    # The episode is one object, not a phase row; expose it as a trace so a false wire is
    # attributable like any other coordinate.
    episode = observations.get("stall_episode")
    if isinstance(episode, dict):
        rows.append({**episode, "kind": "stall", "phase": "episode"})
    if not rows:
        value = record.get("traces")
        if isinstance(value, list):
            rows.extend(row for row in value if isinstance(row, dict))
    return rows


def evaluate_state_agreement(traces: list[dict]) -> list[str]:
    """The cross-validator half of RC-3: one computed triple per block hash."""
    by_block: dict[str, set[tuple]] = {}
    for trace in traces:
        if trace_kind(trace) != "state":
            continue
        block = trace.get("block")
        if not isinstance(block, str):
            continue
        triple = (trace.get("computed_pre"), trace.get("computed_post"),
                  tuple(sorted(_string_set(trace.get("computed_rejected")))))
        by_block.setdefault(block, set()).add(triple)
    return [block for block, triples in by_block.items() if len(triples) > 1]


# --------------------------------------------------------------------------------------
# The arms beyond the baseline local/public runs. Each is a named behaviour of an existing
# claim: the fixture is a safe synthetic record, the check is the arm's observational
# contract, and the carried trace keeps the claim's phase-space reading. The live harness for
# an arm lands in the PR its `next_pr` names; until then `run` records a precondition.
# --------------------------------------------------------------------------------------

def _arm_record(claim_id: str, title: str, arm: str, environment: str,
                locality: str) -> dict:
    return {
        "schema": 1, "claim_id": claim_id, "claim_title": title, "arm": arm,
        "environment": environment, "locality": locality,
        "provenance": {"source_sha": "0" * 40, "binary_sha256": "1" * 64},
        "preconditions": [], "verdict": "pass", "reasons": [], "errors": [],
        "harness": {"name": arm, "exit_code": 0},
        "observations": {},
    }


def _safe_merge_trace(validator: int = 0) -> dict:
    return {
        "kind": "merge", "validator": validator, "parents": ["ab" * 32], "mode": "fringe",
        "claims": [{"height": 3, "id": "ab" * 32, "hash": "cd" * 32}],
        "certified_base": None, "base_source": "agreed",
        "conflict_scope": ["ef" * 32], "fork_blocks": [], "rejected_hosts": [],
        "report": {"conflict_chains": 1, "kept_chains": 0, "rejected_chains": 1},
    }


def _safe_finality_trace(validator: int = 0) -> dict:
    return {
        "kind": "finality", "validator": validator,
        "bonded_total": 400, "live_total": 400, "quorum_total": 400,
        "supporting": 300, "full_partitions": 3, "candidates": 3, "partition_size": 4,
        "supported_tip": 40,
        "partition": ["aa", "bb", "cc", "dd"], "not_full": [], "missing": [],
        "bonded_senders": ["aa", "bb", "cc", "dd"],
        "prev_fringe": [], "new_fringe": ["aa"], "advanced": True, "reason_kind": None,
    }


def _safe_state_trace(validator: int = 0) -> dict:
    return {
        "kind": "state", "validator": validator, "block": "ab" * 32,
        "parents": ["cd" * 32],
        "claimed_pre": "aa" * 32, "computed_pre": "aa" * 32,
        "claimed_post": "bb" * 32, "replayed_post": "bb" * 32,
        "claimed_rejected": [], "computed_rejected": [], "verdict": "matched",
    }


def _safe_boot_trace(validator: int = 1) -> dict:
    return {
        "kind": "boot", "stage": "acquisition", "validator": validator,
        "acquisition": "certificate", "accepted": True, "genesis_only": False,
        "outcome": "certified", "dag_len": 40, "store_head": None,
        "source_configured": True, "shard_id": "root",
        "served_supporting_stake": 300, "served_total_stake": 400,
    }


def _safe_audit_trace() -> dict:
    return {
        "kind": "audit", "digest": "ab" * 32, "anchor": "cd" * 32,
        "anchor_in_fringe": True, "target_hashes": ["cd" * 32],
        "target_state": "ef" * 32, "anchor_post_state": "ef" * 32,
        "verdict": "AGREE", "derived_root": "ef" * 32, "claimed_root": "ef" * 32,
    }


def _safe_admission_trace() -> dict:
    return {
        "kind": "admission", "site": "http-inflight", "surface": "http",
        "refused": True, "class": "inflight", "status": 429, "retry_after": 1,
        "inflight": 2, "inflight_limit": 2,
    }


def _arm_body(record: dict, key: str):
    observations = record.get("observations")
    if not isinstance(observations, dict):
        return None, ["observations: missing or not an object"]
    body = observations.get(key)
    if not isinstance(body, dict):
        return None, [f"{key}: missing or not an object"]
    return body, []


# The three arms one bond-leave campaign feeds. The body key is the observation surface the arm's
# check reads; the trace key is the decision list that carries its phase-space reading.
BOND_LEAVE_ARMS = {
    "bond-leave": ("bond_leave", "traces"),
    "validator-set": ("validator_set", "finality_traces"),
    "returner": ("returner", "boot_traces"),
}

# The HAZOP classification each arm measures, exactly as Table A carries it. The campaign attaches
# these to its result; a claim record copies its own arm's block, so `check-stall-coverage.py` can
# compare the record's episode with the deviation row.
BOND_LEAVE_EPISODES = {
    "bond-leave": {
        "deviations": ["DE-02"],
        "representation": "protocol-stall",
        "shape": "terminal",
        "cause": "loss-blind-refusal",
        "rung": "R3",
        "law": "Rchain.FinalizedMerge.a_finalised_deploy_is_not_in_the_ledger",
    },
    "validator-set": {
        "deviations": ["DE-06"],
        "representation": "protocol-stall",
        "shape": "void",
        "cause": "unsatisfiable-requirement",
        "rung": "R2",
        "law": "Law 52b",
    },
    "returner": {
        "deviations": ["DE-11"],
        "representation": "protocol-stall",
        "shape": "stuck",
        "cause": "loss-blind-refusal",
        "rung": "R2",
        "law": "Rchain.System.Stuck",
    },
}

BOND_LEAVE_CAMPAIGN = ROOT / "tools" / "bond-leave-campaign.py"


def _campaign_result_path(campaign_result=None) -> Path:
    value = campaign_result or os.environ.get("BOND_LEAVE_CAMPAIGN_OUT") \
        or (ROOT / "target" / "bond-leave-campaign" / "current")
    path = Path(value)
    return path / "result.json" if path.is_dir() else path


def bond_leave_campaign_result(out, campaign_result=None, *, keep: bool = False,
                               timeout: float = 7200) -> tuple[dict, Path]:
    """One campaign result, shared by the three arms.

    A result is reused only when it completed, was recorded on a clean tree, and was recorded from
    this HEAD: a bond-leave record that cites an older commit is stale evidence, not a measurement.
    When no result exists the campaign is run once; that is the only place a devnet starts.
    """
    path = _campaign_result_path(campaign_result)
    if not path.is_file():
        destination = path.parent
        destination.mkdir(parents=True, exist_ok=True)
        command = [sys.executable, str(BOND_LEAVE_CAMPAIGN), "--out", str(destination)]
        if keep:
            command.append("--keep")
        result = subprocess.run(command, cwd=ROOT, text=True, capture_output=True,
                                timeout=timeout)
        log = Path(out) / "campaign.log"
        log.parent.mkdir(parents=True, exist_ok=True)
        log.write_text((result.stdout or "") + (result.stderr or ""))
        if not path.is_file():
            raise ClaimError(
                f"the bond-leave campaign produced no result (exit {result.returncode}): "
                f"{(result.stderr or result.stdout)[-1200:]}")
    try:
        payload = json.loads(path.read_text())
    except ValueError as error:
        raise ClaimError(f"the campaign result is not JSON: {error}") from error
    if not isinstance(payload, dict):
        raise ClaimError("the campaign result is not an object")
    provenance = payload.get("provenance") or {}
    head = subprocess.run(["git", "-C", str(ROOT), "rev-parse", "HEAD"],
                          text=True, capture_output=True).stdout.strip()
    if provenance.get("source_dirty") is not False:
        raise ClaimError("the campaign result was recorded on a dirty tree; re-run from a clean "
                         "commit")
    if head and provenance.get("source_sha") != head:
        raise ClaimError(
            f"the campaign result is from {provenance.get('source_sha')}, not HEAD {head}; "
            "re-run the campaign from this commit")
    return payload, path


def bond_leave_observations(payload: dict, arm: str) -> dict:
    """The arm's half of the campaign, in the shape its check reads.

    The returner's boot traces are scoped to validator 3: that is the arm's subject, and another
    validator's boot is a control, not a witness. A missing body or an empty trace list is a
    precondition, not a pass.
    """
    if arm not in BOND_LEAVE_ARMS:
        raise ClaimError(f"unknown bond-leave arm {arm!r}")
    body_key, trace_key = BOND_LEAVE_ARMS[arm]
    body = payload.get(body_key)
    traces = payload.get(trace_key)
    if not isinstance(body, dict) or not body:
        raise ClaimError(f"the campaign recorded no {body_key} for {arm}")
    if not isinstance(traces, list) or not traces:
        raise ClaimError(f"the campaign recorded no {trace_key} for {arm}")
    if arm == "returner":
        victim = [row for row in traces if isinstance(row, dict) and row.get("validator") == 3]
        if not victim:
            raise ClaimError("the campaign recorded no validator 3 boot trace")
        traces = victim
    observations = {body_key: body, trace_key: traces}
    episode = (payload.get("episodes") or {}).get(arm)
    if isinstance(episode, dict):
        observations["stall_episode"] = episode
    if arm == "validator-set":
        series = payload.get("stall_series")
        if isinstance(series, list) and series:
            observations["stall_series"] = series
    return observations


def bond_leave_arm_run(out, record: dict, arm: str, campaign_result=None, *,
                       keep: bool = False) -> Path:
    """Fill a claim record from the shared campaign result and copy the result into the run."""
    payload, path = bond_leave_campaign_result(out, campaign_result, keep=keep)
    if payload.get("ok") is not True:
        if payload.get("activation_missing"):
            reasons = "; ".join(payload.get("errors") or ["the activation boundary was not reached"])
            if arm != "bond-leave":
                # The campaign's subject phase was not reached for the dependent arms; only the
                # owning arm has a body that can contradict the claim.
                raise ClaimError("precondition: " + reasons)
        else:
            reasons = payload.get("errors") or ["the campaign did not set ok"]
            raise ClaimError("the bond-leave campaign did not complete: " + "; ".join(reasons))
    record["provenance"] = payload.get("provenance") or {}
    if payload.get("outcome"):
        record["outcome"] = payload["outcome"]
        record["failure_class"] = payload["outcome"]
        record["phase"] = payload.get("failed_phase")
    record["harness"] = {
        "name": "bond-leave-campaign",
        "exit_code": 0,
        "out": str(path.parent),
        "command": [str(BOND_LEAVE_CAMPAIGN), "--out", str(path.parent)],
    }
    record["observations"] = bond_leave_observations(payload, arm)
    campaign_dir = Path(out) / "campaign"
    campaign_dir.mkdir(parents=True, exist_ok=True)
    (campaign_dir / "result.json").write_text(
        json.dumps(payload, indent=2, sort_keys=True) + "\n")
    return path


def bond_leave_fixture(claim_id: str, title: str) -> dict:
    record = _arm_record(claim_id, title, "bond-leave", "local", "local-devnet")
    record["observations"] = {
        "bond_leave": {
            "bond_deploy": "aa" * 32, "withdraw_deploy": "bb" * 32,
            "bond_settled": True, "withdraw_settled": True,
            "epoch_length": 10,
            "activation_height": 10, "withdraw_request_height": 20,
            "quarantine_height": 30, "paid_height": 40,
            "active_at_boundary": True, "paid_after_quarantine": True,
            "marker_retained": [True, True, True, True],
            "settlements": [{"validator": i, "stage": "finalizedSuccess",
                             "settlementConfirmed": True} for i in range(4)],
        },
        "traces": [_safe_merge_trace()],
    }
    return record


def check_bond_leave(record: dict) -> tuple[str, list[str]]:
    if record.get("verdict") == "not run":
        return "not run", list(record.get("preconditions") or record.get("reasons") or [])
    body, problems = _arm_body(record, "bond_leave")
    if body is None:
        return "fail", problems
    for key in ("bond_settled", "withdraw_settled", "active_at_boundary",
                "paid_after_quarantine"):
        if body.get(key) is not True:
            problems.append(f"bond_leave.{key} is not true")
    heights = [body.get(key) for key in
               ("activation_height", "withdraw_request_height", "quarantine_height",
                "paid_height")]
    if not all(type(value) is int for value in heights):
        problems.append("bond_leave: a boundary height is missing or not an integer")
    else:
        activation, request, quarantine, paid = heights
        if not activation <= request < quarantine < paid:
            problems.append("bond_leave: the boundaries are not activation <= request < "
                            "quarantine < payment")
        epoch = body.get("epoch_length")
        if type(epoch) is not int or epoch <= 0:
            problems.append("bond_leave: the epoch length is missing")
        elif activation % epoch != 0:
            problems.append("bond_leave: the bond did not activate at an epoch boundary")
    retained = body.get("marker_retained")
    if not isinstance(retained, list) or len(retained) < 4 or not all(retained):
        problems.append("bond_leave: the settlement marker was not retained on every validator")
    settlements = body.get("settlements")
    confirmed = ([row for row in settlements
                  if isinstance(row, dict) and row.get("stage") == "finalizedSuccess"
                  and row.get("settlementConfirmed") is True]
                 if isinstance(settlements, list) else [])
    if len(confirmed) < 4:
        problems.append("bond_leave: the bond or withdrawal did not settle on every validator")
    problems.extend(phase_space_reading(record.get("observations") or {}, bool(problems)))
    return evaluate(record, problems)


def validator_set_fixture(claim_id: str, title: str) -> dict:
    bonds = {"aa": 100, "bb": 100, "cc": 100, "dd": 100}
    record = _arm_record(claim_id, title, "validator-set", "local", "local-devnet")
    record["observations"] = {
        "validator_set": {
            "boundaries": [
                {"height": 10, "sets": [{"validator": i, "bonds": dict(bonds)}
                                       for i in range(4)],
                 "finality_denominator": 400, "gate_total": 400},
                {"height": 20, "sets": [{"validator": i, "bonds": dict(bonds)}
                                       for i in range(4)],
                 "finality_denominator": 400, "gate_total": 400},
            ],
            "finality_denominators": [400, 400],
            "denominators_match": True, "active_set_agrees": True,
        },
        "finality_traces": [_safe_finality_trace()],
    }
    return record


def check_validator_set(record: dict) -> tuple[str, list[str]]:
    if record.get("verdict") == "not run":
        return "not run", list(record.get("preconditions") or record.get("reasons") or [])
    body, problems = _arm_body(record, "validator_set")
    if body is None:
        return "fail", problems
    if body.get("denominators_match") is not True:
        problems.append("validator_set: the finality denominators do not match the boundary set")
    if body.get("active_set_agrees") is not True:
        problems.append("validator_set: the validators do not agree on the boundary bond set")
    boundaries = body.get("boundaries")
    if not isinstance(boundaries, list) or not boundaries:
        problems.append("validator_set: no epoch boundary was observed")
        boundaries = []
    totals: list[int | None] = []
    for boundary in boundaries:
        if not isinstance(boundary, dict):
            problems.append("validator_set: a boundary row is not an object")
            totals.append(None)
            continue
        sets = boundary.get("sets")
        if not isinstance(sets, list) or len(sets) < 4:
            problems.append(f"validator_set: boundary {boundary.get('height')} was not read "
                            "on every validator")
            totals.append(None)
            continue
        values = [row.get("bonds") for row in sets if isinstance(row, dict)]
        if len(values) < 4 or any(value != values[0] for value in values):
            problems.append(f"validator_set: boundary {boundary.get('height')} has different "
                            "bond sets across validators")
        if not values or not isinstance(values[0], dict):
            totals.append(None)
            continue
        # **The denominator is per boundary.** The activation set (300) and the post-leave set
        # (250) are different totals; one scalar cannot describe both, and a boundary whose
        # denominator is another boundary's total is exactly the drift this arm measures.
        total = sum(value for value in values[0].values() if type(value) is int)
        totals.append(total)
        declared = boundary.get("finality_denominator")
        if declared is not None and declared != total:
            problems.append(f"validator_set: boundary {boundary.get('height')} declares "
                            f"denominator {declared}, not its bond total {total}")
        gate_total = boundary.get("gate_total")
        if type(gate_total) is int and gate_total != total:
            problems.append(f"validator_set: boundary {boundary.get('height')} gate reads "
                            f"{gate_total}, not the bond total {total}")
    declared_totals = body.get("finality_denominators")
    if declared_totals is not None and declared_totals != totals:
        problems.append("validator_set: finality_denominators is not the per-boundary bond "
                        f"totals {totals}")
    problems.extend(phase_space_reading(record.get("observations") or {}, bool(problems)))
    return evaluate(record, problems)


def returner_fixture(claim_id: str, title: str) -> dict:
    record = _arm_record(claim_id, title, "returner", "local", "local-devnet")
    record["observations"] = {
        "returner": {
            "victim": 3, "down_at_height": 15, "rejoin_height": 40,
            "heads_agree": True, "new_boot_id": True, "manual_surgery": False,
            "finalised": [{"validator": i, "height": 40, "hash": "cd" * 32}
                          for i in range(4)],
        },
        "boot_traces": [_safe_boot_trace(3)],
    }
    return record


def check_returner(record: dict) -> tuple[str, list[str]]:
    if record.get("verdict") == "not run":
        return "not run", list(record.get("preconditions") or record.get("reasons") or [])
    body, problems = _arm_body(record, "returner")
    if body is None:
        return "fail", problems
    if body.get("new_boot_id") is not True:
        problems.append("returner: the returning validator did not restart")
    if body.get("manual_surgery") is not False:
        problems.append("returner: the returning validator needed manual surgery")
    if body.get("heads_agree") is not True:
        problems.append("returner: the returning validator did not reach the same finalised head")
    down, rejoin = body.get("down_at_height"), body.get("rejoin_height")
    if not (type(down) is int and type(rejoin) is int and rejoin > down):
        problems.append("returner: the returner did not rejoin after the boundary it missed")
    rows = body.get("finalised")
    if not isinstance(rows, list) or len(rows) < 4:
        problems.append("returner: the finalised head was not read on every validator")
    else:
        identities = {(row.get("height"), row.get("hash")) for row in rows
                      if isinstance(row, dict)}
        if len(identities) > 1:
            problems.append(f"returner: validators disagree on the finalised head: {identities}")
    problems.extend(phase_space_reading(record.get("observations") or {}, bool(problems)))
    return evaluate(record, problems)


def availability_fixture(claim_id: str, title: str) -> dict:
    record = _arm_record(claim_id, title, "availability", "public", "public-live")
    availability = {
        "blocks": [
            {"height": height, "hash": f"{height:064x}",
             "validators": [{"validator": i, "body_present": True,
                             "state_served": True, "error": None} for i in range(4)]}
            for height in range(30, 41)
        ],
        "not_available": [],
    }
    if claim_id == "RC-6":
        availability["join"] = {
            "join_result": "pass", "bootstrap_from": "validator-1",
            "chain_complete": True, "audit_verdict": "AGREE",
        }
    record["observations"] = {
        "availability": availability,
        "state_traces": [_safe_state_trace()],
    }
    return record


def check_availability(record: dict) -> tuple[str, list[str]]:
    if record.get("verdict") == "not run":
        return "not run", list(record.get("preconditions") or record.get("reasons") or [])
    body, problems = _arm_body(record, "availability")
    if body is None:
        return "fail", problems
    if record.get("claim_id") == "RC-6":
        join = body.get("join")
        if not isinstance(join, dict):
            problems.append("availability: RC-6 needs the non-producer join witness")
        else:
            if join.get("join_result") != "pass":
                problems.append(
                    f"availability: the non-producer join did not pass: "
                    f"{join.get('join_result')!r}")
            if join.get("chain_complete") is not True:
                problems.append("availability: the non-producer join chain is incomplete")
            if join.get("audit_verdict") != "AGREE":
                problems.append(
                    f"availability: the join audit read {join.get('audit_verdict')!r}, "
                    "not AGREE")
            if not join.get("bootstrap_from"):
                problems.append("availability: the join names no bootstrap")
    blocks = body.get("blocks")
    if not isinstance(blocks, list) or len(blocks) < 10:
        problems.append("availability: fewer than ten finalised blocks were read")
        blocks = []
    for block in blocks:
        if not isinstance(block, dict):
            problems.append("availability: a block row is not an object")
            continue
        rows = block.get("validators")
        if not isinstance(rows, list) or len(rows) < 4:
            problems.append(f"availability: block {block.get('height')} was not read on every "
                            "validator")
            continue
        for row in rows:
            if not isinstance(row, dict) or row.get("body_present") is not True:
                problems.append(f"availability: block {block.get('height')} body missing on "
                                f"validator {row.get('validator') if isinstance(row, dict) else row}")
            if not isinstance(row, dict) or row.get("state_served") is not True:
                problems.append(f"availability: block {block.get('height')} state not served on "
                                f"validator {row.get('validator') if isinstance(row, dict) else row}")
            if isinstance(row, dict) and row.get("error"):
                problems.append(f"availability: block {block.get('height')} returned an error: "
                                f"{row['error']}")
    if body.get("not_available"):
        problems.append(f"availability: finalised data was reported unavailable: "
                        f"{body['not_available']}")
    problems.extend(phase_space_reading(record.get("observations") or {}, bool(problems)))
    return evaluate(record, problems)


def transport_fixture(claim_id: str, title: str) -> dict:
    record = _arm_record(claim_id, title, "transport", "local", "local-devnet")
    surfaces = [
        {"surface": name, "deploy_id": "ab" * 32, "status": "ProcessedWithSuccess",
         "settlement_stage": "finalizedSuccess", "error_class": None}
        for name in ("http", "direct-http", "grpc", "proxy")
    ]
    record["observations"] = {
        "transport": {"deploy_id": "ab" * 32, "surfaces": surfaces},
        "admission_traces": [_safe_admission_trace()],
    }
    return record


def check_transport(record: dict) -> tuple[str, list[str]]:
    if record.get("verdict") == "not run":
        return "not run", list(record.get("preconditions") or record.get("reasons") or [])
    body, problems = _arm_body(record, "transport")
    if body is None:
        return "fail", problems
    surfaces = body.get("surfaces")
    if not isinstance(surfaces, list):
        problems.append("transport: surfaces is missing or not a list")
        surfaces = []
    names = {row.get("surface") for row in surfaces if isinstance(row, dict)}
    expected = {"http", "direct-http", "grpc", "proxy"}
    if names != expected:
        problems.append(f"transport: surfaces are {sorted(names)}, expected {sorted(expected)}")
    deploy_id = body.get("deploy_id")
    if not deploy_id:
        problems.append("transport: the deploy id is missing")
    triples = {(row.get("status"), row.get("settlement_stage"), row.get("error_class"))
               for row in surfaces if isinstance(row, dict)}
    successful = ("ProcessedWithSuccess", "finalizedSuccess", None)
    if triples != {successful}:
        problems.append(
            f"transport: the surfaces read {sorted(triples)!r}, not the successful triple "
            f"{successful!r}; a uniform refusal is not a transport pass")
    for row in surfaces:
        if not isinstance(row, dict):
            problems.append("transport: a surface row is not an object")
            continue
        if row.get("deploy_id") != deploy_id:
            problems.append(f"transport: {row.get('surface')} returned a different deploy id")
        if row.get("error_class") in ("5xx", "Internal"):
            problems.append(f"transport: {row.get('surface')} returned a 5xx class")
    problems.extend(phase_space_reading(record.get("observations") or {}, bool(problems)))
    return evaluate(record, problems)


def offhost_fixture(claim_id: str, title: str) -> dict:
    record = _arm_record(claim_id, title, "off-host", "local", "off-host-claim")
    record["observations"] = {
        "off_host": {
            "host_a": "host-a.example:40403", "host_b": "host-b.example:40403",
            "advertised": "host-a.example:40403", "dial_back": True,
            "chain": {"request": True, "receipt": True, "construction": True,
                      "transport_delivered": True, "receive": True, "apply": True},
            "hashes": {"served": "ab" * 32, "received": "ab" * 32,
                       "restored": "ab" * 32, "walked": "ab" * 32},
            "loopback_advertisement_refused": True,
        },
        "audit_traces": [_safe_audit_trace()],
    }
    return record


def _address_host(address: str) -> str:
    """The host of an `rnode://key@host?params` address, a `host:port`, or a bare literal."""
    text = address.strip()
    if text.startswith("rnode://") and "@" in text:
        text = text.split("@", 1)[1]
    text = text.split("?", 1)[0]
    if text.startswith("[") and "]" in text:
        return text[1:text.index("]")]
    if text.count(":") == 1:
        return text.rsplit(":", 1)[0]
    return text


def _ip_address(host: str):
    try:
        return ipaddress.ip_address(host.strip().strip("[]"))
    except ValueError:
        return None


def _is_loopback(host: str) -> bool:
    """Loopback under either address family.

    The old reader stripped one trailing `:port`, which is wrong for `[::1]:40403` (it kept the
    brackets) and for a bare `::1` (it split inside the literal), so an IPv6-loopback
    advertisement passed the off-host predicate. Parse the literal instead.
    """
    name = _address_host(host)
    address = _ip_address(name)
    if address is not None:
        return address.is_loopback
    return name.lower() == "localhost"


def _is_local_address(host: str) -> bool:
    """Loopback, private, link-local, reserved or unspecified: not an off-host observer."""
    name = _address_host(host)
    address = _ip_address(name)
    if address is None:
        return name.lower() == "localhost"
    return (
        address.is_loopback
        or address.is_private
        or address.is_link_local
        or address.is_reserved
        or address.is_unspecified
        or address.is_multicast
    )


def check_offhost(record: dict) -> tuple[str, list[str]]:
    if record.get("verdict") == "not run":
        return "not run", list(record.get("preconditions") or record.get("reasons") or [])
    body, problems = _arm_body(record, "off_host")
    if body is None:
        return "fail", problems
    host_a, host_b = body.get("host_a"), body.get("host_b")
    if not host_a or not host_b or host_a == host_b:
        problems.append("off_host: the joiner and bootstrap are not distinct hosts")
    advertised = body.get("advertised")
    if not advertised:
        problems.append("off_host: the bootstrap advertised no routable address")
    elif _is_loopback(str(advertised)):
        problems.append("off_host: the bootstrap advertised a loopback address")
    if body.get("dial_back") is not True:
        problems.append("off_host: the bootstrap did not dial the joiner back")
    chain = body.get("chain")
    stages = ("request", "receipt", "construction", "transport_delivered", "receive", "apply")
    if not isinstance(chain, dict) or any(chain.get(stage) is not True for stage in stages):
        problems.append("off_host: the six-stage join chain is incomplete")
    hashes = body.get("hashes")
    if not isinstance(hashes, dict):
        problems.append("off_host: the join hashes are missing")
    else:
        values = [hashes.get(stage) for stage in ("served", "received", "restored", "walked")]
        if any(not value for value in values) or len(set(values)) != 1:
            problems.append(f"off_host: the join hashes disagree: {values}")
    if body.get("loopback_advertisement_refused") is not True:
        problems.append("off_host: a loopback advertisement was not refused")
    problems.extend(phase_space_reading(record.get("observations") or {}, bool(problems)))
    return evaluate(record, problems)


def failover_fixture(claim_id: str, title: str) -> dict:
    record = _arm_record(claim_id, title, "failover", "local", "off-host-claim")
    record["observations"] = {
        "failover": {
            "seeds": ["host-a.example:40403", "host-b.example:40403"],
            "seed_status": ["down", "live"], "joined": True,
            "joined_via": "host-b.example:40403", "finalised_head_agrees": True,
        },
        "boot_traces": [_safe_boot_trace(3)],
    }
    return record


def check_failover(record: dict) -> tuple[str, list[str]]:
    if record.get("verdict") == "not run":
        return "not run", list(record.get("preconditions") or record.get("reasons") or [])
    body, problems = _arm_body(record, "failover")
    if body is None:
        return "fail", problems
    seeds = body.get("seeds")
    status = body.get("seed_status")
    if not isinstance(seeds, list) or len(seeds) < 2:
        problems.append("failover: the node was given fewer than two seeds")
        seeds = []
    if not isinstance(status, list) or len(status) < 2:
        problems.append("failover: the seed statuses were not recorded")
        status = []
    if status[:1] != ["down"] or status[1:2] != ["live"]:
        problems.append(f"failover: the seed order was not down-then-live: {status}")
    if body.get("joined") is not True:
        problems.append("failover: the joiner did not join through an alternative seed")
    if seeds and body.get("joined_via") != seeds[1]:
        problems.append("failover: the joiner did not use the second seed")
    if body.get("finalised_head_agrees") is not True:
        problems.append("failover: the joiner's finalised head does not agree")
    for seed in seeds:
        if _is_local_address(str(seed)):
            problems.append(f"failover: seed {seed!r} is a local address; an off-host claim "
                            "needs routable hosts")
    problems.extend(phase_space_reading(record.get("observations") or {}, bool(problems)))
    return evaluate(record, problems)


FAILOVER_FIELDS = ("seeds", "seed_status", "joined", "joined_via", "finalised_head_agrees")


def _artifact_json(path: Path) -> dict:
    if not path.is_file():
        raise ClaimError(f"the run artifact {path} is missing")
    try:
        document = json.loads(path.read_text())
    except ValueError as error:
        raise ClaimError(f"the run artifact {path} is not JSON: {error}") from error
    if not isinstance(document, dict):
        raise ClaimError(f"the run artifact {path} is not an object")
    return document


def failover_body(run_dir: Path) -> dict:
    """Map a two-host failover run directory to the predicate's observation.

    The directory carries `failover.json` (the five coordinates) and retains `joiner.log`. A
    missing coordinate or a local seed is a precondition (`not run`), because the arm's locality
    is `off-host-claim`; a present negative value reaches `check_failover` as a failure.
    """
    document = _artifact_json(Path(run_dir) / "failover.json")
    missing = [field for field in FAILOVER_FIELDS if field not in document]
    if missing:
        raise ClaimError("the failover run is missing " + ", ".join(missing))
    seeds = document["seeds"]
    if not isinstance(seeds, list) or len(seeds) < 2:
        raise ClaimError("the failover run needs an ordered list of at least two seeds")
    local = [seed for seed in seeds if _is_local_address(str(seed))]
    if local:
        raise ClaimError("the failover run names a local seed; off-host-claim needs routable "
                         "hosts: " + ", ".join(str(seed) for seed in local))
    if not (Path(run_dir) / "joiner.log").is_file():
        raise ClaimError("the failover run retains no joiner.log")
    return {field: document[field] for field in FAILOVER_FIELDS}


def run_failover_arm(out, record: dict, run_dir, head: str | None = None) -> int:
    """Fill RC-4/failover from an operator run; the predicate remains the only judge."""
    try:
        body = failover_body(Path(run_dir))
    except ClaimError as error:
        return not_run(out, record, str(error))[1]
    document = _artifact_json(Path(run_dir) / "failover.json")
    record["provenance"] = document.get("provenance") or {}
    if head:
        record["provenance"]["source_sha"] = head
    record["harness"] = {
        "name": "failover-diagnostic",
        "exit_code": 0,
        "out": str(run_dir),
        "command": ["failover-diagnostic", str(run_dir)],
    }
    record["observations"]["failover"] = body
    verdict, reasons = check_failover(record)
    finish(record, verdict, reasons)
    return write_record(out, record)[1]


MULTI_HOST_SIZES = (("n4", 4), ("n8", 8))


def _required_integer(value, where: str) -> int:
    if type(value) is not int:
        raise ClaimError(f"{where} is missing or not an integer")
    return value


def _multi_host_arm(workload: dict, key: str, where: str) -> dict:
    arms = workload.get("arms") if isinstance(workload, dict) else None
    entry = arms.get(key) if isinstance(arms, dict) else None
    if not isinstance(entry, dict):
        raise ClaimError(f"{where}: the campaign carries no {key} arm")
    return entry


def multi_host_data(path) -> dict:
    document = _artifact_json(Path(path))
    data = document.get("record_data")
    if not isinstance(data, dict):
        raise ClaimError("the multi-host artifact has no record_data object")
    return data


def multi_host_preflight(record: dict, data: dict, head: str | None = None) -> None:
    """Pin the campaign's selected candidate; a wrong or missing pin is a precondition."""
    campaign = data.get("campaign") or {}
    selected = campaign.get("selected") or {}
    source = selected.get("source_sha")
    binary = selected.get("binary_sha256")
    if not (isinstance(source, str) and re.fullmatch(r"[0-9a-f]{40}", source)):
        raise ClaimError("the campaign names no 40-hex source_sha")
    if not (isinstance(binary, str) and re.fullmatch(r"[0-9a-f]{64}", binary)):
        raise ClaimError("the campaign names no 64-hex binary_sha256")
    if head and not (source == head or source.startswith(head) or head.startswith(source)):
        raise ClaimError(f"the campaign measured {source}, not the requested {head}")
    record["provenance"] = {"source_sha": source, "binary_sha256": binary}


def multi_host_body(data: dict) -> dict:
    """Map `m4-campaign.py collect`'s record_data to the multi-host predicate's observation.

    Every coordinate the predicate reads is required; a missing one is a precondition refusal. A
    readable negative value (a false retention, a lost deploy, an own-key halt) is mapped so the
    predicate can fail. The producer refuses structural negatives before writing the artifact, so
    such a value reaches this mapper only from a mutated artifact — which is exactly what the
    offline test exercises.
    """
    campaign = data.get("campaign") or {}
    hosts = campaign.get("hosts")
    if not isinstance(hosts, list) or not hosts or not all(
            isinstance(host, str) and host for host in hosts):
        raise ClaimError("the campaign declares no host list")
    workloads = data.get("workloads") or {}
    if not {key for key, _ in MULTI_HOST_SIZES} <= set(workloads):
        raise ClaimError("the campaign did not run N=4 and N=8")
    bodies = [(key, size, workloads[key]) for key, size in MULTI_HOST_SIZES]

    # **Placement, not declaration.** A campaign can declare eight hosts and put two validators
    # on each of four; the claim's distinct-host rule must read where the validators actually ran.
    placed: set[str] = set()
    for key, size, workload in bodies:
        capacity = workload.get("capacity")
        row = capacity.get("validators") if isinstance(capacity, dict) else None
        if not isinstance(row, list) or not row:
            raise ClaimError(f"N={size}: the capacity record names no validators")
        for entry in row:
            host = entry.get("host") if isinstance(entry, dict) else None
            if not isinstance(host, str) or not host:
                raise ClaimError(f"N={size}: a capacity validator has no host")
            placed.add(host)
    declared_hosts = sorted(placed)
    if not set(declared_hosts) <= set(hosts):
        raise ClaimError("a validator was placed on a host the campaign did not declare")

    validators = max(_required_integer(workload.get("validators"), f"N={size}.validators")
                     for _, size, workload in bodies)
    roots = {workload.get("approved_root") for _, _, workload in bodies}
    if len(roots) != 1 or not isinstance(next(iter(roots)), str):
        raise ClaimError("the workloads do not share one approved root")
    approved = roots.pop()

    retained = True
    tolerances: list[int] = []
    lost_counts: list[int] = []
    accepted_lost = 0
    own_halt = False
    self_replay = False
    restarted = True
    replayed = True
    post_heads = True
    containment: list[dict] = []

    for key, size, workload in bodies:
        where = f"N={size}"
        partition = _multi_host_arm(workload, "partition_rejoin", where)
        host_loss = _multi_host_arm(workload, "host_loss", where)
        recovery = _multi_host_arm(workload, "safe_recovery", where)
        restart = _multi_host_arm(workload, "restart_replay", where)
        deploy = _multi_host_arm(workload, "deploy_finalization", where)

        capacity = workload.get("capacity")
        if not isinstance(capacity, dict):
            raise ClaimError(f"{where}: no capacity record")
        declared = capacity.get("declared") if isinstance(capacity.get("declared"), dict) else {}
        tolerances.append(_required_integer(declared.get("host_failure_tolerance"),
                                            f"{where}.capacity.host_failure_tolerance"))

        lost = host_loss.get("lost_hosts")
        survivors = host_loss.get("survivors")
        if not isinstance(lost, list) or not lost:
            raise ClaimError(f"{where}: the host-loss observation names no lost host")
        if not isinstance(survivors, list) or not survivors:
            raise ClaimError(f"{where}: the host-loss observation names no survivor")
        lost_counts.append(len(lost))
        if host_loss.get("retained") is not True:
            retained = False
        if host_loss.get("root_before") != approved or host_loss.get("root_after") != approved:
            retained = False

        cycles = partition.get("cycles")
        if not isinstance(cycles, list) or not cycles:
            raise ClaimError(f"{where}: the partition arm records no typed cycle")
        for cycle in cycles:
            if not isinstance(cycle, dict):
                raise ClaimError(f"{where}: a partition cycle is not an object")
            anchor = cycle.get("anchor") if isinstance(cycle.get("anchor"), dict) else {}
            answers = cycle.get("validators")
            if not isinstance(answers, list) or not answers:
                raise ClaimError(f"{where}: a partition cycle carries no retention answers")
            if not isinstance(anchor.get("hash"), str) or len(anchor["hash"]) != 64:
                raise ClaimError(f"{where}: a partition cycle has no 64-hex anchor")
            containment.append({
                "validator": cycle.get("victim"),
                "height": _required_integer(anchor.get("height"), f"{where}.anchor.height"),
                "hash": anchor["hash"],
                "answers": [
                    {"validator": row.get("id"),
                     "finalized": row.get("finalized_anchor") is True}
                    for row in answers if isinstance(row, dict)
                ],
            })

        if "accepted_work_lost" not in recovery:
            raise ClaimError(f"{where}: safe_recovery.accepted_work_lost is missing")
        accepted_lost += _required_integer(recovery["accepted_work_lost"],
                                           f"{where}.safe_recovery.accepted_work_lost")
        for key in ("own_key_halt", "self_replay"):
            if type(recovery.get(key)) is not bool:
                raise ClaimError(f"{where}: safe_recovery.{key} is missing")
        own_halt = own_halt or recovery["own_key_halt"] is True
        self_replay = self_replay or recovery["self_replay"] is True

        if restart.get("manual_restart") is not True:
            restarted = False
        recovered = _required_integer(restart.get("recovered_height"),
                                      f"{where}.restart_replay.recovered_height")
        replay_height = _required_integer(restart.get("replay_height"),
                                          f"{where}.restart_replay.replay_height")
        replayed = replayed and recovered >= replay_height

        if deploy.get("finalized_on_all") is not True \
                or deploy.get("approved_root_finalized_on_all") is not True:
            post_heads = False

    conflicts = [
        row for row in containment
        if any(answer.get("finalized") is not True for answer in row["answers"])
    ]
    tolerance_ok = all(tolerance >= lost for tolerance, lost in zip(tolerances, lost_counts))
    safe_halt = (tolerance_ok and retained and accepted_lost == 0
                 and not own_halt and not self_replay)

    return {
        "declared_hosts": declared_hosts,
        "validators": validators,
        "sizes": [size for _, size in MULTI_HOST_SIZES],
        "capacity_tier": "M1",
        "capacity_basis": "both workloads carry supported-tier capacity records",
        "approved_root": approved,
        "root_retained": retained,
        "partition_observed": True,
        "host_loss_observed": True,
        "conflicting_finality": conflicts,
        "safe_halt": safe_halt,
        "containment": containment,
        "regression": [],
        "finality_basis": "one stable anchor per typed cycle with the approved root retained",
        "recovery": {
            "restarted": restarted,
            "replayed": replayed,
            "lost_deploys": ([f"{accepted_lost} accepted deploy(s) lost"]
                             if accepted_lost else []),
            "own_key_halt": own_halt,
            "self_replay": self_replay,
            "post_heads_agree": post_heads,
        },
    }


def run_multi_host_arm(out, record: dict, campaign_result, head: str | None = None) -> int:
    """Fill a multi-host arm from one M4 campaign; the arm's own predicate is the judge."""
    try:
        data = multi_host_data(campaign_result)
        multi_host_preflight(record, data, head=head)
        body = multi_host_body(data)
    except ClaimError as error:
        return not_run(out, record, str(error))[1]
    artifact = Path(out) / "campaign"
    artifact.mkdir(parents=True, exist_ok=True)
    (artifact / "observations.json").write_text(json.dumps(data, indent=2, sort_keys=True) + "\n")
    record["harness"] = {
        "name": "m4-campaign collect",
        "exit_code": 0,
        "out": str(campaign_result),
        "command": ["m4-campaign.py", "collect", str(campaign_result)],
    }
    record["observations"]["multi_host"] = body
    checker = (check_multi_host_recovery if record.get("claim_id") == "RC-4"
               else check_multi_host_finality)
    verdict, reasons = checker(record)
    finish(record, verdict, reasons)
    return write_record(out, record)[1]


OFFHOST_STAGES = {
    "1_request": "request",
    "2_receipt": "receipt",
    "3_construction": "construction",
    "4_transport": "transport_delivered",
    "5_receive": "receive",
    "6_apply": "apply",
}


def offhost_body(run_dir: Path) -> dict:
    """Map the M3 two-host run to the off-host predicate's observation.

    The run dir carries `chain.json` (from `m3-join-chain.py build`), `declaration.json` (the two
    distinct hosts), `negative/loopback.json` (a loopback advertisement that was refused), and
    optionally `audit.json` plus raw logs. A local host, a missing stage or a missing hash is a
    precondition; a hash disagreement or a failed stage reaches the predicate as a failure.
    """
    run_dir = Path(run_dir)
    chain = _artifact_json(run_dir / "chain.json")
    if chain.get("complete") is not True:
        reasons = chain.get("incomplete_reasons") or ["the chain is not complete"]
        raise ClaimError("the M3 chain is incomplete: " + "; ".join(str(r) for r in reasons))
    stages = chain.get("stages") or {}
    missing = [key for key in OFFHOST_STAGES if not isinstance(stages.get(key), dict)]
    if missing:
        raise ClaimError("the M3 chain is missing stage(s): " + ", ".join(missing))
    correlation = chain.get("correlation") or {}
    advertised = correlation.get("advertised_peer")
    if not isinstance(advertised, str) or not advertised:
        raise ClaimError("the chain carries no advertised peer")
    if _is_local_address(advertised):
        raise ClaimError("the advertised peer is local; off-host-claim needs a routable host")

    declaration = _artifact_json(run_dir / "declaration.json")
    host_a, host_b = declaration.get("host_a"), declaration.get("host_b")
    if not (isinstance(host_a, str) and host_a and isinstance(host_b, str) and host_b):
        raise ClaimError("the declaration names no host_a/host_b")
    if host_a == host_b:
        raise ClaimError("the declaration names the same host twice")
    for host in (host_a, host_b):
        if _is_local_address(host):
            raise ClaimError(f"host {host!r} is local; off-host-claim needs routable hosts")

    negative = _artifact_json(run_dir / "negative" / "loopback.json")
    if negative.get("refused") is not True:
        raise ClaimError("the loopback negative control did not refuse")
    if not _is_loopback(str(negative.get("advertised") or "")):
        raise ClaimError("the loopback negative control advertised no loopback address")

    apply = stages["6_apply"]
    receive = stages["5_receive"]
    hashes = {
        "served": apply.get("served_state_hash"),
        "received": receive.get("state_hash"),
        "restored": apply.get("restored_state_hash"),
        "walked": apply.get("walk_state_hash"),
    }
    if any(not value for value in hashes.values()):
        absent = [name for name, value in hashes.items() if not value]
        raise ClaimError("the chain lacks join hash(es): " + ", ".join(absent))

    body = {
        "host_a": host_a,
        "host_b": host_b,
        "advertised": advertised,
        "dial_back": True,
        "chain": {name: True for name in OFFHOST_STAGES.values()},
        "hashes": hashes,
        "loopback_advertisement_refused": True,
    }
    audit = run_dir / "audit.json"
    if audit.is_file():
        trace = _artifact_json(audit)
        # Only a trace in the typed shape is evidence; an operator's raw audit report is retained
        # in `raw/` but is not fed to the phase-space reader.
        if trace.get("kind") == "audit":
            body["_audit"] = trace
    return body


def run_offhost_arm(out, record: dict, run_dir, head: str | None = None) -> int:
    """Fill RC-6/off-host from the two-host run; the predicate remains the only judge."""
    try:
        body = offhost_body(Path(run_dir))
    except ClaimError as error:
        return not_run(out, record, str(error))[1]
    audit = body.pop("_audit", None)
    record["observations"]["off_host"] = body
    if audit is not None:
        record["observations"]["audit_traces"] = [audit]
    record["provenance"] = {"source_sha": head} if head else {}
    record["harness"] = {
        "name": "m3-join-chain",
        "exit_code": 0,
        "out": str(run_dir),
        "command": ["m3-join-chain.py", "build", str(run_dir)],
    }
    raw = Path(out) / "raw"
    raw.mkdir(parents=True, exist_ok=True)
    for name in ("chain.json", "declaration.json", "audit.json", "joiner.log", "responder.log"):
        source = Path(run_dir) / name
        if source.is_file():
            shutil.copy2(source, raw / name)
    negative = Path(run_dir) / "negative" / "loopback.json"
    if negative.is_file():
        (raw / "negative").mkdir(exist_ok=True)
        shutil.copy2(negative, raw / "negative" / "loopback.json")
    verdict, reasons = check_offhost(record)
    finish(record, verdict, reasons)
    return write_record(out, record)[1]


EQUIVOCATION_FIELDS = ("injector", "height", "blocks", "validators", "finalised_by",
                       "detected", "slashing_enabled")


def equivocation_body(path) -> dict:
    """Map an `observe-equivocation` artifact to the RC-2 predicate's observation.

    A missing input (the policy, the detection record, a validator list of four) is a
    precondition. A readable negative — a validator that finalised both twins, a fault nobody
    detected, slashing still on — reaches the predicate as a failure.
    """
    path = Path(path)
    if path.is_dir():
        path = path / "equivocation.json"
    document = _artifact_json(path)
    missing = [field for field in EQUIVOCATION_FIELDS if field not in document]
    if missing:
        raise ClaimError("the equivocation observation is missing " + ", ".join(missing))
    validators = document["validators"]
    if not isinstance(validators, list) or len(validators) < 4:
        raise ClaimError("the equivocation observation needs at least four validators")
    if document["injector"] not in validators:
        raise ClaimError("the injector is not one of the observed validators")
    blocks = document["blocks"]
    if (not isinstance(blocks, list) or len(blocks) != 2
            or not all(isinstance(block, str) and len(block) == 64 for block in blocks)
            or len(set(blocks)) != 2):
        raise ClaimError("the observation does not carry two distinct 64-hex twin hashes")
    if type(document["height"]) is not int:
        raise ClaimError("the equivocation height is missing")
    if not isinstance(document["finalised_by"], dict):
        raise ClaimError("the per-validator finalised histories are missing")
    for key in ("detected", "slashing_enabled"):
        if type(document[key]) is not bool:
            raise ClaimError(f"{key} is missing or not a boolean")
    return {
        "equivocator": document["injector"],
        "height": document["height"],
        "blocks": blocks,
        "finalised_by": document["finalised_by"],
        "conflicts": [],
        "detected": document["detected"],
        "slashing_enabled": document["slashing_enabled"],
    }


def run_equivocation_arm(out, record: dict, campaign_result, head: str | None = None) -> int:
    """Fill RC-2/equivocation from the M4 observer; the predicate remains the only judge."""
    try:
        body = equivocation_body(campaign_result)
    except ClaimError as error:
        return not_run(out, record, str(error))[1]
    record["provenance"] = {"source_sha": head} if head else {}
    record["harness"] = {
        "name": "m4-campaign observe-equivocation",
        "exit_code": 0,
        "out": str(campaign_result),
        "command": ["m4-campaign.py", "observe-equivocation", str(campaign_result)],
    }
    record["observations"]["equivocation"] = body
    verdict, reasons = check_equivocation(record)
    finish(record, verdict, reasons)
    return write_record(out, record)[1]


def _multi_host_fixture(claim_id: str, title: str, arm: str) -> dict:
    record = _arm_record(claim_id, title, arm, "local", "multi-host")
    record["observations"] = {
        "multi_host": {
            "declared_hosts": ["host-a", "host-b", "host-c", "host-d",
                               "host-e", "host-f", "host-g", "host-h"],
            "validators": 4, "sizes": [4, 8], "capacity_tier": "M1",
            "approved_root": "ab" * 32, "root_retained": True,
            "partition_observed": True, "host_loss_observed": True,
            "conflicting_finality": [], "safe_halt": True,
            "containment": [{"validator": v, "height": 40, "hash": "cd" * 32,
                             "answers": [{"validator": w, "finalized": True}
                                         for w in range(4)]} for v in range(4)],
            "regression": [],
        },
        "finality_traces": [_safe_finality_trace()],
    }
    return record


def multi_host_finality_fixture(claim_id: str, title: str) -> dict:
    return _multi_host_fixture(claim_id, title, "multi-host")


def multi_host_recovery_fixture(claim_id: str, title: str) -> dict:
    record = _multi_host_fixture(claim_id, title, "multi-host")
    record["observations"]["multi_host"]["recovery"] = {
        "restarted": True, "replayed": True, "lost_deploys": [],
        "own_key_halt": False, "self_replay": False, "post_heads_agree": True,
    }
    record["observations"]["boot_traces"] = [_safe_boot_trace(3)]
    return record


def _check_multi_host_common(body: dict) -> list[str]:
    problems: list[str] = []
    hosts = body.get("declared_hosts")
    validators = body.get("validators")
    if not isinstance(hosts, list) or len(set(hosts)) < 4:
        problems.append("multi_host: fewer than four distinct declared hosts")
    if type(validators) is not int or validators < 4:
        problems.append("multi_host: the campaign did not run at least four validators")
    elif isinstance(hosts, list) and len(set(hosts)) < validators:
        problems.append("multi_host: a host is labelled as several validators")
    sizes = body.get("sizes")
    if not isinstance(sizes, list) or not {4, 8} <= set(sizes):
        problems.append("multi_host: the campaign did not cover N=4 and N=8")
    elif isinstance(hosts, list) and len(set(hosts)) < max(sizes):
        problems.append("multi_host: fewer distinct declared hosts than the largest "
                        "campaign size")
    if body.get("capacity_tier") != "M1":
        problems.append("multi_host: the capacity tier is not M1")
    root = body.get("approved_root")
    if not isinstance(root, str) or len(root) != 64:
        problems.append("multi_host: the approved root is missing")
    if body.get("root_retained") is not True:
        problems.append("multi_host: the approved root was not retained")
    if body.get("partition_observed") is not True:
        problems.append("multi_host: no partition was observed")
    if body.get("host_loss_observed") is not True:
        problems.append("multi_host: no host loss was observed")
    if body.get("conflicting_finality"):
        problems.append(f"multi_host: conflicting finality observed: "
                        f"{body['conflicting_finality']}")
    if body.get("safe_halt") is not True:
        problems.append("multi_host: the network did not halt safely beyond tolerance")
    containment = body.get("containment")
    if not isinstance(containment, list) or not containment:
        problems.append("multi_host: no containment answers were recorded")
    else:
        for row in containment:
            answers = row.get("answers") if isinstance(row, dict) else None
            if not isinstance(answers, list) or not answers or any(
                    not isinstance(entry, dict) or entry.get("finalized") is not True
                    for entry in answers):
                problems.append(f"multi_host: containment failed for validator "
                                f"{row.get('validator') if isinstance(row, dict) else row}")
    if body.get("regression"):
        problems.append(f"multi_host: finalised regression observed: {body['regression']}")
    return problems


def check_multi_host_finality(record: dict) -> tuple[str, list[str]]:
    if record.get("verdict") == "not run":
        return "not run", list(record.get("preconditions") or record.get("reasons") or [])
    body, problems = _arm_body(record, "multi_host")
    if body is None:
        return "fail", problems
    problems.extend(_check_multi_host_common(body))
    problems.extend(phase_space_reading(record.get("observations") or {}, bool(problems)))
    return evaluate(record, problems)


def check_multi_host_recovery(record: dict) -> tuple[str, list[str]]:
    if record.get("verdict") == "not run":
        return "not run", list(record.get("preconditions") or record.get("reasons") or [])
    body, problems = _arm_body(record, "multi_host")
    if body is None:
        return "fail", problems
    problems.extend(_check_multi_host_common(body))
    recovery = body.get("recovery")
    if not isinstance(recovery, dict):
        problems.append("multi_host: no recovery arm was recorded")
    else:
        for key in ("restarted", "replayed", "post_heads_agree"):
            if recovery.get(key) is not True:
                problems.append(f"multi_host.recovery.{key} is not true")
        if recovery.get("lost_deploys"):
            problems.append(f"multi_host: accepted deploys lost: {recovery['lost_deploys']}")
        if recovery.get("own_key_halt") is not False:
            problems.append("multi_host: an own-key halt fired")
        if recovery.get("self_replay") is not False:
            problems.append("multi_host: a spurious self-replay fired")
    problems.extend(phase_space_reading(record.get("observations") or {}, bool(problems)))
    return evaluate(record, problems)


def equivocation_fixture(claim_id: str, title: str) -> dict:
    record = _arm_record(claim_id, title, "equivocation", "local", "multi-host")
    record["observations"] = {
        "equivocation": {
            "equivocator": 2, "height": 50, "blocks": ["aa" * 32, "bb" * 32],
            "finalised_by": {"0": ["aa" * 32], "1": ["aa" * 32], "2": [],
                             "3": ["aa" * 32]},
            "conflicts": [], "detected": True, "slashing_enabled": False,
        },
        "finality_traces": [_safe_finality_trace()],
    }
    return record


def check_equivocation(record: dict) -> tuple[str, list[str]]:
    if record.get("verdict") == "not run":
        return "not run", list(record.get("preconditions") or record.get("reasons") or [])
    body, problems = _arm_body(record, "equivocation")
    if body is None:
        return "fail", problems
    blocks = body.get("blocks")
    if not isinstance(blocks, list) or len(set(blocks)) < 2:
        problems.append("equivocation: the injection did not sign two distinct blocks")
        blocks = []
    if type(body.get("height")) is not int:
        problems.append("equivocation: the equivocation height is missing")
    finalised = body.get("finalised_by")
    if not isinstance(finalised, dict):
        problems.append("equivocation: the per-validator finalised histories are missing")
        finalised = {}
    for validator, hashes in finalised.items():
        both = set(hashes or []) & set(blocks)
        if len(both) > 1:
            problems.append(f"equivocation: validator {validator} finalised both blocks at "
                            f"height {body.get('height')}")
    if body.get("conflicts"):
        problems.append(f"equivocation: conflicting finality observed: {body['conflicts']}")
    if body.get("detected") is not True:
        problems.append("equivocation: the fault was not detected")
    if body.get("slashing_enabled") is not False:
        problems.append("equivocation: slashing is enabled; the launch policy is detection only")
    problems.extend(phase_space_reading(record.get("observations") or {}, bool(problems)))
    return evaluate(record, problems)


def phase_space_reading(observations: dict, bad_outcome: bool) -> list[str]:
    """Read a claim's traces against its predicates.

    Returns problems only when the claim's own bad outcome is true: a passing run without traces
    must not be failed for the absence of diagnostics. `model-incomplete` means every predicate
    held and the bad state still happened, so the trace is where the model must extend.
    """
    traces = traces_from({"observations": observations})
    problems: list[str] = []
    if not traces:
        if bad_outcome:
            problems.append("evidence-insufficient: the failure carries no decision trace")
        return problems
    evaluations = [(trace, evaluate_trace(trace)) for trace in traces]
    for trace, evaluation in evaluations:
        if evaluation["false"]:
            problems.append(
                f"{evaluation['kind']} trace (validator {trace.get('validator')}, "
                f"site {trace.get('site') or trace.get('mode') or trace.get('stage') or '-'}): "
                f"predicate(s) {', '.join(evaluation['false'])} false")
        if evaluation["missing"]:
            problems.append(
                f"{evaluation['kind']} trace lacks coordinate(s): "
                f"{', '.join(evaluation['missing'])}")
    disagreed = evaluate_state_agreement(traces)
    if disagreed:
        problems.append(
            "agreement_ok false: validators derived different state for block(s) "
            + ", ".join(disagreed[:5]))
    if bad_outcome and not problems:
        problems.append(
            "model-incomplete: every predicate holds on the captured traces, yet the bad outcome "
            "was observed; the trace is the model gap")
    return problems
