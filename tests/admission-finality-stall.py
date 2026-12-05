#!/usr/bin/env python3
"""Admission vs finality: a four-validator campaign at <= 2/3 live bonded stake (#487).

This is a **disposable Docker devnet** arm. It does not authorise a public-net deployment, does not
rewrite a live store, and changes no consensus parameter.

It expects a running devnet (start it with `tools/devnet.sh up --validators 4
--stakes 100,100,50,50 --fresh --no-autopropose --no-propose-on-deploy`) and proves:

* a deploy is `pooled` before a proposal and `includedUnfinalized`/`finalityUnknown` after one, never
  `finalizedSuccess` while finality is frozen;
* with 200 of 300 bonded stake live (exactly 2/3, not a strict supermajority) the height advances
  while the finalized height does not, `/health` still says ready and acceptsDeploys, and the
  per-deploy settlement never claims settlement;
* restoring the two stopped validators finalizes the same deploy without resubmission, and no
  accepted deploy is left unsettled;
* a partitioned validator answers `availability: "unknown"` and never a false settlement.

The predicates live in `admission_finality_stall_controls.py` so they are testable offline; this
script only collects and feeds them.
"""
from __future__ import annotations

import argparse
import importlib.util
import json
import os
import re
import subprocess
import time
import traceback
import urllib.error
import urllib.request
import uuid
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def _load(name: str, path: Path):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


drill = _load("acceptance_drill", ROOT / "tools/consensus-acceptance-drill.py")
controls = _load("finality_controls", ROOT / "tests/admission_finality_stall_controls.py")
fuzz = drill.fuzz

PREFIX = os.environ.get("DEVNET_PREFIX", "admissionstall")
NETWORK = os.environ.get("DEVNET_NETWORK", PREFIX)
HTTP_BASE = int(os.environ.get("DEVNET_HTTP_BASE", "40403"))
ADMIN_BASE = int(os.environ.get("DEVNET_ADMIN_BASE", "40405"))
IMAGE = os.environ.get("RNODE_IMAGE", "rnode:local")


def node_name(i: int) -> str:
    return f"{PREFIX}-bootstrap" if i == 0 else f"{PREFIX}-validator-{i}"


def port(i: int, admin: bool = False) -> int:
    return (ADMIN_BASE if admin else HTTP_BASE) + i * 1000


def http_json(url: str, method: str = "GET", body: dict | None = None, timeout: int = 10):
    data = json.dumps(body).encode() if body is not None else None
    headers = {"Content-Type": "application/json"} if data is not None else {}
    request = urllib.request.Request(url, data=data, headers=headers, method=method)
    with urllib.request.urlopen(request, timeout=timeout) as response:
        raw = response.read().decode()
        return response.status, (json.loads(raw) if raw.strip() else None)


def http_allow_error(url: str, timeout: int = 10) -> tuple[int, dict | None]:
    """A 503 is an answer, not an exception: the finality route uses it for 'unknown'."""
    try:
        return http_json(url, timeout=timeout)
    except urllib.error.HTTPError as error:
        raw = error.read().decode()
        try:
            return error.code, (json.loads(raw) if raw.strip() else None)
        except ValueError:
            return error.code, None


def get(i: int, path: str):
    _, body = http_json(f"http://127.0.0.1:{port(i)}{path}")
    return body


def container_json(name: str, path: str, *, port_num: int = 40403, method: str = "GET",
                   body: dict | None = None,
                   timeout: int = 10) -> tuple[int, dict | None]:
    """Talk to a node through its own container loopback.

    A partitioned victim is isolated from its peers, not from itself: `docker network disconnect`
    removes the published host route, so the container's loopback is the only witness and the only
    place a deploy can be submitted and proposed on the cut-off node.
    """
    args = ["curl", "-sS", "-w", "\n%{http_code}", "-X", method]
    if body is not None:
        args += ["-H", "Content-Type: application/json", "-d", json.dumps(body)]
    args.append(f"http://127.0.0.1:{port_num}{path}")
    result = subprocess.run(
        ["docker", "exec", name, *args],
        text=True,
        capture_output=True,
        timeout=timeout,
    )
    raw, _, code = result.stdout.rpartition("\n")
    return int(code or 0), (json.loads(raw) if raw.strip() else None)


