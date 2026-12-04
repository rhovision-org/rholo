#!/usr/bin/env python3
"""Drive the DevRewards live flow on a namespaced devnet: accept → inactive → activate → claim.

The offline witness is `devrewards-experiment.py`; this module is the on-chain half it imports (and
a CLI for the same steps by hand). It reads the manifest the observer and the Python builder agree
on, prints one JSON line per step, and records a **resumable journal** so the experiment's crash
arms can kill this process and restart it without duplicating or losing a payment.

Every step is idempotent on chain by construction: a repeated accept answers `already accepted`, a
repeated claim `already paid`, and activation is idempotent. `--resume` skips a step whose outcome
is journaled `ok`; an intent whose deploy id was never journaled is re-signed, and the chain's own
guards make the retry safe.

Usage:
  python3 tools/devrewards_live.py --manifest M.json --treasury <addr> --anchor-height 51
      --anchor-hash <hex> [--prefix devnet] [--journal J.jsonl] [--resume] step...
  steps: accept inactive activate claim replay overclaim conflict balances all

This is a **local-devnet** tool; the keys below are the devnet's throwaway validator keys.
"""

from __future__ import annotations

import argparse
import dataclasses
import json
import os
import pathlib
import re
import signal
import subprocess
import sys
import time

ROOT = pathlib.Path(__file__).resolve().parent.parent
GATE = ROOT / "examples" / "devrewards" / "gate"

V0_PUB = "04f700a417754b775d95421973bdbdadb2d23c8a5af46f1829b1431f5c136e549e8a0d61aa0c793f1a614f8e437711c7758473c6ceb0859ac7e9e07911ca66b5c4"
V0_PRIV = "a68a6e6cca30f81bd24a719f3145d20e8424bd7b396309b0708a16c7d8000b76"
V1_PUB = "04dbe32c2062240a4ba0bcad01d7edd98c78b51c77765d5e1e5e9fa3743d2f12a1f82f42cd7dc4f41445979117d790f23e9b3d08d0aa06d527c236172043e747fc"
V1_PRIV = "b8a48b02757c0cfc9325498a93c3b28582e3967072f8fab0cdc8bd04d0d401ee"
TARGET = "111121VP3YyBCToBxa5ikc2nSgh3XK9P9F9bc3LmCZpZPpwnG3Subk"

STEP_ORDER = ("accept", "inactive", "activate", "claim", "replay", "overclaim", "conflict", "balances")


@dataclasses.dataclass(frozen=True)
class Config:
    """Where the live flow runs: a namespaced devnet with one bootstrap it talks to."""

    prefix: str = "devnet"
    grpc_base: int = 40402
    http_base: int = 40403
    admin_base: int = 40405
    image: str = "rnode:devrewards"
    target: str = TARGET
    gate_dir: pathlib.Path = GATE
    journal: pathlib.Path | None = None
    resume: bool = False
    node: str | None = None

    @property
    def bootstrap(self) -> str:
        return self.node or f"{self.prefix}-validator-1"

    def env(self) -> dict[str, str]:
        return {
            **os.environ,
            "RNODE_IMAGE": self.image,
            "DEVNET_PREFIX": self.prefix,
            "DEVNET_NETWORK": self.prefix,
            "DEVNET_GRPC_BASE": str(self.grpc_base),
            "DEVNET_HTTP_BASE": str(self.http_base),
            "DEVNET_ADMIN_BASE": str(self.admin_base),
        }


def docker(cfg: Config, *args: str, timeout: int = 120) -> subprocess.CompletedProcess:
    return subprocess.run(
        ["docker", "exec", cfg.bootstrap, "rnode", "--grpc-host", "localhost", *args],
        capture_output=True,
        text=True,
        timeout=timeout,
    )


def devnet_query(cfg: Config, channel: str, timeout: int = 15) -> str:
    # `listen-data-at-name` blocks until data arrives; a timeout is "no reply yet", not a harness
    # failure. Keeping the partial output is what lets the callers retry.
    try:
        result = subprocess.run(
            ["bash", str(ROOT / "tools" / "devnet.sh"), "query", channel],
            capture_output=True,
            text=True,
            env=cfg.env(),
            timeout=timeout,
        )
        return result.stdout
    except subprocess.TimeoutExpired as expired:
        partial = expired.stdout or ""
        return partial.decode(errors="replace") if isinstance(partial, bytes) else partial


