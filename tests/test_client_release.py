"""Pins must be complete, and published roots must carry provenance."""
import copy
import importlib.util
import json
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location("client_release", ROOT / "tools/check-client-release.py")
manifest = importlib.util.module_from_spec(spec)
spec.loader.exec_module(manifest)

TESTNET = json.loads((ROOT / "spec/audit/runbooks/client-release/testnet.json").read_text())


class ClientReleaseTest(unittest.TestCase):
    def test_published_testnet_manifest(self):
        manifest.validate(TESTNET)

    def test_bad_pins_and_endpoints(self):
        for field, bad in (
            ("sourceSha", "f7517ee1"),
            ("genesisBlockHash", None),
            ("binarySha256", "f" * 63),
            ("shardId", "testnet"),
            ("endpoint", "https://alice@example.org"),
            ("endpoint", "https://example.org:invalid"),
            ("endpoint", "https://example.org?token=placeholder"),
        ):
            with self.subTest(field=field), self.assertRaises(ValueError):
                manifest.validate({**TESTNET, field: bad})

    def test_each_published_root_carries_evidence(self):
        record = copy.deepcopy(TESTNET)
        record["roots"]["example"] = {"uri": "rho:id:example"}
        with self.assertRaises(ValueError):
            manifest.validate(record)
        record["roots"]["example"]["evidence"] = TESTNET["releaseEvidence"]
        manifest.validate(record)

    def test_duplicate_keys_are_refused(self):
        with self.assertRaises(ValueError):
            json.loads('{"networkId":"first","networkId":"second"}',
                       object_pairs_hook=manifest.reject_duplicates)


if __name__ == "__main__":
    unittest.main()
