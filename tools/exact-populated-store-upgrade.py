#!/usr/bin/env python3
"""Exact deployed-to-current populated-store handoff on one disposable node.

Only the pinned public synthetic fixture is used. No public service, faucet,
real credential, rollback of a modified store, or production claim.
"""
import argparse
import contextlib
import hashlib
import http.client
import json
from pathlib import Path
import re
import subprocess
import tempfile
import time

OLD = "9c108dc299905992e50d0410cd645ef9009185f5"
CURRENT = "54bcb4c041f63dd7fbd5042de56acbf610bf3f8d"
OLD_DIGEST = "2cafbcd5760ef6ffc97051e26d7d5ef4035e22c4b2436630b1610a63e97d69c2"
CURRENT_DIGEST = "7c11b0bc8115936120c70489d4bfc0d4f319d0c776ed5e4616335a42016e848c"
FIXTURE = "c447a904a742ab6d77a5298fd4a7de97e077fbff"
NETWORK = "exact-populated-upgrade-ci"
PORT = 40403
MARKER = "rho:exact-populated-upgrade:marker"
VALUE = 4242
# Existing G520 populated-store drill uses this synthetic epoch/height pair.
EPOCH_LENGTH = 6
MATURE_HEIGHT = 8
ENV_PATH = "/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin"

def require(condition, message):
    if not condition:
        raise AssertionError(message)

def isolated():
    links = subprocess.check_output(["ip", "-o", "link", "show"], text=True).splitlines()
    require(len(links) == 1 and re.match(r"^\d+: lo:", links[0]), "only loopback may exist")
    for ip_flags in ([], ["-6"]):
        require(not subprocess.check_output(["ip", *ip_flags, "route", "show", "default"], text=True).strip(), "external route exists")