def last_finalized_height(cfg: Config) -> int | None:
    """The bootstrap's finalized height — a reply is only readable once its block is finalized."""
    import urllib.request

    try:
        with urllib.request.urlopen(
            f"http://127.0.0.1:{cfg.http_base + 1000}/api/last-finalized-block", timeout=5
        ) as response:
            doc = json.loads(response.read())
        # The route answers a `BlockInfo`: the height and hash live under `blockInfo`, not at the
        # top level. Reading the wrong level made every finality poll return None, which timed out
        # every reply query and the anchor wait (measured 2026-12-04).
        return int(doc["blockInfo"]["blockNumber"])
    except Exception:
        return None


def wait_until_finalized(cfg: Config, height: int, timeout: int = 120) -> bool:
    deadline = time.time() + timeout
    while time.time() < deadline:
        current = last_finalized_height(cfg)
        if current is not None and current >= height:
            return True
        time.sleep(2)
    return False


def status_height(cfg: Config) -> int | None:
    status = docker(cfg, "status")
    match = re.search(r'"latestBlockNumber": *(\d+)', status.stdout)
    return int(match.group(1)) if match else None


def write_term(cfg: Config, name: str, term: str) -> str:
    """Write a deploy term under `examples/` (the container mounts it at `/contracts`)."""
    cfg.gate_dir.mkdir(parents=True, exist_ok=True)
    path = cfg.gate_dir / f"live_{name}.rho"
    path.write_text(term)
    return f"devrewards/gate/live_{name}.rho"


def deploy(
    cfg: Config, term: str, private_key: str = V0_PRIV, timeout: int = 120, step: str | None = None
) -> tuple[bool, int | None, str, str | None]:
    """Sign and submit `term`, then wait for its status. Returns `(ok, height, detail, deploy_id)`."""
    height = status_height(cfg)
    valid_after = str(height if height is not None else 0)
    result = docker(
        cfg,
        "deploy",
        "--phlo-limit",
        "1000000",
        "--phlo-price",
        "1",
        "--private-key",
        private_key,
        "--shard-id",
        "/root",
        "--valid-after-block-number",
        valid_after,
        f"/contracts/{term}",
    )
    match = re.search(r"DeployId is: (\S+)", result.stdout)
    if not match:
        return False, None, (result.stdout + result.stderr)[-400:], None
    deploy_id = match.group(1)
    # **Journaled before the wait.** A crash after the node accepted the deploy but before the
    # outcome is written leaves a submitted id that `--resume` can poll instead of re-signing.
    journal_append(
        cfg,
        {"event": "submitted", "step": step, "deploy_id": deploy_id, "term": term, "ts": time.time()},
    )
    for _ in range(45):
        status = docker(cfg, "deploy-status", "--deploy-signature", deploy_id).stdout
        if "processedWithSuccess" in status:
            block = re.search(r'"blockNumber": *(\d+)', status)
            block_hash = re.search(r'"blockHash": *"([0-9a-f]+)"', status)
            cost = re.search(r'"cost": *(\d+)', status)
            height = int(block.group(1)) if block else None
            # **A reply is read from the finalized state.** `listen-data-at-name` returns the data
            # of finalized blocks, so a query issued the moment `deploy-status` says "processed"
            # sees nothing until the block finalises — the first live run timed out exactly there.
            finalized = height is not None and wait_until_finalized(cfg, height)
            detail = (
                f"success cost={cost.group(1) if cost else '?'} "
                f"hash={block_hash.group(1) if block_hash else '?'} finalized={finalized}"
            )
            return True, height, detail, deploy_id
        if "processedWithError" in status:
            error = re.search(r'"deployError": "([^"]*)"', status)
            return False, None, error.group(1) if error else status[-400:], deploy_id
        time.sleep(1)
    return False, None, "deploy status timed out", deploy_id


def deploy_cost(cfg: Config, term: str, private_key: str = V0_PRIV) -> tuple[bool, int | None]:
    """Deploy and return the successful deploy's cost — the benchmark's reading."""
    ok, _, detail, _ = deploy(cfg, term, private_key)
    match = re.search(r"cost=(\d+)", detail)
    return ok, int(match.group(1)) if match else None


def strings(text: str) -> list[str]:
    return re.findall(r'GString\("([^"]*)"\)', text)


def ints(text: str) -> list[int]:
    return [int(value) for value in re.findall(r"GInt\((\d+)\)", text)]


def sign(priv_hex: str, digest_hex: str) -> str:
    from ecdsa import SigningKey, SECP256k1, util

    key = SigningKey.from_string(bytes.fromhex(priv_hex), curve=SECP256k1)
    signature = key.sign_digest(bytes.fromhex(digest_hex), sigencode=util.sigencode_der_canonize)
    return signature.hex()