def container_get_allow_error(name: str, path: str, timeout: int = 10) -> tuple[int, dict | None]:
    """Read a node's own API through its container loopback.

    Returns the status code as well, because `/api/v1/finality-observation` answers 503 for
    unknown.
    """
    return container_json(name, path, timeout=timeout)


def container_status(i: int) -> dict:
    """The node's own status, readable while it is partitioned from its peers."""
    _, body = container_json(node_name(i), "/api/v1/status")
    return body if isinstance(body, dict) else {}


def health(i: int) -> dict:
    return get(i, "/health")


def status(i: int) -> dict:
    return get(i, "/api/v1/status")


def docker(*args: str, timeout: int = 90) -> subprocess.CompletedProcess:
    return subprocess.run(["docker", *args], text=True, capture_output=True, timeout=timeout)


def record(path: Path, **event) -> None:
    event.setdefault("utc", time.time())
    with path.open("a") as handle:
        handle.write(json.dumps(event) + "\n")


def finalized_height(i: int, *, container: bool = False) -> int:
    if container:
        _, body = container_get_allow_error(node_name(i), "/api/last-finalized-block")
        if not isinstance(body, dict):
            raise RuntimeError(f"node {i} has no container-local finalised block: {body!r}")
        return int(body["blockInfo"]["blockNumber"])
    body = get(i, "/api/last-finalized-block")
    return int(body["blockInfo"]["blockNumber"])


def observed_height(i: int) -> int | None:
    value = health(i).get("maxObservedHeight")
    return None if value is None else int(value)


def operator_status(i: int) -> dict:
    """The operator half: whether the persisted stall counters are the shard's history."""
    try:
        _, body = http_json(f"http://127.0.0.1:{port(i, admin=True)}/api/v1/status/operator")
    except Exception:  # noqa: BLE001 - a stopped node has no reading; the caller records it
        return {}
    return body if isinstance(body, dict) else {}


def stall_surface(i: int) -> dict:
    """The episode surface: stalled now, the persisted count, and whether it is the shard's."""
    body = health(i)
    operator = operator_status(i)
    return {
        "stalled": body.get("finalityStalled"),
        "episodes": body.get("finalityStallEpisodes"),
        "durable": operator.get("finalityCountersDurable"),
    }


def settlement(deploy_id: str, node: int = 0) -> dict:
    return get(node, f"/api/v1/deploy-settlement/{deploy_id}")


def deploy_status(deploy_id: str, node: int = 0, *, container: bool = False) -> dict:
    if container:
        _, body = container_json(node_name(node), f"/api/v1/deploy-status/{deploy_id}")
        return body if isinstance(body, dict) else {}
    return get(node, f"/api/v1/deploy-status/{deploy_id}")


def deploy_on(i: int, term: str, *, container: bool = False) -> str:
    """Submit a signed deploy through validator `i`'s own CLI; return its deploy id.

    `container=True` reads the node's status from its loopback, so it works after the node has
    been cut off from the host route.
    """
    node = node_name(i)
    current = container_status(i) if container else status(i)
    path = f"/tmp/admission-finality-{uuid.uuid4().hex}.rho"
    write = subprocess.run(
        ["docker", "exec", "-i", node, "sh", "-c", f"cat > {path}"],
        input=term,
        text=True,
        capture_output=True,
        timeout=10,
    )
    if write.returncode:
        raise RuntimeError(f"deploy file write failed on node {i}: {write.stderr}")
    result = subprocess.run(
        [
            "docker", "exec", node, "rnode", "--grpc-host", "localhost", "deploy",
            "--phlo-limit", "1000000", "--phlo-price", "1",
            "--private-key", fuzz.DEPLOYER_PRIV, "--shard-id", current["shardId"],
            "--valid-after-block-number", str(current["latestBlockNumber"]), path,
        ],
        text=True,
        capture_output=True,
        timeout=30,
    )
    if result.returncode:
        # **The CLI prints jemalloc statistics on exit**, so `stderr` alone is a wall of counters
        # and the real error (usually on stdout) is lost. Keep the stderr before the statistics and
        # the stdout tail, or every deploy failure reads as a statistics dump.
        stderr = result.stderr.split("___ Begin jemalloc statistics ___")[0].strip()
        raise RuntimeError(
            f"deploy on node {i} failed: stdout={result.stdout.strip()[-600:]!r} "
            f"stderr={stderr[-600:]!r}")
    match = re.search(r"DeployId is: ([0-9a-fA-F]+)", result.stdout)
    if not match:
        raise RuntimeError(f"deploy on node {i} returned no deploy id: {result.stdout!r}")
    return match.group(1).lower()


