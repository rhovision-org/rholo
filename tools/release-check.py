#!/usr/bin/env python3
"""Run, inspect and record the seven release-claim tests.

    python3 tools/release-check.py list
    python3 tools/release-check.py run --claim RC-1 --env local
    python3 tools/release-check.py run --claim RC-1 --env public --public-manifest plan.json
    python3 tools/release-check.py check --claim RC-1 --record target/release-claims/RC-1
    python3 tools/release-check.py record --claim RC-1 --env local --record target/release-claims/RC-1
    python3 tools/release-check.py --assert-ready --source-sha SHA --binary-sha256 DIGEST --previous-binary-sha256 DIGEST

A claim's reading is `safe`, `unsafe-point`, `model-incomplete`, `evidence-insufficient`,
`precondition` or `not-observed`, per environment. It is derived from the newest committed record
under `spec/audit/evidence/` by re-running the claim test's own `check(record)` and reading the
decision traces; `target/` runs are shown as scratch and never make the tracker ready. Each reading
carries the action that closes it. Nothing about a reading is authored.
"""
from __future__ import annotations

import argparse
import datetime
import fcntl
import importlib.util
import json
import os
import re
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
AUDIT = ROOT / "spec" / "audit"
CLAIMS = AUDIT / "release-claims.json"
EVIDENCE = AUDIT / "evidence"
SCRATCH = ROOT / "target" / "release-claims"
# The operator writes runs under several roots; a newer failing scratch record must be visible in
# `list`, or a stale committed `safe` record hides it (F20).
SCRATCH_ROOTS = (SCRATCH, ROOT / "target" / "final" / "run", ROOT / "target" / "arms" / "run")
ENVIRONMENTS = ("local", "public")


def _load(path: Path, name: str):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def builder():
    return _load(ROOT / "tools" / "build-mainnet-gates.py", "build_mainnet_gates")


def claims() -> list[dict]:
    return json.loads(CLAIMS.read_text())["claims"]


def claim_row(ident: str) -> dict:
    for row in claims():
        if row["id"] == ident:
            return row
    raise SystemExit(f"unknown claim {ident}")


def module_for(row: dict):
    return builder().claim_module(row)


def newest(rows: list[dict], ident: str, arm: str, root: Path):
    candidates = [row for row in rows
                  if row.get("claim_id") == ident
                  and (row.get("arm") or row.get("environment")) == arm
                  and Path(row.get("_path", "")).is_relative_to(root)]
    if not candidates:
        return None
    return max(candidates, key=lambda row: str(row.get("finished_at") or ""))


def statuses(roots=(EVIDENCE,)) -> dict:
    """Per claim and environment: the newest record's verdict, from its own predicate."""
    derive = builder().derive_claim
    out = {}
    for row in claims():
        derived = derive(row, roots)
        out[row["id"]] = derived
    return out


def cmd_list(args) -> int:
    committed = statuses((EVIDENCE,))
    scratch = statuses((EVIDENCE, *SCRATCH_ROOTS))
    print(f"{'claim':6} {'arm':14} {'env':7} {'reading':28}  test")
    ready = True
    for row in claims():
        for arm in row["arms"]:
            entry = committed[row["id"]][arm["id"]]
            state = (entry.get("action") or {}).get("reading") or "not-observed"
            scratch_entry = scratch[row["id"]][arm["id"]]
            if (scratch_entry.get("record") or "").startswith("target/"):
                state += "*"
            if arm.get("required", True) and not state.startswith("safe"):
                ready = False
            pin = (entry.get("source_sha") or "")[:7]
            reading = f"{state}{('@' + pin) if pin and state.startswith('safe') else ''}"
            print(f"{row['id']:6} {arm['id']:14} {arm['environment']:7} "
                  f"{reading:28}  {row['test']}")
    print(f"\n{'RELEASE_CLAIMS_READY' if ready else 'RELEASE_CLAIMS_NOT_READY'} "
          f"(* = a newer scratch record exists; it does not count)")
    if args.json:
        print(json.dumps({"committed": committed, "scratch": scratch,
                          "ready": ready}, indent=2, sort_keys=True))
    return 0 if ready else 3


