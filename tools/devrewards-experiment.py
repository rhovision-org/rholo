#!/usr/bin/env python3
"""The G655 local-devnet witness: forkless developer rewards, inactive → activated → claimed.

**The verdict engine is the part under test here.** A gate may only be promoted when every required
arm has actually passed in this run. An arm that was not run is `not-run`, not `pass` — the failure
mode this file exists to make impossible is a green verdict produced from missing measurements.

Usage:
  tools/devrewards-experiment.py self-test
  tools/devrewards-experiment.py run --image rnode:devrewards --out /tmp/g655 [--skip-build]
      [--validators 4] [--observers 1] [--developer-share 500]

`run` drives the whole programme (§7 of the #655 plan): production genesis → operate → inactive arm →
activate → beneficiary versioning → independent observer recomputation → accept/claim + negative
arms → restart drills → injected service crashes → compatibility → benchmarks → verdict. The live
steps are `tools/devrewards_live.py`; the crash arms kill that driver process group and resume it
from its journal. The gate stays `owes` unless every arm is `pass`.
"""

from __future__ import annotations

import argparse
import importlib.util
import json
import os
import pathlib
import re
import signal
import subprocess
import sys
import threading
import time
import urllib.request

ROOT = pathlib.Path(__file__).resolve().parent.parent
DEVNET = ROOT / "tools" / "devnet.sh"
INSTALL = ROOT / "tools" / "devrewards_install.py"
MANIFEST = ROOT / "tools" / "devrewards_manifest.py"
LIVE = ROOT / "tools" / "devrewards_live.py"
OBSERVER = ROOT / "target" / "debug" / "examples" / "devrewards_observer"

REQUIRED_ARMS = (
    "binary-recorded",
    "production-genesis",
    "finality",
    "install",
    "inactive-pay-refused",
    "activation",
    "claim-once",
    "replayed-claim-refused",
    "independent-observer-manifest",
    "conflicting-manifest-refused",
    "restart-neither-duplicates-nor-loses",
    "service-crash-before-accept",
    "service-crash-after-accept-before-claim",
    "repeated-crash-loop",
    "payments-exactly-once-after-crashes",
    "one-protocol-version-and-finalized-state",
    "zero-share-genesis-refused",
    "benchmarks",
)


def verdict(arms: dict[str, dict]) -> dict:
    """`pass` only when every required arm is `pass`; `fail` if any failed; else `not-run`."""
    missing = [arm for arm in REQUIRED_ARMS if arm not in arms]
    failed = [arm for arm in REQUIRED_ARMS if arms.get(arm, {}).get("status") == "fail"]
    not_run = {arm for arm in REQUIRED_ARMS if arms.get(arm, {}).get("status") != "pass"}
    if failed:
        return {
            "result": "fail",
            "failed": sorted(failed),
            "not_run": sorted(not_run - set(failed)),
        }
    if missing or not_run:
        return {"result": "not-run", "failed": [], "not_run": sorted(not_run | set(missing))}
    return {"result": "pass", "failed": [], "not_run": []}


def load_live():
    spec = importlib.util.spec_from_file_location("devrewards_live", LIVE)
    module = importlib.util.module_from_spec(spec)
    # Register before executing: a frozen dataclass (or any decorator that reads `__module__`)
    # resolves its namespace through `sys.modules`.
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


def status_identity(status_text: str) -> tuple | None:
    """The fields two validators must agree on; the per-node fields (`address`, `peers`, `nodes`,
    `latestBlockNumber`, `checkpoint`) are deliberately excluded."""
    try:
        doc = json.loads(status_text)
    except json.JSONDecodeError:
        return None
    version = doc.get("version") or {}
    return (
        version.get("node"),
        doc.get("networkId"),
        doc.get("shardId"),
        doc.get("genesisHash"),
    )


def self_test() -> None:
    all_pass = {arm: {"status": "pass"} for arm in REQUIRED_ARMS}
    v = verdict(all_pass)
    assert v["result"] == "pass", v

    one_failed = dict(all_pass)
    one_failed["claim-once"] = {"status": "fail", "reason": "paid twice"}
    v = verdict(one_failed)
    assert v["result"] == "fail" and v["failed"] == ["claim-once"], v

    missing = dict(all_pass)
    del missing["independent-observer-manifest"]
    v = verdict(missing)
    assert v["result"] == "not-run" and "independent-observer-manifest" in v["not_run"], v

    skipped = dict(all_pass)
    skipped["benchmarks"] = {"status": "not-run", "reason": "not reached"}
    assert verdict(skipped)["result"] == "not-run"

    # An extra arm cannot rescue a missing required one.
    extra = dict(missing)
    extra["bonus"] = {"status": "pass"}
    assert verdict(extra)["result"] == "not-run"

    # **The census compares identity, not the whole document.** Two validators differ in `address`,
    # `peers`, `nodes` and `latestBlockNumber`; the arm must not fail them for that.
    one = {"version": {"node": "v1"}, "networkId": "n", "shardId": "/root", "genesisHash": "aa",
           "address": "x", "peers": 1, "nodes": 2, "latestBlockNumber": 3}
    two = {"version": {"node": "v1"}, "networkId": "n", "shardId": "/root", "genesisHash": "aa",
           "address": "y", "peers": 3, "nodes": 4, "latestBlockNumber": 9}
    assert status_identity(json.dumps(one)) == status_identity(json.dumps(two))
    three = dict(two, genesisHash="bb")
    assert status_identity(json.dumps(one)) != status_identity(json.dumps(three))

    # The manifest tool's own refusals are part of this witness's surface.
    spec = importlib.util.spec_from_file_location("manifest", MANIFEST)
    manifest = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = manifest
    spec.loader.exec_module(manifest)
    golden = json.loads((ROOT / "tests" / "fixtures" / "devrewards_manifest_golden.json").read_text())
    keys = [bytes.fromhex(k) for k in golden["keys"]]
    root, _ = manifest.build_tree(keys, golden["amounts"])
    assert root.hex() == golden["root"]
    assert manifest.digest(golden["epoch"], bytes.fromhex(golden["anchor_hash"]), root).hex() == golden["digest"]

    # The crash journal's resume view: the last outcome per step, and a submitted id is recoverable.
    live = load_live()
    import tempfile

    with tempfile.TemporaryDirectory() as tmp:
        cfg = live.Config(journal=pathlib.Path(tmp) / "j.jsonl")
        live.journal_append(cfg, {"event": "intent", "step": "claim"})
        live.journal_append(cfg, {"event": "submitted", "step": "claim", "deploy_id": "deadbeef"})
        live.journal_append(cfg, {"event": "outcome", "step": "claim", "ok": True, "status": "pass"})
        assert live.journal_outcomes(cfg)["claim"]["status"] == "pass"
        assert live.journal_deploy_ids(cfg)["claim"] == "deadbeef"

    print("devrewards-experiment self-test: ok")


