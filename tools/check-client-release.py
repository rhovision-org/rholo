#!/usr/bin/env python3
"""Check the shape of an operator-reviewed client release manifest."""
from __future__ import annotations

import argparse
import json
from pathlib import Path
import re
from urllib.parse import urlsplit


FIELDS = {
    "schema", "network", "networkId", "shardId", "genesisBlockHash", "endpoint",
    "nodeVersion", "sourceSha", "binarySha256", "releaseEvidence", "roots",
}


def https_url(value: object, *, endpoint: bool = False) -> bool:
    if not isinstance(value, str) or any(character.isspace() for character in value):
        return False
    try:
        url = urlsplit(value)
        # Reading the port also rejects malformed or out-of-range ports.
        _ = url.port
    except ValueError:
        return False
    return bool(url.scheme == "https" and url.hostname and url.username is None
                and url.password is None and (not endpoint or (not url.query and not url.fragment)))


def validate(record: object) -> None:
    if not isinstance(record, dict) or set(record) != FIELDS:
        raise ValueError("manifest must contain exactly the v1 fields")
    if record["schema"] != "rholo.client-release/v1":
        raise ValueError("unsupported schema")
    if record["network"] not in ("testnet", "mainnet"):
        raise ValueError("network must be testnet or mainnet")
    for field in ("networkId", "nodeVersion"):
        if not isinstance(record[field], str) or not record[field].strip():
            raise ValueError(f"{field} must be a nonempty string")
    if not isinstance(record["shardId"], str) or not re.fullmatch(
        r"/[^/\s]+(?:/[^/\s]+)*", record["shardId"]
    ):
        raise ValueError("shardId must be an absolute shard identifier")
    for field, width in (("sourceSha", 40), ("genesisBlockHash", 64), ("binarySha256", 64)):
        pin = record[field]
        if not isinstance(pin, str) or not re.fullmatch(rf"[0-9a-f]{{{width}}}", pin):
            raise ValueError(f"{field} must be {width} lowercase hexadecimal characters")
    if not https_url(record["endpoint"], endpoint=True):
        raise ValueError("endpoint must be an HTTPS URL without credentials, query or fragment")
    if not https_url(record["releaseEvidence"]):
        raise ValueError("releaseEvidence must be an HTTPS URL without credentials")
    roots = record["roots"]
    if not isinstance(roots, dict):
        raise ValueError("roots must be an object")
    for name, root in roots.items():
        if not name or not isinstance(root, dict) or set(root) != {"uri", "evidence"}:
            raise ValueError(f"root {name!r} must include a URI and verification evidence")
        if not isinstance(root["uri"], str) or not re.fullmatch(r"rho:id:[a-z0-9]+", root["uri"]):
            raise ValueError(f"root {name!r} must be a registry URI")
        if not https_url(root["evidence"]):
            raise ValueError(f"root {name!r} must cite HTTPS verification evidence")


def reject_duplicates(pairs: list[tuple[str, object]]) -> dict[str, object]:
    record: dict[str, object] = {}
    for key, value in pairs:
        if key in record:
            raise ValueError(f"duplicate JSON key {key!r}")
        record[key] = value
    return record


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("manifest", type=Path)
    args = parser.parse_args()
    try:
        validate(json.loads(args.manifest.read_text(encoding="utf-8"),
                            object_pairs_hook=reject_duplicates))
    except (OSError, ValueError) as error:
        parser.exit(2, f"{args.manifest}: {error}\n")
    print("CLIENT_RELEASE_MANIFEST_VALID")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
