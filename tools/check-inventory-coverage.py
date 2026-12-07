#!/usr/bin/env python3
"""Check that spec/INVENTORY.md covers every law in the register.

**Why this exists.** `spec/INVENTORY.md` is the human catalogue. Its long-form
tables are law-level through Law 77; its backfill table is one line per entry
from Law 78 onward. `tools/emit-lean-counts.sh --check` validates the declared
`law-max` marker, but a marker is not coverage: a backfill that stopped at 112
while the register reached 129 passed every existing check (the 2026-12-07
drift this gate closes).

**What it checks.**
1. Laws 1–77: every register law number has a bare inventory row (the long-form
   table is law-level).
2. Laws 78–register-max: the inventory identifiers and the register entries are
   the same set. This is an exact bijection, so it catches a missing `84a`, a
   missing new law, a bogus bare `86` where the register has `86a–e`, and a
   stale row for a law the register no longer has.
3. Every inventory identifier with a clause suffix names a real register entry.
4. No inventory identifier is repeated.

The 77/78 boundary is the catalogue's own scope note, not the register's
maximum; do not hard-code 129. A future law 130 fails the backfill bijection
until INVENTORY is updated.

**What it cannot see.** Whether the row's prose, Lean anchor or Rust path is
correct; whether a law's status is current. Those are the register's and the
gates' business. This checks coverage, not content.

Usage: tools/check-inventory-coverage.py [--register PATH] [--inventory PATH]
Exit: 0 every law and backfill entry is covered · 1 a named coverage failure · 2 usage
"""

from __future__ import annotations

import argparse
import csv
import re
import sys
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_REGISTER = ROOT / "spec/laws.tsv"
DEFAULT_INVENTORY = ROOT / "spec/INVENTORY.md"

# The catalogue's long-form tables end at Law 77; the backfill index starts at 78.
LONG_FORM_MAX = 77
BACKFILL_MIN = 78

ROW = re.compile(r"^\|\s*([0-9]+)([a-z]*)\s*\|")


def load_register(path: Path) -> tuple[set[tuple[int, str]], set[int]]:
    with path.open(newline="") as handle:
        rows = list(csv.DictReader(handle, delimiter="\t"))
    entries: set[tuple[int, str]] = set()
    for row in rows:
        number = row.get("number", "").strip()
        clause = row.get("clause", "").strip()
        if number:
            entries.add((int(number), clause))
    return entries, {number for number, _ in entries}


def load_inventory(path: Path) -> list[tuple[int, str]]:
    identifiers: list[tuple[int, str]] = []
    for line in path.read_text().splitlines():
        match = ROW.match(line)
        if match:
            identifiers.append((int(match.group(1)), match.group(2)))
    return identifiers


def names(items: list[tuple[int, str]]) -> str:
    return ", ".join(f"{number}{clause}" for number, clause in items)


def check(
    entries: set[tuple[int, str]],
    laws: set[int],
    identifiers: list[tuple[int, str]],
) -> list[str]:
    failures: list[str] = []
    inventory_laws = {number for number, _ in identifiers}

    duplicates = [(ident, count) for ident, count in Counter(identifiers).items() if count > 1]
    for (number, clause), count in sorted(duplicates):
        failures.append(f"duplicate inventory row: {number}{clause} (×{count})")

    # Laws 1–77 are law-level in the long-form tables: one bare row per law.
    for number in sorted(number for number in laws if number <= LONG_FORM_MAX):
        if (number, "") not in identifiers:
            failures.append(f"missing bare long-form row for law {number}")

    missing_long = sorted(
        number for number in laws if number <= LONG_FORM_MAX and number not in inventory_laws
    )
    if missing_long:
        failures.append(f"INVENTORY is missing law(s): {', '.join(map(str, missing_long))}")
    extra_long = sorted(
        number
        for number in inventory_laws
        if number <= LONG_FORM_MAX and number not in laws
    )
    if extra_long:
        failures.append(
            f"INVENTORY names law(s) not in the register: {', '.join(map(str, extra_long))}"
        )

    # Laws 78+ are entry-level in the backfill: exact bijection with the register.
    inventory_back = {
        (number, clause) for number, clause in identifiers if number >= BACKFILL_MIN
    }
    register_back = {
        (number, clause) for number, clause in entries if number >= BACKFILL_MIN
    }
    missing_back = sorted(register_back - inventory_back)
    if missing_back:
        failures.append(f"INVENTORY backfill is missing: {names(missing_back)}")
    extra_back = sorted(inventory_back - register_back)
    if extra_back:
        failures.append(f"INVENTORY backfill has entries not in the register: {names(extra_back)}")

    # A clause-suffixed identifier anywhere must name a real register entry.
    for number, clause in sorted(set(identifiers)):
        if clause and (number, clause) not in entries:
            failures.append(f"INVENTORY row {number}{clause} is not a register entry")

    return failures


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--register", type=Path, default=DEFAULT_REGISTER)
    parser.add_argument("--inventory", type=Path, default=DEFAULT_INVENTORY)
    args = parser.parse_args()

    try:
        entries, laws = load_register(args.register)
        identifiers = load_inventory(args.inventory)
    except (OSError, ValueError) as error:
        print(f"FAIL  cannot read the inputs: {error}")
        return 1

    failures = check(entries, laws, identifiers)
    if failures:
        for failure in failures:
            print(f"FAIL  {failure}")
        print(f"FAIL  {len(failures)} problem(s) in {len(identifiers)} inventory rows")
        return 1

    print(
        f"ok    INVENTORY covers {len(laws)} laws and {len(identifiers)} rows; "
        "every backfill entry names the register"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