def run(cmd: list[str], **kwargs) -> subprocess.CompletedProcess:
    return subprocess.run(cmd, text=True, capture_output=True, **kwargs)


def devnet(*args: str, env: dict | None = None) -> subprocess.CompletedProcess:
    return run(["bash", str(DEVNET), *args], env=env, cwd=ROOT)


def devnet_env(args: argparse.Namespace) -> dict:
    """The network's name and host ports, so a census can run beside another devnet."""
    return {
        **os.environ,
        "RNODE_IMAGE": args.image,
        "DEVNET_PREFIX": args.prefix,
        "DEVNET_GRPC_BASE": str(args.grpc_base),
        "DEVNET_HTTP_BASE": str(args.http_base),
        "DEVNET_ADMIN_BASE": str(args.admin_base),
    }


class Heartbeat:
    """Keep a **production-genesis** chain producing so finality can advance.

    A production genesis has no `--dev-mode` and therefore no dummy deploy; the autopropose *timer*
    has nothing to include, and a manual attestation-only `propose` is **withheld** by the #70 guard
    when there is nothing to finalize (`nothing_to_finalize=true`, measured on the second D-4 run:
    tip 22, finalized 18, every heartbeat propose withheld). The production-mode producer is
    therefore an ordinary deploy: each heartbeat no-op is a valid, phlo-paying deploy — the same
    class the gate's statement says every reward action is — and the next propose-on-deploy includes
    it.
    """

    def __init__(self, env: dict, node: str, term_rel: str, private_key: str, interval: float = 4.0):
        self.env = env
        self.node = node
        self.term_rel = term_rel
        self.private_key = private_key
        self.interval = interval
        self.stop = threading.Event()
        self.thread: threading.Thread | None = None

    def _deploy_once(self) -> None:
        # **No `--valid-after-block-number`.** A deploy anchored at 0 expires after the 50-block
        # lifespan; the first heartbeat run passed 0 and every heartbeat block was rejected as
        # expired at height 64, freezing the tip. Omitting the flag lets the client anchor at the
        # current height, which is what `rnode deploy`'s own refusal recommends.
        subprocess.run(
            [
                "docker", "exec", self.node, "rnode", "--grpc-host", "localhost",
                "deploy", "--phlo-limit", "1000000", "--phlo-price", "1",
                "--private-key", self.private_key, "--shard-id", "/root",
                f"/contracts/{self.term_rel}",
            ],
            capture_output=True,
            text=True,
            env=self.env,
            timeout=120,
        )

    def start(self) -> None:
        def loop() -> None:
            while not self.stop.wait(self.interval):
                self._deploy_once()

        self.thread = threading.Thread(target=loop, daemon=True)
        self.thread.start()

    def halt(self) -> None:
        self.stop.set()


def live_config(args: argparse.Namespace, node: str | None = None) -> object:
    live = load_live()
    return live.Config(
        prefix=args.prefix,
        grpc_base=args.grpc_base,
        http_base=args.http_base,
        admin_base=args.admin_base,
        image=args.image,
        target=live.TARGET,
        node=node or f"{args.prefix}-validator-1",
    )


def http_json(port: int, path: str, timeout: int = 10) -> dict | None:
    try:
        with urllib.request.urlopen(f"http://127.0.0.1:{port}{path}", timeout=timeout) as response:
            return json.loads(response.read())
    except Exception:
        return None


def last_finalized(port: int) -> tuple[int, str] | None:
    doc = http_json(port, "/api/last-finalized-block")
    if not doc:
        return None
    try:
        # The route answers a `BlockInfo`: `{"blockInfo": {blockNumber, blockHash, ...}}`. Reading
        # the top level returned None, so the anchor wait could never pass (measured 2026-12-04).
        info = doc["blockInfo"]
        return int(info["blockNumber"]), str(info["blockHash"])
    except (KeyError, TypeError, ValueError):
        return None


def wait_for_finality(deadline: float, env: dict, prefix: str) -> tuple[bool, str]:
    """Poll the bootstrap's last finalized block. Its absence is `not-run`, never a pass."""
    port = int(env["DEVNET_HTTP_BASE"]) + 1000
    while time.time() < deadline:
        result = devnet("cli", f"{prefix}-bootstrap", "last-finalized-block", env=env)
        if result.returncode == 0 and result.stdout.strip():
            return True, result.stdout.strip()
        finalized = last_finalized(port)
        if finalized:
            return True, json.dumps({"blockNumber": finalized[0], "blockHash": finalized[1]})
        time.sleep(5)
    return False, "no finalized block before the deadline"


