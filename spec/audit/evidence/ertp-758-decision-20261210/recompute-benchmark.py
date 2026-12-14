"""Recompute all historical medians, using every recorded trial (0 through 7)."""
import csv
import json
import statistics
from pathlib import Path
from collections import defaultdict
import sys

P = Path(__file__).resolve().parent
BACKENDS = ("native", "rholang", "optimized")
OPERATIONS = ("install", "setup", "mint", "deposit", "withdraw", "observe")
METRICS = ("phlo", "eval_ns", "checkpoint_ns", "reset_ns", "retained_serialized_bytes")


def compute():
    groups = defaultdict(dict)
    with (P / "benchmark-samples.csv").open(newline="") as f:
        for row in csv.DictReader(f):
            k = (row["operation"], row["backend"])
            t = int(row["trial"])
            assert k[0] in OPERATIONS and k[1] in BACKENDS
            assert t not in groups[k], (k, t)
            groups[k][t] = {m: int(row[m]) for m in METRICS}
            assert all(x >= 0 for x in groups[k][t].values())
    assert len(groups) == 18
    out = {}
    for op in OPERATIONS:
        out[op] = {}
        for m in METRICS:
            o = {}
            for backend in BACKENDS:
                g = groups[op, backend]
                assert set(g) == set(range(8)), (op, backend)
                samples = [g[t][m] for t in range(8)]
                o[backend + "_samples"] = samples
                median = statistics.median(samples)
                o[backend + "_median"] = int(median) if median == int(median) else median
            n, r, opt = (o[b + "_median"] for b in BACKENDS)
            o["delta_percent"] = (r - n) / n * 100 if n else None
            o["optimized_vs_rholang_percent"] = (opt - r) / r * 100 if r else None
            o["optimized_vs_native_percent"] = (opt - n) / n * 100 if n else None
            out[op][m] = o
    return out


def main():
    result = compute()
    summary = P / "benchmark-summary.json"
    if sys.argv[1:] == ["--write"]:
        summary.write_text(json.dumps(result, indent=2) + "\n")
    elif not sys.argv[1:]:
        assert json.loads(summary.read_text()) == result, "summary differs from CSV"
    else:
        raise SystemExit("usage: recompute-benchmark.py [--write]")
    print("PASS: 144 rows; 18 groups; 8 trials per group; all 90 medians from CSV")


if __name__ == "__main__":
    main()