def propose(i: int, *, container: bool = False) -> None:
    if container:
        container_json(node_name(i), "/api/v1/propose", port_num=40405, method="POST",
                       body={}, timeout=15)
        return
    http_json(
        f"http://127.0.0.1:{port(i, admin=True)}/api/v1/propose",
        method="POST",
        body={},
        timeout=15,
    )


def wait_ready(i: int, deadline: float, events: Path) -> None:
    last = None
    while time.monotonic() < deadline:
        try:
            value = health(i)
            if value.get("ready") is True:
                return
            last = value
        except (OSError, ValueError, urllib.error.URLError) as error:
            last = repr(error)
        time.sleep(1)
    record(events, wait_ready=i, last=last)
    raise RuntimeError(f"validator {i} did not become ready before the deadline")


def wait_finalized(indices, min_height: int, deadline: float, events: Path) -> None:
    last = None
    indices = list(indices)
    while time.monotonic() < deadline:
        heights = []
        for i in indices:
            try:
                heights.append(finalized_height(i))
            except (OSError, ValueError, KeyError, urllib.error.URLError) as error:
                last = repr(error)
        if heights and len(heights) == len(indices) and min(heights) >= min_height:
            return
        time.sleep(1)
    record(events, wait_finalized=min_height, last=last)
    raise RuntimeError(f"finality did not reach {min_height} before the deadline")


def drive_proposals(indices, rounds: int = 3) -> None:
    for _ in range(rounds):
        for i in indices:
            try:
                propose(i)
            except (OSError, urllib.error.URLError):
                pass
        time.sleep(1)


def advance_with_deploy(indices, rounds: int = 1) -> list[str]:
    """A quiet chain's autopropose has no new state transition; a fresh deploy supplies one.

    `POST /api/v1/propose` with no new deploy answers `NoNewDeploys`, so the stall arm advances the
    height by submitting and proposing, not by waiting on the timer. Each live validator gets its own
    deploy because a pool is node-local. The ids are returned so the caller can hold every accepted
    deploy to the no-silent-loss rule.
    """
    ids: list[str] = []
    for _ in range(rounds):
        for i in indices:
            try:
                ids.append(deploy_on(i, "Nil"))
                propose(i)
            except (OSError, RuntimeError, urllib.error.URLError):
                pass
        time.sleep(1)
    return ids


def wait_deploy_processed(deploy_id: str, deadline: float, events: Path, node: int = 0,
                          *, container: bool = False) -> dict:
    last = None
    while time.monotonic() < deadline:
        last = deploy_status(deploy_id, node, container=container)
        if "ProcessedWithSuccess" in last:
            return last
        if "ProcessedWithError" in last:
            raise RuntimeError(f"deploy {deploy_id} was processed with an error: {last}")
        time.sleep(1)
    record(events, wait_deploy_processed=deploy_id, last=last)
    raise RuntimeError(f"deploy {deploy_id} was not processed before the deadline")


def processed_block_number(status_body: dict) -> int:
    entry = status_body.get("ProcessedWithSuccess") or status_body.get("ProcessedWithError")
    if not entry:
        raise RuntimeError(f"deploy status has no included block: {status_body}")
    return int(entry["block"]["blockNumber"])


def wait_settlement(deploy_id: str, deadline: float, events: Path) -> dict:
    """Poll until the inclusion block is final, or the deadline; return the last reading."""
    last = None
    while time.monotonic() < deadline:
        last = settlement(deploy_id)
        if last.get("stage") == "finalizedSuccess":
            return last
        time.sleep(1)
    record(events, wait_settlement=deploy_id, last=last)
    return last


def provenance(validators: int, stakes: list[int]) -> dict:
    source = subprocess.run(
        ["git", "rev-parse", "HEAD"], cwd=ROOT, text=True, capture_output=True, timeout=10
    ).stdout.strip()
    image_id = docker("image", "inspect", "--format", "{{.Id}}", IMAGE).stdout.strip()
    binary = docker(
        "exec", node_name(0), "sha256sum", "/usr/local/bin/rnode"
    ).stdout.split()[0]
    genesis = {
        # The devnet mounts its genesis directory at `/genesis`, not under the data directory.
        "bonds": docker("exec", node_name(0), "cat", "/genesis/bonds.txt").stdout,
        "wallets": docker("exec", node_name(0), "cat", "/genesis/wallets.txt").stdout,
    }
    return {
        "source_sha": source,
        "image": IMAGE,
        "image_id": image_id,
        "binary_sha256": binary,
        "validators": validators,
        "stakes": stakes,
        "genesis": genesis,
        "prefix": PREFIX,
        "network": NETWORK,
    }


