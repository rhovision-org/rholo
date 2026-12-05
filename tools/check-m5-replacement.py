#!/usr/bin/env python3
"""check-m5-replacement — the M5 replacement criterion's predicate over a per-chain ledger.

The historical 840→841 bundle is unavailable (owner decision 2026-11-15), so the replacement
criterion is candidate-scoped: on the selected build, a four-parent boundary merge must classify
every conflict-scope chain exactly once, name a structural reason for every rejection, report no
unexplained rejection or unapplied kept effect, and let the accepted effect be read back from the
produced checkpoint. `casper/tests/n420_boundary_merge.rs::per_chain_fates_are_total_and_single_counted`
writes the ledger; this tool re-checks it without trusting the test's own verdict.

    python3 tools/check-m5-replacement.py check --witness target/m5/witness.json \\
        --source-sha SHA --binary-sha256 DIGEST
    python3 tools/check-m5-replacement.py self-test

Exit codes: 0 PASS, 1 FAIL, 3 PRECONDITION (no witness, or the candidate pins are absent).
This is a predicate, not a release authorization: a PASS closes nothing until the owner approves
the replacement criterion and the record is packed with source/binary pins.
"""
from __future__ import annotations

import argparse
import json
import re
import sys
from pathlib import Path

SCHEMA = 1
CLAIM = "M5-replacement"
VERDICTS = {"kept", "rejected", "finalRejected"}
REASONS = {"fork", "conflictsWithKeptChain", "dependsOnRejectedChain", "finalScopeDecision"}
HEX40 = re.compile(r"^[0-9a-f]{40}$")
HEX64 = re.compile(r"^[0-9a-f]{64}$")
INVARIANTS = (
    "rejections_without_a_conflict",
    "unapplied_kept_writes",
    "unapplied_kept_datums",
    "unapplied_kept_konts",
)
NO_PINS = "no candidate pins: pass --source-sha/--binary-sha256 or pin the witness"


class Refused(ValueError):
    pass


def require(condition: bool, message: str) -> None:
    if not condition:
        raise Refused(message)


def check(witness: dict, source_sha: str | None, binary_sha256: str | None) -> tuple[str, list[str]]:
    """The pure predicate. `pass` closes the arm; `precondition` means the input is not evidence."""
    problems: list[str] = []
    if witness.get("schema") != SCHEMA:
        problems.append("schema is not 1")
    if witness.get("claim") != CLAIM:
        problems.append(f"claim is not {CLAIM!r}")

    observed_source = witness.get("source_sha")
    observed_binary = witness.get("binary_sha256")
    pinned = bool(source_sha and binary_sha256)
    if pinned:
        if not HEX40.fullmatch(source_sha or ""):
            problems.append("--source-sha must be 40 lowercase hex characters")
        if not HEX64.fullmatch(binary_sha256 or ""):
            problems.append("--binary-sha256 must be 64 lowercase hex characters")
        if observed_source != source_sha:
            problems.append(
                f"source_sha expected {source_sha}, observed {observed_source or 'missing'}")
        if observed_binary != binary_sha256:
            problems.append(
                f"binary_sha256 expected {binary_sha256}, observed {observed_binary or 'missing'}")
    else:
        # The witness's own pins are operator-supplied, not authenticated; a PASS needs the caller
        # to name the selected candidate and the witness to agree.
        problems.append(NO_PINS)

    report = witness.get("report")
    require(isinstance(report, dict), "report is not an object")
    for field in ("conflict_chains", "kept_chains", "rejected_chains",
                  "final_scope_rejected_chains"):
        require(type(report.get(field)) is int and report[field] >= 0,
                f"report.{field} must be a non-negative integer")
    for field in INVARIANTS:
        require(type(report.get(field)) is int and report[field] >= 0,
                f"report.{field} must be a non-negative integer")
        if report[field] != 0:
            problems.append(f"report.{field} is {report[field]}, not empty")
    if report["kept_chains"] + report["rejected_chains"] != report["conflict_chains"]:
        problems.append("every conflict-scope chain must be kept or rejected "
                        "(kept + rejected != conflict_chains)")
    if witness.get("kept_effect_readable") is not True:
        problems.append("the accepted effect was not read back from the produced state")

    fates = witness.get("fates")
    require(isinstance(fates, list) and fates, "fates must be a non-empty list")
    keys = set()
    counts = {verdict: 0 for verdict in VERDICTS}
    for index, fate in enumerate(fates):
        require(isinstance(fate, dict), f"fate {index} is not an object")
        host = fate.get("host_block")
        ids = fate.get("deploy_ids")
        verdict = fate.get("verdict")
        reason = fate.get("reason")
        require(isinstance(host, str) and HEX64.fullmatch(host),
                f"fate {index}: host_block is not a 64-hex digest")
        require(isinstance(ids, list) and ids
                and all(isinstance(item, str) and re.fullmatch(r"[0-9a-f]+", item) for item in ids),
                f"fate {index}: deploy_ids must be a non-empty list of hex ids")
        require(verdict in VERDICTS, f"fate {index}: unknown verdict {verdict!r}")
        key = (host, tuple(ids))
        if key in keys:
            problems.append(f"fate {index}: chain classified more than once ({host})")
        keys.add(key)
        counts[verdict] += 1
        if verdict == "kept":
            if reason is not None:
                problems.append(f"fate {index}: a kept chain carries a rejection reason")
        else:
            if reason not in REASONS:
                problems.append(
                    f"fate {index}: rejection reason {reason!r} is not structural "
                    f"(expected one of {sorted(REASONS)})")

    if len(fates) != report["conflict_chains"]:
        problems.append(
            f"the ledger classifies {len(fates)} chains; the conflict scope has "
            f"{report['conflict_chains']} (the witness fixture has no final scope)")
    if counts["kept"] != report["kept_chains"]:
        problems.append(f"kept fates {counts['kept']} != report.kept_chains {report['kept_chains']}")
    if counts["rejected"] != report["rejected_chains"]:
        problems.append(
            f"rejected fates {counts['rejected']} != report.rejected_chains "
            f"{report['rejected_chains']}")
    if counts["finalRejected"] != report["final_scope_rejected_chains"]:
        problems.append(
            f"finalRejected fates {counts['finalRejected']} != "
            f"report.final_scope_rejected_chains {report['final_scope_rejected_chains']}")

    return ("fail", problems) if problems else ("pass", [])