def wait_finalized_at_least(port: int, height: int, timeout: int) -> tuple[int, str] | None:
    deadline = time.time() + timeout
    while time.time() < deadline:
        finalized = last_finalized(port)
        if finalized and finalized[0] >= height:
            return finalized
        time.sleep(2)
    return None


def finalized_identity(text: str) -> tuple[int, str] | None:
    """The finalized block's (height, hash), from the `last-finalized-block` JSON."""
    try:
        doc = json.loads(text)
    except json.JSONDecodeError:
        return None
    info = doc.get("blockInfo") if isinstance(doc, dict) else None
    if not isinstance(info, dict):
        return None
    try:
        return int(info["blockNumber"]), str(info["blockHash"])
    except (KeyError, TypeError, ValueError):
        return None


def node_census(args: argparse.Namespace, env: dict) -> tuple[bool, list[dict]]:
    """Every validator reports one protocol identity and one finalized block.

    **The comparison is the identity, not the document.** `rnode status` carries per-node fields —
    `address`, `peers`, `nodes`, the transient `latestBlockNumber` — and `last-finalized-block`
    carries the whole block; a whole-JSON comparison can never match even when the nodes agree,
    which made this arm unpassable by construction. The arm compares `version.node`/`networkId`/
    `shardId`/`genesisHash` and the finalized `(height, hash)`.
    """
    rows: list[dict] = []
    raw: list[dict] = []
    # `up --validators N` starts the bootstrap plus validators 1..N-1; there is no
    # `<prefix>-validator-N`. Counting 1..N made the census query a container that does not exist,
    # so the arm could never pass.
    nodes = [f"{args.prefix}-bootstrap"] + [
        f"{args.prefix}-validator-{i}" for i in range(1, args.validators)
    ]
    for node in nodes:
        status = devnet("cli", node, "status", env=env)
        finalized = devnet("cli", node, "last-finalized-block", env=env)
        identity = status_identity(status.stdout) if status.returncode == 0 else None
        block = finalized_identity(finalized.stdout) if finalized.returncode == 0 else None
        rows.append(
            {
                "node": node,
                "identity": identity,
                "finalized": block,
            }
        )
        raw.append(
            {
                "node": node,
                "status": status.stdout if status.returncode == 0 else status.stderr,
                "finalized": finalized.stdout if finalized.returncode == 0 else finalized.stderr,
            }
        )
    identities = {tuple(row["identity"]) for row in rows if row["identity"]}
    finalized = {row["finalized"] for row in rows if row["finalized"]}
    ok = (
        all(row["identity"] and row["finalized"] for row in rows)
        and len(identities) == 1
        and len(finalized) == 1
    )
    return ok, rows, raw


# -------------------------------------------------------------------------------------------------
# Live-service helpers: funding, beneficiary, observer manifest, and the crash campaign.
# -------------------------------------------------------------------------------------------------


def wait_published(cfg, channel: str, timeout: int = 60) -> str | None:
    live = load_live()
    deadline = time.time() + timeout
    while time.time() < deadline:
        text = live.devnet_query(cfg, channel)
        found = live.strings(text)
        if found:
            # The listener replays every send it holds; the latest is the current value.
            return found[-1]
        time.sleep(2)
    return None


def query_ints(cfg, channel: str, timeout: int = 30) -> list[int]:
    """The **latest** integer sent on `channel`.

    `listen-data-at-name` replays the channel's history, so taking the first value returns the
    oldest — the first D-4 run read a pre-claim balance of 0 after the claim had paid 122497.
    """
    live = load_live()
    deadline = time.time() + timeout
    while time.time() < deadline:
        text = live.devnet_query(cfg, channel)
        values = live.ints(text)
        if values:
            return values
        time.sleep(1)
    return []


def reserve_uri() -> str | None:
    if not OBSERVER.exists():
        built = run(["cargo", "build", "-p", "rchain-node", "--example", "devrewards_observer"], cwd=ROOT)
        if built.returncode != 0:
            return None
    result = run([str(OBSERVER), "--print-reserve-uri"])
    return result.stdout.strip() or None if result.returncode == 0 else None


def reserve_transfer_term(reserve: str, treasury: str, amount: int) -> str:
    return f"""new rl(`rho:registry:lookup`), deployerId(`rho:rchain:deployerId`),
    resCh, msvCh, authCh, ret in {{
  rl!(`{reserve}`, *resCh) |
  rl!(`rho:rchain:multiSigRevVault`, *msvCh) |
  for (@(_, multiSig) <- resCh & @(_, MultiSigRevVault) <- msvCh) {{
    @MultiSigRevVault!("deployerAuthKey", *deployerId, *authCh) |
    for (auth <- authCh) {{
      @multiSig!("transfer", "{treasury}", {amount}, *auth, *ret) |
      for (@r <- ret) {{ @"gate/fund-a"!(r) }}
    }}
  }}
}}"""


def reserve_confirm_term(reserve: str, treasury: str, amount: int, nonce: int) -> str:
    return f"""new rl(`rho:registry:lookup`), deployerId(`rho:rchain:deployerId`),
    resCh, msvCh, authCh, ret in {{
  rl!(`{reserve}`, *resCh) |
  rl!(`rho:rchain:multiSigRevVault`, *msvCh) |
  for (@(_, multiSig) <- resCh & @(_, MultiSigRevVault) <- msvCh) {{
    @MultiSigRevVault!("deployerAuthKey", *deployerId, *authCh) |
    for (auth <- authCh) {{
      @multiSig!("confirm", "{treasury}", {amount}, *auth, {nonce}, *ret) |
      for (@r <- ret) {{ @"gate/fund-b"!(r) }}
    }}
  }}
}}"""


def topup_term(treasury: str, amount: int) -> str:
    return f"""new rv(`rho:rchain:revVault`), deployerId(`rho:rchain:deployerId`), ch in {{
  rv!("transfer", *deployerId, "{treasury}", {amount}, *ch) |
  for (@r <- ch) {{ @"gate/topup"!(r) }}
}}"""


