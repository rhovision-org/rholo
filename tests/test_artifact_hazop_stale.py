"""Typed HAZOP history must not collide with unrelated document counts."""
import json
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[1] / "tools/recount-artifact.sh"

class HazopStaleTests(unittest.TestCase):
    def check(self, prose):
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            (root / "tools").mkdir()
            shutil.copyfile(SCRIPT, root / "tools/recount-artifact.sh")
            (root / "tools/artifact-counts.json").write_text(json.dumps({
                "hazop": {"nodes": 31, "rows": 197},
                "known_stale": ["630"],
                "known_stale_hazop": {"nodes": ["27"], "rows": ["165"]},
            }))
            (root / "README.md").write_text(
                "<!-- recount:hazop-nodes -->31<!-- recount:end --> study nodes.\n\n"
                + prose + "\n"
            )
            return subprocess.run(["bash", "tools/recount-artifact.sh", "--check"],
                                  cwd=root, text=True, capture_output=True, timeout=15)

    def test_unrelated_equal_counts_are_accepted(self):
        r = self.check("A 165-file Scala differential corpus and 27 release arms.\n"
                       "The Scala tests use 165 files.\n\nHAZOP has 31 nodes; a corpus of 165 files and 27 release arms.")
        self.assertEqual(r.returncode, 0, r.stderr)

    def test_stale_hazop_claims_are_rejected(self):
        for claim in ("27 study nodes", "165 deviations", "165 HAZOP rows",
                      "HAZOP nodes: 27.", "HAZOP rows: 165.",
                      "The HAZOP has 27 nodes and 165 rows"):
            with self.subTest(claim=claim):
                r = self.check(claim)
                self.assertNotEqual(r.returncode, 0, r.stdout)
                self.assertIn("previous HAZOP", r.stderr)

    def test_markers_do_not_hide_stale_neighboring_prose(self):
        r = self.check("<!-- recount:hazop-rows -->197<!-- recount:end --> deviations; "
                       "the HAZOP still has 165 deviations.")
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("previous HAZOP", r.stderr)

    def test_existing_untyped_history_remains_enforced(self):
        r = self.check("The artifact has 630 files.")
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("previous artifact total", r.stderr)


if __name__ == "__main__":
    unittest.main()