def sha(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()

def request(path, body=None):
    require(path.startswith("/api/"), "invalid loopback path")
    conn = http.client.HTTPConnection("127.0.0.1", PORT, timeout=30)
    try:
        conn.request("GET" if body is None else "POST", path, None if body is None else json.dumps(body), {"Content-Type":"application/json"})
        response = conn.getresponse()
        raw = response.read(2_000_001)
        require(response.status == 200 and len(raw) <= 2_000_000, f"HTTP {response.status} at {path}")
        return json.loads(raw)
    finally:
        conn.close()

def wait(fn, label, seconds=180):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        try:
            result = fn()
            if result is not None:
                return result
        except (OSError, ValueError, AssertionError):
            pass
        time.sleep(1)
    raise AssertionError("timeout: " + label)

def block_fields(response):
    info = response.get("blockInfo", response)
    keys = ("blockNumber", "blockHash", "postStateHash")
    value = {k: info.get(k) for k in keys}
    require(type(value["blockNumber"]) is int and value["blockNumber"] >= 0, "invalid block height")
    for k in keys[1:]:
        require(isinstance(value[k], str) and re.fullmatch(r"[a-f0-9]{64}", value[k]), "invalid " + k)
    return value

def ready():
    status = request("/api/status")
    if status.get("syncPhase") != "running":
        return None
    require(status.get("networkId") == NETWORK and status.get("shardId") == "/root" and status.get("peers") == 0 and status.get("devMode") is True, "unexpected disposable identity")
    return status

def identity():
    status = ready()
    require(status is not None, "node is not running")
    zero = request("/api/blocks/0/0")
    require(isinstance(zero, list) and len(zero)==1, "expected one genesis")
    genesis = block_fields(zero[0])
    require(genesis["blockNumber"] == 0, "not genesis")
    return genesis

def settled(signature):
    state = request("/api/v1/deploy-settlement/" + signature)
    require(state.get("deployId") == signature, "different deploy id")
    if state.get("stage") in ("finalizedError", "finalizedRejected"):
        raise RuntimeError("ordinary synthetic deploy did not settle successfully")
    if state.get("stage") != "finalizedSuccess":
        return None
    require(state.get("settlementConfirmed") is True and state.get("finalized") is True and state.get("execution") == "succeeded", "false settlement")
    require(re.fullmatch(r"[a-f0-9]{64}", state.get("blockHash", "")), "missing inclusion hash")
    require(request("/api/is-finalized/" + state["blockHash"]) is True, "inclusion not independently finalized")
    return {k:state[k] for k in ("deployId","stage","execution","finalized","settlementConfirmed","blockHash","blockNumber")}

def read_marker(anchor):
    term = f'new result in {{ for (@v <- @"{MARKER}") {{ result!(v) }} }}'
    reply = request("/api/explore-deploy-by-block-hash", {"term":term,"blockHash":anchor,"usePreStateHash":False})
    require(reply.get("replySource") == "firstPrivateName" and reply.get("block",{}).get("blockHash") == anchor, "read-back not bound to anchor")
    require(reply.get("expr") == [{"ExprInt":{"data":VALUE}}], "ordinary tuple read-back mismatch")
    return reply["expr"]

def checkpoint_witness(final):
    """The collector must have persisted a mature, verified restart anchor."""
    require(final["blockNumber"] >= MATURE_HEIGHT, "finalized chain not mature")
    certificate = request("/api/v1/checkpoint")
    checkpoint = certificate.get("checkpoint", {})
    require(checkpoint.get("shardId") == "/root", "checkpoint shard mismatch")
    anchor = checkpoint.get("anchor")
    height = checkpoint.get("anchorHeight")
    post_state = checkpoint.get("anchorPostState")
    # One bonded validator: the certified anchor must be the sampled final
    # block itself, not just a stale certificate from an earlier fringe.
    require(anchor == final["blockHash"] and height == final["blockNumber"] and
            post_state == final["postStateHash"], "checkpoint not bound to sampled finalized anchor")
    require(request("/api/is-finalized/" + anchor) is True, "checkpoint anchor not finalized")
    verdict = request("/api/v1/checkpoint/verify", certificate)
    require(verdict.get("verified") is True and verdict.get("anchor") == anchor and
            verdict.get("anchorHeight") == height, "checkpoint verifier disagrees")
    digest = verdict.get("digest")
    require(isinstance(digest, str) and re.fullmatch(r"[a-f0-9]{64}", digest), "invalid checkpoint digest")
    support, total = verdict.get("supportingStake"), verdict.get("totalStake")
    require(type(support) is int and type(total) is int and 0 < support <= total and
            3 * support > 2 * total, "checkpoint lacks strict bonded quorum")
    return {"anchor":anchor,"anchorHeight":height,"anchorPostState":post_state,
            "verified":True,"supportingStake":support,"totalStake":total,"digest":digest}

def witness(signature, report=None):
    genesis = identity()
    final = block_fields(request("/api/last-finalized-block"))
    checkpoint = checkpoint_witness(final)
    settlement = settled(signature)
    require(settlement is not None and settlement["blockNumber"] <= final["blockNumber"], "ordinary deploy not finalized")
    require(request("/api/is-finalized/" + final["blockHash"]) is True, "anchor not independently finalized")
    # Same anchor/state and verifier are mandatory across restarts. G520 does
    # not compare the digest because the certificate commits to the live fringe.
    digest = checkpoint.pop("digest")
    if report is not None:
        report.setdefault("checkpointDigests", {})[report["phase"]] = digest
    return {"genesis":genesis,"finalized":final,"checkpoint":checkpoint,
            "settlement":settlement,"readBack":read_marker(final["blockHash"])}

def manifest(path):
    rows = []
    total = 0
    for entry in sorted(path.rglob("*")):
        require(not entry.is_symlink(), "unexpected link in disposable store")
        if entry.is_file() and entry.name != "lock.mdb":
            size = entry.stat().st_size
            total += size
            require(total <= 1_073_741_824, "unexpected store size")
            rows.append((str(entry.relative_to(path)),size,sha(entry)))
    require(rows, "empty store")
    return {"files":len(rows),"digest":hashlib.sha256(json.dumps(rows,separators=(",",":")).encode()).hexdigest()}

def clone(source, target, expected):
    require(not target.exists(), "snapshot destination already exists")
    target.mkdir()
    subprocess.run(["cp","-a","--sparse=always",str(source)+"/.",str(target)],check=True,timeout=120)
    for lock in target.rglob("lock.mdb"):
        require(lock.is_file() and not lock.is_symlink(), "unexpected lock file")
        lock.unlink()
    require(manifest(target)==expected, "snapshot copy mismatch")

def version(binary, digest, revision, env):
    require(sha(binary)==digest, "binary digest mismatch")
    value=subprocess.check_output([str(binary),"--version"],env=env,text=True,timeout=10).strip()
    require(value==f"rnode 0.1.0 ({revision})", "runtime revision mismatch")
    return value

def log_tail(log):
    # Startup failure diagnostics must precede allocator exit statistics. Retain
    # bounded sanitized head/error/non-allocator tail, never a raw log artifact.
    with log.open("rb") as stream:
        head = stream.read(64 * 1024)
        size = log.stat().st_size
        offset = max(len(head), size - 128 * 1024)
        if offset < size:
            stream.seek(offset)
            tail = stream.read(128 * 1024)
        else:
            tail = b""
    text = (head + (b"\n[bounded gap]\n" if offset > len(head) else b"") + tail).decode("utf-8", errors="replace")
    text = re.split(r"(?im)^.*begin jemalloc statistics.*$", text, maxsplit=1)[0]
    text = re.sub(r"\x1b\[[0-9;]*m", "", text)
    text = re.sub(r"[a-fA-F0-9]{32,}", "[hex-redacted]", text)
    text = re.sub(r"/tmp/\S+", "[temp-path]", text)
    lines = text.splitlines()
    errors = [line for line in lines if re.search(r"error|fatal|panic|refus|failed|cannot|could not|invalid", line, re.I)]
    return {
        "startup": "\n".join(lines[:16])[:3200],
        "errors": "\n".join(errors[-30:])[-6000:],
        "lastNonAllocator": "\n".join(lines[-20:])[-4000:],
    }

@contextlib.contextmanager
def boot(binary, store, fixture, validator, env, log, auto, report, genesis=None):
    args=[str(binary),"run","-s","--dev-mode","--no-upnp","--network-id",NETWORK,
          "--host","127.0.0.1","--api-host","127.0.0.1","--data-dir",str(store),
          "--epoch-length",str(EPOCH_LENGTH),
          "--bonds-file",str(fixture/"bonds.txt"),"--wallets-file",str(fixture/"wallet.txt"),
          "--validator-private-key-path",str(validator)]
    args += ["--autopropose"] if auto else ["--propose-on-deploy","--no-attest-on-new-blocks"]
    if genesis:
        args += ["--expected-genesis-hash", genesis]
    with log.open("wb") as f:
        proc=subprocess.Popen(args,env=env,stdout=f,stderr=f,stdin=subprocess.DEVNULL)
        primary = None
        cleanup_error = None
        stop_requested = False
        forced = False
        try:
            def check():
                if proc.poll() is not None:
                    raise RuntimeError("node exited before readiness: " + str(proc.returncode))
                return ready()
            wait(check,"node readiness",120)
            yield
        except BaseException as error:
            primary = error
            raise
        finally:
            if proc.poll() is None:
                stop_requested = True
                proc.terminate()
                try:
                    proc.wait(timeout=30)
                except subprocess.TimeoutExpired:
                    forced = True
                    proc.kill()
                    proc.wait(timeout=10)
                    cleanup_error = "node did not stop cleanly; no snapshot accepted"
            if not stop_requested or proc.returncode not in (0,-15):
                cleanup_error = cleanup_error or "unclean disposable node exit"
            if primary is not None or cleanup_error is not None:
                f.flush()
                report["bootFailure"] = {
                    "phase": report["phase"], "returnCode": proc.returncode,
                    "stopRequested": stop_requested, "forcedKill": forced,
                    "primary": str(primary)[:350] if primary else None,
                    "cleanup": cleanup_error, "sanitizedStartupDiagnostics": log_tail(log),
                }
            # Preserve the initiating startup/read failure rather than hiding it
            # behind a cleanup assertion. A failed stop still fails the gate.
            if primary is None and cleanup_error is not None:
                raise RuntimeError(cleanup_error + ": " + str(proc.returncode))


def deploy(binary,key,source,env,genesis,timeout=45):
    status=ready()
    require(status is not None, "node unavailable")
    p=subprocess.run([str(binary),"--grpc-host","127.0.0.1","--grpc-port","40401","deploy",
       "--private-key-path",str(key),"--phlo-limit","1000000","--phlo-price","1",
       "--valid-after-block-number",str(status["latestBlockNumber"]),"--shard-id","/root",
       "--genesis-hash",genesis,str(source)],env=env,text=True,capture_output=True,timeout=timeout)
    require(p.returncode==0, "ordinary local CLI deploy failed")
    ids=re.findall(r"(?i)DeployId(?:\s+is)?\s*[:=]?\s*([a-f0-9]{16,200})\b",p.stdout)
    require(len(set(ids))==1 and ids, "missing unambiguous deploy id")
    return ids[0].lower()

def mature_old(binary, key, root, env, genesis, signature, report):
    # The exact old runtime quiets when no work is left. A previous run
    # certified anchor 6, then withheld at tip 9. Add bounded ordinary work,
    # not forced empty proposals, to reach the existing G520 mature height.
    deadline = time.monotonic() + 180
    report["maturityWork"] = []
    for i in range(6):
        remaining = deadline - time.monotonic()
        require(remaining > 0, "old checkpoint maturity budget exhausted")
        try:
            return wait(lambda:witness(signature,report), "mature old checkpoint",
                        min(6, remaining))
        except AssertionError:
            pass
        require(deadline > time.monotonic(), "old checkpoint maturity budget exhausted")
        filler = root/f"maturity-{i}.rho"
        filler.write_text(f'@"rho:exact-populated-upgrade:maturity:{i}"!({i})')
        work_signature = deploy(binary,key,filler,env,genesis,
                                min(45, deadline - time.monotonic()))
        record = wait(lambda:settled(work_signature), "maturity work settlement",
                      max(0, deadline - time.monotonic()))
        report["maturityWork"].append(record)
    return wait(lambda:witness(signature,report), "mature old finalized checkpoint",
                max(0, deadline - time.monotonic()))

def qualify(args, report):
    report["phase"]="isolation"
    isolated();report["loopbackOnly"]=True
    with tempfile.TemporaryDirectory(prefix="exact-populated-upgrade-") as d:
        root=Path(d);home=root/"home";home.mkdir()
        env={"PATH":ENV_PATH,"HOME":str(home),"LANG":"C","LC_ALL":"C"}
        report["oldVersion"]=version(args.old,OLD_DIGEST,OLD,env)
        report["currentVersion"]=version(args.current,CURRENT_DIGEST,CURRENT,env)
        fixture=args.fixture/"scripts/localnet"
        keys=dict(line.split("=",1) for line in (fixture/"pk.txt").read_text().splitlines()
                  if "=" in line and line.split("=",1)[0] in ("validator","deployer"))
        require(all(re.fullmatch(r"[a-fA-F0-9]{64}",keys.get(k,"")) for k in ("validator","deployer")),"invalid public devnet fixture")
        validator=root/"validator.key";deployer=root/"deployer.key"
        for f,k in ((validator,"validator"),(deployer,"deployer")):
            f.write_text(keys[k]+"\n");f.chmod(0o600)
        old_store=root/"old";candidate=root/"candidate";rollback=root/"rollback"
        report["phase"]="populate-old"
        with boot(args.old,old_store,fixture,validator,env,root/"old.log",True,report):
            initial=identity();g=initial["blockHash"]
            term=root/"ordinary.rho";term.write_text(f'@"{MARKER}"!({VALUE})')
            signature=deploy(args.old,deployer,term,env,g)
            for i in range(6):
                filler=root/f"filler-{i}.rho";filler.write_text(f'@"rho:exact-populated-upgrade:filler:{i}"!({i})')
                deploy(args.old,deployer,filler,env,g)
            wait(lambda:settled(signature),"old ordinary settlement")
            report["phase"]="mature-old-checkpoint"
            report["populated"]=mature_old(args.old,deployer,root,env,g,signature,report)
        report["phase"]="quiescent-old"
        with boot(args.old,old_store,fixture,validator,env,root/"quiescent.log",False,report,g):
            before=wait(lambda:witness(signature,report),"old retained finalized state")
            time.sleep(2)
            require(witness(signature)==before,"old store did not quiesce")
            require(before["genesis"]==initial,"old genesis changed")
            report["before"]=before
        report["phase"]="snapshot"
        original=manifest(old_store)
        report["oldSnapshot"]=original
        clone(old_store,candidate,original)
        clone(old_store,rollback,original)
        report["candidateInput"]=manifest(candidate);report["rollbackInput"]=manifest(rollback)
        report["phase"]="candidate-first-boot"
        with boot(args.current,candidate,fixture,validator,env,root/"candidate.log",False,report,g):
            observed=wait(lambda:witness(signature,report),"current populated store")
            require(observed==before,"current binary changed genesis/finalized identity/state/settlement/read-back")
            report["candidate"]=observed
        report["phase"]="candidate-restart"
        with boot(args.current,candidate,fixture,validator,env,root/"restart.log",False,report,g):
            observed=wait(lambda:witness(signature,report),"current restart")
            require(observed==before,"candidate restart changed witness")
            report["candidateRestart"]=observed
        report["phase"]="rollback-untouched-clone"
        require(manifest(old_store)==original and manifest(rollback)==original,"old rollback bytes changed")
        with boot(args.old,rollback,fixture,validator,env,root/"rollback.log",False,report,g):
            observed=wait(lambda:witness(signature,report),"old binary from untouched rollback clone")
            require(observed==before,"rollback witness differs")
            report["rollback"]=observed
        require(manifest(old_store)==original,"original stopped old store changed")
        report["originalUnchanged"]=True
    report["phase"]="complete";report["completed"]=True

def main():
    p=argparse.ArgumentParser(description=__doc__)
    for k in ("old","current","fixture","out"):
        p.add_argument("--"+k,type=Path,required=True)
    args=p.parse_args()
    for k in ("old","current","fixture","out"):
        setattr(args,k,getattr(args,k).resolve())
    report={"completed":False,"phase":"precondition","oldCommit":OLD,"currentCommit":CURRENT,"oldBinarySha256":OLD_DIGEST,"currentBinarySha256":CURRENT_DIGEST,"fixtureCommit":FIXTURE,
            "scope":"single disposable synthetic old store; current read/restart and untouched old rollback clone; no deployed-chain or lockstep qualification"}
    try:
        qualify(args,report)
    except Exception as exc:
        report["error"]=f"{type(exc).__name__}: {exc}"[:500]
    finally:
        args.out.write_text(json.dumps(report,indent=2)+"\n")
    return 0 if report["completed"] else 1

if __name__=="__main__":
    raise SystemExit(main())
