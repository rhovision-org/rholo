import os
import subprocess
import tempfile
from pathlib import Path

path = Path(".github/workflows/ci.yml")
candidate = path.read_text()
head_expr = "$" "{{ github.event.pull_request.head.sha || github.sha }}"
start = candidate.index("      - name: Record ERTP gate status\n")
end = candidate.index("\n  quality:\n", start)
receipt = candidate[start:end]
assert f"          CANDIDATE_SHA: {head_expr}\n" in candidate[:start]
assert 'GITHUB_SHA="$CANDIDATE_SHA" python3 tools/ertp-docker-e2e.py --profile consensus' in candidate[:start]
assert f"          CANDIDATE_SHA: {head_expr}\n" in receipt
assert "        id: ertp_status_receipt\n" in receipt
assert "        if: $" "{{ always() }}\n" in receipt
assert "          ERTP_DRILL_OUTCOME: $" "{{ steps.ertp_accounting_drill.outcome }}\n" in receipt
assert "        if: $" "{{ always() && steps.ertp_status_receipt.outcome == 'success' }}\n" in receipt
assert "actions/upload-artifact@cf430e030ddbb5b0abf93d22962f4752f3646cd9" in receipt
assert "          path: $" "{{ runner.temp }}/ertp-accounting-status.txt\n" in receipt
assert "          if-no-files-found: error\n" in receipt
assert "          retention-days: 7\n" in receipt
assert "continue-on-error" not in receipt
body = receipt.split("        run: |\n", 1)[1].split(
    "      - name: Preserve ERTP gate status receipt", 1
)[0]
assert all(line.startswith("          ") for line in body.splitlines())
shell = "\n".join(line[10:] for line in body.splitlines()) + "\n"
subprocess.run(["bash", "-n"], input=shell, text=True, check=True)
cases = (
    ("success", "success"), ("failure", "failure"),
    ("cancelled", "cancelled"), ("skipped", "skipped"),
    ("", "unavailable"), ("unknown-canary", "unavailable"),
)
for raw, expected in cases:
    with tempfile.TemporaryDirectory(prefix="receipt-check-") as tmp:
        temp = Path(tmp)
        summary = temp / "summary.md"
        env = {
            "PATH": os.environ["PATH"],
            "ERTP_DRILL_OUTCOME": raw,
            "GITHUB_RUN_ID": "123456",
            "GITHUB_RUN_ATTEMPT": "2",
            "GITHUB_SHA": "a" * 40,
            "CANDIDATE_SHA": "b" * 40,
            "RUNNER_TEMP": tmp,
            "GITHUB_STEP_SUMMARY": str(summary),
        }
        subprocess.run(
            ["bash", "-e", "-o", "pipefail"], input=shell,
            text=True, check=True, env=env,
        )
        expected_receipt = (
            "### ERTP accounting gate\n\n"
            f"- Outcome: {expected}\n- Run ID: 123456\n"
            f"- Attempt: 2\n- Candidate SHA: {'b' * 40}\n- Run SHA: {'a' * 40}\n"
        )
        assert (temp / "ertp-accounting-status.txt").read_text() == expected_receipt
        assert summary.read_text() == expected_receipt
        assert {p.name for p in temp.iterdir()} == {
            "summary.md", "ertp-accounting-status.txt",
        }
        print(f"PASS synthetic receipt outcome: {expected}")
print("PASS all 6 synthetic receipt cases")