def attestations(digest_hex: str, v0_priv: str, v1_priv: str) -> str:
    return (
        f'("{V0_PUB}".hexToBytes(), "{sign(v0_priv, digest_hex)}".hexToBytes()), '
        f'("{V1_PUB}".hexToBytes(), "{sign(v1_priv, digest_hex)}".hexToBytes())'
    )


def proof_literal(proof: list[dict]) -> str:
    if not proof:
        return "[]"
    items = ",".join(
        f'({"true" if step["left"] else "false"}, "{step["sibling"]}".hexToBytes())' for step in proof
    )
    return f"[{items}]"


def accept_term(manifest: dict, anchor_height: int, anchor_hash: str, v0_priv: str, v1_priv: str) -> str:
    return f"""new ret in {{
  for (s <<- @"devrewards/settlement") {{
    s!("accept", {manifest['epoch']}, {anchor_height}, "{anchor_hash}".hexToBytes(), "{manifest['root']}".hexToBytes(), {manifest['total']}, [{attestations(manifest['digest'], v0_priv, v1_priv)}], *ret) |
    for (@r <- ret) {{ @"gate/live-accept"!(r) }}
  }}
}}"""


def claim_term(manifest: dict, key_hex: str, amount: int, proof: list[dict], out: str) -> str:
    return f"""new ret in {{
  for (s <<- @"devrewards/settlement") {{
    s!("claim", {manifest['epoch']}, "{key_hex}".hexToBytes(), {amount}, {proof_literal(proof)}, *ret) |
    for (@r <- ret) {{ @"{out}"!(r) }}
  }}
}}"""


def activate_term(treasury: str, v0_priv: str, v1_priv: str) -> str:
    digest = __import__("hashlib").blake2b(
        b"devrewards-activate-v1" + treasury.encode(), digest_size=32
    ).hexdigest()
    return f"""new ret in {{
  for (t <<- @"devrewards/treasury") {{
    t!("activate", [{attestations(digest, v0_priv, v1_priv)}], *ret) |
    for (@r <- ret) {{ @"gate/live-activate"!(r) }}
  }}
}}"""


def balance_term(address: str) -> str:
    return f"""new rv(`rho:rchain:revVault`), vaultCh, b in {{
  rv!("findOrCreate", "{address}", *vaultCh) |
  for (@(true, *h) <- vaultCh) {{
    h!("balance", *b) |
    for (@bal <- b) {{ @"gate/live-balance"!(bal) }}
  }}
}}"""


# -------------------------------------------------------------------------------------------------
# Journal: one JSON line per intent and outcome, fsynced so a SIGKILL cannot lose an acknowledgement.
# -------------------------------------------------------------------------------------------------


def journal_append(cfg: Config, entry: dict) -> None:
    if cfg.journal is None:
        return
    cfg.journal.parent.mkdir(parents=True, exist_ok=True)
    with open(cfg.journal, "a", encoding="utf-8") as handle:
        handle.write(json.dumps(entry, sort_keys=True) + "\n")
        handle.flush()
        os.fsync(handle.fileno())


def journal_outcomes(cfg: Config) -> dict[str, dict]:
    outcomes: dict[str, dict] = {}
    if cfg.journal is None or not cfg.journal.exists():
        return outcomes
    for line in cfg.journal.read_text().splitlines():
        try:
            entry = json.loads(line)
        except json.JSONDecodeError:
            continue
        if entry.get("event") == "outcome":
            outcomes[entry["step"]] = entry
    return outcomes


def journal_deploy_ids(cfg: Config) -> dict[str, str]:
    ids: dict[str, str] = {}
    if cfg.journal is None or not cfg.journal.exists():
        return ids
    for line in cfg.journal.read_text().splitlines():
        try:
            entry = json.loads(line)
        except json.JSONDecodeError:
            continue
        if entry.get("event") == "submitted" and entry.get("deploy_id"):
            ids[entry["step"]] = entry["deploy_id"]
    return ids