def fund_v1_term(public_key: str, amount: int) -> str:
    """Fund the second attestor's own REV vault so its `confirm` deploy can pay pre-charge.

    The transfer is signed by the deployer (V0); the confirm must be a *distinct* key, and a
    validator's key has no balance of its own — the confirm was refused with
    `preCharge: insufficient funds` until this leg was added.
    """
    return f"""new rv(`rho:rchain:revVault`), RevAddress(`rho:rev:address`),
    deployerId(`rho:rchain:deployerId`), addrCh, ch in {{
  RevAddress!("fromPublicKey", "{public_key}".hexToBytes(), *addrCh) |
  for (@addr <- addrCh) {{
    rv!("transfer", *deployerId, addr, {amount}, *ch) |
    for (@r <- ch) {{ @"gate/fund-v1"!(r) }}
  }}
}}"""


def register_term(target: str) -> str:
    return f"""new deployerId(`rho:rchain:deployerId`), ret in {{
  for (r <<- @"devrewards/registry") {{
    r!("register", *deployerId, "{target}", *ret) |
    for (@ok <- ret) {{ @"gate/register"!(ok) }}
  }}
}}"""


def target_balance_term(target: str, channel: str) -> str:
    """Read the target's balance on a **channel unique to this query**.

    The listener replays a channel's whole history, so a fixed channel mixes earlier balances with
    the current one and the read order is not a promise (the first live run read 0 both before and
    after a claim that paid 126177). One query, one channel, one value.
    """
    return f"""new rv(`rho:rchain:revVault`), vaultCh, b in {{
  rv!("findOrCreate", "{target}", *vaultCh) |
  for (@(true, *h) <- vaultCh) {{
    h!("balance", *b) |
    for (@bal <- b) {{ @"{channel}"!(bal) }}
  }}
}}"""


def reserve_balance_term(reserve: str, channel: str) -> str:
    return f"""new rl(`rho:registry:lookup`), resCh, m in {{
  rl!(`{reserve}`, *resCh) |
  for (@(_, multiSig) <- resCh) {{
    @multiSig!("balance", *m) |
    for (@b <- m) {{ @"{channel}"!(b) }}
  }}
}}"""


def deploy_gate(cfg, live, name: str, term: str, key: str) -> tuple[bool, str, str | None, int | None]:
    rel = live.write_term(cfg, name, term)
    ok, height, detail, deploy_id = live.deploy(cfg, rel, key, step=name)
    return ok, detail, deploy_id, height


def target_balance(cfg, live) -> int | None:
    channel = f"gate/target-balance-{int(time.time() * 1_000_000)}"
    rel = live.write_term(cfg, "target_balance", target_balance_term(cfg.target, channel))
    ok, _, _, _ = live.deploy(cfg, rel, live.V0_PRIV, step="target-balance")
    if not ok:
        return None
    values = query_ints(cfg, channel)
    return values[-1] if values else None


def block_cost(cfg, live, term: str, step: str) -> tuple[bool, int | None, str]:
    """Deploy `term` and read its cost from the containing block's `DeployInfo`.

    `deploy-status` does not carry the cost; the block route's `deploys` do. Match the deploy by its
    signature (the id `rnode deploy` prints), because the heartbeat's concurrent deploys can share a
    block.
    """
    ok, _, detail, deploy_id = live.deploy(cfg, term, live.V0_PRIV, step=step)
    if not ok or deploy_id is None:
        return False, None, detail
    match = re.search(r"hash=([0-9a-f]+)", detail)
    if not match:
        return False, None, f"no block hash in {detail}"
    doc = http_json(cfg.http_base + 1000, f"/api/block/{match.group(1)}")
    if not doc:
        return False, None, "the block route answered nothing"
    for deploy in doc.get("deploys", []):
        if deploy.get("sig") == deploy_id:
            return True, int(deploy["cost"]), detail
    return False, None, f"deploy {deploy_id} is not in the block's deploy list"


def observer_export(args: argparse.Namespace, out: pathlib.Path, epoch: int, anchor: tuple[int, str]) -> dict | None:
    observer_grpc = args.grpc_base + (args.validators + 1) * 1000
    observer_http = args.http_base + (args.validators + 1) * 1000
    if wait_finalized_at_least(observer_http, anchor[0], args.finality_timeout) is None:
        return None
    built = run(["cargo", "build", "-p", "rchain-node", "--example", "devrewards_observer"], cwd=ROOT)
    if built.returncode != 0:
        return {"error": (built.stdout + built.stderr)[-600:]}
    export_path = out / f"observer-export-epoch-{epoch}.json"
    result = run(
        [
            str(OBSERVER),
            "--url",
            f"http://127.0.0.1:{observer_grpc}",
            "--anchor-height",
            str(anchor[0]),
            "--anchor-hash",
            anchor[1],
            "--epoch",
            str(epoch),
            "--out",
            str(export_path),
        ],
        cwd=ROOT,
    )
    if result.returncode != 0:
        return {"error": (result.stdout + result.stderr)[-800:]}
    return json.loads(export_path.read_text())


def build_manifest(out: pathlib.Path, export: dict, epoch: int) -> tuple[dict | None, dict | None]:
    input_path = out / f"observer-input-epoch-{epoch}.json"
    manifest_path = out / f"manifest-epoch-{epoch}.json"
    input_path.write_text(json.dumps(export["input"]))
    built = run(["python3", str(MANIFEST), "build", "--input", str(input_path), "--out", str(manifest_path)])
    if built.returncode != 0:
        return None, {"error": (built.stdout + built.stderr)[-600:]}
    manifest = json.loads(manifest_path.read_text())
    agreement = {
        "observer_root": export.get("root"),
        "builder_root": manifest.get("root"),
        "observer_digest": export.get("digest"),
        "builder_digest": manifest.get("digest"),
        "agree": export.get("root") == manifest.get("root")
        and export.get("digest") == manifest.get("digest"),
    }
    return manifest, agreement