def cmd_run(args) -> int:
    row = claim_row(args.claim)
    arm_id = args.arm or args.env or "local"
    arm = next((entry for entry in row["arms"] if entry["id"] == arm_id), None)
    if arm is None:
        raise SystemExit(f"{row['id']}: unknown arm {arm_id!r}; "
                         f"expected one of {[entry['id'] for entry in row['arms']]}")
    environment = arm["environment"]
    out = Path(args.out or (SCRATCH / args.claim / arm_id))
    command = [sys.executable, str(ROOT / row["test"]), "--env", environment,
               "--arm", arm_id, "--out", str(out)]
    if args.public_manifest:
        command += ["--public-manifest", args.public_manifest]
    if getattr(args, "campaign_result", None):
        command += ["--campaign-result", args.campaign_result]
    if getattr(args, "head", None):
        command += ["--head", args.head]
    if args.old_image:
        command += ["--old-image", args.old_image]
    if args.keep:
        command.append("--keep")
    if getattr(args, "rehearse", False):
        command.append("--rehearse")
    env = dict(os.environ)
    if getattr(args, "allow_dirty", False):
        env["RELEASE_ALLOW_DIRTY"] = "1"
    result = subprocess.run(command, cwd=ROOT, text=True, env=env)
    print(f"record: {out / 'claim.json'}")
    return result.returncode


def cmd_check(args) -> int:
    row = claim_row(args.claim)
    path = Path(args.record)
    record_path = path / "claim.json" if path.is_dir() else path
    record = json.loads(record_path.read_text())
    verdict, reasons = module_for(row).check(record)
    print(json.dumps({"claim": row["id"], "verdict": verdict, "reasons": reasons,
                      "record": str(record_path)}, indent=2, sort_keys=True))
    return {"pass": 0, "fail": 1, "not run": 3}.get(verdict, 1)


def cmd_record(args) -> int:
    row = claim_row(args.claim)
    run_dir = Path(args.record)
    record_path = run_dir / "claim.json" if run_dir.is_dir() else run_dir
    record = json.loads(record_path.read_text())
    if record.get("rehearsal") is True:
        print(json.dumps({"result": "REFUSED",
                          "error": "a rehearsal record is not evidence; run the public arm on "
                                   "the four-host fleet"}, sort_keys=True))
        return 2
    verdict, reasons = module_for(row).check(record)
    # A `not run` record is packed as INCONCLUSIVE: the reason it could not run is itself a
    # retained observation, and the tracker must be able to show which precondition blocked it.
    evidence_verdict = {"pass": "PASS", "fail": "FAIL"}.get(verdict, "INCONCLUSIVE")
    provenance = record.get("provenance") or {}
    arm_id = args.arm or record.get("arm") or record.get("environment") or args.env or "local"
    destination = Path(args.into) if args.into else (
        EVIDENCE / f"{row['id'].lower().replace('-', '')}-{arm_id}-"
                  f"{(record.get('finished_at') or '')[:10].replace('-', '')}-"
                  f"{(provenance.get('source_sha') or '0000000')[:7]}")
    if destination.exists():
        print(json.dumps({"result": "REFUSED", "error": f"{destination} already exists"},
                         sort_keys=True))
        return 2
    command = [sys.executable, str(ROOT / "tools" / "evidence-pack.py"), "pack",
               "--run-dir", str(run_dir if run_dir.is_dir() else run_dir.parent),
               "--record", str(destination), "--gate-id", row["id"],
               "--verdict", evidence_verdict,
               "--locality", record.get("locality") or "local-devnet"]
    if provenance.get("source_sha"):
        command += ["--source-sha", provenance["source_sha"]]
    if provenance.get("binary_sha256"):
        command += ["--binary-sha256", provenance["binary_sha256"]]
    result = subprocess.run(command, cwd=ROOT, text=True)
    if result.returncode:
        return result.returncode
    print(f"recorded: {destination} ({verdict})")
    return 0