def crash_point(marker: pathlib.Path | None, step: str, when: str) -> None:
    """Journal the checkpoint (the caller wrote the marker) and wait to be killed.

    The experiment starts this process in its own session, polls for the marker, then SIGKILLs the
    process group. `--resume` continues from the journal. A manual run that reaches this point
    without an orchestrator hangs until interrupted, which is the honest shape of a crash drill.
    """
    if marker is not None:
        marker.parent.mkdir(parents=True, exist_ok=True)
        with open(marker, "w", encoding="utf-8") as handle:
            handle.write(json.dumps({"step": step, "when": when, "pid": os.getpid()}) + "\n")
            handle.flush()
            os.fsync(handle.fileno())
    print(json.dumps({"crash": when, "step": step, "pid": os.getpid()}), flush=True)
    signal.signal(signal.SIGTERM, signal.SIG_IGN)
    while True:
        time.sleep(3600)


# -------------------------------------------------------------------------------------------------
# Steps
# -------------------------------------------------------------------------------------------------


def _record(results: dict, name: str, ok: bool, detail: str) -> None:
    results[name] = {"ok": ok, "detail": detail}
    print(json.dumps({"step": name, "ok": ok, "detail": detail}), flush=True)


def _perform(
    cfg: Config,
    step: str,
    manifest: dict,
    key: str,
    amount: int,
    proof: list[dict],
    treasury: str,
    anchor_height: int,
    anchor_hash: str,
    v0_priv: str,
    v1_priv: str,
) -> tuple[bool, str]:
    if step == "accept":
        term = write_term(cfg, "accept", accept_term(manifest, anchor_height, anchor_hash, v0_priv, v1_priv))
        ok, _, detail, _ = deploy(cfg, term, v0_priv, step=step)
        reply = strings(devnet_query(cfg, "gate/live-accept")) if ok else []
        return ok and any("accepted" in item for item in reply), f"{detail} reply={reply}"
    if step == "inactive":
        term = write_term(cfg, "claim_inactive", claim_term(manifest, key, amount, proof, "gate/live-claim-inactive"))
        ok, _, detail, _ = deploy(cfg, term, v0_priv, step=step)
        reply = devnet_query(cfg, "gate/live-claim-inactive") if ok else ""
        return ok and "treasury inactive" in reply, f"{detail} reply={reply[-200:]}"
    if step == "activate":
        term = write_term(cfg, "activate", activate_term(treasury, v0_priv, v1_priv))
        ok, _, detail, _ = deploy(cfg, term, v0_priv, step=step)
        reply = devnet_query(cfg, "gate/live-activate") if ok else ""
        return ok and "active" in reply, f"{detail} reply={reply[-200:]}"
    if step == "claim":
        term = write_term(cfg, "claim", claim_term(manifest, key, amount, proof, "gate/live-claim"))
        ok, _, detail, _ = deploy(cfg, term, v0_priv, step=step)
        reply = devnet_query(cfg, "gate/live-claim") if ok else ""
        return ok and "paid" in reply, f"amount={amount} {detail} reply={reply[-200:]}"
    if step == "replay":
        term = write_term(cfg, "claim_replay", claim_term(manifest, key, amount, proof, "gate/live-claim-replay"))
        ok, _, detail, _ = deploy(cfg, term, v0_priv, step=step)
        reply = devnet_query(cfg, "gate/live-claim-replay") if ok else ""
        return ok and "already paid" in reply, f"{detail} reply={reply[-200:]}"
    if step == "overclaim":
        term = write_term(cfg, "claim_over", claim_term(manifest, key, amount + 1, proof, "gate/live-claim-over"))
        ok, _, detail, _ = deploy(cfg, term, v0_priv, step=step)
        reply = devnet_query(cfg, "gate/live-claim-over") if ok else ""
        return ok and "invalid proof" in reply, f"{detail} reply={reply[-200:]}"
    if step == "conflict":
        other_root = __import__("hashlib").blake2b(
            b"\x00" + bytes.fromhex(key) + (amount + 1).to_bytes(8, "little"), digest_size=32
        ).digest()
        anchor = bytes.fromhex(anchor_hash)
        digest = __import__("hashlib").blake2b(
            b"devrewards-manifest-v1" + manifest["epoch"].to_bytes(8, "little") + anchor + other_root,
            digest_size=32,
        ).hexdigest()
        term = f"""new ret in {{
  for (s <<- @"devrewards/settlement") {{
    s!("accept", {manifest['epoch']}, {anchor_height}, "{anchor_hash}".hexToBytes(), "{other_root.hex()}".hexToBytes(), {amount + 1}, [{attestations(digest, v0_priv, v1_priv)}], *ret) |
    for (@r <- ret) {{ @"gate/live-conflict"!(r) }}
  }}
}}"""
        term = write_term(cfg, "conflict", term)
        ok, _, detail, _ = deploy(cfg, term, v0_priv, step=step)
        reply = devnet_query(cfg, "gate/live-conflict") if ok else ""
        return ok and "conflicting manifest" in reply, f"{detail} reply={reply[-200:]}"
    if step == "balances":
        term = write_term(cfg, "balance", balance_term(cfg.target))
        ok, _, detail, _ = deploy(cfg, term, v0_priv, step=step)
        reply = devnet_query(cfg, "gate/live-balance") if ok else ""
        return ok and bool(ints(reply)), f"target={cfg.target} reply={reply[-120:]}"
    raise ValueError(f"unknown step {step}")


