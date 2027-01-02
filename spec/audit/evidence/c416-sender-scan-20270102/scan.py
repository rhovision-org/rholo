#!/usr/bin/env python3
"""Replay C416's sender rule over every block a public node serves. Read-only.

Usage: scan.py <network> <tip height>   (network: testnet | playground)
"""
import hashlib, json, sys, time, urllib.error, urllib.request

STEP = 50


def get(url):
    for _ in range(10):
        try:
            with urllib.request.urlopen(url, timeout=40) as reply:
                return json.load(reply)
        except urllib.error.HTTPError as error:
            if error.code != 429:
                raise
            time.sleep(3)
    raise SystemExit(f"rate limited: {url}")


def main(network, tip):
    base = f"https://{network}.rhobot.net/api/blocks"
    blocks = {}
    for low in range(0, tip + 1, STEP):
        for block in get(f"{base}/{low}/{min(low + STEP - 1, tip)}"):
            blocks[block["blockHash"]] = block
        time.sleep(0.4)
    missing, refused, active_sets = 0, [], set()
    for block in blocks.values():
        active = {b["validator"]: b["stake"] for b in block["bonds"] if b["stake"] > 0}
        active_sets.add(tuple(sorted(active)))
        if block["blockNumber"] == 0:
            continue
        parents = [blocks[j] for j in block["justifications"] if j in blocks]
        missing += len(block["justifications"]) - len(parents)
        top = max((p["blockNumber"] for p in parents), default=None)
        if not any(
            p["blockNumber"] == top
            and any(b["validator"] == block["sender"] and b["stake"] > 0 for b in p["bonds"])
            for p in parents
        ):
            refused.append(block["blockHash"])
    heights = {b["blockNumber"] for b in blocks.values()}
    return {
        "network": network,
        "source": f"{base}/<from>/<to>",
        "read_at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        "first_height": min(heights),
        "last_height": max(heights),
        "heights_absent": tip + 1 - len(heights),
        "blocks": len(blocks),
        "justifications_not_served": missing,
        "distinct_active_sets": len(active_sets),
        "refused": refused,
        "block_hashes_sha256": hashlib.sha256("\n".join(sorted(blocks)).encode()).hexdigest(),
    }


if __name__ == "__main__":
    print(json.dumps(main(sys.argv[1], int(sys.argv[2])), indent=2))