def cmd_assert_ready(args) -> int:
    candidate = {
        "source_sha": args.source_sha,
        "binary_sha256": args.binary_sha256,
    }
    current = statuses((EVIDENCE,))
    not_ready = []
    for row in claims():
        for arm in row["arms"]:
            if not arm.get("required", True):
                continue
            entry = current[row["id"]][arm["id"]]
            arm_name = f"{row['id']}/{arm['id']}"
            if (entry.get("status") or "not run") != "pass":
                not_ready.append(f"{arm_name}={entry.get('status') or 'not run'}")
                continue
            expected_pins = candidate
            if row["id"] == "RC-7":
                expected_pins = {
                    **candidate,
                    "old_binary_sha256": args.previous_binary_sha256,
                    "new_binary_sha256": args.binary_sha256,
                }
            for field, expected in expected_pins.items():
                observed = entry.get(field)
                if observed != expected:
                    not_ready.append(
                        f"{arm_name}: {field} expected {expected}, observed {observed or 'missing'}")
    token = "RELEASE_CLAIMS_NOT_READY" if not_ready else "RELEASE_CLAIMS_READY"
    print(token)
    for line in not_ready:
        print(f"  {line}")
    return 3 if not_ready else 0


CAMPAIGN_GROUPS = (
    {"name": "rc1-local", "arms": [("RC-1", "local")]},
    {"name": "rc2-local", "arms": [("RC-2", "local")]},
    {"name": "stall", "arms": [("RC-2", "stall-denominator"), ("RC-3", "stall-episode")]},
    {"name": "rc3-local", "arms": [("RC-3", "local")]},
    {"name": "rc4-local", "arms": [("RC-4", "local")]},
    {"name": "bond-leave", "arms": [("RC-1", "bond-leave"), ("RC-2", "validator-set"),
                                    ("RC-4", "returner")]},
    {"name": "rc5-local", "arms": [("RC-5", "local")]},
    {"name": "rc5-transport", "arms": [("RC-5", "transport")]},
    {"name": "rc6-local", "arms": [("RC-6", "local")]},
)


def wait_for_environment(common, budget: float) -> list[str]:
    """Wait out a transient load/residue spike, then report what remains.

    The gate must not end a three-attempt campaign because another process spiked the host for a
    minute. It waits up to the pre-registered budget, polling; only a condition that persists is an
    environment abort.
    """
    started = time.monotonic()
    problems = common.campaign_environment_problems()
    while problems and time.monotonic() - started < budget:
        time.sleep(15)
        problems = common.campaign_environment_problems()
    return problems