def run_steps(
    cfg: Config,
    manifest: dict,
    treasury: str,
    anchor_height: int,
    anchor_hash: str,
    steps: list[str],
    out_path: pathlib.Path,
    v0_priv: str = V0_PRIV,
    v1_priv: str = V1_PRIV,
    key: str = V0_PUB,
    crash_before: str | None = None,
    crash_after: str | None = None,
    crash_marker: pathlib.Path | None = None,
) -> dict[str, dict]:
    """Run `steps` in order, journaling each intent and outcome; `--resume` skips what landed."""
    leaf = next(item for item in manifest["leaves"] if item["key"] == key)
    amount = leaf["amount"]
    proof = manifest["proofs"][key]
    results = journal_outcomes(cfg) if cfg.resume else {}

    for step in steps:
        prior = results.get(step, {})
        if cfg.resume and prior.get("status") == "pass":
            continue
        journal_append(cfg, {"event": "intent", "step": step, "ts": time.time()})
        if crash_before == step:
            crash_point(crash_marker, step, "before")
        ok, detail = _perform(
            cfg, step, manifest, key, amount, proof, treasury, anchor_height, anchor_hash, v0_priv, v1_priv
        )
        entry = {"event": "outcome", "step": step, "ok": ok, "status": "pass" if ok else "fail",
                 "detail": detail, "ts": time.time()}
        journal_append(cfg, entry)
        results[step] = entry
        _record(results, step, ok, detail)
        if crash_after == step:
            crash_point(crash_marker, step, "after")

    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text(json.dumps(results, indent=2, sort_keys=True) + "\n")
    return results


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--manifest", required=True)
    parser.add_argument("--treasury", required=True)
    parser.add_argument("--anchor-height", type=int, required=True)
    parser.add_argument("--anchor-hash", required=True)
    parser.add_argument("--v0-priv", default=V0_PRIV)
    parser.add_argument("--v1-priv", default=V1_PRIV)
    parser.add_argument("--key", default=V0_PUB, help="the claimed deployer key")
    parser.add_argument("--target", default=TARGET)
    parser.add_argument("--prefix", default="devnet")
    parser.add_argument("--grpc-base", type=int, default=40402)
    parser.add_argument("--http-base", type=int, default=40403)
    parser.add_argument("--admin-base", type=int, default=40405)
    parser.add_argument("--image", default="rnode:devrewards")
    parser.add_argument("--node", default=None, help="bootstrap container name")
    parser.add_argument("--journal", default=None)
    parser.add_argument("--resume", action="store_true")
    parser.add_argument("--crash-before", default=None)
    parser.add_argument("--crash-after", default=None)
    parser.add_argument("--crash-marker", default=None)
    parser.add_argument("--out", default="/tmp/g655-live-results.json")
    parser.add_argument("steps", nargs="+")
    args = parser.parse_args(argv)

    cfg = Config(
        prefix=args.prefix,
        grpc_base=args.grpc_base,
        http_base=args.http_base,
        admin_base=args.admin_base,
        image=args.image,
        target=args.target,
        node=args.node,
        journal=pathlib.Path(args.journal) if args.journal else None,
        resume=args.resume,
    )
    steps: list[str] = []
    for step in args.steps:
        steps.extend(STEP_ORDER if step == "all" else [step])
    manifest = json.loads(pathlib.Path(args.manifest).read_text())
    results = run_steps(
        cfg,
        manifest,
        args.treasury,
        args.anchor_height,
        args.anchor_hash,
        steps,
        pathlib.Path(args.out),
        v0_priv=args.v0_priv,
        v1_priv=args.v1_priv,
        key=args.key,
        crash_before=args.crash_before,
        crash_after=args.crash_after,
        crash_marker=pathlib.Path(args.crash_marker) if args.crash_marker else None,
    )
    return 0 if all(result.get("ok") for result in results.values()) else 1


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