def sample_settlement(
    deploy_id: str, out: Path, tag: str, seconds: int = 5, node: int = 0
) -> list[dict]:
    samples = []
    deadline = time.time() + seconds
    while time.time() < deadline:
        value = settlement(deploy_id, node)
        samples.append(value)
        record(out / "observations.jsonl", settlement=tag, deploy=deploy_id, node=node, value=value)
        time.sleep(0.5)
    return samples


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--validators", type=int, default=4)
    parser.add_argument("--stakes", default="100,100,50,50")
    parser.add_argument("--out", default="target/admission-finality-stall")
    parser.add_argument("--window", type=int, default=240)
    parser.add_argument("--recovery-window", type=int, default=360)
    parser.add_argument("--episode-window", type=int, default=240)
    args = parser.parse_args()

    stakes = [int(value) for value in args.stakes.split(",")]
    if len(stakes) != args.validators:
        raise SystemExit("--stakes needs one value per bonded validator")
    total = sum(stakes)
    out = Path(args.out)
    out.mkdir(parents=True, exist_ok=True)
    events = out / "observations.jsonl"
    events.write_text("")

    arms: list[dict] = []
    accepted: list[str] = []
    result: dict

    try:
        pin = provenance(args.validators, stakes)
        (out / "provenance.json").write_text(json.dumps(pin, indent=2))
        deadline = time.monotonic() + args.window
        for i in range(args.validators):
            wait_ready(i, deadline, events)
        # A finalizing baseline: the campaign is meaningless on a chain that never finalized.
        # With `--no-autopropose` a bare propose answers NoNewDeploys, so production needs a fresh
        # deploy per round; every baseline deploy is recorded, because accepted work that is lost
        # later must be caught by the same no-silent-loss rule as the measured arms.
        baseline_ids: list[str] = []
        while time.monotonic() < deadline:
            for i in range(args.validators):
                baseline_ids.append(deploy_on(i, "Nil"))
            drive_proposals(range(args.validators), rounds=1)
            time.sleep(2)
            try:
                if min(finalized_height(i) for i in range(args.validators)) >= 3:
                    break
            except (OSError, ValueError, KeyError, urllib.error.URLError):
                # No finalised block yet: `/api/last-finalized-block` answers 400 on an empty DAG.
                pass
        accepted.extend(baseline_ids)
        deadline = time.monotonic() + args.window
        wait_finalized(range(args.validators), 3, deadline, events)
        baseline_counters = {i: stall_surface(i) for i in range(args.validators)}

        # Arm 1: accepted, and never advertised as settled before its inclusion block finalizes. On
        # an autopropose chain the deploy can already be included when the first sample is read, so
        # the stage is recorded rather than required; the `pooled` stage itself is unit-tested in
        # `issue_487_finalized_execution_error_is_not_successful_settlement`.
        accepted_id = deploy_on(0, "Nil")
        accepted.append(accepted_id)
        first = settlement(accepted_id)
        error = controls.settlement_verdict(
            first.get("stage"), first.get("settlementConfirmed"), first.get("finalized")
        )
        arms.append({"arm": "accepted-not-settled", "deploy": accepted_id,
                     "observed_stage": first.get("stage"),
                     "result": "PASS" if error is None else "FAIL",
                     "error": error, "sample": first})
        if error is not None:
            raise RuntimeError(error)

        # Arm 2: ordinary lag on >2/3. The deploy must settle.
        lag_id = deploy_on(0, "Nil")
        accepted.append(lag_id)
        drive_proposals(range(args.validators), rounds=1)
        processed = wait_deploy_processed(lag_id, deadline, events)
        included = processed_block_number(processed)
        lag_samples = sample_settlement(lag_id, out, "ordinary-lag", seconds=3)
        drive_proposals(range(args.validators))
        wait_finalized(range(args.validators), included, deadline, events)
        lag_samples.append(wait_settlement(lag_id, deadline, events))
        # **The never-stalled control.** The ordinary lag is not a sustained stall, so the
        # persisted episode count must not have moved before the trigger.
        pre_trigger_counters = {i: stall_surface(i) for i in range(args.validators)}
        error = controls.ordinary_lag_verdict(lag_samples)
        arms.append({"arm": "ordinary-lag", "deploy": lag_id, "result": "PASS" if error is None else "FAIL",
                     "error": error})
        if error is not None:
            raise RuntimeError(error)

        # Arm 3: the stall at exactly 2/3. Stop the two smallest-stake validators.
        stopped = sorted(range(args.validators), key=lambda i: stakes[i])[: 2]
        live = total - sum(stakes[i] for i in stopped)
        error = controls.stake_fraction_verdict(total, live, must_exceed_two_thirds=False)
        if error is not None:
            raise RuntimeError(error)
        for i in stopped:
            record(events, stop=i, node=node_name(i))
            docker("stop", node_name(i))
        live_nodes = [i for i in range(args.validators) if i not in stopped]
        stall_id = deploy_on(live_nodes[0], "Nil")
        accepted.append(stall_id)
        # With `--no-propose-on-deploy` a submitted deploy waits for an explicit proposal; the
        # stall arm is measuring production at <=2/3, so propose on the live side before waiting.
        drive_proposals(live_nodes, rounds=1)
        stall_processed = wait_deploy_processed(stall_id, time.monotonic() + args.window, events)
        stall_inclusion = processed_block_number(stall_processed)
        # **The silent validators' last messages still support a step or two.** Finality lags, then
        # freezes when the gate refuses for support. The freeze is the baseline; the warm-up steps
        # before it are recorded, not hidden.
        before = None
        warmup = None
        gate_deadline = time.monotonic() + 120
        while time.monotonic() < gate_deadline:
            accepted.extend(advance_with_deploy(live_nodes))
            gates = {i: (health(i).get("finalityGate") or {}) for i in live_nodes}
            warmup = {i: finalized_height(i) for i in live_nodes}
            frozen_by_support = all(
                gate.get("reason") == "support"
                and 3 * int(gate.get("supporting") or 0) <= 2 * int(gate.get("total") or 0)
                for gate in gates.values())
            if frozen_by_support:
                before = warmup
                break
            time.sleep(2)
        if before is None:
            raise RuntimeError("the finality gate did not refuse for support within the warm-up")
        record(events, warmup=warmup,
               warmup_gate={str(i): (health(i).get("finalityGate") or {}) for i in live_nodes},
               before=before)
        height_before = {i: observed_height(i) for i in live_nodes}
        # **Drive until the sustained-stall surface moves** (RC-3, 2026-12-05). An episode is a
        # *run* of `2 * partition` consecutive refusals (C273, #318), not the first refusal, so the
        # old fixed 45 s window was only long enough before that threshold landed: at the candidate
        # cadence it produced five blocks and the counter could not move inside it. The gate's own
        # partition sizes the wait, and the loop stops as soon as a live validator reports the
        # episode; the round gate's 15 s proposer escape is why this needs a window, not one attempt.
        partition = max(
            (int((health(i).get("finalityGate") or {}).get("partition") or 0)
             for i in live_nodes),
            default=0)
        refusals_needed = 2 * max(partition, 1)
        advance_started = time.monotonic()
        advance_deadline = advance_started + args.episode_window
        height_after = dict(height_before)
        stall_counters: dict[int, dict] = {}
        episode_after_s = None
        while time.monotonic() < advance_deadline:
            accepted.extend(advance_with_deploy(live_nodes))
            height_after = {i: observed_height(i) for i in live_nodes}
            stall_counters = {i: stall_surface(i) for i in live_nodes}
            entered = any(
                row.get("stalled") is True
                or (
                    type(row.get("episodes")) is int
                    and type((baseline_counters.get(i) or {}).get("episodes")) is int
                    and row["episodes"] > (baseline_counters.get(i) or {})["episodes"]
                )
                for i, row in stall_counters.items()
            )
            if entered:
                episode_after_s = round(time.monotonic() - advance_started, 1)
                break
            time.sleep(2)
        if not stall_counters:
            stall_counters = {i: stall_surface(i) for i in live_nodes}
        window_s = round(time.monotonic() - advance_started, 1)
        frozen = {i: finalized_height(i) for i in live_nodes}
        # The gate's own numbers: a finality step here is not a verdict, but the supporting/total
        # and missing set say whether it counted the silent validators' stale latest messages.
        record(events, stall_gate={str(i): health(i).get("finalityGate") for i in live_nodes},
               frozen=frozen, before=before, height_before=height_before,
               height_after=height_after, window_s=window_s,
               refusals_needed=refusals_needed, episode_after_s=episode_after_s)
        if episode_after_s is None:
            raise RuntimeError(
                f"no live validator entered a stall episode within {window_s}s "
                f"({refusals_needed} consecutive refusals expected from partition "
                f"{partition}); counters={stall_counters}, "
                f"gate={ {i: health(i).get('finalityGate') for i in live_nodes} }"
            )
        samples = sample_settlement(stall_id, out, "stall", seconds=6)
        for sample in samples:
            error = controls.settlement_verdict(
                sample.get("stage"), sample.get("settlementConfirmed"), sample.get("finalized")
            )
            if error is not None:
                raise RuntimeError(error)
        if any(sample.get("stage") == "finalizedSuccess" for sample in samples):
            raise RuntimeError("a deploy settled while only 2/3 of bonded stake was live")
        # Production continues on the live side; it need not advance on every surviving validator
        # (the round gate can leave one blocked while another produces).
        progressed = any(
            height_after[i] is not None
            and height_before[i] is not None
            and height_after[i] > height_before[i]
            for i in live_nodes
        )
        if not progressed:
            raise RuntimeError(
                f"height did not advance on any live validator: before={height_before} after={height_after}"
            )
        if any(frozen[i] > before[i] for i in live_nodes):
            raise RuntimeError(
                f"finality advanced with {live}/{total} live stake: before={before} frozen={frozen}"
            )
        bootstrap = health(live_nodes[0])
        error = controls.health_contrast_verdict(bootstrap)
        if error is not None:
            raise RuntimeError(error)
        arms.append({
            "arm": "stall-exactly-two-thirds",
            "deploy": stall_id,
            "live_stake": f"{live}/{total}",
            "height_before": height_before,
            "height_after": height_after,
            "finalized_before": before,
            "finalized_frozen": frozen,
            "settlement": samples,
            "window_s": window_s,
            "episode_after_s": episode_after_s,
            "refusals_needed": refusals_needed,
            "partition": partition,
            "counters": {"baseline": baseline_counters,
                         "pre_trigger": pre_trigger_counters,
                         "stall": stall_counters},
            "result": "PASS",
        })

        # Recovery: restore >2/3 and require the same deploy to finalize.
        for i in stopped:
            record(events, start=i, node=node_name(i))
            docker("start", node_name(i))
        recovery_deadline = time.monotonic() + args.recovery_window
        # A rejoined node can carry a pipeline/orphan obligation and report not-ready while it
        # catches up; the criterion is finality recovery on a strict supermajority of **ready**
        # stake, not every node's readiness. A not-ready node is recorded, not hidden.
        recovery_nodes: list[int] = []
        while time.monotonic() < recovery_deadline:
            ready: list[int] = []
            for i in range(args.validators):
                try:
                    if health(i).get("ready") is True:
                        ready.append(i)
                except (OSError, ValueError, KeyError, urllib.error.URLError):
                    pass
            if len(ready) >= 3 and 3 * sum(stakes[i] for i in ready) > 2 * total:
                recovery_nodes = ready
                break
            time.sleep(2)
        if not recovery_nodes:
            raise RuntimeError(
                "no strict supermajority of ready bonded stake returned before the deadline"
            )
        not_ready = []
        for i in range(args.validators):
            if i not in recovery_nodes:
                try:
                    not_ready.append({"node": i, "reasons": health(i).get("readyReasons")})
                except (OSError, ValueError, urllib.error.URLError) as error:
                    not_ready.append({"node": i, "reasons": repr(error)})
        inclusion = stall_inclusion
        drive_proposals(recovery_nodes, rounds=8)
        wait_finalized(recovery_nodes, max(inclusion, 1), recovery_deadline, events)
        recovered = wait_settlement(stall_id, recovery_deadline, events)
        restore_counters = {i: stall_surface(i) for i in recovery_nodes}
        error = controls.recovery_verdict(
            recovered, inclusion, finalized_height(recovery_nodes[0])
        )
        final_stages = {deploy_id: settlement(deploy_id).get("stage") for deploy_id in accepted}
        loss = controls.no_silent_loss_verdict(accepted, final_stages)
        error = error or loss
        arms.append({
            "arm": "recovery",
            "deploy": stall_id,
            "inclusion": inclusion,
            "finalized": finalized_height(recovery_nodes[0]),
            "recovery_nodes": recovery_nodes,
            "not_ready": not_ready,
            "settlement": recovered,
            "counters": restore_counters,
            "accepted": accepted,
            "final_stages": final_stages,
            "result": "PASS" if error is None else "FAIL",
            "error": error,
        })
        if error is not None:
            raise RuntimeError(error)

        # Arm 4: a partitioned node may say unknown, never settled.
        # **Partition first, then give the victim a deploy it includes itself.** The old order
        # submitted the deploy on the live network and cut the victim after inclusion; on a 4/4
        # network the inclusion block finalized before the cut, so `finalizedSuccess` was a
        # legitimate pre-partition settlement (RC-2, 2026-12-05). An isolated victim still
        # processes its own deploy and proposes its own block, but its 50/300 stake can never
        # finalize it: the unfinalized inclusion is then a precondition, not a race.
        victim = args.validators - 1
        victim_node = node_name(victim)
        record(events, partition_cut=victim, node=victim_node)
        docker("network", "disconnect", NETWORK, victim_node)
        victim_id = None
        inclusion = None
        at_cut = None
        partition_samples: list[dict] = []
        observation: tuple[int, dict | None] = (0, None)
        error = None
        try:
            victim_id = deploy_on(victim, "Nil", container=True)
            accepted.append(victim_id)
            processed = None
            deadline = time.monotonic() + args.window
            while time.monotonic() < deadline:
                last = deploy_status(victim_id, node=victim, container=True)
                if "ProcessedWithSuccess" in last:
                    processed = last
                    break
                if "ProcessedWithError" in last:
                    raise RuntimeError(
                        f"deploy {victim_id} was processed with an error: {last}"
                    )
                try:
                    # The deploy reaches the pool asynchronously; a proposal before it lands
                    # answers NoNewDeploys, so retry with the same deploy until it is included.
                    propose(victim, container=True)
                except (OSError, ValueError, urllib.error.URLError):
                    pass
                time.sleep(1)
            if processed is None:
                raise RuntimeError(f"the isolated victim did not process {victim_id}")
            inclusion = processed_block_number(processed)
            at_cut = finalized_height(victim, container=True)
            error = controls.partition_precondition_verdict(inclusion, at_cut)
            if error is not None:
                raise RuntimeError(error)
            sample_deadline = time.time() + 4
            while time.time() < sample_deadline:
                code, body = container_get_allow_error(
                    victim_node, f"/api/v1/deploy-settlement/{victim_id}"
                )
                if body is not None:
                    partition_samples.append(body)
                    record(out / "observations.jsonl", settlement="partition",
                           deploy=victim_id, node=victim, http_status=code, value=body)
                time.sleep(0.5)
            observation = container_get_allow_error(victim_node, "/api/v1/finality-observation")
            error = controls.partition_stale_verdict(partition_samples, observation)
        finally:
            docker("network", "connect", NETWORK, victim_node)
        drive_proposals(range(args.validators), rounds=5)
        arms.append({"arm": "partition-stale", "deploy": victim_id,
                     "inclusion": inclusion, "finalized_at_cut": at_cut,
                     "result": "PASS" if error is None else "FAIL", "error": error,
                     "settlement": partition_samples, "observation": observation})
        if error is not None:
            raise RuntimeError(error)

        result = {"verdict": "PASS", "validators": args.validators, "stakes": stakes,
                  "live_at_stall": f"{live}/{total}"}
    except Exception as error:  # noqa: BLE001 - the verdict is the output
        try:
            rows = [health(i) for i in range(args.validators)]
        except Exception:  # noqa: BLE001
            rows = []
        try:
            last_events = events.read_text().splitlines()[-20:]
        except OSError:
            last_events = []
        drill.failure_envelope.write(
            out, "FAIL", error, phase="admission-finality-stall", arm="campaign",
            health=rows, events=last_events, capture_error=None,
        )
        result = {"verdict": "FAIL", "error": str(error), "traceback": traceback.format_exc()}

    (out / "campaign.json").write_text(json.dumps(
        {"gate_id": "n487-admission-finality-stall", "arms": arms}, indent=2))
    (out / "result.json").write_text(json.dumps(result, indent=2))
    print(json.dumps(result))
    return 0 if result["verdict"] == "PASS" else 1


if __name__ == "__main__":
    raise SystemExit(main())