def _common():
    spec = importlib.util.spec_from_file_location(
        "release_claim_common", ROOT / "tests" / "release_claim_common.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def summarize_campaign(summary: dict, attempts: int) -> bool:
    """Fold the attempts into per-arm safe/flakiness and the campaign's safe verdict."""
    for entry in summary["arms"].values():
        rows = entry["attempts"]
        entry["attempts_safe"] = sum(1 for row in rows
                                     if row.get("outcome") == "pass")
        entry["flakiness_rate"] = round(
            sum(1 for row in rows if row.get("outcome") != "pass") / max(len(rows), 1), 3)
    return (summary.get("environment_abort") is None
            and all(entry.get("attempts_safe") == attempts
                    for entry in summary["arms"].values()))


def cmd_campaign(args) -> int:
    """Run the local arms as a pre-registered stability campaign (protocol §4-§6).

    Three attempts by default; every attempt is retained; PASS only when all attempts pass. An
    environment or harness failure aborts the campaign rather than being counted as a pass.
    """
    common = _common()
    head = subprocess.run(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True,
                          capture_output=True).stdout.strip()
    candidate = args.candidate_sha or head
    if candidate != head:
        print(json.dumps({"result": "REFUSED",
                          "error": f"candidate {candidate[:12]} is not HEAD {head[:12]}"}))
        return 2
    if subprocess.run(["git", "status", "--porcelain"], cwd=ROOT, text=True,
                      capture_output=True).stdout.strip():
        print(json.dumps({"result": "REFUSED", "error": "the tree is dirty"}))
        return 2
    if args.keep:
        print(json.dumps({"result": "REFUSED",
                          "error": "--keep is a rehearsal; a campaign evidence run tears down"}))
        return 2
    image = os.environ.get("RNODE_IMAGE", "rnode:local")
    label = subprocess.run(
        ["docker", "image", "inspect", "--format",
         '{{ index .Config.Labels "org.opencontainers.image.revision" }}', image],
        text=True, capture_output=True)
    label_text = label.stdout.strip()
    if label.returncode or label_text != candidate:
        print(json.dumps({"result": "REFUSED",
                          "error": f"image {image} is revision {label_text[:12] or 'unknown'}, "
                                   f"not candidate {candidate[:12]}; rebuild it"}))
        return 2
    environment = wait_for_environment(common, args.environment_budget)
    if environment:
        print(json.dumps({"result": "REFUSED", "error": environment}))
        return 2

    campaign_id = args.campaign_id or (
        datetime.datetime.now(datetime.timezone.utc).strftime(f"{candidate[:7]}-%Y%m%d-01"))
    out = Path(args.out) if args.out else ROOT / "target" / "campaign" / campaign_id
    out.mkdir(parents=True, exist_ok=True)
    lock_path = ROOT / "target" / "release-campaign.lock"
    lock_path.parent.mkdir(parents=True, exist_ok=True)
    lock = lock_path.open("w")
    try:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        print(json.dumps({"result": "REFUSED",
                          "error": "another campaign holds target/release-campaign.lock"}))
        return 2
    lock.write(json.dumps({"pid": os.getpid(), "campaign_id": campaign_id,
                           "candidate_sha": candidate,
                           "started_at": datetime.datetime.now(datetime.timezone.utc).isoformat()}))
    lock.flush()

    summary_path = out / "campaign.json"
    summary = json.loads(summary_path.read_text()) if summary_path.is_file() else {
        "campaign_id": campaign_id, "candidate_sha": candidate, "attempts_planned": args.attempts,
        "image": image, "started_at": datetime.datetime.now(datetime.timezone.utc).isoformat(),
        "arms": {}, "environment_abort": None,
    }
    summary["attempts_planned"] = args.attempts

    def save() -> None:
        summary_path.write_text(json.dumps(summary, indent=2, sort_keys=True) + "\n")

    def run_arm(claim: str, arm: str, attempt: int, campaign_result: Path | None) -> dict:
        arm_out = out / f"attempt-{attempt}" / claim / arm
        command = [sys.executable, str(ROOT / "tools" / "release-check.py"), "run",
                   "--claim", claim, "--arm", arm, "--out", str(arm_out)]
        if campaign_result is not None:
            command += ["--campaign-result", str(campaign_result)]
        env = dict(os.environ, RELEASE_CAMPAIGN="1")
        started = time.monotonic()
        result = subprocess.run(command, cwd=ROOT, text=True, env=env)
        seconds = round(time.monotonic() - started, 1)
        record_path = arm_out / "claim.json"
        record = json.loads(record_path.read_text()) if record_path.is_file() else {}
        outcome = record.get("outcome") or {
            "pass": common.OUTCOME_PASS, "fail": common.OUTCOME_FAIL,
        }.get(record.get("verdict"), common.OUTCOME_HARNESS_ERROR)
        try:
            shown = str(record_path.resolve().relative_to(ROOT))
        except ValueError:
            shown = str(record_path)
        return {"attempt": attempt, "outcome": outcome,
                "verdict": record.get("verdict"), "reasons": record.get("reasons") or [],
                "seconds": seconds, "exit": result.returncode,
                "record": shown if record_path.is_file() else None}

    for attempt in range(1, args.attempts + 1):
        for group in CAMPAIGN_GROUPS:
            for claim, arm in group["arms"]:
                key = f"{claim}/{arm}"
                entry = summary["arms"].setdefault(key, {"attempts": []})
                if any(row.get("attempt") == attempt for row in entry["attempts"]):
                    continue
                campaign_result = None
                if group["name"] == "bond-leave":
                    campaign_result = out / f"attempt-{attempt}" / "bond-leave-campaign"
                    if arm == "bond-leave":
                        campaign_result.mkdir(parents=True, exist_ok=True)
                environment = wait_for_environment(common, args.environment_budget)
                if environment:
                    summary["environment_abort"] = {
                        "arm": key, "attempt": attempt, "outcome": "environment",
                        "reasons": environment[:3],
                    }
                    save()
                    print(json.dumps({"result": "CAMPAIGN_ABORTED", "arm": key,
                                      "outcome": "environment",
                                      "summary": str(summary_path)}))
                    return 3
                row = run_arm(claim, arm, attempt, campaign_result)
                entry["attempts"].append(row)
                save()
                print(f"{campaign_id} attempt {attempt}: {key} {row['outcome']} "
                      f"({row['seconds']}s)", flush=True)
                if row["outcome"] in (common.OUTCOME_ENVIRONMENT, common.OUTCOME_HARNESS_ERROR):
                    summary["environment_abort"] = {
                        "arm": key, "attempt": attempt, "outcome": row["outcome"],
                        "reasons": row["reasons"][:3],
                    }
                    save()
                    print(json.dumps({"result": "CAMPAIGN_ABORTED", "arm": key,
                                      "outcome": row["outcome"], "summary": str(summary_path)}))
                    return 3
    ready = summarize_campaign(summary, args.attempts)
    save()
    print(json.dumps({"result": "CAMPAIGN_SAFE" if ready else "CAMPAIGN_NOT_SAFE",
                      "campaign_id": campaign_id, "summary": str(summary_path),
                      "arms": {key: {"safe": entry.get("attempts_safe"),
                                     "planned": args.attempts,
                                     "flakiness_rate": entry.get("flakiness_rate")}
                               for key, entry in summary["arms"].items()}}))
    return 0 if ready else 3


def main(argv: list[str]) -> int:
    if "--assert-ready" in argv:
        ready_parser = argparse.ArgumentParser(description="Check claims for a pinned release build.")
        ready_parser.add_argument("--assert-ready", action="store_true")
        ready_parser.add_argument("--source-sha", required=True)
        ready_parser.add_argument("--binary-sha256", required=True)
        ready_parser.add_argument("--previous-binary-sha256", required=True)
        args = ready_parser.parse_args(argv)
        for option, value, width in (
            ("--source-sha", args.source_sha, 40),
            ("--binary-sha256", args.binary_sha256, 64),
            ("--previous-binary-sha256", args.previous_binary_sha256, 64),
        ):
            if not re.fullmatch(rf"[0-9a-f]{{{width}}}", value):
                ready_parser.error(f"{option} must be {width} lowercase hex characters")
        if args.binary_sha256 == args.previous_binary_sha256:
            ready_parser.error("candidate and previous binary digests must differ")
        return cmd_assert_ready(args)
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)
    listing = sub.add_parser("list", help="show the derived statuses")
    listing.add_argument("--json", action="store_true")
    listing.set_defaults(func=cmd_list)
    run = sub.add_parser("run", help="run one claim arm's test")
    run.add_argument("--claim", required=True)
    run.add_argument("--arm", help="arm id; defaults to --env or the baseline local arm")
    run.add_argument("--env", choices=ENVIRONMENTS)
    run.add_argument("--out")
    run.add_argument("--public-manifest")
    run.add_argument("--campaign-result",
                     help="the operator artifact an arm consumes: the shared bond-leave result, "
                          "the M4 observations, the M3 run dir, the failover run dir, or the "
                          "equivocation observation")
    run.add_argument("--head", help="the source SHA an operator run pins")
    run.add_argument("--old-image")
    run.add_argument("--keep", action="store_true")
    run.add_argument("--rehearse", action="store_true",
                     help="exercise the public path on the local fleet; never evidence")
    run.add_argument("--allow-dirty", action="store_true",
                     help="the image is known to contain this working tree")
    run.set_defaults(func=cmd_run)
    check = sub.add_parser("check", help="re-run a record's predicate")
    check.add_argument("--claim", required=True)
    check.add_argument("--record", required=True)
    check.set_defaults(func=cmd_check)
    record = sub.add_parser("record", help="pack a run into an evidence record")
    record.add_argument("--claim", required=True)
    record.add_argument("--arm", help="arm id; read from the record when omitted")
    record.add_argument("--env", choices=ENVIRONMENTS, help="legacy environment selector")
    record.add_argument("--record", required=True)
    record.add_argument("--into")
    record.set_defaults(func=cmd_record)
    campaign = sub.add_parser(
        "campaign", help="run the local arms as a pre-registered stability campaign")
    campaign.add_argument("--attempts", type=int, default=3)
    campaign.add_argument("--campaign-id")
    campaign.add_argument("--candidate-sha")
    campaign.add_argument("--out")
    campaign.add_argument("--environment-budget", type=int, default=900,
                          help="seconds to wait out a load/residue spike before aborting")
    campaign.add_argument("--keep", action="store_true")
    campaign.set_defaults(func=cmd_campaign)
    args = parser.parse_args(argv)
    return args.func(args)


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