def cmd_check(args) -> int:
    path = Path(args.witness)
    try:
        witness = json.loads(path.read_text())
    except OSError as error:
        print(json.dumps({"result": "PRECONDITION", "error": f"cannot read {path}: {error}"}))
        return 3
    except ValueError as error:
        print(json.dumps({"result": "FAIL", "error": f"{path} is not JSON: {error}"}))
        return 1
    try:
        verdict, problems = check(witness, args.source_sha, args.binary_sha256)
    except Refused as error:
        print(json.dumps({"result": "FAIL", "errors": [str(error)]}))
        return 1
    print(json.dumps({"result": verdict.upper(), "problems": problems}, indent=2))
    if verdict == "pass":
        return 0
    # A witness that parses but has no pins is a precondition, not a refutation. A *supplied* pin
    # that differs is a refutation: the record does not describe the selected candidate.
    pinned = bool(args.source_sha and args.binary_sha256)
    if not pinned and problems == [NO_PINS]:
        return 3
    return 1


def _valid_witness() -> dict:
    host_a = "a" * 64
    host_b = "b" * 64
    return {
        "schema": 1,
        "claim": CLAIM,
        "source_sha": "c" * 40,
        "binary_sha256": "d" * 64,
        "kept_effect_readable": True,
        "report": {
            "conflict_chains": 2,
            "kept_chains": 1,
            "rejected_chains": 1,
            "final_scope_rejected_chains": 0,
            "rejections_without_a_conflict": 0,
            "unapplied_kept_writes": 0,
            "unapplied_kept_datums": 0,
            "unapplied_kept_konts": 0,
        },
        "fates": [
            {"host_block": host_a, "deploy_ids": ["01"], "verdict": "kept", "reason": None},
            {"host_block": host_b, "deploy_ids": ["02"], "verdict": "rejected",
             "reason": "conflictsWithKeptChain"},
        ],
    }


def cmd_self_test(args) -> int:
    """The control PASSes and each declared mutation FAILs. A checker that cannot fail is decoration."""
    def verdict(witness: dict) -> str:
        try:
            return check(witness, "c" * 40, "d" * 64)[0]
        except Refused:
            return "fail"

    def mutated(change) -> dict:
        witness = json.loads(json.dumps(_valid_witness()))
        change(witness)
        return witness

    cases = [
        ("control", _valid_witness(), "pass"),
        ("a dropped chain", mutated(lambda w: w["fates"].pop()), "fail"),
        ("a duplicated chain", mutated(lambda w: w["fates"].append(dict(w["fates"][0]))), "fail"),
        ("a kept chain with a reason", mutated(
            lambda w: w["fates"][0].__setitem__("reason", "fork")), "fail"),
        ("an unexplained rejection", mutated(
            lambda w: w["fates"][1].__setitem__("reason", "unexplained")), "fail"),
        ("a non-empty I1 ledger", mutated(
            lambda w: w["report"].__setitem__("rejections_without_a_conflict", 1)), "fail"),
        ("an unread effect", mutated(
            lambda w: w.__setitem__("kept_effect_readable", False)), "fail"),
        ("a counter that disagrees", mutated(
            lambda w: w["report"].__setitem__("kept_chains", 2)), "fail"),
        ("a pin mismatch", _valid_witness(), "pass"),
    ]
    failures = []
    for name, witness, expected in cases:
        got = verdict(witness)
        if got != expected:
            failures.append(f"{name}: expected {expected}, got {got}")
    # The pin check is separate: a supplied pin that differs must fail.
    try:
        got, problems = check(_valid_witness(), "e" * 40, "d" * 64)
    except Refused as error:
        got, problems = "fail", [str(error)]
    if got != "fail" or not any("source_sha" in problem for problem in problems):
        failures.append("a candidate pin mismatch was not refused")
    print(json.dumps({"result": "PASS" if not failures else "FAIL", "failures": failures}))
    for failure in failures:
        print(f"  {failure}")
    return 0 if not failures else 1


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest="command", required=True)
    one = sub.add_parser("check", help="check a witness ledger")
    one.add_argument("--witness", required=True)
    one.add_argument("--source-sha")
    one.add_argument("--binary-sha256")
    one.set_defaults(func=cmd_check)
    selftest = sub.add_parser("self-test", help="the control and the mutation controls")
    selftest.set_defaults(func=cmd_self_test)
    args = parser.parse_args(argv)
    return args.func(args)


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
