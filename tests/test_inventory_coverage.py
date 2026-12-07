import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
GATE = ROOT / "tools/check-inventory-coverage.py"
REGISTER = ROOT / "spec/laws.tsv"
INVENTORY = ROOT / "spec/INVENTORY.md"


def run_gate(register_text=None, inventory_text=None):
    if register_text is None and inventory_text is None:
        return subprocess.run(
            [sys.executable, str(GATE)],
            cwd=ROOT,
            capture_output=True,
            text=True,
        )
    with tempfile.TemporaryDirectory() as directory:
        directory = Path(directory)
        register = directory / "laws.tsv"
        inventory = directory / "INVENTORY.md"
        register.write_text(register_text if register_text is not None else REGISTER.read_text())
        inventory.write_text(
            inventory_text if inventory_text is not None else INVENTORY.read_text()
        )
        return subprocess.run(
            [sys.executable, str(GATE), "--register", str(register), "--inventory", str(inventory)],
            capture_output=True,
            text=True,
        )


class InventoryCoverageTests(unittest.TestCase):
    def test_the_committed_inventory_covers_the_register(self):
        result = run_gate()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("ok    INVENTORY covers", result.stdout)

    def test_a_missing_law_is_detected(self):
        text = INVENTORY.read_text().replace(
            "| 129 | Rholang | `Amount.AssetKind` | `rholang/src/native_state.rs` | proved-model | witness |\n",
            "",
        )
        result = run_gate(inventory_text=text)
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn("129", result.stdout)

    def test_a_missing_clause_entry_is_detected(self):
        text = INVENTORY.read_text().replace(
            "| 84a | Casper | `DeployDomain, deployPreimage` | `models/src/casper/protocol/casper_message.rs` | proved-model | witness |\n",
            "",
        )
        result = run_gate(inventory_text=text)
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn("84a", result.stdout)

    def test_a_bogus_clause_is_detected(self):
        text = INVENTORY.read_text() + (
            "| 86f | Admission | — | — | proved-model | — |\n"
        )
        result = run_gate(inventory_text=text)
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn("86f", result.stdout)

    def test_a_duplicate_row_is_detected(self):
        text = INVENTORY.read_text() + (
            "| 129 | Rholang | `Amount.AssetKind` | `rholang/src/native_state.rs` | proved-model | witness |\n"
        )
        result = run_gate(inventory_text=text)
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn("duplicate", result.stdout)

    def test_a_stale_law_is_detected(self):
        text = INVENTORY.read_text() + (
            "| 999 | Casper | — | — | proved-model | — |\n"
        )
        result = run_gate(inventory_text=text)
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn("999", result.stdout)

    def test_a_bare_row_inside_the_backfill_is_not_a_register_entry(self):
        text = INVENTORY.read_text() + (
            "| 86 | Admission | — | — | proved-model | — |\n"
        )
        result = run_gate(inventory_text=text)
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn("86", result.stdout)

    def test_the_long_form_requires_a_bare_law_row(self):
        lines = INVENTORY.read_text().splitlines(keepends=True)
        for index, line in enumerate(lines):
            if line.startswith("| 14 |"):
                lines[index] = line.replace("| 14 |", "| 14a |", 1)
                break
        else:
            self.fail("the committed inventory has no bare law-14 row")
        result = run_gate(inventory_text="".join(lines))
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn("law 14", result.stdout)


if __name__ == "__main__":
    unittest.main()