def live_cmd(args: argparse.Namespace, cfg, live, manifest_path: pathlib.Path, treasury: str,
             anchor: tuple[int, str], steps: list[str], journal: pathlib.Path, out: pathlib.Path) -> list[str]:
    return [
        sys.executable,
        str(LIVE),
        "--manifest",
        str(manifest_path),
        "--treasury",
        treasury,
        "--anchor-height",
        str(anchor[0]),
        "--anchor-hash",
        anchor[1],
        "--prefix",
        args.prefix,
        "--grpc-base",
        str(args.grpc_base),
        "--http-base",
        str(args.http_base),
        "--admin-base",
        str(args.admin_base),
        "--image",
        args.image,
        "--node",
        cfg.bootstrap,
        "--journal",
        str(journal),
        "--out",
        str(out),
        *steps,
    ]


def crash_driver(cmd: list[str], marker: pathlib.Path, timeout: int = 120) -> tuple[bool, str]:
    """Start the live driver in its own session, wait for its crash marker, SIGKILL the group."""
    proc = subprocess.Popen(cmd, start_new_session=True, cwd=ROOT)
    deadline = time.time() + timeout
    while time.time() < deadline and not marker.exists():
        if proc.poll() is not None:
            return False, f"the driver exited before the checkpoint (rc={proc.returncode})"
        time.sleep(0.2)
    if not marker.exists():
        try:
            os.killpg(proc.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        proc.wait()
        return False, "the driver never reached its crash checkpoint"
    try:
        os.killpg(proc.pid, signal.SIGKILL)
    except ProcessLookupError:
        pass
    proc.wait()
    marker.unlink(missing_ok=True)
    return True, "killed at the checkpoint"


def run_crash_campaign(args, cfg, live, manifest_path, treasury, anchor, out) -> dict[str, dict]:
    """One crash campaign feeds the four crash arms (the gate's "converge after injected crashes").

    Epoch 2 is a fresh manifest at a later anchor, so its payout is distinct from the clean epoch-1
    claim. The campaign kills the driver before the accept, then after the accept and before the
    claim, then twice more before the claim, and finally resumes to completion.
    """
    journal = out / "crash-journal.jsonl"
    results: dict[str, dict] = {}
    base = live_cmd(args, cfg, live, manifest_path, treasury, anchor, ["accept"], journal, out / "crash-results.json")
    marker = out / "crash-marker.json"

    # 1. Crash before the accept is submitted; the resumed run must land it exactly once.
    crashed, why = crash_driver(base + ["--crash-before", "accept", "--crash-marker", str(marker)], marker)
    resumed = run([
        *live_cmd(args, cfg, live, manifest_path, treasury, anchor, ["accept"], journal, out / "crash-results.json"),
        "--resume",
    ], cwd=ROOT)
    accepted = json.loads((out / "crash-results.json").read_text()).get("accept", {}).get("ok", False) if (out / "crash-results.json").exists() else False
    results["service-crash-before-accept"] = {
        "status": "pass" if crashed and resumed.returncode == 0 and accepted else "fail",
        "reason": f"{why}; resumed rc={resumed.returncode} accepted={accepted}",
    }

    # 2. Crash after the accept landed, before the claim; 3. repeat the loop twice; 4. resume.
    claim_base = live_cmd(args, cfg, live, manifest_path, treasury, anchor, ["claim"], journal, out / "crash-results.json")
    after_accept, why_after = crash_driver(claim_base + ["--crash-before", "claim", "--crash-marker", str(marker)], marker)
    repeated = []
    for _ in range(2):
        repeated.append(crash_driver(claim_base + ["--crash-before", "claim", "--crash-marker", str(marker)], marker))
    final = run([*claim_base, "--resume"], cwd=ROOT)
    claim_result = json.loads((out / "crash-results.json").read_text()).get("claim", {}) if (out / "crash-results.json").exists() else {}

    results["service-crash-after-accept-before-claim"] = {
        "status": "pass" if after_accept and final.returncode == 0 and claim_result.get("ok") else "fail",
        "reason": f"{why_after}; final rc={final.returncode} claim={claim_result.get('detail', '')[-200:]}",
    }
    results["repeated-crash-loop"] = {
        "status": "pass" if all(ok for ok, _ in repeated) and final.returncode == 0 and claim_result.get("ok") else "fail",
        "reason": f"two further kills: {[why for _, why in repeated]}; the resumed claim passed",
    }
    return results, claim_result


# -------------------------------------------------------------------------------------------------
# The gate
# -------------------------------------------------------------------------------------------------


def run_gate(args: argparse.Namespace) -> int:
    out = pathlib.Path(args.out)
    out.mkdir(parents=True, exist_ok=True)
    arms: dict[str, dict] = {}
    details: dict[str, object] = {}

    env = devnet_env(args)

    # 1. Build once and record the artefact.
    if not args.skip_build:
        built = devnet("build", env=env)
        arms["binary-recorded"] = {
            "status": "pass" if built.returncode == 0 else "fail",
            "reason": built.stderr[-500:] if built.returncode else "built",
        }
    digest = run(["docker", "image", "inspect", args.image, "--format", "{{.Id}}"])
    record = {"image": args.image, "image_id": digest.stdout.strip() if digest.returncode == 0 else ""}
    if digest.returncode != 0:
        arms.setdefault("binary-recorded", {"status": "fail", "reason": "image does not exist"})
        record["arms"] = arms
        record["verdict"] = verdict(arms)
        (out / "verdict.json").write_text(json.dumps(record, indent=2, sort_keys=True) + "\n")
        return 2
    if args.skip_build:
        # Reusing an image is still a recorded artefact: the digest is the pin, and the arm says the
        # run measured *this* image rather than a rebuild.
        arms["binary-recorded"] = {
            "status": "pass",
            "reason": f"reused image {args.image} at {record['image_id']}",
        }

    keys = "04f700a417754b775d95421973bdbdadb2d23c8a5af46f1829b1431f5c136e549e8a0d61aa0c793f1a614f8e437711c7758473c6ceb0859ac7e9e07911ca66b5c4,04dbe32c2062240a4ba0bcad01d7edd98c78b51c77765d5e1e5e9fa3743d2f12a1f82f42cd7dc4f41445979117d790f23e9b3d08d0aa06d527c236172043e747fc"

    # 2. **The zero-share negative control.** A project production genesis must refuse a zero share;
    #    the arm passes only when the refusal names that reason.
    zero = devnet(
        "up", "--validators", "1", "--fresh", "--production-genesis",
        "--developer-share", "0",
        env={**env, "DEVNET_PREFIX": f"{args.prefix}-zero"},
    )
    zero_text = zero.stdout + zero.stderr
    arms["zero-share-genesis-refused"] = {
        "status": "pass"
        if zero.returncode != 0 and "requires a non-zero --developer-share" in zero_text
        else "fail",
        "reason": zero_text[-500:],
    }
    # The refused node is still started by `up` (it dies on the share check); remove it so the
    # next campaign's zero control does not collide with the leftover container.
    devnet("down", "-v", env={**env, "DEVNET_PREFIX": f"{args.prefix}-zero"})

    # **The observer must serve the report API**: `getEventByHash` is gated on
    # `--api-enable-reporting`, which the per-container extra-flags hook carries.
    up_env = dict(env)
    for i in range(1, args.observers + 1):
        up_env[f"DEVNET_EXTRA_FLAGS_{args.prefix.replace('-', '_')}_observer_{i}"] = "--api-enable-reporting"
    up = devnet(
        "up", "--validators", str(args.validators), "--observers", str(args.observers), "--fresh",
        "--production-genesis", "--developer-share", str(args.developer_share),
        "--developer-reserve-keys", keys, "--developer-reserve-quorum", "2",
        env=up_env,
    )
    arms["production-genesis"] = {
        "status": "pass" if up.returncode == 0 else "fail",
        "reason": (up.stdout + up.stderr)[-800:] if up.returncode else "genesis accepted",
    }
    if up.returncode != 0:
        record["arms"] = arms
        record["verdict"] = verdict(arms)
        (out / "verdict.json").write_text(json.dumps(record, indent=2, sort_keys=True) + "\n")
        return 2

    # A production-genesis chain stops producing when no deploy arrives; the heartbeat is the
    # production-mode substitute for the dev-mode autopropose timer (see `Heartbeat`).
    heartbeat_term = ROOT / "examples" / "devrewards" / "gate" / "live_heartbeat.rho"
    heartbeat_term.parent.mkdir(parents=True, exist_ok=True)
    heartbeat_term.write_text('@"gate/heartbeat"!(true)\n')
    heartbeat = Heartbeat(
        env,
        f"{args.prefix}-validator-1",
        "devrewards/gate/live_heartbeat.rho",
        load_live().V0_PRIV,
    )
    heartbeat.start()

    ok, detail = wait_for_finality(time.time() + args.finality_timeout, env, args.prefix)
    arms["finality"] = {"status": "pass" if ok else "fail", "reason": detail}

    census_ok, census_rows, census_raw = node_census(args, env)
    (out / "node-census-initial.json").write_text(
        json.dumps({"ok": census_ok, "rows": census_raw}, indent=2, sort_keys=True) + "\n"
    )
    details["census_initial"] = census_rows

    # 3. The install is an ordinary deploy. Attestors are the first two validator keys.
    render = run(
        ["python3", str(INSTALL), "--attestor", keys.split(",")[0], "--attestor", keys.split(",")[1],
         "--threshold", "2"]
    )
    install_detail = ""
    treasury = None
    if render.returncode != 0:
        arms["install"] = {"status": "fail", "reason": render.stderr[-500:]}
    else:
        rendered = ROOT / "examples" / "devrewards" / "install.rendered.rho"
        rendered.write_text(render.stdout)
        deployed = devnet("deploy", "devrewards/install.rendered.rho", env=env)
        cfg = live_config(args)
        live = load_live()
        treasury = wait_published(cfg, "devrewards/treasury-address", args.finality_timeout)
        install_detail = (deployed.stdout + deployed.stderr)[-800:]
        arms["install"] = {
            "status": "pass" if deployed.returncode == 0 and treasury else "fail",
            "reason": f"{install_detail} treasury={treasury}",
        }

    if treasury:
        # 4. Fund the treasury: the reserve's quorum transfer (the fee-funded claim), then a top-up
        #    from the deployer's own vault. The 5% reserve is by construction a fraction of each
        #    burn, so it cannot cover the installer's own leaf; the top-up is stated, not hidden.
        live = load_live()
        reserve = reserve_uri()
        reserve_amount = None
        service_heights: list[int] = []
        if reserve:
            channel = f"gate/reserve-balance-{int(time.time() * 1_000_000)}"
            ok, _, _, height = deploy_gate(
                cfg, live, "reserve_balance", reserve_balance_term(reserve, channel), live.V0_PRIV
            )
            values = query_ints(cfg, channel) if ok else []
            reserve_amount = values[-1] if values else None
            if height is not None:
                service_heights.append(height)
        if reserve and reserve_amount:
            transfer_ok, transfer_detail, _, transfer_height = deploy_gate(
                cfg, live, "fund_a", reserve_transfer_term(reserve, treasury, reserve_amount), live.V0_PRIV
            )
            transfer_reply = query_ints(cfg, "gate/fund-a")
            nonce = transfer_reply[-1] if transfer_reply else 0
            # **The confirm is a distinct key's deploy**, so that key must be able to pay phlo.
            fund_ok, fund_detail, _, fund_height = deploy_gate(
                cfg, live, "fund_v1", fund_v1_term(live.V1_PUB, 10_000_000), live.V0_PRIV
            )
            confirm_ok, confirm_detail, _, confirm_height = deploy_gate(
                cfg, live, "fund_b",
                reserve_confirm_term(reserve, treasury, reserve_amount, nonce), live.V1_PRIV,
            )
            service_heights.extend(
                h for h in (transfer_height, fund_height, confirm_height) if h is not None
            )
            details["reserve_transfer"] = {
                "reserve_uri": reserve,
                "reserve_balance": reserve_amount,
                "transfer": transfer_detail,
                "fund_v1": fund_detail,
                "fund_v1_ok": fund_ok,
                "confirm": confirm_detail,
                "nonce": nonce,
                "status": "pass" if transfer_ok and fund_ok and confirm_ok else "fail",
            }
        else:
            details["reserve_transfer"] = {"status": "fail", "reason": "no reserve balance queried"}

        topup = args.topup
        topup_ok, topup_detail, _, topup_height = deploy_gate(
            cfg, live, "topup", topup_term(treasury, topup), live.V0_PRIV
        )
        register_ok, register_detail, _, register_height = deploy_gate(
            cfg, live, "register", register_term(live.TARGET), live.V0_PRIV
        )
        service_heights.extend(h for h in (topup_height, register_height) if h is not None)
        details["funding"] = {
            "topup": topup_detail,
            "topup_ok": topup_ok,
            "register": register_detail,
            "register_ok": register_ok,
        }

        # 5. One finalized anchor past every service deploy, then the independent observer export.
        port = args.http_base + 1000
        min_anchor = max(service_heights) if service_heights else 1
        anchor = wait_finalized_at_least(port, min_anchor, args.finality_timeout)
        manifest = None
        export = observer_export(args, out, 1, anchor) if anchor else None
        if export and "error" not in export:
            manifest, agreement = build_manifest(out, export, 1)
            details["observer"] = agreement
            arms["independent-observer-manifest"] = {
                "status": "pass" if agreement and agreement.get("agree") else "fail",
                "reason": json.dumps(agreement, sort_keys=True),
            }
        else:
            details["observer"] = export or {"error": "no finalized anchor"}
            arms["independent-observer-manifest"] = {
                "status": "fail",
                "reason": json.dumps(details["observer"], sort_keys=True)[-600:],
            }

        if manifest:
            before = target_balance(cfg, live)
            results = live.run_steps(
                cfg, manifest, treasury, anchor[0], anchor[1], list(live.STEP_ORDER),
                out / "live-results.json",
            )
            amount = next(item["amount"] for item in manifest["leaves"] if item["key"] == live.V0_PUB)
            after = target_balance(cfg, live)
            arms["inactive-pay-refused"] = {
                "status": "pass" if results.get("inactive", {}).get("ok") else "fail",
                "reason": results.get("inactive", {}).get("detail", "")[-400:],
            }
            arms["activation"] = {
                "status": "pass" if results.get("activate", {}).get("ok") else "fail",
                "reason": results.get("activate", {}).get("detail", "")[-400:],
            }
            paid_once = results.get("claim", {}).get("ok") and before is not None and after == before + amount
            arms["claim-once"] = {
                "status": "pass" if paid_once else "fail",
                "reason": f"amount={amount} before={before} after={after} claim={results.get('claim', {}).get('detail', '')[-200:]}",
            }
            arms["replayed-claim-refused"] = {
                "status": "pass" if results.get("replay", {}).get("ok") else "fail",
                "reason": results.get("replay", {}).get("detail", "")[-400:],
            }
            arms["conflicting-manifest-refused"] = {
                "status": "pass" if results.get("conflict", {}).get("ok") else "fail",
                "reason": results.get("conflict", {}).get("detail", "")[-400:],
            }

            # 6. A validator restart must neither duplicate nor lose the payout.
            balance_before_restart = target_balance(cfg, live)
            restart_base = last_finalized(port)
            stopped = devnet("stop", "3", env=env)
            started = devnet("start", "3", env=env)
            noop = live.write_term(cfg, "restart_noop", '@"gate/noop"!(true)')
            noop_ok, _, noop_detail, _ = live.deploy(cfg, noop, live.V0_PRIV, step="restart-noop")
            advanced = wait_finalized_at_least(
                port, (restart_base[0] if restart_base else anchor[0]) + 1, 120
            )
            balance_after_restart = target_balance(cfg, live)
            arms["restart-neither-duplicates-nor-loses"] = {
                "status": "pass"
                if stopped.returncode == 0 and started.returncode == 0 and noop_ok and advanced
                and balance_before_restart is not None
                and balance_after_restart == balance_before_restart
                else "fail",
                "reason": f"stop={stopped.returncode} start={started.returncode} noop={noop_detail} "
                f"finalized={advanced} balance {balance_before_restart}->{balance_after_restart}",
            }

            # 7. Cost benchmark: the identical no-op term twice, read from the block's DeployInfo.
            first_ok, first_cost, first_detail = block_cost(cfg, live, noop, "benchmark-1")
            second_ok, second_cost, second_detail = block_cost(cfg, live, noop, "benchmark-2")
            arms["benchmarks"] = {
                "status": "pass"
                if first_ok and second_ok and first_cost is not None and first_cost == second_cost
                else "fail",
                "reason": f"noop cost {first_cost} vs {second_cost} ({first_detail[-120:]}; {second_detail[-120:]})",
            }

            # 8. The crash campaign on a fresh epoch: one sequence feeds the four crash arms.
            campaign_anchor = wait_finalized_at_least(port, advanced[0] + 1 if advanced else anchor[0] + 1, 120)
            details["campaign_anchor"] = list(campaign_anchor) if campaign_anchor else None
            if campaign_anchor:
                export2 = observer_export(args, out, 2, campaign_anchor)
                manifest2 = None
                if export2 and "error" not in export2:
                    manifest2, agreement2 = build_manifest(out, export2, 2)
                    details["observer_epoch_2"] = agreement2
                else:
                    details["observer_epoch_2"] = export2 or {
                        "error": "the observer export returned nothing"
                    }
                if manifest2:
                    campaign_balance_before = target_balance(cfg, live)
                    crash_results, claim_result = run_crash_campaign(
                        args, cfg, live, out / "manifest-epoch-2.json", treasury, campaign_anchor, out
                    )
                    arms.update(crash_results)
                    amount2 = next(item["amount"] for item in manifest2["leaves"] if item["key"] == live.V0_PUB)
                    campaign_balance_after = target_balance(cfg, live)
                    replay2 = run([
                        *live_cmd(args, cfg, live, out / "manifest-epoch-2.json", treasury, campaign_anchor,
                                  ["replay"], out / "crash-journal.jsonl", out / "crash-replay.json"),
                        "--resume",
                    ], cwd=ROOT)
                    replay2_results = json.loads((out / "crash-replay.json").read_text()) if (out / "crash-replay.json").exists() else {}
                    exactly_once = (
                        campaign_balance_before is not None
                        and campaign_balance_after == campaign_balance_before + amount2
                        and replay2_results.get("replay", {}).get("ok")
                        and claim_result.get("ok")
                    )
                    arms["payments-exactly-once-after-crashes"] = {
                        "status": "pass" if exactly_once else "fail",
                        "reason": f"epoch-2 amount={amount2} balance {campaign_balance_before}->"
                        f"{campaign_balance_after} replay={replay2_results.get('replay', {}).get('detail', '')[-160:]}",
                    }
                else:
                    for arm in ("service-crash-before-accept", "service-crash-after-accept-before-claim",
                                "repeated-crash-loop", "payments-exactly-once-after-crashes"):
                        arms[arm] = {"status": "not-run", "reason": "no epoch-2 manifest for the crash campaign"}
            else:
                for arm in ("service-crash-before-accept", "service-crash-after-accept-before-claim",
                            "repeated-crash-loop", "payments-exactly-once-after-crashes"):
                    arms[arm] = {"status": "not-run", "reason": "no later finalized anchor for the crash campaign"}
        else:
            for arm in ("inactive-pay-refused", "activation", "claim-once", "replayed-claim-refused",
                        "conflicting-manifest-refused", "restart-neither-duplicates-nor-loses",
                        "benchmarks", "service-crash-before-accept", "service-crash-after-accept-before-claim",
                        "repeated-crash-loop", "payments-exactly-once-after-crashes"):
                arms.setdefault(arm, {"status": "not-run", "reason": "no manifest was built"})

    # 9. The post-activation census is the arm's measurement: one protocol identity and one finalized
    #    block on every validator, after the whole campaign.
    # **Converge before measuring.** The last finalized block reaches the validators a moment apart,
    # so an instantaneous comparison reads a transient skew as a disagreement. Keep producing while
    # polling (an idle chain would leave the skew frozen), then stop the heartbeat after agreement.
    census_deadline = time.time() + 120
    census_ok, census_rows, census_raw = node_census(args, env)
    while not census_ok and time.time() < census_deadline:
        time.sleep(5)
        census_ok, census_rows, census_raw = node_census(args, env)
    heartbeat.halt()
    (out / "node-census.json").write_text(
        json.dumps({"ok": census_ok, "rows": census_raw}, indent=2, sort_keys=True) + "\n"
    )
    arms["one-protocol-version-and-finalized-state"] = {
        "status": "pass" if census_ok else "fail",
        "reason": json.dumps(census_rows, sort_keys=True),
    }

    # 10. Every arm that could not run is recorded honestly.
    for arm in REQUIRED_ARMS:
        if arm in arms:
            continue
        arms[arm] = {"status": "not-run", "reason": "the arm did not run in this campaign"}

    record["arms"] = arms
    record["details"] = details
    record["verdict"] = verdict(arms)
    (out / "verdict.json").write_text(json.dumps(record, indent=2, sort_keys=True) + "\n")
    return 0 if record["verdict"]["result"] == "pass" else 1


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)
    sub.add_parser("self-test")
    p_run = sub.add_parser("run")
    p_run.add_argument("--image", default="rnode:devrewards")
    p_run.add_argument("--out", default="/tmp/g655")
    p_run.add_argument("--skip-build", action="store_true")
    p_run.add_argument("--validators", type=int, default=4)
    p_run.add_argument("--observers", type=int, default=1)
    p_run.add_argument("--developer-share", type=int, default=500)
    # Enough to pay two epochs' leaves (epoch 1 and the crash campaign's epoch 2); the reserve alone
    # is a fraction of the installer's burn and cannot cover the installer's own leaf.
    p_run.add_argument("--topup", type=int, default=1_000_000)
    p_run.add_argument("--finality-timeout", type=int, default=300)
    p_run.add_argument("--prefix", default="devnet")
    p_run.add_argument("--grpc-base", type=int, default=40402)
    p_run.add_argument("--http-base", type=int, default=40403)
    p_run.add_argument("--admin-base", type=int, default=40405)
    args = parser.parse_args(argv)
    if args.command == "self-test":
        self_test()
        return 0
    return run_gate(args)


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
